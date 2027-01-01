use std::sync::{Mutex, OnceLock};

use realfft::RealFftPlanner;

pub const SAMPLE_RATE: u32 = 11_025;
pub const WINDOW: usize = 1024;
pub const HOP: usize = 512;
pub const NUM_BINS: usize = WINDOW / 2 + 1;

/// Duration of `n` samples at `rate` Hz, in milliseconds.
pub fn ms_from_samples(n: usize, rate: u32) -> usize {
    n * 1000 / rate as usize
}

/// Duration of `frames` hops (see HOP), in milliseconds.
pub fn frames_to_ms(frames: i64) -> f64 {
    frames as f64 * HOP as f64 * 1000.0 / SAMPLE_RATE as f64
}

/// Hamming taper: 0.54 - 0.46*cos(2πn/(N-1)), edges ≈ 0.08.
/// Computed once per process: 1024 cos() calls must not repeat per spectrogram.
fn hamming_window() -> &'static [f32] {
    static WINDOW_WEIGHTS: OnceLock<Vec<f32>> = OnceLock::new();
    WINDOW_WEIGHTS.get_or_init(|| {
        (0..WINDOW)
            .map(|n| {
                0.54 - 0.46 * (2.0 * std::f32::consts::PI * n as f32 / (WINDOW - 1) as f32).cos()
            })
            .collect()
    })
}

/// RealFftPlanner caches plans internally, so process-wide reuse avoids
/// replanning the same 1024-point FFT on every call. The lock is held
/// only long enough to fetch the cached `Arc` plan.
static PLANNER: std::sync::LazyLock<Mutex<RealFftPlanner<f32>>> =
    std::sync::LazyLock::new(|| Mutex::new(RealFftPlanner::new()));

/// Fn1: mono samples @SAMPLE_RATE -> spectrogram (frames × NUM_BINS magnitudes).
/// Frame f starts at f*HOP. Fewer than WINDOW samples -> no frames.
pub fn spectrogram(samples: &[f32]) -> Vec<Vec<f32>> {
    if samples.len() < WINDOW {
        return Vec::new();
    }
    let n_frames = 1 + (samples.len() - WINDOW) / HOP;
    let window = hamming_window();

    let fft = PLANNER.lock().unwrap().plan_fft_forward(WINDOW);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::*;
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
}
