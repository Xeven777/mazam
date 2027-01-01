use realfft::RealFftPlanner;
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{
    Async, FixedAsync, Resampler, SincInterpolationParameters, SincInterpolationType,
    WindowFunction,
};

pub const SAMPLE_RATE: u32 = 11_025;
pub const WINDOW: usize = 1024;
pub const HOP: usize = 512;
pub const NUM_BINS: usize = WINDOW / 2 + 1;

/// Resample mono samples from `input_rate` to SAMPLE_RATE (11025 Hz).
/// Sinc lowpass (rubato) removes pitches above the new Nyquist limit
/// (~5.5 kHz) *before* dropping samples, so they vanish instead of
/// folding back as fake low pitches (aliasing).
pub fn resample_to_11025(samples: &[f32], input_rate: u32) -> Vec<f32> {
    if samples.is_empty() || input_rate == 0 || input_rate == SAMPLE_RATE {
        return samples.to_vec();
    }
    let ratio = SAMPLE_RATE as f64 / input_rate as f64;
    let params = SincInterpolationParameters::new(128, WindowFunction::Blackman2)
        .oversampling_factor(256)
        .interpolation(SincInterpolationType::Quadratic);
    let mut resampler =
        Async::<f32>::new_sinc(ratio, 1.1, &params, 1024, 1, FixedAsync::Input)
            .expect("valid resample parameters");
    let input = InterleavedSlice::new(samples, 1, samples.len()).expect("mono buffer");
    resampler
        .process_all(&input, samples.len(), None)
        .expect("resampling whole clip")
        .take_data()
}

/// Hamming taper: 0.54 - 0.46*cos(2πn/(N-1)), edges ≈ 0.08.
fn hamming_window() -> Vec<f32> {
    (0..WINDOW)
        .map(|n| {
            0.54 - 0.46 * (2.0 * std::f32::consts::PI * n as f32 / (WINDOW - 1) as f32).cos()
        })
        .collect()
}

/// Fn1: mono samples @SAMPLE_RATE -> spectrogram (frames × NUM_BINS magnitudes).
/// Frame f starts at f*HOP. Fewer than WINDOW samples -> no frames.
pub fn spectrogram(samples: &[f32]) -> Vec<Vec<f32>> {
    if samples.len() < WINDOW {
        return Vec::new();
    }
    let n_frames = 1 + (samples.len() - WINDOW) / HOP;
    let window = hamming_window();

    let mut planner = RealFftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(WINDOW);
    let mut input = fft.make_input_vec();
    let mut output = fft.make_output_vec();

    (0..n_frames)
        .map(|f| {
            let start = f * HOP;
            for n in 0..WINDOW {
                input[n] = samples[start + n] * window[n];
            }
            fft.process(&mut input, &mut output)
                .expect("FFT buffers sized by planner");
            output.iter().map(|c| c.norm()).collect()
        })
        .collect()
}

/// A standout frequency in one frame. This is Fn2's output, Fn3's input.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Peak {
    pub frame: u32,
    pub bin: u16,
    pub magnitude: f32,
}

/// 6 logarithmic bands [start, end) in bins (~43 Hz to ~5 kHz).
/// Log-spaced like hearing: narrow where bass piles up, wide up high,
/// so no single band can drown the others.
pub const BANDS: [(usize, usize); 6] = [
    (4, 8),
    (8, 15),
    (15, 30),
    (30, 60),
    (60, 119),
    (119, 465),
];

