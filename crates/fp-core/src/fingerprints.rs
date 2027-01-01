use crate::peaks::{Peak, peaks};
use crate::spectrogram::spectrogram;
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
                        pack_hash3(
                            anchor.bin,
                            targets[a].0,
                            targets[b].0,
                            targets[a].1,
                            targets[b].1,
                        ),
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

/// Extract anchor->target peak coordinate links `[anchor_frame, anchor_bin,
/// target_frame, target_bin]` for X-Ray constellation visualization, using
/// the same fan-out window (`TARGETS_PER_ANCHOR`, `MAX_DELTA`) as `fingerprints`.
pub fn fingerprint_pairs(peaks: &[Peak], max_pairs: usize) -> Vec<[u32; 4]> {
    let mut out = Vec::with_capacity(max_pairs.min(peaks.len().saturating_mul(2)));
    'outer: for (i, anchor) in peaks.iter().enumerate() {
        let mut count = 0;
        for target in &peaks[i + 1..] {
            if count >= TARGETS_PER_ANCHOR {
                break;
            }
            let delta = target.frame.wrapping_sub(anchor.frame);
            if delta == 0 {
                continue;
            }
            if delta > MAX_DELTA {
                break;
            }
            out.push([
                anchor.frame,
                anchor.bin as u32,
                target.frame,
                target.bin as u32,
            ]);
            count += 1;
            if out.len() >= max_pairs {
                break 'outer;
            }
        }
    }
    out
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::peaks::peaks;
    use crate::peaks::peaks_band;
    use crate::spectrogram::spectrogram;
    use crate::test_support::*;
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
    fn sine_end_to_end_produces_fingerprints() {
        let spec = spectrogram(&sine(440.0, 1.0));
        // Band mode (deterministic): pure tone -> bin 41 every frame, so
        // the (41,41,41, Δ=1,2) triplet exists at frame 0.
        let got = fingerprints_with(&peaks_band(&spec, 1.0), true);
        assert!(!got.is_empty());
        assert!(
            got.iter().any(|&(h, _)| h == pack_hash3(41, 41, 41, 1, 2)),
            "{got:?}"
        );
        // Shipped default pipeline (local peaks + 2-peak) also fingerprintable.
        assert!(!fingerprints(&peaks(&spec, 1.0)).is_empty());
    }
    #[test]
    fn windowed_anchor_picks_strongest_per_window() {
        let anchor = pk(0, 41);
        let targets = [
            (50, 1, 9.0),
            (60, 2, 8.0),
            (70, 10, 1.0),
            (75, 12, 5.0),
            (80, 40, 1.0),
        ];
        // Δ1,2 fall in no window; 9–16 picks strongest (75@12, mag 5 > 1);
        // 33–64 picks 80@40.
        assert_eq!(
            fingerprints_windowed_anchor(&anchor, &targets),
            vec![(pack_hash(41, 75, 12), 0), (pack_hash(41, 80, 40), 0)]
        );
    }
    #[test]
    fn offsets_merge_fingerprints() {
        let samples = sine(440.0, 1.0);
        let plain = fingerprints(&peaks(&spectrogram(&samples), 1.0));
        assert_eq!(fingerprints_at_offsets(&samples, &[0]).len(), plain.len());
        assert!(fingerprints_at_offsets(&samples, &[0, 256]).len() >= plain.len());
    }
}
