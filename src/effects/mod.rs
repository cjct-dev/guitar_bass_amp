//! Effect registry. Each effect is a self-contained, allocation-free (after
//! construction) processor with a static parameter description.

pub mod amp;
pub mod cab;
pub mod chorus;
pub mod compressor;
pub mod delay;
pub mod drive;
pub mod eq;
pub mod flanger;
pub mod gate;
pub mod octaver;
pub mod phaser;
pub mod reverb;
pub mod tremolo;
pub mod wah;

use std::sync::Arc;

use crate::params::ParamSpec;

/// Maximum number of parameters any effect has.
pub const MAX_PARAMS: usize = 12;

pub trait Effect: Send {
    /// Called once per block with the current parameter values, in the order
    /// of the effect's `ParamSpec` list.
    fn set_params(&mut self, p: &[f32]);

    /// Process in place. When `stereo` is false only `l` carries signal and
    /// `r` must be treated as garbage. Returns whether the output is stereo;
    /// if true, both `l` and `r` must have been written.
    fn process(&mut self, l: &mut [f32], r: &mut [f32], stereo: bool) -> bool;

    /// Clear internal state (delay lines, filter memories).
    fn reset(&mut self);

    /// Optional readout shown in the UI (meaning depends on the effect).
    fn meter(&self) -> f32 {
        0.0
    }
}

pub struct EffectSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub params: &'static [ParamSpec],
    /// Label for the `meter()` readout, if the effect provides one.
    pub meter: Option<MeterKind>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MeterKind {
    /// Gain reduction in dB (<= 0).
    GainReduction,
    /// Gate gain 0..1.
    GateOpen,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum EffectKind {
    Gate,
    Compressor,
    Wah,
    Octaver,
    Drive,
    Amp,
    Eq,
    Cab,
    Chorus,
    Flanger,
    Phaser,
    Tremolo,
    Delay,
    Reverb,
}

pub const NUM_FX: usize = 14;

impl EffectKind {
    /// Default (and conventional) signal-chain order.
    pub const ALL: [EffectKind; NUM_FX] = [
        EffectKind::Gate,
        EffectKind::Compressor,
        EffectKind::Wah,
        EffectKind::Octaver,
        EffectKind::Drive,
        EffectKind::Amp,
        EffectKind::Eq,
        EffectKind::Cab,
        EffectKind::Chorus,
        EffectKind::Flanger,
        EffectKind::Phaser,
        EffectKind::Tremolo,
        EffectKind::Delay,
        EffectKind::Reverb,
    ];

    pub fn from_index(i: usize) -> Self {
        Self::ALL[i.min(NUM_FX - 1)]
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.spec().id == id)
    }

    pub fn spec(self) -> &'static EffectSpec {
        match self {
            EffectKind::Gate => &gate::SPEC,
            EffectKind::Compressor => &compressor::SPEC,
            EffectKind::Wah => &wah::SPEC,
            EffectKind::Octaver => &octaver::SPEC,
            EffectKind::Drive => &drive::SPEC,
            EffectKind::Amp => &amp::SPEC,
            EffectKind::Eq => &eq::SPEC,
            EffectKind::Cab => &cab::SPEC,
            EffectKind::Chorus => &chorus::SPEC,
            EffectKind::Flanger => &flanger::SPEC,
            EffectKind::Phaser => &phaser::SPEC,
            EffectKind::Tremolo => &tremolo::SPEC,
            EffectKind::Delay => &delay::SPEC,
            EffectKind::Reverb => &reverb::SPEC,
        }
    }

    /// Index of a parameter by id (panics on typos, which tests catch).
    pub fn param(self, id: &str) -> usize {
        self.spec()
            .params
            .iter()
            .position(|p| p.id == id)
            .unwrap_or_else(|| panic!("unknown param {id} for {}", self.spec().id))
    }

    pub fn create(self, sr: f32, ctx: &EffectContext) -> Box<dyn Effect> {
        match self {
            EffectKind::Gate => Box::new(gate::Gate::new(sr)),
            EffectKind::Compressor => Box::new(compressor::Compressor::new(sr)),
            EffectKind::Wah => Box::new(wah::Wah::new(sr)),
            EffectKind::Octaver => Box::new(octaver::Octaver::new(sr)),
            EffectKind::Drive => Box::new(drive::Drive::new(sr)),
            EffectKind::Amp => Box::new(amp::Amp::new(sr)),
            EffectKind::Eq => Box::new(eq::Eq::new(sr)),
            EffectKind::Cab => Box::new(cab::Cab::new(sr, ctx.ir.clone())),
            EffectKind::Chorus => Box::new(chorus::Chorus::new(sr)),
            EffectKind::Flanger => Box::new(flanger::Flanger::new(sr)),
            EffectKind::Phaser => Box::new(phaser::Phaser::new(sr)),
            EffectKind::Tremolo => Box::new(tremolo::Tremolo::new(sr)),
            EffectKind::Delay => Box::new(delay::Delay::new(sr)),
            EffectKind::Reverb => Box::new(reverb::Reverb::new(sr)),
        }
    }
}

/// Resources handed to effects at construction time.
#[derive(Clone, Default)]
pub struct EffectContext {
    /// Optional cabinet impulse response, already resampled to the host rate.
    pub ir: Option<Arc<Vec<f32>>>,
}

/// Helper: did any parameter change since the last block?
#[derive(Clone, Copy, Debug)]
pub struct ParamCache<const N: usize> {
    vals: [f32; N],
    init: bool,
}

impl<const N: usize> Default for ParamCache<N> {
    fn default() -> Self {
        Self { vals: [0.0; N], init: false }
    }
}

impl<const N: usize> ParamCache<N> {
    /// Returns true if `p` differs from the cached values (and stores them).
    pub fn changed(&mut self, p: &[f32]) -> bool {
        let n = p.len().min(N);
        if self.init && self.vals[..n] == p[..n] {
            return false;
        }
        self.vals[..n].copy_from_slice(&p[..n]);
        self.init = true;
        true
    }
    pub fn invalidate(&mut self) {
        self.init = false;
    }
}
