//! The real-time signal chain. `Engine::process` runs on the audio thread:
//! it never allocates, locks or blocks.

use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;

use crate::dsp::{db_to_lin, lin_to_db, time_coef, DcBlocker, Smoother};
use crate::effects::{Effect, EffectContext, EffectKind, MAX_PARAMS, NUM_FX};
use crate::params::{Shared, IN_GAIN, OUT_LIMITER, OUT_VOLUME};

/// Internal processing block size; host buffers are processed in chunks.
pub const MAX_BLOCK: usize = 256;
/// Crossfade time when an effect is switched on/off (prevents clicks).
const FADE_MS: f32 = 8.0;

struct FxSlot {
    fx: Box<dyn Effect>,
    /// Current wet amount 0..1 used for click-free enable/disable.
    mix: f32,
}

/// Safety limiter: fast peak limiter at -1 dBFS followed by a soft clipper,
/// so nothing above 0 dBFS ever reaches the headphones.
struct Limiter {
    gain: f32,
    att: f32,
    rel: f32,
}

const LIMIT_THRESHOLD: f32 = 0.89; // -1 dBFS

impl Limiter {
    fn new(sr: f32) -> Self {
        Self { gain: 1.0, att: time_coef(0.3, sr), rel: time_coef(150.0, sr) }
    }

    #[inline]
    fn process(&mut self, l: f32, r: f32) -> (f32, f32) {
        let pk = l.abs().max(r.abs());
        let target = if pk > LIMIT_THRESHOLD { LIMIT_THRESHOLD / pk } else { 1.0 };
        let c = if target < self.gain { self.att } else { self.rel };
        self.gain = target + (self.gain - target) * c;
        (soft_clip(l * self.gain), soft_clip(r * self.gain))
    }
}

/// Transparent below 0.9, smoothly saturating to a hard ceiling of 1.0.
#[inline]
pub fn soft_clip(x: f32) -> f32 {
    let a = x.abs();
    if a <= 0.9 {
        x
    } else {
        let y = 0.9 + 0.1 * crate::dsp::fast_tanh((a - 0.9) / 0.1);
        y.copysign(x)
    }
}

pub struct Engine {
    shared: Arc<Shared>,
    slots: Vec<FxSlot>,
    in_gain: Smoother,
    out_gain: Smoother,
    dc: DcBlocker,
    limiter: Limiter,
    l: Vec<f32>,
    r: Vec<f32>,
    tl: Vec<f32>,
    tr: Vec<f32>,
    scratch: [f32; MAX_PARAMS],
    tuner_tx: Option<rtrb::Producer<f32>>,
    fade_step: f32,
}

impl Engine {
    pub fn new(sr: f32, shared: Arc<Shared>, ctx: &EffectContext, tuner_tx: Option<rtrb::Producer<f32>>) -> Self {
        let slots = EffectKind::ALL
            .iter()
            .map(|k| FxSlot { fx: k.create(sr, ctx), mix: if shared.slot(*k).is_enabled() { 1.0 } else { 0.0 } })
            .collect();
        Self {
            shared,
            slots,
            in_gain: Smoother::new(1.0, 20.0, sr),
            // Starts silent and fades in, so start-up never pops.
            out_gain: Smoother::new(0.0, 60.0, sr),
            dc: DcBlocker::new(8.0, sr),
            limiter: Limiter::new(sr),
            l: vec![0.0; MAX_BLOCK],
            r: vec![0.0; MAX_BLOCK],
            tl: vec![0.0; MAX_BLOCK],
            tr: vec![0.0; MAX_BLOCK],
            scratch: [0.0; MAX_PARAMS],
            tuner_tx,
            fade_step: 1.0 / (FADE_MS * 0.001 * sr),
        }
    }

    /// Process one host buffer: mono `input` to stereo `out_l` / `out_r`.
    pub fn process(&mut self, input: &[f32], out_l: &mut [f32], out_r: &mut [f32]) {
        let n = input.len().min(out_l.len()).min(out_r.len());
        let mut off = 0;
        while off < n {
            let m = (n - off).min(MAX_BLOCK);
            self.process_block(&input[off..off + m], &mut out_l[off..off + m], &mut out_r[off..off + m]);
            off += m;
        }
    }

