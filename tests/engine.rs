mod common;

use std::sync::Arc;
use std::time::Instant;

use assert_no_alloc::assert_no_alloc;
use common::*;
use guitar_bass_amp::dsp::Noise;
use guitar_bass_amp::effects::{EffectContext, EffectKind};
use guitar_bass_amp::engine::Engine;
use guitar_bass_amp::params::{Kind, Shared, OUT_VOLUME};
use guitar_bass_amp::presets::factory_presets;

// Any allocation inside `assert_no_alloc` aborts the test (debug builds).
#[cfg(debug_assertions)]
#[global_allocator]
static A: assert_no_alloc::AllocDisabler = assert_no_alloc::AllocDisabler;

fn ctx() -> EffectContext {
    // A small synthetic IR so the convolution path is exercised too.
    let ir: Vec<f32> = (0..512).map(|i| (-(i as f32) / 60.0).exp() * if i % 2 == 0 { 0.3 } else { -0.2 }).collect();
    EffectContext { ir: Some(Arc::new(ir)) }
}

fn test_signal(secs: f32) -> Vec<f32> {
    let mut x = pluck(82.41, secs, 0.5, 1);
    let mut n = Noise::new(5);
    for (i, v) in x.iter_mut().enumerate() {
        *v += 0.02 * n.next();
        if i % 20_000 == 0 {
            *v = 1.0; // full-scale impulses
        }
    }
    x
}

fn run(engine: &mut Engine, input: &[f32], block: usize) -> (Vec<f32>, Vec<f32>) {
    let mut l = vec![0.0; input.len()];
    let mut r = vec![0.0; input.len()];
    for ((i, ol), or) in input.chunks(block).zip(l.chunks_mut(block)).zip(r.chunks_mut(block)) {
        assert_no_alloc(|| engine.process(i, ol, or));
    }
    (l, r)
}

fn check(l: &[f32], r: &[f32], what: &str) {
    for (i, (&a, &b)) in l.iter().zip(r).enumerate() {
        assert!(a.is_finite() && b.is_finite(), "{what}: non-finite at {i}");
        assert!(a.abs() <= 1.0 && b.abs() <= 1.0, "{what}: exceeds full scale at {i}: {a} {b}");
    }
}

fn all_on(shared: &Shared) {
    for k in EffectKind::ALL {
        shared.slot(k).set_enabled(true);
    }
    shared.output.set(OUT_VOLUME, 0.0);
}

#[test]
fn all_effects_on_is_stable_and_allocation_free_for_any_block_size() {
    let input = test_signal(2.0);
    for block in [1, 17, 64, 128, 256, 300, 1024] {
        let shared = Arc::new(Shared::new());
        all_on(&shared);
        let mut e = Engine::new(SR, shared.clone(), &ctx(), None);
        let (l, r) = run(&mut e, &input, block);
        check(&l, &r, &format!("block {block}"));
        assert!(rms_db(&l) > -60.0, "block {block}: output is silent");
    }
}

#[test]
fn every_parameter_extreme_is_stable() {
    let input = test_signal(0.5);
    for k in EffectKind::ALL {
        let spec = k.spec();
        for (pi, p) in spec.params.iter().enumerate() {
            let values: Vec<f32> = match p.kind {
                Kind::Choice(opts) => (0..opts.len()).map(|v| v as f32).collect(),
                _ => vec![p.min, p.max],
            };
            for v in values {
                let shared = Arc::new(Shared::new());
                shared.output.set(OUT_VOLUME, 0.0);
                shared.slot(k).set_enabled(true);
                // Max everything else too for a worst case.
                for (j, q) in spec.params.iter().enumerate() {
                    if j != pi && !matches!(q.kind, Kind::Choice(_)) {
                        shared.slot(k).set(j, q.max);
                    }
                }
                shared.slot(k).set(pi, v);
                let mut e = Engine::new(SR, shared.clone(), &ctx(), None);
                let (l, r) = run(&mut e, &input, 64);
                check(&l, &r, &format!("{} {}={v}", spec.id, p.id));
            }
        }
    }
}

