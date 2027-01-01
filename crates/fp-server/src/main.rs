//! fp-server (Gate B, Items 20–25): Axum API over the persisted store.
//!   GET  /health            -> "ok"
//!   GET  /tracks            -> all track metadata
//!   POST /tracks            {"path": "..."}  OR multipart file upload
//!   GET  /tracks/{id}       -> one track's metadata
//!   GET  /audio/{id}        -> the track's audio file (for UI playback)
//!   WS   /match             -> stream f32le PCM @11025 Hz mono chunks;
//!                              server replies progress JSON per chunk and a
//!                              final match/no_match (cap 15 s of audio)
//! Heavy work (hashing, decoding, FFT, matching) runs in spawn_blocking
//! (Item 21) so Tokio worker threads never stall; locks only guard the
//! quick in-memory/DB lookups and writes.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Multipart, Path as AxumPath, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const SAMPLE_RATE: usize = 11_025;
const MAX_MATCH_SECONDS: usize = 15;

struct AppState {
    store: Arc<Mutex<fp_cli::store::Store>>,
    db: Arc<Mutex<fp_core::FingerprintDb>>,
    names: Arc<Mutex<HashMap<u32, String>>>,
}

#[derive(Serialize)]
struct TrackJson {
    song_id: u32,
    title: String,
    duration_ms: i64,
    source_path: String,
    fingerprint_count: i64,
}

impl From<fp_cli::store::TrackInfo> for TrackJson {
    fn from(t: fp_cli::store::TrackInfo) -> Self {
        Self {
            song_id: t.song_id,
            title: t.title,
            duration_ms: t.duration_ms,
            source_path: t.source_path,
            fingerprint_count: t.fingerprint_count,
        }
    }
}

#[derive(Deserialize)]
struct NewTrack {
    path: String,
}

#[derive(Serialize, Clone)]
struct CreatedTrack {
    song_id: u32,
    fingerprint_count: usize,
    duplicate: bool,
}

type ApiError = (StatusCode, Json<Value>);

fn err(status: StatusCode, msg: impl std::fmt::Display) -> ApiError {
    (status, Json(json!({ "error": msg.to_string() })))
}

async fn health() -> &'static str {
    "ok"
}

async fn list_tracks(State(state): State<Arc<AppState>>) -> Result<Json<Vec<TrackJson>>, ApiError> {
    let store = state.store.lock().unwrap();
    match store.list_tracks() {
        Ok(rows) => Ok(Json(rows.into_iter().map(TrackJson::from).collect())),
        Err(e) => Err(err(StatusCode::INTERNAL_SERVER_ERROR, e)),
    }
}

async fn get_track(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<u32>,
) -> Result<Json<TrackJson>, ApiError> {
    let store = state.store.lock().unwrap();
    match store.get_track(id) {
        Ok(Some(t)) => Ok(Json(TrackJson::from(t))),
        Ok(None) => Err(err(StatusCode::NOT_FOUND, "track not found")),
        Err(e) => Err(err(StatusCode::INTERNAL_SERVER_ERROR, e)),
    }
}

/// Shared ingestion: hash + analyze in spawn_blocking, then dedup/insert.
/// Used by both the JSON-path (dev) and multipart (browser) POSTs.
async fn index_local_file(
    state: &Arc<AppState>,
    path: PathBuf,
    title_override: Option<String>,
) -> Result<CreatedTrack, ApiError> {
    let analyzed = tokio::task::spawn_blocking(move || {
        let fh = fp_cli::store::hash_file(&path).map_err(|e| e.to_string())?;
        let a = fp_cli::decode::analyze(&path).map_err(|e| e.to_string())?;
        Ok::<_, String>((fh, path, a.duration_ms, a.fingerprints))
    })
    .await
    .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, e))?
    .map_err(|e| err(StatusCode::UNPROCESSABLE_ENTITY, e))?;
    let (fh, path, duration_ms, fingerprints) = analyzed;
    let count = fingerprints.len();
    let title = title_override.unwrap_or_else(|| {
        path.file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string())
    });

    let (song_id, duplicate) = {
        let mut store = state.store.lock().unwrap();
        match store.find_by_file_hash(&fh) {
            Ok(Some(id)) => (id, true),
            Ok(None) => {
                let id = store
                    .index_song(&fh, &path.display().to_string(), &title, duration_ms, &fingerprints)
                    .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
                (id, false)
            }
            Err(e) => return Err(err(StatusCode::INTERNAL_SERVER_ERROR, e)),
        }
    };
    if !duplicate {
        state.db.lock().unwrap().add_song(song_id, &fingerprints);
        state.names.lock().unwrap().insert(song_id, title);
    }
    Ok(CreatedTrack { song_id, fingerprint_count: count, duplicate })
}