/// Fn2: spectrogram -> peaks. Per frame, take the loudest bin in each
/// band, then drop peaks below `threshold_multiplier × (mean of the 6)`.
/// The video uses 1.0×; raise it to keep only the strongest standouts.
pub fn peaks(spec: &[Vec<f32>], threshold_multiplier: f32) -> Vec<Peak> {
    let mut out = Vec::new();
    for (frame_idx, frame) in spec.iter().enumerate() {
        // Loudest bin per band: (bin, magnitude)
        let mut band_peaks: Vec<(usize, f32)> = Vec::with_capacity(BANDS.len());
        for &(start, end) in &BANDS {
            let end = end.min(frame.len());
            if start >= end {
                continue;
            }
            let bin = (start..end)
                .max_by(|&a, &b| {
                    frame[a].partial_cmp(&frame[b]).unwrap_or(std::cmp::Ordering::Equal)
                })
                .unwrap();
            band_peaks.push((bin, frame[bin]));
        }
        if band_peaks.is_empty() {
            continue;
        }
        let avg = band_peaks.iter().map(|&(_, m)| m).sum::<f32>() / band_peaks.len() as f32;
        let threshold = threshold_multiplier * avg;
        for (bin, magnitude) in band_peaks {
            // magnitude > 0: silence (all-zero frame) has avg 0 and would
            // otherwise pass `>= threshold` with phantom peaks.
            if magnitude >= threshold && magnitude > 0.0 {
                out.push(Peak {
                    frame: frame_idx as u32,
                    bin: bin as u16,
                    magnitude,
                });
            }
        }
    }
    out
}

/// How many future peaks each anchor links to (video: 5).
pub const TARGETS_PER_ANCHOR: usize = 5;
/// Target zone: how far ahead (in frames) a target may be. 64 frames ≈ 3 s.
pub const MAX_DELTA: u32 = 64;

/// Pack one anchor→target link into a u64:
/// `anchor_bin (12 bits) | target_bin (12) | delta_frames (12)`.
/// Bins max at 465 and delta at 64, so 12 bits each is plenty;
/// the spare top bits are room for a future 3-peak hash.
pub fn pack_hash(anchor_bin: u16, target_bin: u16, delta: u32) -> u64 {
    ((anchor_bin as u64) << 24) | ((target_bin as u64) << 12) | (delta as u64)
}

/// Fn3: peaks -> fingerprints `(hash, anchor_frame)` pairs.
/// Each peak (the anchor) links to the next TARGETS_PER_ANCHOR peaks
/// within MAX_DELTA frames. The hash says *pitch pair + distance*,
/// never absolute time — so the same passage anywhere in a song hashes
/// identically. Absolute position rides along separately as anchor_frame.
/// Peaks must be in frame order (Fn2's output is).
pub fn fingerprints(peaks: &[Peak]) -> Vec<(u64, u32)> {
    let mut out = Vec::new();
    for (i, anchor) in peaks.iter().enumerate() {
        let mut linked = 0;
        for target in &peaks[i + 1..] {
            if linked == TARGETS_PER_ANCHOR {
                break;
            }
            let delta = target.frame.wrapping_sub(anchor.frame);
            if delta == 0 {
                continue; // same frame, different band — not a time link
            }
            if delta > MAX_DELTA {
                break; // peaks are frame-ordered: nothing later is closer
            }
            out.push((
                pack_hash(anchor.bin, target.bin, delta),
                anchor.frame,
            ));
            linked += 1;
        }
    }
    out
}

/// Item 12: in-memory index `hash -> [(song_id, anchor_frame)]`.
/// Entries accumulate — identical hashes from different songs/times are
/// collisions to keep, not overwrites (matching sorts them out later).
#[derive(Default)]
pub struct FingerprintDb {
    index: std::collections::HashMap<u64, Vec<(u32, u32)>>,
}

impl FingerprintDb {
    pub fn new() -> Self {
        Self::default()
    }

    /// Index one song's fingerprints under its id.
    pub fn add_song(&mut self, song_id: u32, song_fingerprints: &[(u64, u32)]) {
        for &(hash, anchor_frame) in song_fingerprints {
            self.add_posting(hash, song_id, anchor_frame);
        }
    }

    /// Append one `(song_id, anchor_frame)` posting for a hash
    /// (used when loading a persisted index back into memory).
    pub fn add_posting(&mut self, hash: u64, song_id: u32, anchor_frame: u32) {
        self.index.entry(hash).or_default().push((song_id, anchor_frame));
    }

