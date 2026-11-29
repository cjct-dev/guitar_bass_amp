use super::{Effect, EffectSpec, MeterKind};
use crate::dsp::{db_to_lin, lin_to_db, time_coef};
use crate::params::{lin, log, pct, ParamSpec, Unit};

pub const PARAMS: &[ParamSpec] = &[
    lin("threshold", "Threshold", -60.0, 0.0, -24.0, Unit::Db),
    log("ratio", "Ratio", 1.0, 20.0, 4.0, Unit::Ratio),
    log("attack", "Attack", 0.1, 100.0, 8.0, Unit::Ms),
    log("release", "Release", 10.0, 1500.0, 180.0, Unit::Ms),
    lin("makeup", "Makeup", 0.0, 30.0, 8.0, Unit::Db),
    pct("mix", "Mix", 100.0),
];

pub static SPEC: EffectSpec = EffectSpec {
    id: "comp",
    name: "Compressor",
    description: "Evens out dynamics and adds sustain. Mix < 100% gives parallel compression.",
    params: PARAMS,
    meter: Some(MeterKind::GainReduction),
};

const KNEE_DB: f32 = 6.0;

pub struct Compressor {
    sr: f32,
    thr: f32,
    slope: f32,
    att: f32,
    rel: f32,
    makeup: f32,
    mix: f32,
    gr_db: f32,
}

impl Compressor {
    pub fn new(sr: f32) -> Self {
        Self { sr, thr: 0.0, slope: 0.0, att: 0.0, rel: 0.0, makeup: 1.0, mix: 1.0, gr_db: 0.0 }
    }

    /// Static gain computer with a soft knee; returns gain change in dB (<= 0).
    #[inline]
    fn gain_db(&self, level_db: f32) -> f32 {
        let over = level_db - self.thr;
        if 2.0 * over < -KNEE_DB {
            0.0
        } else if 2.0 * over.abs() <= KNEE_DB {
            let t = over + KNEE_DB * 0.5;
            self.slope * t * t / (2.0 * KNEE_DB)
        } else {
            self.slope * over
        }
    }
}

impl Effect for Compressor {
    fn set_params(&mut self, p: &[f32]) {
        self.thr = p[0];
        self.slope = 1.0 / p[1].max(1.0) - 1.0;
        self.att = time_coef(p[2], self.sr);
        self.rel = time_coef(p[3], self.sr);
        self.makeup = db_to_lin(p[4]);
        self.mix = p[5] / 100.0;
    }

    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: bool) -> bool {
        for i in 0..l.len() {
            let x = if stereo { l[i].abs().max(r[i].abs()) } else { l[i].abs() };
            let target = self.gain_db(lin_to_db(x));
            // Attack when more reduction is needed, release otherwise.
            let c = if target < self.gr_db { self.att } else { self.rel };
            self.gr_db = target + (self.gr_db - target) * c;
            let g = db_to_lin(self.gr_db) * self.makeup;
            let wet = self.mix;
            let gain = wet * g + (1.0 - wet);
            l[i] *= gain;
            if stereo {
                r[i] *= gain;
            }
        }
        stereo
    }

    fn reset(&mut self) {
        self.gr_db = 0.0;
    }

    fn meter(&self) -> f32 {
        self.gr_db
    }
}