    fn process_block(&mut self, input: &[f32], out_l: &mut [f32], out_r: &mut [f32]) {
        let m = input.len();
        let sh = &*self.shared;

        // ---- Input stage -------------------------------------------------
        self.in_gain.set(db_to_lin(sh.input.get(IN_GAIN)));
        let mut raw_peak = 0.0f32;
        for (dst, &x) in self.l[..m].iter_mut().zip(input) {
            raw_peak = raw_peak.max(x.abs());
            *dst = self.dc.process(x) * self.in_gain.next();
        }
        if raw_peak >= 0.999 {
            sh.input_clip.store(true, Relaxed);
        }
        sh.meter_in.update(crate::dsp::peak(&self.l[..m]));
        if let Some(tx) = self.tuner_tx.as_mut() {
            // Drops samples if the tuner thread falls behind; never blocks.
            let _ = tx.push_partial_slice(&self.l[..m]);
        }

        // ---- Effect chain ------------------------------------------------
        let mut stereo = false;
        if !sh.bypass.load(Relaxed) {
            let order = sh.order();
            for kind in order {
                let idx = kind as usize;
                let slot_sh = &sh.fx[idx];
                let enabled = slot_sh.is_enabled();
                let slot = &mut self.slots[idx];
                if !enabled && slot.mix == 0.0 {
                    continue;
                }
                let np = slot_sh.params.len().min(MAX_PARAMS);
                for (d, p) in self.scratch[..np].iter_mut().zip(slot_sh.params.iter()) {
                    *d = p.load();
                }
                slot.fx.set_params(&self.scratch[..np]);

                if enabled && slot.mix >= 1.0 {
                    stereo = slot.fx.process(&mut self.l[..m], &mut self.r[..m], stereo);
                } else {
                    // Crossfading in or out: run the effect on a copy and blend.
                    self.tl[..m].copy_from_slice(&self.l[..m]);
                    if stereo {
                        self.tr[..m].copy_from_slice(&self.r[..m]);
                    }
                    let out_st = slot.fx.process(&mut self.tl[..m], &mut self.tr[..m], stereo);
                    if out_st && !stereo {
                        self.r[..m].copy_from_slice(&self.l[..m]);
                    }
                    let (target, step) = if enabled { (1.0, self.fade_step) } else { (0.0, -self.fade_step) };
                    for i in 0..m {
                        slot.mix = (slot.mix + step).clamp(0.0, 1.0);
                        let w = slot.mix;
                        self.l[i] += (self.tl[i] - self.l[i]) * w;
                        if out_st {
                            self.r[i] += (self.tr[i] - self.r[i]) * w;
                        }
                    }
                    if slot.mix == target && !enabled {
                        // Fully faded out: clear tails so re-enabling is clean.
                        slot.fx.reset();
                    }
                    stereo = out_st;
                }
                slot_sh.meter.store(slot.fx.meter());
            }
        }
        if !stereo {
            self.r[..m].copy_from_slice(&self.l[..m]);
        }

        // ---- Output stage ------------------------------------------------
        let muted = sh.mute.load(Relaxed);
        let vol = if muted { 0.0 } else { db_to_lin(sh.output.get(OUT_VOLUME)) };
        self.out_gain.set(vol);
        let limit = sh.output.get(OUT_LIMITER) > 0.5;
        let mut peak = 0.0f32;
        let mut bad = false;
        for i in 0..m {
            let g = self.out_gain.next();
            let (mut a, mut b) = (self.l[i] * g, self.r[i] * g);
            if limit {
                (a, b) = self.limiter.process(a, b);
            } else {
                a = a.clamp(-1.0, 1.0);
                b = b.clamp(-1.0, 1.0);
            }
            // Never let a NaN reach the speakers.
            if !a.is_finite() || !b.is_finite() {
                a = 0.0;
                b = 0.0;
                bad = true;
            }
            peak = peak.max(a.abs()).max(b.abs());
            out_l[i] = a;
            out_r[i] = b;
        }
        sh.meter_out.update(peak);
        sh.out_limiting.store(if limit { lin_to_db(self.limiter.gain) } else { 0.0 });
        if bad {
            // An effect blew up (should never happen): clear all state.
            self.reset_all();
        }
    }

    /// Reset every effect (used after a recovered NaN or sample-rate change).
    pub fn reset_all(&mut self) {
        for s in &mut self.slots {
            s.fx.reset();
        }
    }

    pub fn num_fx(&self) -> usize {
        NUM_FX
    }
}
