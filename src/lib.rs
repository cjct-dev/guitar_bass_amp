//! Low-latency guitar & bass amp: DSP engine, effects, tuner and presets.
//! The binary (`main.rs`) adds the JACK audio backend wiring and the TUI.

pub mod audio;
pub mod dsp;
pub mod effects;
pub mod engine;
pub mod params;
pub mod presets;
pub mod tuner;