#[test]
fn toggling_and_reordering_while_running_is_clean() {
    let input = test_signal(3.0);
    let shared = Arc::new(Shared::new());
    shared.output.set(OUT_VOLUME, 0.0);
    let mut e = Engine::new(SR, shared.clone(), &ctx(), None);
    let mut l = vec![0.0; 64];
    let mut r = vec![0.0; 64];
    let mut order = EffectKind::ALL;
    for (n, chunk) in input.chunks(64).enumerate() {
        if n % 37 == 0 {
            let k = EffectKind::from_index(n / 37 % 14);
            let s = shared.slot(k);
            s.set_enabled(!s.is_enabled());
        }
        if n % 101 == 0 {
            order.rotate_left(1);
            shared.set_order(&order);
        }
        assert_no_alloc(|| e.process(chunk, &mut l, &mut r));
        check(&l, &r, "toggle");
    }
}

#[test]
fn bypass_passes_input_through() {
    let shared = Arc::new(Shared::new());
    shared.output.set(OUT_VOLUME, 0.0);
    shared.input.set(0, 0.0);
    shared.bypass.store(true, std::sync::atomic::Ordering::Relaxed);
    let mut e = Engine::new(SR, shared.clone(), &ctx(), None);
    let x: Vec<f32> = (0..48_000).map(|i| 0.3 * (i as f32 * 0.05).sin()).collect();
    let (l, _) = run(&mut e, &x, 64);
    // After the start-up fade, output equals input (DC blocker aside).
    let tail = &l[24_000..];
    let err = tail.iter().zip(&x[24_000..]).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
    assert!(err < 0.01, "bypass error {err}");
}

/// Renders a riff through every factory preset and prints loudness. Fails if
/// switching presets would jump in level by a lot.
#[test]
fn factory_presets_are_level_matched() {
    let mut riff = Vec::new();
    for (i, f) in [82.41f32, 110.0, 146.83, 98.0, 196.0, 123.47].iter().enumerate() {
        riff.extend(pluck(*f, 0.5, 0.35, 11 + i as u32));
    }
    let mut bass = Vec::new();
    for (i, f) in [41.2f32, 55.0, 73.42, 49.0].iter().enumerate() {
        bass.extend(pluck(*f, 0.75, 0.4, 21 + i as u32));
    }
    let mut levels = vec![];
    for p in factory_presets() {
        let shared = Arc::new(Shared::new());
        p.apply(&shared);
        shared.output.set(OUT_VOLUME, 0.0);
        let input = if p.category == "Bass" { &bass } else { &riff };
        let mut e = Engine::new(SR, shared.clone(), &ctx(), None);
        let (l, r) = run(&mut e, input, 64);
        check(&l, &r, &p.name);
        let db = rms_db(&l[4_800..]).max(rms_db(&r[4_800..]));
        println!("{:<24} {:>6.1} dB RMS", p.name, db);
        levels.push((p.name.clone(), db));
    }
    let mean = levels.iter().map(|l| l.1).sum::<f32>() / levels.len() as f32;
    for (name, db) in &levels {
        assert!((db - mean).abs() < 3.0, "{name} is {:+.1} dB from the average ({mean:.1})", db - mean);
    }
}

/// Real-time factor with everything enabled (run with --release --nocapture).
#[test]
fn benchmark_all_effects() {
    let input = test_signal(5.0);
    let shared = Arc::new(Shared::new());
    all_on(&shared);
    let mut e = Engine::new(SR, shared.clone(), &ctx(), None);
    let t = Instant::now();
    let _ = run(&mut e, &input, 64);
    let secs = t.elapsed().as_secs_f32();
    println!("all 14 effects: {:.1}x real-time ({:.2}% of one core)", 5.0 / secs, secs / 5.0 * 100.0);
}