    /// All `(song_id, anchor_frame)` hits for a hash (empty if unknown).
    pub fn lookup(&self, hash: u64) -> &[(u32, u32)] {
        self.index.get(&hash).map(Vec::as_slice).unwrap_or(&[])
    }
}

/// Minimum histogram spike for a match to be believed at all.
pub const MIN_MATCH_SCORE: u32 = 10;
/// The winner's spike must be at least this many times the runner-up spike.
pub const MIN_WIN_MARGIN: u32 = 2;

/// One candidate from the matcher: a song, the clip's position inside it,
/// and how many clip fingerprints agree on that alignment (`score`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Match {
    pub song_id: u32,
    /// song_frame − clip_frame for the winning alignment, in frames.
    pub offset_frames: i64,
    pub score: u32,
    /// Best spike of any *other song* — the bar cleared. Same-song bins
    /// never count: vote smear (±frames) and repeated choruses at other
    /// offsets are the same song, not rivals (Gate-A torture test, Item 15).
    pub runner_up: u32,
}

impl Match {
    /// Offset in milliseconds: frames × hop × 1000 / sample_rate.
    pub fn offset_ms(&self) -> f64 {
        self.offset_frames as f64 * HOP as f64 * 1000.0 / SAMPLE_RATE as f64
    }
}

/// The matcher (O(total hits)): tally `delta = song_frame − clip_frame`
/// per song into a histogram. A true match piles many fingerprints onto
/// one delta; random collisions scatter. Returns every candidate with a
/// nonzero spike, best first.
pub fn rank_matches(db: &FingerprintDb, clip: &[(u64, u32)]) -> Vec<Match> {
    use std::collections::HashMap;
    let mut hist: HashMap<(u32, i64), u32> = HashMap::new();
    for &(hash, clip_frame) in clip {
        for &(song_id, song_frame) in db.lookup(hash) {
            let delta = song_frame as i64 - clip_frame as i64;
            *hist.entry((song_id, delta)).or_insert(0) += 1;
        }
    }
    // Best spike per song, then the top two songs: that is the only
    // rivalry that matters. Same-song bins (smear around the true delta,
    // repeated choruses at far deltas) are ignored for runner_up.
    let mut song_best: HashMap<u32, u32> = HashMap::new();
    for (&(song_id, _), &score) in &hist {
        let e = song_best.entry(song_id).or_insert(0);
        *e = (*e).max(score);
    }
    let mut top_songs: Vec<(u32, u32)> = song_best.into_iter().collect();
    top_songs.sort_by(|a, b| b.1.cmp(&a.1));
    let (top_song, top_score) = top_songs.first().copied().unwrap_or((0, 0));
    let second_score = top_songs.get(1).map(|&(_, sc)| sc).unwrap_or(0);
    let mut ranked: Vec<Match> = hist
        .into_iter()
        .map(|((song_id, delta), score)| {
            let runner_up = if song_id == top_song {
                second_score
            } else {
                top_score
            };
            Match {
                song_id,
                offset_frames: delta,
                score,
                runner_up,
            }
        })
        .collect();
    ranked.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then(a.song_id.cmp(&b.song_id))
            .then(a.offset_frames.cmp(&b.offset_frames))
    });
    ranked
}

