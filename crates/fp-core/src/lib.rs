//! fp-core: pure audio fingerprinting (resample -> spectrogram Fn1 ->
//! peaks Fn2 -> fingerprints Fn3 -> matcher). No IO/async deps, so it
//! can still compile to WASM later. Flat re-exports keep the public
//! `fp_core::*` API unchanged after the module split.

mod db;
mod fingerprints;
mod matcher;
mod peaks;
mod resample;
mod signal;
mod spectrogram;

pub use db::*;
pub use fingerprints::*;
pub use matcher::*;
pub use peaks::*;
pub use resample::*;
pub use signal::*;
pub use spectrogram::*;

/// Shared test fixtures for the per-module unit tests.
#[cfg(test)]
pub(crate) mod test_support {
    use crate::peaks::Peak;
    use crate::spectrogram::{NUM_BINS, SAMPLE_RATE};

    pub(crate) fn sine(freq: f32, secs: f32) -> Vec<f32> {
        let n = (SAMPLE_RATE as f32 * secs) as usize;
        (0..n)
            .map(|i| (2.0 * std::f32::consts::PI * freq * i as f32 / SAMPLE_RATE as f32).sin())
            .collect()
    }
    pub(crate) fn sine_at(freq: f32, rate: u32, secs: f32) -> Vec<f32> {
        let n = (rate as f32 * secs) as usize;
        (0..n)
            .map(|i| (2.0 * std::f32::consts::PI * freq * i as f32 / rate as f32).sin())
            .collect()
    }
    /// One synthetic frame with a known loudest-bin per band.
    pub(crate) fn frame_with(peaks: &[(usize, f32)]) -> Vec<f32> {
        let mut f = vec![0.0; NUM_BINS];
        for &(bin, mag) in peaks {
            f[bin] = mag;
        }
        f
    }
    pub(crate) fn pk(frame: u32, bin: u16) -> Peak {
        Peak {
            frame,
            bin,
            magnitude: 1.0,
        }
    }
}
