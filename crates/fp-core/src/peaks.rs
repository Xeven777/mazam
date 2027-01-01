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

pub const BANDS: [(usize, usize); 6] = [(4, 8), (8, 15), (15, 30), (30, 60), (60, 119), (119, 465)];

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
pub(crate) fn peaks_band(spec: &[Vec<f32>], threshold_multiplier: f32) -> Vec<Peak> {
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
                    frame[a]
                        .partial_cmp(&frame[b])
                        .unwrap_or(std::cmp::Ordering::Equal)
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
                    if ff < 0
                        || bb < 2
                        || ff as usize >= spec.len()
                        || bb as usize >= spec[ff as usize].len()
                    {
                        continue;
                    }
                    let other = spec[ff as usize][bb as usize];
                    if other > mag
                        || (other == mag && (ff < f as i64 || (ff == f as i64 && bb < b as i64)))
                    {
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
                out.push(Peak {
                    frame: f as u32,
                    bin: b as u16,
                    magnitude: mag,
                });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spectrogram::{NUM_BINS, spectrogram};
    use crate::test_support::*;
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
    #[test]
    fn local_peaks_find_sine_bin41() {
        let spec = spectrogram(&sine(440.0, 1.0));
        let got = peaks_local(&spec);
        assert!(
            got.iter()
                .any(|p| p.frame == 0 && (40..=42).contains(&p.bin)),
            "{got:?}"
        );
        assert!(
            got.len() < 200,
            "local peaks should be sparse, got {}",
            got.len()
        );
    }
}
