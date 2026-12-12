//! Deterministic spectrum analysis for `AudioAnalyzer`.
//!
//! `AudioAnalyzer:GetSpectrum` returns root-mean-square amplitudes evenly
//! spaced from 0 Hz to half the sample rate (`docs/spec/audio.md` §8.14). The
//! reference does not publish the window function, the transform length or
//! the hop; this module fixes them:
//!
//! - a periodic Hann window over [`AudioWindowSize::fft_size`] samples;
//! - a real discrete Fourier transform of that window, computed by an
//!   iterative radix-2 FFT in `f32`;
//! - a hop of half a window: the spectrum is recomputed once half a window of
//!   new samples has arrived, so consecutive spectra overlap by 50 %;
//! - bin `k` is reported as an RMS amplitude, normalised so a full-scale sine
//!   centred on a bin reads `1 / sqrt(2)` and a constant `1.0` reads `1.0` at
//!   the DC bin.
//!
//! Nothing here reads a clock: the host pushes exactly the frames the mixer
//! rendered, so the same timeline produces the same spectrum.

use std::f32::consts::TAU;

use crate::stream::AudioWindowSize;

/// Runs an in-place radix-2 complex FFT.
///
/// `re` and `im` must have the same power-of-two length. The transform is the
/// standard iterative Cooley–Tukey decimation in time with twiddle factors
/// computed in `f64` and rounded to `f32`, so a given input always produces
/// bit-identical output.
///
/// # Panics
///
/// Panics when the lengths differ or the length is not a power of two.
pub fn fft_in_place(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    assert_eq!(n, im.len(), "FFT halves must have equal length");
    assert!(n.is_power_of_two(), "FFT length {n} must be a power of two");
    if n <= 1 {
        return;
    }
    // Bit-reversal permutation.
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    // Butterfly stages.
    let mut len = 2usize;
    while len <= n {
        let angle = -f64::from(TAU) / len as f64;
        let (step_sin, step_cos) = (angle.sin(), angle.cos());
        let half = len / 2;
        let mut start = 0usize;
        while start < n {
            let mut w_re = 1.0f64;
            let mut w_im = 0.0f64;
            for offset in 0..half {
                let a = start + offset;
                let b = a + half;
                let t_re = re[b] as f64 * w_re - im[b] as f64 * w_im;
                let t_im = re[b] as f64 * w_im + im[b] as f64 * w_re;
                let u_re = re[a] as f64;
                let u_im = im[a] as f64;
                re[a] = (u_re + t_re) as f32;
                im[a] = (u_im + t_im) as f32;
                re[b] = (u_re - t_re) as f32;
                im[b] = (u_im - t_im) as f32;
                let next_re = w_re * step_cos - w_im * step_sin;
                let next_im = w_re * step_sin + w_im * step_cos;
                w_re = next_re;
                w_im = next_im;
            }
            start += len;
        }
        len <<= 1;
    }
}

/// A periodic (DFT-even) Hann window of `size` points.
///
/// Periodic rather than symmetric: a constant windowed with it has no leakage
/// outside the DC and first bins, which is what makes the spectrum of a
/// bin-centred tone read exactly on its bin and its two neighbours.
#[must_use]
pub fn hann_window(size: usize) -> Vec<f32> {
    if size == 0 {
        return Vec::new();
    }
    if size == 1 {
        return vec![1.0];
    }
    (0..size)
        .map(|index| {
            let phase = TAU * index as f32 / size as f32;
            // Clamped because a rounding error at an endpoint would make the
            // window slightly negative.
            (0.5 * (1.0 - phase.cos())).max(0.0)
        })
        .collect()
}

/// The RMS amplitude of every bin of a real signal window.
///
/// The window is multiplied by [`hann_window`] and transformed with
/// [`fft_in_place`]. The result has `size / 2 + 1` entries covering 0 Hz
/// through Nyquist. See the module docs for the normalisation.
///
/// # Panics
///
/// Panics when `window.len()` is not a power of two.
#[must_use]
pub fn rms_spectrum(window: &[f32]) -> Vec<f32> {
    let size = window.len();
    if size == 0 {
        return Vec::new();
    }
    assert!(
        size.is_power_of_two(),
        "spectrum length {size} must be a power of two"
    );
    let taper = hann_window(size);
    let coherent_gain: f64 = taper.iter().map(|value| f64::from(*value)).sum();
    let mut re = vec![0.0f32; size];
    let mut im = vec![0.0f32; size];
    for (index, sample) in window.iter().enumerate() {
        re[index] = *sample * taper[index];
    }
    fft_in_place(&mut re, &mut im);
    let mut spectrum = Vec::with_capacity(size / 2 + 1);
    let root_two = std::f32::consts::SQRT_2;
    for bin in 0..=size / 2 {
        let magnitude = (re[bin] * re[bin] + im[bin] * im[bin]).sqrt();
        let amplitude = if coherent_gain > 0.0 {
            if bin == 0 || bin == size / 2 {
                // A real DC or Nyquist component has no mirrored half, so the
                // two-sided doubling would double count it.
                magnitude / coherent_gain as f32
            } else {
                2.0 * magnitude / coherent_gain as f32
            }
        } else {
            0.0
        };
        spectrum.push(if bin == 0 || bin == size / 2 {
            amplitude
        } else {
            amplitude / root_two
        });
    }
    spectrum
}

