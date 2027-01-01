use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::response::IntoResponse;
use serde_json::{Value, json};

use crate::{AppState, MAX_MATCH_SECONDS, SAMPLE_RATE};

/// Worker threads for one query's offset analyses (see
/// `fp_cli::decode::analyze_query_samples`). Each socket's blocking
/// task fans out over at most this many threads; capped at 4 so
/// concurrent sockets cannot multiply thread creation without bound.
fn query_threads() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(4)
}

/// Eval cadence in newly received samples (~500 ms @ 11025 Hz) so the
/// candidate race and histogram update smoothly every half second.
const EVAL_STEP_SAMPLES: usize = 5512;
const XRAY_MAX_PEAKS: usize = 160;
const XRAY_MAX_PAIRS: usize = 80;
const XRAY_MAX_HIST_BINS: usize = 28;

struct AnalysisResult {
    ranked: Vec<fp_core::Match>,
    frames: usize,
    peaks: Vec<fp_core::Peak>,
}

/// VAD-gated fingerprint + rank for a sample buffer. Takes ownership
/// of the buffer (no clone into spawn_blocking) and returns it for
/// reuse. `None` = too little audio, too quiet, or spectrally flat
/// (hiss) — caller treats as quiet.
async fn analyze_and_rank(
    state: &Arc<AppState>,
    samples: Vec<f32>,
) -> (Option<AnalysisResult>, Vec<f32>) {
    if samples.len() < 8192 || fp_core::rms(&samples) < fp_core::MIN_RMS {
        return (None, samples);
    }
    let db = Arc::clone(&state.db);
    let threads = query_threads();
    let joined = tokio::task::spawn_blocking(move || {
        let result = fp_cli::decode::query_analysis(&samples, threads).map(|analysis| {
            let ranked = {
                let db = db.lock().unwrap();
                fp_core::rank_matches(&db, &analysis.fingerprints)
            };
            AnalysisResult {
                ranked,
                frames: analysis.frames,
                peaks: analysis.peaks,
            }
        });
        (result, samples)
    })
    .await;
    joined.unwrap_or((None, Vec::new()))
}

/// Build compact Engine X-Ray telemetry (recent constellation peaks,
/// anchor->target pairs, and top offset histogram bins) from the
/// analysis that just ran — zero extra FFT or matching work.
fn xray_json(result: &AnalysisResult, base_frames: i64, elapsed_ms: usize) -> Value {
    let start = result.peaks.len().saturating_sub(XRAY_MAX_PEAKS);
    let recent_peaks = &result.peaks[start..];
    let peaks_json: Vec<[u32; 2]> = recent_peaks.iter().map(|p| [p.frame, p.bin as u32]).collect();
    let pairs_json = fp_core::fingerprint_pairs(recent_peaks, XRAY_MAX_PAIRS);

    let leader_id = result.ranked.first().map(|m| m.song_id);
    let mut histogram: Vec<Value> = Vec::with_capacity(XRAY_MAX_HIST_BINS);
    for m in result.ranked.iter().take(XRAY_MAX_HIST_BINS) {
        let offset_ms = (fp_core::frames_to_ms(m.offset_frames - base_frames) + elapsed_ms as f64)
            .max(0.0);
        histogram.push(json!({
            "song_id": m.song_id,
            "offset_ms": offset_ms,
            "score": m.score,
            "is_leader": Some(m.song_id) == leader_id,
        }));
    }

    json!({
        "frames": result.frames,
        "num_bins": fp_core::NUM_BINS,
        "peaks": peaks_json,
        "pairs": pairs_json,
        "histogram": histogram,
    })
}

/// Top-n candidates with duplicate songs (neighbouring offset bins of the
/// same song) removed, keeping each song's best bin. `names` is indexed
/// by song_id (names[0] is a placeholder), matching `Store::load_all`.
fn top_candidates(
    ranked: &[fp_core::Match],
    names: &[String],
    n: usize,
    base_frames: i64,
    elapsed_ms: usize,
) -> Vec<Value> {
    let mut seen: Vec<u32> = Vec::new();
    let mut out = Vec::new();
    for m in ranked {
        if seen.contains(&m.song_id) {
            continue;
        }
        seen.push(m.song_id);
        out.push(candidate_json_at(m, names, base_frames, elapsed_ms));
        if out.len() >= n {
            break;
        }
    }
    out
}

/// Candidate JSON. `offset_ms` is the song position *right now*:
/// (buffer-relative delta − drained base) + total elapsed stream time.
/// With no draining (base = 0) this is delta + elapsed, i.e. where the
/// clip currently sits in the song — what the player should seek to.
fn candidate_json_at(
    m: &fp_core::Match,
    names: &[String],
    base_frames: i64,
    elapsed_ms: usize,
) -> Value {
    json!({
        "song_id": m.song_id,
        "title": names
            .get(m.song_id as usize)
            .filter(|s| !s.is_empty())
            .cloned()
            .unwrap_or_default(),
        "offset_ms": (fp_core::frames_to_ms(m.offset_frames - base_frames) + elapsed_ms as f64).max(0.0),
        "score": m.score,
        "runner_up": m.runner_up,
    })
}

