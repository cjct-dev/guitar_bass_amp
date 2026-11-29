#![allow(dead_code)]

use guitar_bass_amp::dsp::Noise;

pub const SR: f32 = 48_000.0;

/// Karplus-Strong plucked string: a decent stand-in for a real guitar/bass
/// note (harmonic-rich, decaying, slightly inharmonic).
pub fn pluck(freq: f32, secs: f32, amp: f32, seed: u32) -> Vec<f32> {
    let n = (secs * SR) as usize;
    // The two-point averaging filter adds half a sample to the loop delay.
    let total = SR / freq - 0.5;
    let len = (total - 0.1).floor() as usize;
    let frac = total - len as f32;
    let mut noise = Noise::new(seed);
    let mut buf: Vec<f32> = (0..len.max(2)).map(|_| noise.next()).collect();
    // Pre-filter the excitation so the attack is less spiky (like a finger).
    for i in 1..buf.len() {
        buf[i] = 0.5 * (buf[i] + buf[i - 1]);
    }
    let mut out = Vec::with_capacity(n);
    let mut idx = 0;
    let mut prev = 0.0;
    // Allpass for fractional delay tuning.
    let c = (1.0 - frac) / (1.0 + frac);
    let mut ap_x1 = 0.0f32;
    let mut ap_y1 = 0.0f32;
    for _ in 0..n {
        let cur = buf[idx];
        let avg = 0.996 * 0.5 * (cur + prev);
        prev = cur;
        let y = c * avg + ap_x1 - c * ap_y1;
        ap_x1 = avg;
        ap_y1 = y;
        buf[idx] = y;
        idx = (idx + 1) % buf.len();
        out.push(cur * amp);
    }
    out
}

/// Harmonic tone with a deliberately weak fundamental (like a bass low B).
pub fn harmonic(freq: f32, secs: f32, fundamental: f32, seed: u32) -> Vec<f32> {
    let n = (secs * SR) as usize;
    let mut noise = Noise::new(seed);
    (0..n)
        .map(|i| {
            let t = i as f32 / SR;
            let mut s = fundamental * (2.0 * std::f32::consts::PI * freq * t).sin();
            for k in 2..=12 {
                let a = 0.7 / k as f32;
                s += a * (2.0 * std::f32::consts::PI * freq * k as f32 * t + k as f32).sin();
            }
            0.15 * s + 0.002 * noise.next()
        })
        .collect()
}

pub fn rms_db(x: &[f32]) -> f32 {
    let ms = x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32;
    10.0 * ms.max(1e-20).log10()
}