/// A rolling spectrum and level meter for one `AudioAnalyzer`.
///
/// The host pushes the frames that arrived at the analyzer's `Input` pin; the
/// analyzer keeps the most recent window, updates the peak and RMS meters
/// with every push, and recomputes the spectrum once half a window of new
/// samples has arrived.
#[derive(Debug, Clone)]
pub struct SpectrumAnalyzer {
    window_size: AudioWindowSize,
    history: Vec<f32>,
    /// Ring index of the next sample to overwrite.
    head: usize,
    /// Samples received since the last transform.
    since_transform: usize,
    spectrum: Vec<f32>,
    enabled: bool,
    peak: f32,
    rms: f32,
}

impl SpectrumAnalyzer {
    /// Builds an analyzer with `window_size` and spectrum metering enabled.
    #[must_use]
    pub fn new(window_size: AudioWindowSize) -> Self {
        let size = window_size.fft_size();
        Self {
            window_size,
            history: vec![0.0; size],
            head: 0,
            since_transform: size,
            spectrum: Vec::new(),
            enabled: true,
            peak: 0.0,
            rms: 0.0,
        }
    }

    /// The analyzer's window size.
    #[must_use]
    pub const fn window_size(&self) -> AudioWindowSize {
        self.window_size
    }

    /// The number of spectrum bins for the current window.
    #[must_use]
    pub fn bin_count(&self) -> usize {
        self.window_size.fft_size() / 2 + 1
    }

    /// Replaces the window size, clearing the history and spectrum.
    pub fn set_window_size(&mut self, window_size: AudioWindowSize) {
        if window_size == self.window_size {
            return;
        }
        *self = Self::new(window_size);
    }