async fn create_track_path(
    State(state): State<Arc<AppState>>,
    Json(body): Json<NewTrack>,
) -> Result<(StatusCode, Json<CreatedTrack>), ApiError> {
    let path = PathBuf::from(&body.path);
    if !path.is_file() {
        return Err(err(StatusCode::BAD_REQUEST, format!("no such file: {}", body.path)));
    }
    let created = index_local_file(&state, path, None).await?;
    let status = if created.duplicate { StatusCode::OK } else { StatusCode::CREATED };
    Ok((status, Json(created)))
}

async fn create_track_upload(
    State(state): State<Arc<AppState>>,
    mut multipart: Multipart,
) -> Result<(StatusCode, Json<CreatedTrack>), ApiError> {
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| err(StatusCode::BAD_REQUEST, e))?
    {
        if field.name() != Some("file") {
            continue;
        }
        let file_name = field.file_name().unwrap_or("upload").to_string();
        let bytes = field
            .bytes()
            .await
            .map_err(|e| err(StatusCode::BAD_REQUEST, e))?;
        let ext = PathBuf::from(&file_name)
            .extension()
            .map(|e| e.to_string_lossy().into_owned())
            .unwrap_or_else(|| "bin".into());
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let tmp = std::env::temp_dir().join(format!("mazam-upload-{}-{nanos}.{ext}", std::process::id()));
        tokio::fs::write(&tmp, &bytes)
            .await
            .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        let created = index_local_file(&state, tmp, Some(file_name)).await?;
        let status = if created.duplicate { StatusCode::OK } else { StatusCode::CREATED };
        return Ok((status, Json(created)));
    }
    Err(err(StatusCode::BAD_REQUEST, "no file field named 'file'"))
}

async fn get_audio(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<u32>,
) -> Result<impl IntoResponse, ApiError> {
    let source_path = {
        let store = state.store.lock().unwrap();
        match store.get_track(id) {
            Ok(Some(t)) => t.source_path,
            Ok(None) => return Err(err(StatusCode::NOT_FOUND, "track not found")),
            Err(e) => return Err(err(StatusCode::INTERNAL_SERVER_ERROR, e)),
        }
    };
    let bytes = tokio::fs::read(&source_path)
        .await
        .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let content_type = match PathBuf::from(&source_path)
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .as_deref()
    {
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("webm") => "video/webm",
        Some("ogg") => "audio/ogg",
        Some("flac") => "audio/flac",
        Some("m4a") => "audio/mp4",
        _ => "application/octet-stream",
    };
    Ok(([("content-type", content_type)], bytes))
}

fn candidate_json(m: &fp_core::Match, names: &HashMap<u32, String>) -> Value {
    json!({
        "song_id": m.song_id,
        "title": names.get(&m.song_id).cloned().unwrap_or_default(),
        "offset_ms": m.offset_ms(),
        "score": m.score,
        "runner_up": m.runner_up,
    })
}

/// VAD-gated fingerprint + rank for a sample buffer. None = too little
/// audio, too quiet, or spectrally flat (hiss) — caller treats as quiet.
async fn analyze_and_rank(
    state: &Arc<AppState>,
    samples: &[f32],
) -> Option<(Vec<fp_core::Match>, HashMap<u32, String>)> {
    if samples.len() < 8192 || fp_core::rms(samples) < fp_core::MIN_RMS {
        return None;
    }
    let buf = samples.to_vec();
    let fps = tokio::task::spawn_blocking(move || {
        let spec = fp_core::spectrogram(&buf);
        if !fp_core::signal_in_spectrogram(&spec) {
            return Vec::new();
        }
        fp_core::fingerprints_at_offsets(&buf, fp_core::QUERY_OFFSETS)
    })
    .await
    .ok()?;
    if fps.is_empty() {
        return None;
    }
    let db = state.db.lock().unwrap();
    let ranked = fp_core::rank_matches(&db, &fps);
    let names = state.names.lock().unwrap().clone();
    Some((ranked, names))
}

/// Top-n candidates with duplicate songs (neighbouring offset bins of the
/// same song) removed, keeping each song's best bin.
fn top_candidates(ranked: &[fp_core::Match], names: &HashMap<u32, String>, n: usize) -> Vec<Value> {
    let mut seen: Vec<u32> = Vec::new();
    let mut out = Vec::new();
    for m in ranked {
        if seen.contains(&m.song_id) {
            continue;
        }
        seen.push(m.song_id);
        out.push(candidate_json(m, names));
        if out.len() >= n {
            break;
        }
    }
    out
}

