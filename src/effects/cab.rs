use std::sync::Arc;

use super::{Effect, EffectSpec, ParamCache};
use crate::dsp::{db_to_lin, Biquad, BiquadCoefs, Smoother};
use crate::params::{choice, lin, ParamSpec, Unit};

pub const MODELS: &[&str] = &["1x12 Open", "2x12 Combo", "4x12 Closed", "4x10 Bass", "1x15 Bass", "8x10 Bass", "User IR"];
const USER_IR: usize = 6;

pub const PARAMS: &[ParamSpec] = &[
    choice("model", "Speaker", MODELS, 2),
    lin("bass", "Low", -9.0, 9.0, 0.0, Unit::Db),
    lin("treble", "High", -9.0, 9.0, 0.0, Unit::Db),
    lin("level", "Level", -15.0, 15.0, 0.0, Unit::Db),
];

pub static SPEC: EffectSpec = EffectSpec {
    id: "cab",
    name: "Cabinet",
    description: "Speaker cabinet + mic simulation. Essential after a distorted amp. 'User IR' needs --ir.",
    params: PARAMS,
    meter: None,
};

#[derive(Clone, Copy)]
enum F {
    Hp(f32, f32),
    Lp(f32, f32),
    Pk(f32, f32, f32),
}

const MAX_SECTIONS: usize = 8;

/// Filter-based speaker models: low resonance, mid "cone cry" structure and
/// the steep high-frequency roll-off of a guitar speaker.
const MODEL_FILTERS: [&[F]; 6] = [
    // 1x12 open back: looser low end, airy.
    &[F::Hp(75.0, 0.8), F::Pk(115.0, 1.2, 2.5), F::Pk(400.0, 1.0, -2.0), F::Pk(2200.0, 1.5, 3.0), F::Pk(3600.0, 3.0, 1.5), F::Lp(5800.0, 0.7), F::Lp(7000.0, 0.6)],
    // 2x12 combo.
    &[F::Hp(80.0, 0.9), F::Pk(120.0, 1.2, 3.0), F::Pk(500.0, 0.8, -3.0), F::Pk(2500.0, 1.8, 4.0), F::Lp(5200.0, 0.7), F::Lp(6200.0, 0.6)],
    // 4x12 closed back: tight thump, scooped low mids, presence bite.
    &[F::Hp(85.0, 1.2), F::Pk(105.0, 1.4, 4.0), F::Pk(650.0, 0.7, -4.0), F::Pk(2800.0, 2.0, 5.0), F::Pk(4200.0, 3.0, 2.0), F::Lp(4700.0, 0.8), F::Lp(5600.0, 0.6)],
    // 4x10 bass cab.
    &[F::Hp(40.0, 0.8), F::Pk(85.0, 1.0, 3.0), F::Pk(700.0, 0.8, -2.0), F::Pk(2500.0, 1.5, 3.0), F::Lp(4500.0, 0.7), F::Lp(5500.0, 0.6)],
    // 1x15 bass cab: deep and dark.
    &[F::Hp(35.0, 0.9), F::Pk(70.0, 1.3, 4.0), F::Pk(400.0, 0.8, -3.0), F::Lp(2800.0, 0.8), F::Lp(3600.0, 0.6)],
    // 8x10 bass fridge.
    &[F::Hp(45.0, 1.0), F::Pk(90.0, 1.2, 4.0), F::Pk(500.0, 0.7, -3.0), F::Pk(1800.0, 1.2, 2.0), F::Lp(4000.0, 0.7), F::Lp(4800.0, 0.6)],
];

/// Per-model output trim so switching speakers keeps a similar loudness.
const MODEL_TRIM_DB: [f32; 7] = [0.0, -0.5, -1.5, 0.0, 1.0, -0.5, 0.0];

/// Direct-form (zero-latency) FIR convolution for short cabinet IRs.
#[derive(Clone)]
struct Convolver {
    ir: Arc<Vec<f32>>,
    /// Reversed IR so the inner loop is a forward dot product.
    rev: Vec<f32>,
    hist: Vec<f32>,
    pos: usize,
}

impl Convolver {
    fn new(ir: Arc<Vec<f32>>) -> Self {
        let n = ir.len().max(1);
        let rev: Vec<f32> = ir.iter().rev().copied().collect();
        Self { ir, rev, hist: vec![0.0; 2 * n], pos: 0 }
    }
    #[inline]
    fn process(&mut self, x: f32) -> f32 {
        let n = self.rev.len();
        if n == 0 {
            return x;
        }
        // Doubled ring buffer: hist[pos..pos+n] is always contiguous, oldest first.
        self.hist[self.pos] = x;
        self.hist[self.pos + n] = x;
        self.pos += 1;
        if self.pos == n {
            self.pos = 0;
        }
        let window = &self.hist[self.pos..self.pos + n];
        // Chunked dot product so the compiler vectorises it.
        let mut acc = [0.0f32; 8];
        let mut wc = window.chunks_exact(8);
        let mut rc = self.rev.chunks_exact(8);
        for (w, r) in (&mut wc).zip(&mut rc) {
            for k in 0..8 {
                acc[k] += w[k] * r[k];
            }
        }
        let mut sum: f32 = acc.iter().sum();
        for (w, r) in wc.remainder().iter().zip(rc.remainder()) {
            sum += w * r;
        }
        sum
    }
    fn reset(&mut self) {
        self.hist.iter_mut().for_each(|x| *x = 0.0);
        self.pos = 0;
    }
}

