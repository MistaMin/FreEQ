//! Coverage and readability: every parameter has a control on the editor, text is whole, apart
//! and large enough, values show at most three digits, and a value can be typed.

mod common;

use common::{gestures_are_whole, middle, Rig};
use openplugin::core::Editor;
use openplugin::dri::goodlookindri::scene::Cmd;
use openplugin::dri::text as type_metrics;
use openplugin_eq::params::{freq_index, gain_index, q_index, AUTOGAIN_INDEX, DELTA_INDEX, PARAMS};

const SIZES: [(u32, u32); 3] = [(784, 512), (980, 640), (1568, 1024)];

#[test]
fn every_parameter_has_a_control_on_the_editor() {
    for (width, height) in SIZES {
        let mut rig = Rig::new();
        rig.editor.resize(width, height);
        let (width, height) = rig.editor.size();
        let bounds: Vec<_> = (0..PARAMS.len()).map(|param| rig.editor.control_bounds(param)).collect();
        for (param, &(x, y, w, h)) in bounds.iter().enumerate() {
            assert!(w >= 16.0 && h >= 16.0, "{} is large enough to hit: {w}x{h}", PARAMS[param].id);
            assert!(x >= 0.0 && y >= 0.0 && x + w <= width as f32 && y + h <= height as f32, "{} is inside the window", PARAMS[param].id);
            for (other, &(ox, oy, ow, oh)) in bounds.iter().enumerate().skip(param + 1) {
                let apart = x + w <= ox || ox + ow <= x || y + h <= oy || oy + oh <= y;
                assert!(apart, "{} and {} overlap", PARAMS[param].id, PARAMS[other].id);
            }
        }
        // Each control answers the mouse: a wheel turn over it moves its parameter and no other.
        for (param, info) in PARAMS.iter().enumerate() {
            rig.gestures.borrow_mut().clear();
            let before = rig.param(info.id);
            let (x, y) = middle(bounds[param]);
            if matches!(info.unit, openplugin::prelude::Unit::Toggle) {
                rig.click(x, y);
            } else {
                rig.editor.wheel(x, y, if before < info.max { 1.0 } else { -1.0 });
            }
            assert_ne!(rig.param(info.id), before, "the control of {} moves it", info.id);
            let touched: Vec<u32> = rig.gestures.borrow().iter().filter_map(|g| match g {
                openplugin::core::editor::Gesture::Perform(index, _) => Some(*index),
                _ => None,
            }).collect();
            assert!(touched.iter().all(|&index| index as usize == param), "{} moved others: {touched:?}", info.id);
            assert!(gestures_are_whole(&rig.gestures.borrow()));
        }
    }
}

/// A box in points (x, y, width, height), a text size and the words.
type Label = ((f32, f32, f32, f32), f32, String);

/// Every piece of text the editor draws.
fn texts(rig: &mut Rig) -> Vec<Label> {
    rig.editor
        .scene()
        .cmds
        .iter()
        .filter_map(|cmd| match cmd {
            Cmd::Text { at, text, size, center, .. } => {
                let (w, h) = (type_metrics::width(text, *size), size * 0.9);
                let x = if *center { at.x - w * 0.5 } else { at.x };
                Some(((x, at.y - h * 0.5, w, h), *size, text.clone()))
            }
            _ => None,
        })
        .collect()
}

/// The states that make the longest texts and show everything that can appear.
fn worst_case(rig: &mut Rig) {
    for band in 1..=6 {
        rig.host_sets(&format!("b{band}_type"), 4.0);
        rig.host_sets(&format!("b{band}_freq"), 12345.0);
        rig.host_sets(&format!("b{band}_gain"), -18.0);
        rig.host_sets(&format!("b{band}_q"), 8.0);
    }
    rig.host_sets("trim", -24.0);
    rig.host_sets("phase", 1.0);
    rig.host_sets("autogain", 1.0);
    rig.host_sets("delta", 1.0);
    rig.feed(0.17);
}

