use super::{Effect, EffectSpec, MeterKind};
use crate::dsp::{db_to_lin, time_coef};
use crate::params::{lin, log, ParamSpec, Unit};

pub const PARAMS: &[ParamSpec] = &[
    lin("threshold", "Threshold", -90.0, -20.0, -62.0, Unit::Db),
    log("hold", "Hold", 1.0, 500.0, 40.0, Unit::Ms),
    log("release", "Release", 5.0, 1000.0, 120.0, Unit::Ms),
    lin("range", "Range", -90.0, 0.0, -70.0, Unit::Db),
];

pub static SPEC: EffectSpec = EffectSpec {
    id: "gate",
    name: "Noise Gate",
    description: "Silences hum and hiss between notes. Put it first in the chain.",
    params: PARAMS,
    meter: Some(MeterKind::GateOpen),
};

pub struct Gate {
    sr: f32,
    env: f32,
    env_rel: f32,
    open_thr: f32,
    close_thr: f32,
    hold_samples: u32,
    hold_left: u32,
    gain: f32,
    floor: f32,
    att_coef: f32,
    rel_coef: f32,
    open: bool,
}

impl Gate {
    pub fn new(sr: f32) -> Self {
        Self {
            sr,
            env: 0.0,
            env_rel: time_coef(8.0, sr),
            open_thr: 0.0,
            close_thr: 0.0,
            hold_samples: 0,
            hold_left: 0,
            gain: 0.0,
            floor: 0.0,
            att_coef: time_coef(0.5, sr),
            rel_coef: 0.0,
            open: false,
        }
    }
}

impl Effect for Gate {
    fn set_params(&mut self, p: &[f32]) {
        self.open_thr = db_to_lin(p[0]);
        // 4 dB hysteresis stops chattering around the threshold.
        self.close_thr = db_to_lin(p[0] - 4.0);
        self.hold_samples = (p[1] * 0.001 * self.sr) as u32;
        self.rel_coef = time_coef(p[2], self.sr);
        self.floor = db_to_lin(p[3]);
    }

    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: bool) -> bool {
        for i in 0..l.len() {
            let x = if stereo { l[i].abs().max(r[i].abs()) } else { l[i].abs() };
            self.env = if x > self.env { x } else { x + (self.env - x) * self.env_rel };
            if self.env > self.open_thr {
                self.open = true;
                self.hold_left = self.hold_samples;
            } else if self.env < self.close_thr {
                if self.hold_left > 0 {
                    self.hold_left -= 1;
                } else {
                    self.open = false;
                }
            }
            let (target, c) = if self.open { (1.0, self.att_coef) } else { (self.floor, self.rel_coef) };
            self.gain = target + (self.gain - target) * c;
            l[i] *= self.gain;
            if stereo {
                r[i] *= self.gain;
            }
        }
        stereo
    }

    fn reset(&mut self) {
        self.env = 0.0;
        self.gain = 0.0;
        self.open = false;
        self.hold_left = 0;
    }

    fn meter(&self) -> f32 {
        self.gain
    }
}
