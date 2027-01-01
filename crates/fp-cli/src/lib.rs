//! fp-cli library target: shared plumbing for the CLI binary and fp-server.
//! shortcut: this should eventually split into fp-store / fp-decode crates;
//! kept together while the Gate-B server is being built.

use std::path::Path;

pub mod decode;
pub mod store;

/// Display title for a path: file name if present, else the full path.
pub fn title_of(path: &Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// True when the path's extension looks like an audio container we can decode.
pub fn is_audio_file(path: &Path) -> bool {
    let ext = path
        .extension()
        .map(|x| x.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    matches!(
        ext.as_str(),
        "webm" | "mp3" | "wav" | "flac" | "ogg" | "oga" | "m4a" | "mp4" | "opus" | "aac" | "mkv"
    )
}
