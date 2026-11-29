use super::{Effect, EffectSpec};
use crate::dsp::{DelayLine, OnePole, Smoother};
use crate::params::{log, pct, ParamSpec, Unit};

pub const PARAMS: &[ParamSpec] = &[
    pct("size", "Size", 55.0),
    pct("damping", "Damping", 45.0),
    log("predelay", "Pre-delay", 1.0, 200.0, 12.0, Unit::Ms),
    log("lowcut", "Low Cut", 20.0, 1000.0, 150.0, Unit::Hz),
    pct("width", "Width", 100.0),
    pct("mix", "Mix", 25.0),
];

pub static SPEC: EffectSpec = EffectSpec {
    id: "reverb",
    name: "Reverb",
    description: "Stereo room/hall reverb (Schroeder-Moorer / Freeverb topology).",
    params: PARAMS,
    meter: None,
};

// Freeverb tunings at 44.1 kHz, scaled to the host rate.
const COMBS: [usize; 8] = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617];
const ALLPASSES: [usize; 4] = [556, 441, 341, 225];
const SPREAD: usize = 23;
const NUM_COMBS: usize = 8;
const NUM_AP: usize = 4;

struct Comb {
    buf: Vec<f32>,
    idx: usize,
    store: f32,
}

impl Comb {
    fn new(len: usize) -> Self {
        Self { buf: vec![0.0; len.max(1)], idx: 0, store: 0.0 }
    }
    #[inline]
    fn process(&mut self, x: f32, feedback: f32, damp: f32) -> f32 {
        let out = self.buf[self.idx];
        self.store = out * (1.0 - damp) + self.store * damp;
        self.buf[self.idx] = x + self.store * feedback;
        self.idx += 1;
        if self.idx == self.buf.len() {
            self.idx = 0;
        }
        out
    }
    fn reset(&mut self) {
        self.buf.iter_mut().for_each(|v| *v = 0.0);
        self.store = 0.0;
    }
}

struct Allpass {
    buf: Vec<f32>,
    idx: usize,
}

impl Allpass {
    fn new(len: usize) -> Self {
        Self { buf: vec![0.0; len.max(1)], idx: 0 }
    }
    #[inline]
    fn process(&mut self, x: f32) -> f32 {
        let b = self.buf[self.idx];
        self.buf[self.idx] = x + b * 0.5;
        self.idx += 1;
        if self.idx == self.buf.len() {
            self.idx = 0;
        }
        b - x
    }
    fn reset(&mut self) {
        self.buf.iter_mut().for_each(|v| *v = 0.0);
    }
}

pub struct Reverb {
    sr: f32,
    combs: [[Comb; NUM_COMBS]; 2],
    aps: [[Allpass; NUM_AP]; 2],
    pre: DelayLine,
    low_cut: OnePole,
    predelay: Smoother,
    feedback: f32,
    damp: f32,
    width: Smoother,
    mix: Smoother,
}

impl Reverb {
    pub fn new(sr: f32) -> Self {
        let scale = sr / 44_100.0;
        let len = |n: usize, side: usize| ((n + side * SPREAD) as f32 * scale) as usize;
        Self {
            sr,
            combs: std::array::from_fn(|s| std::array::from_fn(|i| Comb::new(len(COMBS[i], s)))),
            aps: std::array::from_fn(|s| std::array::from_fn(|i| Allpass::new(len(ALLPASSES[i], s)))),
            pre: DelayLine::new((0.21 * sr) as usize),
            low_cut: OnePole::new(150.0, sr),
            predelay: Smoother::new(12.0 * 0.001 * sr, 50.0, sr),
            feedback: 0.84,
            damp: 0.2,
            width: Smoother::new(1.0, 30.0, sr),
            mix: Smoother::new(0.0, 30.0, sr),
        }
    }
}

impl Effect for Reverb {
    fn set_params(&mut self, p: &[f32]) {
        self.feedback = 0.7 + 0.28 * p[0] / 100.0;
        self.damp = 0.4 * p[1] / 100.0;
        self.predelay.set(p[2] * 0.001 * self.sr);
        self.low_cut.set_freq(p[3], self.sr);
        self.width.set(p[4] / 100.0);
        self.mix.set(p[5] / 100.0);
    }

    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: bool) -> bool {
        if !stereo {
            r.copy_from_slice(l);
        }
        let (fb, damp) = (self.feedback, self.damp);
        for i in 0..l.len() {
            let mono = 0.5 * (l[i] + r[i]);
            self.pre.write(mono);
            let d = self.predelay.next().max(1.0);
            let x = self.pre.read_linear(d);
            let x = (x - self.low_cut.lp(x)) * 0.015;
            let mut out = [0.0f32; 2];
            for s in 0..2 {
                let mut acc = 0.0;
                for c in &mut self.combs[s] {
                    acc += c.process(x, fb, damp);
                }
                for a in &mut self.aps[s] {
                    acc = a.process(acc);
                }
                out[s] = acc;
            }
            let width = self.width.next();
            let mix = self.mix.next();
            let w1 = 0.5 + 0.5 * width;
            let w2 = 0.5 - 0.5 * width;
            // Freeverb's wet gain is ~3x; the dry level stays put so turning
            // the mix up adds space rather than dropping the guitar.
            let wl = (out[0] * w1 + out[1] * w2) * 3.0;
            let wr = (out[1] * w1 + out[0] * w2) * 3.0;
            l[i] = l[i] * (1.0 - 0.3 * mix) + wl * mix;
            r[i] = r[i] * (1.0 - 0.3 * mix) + wr * mix;
        }
        true
    }

    fn reset(&mut self) {
        self.combs.iter_mut().flatten().for_each(Comb::reset);
        self.aps.iter_mut().flatten().for_each(Allpass::reset);
        self.pre.reset();
        self.low_cut.reset();
        self.predelay.snap();
        self.width.snap();
        self.mix.snap();
    }
}
