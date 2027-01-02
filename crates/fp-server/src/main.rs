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

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};
use tower_http::services::{ServeDir, ServeFile};

mod tracks;
mod ws;

use tracks::{create_track_path, create_track_upload, get_audio, get_track, health, list_tracks};
use ws::match_socket;

pub(crate) const SAMPLE_RATE: usize = 11_025;
pub(crate) const MAX_MATCH_SECONDS: usize = 15;

pub(crate) struct AppState {
    pub(crate) store: Arc<Mutex<fp_cli::store::Store>>,
    pub(crate) db: Arc<Mutex<fp_core::FingerprintDb>>,
    pub(crate) names: Arc<Mutex<Vec<String>>>,
}

pub(crate) type ApiError = (StatusCode, Json<Value>);

pub(crate) fn err(status: StatusCode, msg: impl std::fmt::Display) -> ApiError {
    (status, Json(json!({ "error": msg.to_string() })))
}

#[tokio::main]
async fn main() {
    let store_dir = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(".mazam"));
    let port: u16 = std::env::var("PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(3000);

    let store = fp_cli::store::Store::open(&store_dir).expect("open store");
    let (db, names_vec, _by_hash) = store.load_all().expect("load store");
    // names_vec is indexed by song_id (placeholder at 0), as loaded.
    let n_songs = names_vec.iter().filter(|s| !s.is_empty()).count();
    eprintln!("fp-server: loaded {n_songs} songs from {store_dir:?}, listening on :{port}");

    let web_dist = std::env::var("WEB_DIST").unwrap_or_else(|_| "web/dist".into());
    let index = format!("{web_dist}/index.html");

    let state = Arc::new(AppState {
        store: Arc::new(Mutex::new(store)),
        db: Arc::new(Mutex::new(db)),
        names: Arc::new(Mutex::new(names_vec)),
    });
    let app = Router::new()
        .route("/health", get(health))
        .route("/tracks", get(list_tracks).post(create_track_path))
        .route("/tracks/{id}", get(get_track))
        .route("/audio/{id}", get(get_audio))
        .route("/match", get(match_socket))
        .route("/upload", post(create_track_upload))
        .fallback_service(ServeDir::new(&web_dist).not_found_service(ServeFile::new(index)))
        .with_state(state);

    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port))
        .await
        .expect("bind");
    axum::serve(listener, app).await.expect("serve");
}
