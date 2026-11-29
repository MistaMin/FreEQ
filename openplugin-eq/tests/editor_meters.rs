//! The editor's meters: a sample-peak meter per channel, before the first band and after trim.
//! The bar jumps to a new peak at once and falls at 20 dB per second. The marker holds for
//! 1.5 seconds, then falls at the same rate. The number is the highest peak since the last click.

mod common;

use common::{middle, Rig};
use openplugin::core::Editor;
use openplugin::prelude::Plugin;
use openplugin_eq::dsp::{METER_FALL_DB_PER_S, METER_FLOOR_DB, METER_HOLD_S};

const TICK: f32 = 1.0 / 30.0;

fn flat(sample_rate: f32) -> Rig {
    let mut rig = Rig::at(sample_rate);
    for band in 1..=6 {
        rig.host_sets(&format!("b{band}_type"), 0.0);
        rig.host_sets(&format!("b{band}_gain"), 0.0);
    }
    // A host resets before it plays. Without it the bands would still be gliding to flat.
    rig.plugin.borrow_mut().reset();
    rig
}

fn sine(sample_rate: f32, hz: f32, db: f32) -> impl Fn(usize) -> f32 {
    let amplitude = 10.0_f32.powf(db / 20.0);
    move |n| (n as f32 * std::f32::consts::TAU * hz / sample_rate).sin() * amplitude
}

#[test]
fn a_sine_reads_its_level_at_every_frequency_and_rate() {
    for sample_rate in [44100.0, 48000.0, 96000.0] {
        for hz in [100.0, 1000.0, 10000.0] {
            let mut rig = flat(sample_rate);
            rig.host_sets("trim", -6.0);
            let tone = sine(sample_rate, hz, -12.0);
            let mut highest = METER_FLOOR_DB;
            for _ in 0..20 {
                rig.feed_with(8, TICK, |n| (tone(n), tone(n)));
                highest = highest.max(rig.editor.meters()[0].level_db);
            }
            let meters = rig.editor.meters();
            println!("PROBE case=meter_cal rate={sample_rate} hz={hz} in={:.2} out={:.2}", meters[0].level_db, meters[2].level_db);
            assert!((meters[0].level_db + 12.0).abs() < 0.15, "input at {hz} Hz, {sample_rate} Hz: {}", meters[0].level_db);
            assert!((meters[2].level_db + 18.0).abs() < 0.15, "output after -6 dB of trim: {}", meters[2].level_db);
            assert!(highest <= -12.0 + 0.01, "a peak meter does not overshoot: {highest}");
        }
    }
}

#[test]
fn the_bar_rises_at_once_and_each_channel_reads_its_own() {
    let mut rig = flat(48000.0);
    assert_eq!(rig.editor.meters().map(|m| m.level_db), [METER_FLOOR_DB; 4], "silent before any audio");
    let (loud, quiet) = (sine(48000.0, 1000.0, -6.0), sine(48000.0, 1000.0, -30.0));
    rig.feed_with(2, TICK, |n| (loud(n), quiet(n)));
    let meters = rig.editor.meters();
    assert!((meters[0].level_db + 6.0).abs() < 0.15 && (meters[1].level_db + 30.0).abs() < 0.15, "one tick is enough: {meters:?}");
    assert!((meters[2].level_db + 6.0).abs() < 0.15 && (meters[3].level_db + 30.0).abs() < 0.15, "the output too: {meters:?}");
    // Swapped: the bars follow the channels, they are not linked.
    let mut rig = flat(48000.0);
    rig.feed_with(2, TICK, |n| (quiet(n), loud(n)));
    let meters = rig.editor.meters();
    assert!((meters[0].level_db + 30.0).abs() < 0.15 && (meters[1].level_db + 6.0).abs() < 0.15, "{meters:?}");
}

#[test]
fn the_bar_falls_at_the_stated_rate_and_the_marker_holds_first() {
    for dt in [1.0 / 30.0, 1.0 / 60.0] {
        for stopped in [false, true] {
            let mut rig = flat(48000.0);
            let tone = sine(48000.0, 1000.0, -12.0);
            rig.feed_with(8, dt, |n| (tone(n), tone(n)));
            // Either the host sends silence, or it stops calling the plugin altogether.
            let step = |rig: &mut Rig| if stopped { rig.editor.tick(dt) } else { rig.feed_with(1, dt, |_| (0.0, 0.0)) };
            let mut at = 0.0;
            let (mut fell, mut held, mut after) = (0.0, 0.0, 0.0);
            while at < 2.5 {
                step(&mut rig);
                at += dt;
                let meter = rig.editor.meters()[0];
                if (at - 0.5).abs() < dt * 0.5 {
                    fell = -12.0 - meter.level_db;
                }
                if (at - (METER_HOLD_S - 0.1)).abs() < dt * 0.5 {
                    held = meter.hold_db;
                }
                if (at - 2.5).abs() < dt * 0.6 {
                    after = meter.hold_db;
                }
            }
            println!("PROBE case=meter_fall dt={dt:.4} stopped={stopped} fell_in_half_second={fell:.2} held={held:.2} marker_at_2_5s={after:.2}");
            let slack = METER_FALL_DB_PER_S * dt * 1.5;
            assert!((fell - METER_FALL_DB_PER_S * 0.5).abs() < slack, "the bar fell {fell} dB in half a second");
            assert!((held + 12.0).abs() < 0.15, "the marker still holds just before {METER_HOLD_S} s: {held}");
            let expected = -12.0 - METER_FALL_DB_PER_S * (2.5 - METER_HOLD_S);
            assert!((after - expected).abs() < slack + 0.2, "the marker at 2.5 s is {after}, expected {expected}");
        }
    }
}

#[test]
fn silence_reads_the_floor_and_the_number_holds_until_a_click() {
    let mut rig = flat(48000.0);
    assert!(rig.words().contains("-\u{221e}"), "no audio yet: the number is minus infinity");
    let tone = sine(48000.0, 1000.0, -8.7);
    rig.feed_with(8, TICK, |n| (tone(n), tone(n)));
    for _ in 0..300 {
        rig.feed_with(1, TICK, |_| (0.0, 0.0));
    }
    let meters = rig.editor.meters();
    assert_eq!(meters.map(|m| (m.level_db, m.hold_db)), [(METER_FLOOR_DB, METER_FLOOR_DB); 4], "ten seconds of silence");
    assert!(meters.iter().all(|m| m.level_db.is_finite() && m.hold_db.is_finite()));
    let held = rig.editor.held_peaks();
    assert!((held[0] + 8.7).abs() < 0.1 && (held[1] + 8.7).abs() < 0.1, "the numbers keep the highest peak: {held:?}");
    assert_eq!(rig.words().matches("-8.7\n").count(), 2, "both numbers still read -8.7:\n{}", rig.words());

    let (x, y) = middle(rig.editor.control_bounds(openplugin_eq::params::TRIM_INDEX));
    let _ = (x, y);
    let graph = rig.editor.graph_bounds();
    // The meters are right of the graph, at its height.
    rig.click(graph.0 + graph.2 + 70.0, graph.1 + graph.3 * 0.5);
    assert_eq!(rig.editor.held_peaks(), [METER_FLOOR_DB; 2], "a click on the meters clears the numbers");
    assert!(rig.gestures.borrow().is_empty(), "and moves no parameter");

    // Over full scale the number is red text with a plus sign, not a wrapped value.
    let hot = sine(48000.0, 1000.0, 3.0);
    rig.feed_with(8, TICK, |n| (hot(n), hot(n)));
    assert!(rig.words().contains("+3.0\n"), "{}", rig.words());
}