    /// Enables or disables spectrum computation.
    ///
    /// Disabling frees the stored spectrum and makes [`Self::spectrum`]
    /// return an empty slice, which is the documented `SpectrumEnabled`
    /// behaviour.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.spectrum.clear();
        }
    }

    /// Whether spectrum computation is enabled.
    #[must_use]
    pub const fn enabled(&self) -> bool {
        self.enabled
    }

    /// The latest peak amplitude of one pushed block.
    #[must_use]
    pub const fn peak(&self) -> f32 {
        self.peak
    }

    /// The latest root-mean-square amplitude of one pushed block.
    #[must_use]
    pub const fn rms(&self) -> f32 {
        self.rms
    }

    /// The most recent spectrum, or an empty slice when disabled or before
    /// any window has been completed.
    #[must_use]
    pub fn spectrum(&self) -> &[f32] {
        &self.spectrum
    }

    /// Forgets the buffered history and the spectrum, keeping the settings.
    pub fn reset(&mut self) {
        self.history.fill(0.0);
        self.head = 0;
        self.since_transform = self.window_size.fft_size();
        self.spectrum.clear();
        self.peak = 0.0;
        self.rms = 0.0;
    }

    /// Pushes one block of mono samples.
    ///
    /// The meters are recomputed from this block alone; the spectrum is
    /// recomputed when half a window of samples has accumulated since the
    /// previous transform.
    pub fn push(&mut self, samples: &[f32]) {
        if samples.is_empty() {
            self.peak = 0.0;
            self.rms = 0.0;
            return;
        }
        let mut peak = 0.0f32;
        let mut energy = 0.0f64;
        let size = self.history.len();
        for sample in samples {
            let sample = if sample.is_finite() { *sample } else { 0.0 };
            peak = peak.max(sample.abs());
            energy += f64::from(sample) * f64::from(sample);
            self.history[self.head] = sample;
            self.head = (self.head + 1) % size;
            self.since_transform += 1;
        }
        self.peak = peak;
        self.rms = (energy / samples.len() as f64).sqrt() as f32;
        if !self.enabled {
            return;
        }
        let hop = (size / 2).max(1);
        if self.since_transform >= hop {
            self.since_transform = 0;
            self.spectrum = rms_spectrum(&self.windowed_history());
        }
    }

    /// Copies the history in chronological order and applies nothing else.
    fn windowed_history(&self) -> Vec<f32> {
        let size = self.history.len();
        let mut ordered = Vec::with_capacity(size);
        for offset in 0..size {
            ordered.push(self.history[(self.head + offset) % size]);
        }
        ordered
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 48_000.0;

    fn sine(frequency: f32, frames: usize) -> Vec<f32> {
        (0..frames)
            .map(|frame| (TAU * frequency * frame as f32 / RATE).sin())
            .collect()
    }

    #[test]
    fn fft_matches_a_direct_transform() {
        let input_re = [1.0f32, 2.0, 0.5, -1.0];
        let input_im = [0.0f32, 0.0, 0.0, 0.0];
        let mut re = input_re;
        let mut im = input_im;
        fft_in_place(&mut re, &mut im);
        for bin in 0..input_re.len() {
            let mut expected_re = 0.0f64;
            let mut expected_im = 0.0f64;
            for (index, sample) in input_re.iter().enumerate() {
                let angle = -std::f64::consts::TAU * (bin * index) as f64 / input_re.len() as f64;
                expected_re += f64::from(*sample) * angle.cos();
                expected_im += f64::from(*sample) * angle.sin();
            }
            assert!(
                (re[bin] as f64 - expected_re).abs() < 1e-4,
                "bin {bin} real {} != {expected_re}",
                re[bin]
            );
            assert!(
                (im[bin] as f64 - expected_im).abs() < 1e-4,
                "bin {bin} imag {} != {expected_im}",
                im[bin]
            );
        }
    }

    #[test]
    fn a_sine_at_a_bin_reads_its_rms() {
        // 48 kHz / 512 = 93.75 Hz per bin; bin 64 is exactly 6000 Hz.
        let size = 512;
        let frequency = RATE * 64.0 / size as f32;
        let spectrum = rms_spectrum(&sine(frequency, size));
        assert_eq!(spectrum.len(), size / 2 + 1);
        let peak = spectrum[64];
        assert!(
            (peak - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-3,
            "expected 0.707 at the sine's bin, got {peak}"
        );
        // The Hann main lobe spans three bins, so each neighbour reads half
        // the peak amplitude; further bins are empty.
        let neighbour = spectrum[63].max(spectrum[65]);
        assert!(
            (neighbour - peak / 2.0).abs() < 1e-3,
            "Hann neighbour {neighbour} != {}",
            peak / 2.0
        );
        assert!(spectrum[100] < 1e-4, "leakage {}", spectrum[100]);
        assert!(spectrum[0] < 1e-4);
    }

    #[test]
    fn a_constant_signal_reads_dc() {
        let spectrum = rms_spectrum(&[1.0; 256]);
        // A Hann window is itself the spectrum of a windowed constant, so the
        // DC term spreads one bin to either side; beyond that the bins are
        // empty.
        assert!((spectrum[0] - 1.0).abs() < 1e-3);
        assert!((spectrum[1] - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-3);
        assert!(
            spectrum[2..=127].iter().all(|value| *value < 1e-5),
            "unexpected high-bin energy: {:?}",
            &spectrum[2..=8]
        );
    }

    #[test]
    fn a_half_scale_sine_reads_half_the_rms() {
        let size = 1024;
        let window = sine(RATE * 128.0 / size as f32, size);
        let spectrum = rms_spectrum(&window);
        let half: Vec<f32> = window.iter().map(|sample| sample * 0.5).collect();
        let half_spectrum = rms_spectrum(&half);
        assert!((spectrum[128] - 2.0 * half_spectrum[128]).abs() < 1e-4);
    }

    #[test]
    fn analyzer_tracks_levels_and_recomputes_on_the_hop() {
        let mut analyzer = SpectrumAnalyzer::new(AudioWindowSize::Small);
        assert!(analyzer.spectrum().is_empty());
        analyzer.push(&[0.5, -0.25]);
        assert!((analyzer.peak() - 0.5).abs() < 1e-6);
        assert!((analyzer.rms() - (0.3125f32 / 2.0).sqrt()).abs() < 1e-6);
        // Half a window (512 of 1024 frames) is the hop.
        let size = AudioWindowSize::Small.fft_size();
        let tone = sine(RATE * 64.0 / size as f32, size);
        analyzer.push(&tone);
        let spectrum = analyzer.spectrum();
        assert_eq!(spectrum.len(), size / 2 + 1);
        // The transform saw only the last 1024 samples: the initial two
        // samples, then the tone, so the tone dominates.
        assert!(spectrum[64] > 0.6, "tone bin {}", spectrum[64]);
    }

    #[test]
    fn disabled_analyzer_has_no_spectrum_but_keeps_levels() {
        let mut analyzer = SpectrumAnalyzer::new(AudioWindowSize::Small);
        analyzer.set_enabled(false);
        let tone = sine(6_000.0, AudioWindowSize::Small.fft_size());
        analyzer.push(&tone);
        assert!(analyzer.spectrum().is_empty());
        assert!(analyzer.rms() > 0.6);
        analyzer.set_enabled(true);
        analyzer.push(&tone);
        assert_eq!(
            analyzer.spectrum().len(),
            AudioWindowSize::Small.fft_size() / 2 + 1
        );
    }

    #[test]
    fn window_size_change_resets_the_analyzer() {
        let mut analyzer = SpectrumAnalyzer::new(AudioWindowSize::Small);
        analyzer.push(&sine(6_000.0, 1_024));
        assert!(!analyzer.spectrum().is_empty());
        analyzer.set_window_size(AudioWindowSize::Large);
        assert!(analyzer.spectrum().is_empty());
        assert_eq!(analyzer.bin_count(), 16_384 / 2 + 1);
        analyzer.reset();
        assert_eq!(analyzer.peak(), 0.0);
    }
}
