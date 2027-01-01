//! Shared decode + analyze pipeline (used by fp-cli binary and fp-server).
//! File -> mono f32 -> 11025 Hz -> Fn1 spectrogram -> Fn2 peaks -> Fn3 fingerprints.

use std::error::Error;
use std::fs::File;
use std::path::Path;
use std::process::{Command, Stdio};

use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

/// Decode an audio file to mono f32 samples at its native sample rate.
/// ffmpeg FIRST: its C decoders are far faster than Symphonia's pure-Rust
/// ones (MP3 indexing measured ~5s/song via Symphonia vs ~0.6s/song via
/// ffmpeg). Symphonia is the fallback for machines without ffmpeg and
/// files ffmpeg rejects; it also covers codecs ffmpeg lacks in a build.
/// shortcut: needs `ffmpeg` on PATH for the fast path; drop the subprocess
/// only if a future deployment forbids it (server/container decision).
fn decode_mono(path: &Path) -> Result<(Vec<f32>, u32), Box<dyn Error>> {
    if let Ok((samples, rate)) = decode_mono_ffmpeg(path) {
        if !samples.is_empty() {
            return Ok((samples, rate));
        }
    }
    decode_mono_symphonia(path)
}

/// ffmpeg subprocess decoding: mono f32le DIRECTLY at fp-core's 11025 Hz.
/// ffmpeg's resampler anti-aliases while downsampling, so the rubato step
/// in fp-core is skipped on this path (identity copy there).
fn decode_mono_ffmpeg(path: &Path) -> Result<(Vec<f32>, u32), Box<dyn Error>> {
    let sr = fp_core::SAMPLE_RATE.to_string();
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-f", "f32le", "-ac", "1", "-ar", &sr, "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("ffmpeg not found (needed for this codec): {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "ffmpeg could not decode {path:?}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )
        .into());
    }
    let samples: Vec<f32> = output
        .stdout
        .chunks_exact(4)
        .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .collect();
    if samples.is_empty() {
        return Err(format!("no audio decoded from {path:?}").into());
    }
    Ok((samples, fp_core::SAMPLE_RATE))
}

/// Decode an audio file to mono f32 samples at its native sample rate.
/// Stereo/multi-channel frames are averaged down to one channel.
fn decode_mono_symphonia(path: &Path) -> Result<(Vec<f32>, u32), Box<dyn Error>> {
    let file = Box::new(File::open(path)?);
    let mss = MediaSourceStream::new(file, Default::default());
    let mut format = symphonia::default::get_probe().probe(
        &Hint::new(),
        mss,
        FormatOptions::default(),
        MetadataOptions::default(),
    )?;

    let track = format
        .default_track(TrackType::Audio)
        .ok_or("no audio track in file")?;
    let codec_params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .ok_or("audio track has no codec parameters")?;
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(codec_params, &AudioDecoderOptions::default())?;
    let track_id = track.id;

    let mut mono: Vec<f32> = Vec::new();
    let mut rate: u32 = 0;
    let mut chunk: Vec<f32> = Vec::new();

    while let Some(packet) = format.next_packet()? {
        if packet.track_id != track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(buf) => buf,
            Err(SymphoniaError::DecodeError(_)) => continue, // skip damaged packet
            Err(e) => return Err(Box::new(e)),
        };
        if rate == 0 {
            rate = decoded.spec().rate();
        }
        let n_channels = decoded.spec().channels().count().max(1);
        chunk.resize(decoded.samples_interleaved(), 0.0);
        decoded.copy_to_slice_interleaved(&mut chunk);
        // Average each frame's channels into one mono sample.
        mono.extend(
            chunk
                .chunks_exact(n_channels)
                .map(|frame| frame.iter().sum::<f32>() / n_channels as f32),
        );
    }
    Ok((mono, if rate == 0 { 44_100 } else { rate }))
}

pub struct Analysis {
    pub raw_len: usize,
    pub rate: u32,
    pub resampled_len: usize,
    pub frames: usize,
    pub duration_ms: i64,
    pub peaks: Vec<fp_core::Peak>,
    pub fingerprints: Vec<(u64, u32)>,
}

/// Full chain for one file: decode -> resample -> Fn1 -> Fn2 -> Fn3.
pub fn analyze(path: &Path) -> Result<Analysis, Box<dyn Error>> {
    analyze_with(path, false)
}

/// Like `analyze`, but fingerprints are merged over QUERY_OFFSETS
/// sub-hop shifts — for query clips only, never for indexing.
pub fn analyze_clip(path: &Path) -> Result<Analysis, Box<dyn Error>> {
    analyze_with(path, true)
}