#[test]
fn text_is_whole_apart_and_readable() {
    for (width, height) in SIZES {
        for worst in [false, true] {
            let mut rig = Rig::new();
            rig.editor.resize(width, height);
            if worst {
                worst_case(&mut rig);
            }
            let (width, height) = rig.editor.size();
            let graph = rig.editor.graph_bounds();
            let all = texts(&mut rig);
            assert!(all.len() > 60, "the editor has its legends: {}", all.len());
            for ((x, y, w, h), size, text) in &all {
                assert!(*size >= 8.0, "'{text}' is {size:.1} points at {width}x{height}");
                assert!(*x >= 0.0 && *y >= 0.0 && x + w <= width as f32 && y + h <= height as f32, "'{text}' leaves the window at {width}x{height}");
            }
            // Text on the graph (node numbers, the Delta plate) may cross; everything else may not.
            // A node on the edge of the graph has its number half outside, so the middle decides.
            let edge = 12.0 * width as f32 / 980.0;
            let on_graph = |b: &(f32, f32, f32, f32)| {
                let (cx, cy) = (b.0 + b.2 * 0.5, b.1 + b.3 * 0.5);
                cx >= graph.0 - edge && cx <= graph.0 + graph.2 + edge && cy >= graph.1 - edge && cy <= graph.1 + graph.3 + edge
            };
            let fixed: Vec<_> = all.iter().filter(|(bounds, _, _)| !on_graph(bounds)).collect();
            for (index, (a, _, first)) in fixed.iter().enumerate() {
                for (b, _, second) in fixed.iter().skip(index + 1) {
                    let apart = a.0 + a.2 <= b.0 || b.0 + b.2 <= a.0 || a.1 + a.3 <= b.1 || b.1 + b.3 <= a.1;
                    assert!(apart, "'{first}' and '{second}' overlap at {width}x{height} (worst case: {worst})");
                }
            }
            // A value and its name share a box: the value must stay inside its own box.
            for (param, info) in PARAMS.iter().enumerate() {
                let (bx, _, bw, _) = rig.editor.control_bounds(param);
                let (cx, cy) = middle(rig.editor.control_bounds(param));
                for ((x, y, w, h), _, text) in all.iter().filter(|((x, y, w, h), _, _)| *x <= cx + bw * 0.5 && x + w >= cx - bw * 0.5 && *y <= cy && y + h >= cy) {
                    let _ = (y, h);
                    assert!(*x >= bx && x + w <= bx + bw, "'{text}' is wider than the control of {} at {width}x{height}", info.id);
                }
            }
        }
    }
}

#[test]
fn values_show_at_most_three_digits() {
    for normalized in [0.0, 0.31, 0.5, 0.77, 1.0] {
        let mut rig = Rig::new();
        for info in PARAMS.iter() {
            rig.host_sets(info.id, info.from_normalized(normalized));
        }
        rig.feed(0.17);
        // A node under the pointer shows its values too.
        let node = rig.editor.node_point(2);
        rig.editor.mouse_move(node.0, node.1);
        for word in rig.words().split(['\n', ' ']) {
            let digits = word.chars().filter(char::is_ascii_digit).count();
            assert!(digits <= 3, "'{word}' has {digits} digits (controls at {normalized})");
            assert!(!word.starts_with("-0.0") && word != "-0", "'{word}' is a negative zero");
        }
    }
    // The texts at the ends of each range, as the manual gives them.
    let mut rig = Rig::new();
    rig.host_sets("b1_freq", 20.0);
    rig.host_sets("b2_freq", 999.0);
    rig.host_sets("b3_freq", 1000.0);
    rig.host_sets("b4_freq", 20000.0);
    rig.host_sets("b2_gain", -18.0);
    rig.host_sets("b3_gain", 18.0);
    rig.host_sets("b4_gain", 0.0);
    rig.host_sets("b3_q", 0.2);
    rig.host_sets("b4_q", 8.0);
    rig.host_sets("trim", 24.0);
    let words = rig.words();
    for expected in ["20 Hz", "999 Hz", "1.00 kHz", "20.0 kHz", "-18.0 dB", "+18.0 dB", "0.0 dB", "0.20", "8.00", "+24.0 dB"] {
        assert!(words.contains(&format!("{expected}\n")), "'{expected}' is shown:\n{words}");
    }
}

