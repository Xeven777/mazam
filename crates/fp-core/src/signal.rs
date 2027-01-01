use crate::spectrogram::{WINDOW, spectrogram};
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
    // Median via partition (same element a full sort would put at len/2)
    // instead of an O(n log n) sort.
    let mid = ratios.len() / 2;
    ratios.select_nth_unstable_by(mid, |a, b| {
        a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal)
    });
    ratios[mid] >= MIN_PEAK_RATIO
}

/// Voice/music activity gate for raw mono samples @SAMPLE_RATE:
/// loud enough (RMS) AND spectrally peaky (not hiss). Used by the WS
/// matcher to ignore room noise before a song starts (Item 48).
pub fn has_signal(samples: &[f32]) -> bool {
    samples.len() >= WINDOW
        && rms(samples) >= MIN_RMS
        && signal_in_spectrogram(&spectrogram(samples))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spectrogram::SAMPLE_RATE;
    use crate::test_support::*;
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
        assert!(
            rms(&hiss) >= MIN_RMS,
            "hiss is loud: RMS gate alone would pass it"
        );
        assert!(!has_signal(&hiss), "but peak-ratio gate must reject it");
    }
    #[test]
    fn vad_rejects_silence_and_quiet_tone() {
        assert!(!has_signal(&vec![0.0; SAMPLE_RATE as usize]));
        let quiet: Vec<f32> = sine(440.0, 1.0).iter().map(|s| s * 0.001).collect();
        assert!(rms(&quiet) < MIN_RMS);
        assert!(!has_signal(&quiet));
    }
}
