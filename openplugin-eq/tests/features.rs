//! Autogain, Delta and the tail: what 0.2.1 added to the engine.

use openplugin::dsp::Loudness;
use openplugin::prelude::*;
use openplugin_eq::params::{AUTOGAIN_INDEX, DELTA_INDEX, PARAMS};
use openplugin_eq::EqPlugin;

const SR: f32 = 48000.0;

/// Pink-ish noise at about -20 dBFS: steady material with energy in every band.
struct Noise {
    state: u32,
    low: f32,
}

impl Noise {
    fn new() -> Self {
        Self { state: 0x1234_5678, low: 0.0 }
    }

    fn next(&mut self) -> f32 {
        self.state = self.state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let white = (self.state >> 8) as f32 / 8_388_608.0 - 1.0;
        self.low += 0.05 * (white - self.low);
        (white * 0.3 + self.low * 2.0) * 0.2
    }
}

fn flat() -> EqPlugin {
    let mut plugin = EqPlugin::offline();
    plugin.prepare(SR, 512, 2);
    for band in 1..=6 {
        plugin.set_param(&format!("b{band}_type"), 0.0);
        plugin.set_param(&format!("b{band}_gain"), 0.0);
    }
    plugin
}

/// Runs `seconds` of noise through `plugin` and returns the input and the output, left channel.
fn run(plugin: &mut EqPlugin, noise: &mut Noise, seconds: f32) -> (Vec<f32>, Vec<f32>) {
    let (mut input, mut output) = (Vec::new(), Vec::new());
    for _ in 0..(seconds * SR / 512.0) as usize {
        let block: Vec<f32> = (0..512).map(|_| noise.next()).collect();
        let mut io = vec![block.clone(), block.clone()];
        plugin.process(&mut ChannelsMut::new(&mut io), 512);
        input.extend(block);
        output.extend(&io[0]);
    }
    (input, output)
}

fn rms_db(samples: &[f32]) -> f32 {
    let mean = samples.iter().map(|&s| f64::from(s) * f64::from(s)).sum::<f64>() / samples.len().max(1) as f64;
    10.0 * (mean.max(1.0e-30)).log10() as f32
}

fn lufs(samples: &[f32]) -> f32 {
    let mut meter = Loudness::new(SR);
    meter.push(&[samples, samples]);
    meter.integrated_lufs()
}

#[test]
fn the_new_parameters_come_after_the_old_ones() {
    assert_eq!(PARAMS.len(), 28);
    assert_eq!((PARAMS[24].id, PARAMS[25].id), ("phase", "trim"), "0.2.0's order is kept");
    assert_eq!((PARAMS[AUTOGAIN_INDEX].id, PARAMS[DELTA_INDEX].id), ("autogain", "delta"));
    let plugin = EqPlugin::offline();
    assert_eq!((plugin.param("autogain"), plugin.param("delta")), (Some(0.0), Some(0.0)), "both start off");
}

#[test]
fn delta_is_silent_when_the_equaliser_is_flat() {
    for mode in 0..3 {
        let mut plugin = flat();
        plugin.set_param("phase", mode as f32);
        plugin.set_param("delta", 1.0);
        let mut noise = Noise::new();
        let _ = run(&mut plugin, &mut noise, 0.5);
        let (input, output) = run(&mut plugin, &mut noise, 1.0);
        let null = rms_db(&output) - rms_db(&input);
        println!("PROBE case=delta_null mode={mode} null_db={null:.1}");
        assert!(null < -100.0, "phase mode {mode}: a flat equaliser leaves {null:.1} dB in Delta");
    }
}

