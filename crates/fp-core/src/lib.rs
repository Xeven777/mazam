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
/// Lowest bin Fn2 may pick (experiment knob, Item 44): bins below this
/// are ignored on both index and query sides. Measured survival through
/// a speaker path: bins <15 survive at 10–18%, bins ≥30 at ~90%.
pub const BAND_FLOOR_BIN: usize = 15;
/// Use local-contrast 2D peak picking instead of band argmax (Item 44).
pub const USE_LOCAL_PEAKS: bool = true;
/// Local-contrast threshold (log-magnitude above local background) for
/// `peaks_local`. ~0.7 ≈ 2× above surroundings.
pub const LOCAL_CONTRAST_MIN: f32 = 1.3;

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
    if USE_LOCAL_PEAKS {
        return peaks_local(spec);
    }
    peaks_band(spec, threshold_multiplier)
}

/// Original Fn2: loudest bin per log band (clipped at BAND_FLOOR_BIN),
/// dynamic average threshold. Kept for A/B tests and as fallback.
fn peaks_band(spec: &[Vec<f32>], threshold_multiplier: f32) -> Vec<Peak> {
    let mut out = Vec::new();
    for (frame_idx, frame) in spec.iter().enumerate() {
        // Loudest bin per band: (bin, magnitude)
        let mut band_peaks: Vec<(usize, f32)> = Vec::with_capacity(BANDS.len());
        for &(start, end) in &BANDS {
            let start = start.max(BAND_FLOOR_BIN);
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

/// Local-contrast 2D peak picking (Item 44 experiment): a bin is a peak
/// when it is a local maximum (±3 bins × ±2 frames) in magnitude AND its
/// log-magnitude stands out from the local frequency background
/// (bins ±4..=8 away, same frame) by at least LOCAL_CONTRAST_MIN.
/// Peaks that merely win a wide band by raw magnitude (fragile under EQ
/// tilt) are replaced by peaks that stand out from their surroundings.
/// `threshold_multiplier` is ignored in this mode.
fn peaks_local(spec: &[Vec<f32>]) -> Vec<Peak> {
    let mut out = Vec::new();
    let lo = BAND_FLOOR_BIN.max(2);
    for (f, frame) in spec.iter().enumerate() {
        let end = frame.len().min(465);
        for b in lo..end {
            let mag = frame[b];
            if mag <= 0.0 {
                continue;
            }
            // Local maximum in ±3 bins × ±2 frames (directional tie-break
            // so plateaus emit once).
            let mut is_max = true;
            'neighbors: for df in -2i64..=2 {
                for db in -3i64..=3 {
                    if df == 0 && db == 0 {
                        continue;
                    }
                    let (ff, bb) = (f as i64 + df, b as i64 + db);
                    if ff < 0 || bb < 2 || ff as usize >= spec.len() || bb as usize >= spec[ff as usize].len() {
                        continue;
                    }
                    let other = spec[ff as usize][bb as usize];
                    if other > mag || (other == mag && (ff < f as i64 || (ff == f as i64 && bb < b as i64))) {
                        is_max = false;
                        break 'neighbors;
                    }
                }
            }
            if !is_max {
                continue;
            }
            // Contrast vs local frequency background (same frame).
            let (mut sum, mut cnt) = (0.0f32, 0u32);
            for bb in (b.saturating_sub(8))..=(b + 8).min(end - 1) {
                if bb.abs_diff(b) >= 4 {
                    sum += (frame[bb] + 1e-9).ln();
                    cnt += 1;
                }
            }
            if cnt == 0 {
                continue;
            }
            if (mag + 1e-9).ln() - sum / cnt as f32 >= LOCAL_CONTRAST_MIN {
                out.push(Peak { frame: f as u32, bin: b as u16, magnitude: mag });
            }
        }
    }
    out
}

/// How many future peaks each anchor links to (video: 5).
pub const TARGETS_PER_ANCHOR: usize = 5;
/// Windowed target zone (Item 44 experiment): instead of the next 5
/// peaks (97% land within Δ≤3), pick the strongest peak in each Δ
/// window so hashes carry spread-out timing information.
pub const WINDOWED_TARGETS: bool = false;
pub const TARGET_WINDOWS: [(u32, u32); 4] = [(3, 8), (9, 16), (17, 32), (33, 64)];
/// Target zone: how far ahead (in frames) a target may be. 64 frames ≈ 3 s.
pub const MAX_DELTA: u32 = 64;

/// Pack one anchor→target link into a u64 (2-peak mode):
/// `anchor_bin (12 bits) | target_bin (12) | delta_frames (12)`.
pub fn pack_hash(anchor_bin: u16, target_bin: u16, delta: u32) -> u64 {
    ((anchor_bin as u64) << 24) | ((target_bin as u64) << 12) | (delta as u64)
}

/// Pack an anchor→target→target triplet into a u64 (3-peak mode):
/// `anchor (10 bits) | t1 (10) | t2 (10) | delta1 (9) | delta2 (9)` = 48 bits.
/// Bins max at 465 (< 1024) and deltas at 64 (< 512), so this fits easily.
pub fn pack_hash3(anchor_bin: u16, t1_bin: u16, t2_bin: u16, delta1: u32, delta2: u32) -> u64 {
    ((anchor_bin as u64) << 38)
        | ((t1_bin as u64) << 28)
        | ((t2_bin as u64) << 18)
        | ((delta1 as u64) << 9)
        | (delta2 as u64)
}

/// How many future peaks each anchor links to in 3-peak mode.
pub const TARGETS_3PEAK: usize = 3;

/// Fn3: peaks -> fingerprints `(hash, anchor_frame)` pairs.
/// Peaks must be in frame order (Fn2's output is). No absolute time in
/// the hash — the same passage anywhere hashes identically; position
/// rides along separately as anchor_frame.
///
/// 2-peak mode: anchor + each of the next TARGETS_PER_ANCHOR peaks
/// within MAX_DELTA frames, pairwise `(anchor, target, delta)` hashes.
/// 3-peak mode: anchor + the next TARGETS_3PEAK peaks, emitting every
/// pair among them as a triplet hash — far fewer collisions on
/// repetitive material (shared beats), at the cost of needing at
/// least 2 surviving targets per anchor.
/// Windowed pairing for one anchor: strongest target in each Δ window
/// (spreads timing info instead of collapsing to the next 1–3 frames).
fn fingerprints_windowed_anchor(anchor: &Peak, targets: &[(u16, u32, f32)]) -> Vec<(u64, u32)> {
    let mut out = Vec::new();
    for &(lo, hi) in &TARGET_WINDOWS {
        if let Some(t) = targets
            .iter()
            .filter(|&&(_, d, _)| d >= lo && d <= hi)
            .max_by(|a, b| a.2.partial_cmp(&b.2).unwrap_or(std::cmp::Ordering::Equal))
        {
            out.push((pack_hash(anchor.bin, t.0, t.1), anchor.frame));
        }
    }
    out
}

pub fn fingerprints_with(peaks: &[Peak], three_peak: bool) -> Vec<(u64, u32)> {
    let mut out = Vec::new();
    for (i, anchor) in peaks.iter().enumerate() {
        // Collect this anchor's targets in the zone, in order.
        let limit = if three_peak {
            TARGETS_3PEAK
        } else if WINDOWED_TARGETS {
            usize::MAX // windowed mode scans the whole zone, picks per window
        } else {
            TARGETS_PER_ANCHOR
        };
        let mut targets: Vec<(u16, u32, f32)> = Vec::with_capacity(limit.min(64));
        for target in &peaks[i + 1..] {
            if targets.len() == limit {
                break;
            }
            let delta = target.frame.wrapping_sub(anchor.frame);
            if delta == 0 {
                continue; // same frame, different band — not a time link
            }
            if delta > MAX_DELTA {
                break; // peaks are frame-ordered: nothing later is closer
            }
            targets.push((target.bin, delta, target.magnitude));
        }
        if three_peak {
            for a in 0..targets.len() {
                for b in a + 1..targets.len() {
                    out.push((
                        pack_hash3(anchor.bin, targets[a].0, targets[b].0, targets[a].1, targets[b].1),
                        anchor.frame,
                    ));
                }
            }
        } else if WINDOWED_TARGETS {
            out.extend(fingerprints_windowed_anchor(anchor, &targets));
        } else {
            for &(bin, delta, _) in &targets {
                out.push((pack_hash(anchor.bin, bin, delta), anchor.frame));
            }
        }
    }
    out
}

/// Fn3 default: 2-peak hashing. 3-peak mode (`fingerprints_with(p, true)`,
/// Item 40) measured worse on speaker-simulated torture clips (song
/// 5/15 vs 9/15): a triplet needs all 3 notes to survive the EQ/room
/// chain, a pair only 2. Kept as a toggle; revisit if peak robustness
/// (Item 44/46) improves survival rates.
pub fn fingerprints(peaks: &[Peak]) -> Vec<(u64, u32)> {
    fingerprints_with(peaks, false)
}

/// Sample offsets (all < HOP) at which query audio is additionally
/// analyzed for fingerprinting (Item 44 experiment). A clip starting
/// between hop boundaries otherwise puts peaks on different frames than
/// the indexed song; shifted analyses recover many of those hashes.
/// Indexing always uses offset 0 only.
pub const QUERY_OFFSETS: &[usize] = &[0, 128, 256, 384];

/// Fingerprints for query audio at several sub-hop offsets, merged.
/// Anchor frames stay in the original sample timeline's frame numbering
/// (offsets < HOP, so shifted frames differ by at most one from the
/// unshifted analysis — exactly the jitter diversity we want).
pub fn fingerprints_at_offsets(samples: &[f32], offsets: &[usize]) -> Vec<(u64, u32)> {
    let mut out = Vec::new();
    for &off in offsets {
        if off >= samples.len() {
            continue;
        }
        let spec = spectrogram(&samples[off..]);
        let peaks = peaks(&spec, 1.0);
        out.extend(fingerprints(&peaks));
    }
    out
}

/// Minimum RMS level for signal to be considered (about -54 dBFS).
/// Below this the buffer is silence/room hiss, never a match attempt.
pub const MIN_RMS: f32 = 0.002;
/// Minimum median peak/mean bin-magnitude ratio for signal. Calibrated
/// on measured frames: white hiss ~2.8, real music 13.7–58 (sine ~227).
/// (Spectral flatness was tried first and calibrated out: dense EDM
/// sits at 0.38–0.60 vs hiss 0.85 — too close to threshold safely.)
pub const MIN_PEAK_RATIO: f32 = 8.0;

/// Root-mean-square level of mono samples.
pub fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
}

/// Peakiness of one spectrogram frame's ~20 Hz–5 kHz bins:
/// loudest bin / average bin. Flat noise ~3, tonal music ≫ 10.
fn peak_ratio(frame: &[f32]) -> f32 {
    let end = frame.len().min(465);
    if end <= 2 {
        return 0.0;
    }
    let bins = &frame[2..end];
    let mean = bins.iter().sum::<f32>() / bins.len() as f32;
    if mean <= 0.0 {
        return 0.0;
    }
    bins.iter().copied().fold(0.0f32, f32::max) / mean
}

/// True when the spectrogram looks like signal rather than flat noise:
/// median per-frame peak ratio at or above MIN_PEAK_RATIO.
pub fn signal_in_spectrogram(spec: &[Vec<f32>]) -> bool {
    if spec.is_empty() {
        return false;
    }
    let mut ratios: Vec<f32> = spec.iter().map(|f| peak_ratio(f)).collect();
    ratios.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    ratios[ratios.len() / 2] >= MIN_PEAK_RATIO
}

/// Voice/music activity gate for raw mono samples @SAMPLE_RATE:
/// loud enough (RMS) AND spectrally peaky (not hiss). Used by the WS
/// matcher to ignore room noise before a song starts (Item 48).
pub fn has_signal(samples: &[f32]) -> bool {
    samples.len() >= WINDOW
        && rms(samples) >= MIN_RMS
        && signal_in_spectrogram(&spectrogram(samples))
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

/// Minimum histogram score for a match to be believed at all.
/// (Scores are integral vote counts carried as f64 for now.)
pub const MIN_MATCH_SCORE: f64 = 10.0;
/// The winner's score must be at least this many times the runner-up
/// song's. Re-swept under local-peak config on 160-song torture with
/// 35 negatives (34 held-out clips + silence): 1.15 false-accepted
/// 6/35, 1.3 and 1.5 perfect (160/160 clean+speaker, 0 false), 2.0
/// drops speaker to 158/160. Shipped 1.5 for headroom (see plan.md log).
pub const MIN_WIN_MARGIN: f64 = 1.5;
/// Probe ±1 variants of each query hash (anchor bin, target bin, Δ)
/// in the matcher (Item 44 experiment). Helps when EQ/room shifts a
/// peak by one bin; costs extra rival votes, so it is measured, not assumed.
pub const FUZZY_LOOKUP: bool = false;

/// One candidate from the matcher: a song, the clip's position inside it,
/// and how many clip fingerprints agree on that alignment (`score`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Match {
    pub song_id: u32,
    /// song_frame − clip_frame for the winning alignment, in frames.
    pub offset_frames: i64,
    pub score: f64,
    /// Best score of any *other song* — the bar cleared. Same-song bins
    /// never count: vote smear (±frames) and repeated choruses at other
    /// offsets are the same song, not rivals (Gate-A torture test, Item 15).
    pub runner_up: f64,
}

impl Match {
    /// Offset in milliseconds: frames × hop × 1000 / sample_rate.
    pub fn offset_ms(&self) -> f64 {
        self.offset_frames as f64 * HOP as f64 * 1000.0 / SAMPLE_RATE as f64
    }
}

/// The matcher (O(total hits)): tally `delta = song_frame − clip_frame`
/// per song into an exact-delta histogram. A true match piles many
/// fingerprints onto one delta; random collisions scatter.
///
/// Two Item-45 upgrades were measured on speaker-simulated torture
/// clips and rejected: rarity weighting (1/df votes: no gain over
/// unweighted at equal margin) and ±2-frame delta pooling (boosts
/// diffuse rival votes up to 5x, hurting clean accuracy). The shipped
/// lever is the acceptance margin (see MIN_WIN_MARGIN).
///
/// Returns every candidate with a nonzero score, best first.
/// Original hash plus ±1-bin/Δ neighbours (2-peak packing only;
/// 3-peak hashes fall outside the plausible ranges and get no variants).
fn fuzzy_probes(hash: u64) -> Vec<u64> {
    let mut probes = vec![hash];
    let (a, t, d) = ((hash >> 24) & 0xFFF, (hash >> 12) & 0xFFF, hash & 0xFFF);
    if a <= 600 && t <= 600 && (1..=64).contains(&d) {
        let p = |a: u64, t: u64, d: u64| pack_hash(a as u16, t as u16, d as u32);
        if a > 0 { probes.push(p(a - 1, t, d)); }
        probes.push(p(a + 1, t, d));
        if t > 0 { probes.push(p(a, t - 1, d)); }
        probes.push(p(a, t + 1, d));
        if d > 1 { probes.push(p(a, t, d - 1)); }
        probes.push(p(a, t, d + 1));
    }
    probes
}

pub fn rank_matches(db: &FingerprintDb, clip: &[(u64, u32)]) -> Vec<Match> {
    use std::collections::HashMap;
    let mut hist: HashMap<(u32, i64), f64> = HashMap::new();
    for &(hash, clip_frame) in clip {
        let probes: Vec<u64> = if FUZZY_LOOKUP { fuzzy_probes(hash) } else { vec![hash] };
        for probe in probes {
            for &(song_id, song_frame) in db.lookup(probe) {
                let delta = song_frame as i64 - clip_frame as i64;
                *hist.entry((song_id, delta)).or_insert(0.0) += 1.0;
            }
        }
    }
    // Best score per song, then the top two songs: that is the only
    // rivalry that matters. Same-song bins (smear, repeated choruses at
    // far deltas) are ignored for runner_up.
    let mut song_best: HashMap<u32, f64> = HashMap::new();
    for (&(song_id, _), &score) in &hist {
        let e = song_best.entry(song_id).or_insert(0.0);
        *e = e.max(score);
    }
    let mut top_songs: Vec<(u32, f64)> = song_best.into_iter().collect();
    top_songs.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    let (top_song, top_score) = top_songs.first().copied().unwrap_or((0, 0.0));
    let second_score = top_songs.get(1).map(|&(_, sc)| sc).unwrap_or(0.0);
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
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.song_id.cmp(&b.song_id))
            .then(a.offset_frames.cmp(&b.offset_frames))
    });
    ranked.retain(|m| m.score > 0.0);
    ranked
}

