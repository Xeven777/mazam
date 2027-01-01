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

/// VAD-gated fingerprint + rank for a sample buffer. Takes ownership
/// of the buffer (no clone into spawn_blocking) and returns it for
/// reuse. `None` = too little audio, too quiet, or spectrally flat
/// (hiss) — caller treats as quiet.
async fn analyze_and_rank(
    state: &Arc<AppState>,
    samples: Vec<f32>,
) -> (Option<Vec<fp_core::Match>>, Vec<f32>) {
    if samples.len() < 8192 || fp_core::rms(&samples) < fp_core::MIN_RMS {
        return (None, samples);
    }
    let db = Arc::clone(&state.db);
    let threads = query_threads();
    let joined = tokio::task::spawn_blocking(move || {
        let ranked = fp_cli::decode::query_fingerprints(&samples, threads).map(|fps| {
            let db = db.lock().unwrap();
            fp_core::rank_matches(&db, &fps)
        });
        (ranked, samples)
    })
    .await;
    joined.unwrap_or((None, Vec::new()))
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
        "offset_ms": fp_core::frames_to_ms(m.offset_frames - base_frames) + elapsed_ms as f64,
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
    // Re-evaluation throttle: analysis re-fingerprints the whole buffer,
    // so run it at most once per 8192 newly received samples (~0.74 s)
    // instead of on every binary message, however small.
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
                let (ranked, _) = analyze_and_rank(&state, std::mem::take(&mut samples)).await;
                let candidates = ranked
                    .map(|r| {
                        top_candidates(&r, &state.names.lock().unwrap(), 5, base_frames, elapsed)
                    })
                    .unwrap_or_default();
                let _ = socket
                    .send(Message::Text(
                        json!({"type":"no_match","reason":"timeout","candidates":candidates})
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
                next_eval_at = total_received + 8192;
                // VAD gate (Item 48): silence/hiss never reaches the
                // matcher, and the buffer is cleared so noise before the
                // song starts can't pollute fingerprints.
                let (ranked, buf) = analyze_and_rank(&state, std::mem::take(&mut samples)).await;
                samples = buf;
                let Some(ranked) = ranked else {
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
                let Some(best) = ranked.first() else {
                    continue;
                };
                let accepted = best.is_accepted();
                let elapsed = fp_core::ms_from_samples(
                    base_frames as usize * fp_core::HOP + samples.len(),
                    fp_core::SAMPLE_RATE,
                );
                let payload_text = {
                    let names = state.names.lock().unwrap();
                    let payload = if accepted {
                        json!({"type":"match","elapsed_ms":elapsed,"match":candidate_json_at(best,&names,base_frames,elapsed),"candidates":top_candidates(&ranked,&names,5,base_frames,elapsed)})
                    } else {
                        json!({
                            "type":"progress",
                            "elapsed_ms":elapsed,
                            "candidates": top_candidates(&ranked,&names,3,base_frames,elapsed),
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
                let (ranked, _) = analyze_and_rank(&state, std::mem::take(&mut samples)).await;
                let candidates = ranked
                    .map(|r| {
                        top_candidates(&r, &state.names.lock().unwrap(), 5, base_frames, elapsed)
                    })
                    .unwrap_or_default();
                let _ = socket
                    .send(Message::Text(
                        json!({"type":"no_match","reason":"stopped","candidates":candidates})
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