async fn handle_match_socket(mut socket: WebSocket, state: Arc<AppState>) {
    let mut samples: Vec<f32> = Vec::new();
    // Sliding window (Item 24 follow-up): at the cap we drain the oldest
    // 100 frames and keep listening instead of giving up. base_frames
    // tracks how many frames were drained so reported offsets stay
    // relative to the start of the stream.
    let mut base_frames: i64 = 0;
    let mut total_received: usize = 0;
    let mut next_eval_at: usize = 8192;
    let cap = SAMPLE_RATE * MAX_MATCH_SECONDS;
    loop {
        let msg = match tokio::time::timeout(Duration::from_secs(30), socket.recv()).await {
            Ok(Some(Ok(m))) => m,
            Ok(Some(Err(_))) | Ok(None) => break,
            Err(_) => {
                let elapsed = fp_core::ms_from_samples(
                    base_frames as usize * fp_core::HOP + samples.len(),
                    fp_core::SAMPLE_RATE,
                );
                let (result, _) = analyze_and_rank(&state, std::mem::take(&mut samples)).await;
                let (candidates, xray) = match result {
                    Some(res) => {
                        let names = state.names.lock().unwrap();
                        (
                            top_candidates(&res.ranked, &names, 5, base_frames, elapsed),
                            Some(xray_json(&res, base_frames, elapsed)),
                        )
                    }
                    None => (Vec::new(), None),
                };
                let _ = socket
                    .send(Message::Text(
                        json!({"type":"no_match","reason":"timeout","elapsed_ms":elapsed,"candidates":candidates,"xray":xray})
                            .to_string()
                            .into(),
                    ))
                    .await;
                break;
            }
        };
        match msg {
            Message::Binary(bytes) => {
                total_received += bytes.len() / 4;
                for chunk in bytes.chunks_exact(4) {
                    samples.push(f32::from_le_bytes(chunk.try_into().unwrap()));
                }
                if samples.len() >= cap {
                    // Slide: drop the oldest 100 frames (100 × HOP samples)
                    // and keep listening; offsets corrected via base_frames.
                    samples.drain(..100 * fp_core::HOP);
                    base_frames += 100;
                }
                if samples.len() < 8192 || total_received < next_eval_at {
                    continue;
                }
                next_eval_at = total_received + EVAL_STEP_SAMPLES;
                // VAD gate (Item 48): silence/hiss never reaches the
                // matcher, and the buffer is cleared so noise before the
                // song starts can't pollute fingerprints.
                let (result, buf) = analyze_and_rank(&state, std::mem::take(&mut samples)).await;
                samples = buf;
                let Some(result) = result else {
                    samples.clear();
                    base_frames = 0;
                    if socket
                        .send(Message::Text(json!({"type":"quiet"}).to_string().into()))
                        .await
                        .is_err()
                    {
                        break;
                    }
                    continue;
                };
                let Some(best) = result.ranked.first() else {
                    continue;
                };
                let accepted = best.is_accepted();
                let elapsed = fp_core::ms_from_samples(
                    base_frames as usize * fp_core::HOP + samples.len(),
                    fp_core::SAMPLE_RATE,
                );
                let payload_text = {
                    let names = state.names.lock().unwrap();
                    let xray = xray_json(&result, base_frames, elapsed);
                    let payload = if accepted {
                        json!({
                            "type": "match",
                            "elapsed_ms": elapsed,
                            "match": candidate_json_at(best, &names, base_frames, elapsed),
                            "candidates": top_candidates(&result.ranked, &names, 5, base_frames, elapsed),
                            "xray": xray,
                        })
                    } else {
                        json!({
                            "type": "progress",
                            "elapsed_ms": elapsed,
                            "candidates": top_candidates(&result.ranked, &names, 5, base_frames, elapsed),
                            "xray": xray,
                        })
                    };
                    payload.to_string()
                };
                if socket
                    .send(Message::Text(payload_text.into()))
                    .await
                    .is_err()
                {
                    break;
                }
                if accepted {
                    break;
                }
            }
            Message::Text(t) if t.as_str() == "stop" => {
                let elapsed = fp_core::ms_from_samples(
                    base_frames as usize * fp_core::HOP + samples.len(),
                    fp_core::SAMPLE_RATE,
                );
                let (result, _) = analyze_and_rank(&state, std::mem::take(&mut samples)).await;
                let (candidates, xray) = match result {
                    Some(res) => {
                        let names = state.names.lock().unwrap();
                        (
                            top_candidates(&res.ranked, &names, 5, base_frames, elapsed),
                            Some(xray_json(&res, base_frames, elapsed)),
                        )
                    }
                    None => (Vec::new(), None),
                };
                let _ = socket
                    .send(Message::Text(
                        json!({"type":"no_match","reason":"stopped","elapsed_ms":elapsed,"candidates":candidates,"xray":xray})
                            .to_string()
                            .into(),
                    ))
                    .await;
                break;
            }
            Message::Close(_) => break,
            _ => {}
        }
    }
}

pub(crate) async fn match_socket(
    ws: WebSocketUpgrade,
    State(state): State<Arc<AppState>>,
) -> impl IntoResponse {
    ws.max_message_size(1024 * 1024)
        .on_upgrade(move |socket| handle_match_socket(socket, state))
}
