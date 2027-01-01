use std::path::{Path, PathBuf};
use std::time::Instant;

use fp_cli::decode::{analyze, analyze_clip};
use fp_cli::store;

/// Recursively collect likely-audio files under `dir`.
fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect_files(&p, out);
        } else if fp_cli::is_audio_file(&p) {
            out.push(p);
        }
    }
}

/// Worker threads for the parallel phases: all cores, capped at 12
/// (each indexing worker also spawns an ffmpeg subprocess).
fn worker_count() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .min(12)
}

fn name_for(names: &[String], id: u32) -> &str {
    names
        .get(id as usize)
        .filter(|s| !s.is_empty())
        .map(|s| s.as_str())
        .unwrap_or("?")
}

/// Library mode: persistent store in `<dir>/.mazam` (redb + SQLite).
/// Files whose BLAKE3 hash is already stored are loaded from the store,
/// new files are analyzed and indexed (one redb write txn per song).
/// Then match each clip against the whole library.
/// One verdict line per clip on stdout; progress goes to stderr.
pub fn library_mode(dir: &Path, clips: &[PathBuf]) {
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
    let n_workers = worker_count();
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
                    let name = fp_cli::title_of(path);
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
                        eprintln!(
                            "[{}/{}] dup {} = song {id} (from store)",
                            i + 1,
                            files.len(),
                            name
                        );
                        continue;
                    }
                    let n = fingerprints.len();
                    let path = &files[i];
                    match store.index_song(
                        &fh,
                        &path.display().to_string(),
                        &name,
                        duration_ms,
                        &fingerprints,
                    ) {
                        Ok(id) => {
                            if names.len() <= id as usize {
                                names.resize(id as usize + 1, String::new());
                            }
                            names[id as usize] = name.clone();
                            known.insert(fh, id);
                            db.add_song(id, &fingerprints);
                            newly += 1;
                            new_fingerprints += n;
                            eprintln!(
                                "[{}/{}] {} -> song {id} ({n} fingerprints)",
                                i + 1,
                                files.len(),
                                name
                            );
                        }
                        Err(e) => {
                            eprintln!("[{}/{}] SKIP {}: store: {e}", i + 1, files.len(), name)
                        }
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
        if newly > 0 {
            elapsed / newly as f32
        } else {
            0.0
        }
    );
    println!(
        "store: {:.1} MB redb ({:.0} bytes/song)",
        redb_bytes as f64 / 1e6,
        if songs_in_db > 0 {
            redb_bytes as f64 / songs_in_db as f64
        } else {
            0.0
        }
    );
    // Match clips in parallel (read-only db; each clip's analysis uses
    // serial query offsets so the two pools never nest). Results are
    // collected by index and printed in clip order, exactly as the old
    // sequential loop printed them.
    struct ClipOutcome {
        verdict: String,
        cand_lines: Vec<String>,
        first_fps: Vec<(u64, u32)>,
    }
    let (tx, rx) = std::sync::mpsc::channel::<(usize, ClipOutcome)>();
    let n_clip_workers = worker_count().min(clips.len().max(1));
    std::thread::scope(|scope| {
        for w in 0..n_clip_workers {
            let tx = tx.clone();
            let clips_ref = clips;
            let names_ref = &names;
            let db_ref = &db;
            scope.spawn(move || {
                let mut i = w;
                while i < clips_ref.len() {
                    let clip_path = &clips_ref[i];
                    let cname = fp_cli::title_of(clip_path);
                    let outcome = match analyze_clip(clip_path) {
                        Err(e) => ClipOutcome {
                            verdict: format!("{cname}: ERROR {e}"),
                            cand_lines: Vec::new(),
                            first_fps: Vec::new(),
                        },
                        Ok(clip) => {
                            let ranked = fp_core::rank_matches(db_ref, &clip.fingerprints);
                            let cand_lines = ranked
                                .iter()
                                .take(5)
                                .map(|cand| {
                                    format!(
                                        "  cand song={} \"{}\" offset_ms={:.0} score={} runner_up={}",
                                        cand.song_id,
                                        name_for(names_ref, cand.song_id),
                                        cand.offset_ms(),
                                        cand.score,
                                        cand.runner_up
                                    )
                                })
                                .collect();
                            let verdict = match fp_core::match_clip(db_ref, &clip.fingerprints) {
                                Some(m) => format!(
                                    "{cname}: MATCH song={} \"{}\" offset_ms={:.0} score={} runner_up={}",
                                    m.song_id,
                                    name_for(names_ref, m.song_id),
                                    m.offset_ms(),
                                    m.score,
                                    m.runner_up
                                ),
                                None => match ranked.first() {
                                    Some(b) => format!(
                                        "{cname}: NO MATCH (best song={} \"{}\" offset_ms={:.0} score={} runner_up={})",
                                        b.song_id,
                                        name_for(names_ref, b.song_id),
                                        b.offset_ms(),
                                        b.score,
                                        b.runner_up
                                    ),
                                    None => format!("{cname}: NO MATCH (no hits)"),
                                },
                            };
                            ClipOutcome {
                                verdict,
                                cand_lines,
                                first_fps: if i == 0 { clip.fingerprints } else { Vec::new() },
                            }
                        }
                    };
                    if tx.send((i, outcome)).is_err() {
                        break;
                    }
                    i += n_clip_workers;
                }
            });
        }
    });
    drop(tx);
    let mut outcomes: Vec<Option<ClipOutcome>> = (0..clips.len()).map(|_| None).collect();
    for (i, outcome) in rx {
        outcomes[i] = Some(outcome);
    }
    // redb lookup p95 (benchmark): measured once, on the first clip's
    // hashes, before printing verdicts.
    if let Some(Some(first)) = outcomes.first() {
        if !first.first_fps.is_empty() {
            let mut durs_us: Vec<f64> = Vec::new();
            for &(h, _) in first.first_fps.iter().take(2000) {
                let t = Instant::now();
                let _ = store.lookup_postings(h);
                durs_us.push(t.elapsed().as_secs_f64() * 1e6);
            }
            durs_us.sort_by(|a, b| a.partial_cmp(b).unwrap());
            if let Some(&p95) = durs_us.get((durs_us.len() as f64 * 0.95) as usize) {
                println!(
                    "redb lookup p95: {p95:.0} \u{b5}s over {} hashes",
                    durs_us.len()
                );
            }
        }
    }
    for outcome in outcomes.into_iter().flatten() {
        for line in outcome.cand_lines {
            eprintln!("{line}");
        }
        println!("{}", outcome.verdict);
    }
}