#[test]
fn delta_is_the_output_minus_the_input_and_trim_applies_to_it() {
    for mode in 0..3 {
        let boost = |delta: f32, trim: f32| {
            let mut plugin = flat();
            plugin.set_param("phase", mode as f32);
            plugin.set_param("b3_freq", 1000.0);
            plugin.set_param("b3_gain", 9.0);
            plugin.set_param("delta", delta);
            plugin.set_param("trim", trim);
            let mut noise = Noise::new();
            let _ = run(&mut plugin, &mut noise, 0.5);
            let (input, output) = run(&mut plugin, &mut noise, 0.5);
            (input, output, plugin.latency())
        };
        let (input, wet, latency) = boost(0.0, 0.0);
        let (_, delta, _) = boost(1.0, 0.0);
        let (_, trimmed, _) = boost(1.0, -6.0);
        assert!(rms_db(&delta) > -60.0, "a boost is heard in Delta");
        // The first samples have no delayed input in this slice, so skip them.
        let worst = (latency..input.len()).map(|i| (delta[i] - (wet[i] - input[i - latency])).abs()).fold(0.0f32, f32::max);
        assert!(worst < 1.0e-4, "phase mode {mode}: Delta differs from output minus input by {worst}");
        let drop = rms_db(&trimmed) - rms_db(&delta);
        assert!((drop + 6.0).abs() < 0.05, "phase mode {mode}: -6 dB of trim moved Delta by {drop:.2} dB");
    }
}

#[test]
fn autogain_holds_the_output_at_the_loudness_of_the_input() {
    let measure = |autogain: f32| {
        let mut plugin = flat();
        plugin.set_param("b2_type", 3.0);
        plugin.set_param("b2_freq", 300.0);
        plugin.set_param("b2_gain", 12.0);
        plugin.set_param("b5_freq", 3000.0);
        plugin.set_param("b5_gain", 9.0);
        plugin.set_param("autogain", autogain);
        let mut noise = Noise::new();
        let _ = run(&mut plugin, &mut noise, 8.0);
        let (input, output) = run(&mut plugin, &mut noise, 6.0);
        lufs(&output) - lufs(&input)
    };
    let (off, on) = (measure(0.0), measure(1.0));
    println!("PROBE case=autogain off_lu={off:.2} on_lu={on:.2}");
    assert!(off > 3.0, "without autogain the boosts are {off:.1} LU louder");
    assert!(on.abs() <= 0.5, "with autogain the output is {on:.2} LU from the input");
}

#[test]
fn autogain_holds_through_silence_and_delta_plays_without_it() {
    let mut plugin = flat();
    plugin.set_param("b3_gain", 12.0);
    plugin.set_param("b3_q", 0.3);
    plugin.set_param("autogain", 1.0);
    let mut noise = Noise::new();
    let _ = run(&mut plugin, &mut noise, 8.0);
    let (_, before) = run(&mut plugin, &mut noise, 1.0);
    // Four seconds of silence: the gain must not climb while there is nothing to measure.
    for _ in 0..(4.0 * SR / 512.0) as usize {
        let mut io = vec![vec![0.0f32; 512]; 2];
        plugin.process(&mut ChannelsMut::new(&mut io), 512);
    }
    let (_, after) = run(&mut plugin, &mut noise, 0.25);
    let moved = rms_db(&after) - rms_db(&before);
    assert!(moved.abs() < 0.7, "the level moved {moved:.2} dB across a pause");

    // Delta: the difference is played at its own level, not turned up or down by autogain.
    let with = |autogain: f32| {
        let mut plugin = flat();
        plugin.set_param("b3_gain", 12.0);
        plugin.set_param("b3_q", 0.3);
        plugin.set_param("autogain", autogain);
        plugin.set_param("delta", 1.0);
        let mut noise = Noise::new();
        let _ = run(&mut plugin, &mut noise, 8.0);
        rms_db(&run(&mut plugin, &mut noise, 1.0).1)
    };
    let difference = with(1.0) - with(0.0);
    assert!(difference.abs() < 0.05, "autogain changed Delta by {difference:.2} dB");
}

