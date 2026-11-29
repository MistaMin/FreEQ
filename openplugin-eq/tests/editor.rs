//! The editor draws the graph, the bands and the meters, and the mouse moves the parameters.

mod common;

use common::{gestures_are_whole, middle, Rig};
use openplugin::core::Editor;
use openplugin::dri::goodlookindri::scene::Cmd;
use openplugin_eq::params::{freq_index, gain_index, q_index, type_index, PHASE_INDEX, TRIM_INDEX, TYPE_CHOICES};

#[test]
fn editor_draws_the_graph_eq() {
    let mut rig = Rig::new();
    for _ in 0..4 {
        rig.feed(0.17);
    }
    let scene = rig.editor.scene();
    let mut text = String::new();
    let (mut curves, mut fills) = (0, 0);
    for cmd in &scene.cmds {
        match cmd {
            Cmd::Text { text: label, .. } => {
                text.push_str(label);
                text.push('\n');
            }
            Cmd::StrokePoly { .. } => curves += 1,
            Cmd::FillRect { .. } => fills += 1,
            _ => {}
        }
    }
    let peak = rig.editor.analyser().display_db().iter().copied().fold(-200.0_f32, f32::max);
    println!("{text}");
    println!("PROBE case=dri_fft frames={} peak_db={peak:.1}", rig.editor.analyser().frames_analysed());
    assert!(text.contains("FreEQ"), "title");
    assert!(text.contains("TRIM") && text.contains("OUTPUT"), "output section");
    assert!(text.contains("IN\n") && text.contains("OUT\n"), "input and output meters");
    for band in 1..=6 {
        assert!(text.contains(&format!("{band}\n")), "band {band}");
    }
    assert!(text.contains(TYPE_CHOICES[1]) && text.contains(TYPE_CHOICES[0]), "each card names its filter type");
    for name in ["FREQ", "GAIN", "Q\n", "PHASE", "Minimum", "Linear", "Analog ZL", "ANALYSER", "LIVE", "FREEZE", "OFF"] {
        assert!(text.contains(name), "{name}");
    }
    assert!(curves > 60, "the curves and the type symbols, {curves} pieces");
    assert!(fills > 200, "the analyser and band fills, {fills} columns");
    assert!(rig.editor.analyser().frames_analysed() >= 1, "FFT ran");
    assert!(peak > -50.0, "FFT of the test tone, peak {peak}");
    let meters = rig.editor.meters();
    assert!(meters[0].level_db > -20.0 && meters[2].level_db > -20.0, "the meters read the tone: {meters:?}");
}

#[test]
fn pointer_moves_a_node_and_selects_a_type() {
    let mut rig = Rig::new();
    let (freq_before, gain_before) = (rig.param("b3_freq"), rig.param("b3_gain"));
    let node = rig.editor.node_point(2);
    rig.drag(node, (node.0 + 80.0, node.1 - 30.0));
    let (freq_after, gain_after) = (rig.param("b3_freq"), rig.param("b3_gain"));
    println!("PROBE case=drag_node freq={freq_after:.1} gain={gain_after:.2}");
    assert!(freq_after > freq_before, "dragging right raises frequency");
    assert!(gain_after > gain_before, "dragging up raises gain");
    assert_eq!(rig.editor.values()[freq_index(2)], freq_after, "the editor shows what it sent");
    let moved = rig.editor.node_point(2);
    assert!((moved.0 - node.0 - 80.0).abs() < 1.0 && (moved.1 - node.1 + 30.0).abs() < 1.0, "the node follows the pointer: {moved:?}");

    // Band 2's type keys: the second key is high pass.
    let keys = rig.editor.control_bounds(type_index(1));
    let (x, y) = Rig::key(keys, 1, 5, false);
    rig.click(x, y);
    assert_eq!(rig.param("b2_type"), 1.0, "the second key is high pass");

    // The same key in a resized window is somewhere else, and is still hit.
    rig.editor.resize(1400, 914);
    let scaled = rig.editor.control_bounds(type_index(1));
    assert!(scaled.0 > keys.0 * 1.3 && scaled.2 > keys.2 * 1.3, "a larger window has larger keys: {scaled:?}");
    let (x, y) = Rig::key(scaled, 2, 5, false);
    rig.click(x, y);
    println!("PROBE case=resize_hit type={:.0}", rig.param("b2_type"));
    assert_eq!(rig.param("b2_type"), 2.0, "a resized window still hits the type keys");
    rig.editor.resize(980, 640);

    // Trim follows a vertical drag on its box: 200 points is the whole range.
    let trim = middle(rig.editor.control_bounds(TRIM_INDEX));
    rig.drag(trim, (trim.0, trim.1 - 50.0));
    assert!((rig.param("trim") - 12.0).abs() < 0.01, "50 points up is +12 dB of trim, got {}", rig.param("trim"));

    let (x, y) = Rig::key(rig.editor.control_bounds(PHASE_INDEX), 1, 3, true);
    rig.click(x, y);
    assert_eq!(rig.param("phase"), 1.0, "the middle phase key is linear phase");
    assert!(gestures_are_whole(&rig.gestures.borrow()), "every begin has its end: {:?}", rig.gestures.borrow());
}

