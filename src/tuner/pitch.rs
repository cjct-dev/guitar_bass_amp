//! McLeod Pitch Method (normalised square difference function via FFT).
//! Robust for guitar and bass, including weak fundamentals on low strings.

use std::sync::Arc;

use realfft::num_complex::Complex;
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pitch {
    pub freq: f32,
    /// 0..1, how periodic the signal is (NSDF peak height).
    pub clarity: f32,
}

pub struct PitchDetector {
    sr: f32,
    window: usize,
    fft: Arc<dyn RealToComplex<f32>>,
    ifft: Arc<dyn ComplexToReal<f32>>,
    time: Vec<f32>,
    spec: Vec<Complex<f32>>,
    acf: Vec<f32>,
    nsdf: Vec<f32>,
    scratch_f: Vec<Complex<f32>>,
    scratch_i: Vec<Complex<f32>>,
    pub min_freq: f32,
    pub max_freq: f32,
}

/// Peaks at or above this fraction of the highest one are candidates; the
/// first (shortest period) wins, which avoids octave-down errors.
const PEAK_THRESHOLD: f32 = 0.88;

impl PitchDetector {
    pub fn new(sr: f32, window: usize) -> Self {
        let n = (2 * window).next_power_of_two();
        let mut planner = RealFftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(n);
        let ifft = planner.plan_fft_inverse(n);
        Self {
            sr,
            window,
            time: fft.make_input_vec(),
            spec: fft.make_output_vec(),
            acf: ifft.make_output_vec(),
            nsdf: vec![0.0; window],
            scratch_f: fft.make_scratch_vec(),
            scratch_i: ifft.make_scratch_vec(),
            fft,
            ifft,
            min_freq: 25.0,
            max_freq: 1500.0,
        }
    }

    pub fn window(&self) -> usize {
        self.window
    }

    pub fn sample_rate(&self) -> f32 {
        self.sr
    }

    /// `x` must hold exactly `window` samples.
    pub fn detect(&mut self, x: &[f32]) -> Option<Pitch> {
        let w = self.window;
        assert_eq!(x.len(), w);
        let mean = x.iter().sum::<f32>() / w as f32;
        let n = self.time.len();
        for (d, s) in self.time.iter_mut().zip(x) {
            *d = s - mean;
        }
        self.time[w..].iter_mut().for_each(|v| *v = 0.0);
        let energy: f32 = self.time[..w].iter().map(|v| v * v).sum();
        if energy <= 1e-12 {
            return None;
        }

        // Autocorrelation r(tau) = IFFT(|FFT(x)|^2).
        self.fft.process_with_scratch(&mut self.time, &mut self.spec, &mut self.scratch_f).ok()?;
        for c in &mut self.spec {
            *c = Complex::new(c.norm_sqr(), 0.0);
        }
        self.ifft.process_with_scratch(&mut self.spec, &mut self.acf, &mut self.scratch_i).ok()?;
        let scale = 1.0 / n as f32;

        // Restore the time signal (the FFT consumed it) for m(tau).
        for (d, s) in self.time.iter_mut().zip(x) {
            *d = s - mean;
        }

        let tau_max = ((self.sr / self.min_freq) as usize).min(w - 2);
        let tau_min = ((self.sr / self.max_freq) as usize).max(2);
        let mut m = 2.0 * energy;
        for tau in 0..=tau_max {
            if tau > 0 {
                let a = self.time[tau - 1];
                let b = self.time[w - tau];
                m -= a * a + b * b;
            }
            self.nsdf[tau] = if m > 1e-9 { 2.0 * self.acf[tau] * scale / m } else { 0.0 };
        }

        // Key maxima: highest point of each positive lobe after the first
        // negative-going zero crossing.
        let nsdf = &self.nsdf[..=tau_max];
        let mut tau = 1;
        while tau < tau_max && nsdf[tau] > 0.0 {
            tau += 1;
        }
        let mut peaks: [usize; 128] = [0; 128];
        let mut npeaks = 0;
        let mut best_val = 0.0f32;
        while tau < tau_max && npeaks < peaks.len() {
            while tau < tau_max && nsdf[tau] <= 0.0 {
                tau += 1;
            }
            let mut best = tau;
            while tau < tau_max && nsdf[tau] > 0.0 {
                if nsdf[tau] > nsdf[best] {
                    best = tau;
                }
                tau += 1;
            }
            // A lobe cut off by tau_max has no confirmed maximum.
            if tau >= tau_max && best >= tau_max - 1 {
                break;
            }
            if best >= tau_min && nsdf[best] > 0.0 {
                peaks[npeaks] = best;
                npeaks += 1;
                best_val = best_val.max(nsdf[best]);
            }
        }
        let thr = PEAK_THRESHOLD * best_val;
        let &t = peaks[..npeaks].iter().find(|&&p| nsdf[p] >= thr)?;

        // Parabolic interpolation around the chosen peak.
        let (a, b, c) = (nsdf[t - 1], nsdf[t], nsdf[t + 1]);
        let denom = a - 2.0 * b + c;
        let (delta, peak) = if denom.abs() > 1e-12 {
            let d = (0.5 * (a - c) / denom).clamp(-1.0, 1.0);
            (d, b - 0.25 * (a - c) * d)
        } else {
            (0.0, b)
        };
        let period = t as f32 + delta;
        Some(Pitch { freq: self.sr / period, clarity: peak.min(1.0) })
    }
}