/// Best match, or `None` when the evidence is too weak to believe:
/// score below MIN_MATCH_SCORE, or not MIN_WIN_MARGIN× the best
/// *other song* (silence, unknown songs, and cross-song ties land here;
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
        // BAND_FLOOR_BIN=15 clips the first two bands away; remaining
        // winners: 10 (bin16), 3 (41), 8 (100), 4 (200) -> avg 6.25,
        // 1.0x keeps 10 and 8.
        let spec = vec![frame_with(&[
            (16, 10.0),
            (20, 2.0),
            (41, 3.0),
            (100, 8.0),
            (200, 4.0),
        ])];
        let got: Vec<u16> = peaks_band(&spec, 1.0).iter().map(|p| p.bin).collect();
        assert_eq!(got, vec![16, 100]);
    }

    #[test]
    fn zero_multiplier_keeps_every_band_winner() {
        let spec = vec![frame_with(&[
            (16, 10.0),
            (20, 2.0),
            (41, 3.0),
            (100, 8.0),
            (200, 4.0),
        ])];
        assert_eq!(peaks_band(&spec, 0.0).len(), 4);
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
    fn pack_hash3_layout() {
        assert_eq!(
            pack_hash3(41, 100, 200, 2, 5),
            (41u64 << 38) | (100u64 << 28) | (200u64 << 18) | (2u64 << 9) | 5
        );
    }

    #[test]
    fn fingerprints_3peak_link_anchor_to_target_pairs() {
        let peaks = vec![pk(0, 41), pk(2, 100), pk(5, 200), pk(100, 41)];
        // Default is 3-peak: anchor 41@0 has two in-zone targets (100@2,
        // 200@5) forming one triplet. Anchor 100@2 has only one target
        // (no pair); 200@5 -> 41@100 is Δ95, outside the zone.
        assert_eq!(
            fingerprints_with(&peaks, true),
            vec![(pack_hash3(41, 100, 200, 2, 5), 0)]
        );
        // 2-peak mode is still available via the toggle.
        assert_eq!(
            fingerprints_with(&peaks, false),
            vec![
                (pack_hash(41, 100, 2), 0),
                (pack_hash(41, 200, 5), 0),
                (pack_hash(100, 200, 3), 2),
            ]
        );
    }

    #[test]
    fn at_most_three_targets_per_anchor_3peak() {
        let mut peaks = vec![pk(0, 10)];
        peaks.extend((1..=7).map(|f| pk(f, 19 + f as u16))); // bins 20..=26
        let got = fingerprints_with(&peaks, true);
        let from_anchor_0: Vec<u64> = got
            .iter()
            .filter(|&&(_, frame)| frame == 0)
            .map(|&(h, _)| h)
            .collect();
        // First 3 targets (20@1, 21@2, 22@3) form 3 pairs; later ones ignored.
        assert_eq!(from_anchor_0.len(), 3);
        assert!(from_anchor_0.contains(&pack_hash3(10, 20, 21, 1, 2)));
        assert!(!from_anchor_0.contains(&pack_hash3(10, 20, 23, 1, 4)));
    }

    #[test]
    fn delta_zone_boundary_is_64_frames_3peak() {
        let inside = fingerprints_with(&[pk(0, 41), pk(64, 100), pk(64, 200)], true);
        assert_eq!(inside, vec![(pack_hash3(41, 100, 200, 64, 64), 0)]);
        let outside = fingerprints_with(&[pk(0, 41), pk(65, 100), pk(65, 200)], true);
        assert!(outside.is_empty());
        // A single in-zone target forms no triplet.
        assert!(fingerprints_with(&[pk(0, 41), pk(64, 100)], true).is_empty());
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
        // Band mode (deterministic): pure tone -> bin 41 every frame, so
        // the (41,41,41, Δ=1,2) triplet exists at frame 0.
        let got = fingerprints_with(&peaks_band(&spec, 1.0), true);
        assert!(!got.is_empty());
        assert!(got.iter().any(|&(h, _)| h == pack_hash3(41, 41, 41, 1, 2)), "{got:?}");
        // Shipped default pipeline (local peaks + 2-peak) also fingerprintable.
        assert!(!fingerprints(&peaks(&spec, 1.0)).is_empty());
    }

    fn lcg_noise(amp: f32, n: usize, seed: u64) -> Vec<f32> {
        let mut state = seed;
        (0..n)
            .map(|_| {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                (((state >> 33) % 2000) as f32 / 1000.0 - 1.0) * amp
            })
            .collect()
    }

    #[test]
    fn vad_passes_tonal_music() {
        let mut mixed: Vec<f32> = sine(440.0, 1.0)
            .iter()
            .zip(sine(880.0, 1.0).iter().zip(sine(1320.0, 1.0).iter()))
            .map(|(a, (b, c))| 0.5 * a + 0.25 * b + 0.12 * c)
            .collect();
        assert!(has_signal(&mixed));
        // Music plus a little hiss still passes.
        let noise = lcg_noise(0.05, mixed.len(), 42);
        for (s, n) in mixed.iter_mut().zip(&noise) {
            *s += n;
        }
        assert!(has_signal(&mixed));
    }

    #[test]
    fn vad_rejects_loud_hiss() {
        let hiss = lcg_noise(0.3, SAMPLE_RATE as usize, 7);
        assert!(rms(&hiss) >= MIN_RMS, "hiss is loud: RMS gate alone would pass it");
        assert!(!has_signal(&hiss), "but peak-ratio gate must reject it");
    }

    #[test]
    fn vad_rejects_silence_and_quiet_tone() {
        assert!(!has_signal(&vec![0.0; SAMPLE_RATE as usize]));
        let quiet: Vec<f32> = sine(440.0, 1.0).iter().map(|s| s * 0.001).collect();
        assert!(rms(&quiet) < MIN_RMS);
        assert!(!has_signal(&quiet));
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
    fn windowed_anchor_picks_strongest_per_window() {
        let anchor = pk(0, 41);
        let targets = [(50, 1, 9.0), (60, 2, 8.0), (70, 10, 1.0), (75, 12, 5.0), (80, 40, 1.0)];
        // Δ1,2 fall in no window; 9–16 picks strongest (75@12, mag 5 > 1);
        // 33–64 picks 80@40.
        assert_eq!(
            fingerprints_windowed_anchor(&anchor, &targets),
            vec![(pack_hash(41, 75, 12), 0), (pack_hash(41, 80, 40), 0)]
        );
    }

    #[test]
    fn local_peaks_find_sine_bin41() {
        let spec = spectrogram(&sine(440.0, 1.0));
        let got = peaks_local(&spec);
        assert!(got.iter().any(|p| p.frame == 0 && (40..=42).contains(&p.bin)), "{got:?}");
        assert!(got.len() < 200, "local peaks should be sparse, got {}", got.len());
    }

    #[test]
    fn offsets_merge_fingerprints() {
        let samples = sine(440.0, 1.0);
        let plain = fingerprints(&peaks(&spectrogram(&samples), 1.0));
        assert_eq!(fingerprints_at_offsets(&samples, &[0]).len(), plain.len());
        assert!(fingerprints_at_offsets(&samples, &[0, 256]).len() >= plain.len());
    }

    #[test]
    fn fuzzy_probes_include_neighbors() {
        let probes = fuzzy_probes(pack_hash(41, 100, 2));
        assert_eq!(probes.len(), 7);
        assert!(probes.contains(&pack_hash(42, 100, 2)));
        assert!(probes.contains(&pack_hash(41, 99, 2)));
        assert!(probes.contains(&pack_hash(41, 100, 3)));
        // 3-peak hashes fall outside plausible 2-peak ranges: no variants.
        assert_eq!(fuzzy_probes(pack_hash3(41, 100, 200, 2, 5)).len(), 1);
    }

    #[test]
    fn matcher_finds_the_aligned_song() {
        let (db, clip) = handcrafted_db_and_clip();
        let ranked = rank_matches(&db, &clip);
        assert_eq!(ranked[0].song_id, 1);
        // Clustering pools ±2 frames, so the argmax may sit on a neighbor.
        assert!((ranked[0].offset_frames - 100).abs() <= 2, "{}", ranked[0].offset_frames);
        assert_eq!(ranked[0].score, 20.0);
        assert_eq!(ranked[0].runner_up, 1.0);
        let best = match_clip(&db, &clip).expect("20 vs 1 is a clear win");
        assert_eq!(best.song_id, 1);
        assert!((best.offset_ms() - 4644.0).abs() < 100.0, "{}", best.offset_ms());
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
        assert_eq!(best.runner_up, 1.0);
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
        assert_eq!(best.runner_up, 3.0); // song 2's best, not the 15-spike repeat
    }

    #[test]
    fn matcher_rejects_close_second_song() {
        // Unknown-song shape from Item 15: winner 20, other song 18 -> reject
        // (ratio 1.11 < MIN_WIN_MARGIN 1.3).
        let mut db = FingerprintDb::new();
        db.add_song(1, &(1000..1020).map(|h| (h, 100)).collect::<Vec<_>>());
        db.add_song(2, &(2000..2018).map(|h| (h, 40)).collect::<Vec<_>>());
        let mut clip: Vec<(u64, u32)> = (1000..1020).map(|h| (h, 0)).collect();
        clip.extend((2000..2018).map(|h| (h, 0)));
        assert!(match_clip(&db, &clip).is_none());
    }

    // NOTE: rarity weighting and ±2 delta pooling were implemented and
    // measured on speaker-simulated torture clips (scripts/torture.py),
    // then intentionally not shipped: rarity gave no gain over
    // unweighted at equal margin, pooling boosted diffuse rivals and
    // hurt clean accuracy. See rank_matches docs.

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
        assert_eq!(hit.song_id, 1);
        assert!((hit.offset_frames - 150).abs() <= 2, "offset {}", hit.offset_frames);

        let damaged: Vec<Peak> = shifted(&song1[150..190], 150)
            .into_iter()
            .enumerate()
            .filter(|(i, _)| i % 5 != 0) // drop every 5th peak
            .map(|(_, p)| p)
            .collect();
        let hit = match_clip(&db, &fingerprints(&damaged)).expect("damaged slice");
        assert_eq!(hit.song_id, 1);
        assert!((hit.offset_frames - 150).abs() <= 2, "offset {}", hit.offset_frames);

        let unknown = fingerprints(&lcg_peaks(777, 180));
        assert!(match_clip(&db, &unknown).is_none());
    }
}