/// Best match, or `None` when the evidence is too weak to believe:
/// spike below MIN_MATCH_SCORE, or not MIN_WIN_MARGIN× the best *other
/// song* (silence, unknown songs, and cross-song ties land here;
/// same-song repeated choruses do not block a match).
pub fn match_clip(db: &FingerprintDb, clip: &[(u64, u32)]) -> Option<Match> {
    let ranked = rank_matches(db, clip);
    let best = ranked.first()?;
    (best.score >= MIN_MATCH_SCORE && best.score >= MIN_WIN_MARGIN * best.runner_up)
        .then_some(*best)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(freq: f32, secs: f32) -> Vec<f32> {
        let n = (SAMPLE_RATE as f32 * secs) as usize;
        (0..n)
            .map(|i| (2.0 * std::f32::consts::PI * freq * i as f32 / SAMPLE_RATE as f32).sin())
            .collect()
    }

    /// One synthetic frame with a known loudest-bin per band.
    fn frame_with(peaks: &[(usize, f32)]) -> Vec<f32> {
        let mut f = vec![0.0; NUM_BINS];
        for &(bin, mag) in peaks {
            f[bin] = mag;
        }
        f
    }

    #[test]
    fn short_input_has_no_frames() {
        assert!(spectrogram(&vec![0.0; WINDOW - 1]).is_empty());
    }

    #[test]
    fn one_second_is_20_frames_of_513_bins() {
        let spec = spectrogram(&sine(440.0, 1.0));
        assert_eq!(spec.len(), 20);
        assert!(spec.iter().all(|f| f.len() == NUM_BINS));
    }

    #[test]
    fn sine_440_peaks_at_bin_41() {
        let spec = spectrogram(&sine(440.0, 1.0));
        let frame = &spec[0];
        let peak = frame
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
            .unwrap()
            .0;
        assert!((40..=42).contains(&peak), "peak bin {peak}");
        assert!(frame[41] > 5.0 * frame[10], "leakage at bin 10");
        assert!(frame[41] > 5.0 * frame[100], "leakage at bin 100");
    }

    #[test]
    fn hamming_edges_are_tapered() {
        let w = hamming_window();
        assert!((w[0] - 0.08).abs() < 1e-6);
        assert!((w[WINDOW - 1] - 0.08).abs() < 1e-6);
        assert!(w[WINDOW / 2] > 0.99);
    }

    #[test]
    fn threshold_drops_weaker_band_peaks() {
        // Band winners: 10, 1, 2, 3, 8, 4 -> avg = 4.67, 1.0x keeps 10 and 8.
        let spec = vec![frame_with(&[
            (5, 10.0),
            (10, 1.0),
            (20, 2.0),
            (41, 3.0),
            (100, 8.0),
            (200, 4.0),
        ])];
        let got: Vec<u16> = peaks(&spec, 1.0).iter().map(|p| p.bin).collect();
        assert_eq!(got, vec![5, 100]);
    }

    #[test]
    fn zero_multiplier_keeps_every_band_winner() {
        let spec = vec![frame_with(&[
            (5, 10.0),
            (10, 1.0),
            (20, 2.0),
            (41, 3.0),
            (100, 8.0),
            (200, 4.0),
        ])];
        assert_eq!(peaks(&spec, 0.0).len(), 6);
    }

    #[test]
    fn silence_produces_no_peaks() {
        let spec = vec![vec![0.0; NUM_BINS]; 3];
        assert!(peaks(&spec, 1.0).is_empty());
    }

    #[test]
    fn peaks_carry_their_frame_index() {
        let mut spec = vec![vec![0.0; NUM_BINS]; 3];
        spec[2][41] = 5.0;
        let got = peaks(&spec, 0.0);
        // Only bin 41 is non-zero; zero-magnitude band winners are dropped.
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].frame, 2);
        assert_eq!(got[0].bin, 41);
    }

    #[test]
    fn sine_440_yields_a_bin_41_peak() {
        let spec = spectrogram(&sine(440.0, 1.0));
        let got = peaks(&spec, 1.0);
        assert!(got.iter().any(|p| (40..=42).contains(&p.bin)), "{got:?}");
    }

    fn sine_at(freq: f32, rate: u32, secs: f32) -> Vec<f32> {
        let n = (rate as f32 * secs) as usize;
        (0..n)
            .map(|i| (2.0 * std::f32::consts::PI * freq * i as f32 / rate as f32).sin())
            .collect()
    }

    #[test]
    fn resample_is_identity_at_11025() {
        let x = sine(440.0, 0.5);
        assert_eq!(resample_to_11025(&x, SAMPLE_RATE), x);
    }

    #[test]
    fn resample_44100_to_11025_keeps_440hz() {
        let out = resample_to_11025(&sine_at(440.0, 44_100, 1.0), 44_100);
        assert!((out.len() as i64 - 11_025).abs() <= 4, "len {}", out.len());
        let spec = spectrogram(&out);
        assert!(peaks(&spec, 1.0).iter().any(|p| (40..=42).contains(&p.bin)));
    }

    #[test]
    fn resample_suppresses_above_nyquist_instead_of_aliasing() {
        // 8 kHz is above the new ~5.5 kHz limit. Naive dropping of samples
        // would fold it to ~3 kHz at full loudness; sinc lowpass must kill it.
        let out_8k = resample_to_11025(&sine_at(8_000.0, 44_100, 1.0), 44_100);
        let out_440 = resample_to_11025(&sine_at(440.0, 44_100, 1.0), 44_100);
        let max440 = spectrogram(&out_440)[10].iter().copied().fold(0.0f32, f32::max);
        let max8k = spectrogram(&out_8k)[10].iter().copied().fold(0.0f32, f32::max);
        assert!(max8k < 0.1 * max440, "8kHz residue {max8k} vs 440Hz {max440}");
    }

    fn pk(frame: u32, bin: u16) -> Peak {
        Peak {
            frame,
            bin,
            magnitude: 1.0,
        }
    }

    #[test]
    fn pack_hash_layout() {
        assert_eq!(pack_hash(41, 200, 10), (41u64 << 24) | (200u64 << 12) | 10);
    }

    #[test]
    fn fingerprints_link_anchor_to_nearby_targets() {
        let peaks = vec![pk(0, 41), pk(2, 100), pk(5, 200), pk(100, 41)];
        let got = fingerprints(&peaks);
        // 41@0 -> 100@2 (Δ2), 200@5 (Δ5); 100@2 -> 200@5 (Δ3);
        // 200@5 -> 41@100 is Δ95, outside the zone; 41@100 has no future.
        assert_eq!(
            got,
            vec![
                (pack_hash(41, 100, 2), 0),
                (pack_hash(41, 200, 5), 0),
                (pack_hash(100, 200, 3), 2),
            ]
        );
    }

    #[test]
    fn at_most_five_targets_per_anchor() {
        let mut peaks = vec![pk(0, 10)];
        peaks.extend((1..=7).map(|f| pk(f, 19 + f as u16))); // bins 20..=26
        let got = fingerprints(&peaks);
        let from_anchor_0: Vec<u64> = got
            .iter()
            .filter(|&&(_, frame)| frame == 0)
            .map(|&(h, _)| h)
            .collect();
        assert_eq!(from_anchor_0.len(), TARGETS_PER_ANCHOR);
        assert!(from_anchor_0.contains(&pack_hash(10, 24, 5))); // 5th target kept
        assert!(!from_anchor_0.contains(&pack_hash(10, 25, 6))); // 6th dropped
    }

    #[test]
    fn delta_zone_boundary_is_64_frames() {
        let inside = fingerprints(&[pk(0, 41), pk(64, 100)]);
        assert_eq!(inside, vec![(pack_hash(41, 100, 64), 0)]);
        let outside = fingerprints(&[pk(0, 41), pk(65, 100)]);
        assert!(outside.is_empty());
    }

    #[test]
    fn same_passage_anywhere_gives_same_hashes() {
        // The property recognition depends on: absolute time shifts,
        // pitch-pair + distance hashes don't.
        let song = fingerprints(&[pk(1000, 41), pk(1002, 100), pk(1007, 200)]);
        let clip = fingerprints(&[pk(0, 41), pk(2, 100), pk(7, 200)]);
        let hashes = |v: &[(u64, u32)]| {
            let mut h: Vec<u64> = v.iter().map(|&(hash, _)| hash).collect();
            h.sort_unstable();
            h
        };
        assert_eq!(hashes(&song), hashes(&clip));
        assert!(song.iter().all(|&(_, f)| f == 1000 || f == 1002));
    }

    #[test]
    fn db_keeps_collisions_across_songs_and_times() {
        let h = pack_hash(41, 100, 2);
        let mut db = FingerprintDb::new();
        db.add_song(1, &[(h, 10), (h, 20)]);
        db.add_song(2, &[(h, 5)]);
        assert_eq!(db.lookup(h), [(1, 10), (1, 20), (2, 5)]);
        assert!(db.lookup(pack_hash(1, 2, 3)).is_empty());
    }

    #[test]
    fn sine_end_to_end_produces_fingerprints() {
        let spec = spectrogram(&sine(440.0, 1.0));
        let got = fingerprints(&peaks(&spec, 1.0));
        assert!(!got.is_empty());
        // Pure tone: same bin linked to itself 1..=5 frames later.
        assert!(got.iter().any(|&(h, _)| h == pack_hash(41, 41, 1)), "{got:?}");
    }

    /// 20 clip fingerprints hit song 1 at delta=100; 1 stray hits song 2.
    fn handcrafted_db_and_clip() -> (FingerprintDb, Vec<(u64, u32)>) {
        let mut db = FingerprintDb::new();
        db.add_song(1, &(1000..1020).map(|h| (h, 100)).collect::<Vec<_>>());
        db.add_song(2, &[(2000, 50)]);
        let mut clip: Vec<(u64, u32)> = (1000..1020).map(|h| (h, 0)).collect();
        clip.push((2000, 0));
        (db, clip)
    }

    #[test]
    fn matcher_finds_the_aligned_song() {
        let (db, clip) = handcrafted_db_and_clip();
        let ranked = rank_matches(&db, &clip);
        assert_eq!(ranked[0].song_id, 1);
        assert_eq!(ranked[0].offset_frames, 100);
        assert_eq!(ranked[0].score, 20);
        assert_eq!(ranked[0].runner_up, 1);
        let best = match_clip(&db, &clip).expect("20 vs 1 is a clear win");
        assert_eq!(best.song_id, 1);
        assert!((best.offset_ms() - 4644.0).abs() < 1.0, "{}", best.offset_ms());
    }

    #[test]
    fn matcher_rejects_too_few_hits() {
        let mut db = FingerprintDb::new();
        db.add_song(1, &(1000..1005).map(|h| (h, 100)).collect::<Vec<_>>());
        let clip: Vec<(u64, u32)> = (1000..1005).map(|h| (h, 0)).collect();
        assert!(!rank_matches(&db, &clip).is_empty());
        assert!(match_clip(&db, &clip).is_none()); // spike 5 < MIN_MATCH_SCORE
    }

    #[test]
    fn matcher_rejects_a_tie() {
        let mut db = FingerprintDb::new();
        db.add_song(1, &(1000..1015).map(|h| (h, 100)).collect::<Vec<_>>());
        db.add_song(2, &(2000..2015).map(|h| (h, 100)).collect::<Vec<_>>());
        let mut clip: Vec<(u64, u32)> = (1000..1015).map(|h| (h, 0)).collect();
        clip.extend((2000..2015).map(|h| (h, 0)));
        assert!(match_clip(&db, &clip).is_none()); // 15 vs 15: no margin
    }

    #[test]
    fn matcher_padding_neighbors_are_not_rivals() {
        // Winner spike 20 at delta 100; same-song smear 15 at delta 101
        // must not count as runner-up (the song-2 spike of 1 does).
        let mut db = FingerprintDb::new();
        db.add_song(1, &(1000..1020).map(|h| (h, 100)).collect::<Vec<_>>());
        db.add_song(1, &(2000..2015).map(|h| (h, 101)).collect::<Vec<_>>());
        db.add_song(2, &[(3000, 7)]);
        let mut clip: Vec<(u64, u32)> = (1000..1020).map(|h| (h, 0)).collect();
        clip.extend((2000..2015).map(|h| (h, 0)));
        clip.push((3000, 0));
        let best = match_clip(&db, &clip).expect("smear is not a rival");
        assert_eq!(best.song_id, 1);
        assert_eq!(best.runner_up, 1);
    }

    #[test]
    fn matcher_repeated_chorus_same_song_is_not_a_rival() {
        // Item-15 finding: choruses repeat inside one song, scoring big
        // spikes at far offsets of the *same* song. Only other songs count.
        let mut db = FingerprintDb::new();
        db.add_song(1, &(1000..1020).map(|h| (h, 100)).collect::<Vec<_>>());
        db.add_song(1, &(2000..2015).map(|h| (h, 500)).collect::<Vec<_>>()); // chorus repeat
        db.add_song(2, &(3000..3003).map(|h| (h, 9)).collect::<Vec<_>>());
        let mut clip: Vec<(u64, u32)> = (1000..1020).map(|h| (h, 0)).collect();
        clip.extend((2000..2015).map(|h| (h, 0)));
        clip.extend((3000..3003).map(|h| (h, 0)));
        let best = match_clip(&db, &clip).expect("same-song repeat must not block");
        assert_eq!(best.song_id, 1);
        assert_eq!(best.runner_up, 3); // song 2's best, not the 15-spike repeat
    }

    #[test]
    fn matcher_rejects_close_second_song() {
        // Unknown-song shape from Item 15: winner 20, other song 15 -> reject.
        let mut db = FingerprintDb::new();
        db.add_song(1, &(1000..1020).map(|h| (h, 100)).collect::<Vec<_>>());
        db.add_song(2, &(2000..2015).map(|h| (h, 40)).collect::<Vec<_>>());
        let mut clip: Vec<(u64, u32)> = (1000..1020).map(|h| (h, 0)).collect();
        clip.extend((2000..2015).map(|h| (h, 0)));
        assert!(match_clip(&db, &clip).is_none());
    }

    #[test]
    fn matcher_empty_clip_matches_nothing() {
        let (db, _) = handcrafted_db_and_clip();
        assert!(rank_matches(&db, &[]).is_empty());
        assert!(match_clip(&db, &[]).is_none());
    }

    /// Deterministic pseudo-random melody: 1 peak per frame, LCG bins.
    fn lcg_peaks(seed: u64, n_frames: u32) -> Vec<Peak> {
        let mut state = seed;
        (0..n_frames)
            .map(|frame| {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                pk(frame, 20 + ((state >> 33) % 440) as u16)
            })
            .collect()
    }

    fn shifted(peaks: &[Peak], by: u32) -> Vec<Peak> {
        peaks.iter().map(|p| pk(p.frame - by, p.bin)).collect()
    }

    #[test]
    fn synthetic_songs_slice_and_unknown_clip() {
        // Gate-A-style torture test, synthetic edition: 3 indexed songs,
        // a clean slice, a damaged slice, and an unindexed song.
        let mut db = FingerprintDb::new();
        for (id, seed) in [(1u32, 11u64), (2, 99), (3, 12345)] {
            db.add_song(id, &fingerprints(&lcg_peaks(seed, 400)));
        }
        let song1 = lcg_peaks(11, 400);
        let clean = fingerprints(&shifted(&song1[150..190], 150));
        let hit = match_clip(&db, &clean).expect("clean slice must match");
        assert_eq!((hit.song_id, hit.offset_frames), (1, 150));

        let damaged: Vec<Peak> = shifted(&song1[150..190], 150)
            .into_iter()
            .enumerate()
            .filter(|(i, _)| i % 5 != 0) // drop every 5th peak
            .map(|(_, p)| p)
            .collect();
        let hit = match_clip(&db, &fingerprints(&damaged)).expect("damaged slice");
        assert_eq!((hit.song_id, hit.offset_frames), (1, 150));

        let unknown = fingerprints(&lcg_peaks(777, 180));
        assert!(match_clip(&db, &unknown).is_none());
    }
}
