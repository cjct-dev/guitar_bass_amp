use std::f32::consts::PI;

use super::{Effect, EffectSpec};
use crate::dsp::{Lfo, Smoother};
use crate::params::{choice, log, pct, ParamSpec, Unit};

pub const PARAMS: &[ParamSpec] = &[
    choice("stages", "Stages", &["2", "4", "6", "8", "10", "12"], 1),
    log("rate", "Rate", 0.03, 8.0, 0.5, Unit::Hz),
    pct("depth", "Depth", 80.0),
    log("center", "Center", 150.0, 3000.0, 700.0, Unit::Hz),
    pct("feedback", "Feedback", 30.0),
    pct("mix", "Mix", 50.0),
];

pub static SPEC: EffectSpec = EffectSpec {
    id: "phaser",
    name: "Phaser",
    description: "Swept all-pass notches, from subtle swirl to deep whoosh.",
    params: PARAMS,
    meter: None,
};

const MAX_STAGES: usize = 12;

pub struct Phaser {
    sr: f32,
    stages: usize,
    z: [[f32; MAX_STAGES]; 2],
    fb_state: [f32; 2],
    lfo: Lfo,
    depth: Smoother,
    center: Smoother,
    fb: Smoother,
    mix: Smoother,
}

impl Phaser {
    pub fn new(sr: f32) -> Self {
        Self {
            sr,
            stages: 4,
            z: [[0.0; MAX_STAGES]; 2],
            fb_state: [0.0; 2],
            lfo: Lfo::default(),
            depth: Smoother::new(0.0, 30.0, sr),
            center: Smoother::new(700.0, 50.0, sr),
            fb: Smoother::new(0.0, 30.0, sr),
            mix: Smoother::new(0.0, 30.0, sr),
        }
    }
}

impl Effect for Phaser {
    fn set_params(&mut self, p: &[f32]) {
        let stages = (p[0] as usize + 1) * 2;
        if stages != self.stages {
            self.z = [[0.0; MAX_STAGES]; 2];
        }
        self.stages = stages.min(MAX_STAGES);
        self.lfo.set_rate(p[1], self.sr);
        self.depth.set(p[2] / 100.0);
        self.center.set(p[3]);
        self.fb.set(p[4] / 100.0 * 0.9);
        self.mix.set(p[5] / 100.0);
    }

    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: bool) -> bool {
        if !stereo {
            r.copy_from_slice(l);
        }
        let n = self.stages;
        let fmax = self.sr * 0.45;
        for i in 0..l.len() {
            self.lfo.advance();
            let depth = self.depth.next();
            let center = self.center.next();
            let fb = self.fb.next();
            let mix = self.mix.next();
            for (c, buf) in [&mut *l, &mut *r].into_iter().enumerate() {
                // +-2 octaves around the centre at full depth.
                let sweep = self.lfo.sine_at(0.25 * c as f32);
                let f = (center * (2.0 * depth * sweep).exp2()).min(fmax);
                let t = (PI * f / self.sr).tan();
                let a = (t - 1.0) / (t + 1.0);
                let x = buf[i];
                let mut s = x + fb * self.fb_state[c];
                for z in &mut self.z[c][..n] {
                    // First-order all-pass: y = a*x + z; z = x - a*y.
                    let y = a * s + *z;
                    *z = s - a * y;
                    s = y;
                }
                self.fb_state[c] = s;
                buf[i] = x * (1.0 - 0.5 * mix) + s * 0.5 * mix * 1.3;
            }
        }
        true
    }

    fn reset(&mut self) {
        self.z = [[0.0; MAX_STAGES]; 2];
        self.fb_state = [0.0; 2];
        self.depth.snap();
        self.center.snap();
        self.fb.snap();
        self.mix.snap();
    }
}