/// Result of query fingerprinting in-memory samples (see `analyze_query_samples`).
pub struct QueryAnalysis {
    pub frames: usize,
    pub peaks: Vec<fp_core::Peak>,
    pub fingerprints: Vec<(u64, u32)>,
}

/// The one query pipeline for raw 11025 Hz mono samples: spectrogram is
/// computed ONCE and shared by the signal gate, peaks, and the offset-0
/// fingerprints. Extra sub-hop offsets each get their own
/// spectrogram/peaks/fingerprints; with `threads > 1` they run in
/// parallel (scoped threads, joined in offset order so the merged
/// fingerprint sequence is identical to the serial path).
/// `gate = true` empties fingerprints when the buffer looks like
/// silence/hiss (live WS capture); file clips pass `false`.
/// Callers own the thread budget: pass 1 when already inside a worker
/// pool (CLI clip loop), `available_parallelism` for a lone query
/// (WS matcher) — never nest both.
pub fn analyze_query_samples(samples: &[f32], gate: bool, threads: usize) -> QueryAnalysis {
    let spec = fp_core::spectrogram(samples);
    let peaks = fp_core::peaks(&spec, 1.0);
    let frames = spec.len();
    let signal = !gate || fp_core::signal_in_spectrogram(&spec);
    let mut fingerprints = if signal {
        fp_core::fingerprints(&peaks)
    } else {
        Vec::new()
    };
    if signal {
        let offsets: Vec<usize> = fp_core::QUERY_OFFSETS
            .iter()
            .copied()
            .filter(|&off| off != 0)
            .collect();
        let at_offset = |off: usize| {
            if off >= samples.len() {
                return Vec::new();
            }
            let s = fp_core::spectrogram(&samples[off..]);
            fp_core::fingerprints(&fp_core::peaks(&s, 1.0))
        };
        if threads > 1 && offsets.len() > 1 {
            let parts: Vec<Vec<(u64, u32)>> = std::thread::scope(|scope| {
                let handles: Vec<_> = offsets
                    .iter()
                    .map(|&off| scope.spawn(move || at_offset(off)))
                    .collect();
                handles.into_iter().map(|h| h.join().unwrap()).collect()
            });
            for part in parts {
                fingerprints.extend(part);
            }
        } else {
            for off in offsets {
                fingerprints.extend(at_offset(off));
            }
        }
    }
    QueryAnalysis {
        frames,
        peaks,
        fingerprints,
    }
}

/// Full query analysis (frames, peaks, fingerprints) for a live query
/// buffer, or `None` when it is too short, too quiet, or spectrally flat.
pub fn query_analysis(samples: &[f32], threads: usize) -> Option<QueryAnalysis> {
    if samples.len() < 8192 || fp_core::rms(samples) < fp_core::MIN_RMS {
        return None;
    }
    let analysis = analyze_query_samples(samples, true, threads);
    (!analysis.fingerprints.is_empty()).then_some(analysis)
}

/// Fingerprints for a live query buffer, or `None` when it is too
/// short, too quiet, or spectrally flat (no signal worth matching).
/// This is the WS matcher's analysis step.
pub fn query_fingerprints(samples: &[f32], threads: usize) -> Option<Vec<(u64, u32)>> {
    query_analysis(samples, threads).map(|a| a.fingerprints)
}

fn analyze_with(path: &Path, query_offsets: bool) -> Result<Analysis, Box<dyn Error>> {
    let (raw, rate) = decode_mono(path)?;
    let resampled = fp_core::resample_to_11025(&raw, rate);
    let samples: &[f32] = &resampled;
    let (frames, peaks, fingerprints) = if query_offsets {
        // Serial offsets (threads = 1): callers such as the CLI clip
        // loop parallelise across clips instead — never nest pools.
        let q = analyze_query_samples(samples, false, 1);
        (q.frames, q.peaks, q.fingerprints)
    } else {
        let spec = fp_core::spectrogram(samples);
        let peaks = fp_core::peaks(&spec, 1.0);
        let fingerprints = fp_core::fingerprints(&peaks);
        (spec.len(), peaks, fingerprints)
    };
    Ok(Analysis {
        frames,
        duration_ms: raw.len() as i64 * 1000 / rate.max(1) as i64,
        raw_len: raw.len(),
        rate,
        resampled_len: samples.len(),
        peaks,
        fingerprints,
    })
}
