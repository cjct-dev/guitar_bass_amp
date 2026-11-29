use super::{Effect, EffectSpec, ParamCache};
use crate::dsp::{db_to_lin, Biquad, BiquadCoefs, Smoother};
use crate::params::{lin, log, ParamSpec, Unit};

pub const PARAMS: &[ParamSpec] = &[
    lin("low_gain", "Low Gain", -15.0, 15.0, 0.0, Unit::Db),
    log("low_freq", "Low Freq", 30.0, 500.0, 100.0, Unit::Hz),
    lin("mid_gain", "Mid Gain", -15.0, 15.0, 0.0, Unit::Db),
    log("mid_freq", "Mid Freq", 150.0, 6000.0, 800.0, Unit::Hz),
    log("mid_q", "Mid Q", 0.3, 6.0, 1.0, Unit::None),
    lin("high_gain", "High Gain", -15.0, 15.0, 0.0, Unit::Db),
    log("high_freq", "High Freq", 1000.0, 12000.0, 4000.0, Unit::Hz),
    lin("level", "Level", -15.0, 15.0, 0.0, Unit::Db),
];

pub static SPEC: EffectSpec = EffectSpec {
    id: "eq",
    name: "Parametric EQ",
    description: "Low shelf, sweepable mid peak, high shelf.",
    params: PARAMS,
    meter: None,
};

pub struct Eq {
    sr: f32,
    bands: [[Biquad; 3]; 2],
    level: Smoother,
    cache: ParamCache<8>,
}

impl Eq {
    pub fn new(sr: f32) -> Self {
        Self { sr, bands: [[Biquad::default(); 3]; 2], level: Smoother::new(1.0, 20.0, sr), cache: Default::default() }
    }
}

impl Effect for Eq {
    fn set_params(&mut self, p: &[f32]) {
        if !self.cache.changed(p) {
            return;
        }
        let sr = self.sr;
        let c = [
            BiquadCoefs::low_shelf(sr, p[1], 0.707, p[0]),
            BiquadCoefs::peaking(sr, p[3], p[4], p[2]),
            BiquadCoefs::high_shelf(sr, p[6], 0.707, p[5]),
        ];
        for ch in &mut self.bands {
            for (b, c) in ch.iter_mut().zip(c) {
                b.set(c);
            }
        }
        self.level.set(db_to_lin(p[7]));
    }

    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: bool) -> bool {
        let start = self.level;
        for x in l.iter_mut() {
            let [a, b, c] = &mut self.bands[0];
            *x = c.process(b.process(a.process(*x))) * self.level.next();
        }
        if stereo {
            let mut lv = start;
            for x in r.iter_mut() {
                let [a, b, c] = &mut self.bands[1];
                *x = c.process(b.process(a.process(*x))) * lv.next();
            }
        }
        stereo
    }

    fn reset(&mut self) {
        self.bands.iter_mut().flatten().for_each(Biquad::reset);
        self.level.snap();
    }
}
