use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{
    Async, FixedAsync, Resampler, SincInterpolationParameters, SincInterpolationType,
    WindowFunction,
};

use crate::spectrogram::SAMPLE_RATE;
/// Resample mono samples from `input_rate` to SAMPLE_RATE (11025 Hz).
/// Sinc lowpass (rubato) removes pitches above the new Nyquist limit
/// (~5.5 kHz) *before* dropping samples, so they vanish instead of
/// folding back as fake low pitches (aliasing).
/// Returns a borrowed view when no resampling is needed (the common
/// ffmpeg-decoded case, already at SAMPLE_RATE) instead of copying the
/// whole clip.
pub fn resample_to_11025(samples: &[f32], input_rate: u32) -> std::borrow::Cow<'_, [f32]> {
    if samples.is_empty() || input_rate == 0 || input_rate == SAMPLE_RATE {
        return std::borrow::Cow::Borrowed(samples);
    }
    let ratio = SAMPLE_RATE as f64 / input_rate as f64;
    let params = SincInterpolationParameters::new(128, WindowFunction::Blackman2)
        .oversampling_factor(256)
        .interpolation(SincInterpolationType::Quadratic);
    let mut resampler = Async::<f32>::new_sinc(ratio, 1.1, &params, 1024, 1, FixedAsync::Input)
        .expect("valid resample parameters");
    let input = InterleavedSlice::new(samples, 1, samples.len()).expect("mono buffer");
    std::borrow::Cow::Owned(
        resampler
            .process_all(&input, samples.len(), None)
            .expect("resampling whole clip")
            .take_data(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::peaks::peaks;
    use crate::spectrogram::spectrogram;
    use crate::test_support::*;
    #[test]
    fn resample_is_identity_at_11025() {
        let x = sine(440.0, 0.5);
        assert_eq!(resample_to_11025(&x, SAMPLE_RATE), x);
    }
    #[test]
    fn resample_44100_to_11025_keeps_440hz() {
        let input = sine_at(440.0, 44_100, 1.0);
        let out = resample_to_11025(&input, 44_100);
        assert!((out.len() as i64 - 11_025).abs() <= 4, "len {}", out.len());
        let spec = spectrogram(&out);
        assert!(peaks(&spec, 1.0).iter().any(|p| (40..=42).contains(&p.bin)));
    }
    #[test]
    fn resample_suppresses_above_nyquist_instead_of_aliasing() {
        // 8 kHz is above the new ~5.5 kHz limit. Naive dropping of samples
        // would fold it to ~3 kHz at full loudness; sinc lowpass must kill it.
        let in_8k = sine_at(8_000.0, 44_100, 1.0);
        let in_440 = sine_at(440.0, 44_100, 1.0);
        let out_8k = resample_to_11025(&in_8k, 44_100);
        let out_440 = resample_to_11025(&in_440, 44_100);
        let max440 = spectrogram(&out_440)[10]
            .iter()
            .copied()
            .fold(0.0f32, f32::max);
        let max8k = spectrogram(&out_8k)[10]
            .iter()
            .copied()
            .fold(0.0f32, f32::max);
        assert!(
            max8k < 0.1 * max440,
            "8kHz residue {max8k} vs 440Hz {max440}"
        );
    }
}