#[test]
fn switching_delta_and_autogain_does_not_click() {
    // A steady low tone: any step in the output shows as a jump between neighbouring samples.
    let mut plugin = flat();
    plugin.set_param("b3_gain", 12.0);
    plugin.set_param("b3_freq", 100.0);
    let mut worst = 0.0f32;
    let mut last = 0.0f32;
    for block in 0..400 {
        match block {
            100 => drop(plugin.set_param("delta", 1.0)),
            200 => drop(plugin.set_param("delta", 0.0)),
            250 => drop(plugin.set_param("autogain", 1.0)),
            350 => drop(plugin.set_param("autogain", 0.0)),
            _ => {}
        }
        let mut io = vec![vec![0.0f32; 512]; 2];
        for (i, sample) in io[0].iter_mut().enumerate() {
            *sample = ((block * 512 + i) as f32 * std::f32::consts::TAU * 100.0 / SR).sin() * 0.25;
        }
        io[1] = io[0].clone();
        plugin.process(&mut ChannelsMut::new(&mut io), 512);
        for &sample in &io[0] {
            worst = worst.max((sample - last).abs());
            last = sample;
        }
    }
    // A 100 Hz tone at +12 dB moves 0.013 per sample at most. A click would be many times that.
    assert!(worst < 0.03, "the largest jump between samples was {worst}");
}

#[test]
fn the_tail_covers_the_ring_of_the_filters() {
    let mut plugin = flat();
    assert_eq!(plugin.tail(), Tail::None, "a flat equaliser does not ring");
    plugin.set_param("b1_type", 1.0);
    plugin.set_param("b1_freq", 30.0);
    plugin.set_param("b1_q", 4.0);
    let Tail::Finite(tail) = plugin.tail() else { panic!("a sharp high pass rings: {:?}", plugin.tail()) };
    // Noise, then silence: after the tail the output is below -90 dBFS.
    let mut noise = Noise::new();
    let _ = run(&mut plugin, &mut noise, 1.0);
    let mut quiet: Vec<f32> = Vec::new();
    while quiet.len() < tail as usize + 4096 {
        let mut io = vec![vec![0.0f32; 512]; 2];
        plugin.process(&mut ChannelsMut::new(&mut io), 512);
        quiet.extend(&io[0]);
    }
    let after = quiet[tail as usize..].iter().fold(0.0f32, |peak: f32, s: &f32| peak.max(s.abs()));
    let early = quiet[..2048].iter().fold(0.0f32, |peak: f32, s: &f32| peak.max(s.abs()));
    assert!(early > 1.0e-3, "the filter does ring: {early}");
    assert!(after < 3.2e-5, "after the reported tail of {tail} samples the output is still {after}");
    plugin.set_param("phase", 1.0);
    assert_eq!(plugin.tail(), Tail::Finite(1024), "linear phase rings for the length of its impulse");
}

/// The level of a steady sine through `plugin`, in dB against its input, after it has settled.
fn sine_gain_db(plugin: &mut EqPlugin, hz: f32) -> f32 {
    plugin.reset();
    let mut clock = 0usize;
    let mut out = Vec::new();
    for _ in 0..40 {
        let block: Vec<f32> = (0..512).map(|i| ((clock + i) as f32 * std::f32::consts::TAU * hz / SR).sin() * 0.1).collect();
        clock += 512;
        let mut io = vec![block.clone(), block];
        plugin.process(&mut ChannelsMut::new(&mut io), 512);
        out.extend(&io[0]);
    }
    rms_db(&out[out.len() / 2..]) - rms_db(&[0.1 * std::f32::consts::FRAC_1_SQRT_2; 16])
}

#[test]
fn the_bands_sound_like_the_curve_the_editor_draws() {
    // Every filter type, a boost and a cut, a narrow and a wide Q, checked at five frequencies.
    let freqs = [60.0, 400.0, 1000.0, 2500.0, 9000.0];
    let mut worst = 0.0f32;
    for kind in 0..5 {
        for (gain, q) in [(9.0, 0.5), (-12.0, 3.0), (4.0, 1.0)] {
            let mut plugin = flat();
            plugin.set_param("b3_type", kind as f32);
            plugin.set_param("b3_freq", 1000.0);
            plugin.set_param("b3_gain", gain);
            plugin.set_param("b3_q", q);
            let mut drawn = [0.0f32; 5];
            openplugin_eq::dsp::band_curve(plugin.values(), 2, SR, &freqs, &mut drawn);
            for (hz, expected) in freqs.into_iter().zip(drawn) {
                let heard = sine_gain_db(&mut plugin, hz);
                // Far down a pass filter's slope the level is too low to measure this way.
                if expected > -40.0 {
                    worst = worst.max((heard - expected).abs());
                    assert!((heard - expected).abs() < 0.05, "type {kind}, {gain} dB, Q {q} at {hz} Hz: heard {heard:.3}, drawn {expected:.3}");
                }
            }
        }
    }
    println!("PROBE case=response_match worst_db={worst:.4}");
}

