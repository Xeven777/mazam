use std::path::PathBuf;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Multipart, Path as AxumPath, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use serde::{Deserialize, Serialize};

use crate::{ApiError, AppState, err};

#[derive(Serialize)]
pub(crate) struct TrackJson {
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
pub(crate) struct NewTrack {
    path: String,
}

#[derive(Serialize, Clone)]
pub(crate) struct CreatedTrack {
    song_id: u32,
    fingerprint_count: usize,
    duplicate: bool,
}

pub(crate) async fn health() -> &'static str {
    "ok"
}

pub(crate) async fn list_tracks(
    State(state): State<Arc<AppState>>,
) -> Result<Json<Vec<TrackJson>>, ApiError> {
    let store = state.store.lock().unwrap();
    match store.list_tracks() {
        Ok(rows) => Ok(Json(rows.into_iter().map(TrackJson::from).collect())),
        Err(e) => Err(err(StatusCode::INTERNAL_SERVER_ERROR, e)),
    }
}

pub(crate) async fn get_track(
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
    let title = title_override.unwrap_or_else(|| fp_cli::title_of(&path));

    let (song_id, duplicate) = {
        let mut store = state.store.lock().unwrap();
        match store.find_by_file_hash(&fh) {
            Ok(Some(id)) => (id, true),
            Ok(None) => {
                let id = store
                    .index_song(
                        &fh,
                        &path.display().to_string(),
                        &title,
                        duration_ms,
                        &fingerprints,
                    )
                    .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
                (id, false)
            }
            Err(e) => return Err(err(StatusCode::INTERNAL_SERVER_ERROR, e)),
        }
    };
    if !duplicate {
        state.db.lock().unwrap().add_song(song_id, &fingerprints);
        let mut names = state.names.lock().unwrap();
        if names.len() <= song_id as usize {
            names.resize(song_id as usize + 1, String::new());
        }
        names[song_id as usize] = title;
    }
    Ok(CreatedTrack {
        song_id,
        fingerprint_count: count,
        duplicate,
    })
}

pub(crate) async fn create_track_path(
    State(state): State<Arc<AppState>>,
    Json(body): Json<NewTrack>,
) -> Result<(StatusCode, Json<CreatedTrack>), ApiError> {
    let path = PathBuf::from(&body.path);
    if !path.is_file() {
        return Err(err(
            StatusCode::BAD_REQUEST,
            format!("no such file: {}", body.path),
        ));
    }
    let created = index_local_file(&state, path, None).await?;
    let status = if created.duplicate {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, Json(created)))
}

pub(crate) async fn create_track_upload(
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
        let tmp =
            std::env::temp_dir().join(format!("mazam-upload-{}-{nanos}.{ext}", std::process::id()));
        tokio::fs::write(&tmp, &bytes)
            .await
            .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        let created = index_local_file(&state, tmp, Some(file_name)).await?;
        let status = if created.duplicate {
            StatusCode::OK
        } else {
            StatusCode::CREATED
        };
        return Ok((status, Json(created)));
    }
    Err(err(StatusCode::BAD_REQUEST, "no file field named 'file'"))
}

pub(crate) async fn get_audio(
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
