//! fp-cli: file -> mono samples (symphonia) -> 11025 Hz (fp-core resample)

use std::env;
use std::path::{Path, PathBuf};
use std::time::Instant;

use fp_cli::decode::{analyze, analyze_clip};
use fp_cli::store;

fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// Recursively collect likely-audio files under `dir`.
fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect_files(&p, out);
        } else {
            let ext = p
                .extension()
                .map(|x| x.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            if matches!(
                ext.as_str(),
                "webm" | "mp3" | "wav" | "flac" | "ogg" | "oga" | "m4a" | "mp4" | "opus"
                    | "aac" | "mkv"
            ) {
                out.push(p);
            }
        }
    }
}

/// Library mode: persistent store in `<dir>/.mazam` (redb + SQLite).
/// Files whose BLAKE3 hash is already stored are loaded from the store,
/// new files are analyzed and indexed (one redb write txn per song).
/// Then match each clip against the whole library.
/// One verdict line per clip on stdout; progress goes to stderr.
fn library_mode(dir: &Path, clips: &[PathBuf]) {
    let mut files = Vec::new();
    collect_files(dir, &mut files);
    files.sort();
    if files.is_empty() {
        eprintln!("no audio files under {dir:?}");
        return;
    }
    let mut store = match store::Store::open(&dir.join(".mazam")) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error opening store: {e}");
            return;
        }
    };
    let (mut db, mut names, mut known) = match store.load_all() {
        Ok(x) => x,
        Err(e) => {
            eprintln!("error loading store: {e}");
            return;
        }
    };
    let start = Instant::now();
    let mut newly = 0usize;
    let mut new_fingerprints = 0usize;
    // Parallel analyze: hashing + decode + FFT are the slow, independent
    // per-song work, so workers do those on all cores. Store writes
    // (SQLite + redb) stay on this thread, one song at a time.
    enum Job {
        Dup,
        Failed(String),
        Ready(String, i64, Vec<(u64, u32)>), // file_hash, duration_ms, fingerprints
    }
    let n_workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .min(12);
    eprintln!("analyzing with {n_workers} worker threads (store writes sequential)");
    let (tx, rx) = std::sync::mpsc::channel::<(usize, String, Job)>();
    // Workers only read the dup-check snapshot; the main thread keeps
    // mutating the real `known` map as songs get indexed.
    let known_snapshot = known.clone();
    std::thread::scope(|scope| {
        for w in 0..n_workers {
            let tx = tx.clone();
            let files_ref = &files;
            let known_ref = &known_snapshot;
            scope.spawn(move || {
                let mut i = w;
                while i < files_ref.len() {
                    let path = &files_ref[i];
                    let name = name_of(path);
                    let job = match store::hash_file(path) {
                        Ok(fh) if known_ref.contains_key(&fh) => Job::Dup,
                        Ok(fh) => match analyze(path) {
                            Ok(a) => Job::Ready(fh, a.duration_ms, a.fingerprints),
                            Err(e) => Job::Failed(e.to_string()),
                        },
                        Err(e) => Job::Failed(format!("hash: {e}")),
                    };
                    if tx.send((i, name, job)).is_err() {
                        break;
                    }
                    i += n_workers;
                }
            });
        }
        drop(tx);
        for (i, name, job) in rx {
            match job {
                Job::Dup => {
                    eprintln!("[{}/{}] dup {} (from store)", i + 1, files.len(), name)
                }
                Job::Failed(e) => {
                    eprintln!("[{}/{}] SKIP {}: {e}", i + 1, files.len(), name)
                }
                Job::Ready(fh, duration_ms, fingerprints) => {
                    // Identical files under two names both pass the workers'
                    // snapshot dup-check; re-check before writing.
                    if let Some(id) = known.get(&fh) {
                        eprintln!("[{}/{}] dup {} = song {id} (from store)", i + 1, files.len(), name);
                        continue;
                    }
                    let n = fingerprints.len();
                    let path = &files[i];
                    match store.index_song(&fh, &path.display().to_string(), &name, duration_ms, &fingerprints) {
                        Ok(id) => {
                            if names.len() <= id as usize {
                                names.resize(id as usize + 1, String::new());
                            }
                            names[id as usize] = name.clone();
                            known.insert(fh, id);
                            db.add_song(id, &fingerprints);
                            newly += 1;
                            new_fingerprints += n;
                            eprintln!("[{}/{}] {} -> song {id} ({n} fingerprints)", i + 1, files.len(), name);
                        }
                        Err(e) => eprintln!("[{}/{}] SKIP {}: store: {e}", i + 1, files.len(), name),
                    }
                }
            }
        }
    });
    let songs_in_db = names.iter().filter(|n| !n.is_empty()).count();
    let elapsed = start.elapsed().as_secs_f32();
    let redb_bytes = store.redb_bytes();
    println!(
        "indexed {newly} new songs ({} total), {new_fingerprints} new fingerprints in {elapsed:.1}s ({:.2}s/song)",
        songs_in_db,
        if newly > 0 { elapsed / newly as f32 } else { 0.0 }
    );
    println!(
        "store: {:.1} MB redb ({:.0} bytes/song)",
        redb_bytes as f64 / 1e6,
        if songs_in_db > 0 { redb_bytes as f64 / songs_in_db as f64 } else { 0.0 }
    );
    // names is indexed BY song_id (names[0] is a placeholder), matching
    // Store::load_all.
    let name_for = |id: u32| -> &str {
        names
            .get(id as usize)
            .filter(|s| !s.is_empty())
            .map(|s| s.as_str())
            .unwrap_or("?")
    };
    let mut measured_p95 = false;
    for clip_path in clips {
        let cname = name_of(clip_path);
        let clip = match analyze_clip(clip_path) {
            Ok(a) => a,
            Err(e) => {
                println!("{cname}: ERROR {e}");
                continue;
            }
        };
        if !measured_p95 {
            measured_p95 = true;
            let mut durs_us: Vec<f64> = Vec::new();
            for &(h, _) in clip.fingerprints.iter().take(2000) {
                let t = Instant::now();
                let _ = store.lookup_postings(h);
                durs_us.push(t.elapsed().as_secs_f64() * 1e6);
            }
            durs_us.sort_by(|a, b| a.partial_cmp(b).unwrap());
            if let Some(&p95) = durs_us.get((durs_us.len() as f64 * 0.95) as usize) {
                println!("redb lookup p95: {p95:.0} µs over {} hashes", durs_us.len());
            }
        }
        let ranked = fp_core::rank_matches(&db, &clip.fingerprints);
        for cand in ranked.iter().take(5) {
            eprintln!(
                "  cand song={} \"{}\" offset_ms={:.0} score={} runner_up={}",
                cand.song_id,
                name_for(cand.song_id),
                cand.offset_ms(),
                cand.score,
                cand.runner_up
            );
        }
        match fp_core::match_clip(&db, &clip.fingerprints) {
            Some(m) => println!(
                "{cname}: MATCH song={} \"{}\" offset_ms={:.0} score={} runner_up={}",
                m.song_id,
                name_for(m.song_id),
                m.offset_ms(),
                m.score,
                m.runner_up
            ),
            None => match ranked.first() {
                Some(b) => println!(
                    "{cname}: NO MATCH (best song={} \"{}\" offset_ms={:.0} score={} runner_up={})",
                    b.song_id,
                    name_for(b.song_id),
                    b.offset_ms(),
                    b.score,
                    b.runner_up
                ),
                None => println!("{cname}: NO MATCH (no hits)"),
            },
        }
    }
}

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
        println!("decoded:    {} samples @ {} Hz (mono)", song.raw_len, song.rate);
        println!(
            "resampled:  {} samples @ {} Hz",
            song.resampled_len,
            fp_core::SAMPLE_RATE
        );
        println!("spectrogram: {} frames x {} bins", song.frames, fp_core::NUM_BINS);
        let shown = song.peaks.len().min(10);
        println!("peaks: {} (first {}: {:?})", song.peaks.len(), shown, &song.peaks[..shown]);
        println!(
            "fingerprints: {} (first 5 hashes: {:?})",
            song.fingerprints.len(),
            song.fingerprints.iter().take(5).map(|&(h, _)| h).collect::<Vec<_>>()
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
    for cand in fp_core::rank_matches(&db, &clip.fingerprints).iter().take(3) {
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