#[test]
fn a_parameter_change_glides_and_arrives() {
    let tone = |clock: usize| (clock as f32 * std::f32::consts::TAU * 1000.0 / SR).sin() * 0.1;
    let mut plugin = flat();
    plugin.set_param("b3_freq", 1000.0);
    plugin.reset();
    let mut clock = 0usize;
    let mut run = |plugin: &mut EqPlugin, blocks: usize| {
        let mut out = Vec::new();
        for _ in 0..blocks {
            let block: Vec<f32> = (0..64).map(|i| tone(clock + i)).collect();
            clock += 64;
            let mut io = vec![block.clone(), block];
            plugin.process(&mut ChannelsMut::new(&mut io), 64);
            out.extend(&io[0]);
        }
        out
    };
    let _ = run(&mut plugin, 100);
    // +18 dB in one step: almost eight times the amplitude.
    plugin.set_param("b3_gain", 18.0);
    let glide = run(&mut plugin, 300);
    let peak_of = |samples: &[f32]| samples.iter().fold(0.0f32, |peak, s| peak.max(s.abs()));
    // The level rises in steps of one cycle at most a few percent apart, never in one jump.
    let cycles: Vec<f32> = glide.chunks(48).map(peak_of).collect();
    let largest_step = cycles.windows(2).map(|pair| pair[1] / pair[0].max(1.0e-6)).fold(0.0f32, f32::max);
    println!("PROBE case=glide largest_step_per_cycle={largest_step:.3} first_cycle={:.3} last_cycle={:.3}", cycles[0], cycles[cycles.len() - 1]);
    assert!(cycles[0] < 0.2, "the first cycle is still near the old level: {}", cycles[0]);
    assert!(largest_step < 1.25, "the level rose by a factor of {largest_step} within one cycle");
    assert!(cycles.windows(2).all(|pair| pair[1] >= pair[0] * 0.999), "the glide only rises");
    // It arrives: the end is the level of +18 dB, and it is where a fresh plugin with that gain is.
    let arrived = peak_of(&glide[glide.len() - 480..]);
    assert!((20.0 * (arrived / 0.1).log10() - 18.0).abs() < 0.05, "arrived at {arrived}");
    // After it has arrived nothing moves: the same input gives the same output, block after block.
    let (a, b) = (peak_of(&run(&mut plugin, 15)), peak_of(&run(&mut plugin, 15)));
    assert!((a / b - 1.0).abs() < 1.0e-4, "still moving: {a} then {b}");
}

#[test]
fn a_swept_band_stays_finite_and_bounded() {
    // The fastest automation a host can send: a new frequency, gain and Q every 16 samples.
    let mut plugin = flat();
    let mut noise = Noise::new();
    let mut peak = 0.0f32;
    for step in 0..6000 {
        let t = step as f32 / 6000.0;
        plugin.set_param("b3_freq", 20.0 * 1000.0f32.powf((t * 37.0).fract()));
        plugin.set_param("b3_gain", 18.0 * (t * 91.0).sin());
        plugin.set_param("b3_q", 0.2 + 7.8 * (t * 53.0).fract());
        plugin.set_param("b1_type", (step / 500 % 5) as f32);
        let block: Vec<f32> = (0..16).map(|_| noise.next()).collect();
        let mut io = vec![block.clone(), block];
        plugin.process(&mut ChannelsMut::new(&mut io), 16);
        assert!(io[0].iter().all(|s| s.is_finite()));
        peak = io[0].iter().fold(peak, |p: f32, s: &f32| p.max(s.abs()));
    }
    // The noise peaks near 0.5. Eighteen decibels of resonant boost stay well under this.
    assert!(peak < 12.0, "the sweep reached {peak}");
}