async fn handle_match_socket(mut socket: WebSocket, state: Arc<AppState>) {
    let mut samples: Vec<f32> = Vec::new();
    let cap = SAMPLE_RATE * MAX_MATCH_SECONDS;
    loop {
        let msg = match tokio::time::timeout(Duration::from_secs(30), socket.recv()).await {
            Ok(Some(Ok(m))) => m,
            Ok(Some(Err(_))) | Ok(None) => break,
            Err(_) => {
                let _ = socket
                    .send(Message::Text(json!({"type":"no_match","reason":"timeout"}).to_string().into()))
                    .await;
                break;
            }
        };
        match msg {
            Message::Binary(bytes) => {
                for chunk in bytes.chunks_exact(4) {
                    samples.push(f32::from_le_bytes(chunk.try_into().unwrap()));
                }
                if samples.len() >= cap {
                    // Too much audio: final ranked candidates, then give up.
                    samples.truncate(cap);
                    let candidates = analyze_and_rank(&state, &samples)
                        .await
                        .map(|(r, n)| top_candidates(&r, &n, 5))
                        .unwrap_or_default();
                    let _ = socket
                        .send(Message::Text(json!({"type":"no_match","reason":"timeout","elapsed_ms":elapsed_ms(&samples),"candidates":candidates}).to_string().into()))
                        .await;
                    break;
                }
                if samples.len() < 8192 {
                    continue;
                }
                // VAD gate (Item 48): silence/hiss never reaches the
                // matcher, and the buffer is cleared so noise before the
                // song starts can't pollute fingerprints.
                let Some((ranked, names)) = analyze_and_rank(&state, &samples).await else {
                    samples.clear();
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
                let accepted = best.score >= fp_core::MIN_MATCH_SCORE
                    && best.score >= fp_core::MIN_WIN_MARGIN * best.runner_up;
                let payload = if accepted {
                    json!({"type":"match","elapsed_ms":elapsed_ms(&samples),"match":candidate_json(best,&names),"candidates":top_candidates(&ranked,&names,5)})
                } else {
                    json!({
                        "type":"progress",
                        "elapsed_ms":elapsed_ms(&samples),
                        "candidates": top_candidates(&ranked,&names,3),
                    })
                };
                let is_match = accepted;
                if socket.send(Message::Text(payload.to_string().into())).await.is_err() {
                    break;
                }
                if is_match {
                    break;
                }
            }
            Message::Text(t) if t.as_str() == "stop" => {
                let candidates = analyze_and_rank(&state, &samples)
                    .await
                    .map(|(r, n)| top_candidates(&r, &n, 5))
                    .unwrap_or_default();
                let _ = socket
                    .send(Message::Text(json!({"type":"no_match","reason":"stopped","candidates":candidates}).to_string().into()))
                    .await;
                break;
            }
            Message::Close(_) => break,
            _ => {}
        }
    }
}

fn elapsed_ms(samples: &[f32]) -> usize {
    samples.len() * 1000 / SAMPLE_RATE
}

async fn match_socket(
    ws: WebSocketUpgrade,
    State(state): State<Arc<AppState>>,
) -> impl IntoResponse {
    ws.max_message_size(1024 * 1024)
        .on_upgrade(move |socket| handle_match_socket(socket, state))
}

#[tokio::main]
async fn main() {
    let store_dir = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(".mazam"));
    let port: u16 = std::env::var("PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(3000);

    let store = fp_cli::store::Store::open(&store_dir).expect("open store");
    let (db, names_vec, _by_hash) = store.load_all().expect("load store");
    let mut names: HashMap<u32, String> = HashMap::new();
    for (id, title) in names_vec.iter().enumerate() {
        if !title.is_empty() {
            names.insert(id as u32, title.clone());
        }
    }
    eprintln!("fp-server: loaded {} songs from {store_dir:?}, listening on :{port}", names.len());

    let state = Arc::new(AppState {
        store: Arc::new(Mutex::new(store)),
        db: Arc::new(Mutex::new(db)),
        names: Arc::new(Mutex::new(names)),
    });
    let app = Router::new()
        .route("/health", get(health))
        .route("/tracks", get(list_tracks).post(create_track_path))
        .route("/tracks/{id}", get(get_track))
        .route("/audio/{id}", get(get_audio))
        .route("/match", get(match_socket))
        .route("/upload", post(create_track_upload))
        .with_state(state);

    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
        .await
        .expect("bind");
    axum::serve(listener, app).await.expect("serve");
}