#[test]
fn a_node_has_a_wheel_a_double_click_and_a_fine_drag() {
    let mut rig = Rig::new();
    let node = rig.editor.node_point(2);
    let q = rig.param("b3_q");
    rig.editor.wheel(node.0, node.1, 3.0);
    assert!(rig.param("b3_q") > q, "the wheel over a node raises its Q");

    // Shift makes the same travel a tenth as far.
    let mut coarse = Rig::new();
    coarse.drag(node, (node.0 + 100.0, node.1));
    let mut fine = Rig::new();
    fine.editor.modifiers_changed(openplugin::core::editor::Modifiers { shift: true, ..Default::default() });
    fine.drag(node, (node.0 + 100.0, node.1));
    let octaves = |rig: &Rig| (rig.param("b3_freq") / 500.0).log2();
    assert!((octaves(&fine) * 10.0 - octaves(&coarse)).abs() < 0.02, "fine {} coarse {}", octaves(&fine), octaves(&coarse));

    // A double click flattens the band, as one whole gesture.
    rig.gestures.borrow_mut().clear();
    rig.editor.mouse_down(node.0, node.1, 2);
    rig.editor.mouse_up(node.0, node.1);
    assert_eq!(rig.param("b3_gain"), 0.0);
    assert!(gestures_are_whole(&rig.gestures.borrow()));

    // Band 1 is a high pass: it has no gain, so up and down is its Q.
    let node = rig.editor.node_point(0);
    let (q, gain) = (rig.param("b1_q"), rig.param("b1_gain"));
    rig.drag(node, (node.0, node.1 - 40.0));
    assert!(rig.param("b1_q") > q, "dragging a pass filter up raises its Q");
    assert_eq!(rig.param("b1_gain"), gain, "and leaves its gain alone");
    assert_eq!(rig.editor.values()[q_index(0)], rig.param("b1_q"));
}

#[test]
fn values_from_the_host_move_the_picture_and_send_nothing_back() {
    let mut rig = Rig::new();
    let before = rig.editor.node_point(3);
    rig.host_sets("b4_freq", 200.0);
    rig.host_sets("b4_gain", -9.0);
    let after = rig.editor.node_point(3);
    assert!(after.0 < before.0 && after.1 > before.1, "the node went left and down: {before:?} to {after:?}");
    assert_eq!(rig.editor.values()[gain_index(3)], -9.0);
    assert!(rig.gestures.borrow().is_empty(), "a value from the host is not sent back to it");
}

/// The five symbols in band 1's type keys, left to right, each relative to its key's middle.
fn symbols(rig: &mut Rig) -> Vec<Vec<(i32, i32)>> {
    let (x, y, w, h) = rig.editor.control_bounds(type_index(0));
    let mut found = Vec::new();
    for cmd in &rig.editor.scene().cmds {
        if let Cmd::StrokePoly { pts, .. } = cmd {
            if pts.iter().all(|p| p.x >= x && p.x <= x + w && p.y >= y && p.y <= y + h) {
                let key = ((pts[0].x - x) / (w / 5.0)) as usize;
                let (cx, cy) = (x + (key as f32 + 0.5) * w / 5.0, y + h * 0.5);
                found.push(pts.iter().map(|p| (((p.x - cx) * 4.0).round() as i32, ((p.y - cy) * 4.0).round() as i32)).collect());
            }
        }
    }
    assert_eq!(found.len(), 5, "one symbol per filter type in band 1's keys");
    found
}

#[test]
fn every_filter_type_has_its_own_symbol() {
    let mut rig = Rig::new();
    rig.host_sets("b1_gain", 6.0);
    let shapes = symbols(&mut rig);
    for a in 0..shapes.len() {
        for b in a + 1..shapes.len() {
            assert_ne!(shapes[a], shapes[b], "types {a} and {b} draw the same symbol");
        }
    }
    let (first, last) = (|s: &Vec<(i32, i32)>| s[0].1, |s: &Vec<(i32, i32)>| s[s.len() - 1].1);
    // Screen y grows downward, so a larger y is a lower level.
    assert!(first(&shapes[1]) > last(&shapes[1]), "high pass rises from the left");
    assert!(first(&shapes[2]) < last(&shapes[2]), "low pass falls to the right");
    assert!(first(&shapes[3]) < last(&shapes[3]), "a low shelf is high on the left");
    assert!(first(&shapes[4]) > last(&shapes[4]), "a high shelf is high on the right");
    let top = |s: &Vec<(i32, i32)>| s.iter().map(|p| p.1).min().unwrap();
    assert!(top(&shapes[0]) < first(&shapes[0]), "a peak rises in the middle");

    // The selected type's symbol follows the gain: a cut turns the peak into a dip and flips a shelf.
    rig.host_sets("b1_gain", -6.0);
    rig.host_sets("b1_type", 0.0);
    let dip = &symbols(&mut rig)[0];
    assert!(dip.iter().map(|p| p.1).max().unwrap() > dip[0].1, "a cutting peak dips in the middle");
    rig.host_sets("b1_type", 3.0);
    let shelf = &symbols(&mut rig)[3];
    assert!(shelf[0].1 > shelf[shelf.len() - 1].1, "a cutting low shelf is low on the left");
}
