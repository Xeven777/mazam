//! fp-cli: file -> mono samples (symphonia) -> 11025 Hz (fp-core resample)

use std::env;
use std::path::{Path, PathBuf};

use fp_cli::decode::{analyze, analyze_clip};

mod library;

use library::library_mode;

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() >= 2 && Path::new(&args[1]).is_dir() {
        if args.len() < 3 {
            eprintln!("usage: fp-cli <library-dir> <clip-file> [clip-file...]");
            return;
        }
        let clips: Vec<PathBuf> = args[2..].iter().map(PathBuf::from).collect();
        library_mode(Path::new(&args[1]), &clips);
        return;
    }
    if args.len() < 2 || args.len() > 3 {
        eprintln!("usage: fp-cli <audio-file> [clip-file]  |  fp-cli <library-dir> <clip-file>...");
        return;
    }
    let song = match analyze(Path::new(&args[1])) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("error: {e}");
            return;
        }
    };

    if args.len() == 2 {
        // Demo mode: show the chain for a single file.
        println!(
            "decoded:    {} samples @ {} Hz (mono)",
            song.raw_len, song.rate
        );
        println!(
            "resampled:  {} samples @ {} Hz",
            song.resampled_len,
            fp_core::SAMPLE_RATE
        );
        println!(
            "spectrogram: {} frames x {} bins",
            song.frames,
            fp_core::NUM_BINS
        );
        let shown = song.peaks.len().min(10);
        println!(
            "peaks: {} (first {}: {:?})",
            song.peaks.len(),
            shown,
            &song.peaks[..shown]
        );
        println!(
            "fingerprints: {} (first 5 hashes: {:?})",
            song.fingerprints.len(),
            song.fingerprints
                .iter()
                .take(5)
                .map(|&(h, _)| h)
                .collect::<Vec<_>>()
        );
        return;
    }

    // Match mode: index args[1] as song 1, recognize args[2] as the clip.
    let clip = match analyze_clip(Path::new(&args[2])) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("error: {e}");
            return;
        }
    };
    let mut db = fp_core::FingerprintDb::new();
    db.add_song(1, &song.fingerprints);
    println!(
        "song: {} fingerprints | clip: {} fingerprints",
        song.fingerprints.len(),
        clip.fingerprints.len()
    );
    for cand in fp_core::rank_matches(&db, &clip.fingerprints)
        .iter()
        .take(3)
    {
        println!(
            " candidate song={} offset={} frames ({:.0} ms) score={} runner_up={}",
            cand.song_id,
            cand.offset_frames,
            cand.offset_ms(),
            cand.score,
            cand.runner_up
        );
    }
    match fp_core::match_clip(&db, &clip.fingerprints) {
        Some(m) => println!(
            "MATCH song={} at {:.0} ms (score {}, runner-up {})",
            m.song_id,
            m.offset_ms(),
            m.score,
            m.runner_up
        ),
        None => println!("NO MATCH"),
    }
}