#[derive(Clone)]
struct Channel {
    model: [Biquad; MAX_SECTIONS],
    tone: [Biquad; 2],
    conv: Option<Convolver>,
}

pub struct Cab {
    sr: f32,
    ch: [Channel; 2],
    model: usize,
    level: Smoother,
    cache: ParamCache<4>,
}

impl Cab {
    pub fn new(sr: f32, ir: Option<Arc<Vec<f32>>>) -> Self {
        let ch = Channel { model: [Biquad::default(); MAX_SECTIONS], tone: [Biquad::default(); 2], conv: ir.map(Convolver::new) };
        Self { sr, ch: [ch.clone(), ch], model: usize::MAX, level: Smoother::new(1.0, 20.0, sr), cache: Default::default() }
    }

    fn has_ir(&self) -> bool {
        self.ch[0].conv.as_ref().is_some_and(|c| !c.ir.is_empty())
    }

    fn coefs(&self, model: usize) -> [BiquadCoefs; MAX_SECTIONS] {
        let mut out = [BiquadCoefs::identity(); MAX_SECTIONS];
        if model == USER_IR {
            return out;
        }
        for (o, f) in out.iter_mut().zip(MODEL_FILTERS[model].iter()) {
            *o = match *f {
                F::Hp(f, q) => BiquadCoefs::highpass(self.sr, f, q),
                F::Lp(f, q) => BiquadCoefs::lowpass(self.sr, f, q),
                F::Pk(f, q, g) => BiquadCoefs::peaking(self.sr, f, q, g),
            };
        }
        out
    }

    fn run(ch: &mut Channel, buf: &mut [f32], use_ir: bool, level: &mut Smoother) {
        for x in buf.iter_mut() {
            let mut s = *x;
            if use_ir {
                if let Some(c) = ch.conv.as_mut() {
                    s = c.process(s);
                }
            } else {
                for b in &mut ch.model {
                    s = b.process(s);
                }
            }
            let t = ch.tone[0].process(s);
            s = ch.tone[1].process(t);
            *x = s * level.next();
        }
    }
}

impl Effect for Cab {
    fn set_params(&mut self, p: &[f32]) {
        if !self.cache.changed(p) {
            return;
        }
        let mut model = (p[0] as usize).min(MODELS.len() - 1);
        if model == USER_IR && !self.has_ir() {
            model = 2; // fall back to the 4x12 when no IR was loaded
        }
        if model != self.model {
            let c = self.coefs(model);
            for ch in &mut self.ch {
                for (b, c) in ch.model.iter_mut().zip(c) {
                    b.set(c);
                    b.reset();
                }
            }
            self.model = model;
        }
        let low = BiquadCoefs::low_shelf(self.sr, 150.0, 0.707, p[1]);
        let high = BiquadCoefs::high_shelf(self.sr, 3000.0, 0.707, p[2]);
        for ch in &mut self.ch {
            ch.tone[0].set(low);
            ch.tone[1].set(high);
        }
        self.level.set(db_to_lin(p[3] + MODEL_TRIM_DB[model]));
    }

    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: bool) -> bool {
        let use_ir = self.model == USER_IR;
        let start = self.level;
        Self::run(&mut self.ch[0], l, use_ir, &mut self.level);
        if stereo {
            let mut lv = start;
            Self::run(&mut self.ch[1], r, use_ir, &mut lv);
        }
        stereo
    }

    fn reset(&mut self) {
        for ch in &mut self.ch {
            ch.model.iter_mut().chain(ch.tone.iter_mut()).for_each(Biquad::reset);
            if let Some(c) = ch.conv.as_mut() {
                c.reset();
            }
        }
        self.level.snap();
    }
}

/// Load a WAV impulse response, mix to mono, resample to `sr`, truncate to
/// `max_len` samples with a short fade-out and normalise its energy.
pub fn load_ir(path: &std::path::Path, sr: f32, max_len: usize) -> anyhow::Result<Vec<f32>> {
    let mut reader = hound::WavReader::open(path)?;
    let spec = reader.spec();
    let chans = spec.channels.max(1) as usize;
    let raw: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => {
            let scale = 1.0 / (1u64 << (spec.bits_per_sample - 1)) as f32;
            reader.samples::<i32>().map(|s| s.map(|v| v as f32 * scale)).collect::<Result<_, _>>()?
        }
    };
    let mono: Vec<f32> = raw.chunks(chans).map(|c| c.iter().sum::<f32>() / chans as f32).collect();
    let ratio = spec.sample_rate as f32 / sr;
    let out_len = ((mono.len() as f32 / ratio) as usize).min(max_len);
    let mut ir: Vec<f32> = (0..out_len)
        .map(|i| {
            let pos = i as f32 * ratio;
            let i0 = pos as usize;
            let f = pos - i0 as f32;
            let a = mono.get(i0).copied().unwrap_or(0.0);
            let b = mono.get(i0 + 1).copied().unwrap_or(0.0);
            a + (b - a) * f
        })
        .collect();
    let fade = (ir.len() / 10).max(1);
    let n = ir.len();
    for (k, v) in ir[n.saturating_sub(fade)..].iter_mut().enumerate() {
        *v *= 1.0 - k as f32 / fade as f32;
    }
    let energy: f32 = ir.iter().map(|v| v * v).sum::<f32>().sqrt();
    if energy > 0.0 {
        // Normalise so the IR roughly preserves loudness of a broadband signal.
        let g = 0.7 / energy;
        ir.iter_mut().for_each(|v| *v *= g);
    }
    anyhow::ensure!(!ir.is_empty(), "impulse response is empty");
    Ok(ir)
}