#[test]
fn a_value_can_be_typed() {
    let mut rig = Rig::new();
    let type_into = |rig: &mut Rig, param: usize, text: &str| {
        let (x, y) = middle(rig.editor.control_bounds(param));
        rig.editor.mouse_down(x, y, 2);
        rig.editor.mouse_up(x, y);
        let field = rig.editor.take_text_edit().expect("a double click opens a text field");
        assert!(!field.text.is_empty() && !field.label.is_empty());
        let accepted = rig.editor.text_edit_commit(text);
        if !accepted {
            rig.editor.text_edit_cancel();
        }
        accepted
    };
    assert!(type_into(&mut rig, freq_index(2), "1.5 kHz"));
    assert_eq!(rig.param("b3_freq"), 1500.0);
    assert!(type_into(&mut rig, freq_index(2), "250"));
    assert_eq!(rig.param("b3_freq"), 250.0);
    assert!(type_into(&mut rig, gain_index(2), "-3 dB"));
    assert_eq!(rig.param("b3_gain"), -3.0);
    assert!(type_into(&mut rig, q_index(2), "0.7"));
    assert!((rig.param("b3_q") - 0.7).abs() < 1.0e-6);
    assert!(type_into(&mut rig, gain_index(2), "99"), "a value past the range is accepted");
    assert_eq!(rig.param("b3_gain"), 18.0, "and clamped");
    assert!(!type_into(&mut rig, gain_index(2), "loud"), "words are refused");
    assert_eq!(rig.param("b3_gain"), 18.0);
    assert_eq!(rig.editor.values()[gain_index(2)], 18.0, "the editor shows what it sent");
    assert!(gestures_are_whole(&rig.gestures.borrow()));
}

#[test]
fn the_header_keys_switch_autogain_and_delta() {
    let mut rig = Rig::new();
    assert!(!rig.words().contains("you hear only"), "Delta is off");
    let (x, y) = middle(rig.editor.control_bounds(DELTA_INDEX));
    rig.click(x, y);
    assert_eq!(rig.param("delta"), 1.0);
    assert!(rig.words().contains("you hear only what the equaliser changes"), "the plot says Delta is on");
    rig.click(x, y);
    assert_eq!(rig.param("delta"), 0.0);

    let (x, y) = middle(rig.editor.control_bounds(AUTOGAIN_INDEX));
    assert!(rig.words().contains("AUTOGAIN\n"), "off: the key shows no amount");
    rig.click(x, y);
    assert_eq!(rig.param("autogain"), 1.0);
    // The default curve boosts, so after a while the key shows a whole negative number of dB.
    for _ in 0..200 {
        rig.feed_with(8, 1.0 / 30.0, |n| {
            let x = ((n as f32 * 0.05).sin() + (n as f32 * 0.31).sin() + (n as f32 * 1.3).sin()) * 0.1;
            (x, x)
        });
    }
    let words = rig.words();
    let shown = words.lines().find(|line| line.starts_with("AUTOGAIN")).unwrap().to_string();
    println!("PROBE case=autogain_readout text='{shown}'");
    let amount: i32 = shown.trim_start_matches("AUTOGAIN").trim().trim_end_matches(" dB").parse().expect("a whole number of dB");
    assert!((-12..0).contains(&amount), "{shown}");
    assert!(gestures_are_whole(&rig.gestures.borrow()));
}
