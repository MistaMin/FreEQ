//! Repainting only what changed gives the same pixels as repainting everything, and a frame
//! is cheap enough for a 30 Hz editor.

mod common;

use common::{middle, Rig};
use openplugin::core::Editor;
use openplugin_eq::params::{type_index, TRIM_INDEX};
use openplugin_eq::SpectrumMode;

/// One session, the same for every rig. Each step is one frame.
fn step(rig: &mut Rig, index: usize) {
    let node = rig.editor.node_point(2);
    match index {
        0..=3 => rig.feed(0.17),
        4 => rig.editor.mouse_move(node.0, node.1),
        5 => rig.editor.mouse_down(node.0, node.1, 1),
        6 => rig.editor.mouse_move(node.0 + 60.0, node.1 + 45.0),
        7 => {
            rig.feed(0.31);
            rig.editor.mouse_move(node.0 - 130.0, node.1 - 90.0);
        }
        8 => rig.editor.mouse_up(node.0, node.1),
        9 => {
            let (x, y) = Rig::key(rig.editor.control_bounds(type_index(4)), 3, 5, false);
            rig.click(x, y);
        }
        10 => {
            let (x, y) = middle(rig.editor.control_bounds(TRIM_INDEX));
            rig.editor.mouse_down(x, y, 1);
            rig.editor.mouse_move(x, y - 20.0);
        }
        11 => rig.editor.mouse_up(0.0, 0.0),
        12 => rig.host_sets("b6_gain", -11.0),
        13 => rig.host_sets("phase", 2.0),
        14 => {
            let (x, y) = middle(rig.editor.analyser_key_bounds(SpectrumMode::Frozen));
            rig.click(x, y);
        }
        15 => rig.feed(0.05),
        16 => {
            let (x, y) = middle(rig.editor.analyser_key_bounds(SpectrumMode::Off));
            rig.click(x, y);
        }
        17 => rig.editor.mouse_move(-1.0, -1.0),
        18 => {
            let (x, y) = middle(rig.editor.analyser_key_bounds(SpectrumMode::Live));
            rig.click(x, y);
            rig.feed(0.4);
        }
        19 => rig.editor.focus_changed(false),
        20 => rig.host_sets("delta", 1.0),
        21 => {
            let (x, y) = middle(rig.editor.control_bounds(openplugin_eq::params::AUTOGAIN_INDEX));
            rig.click(x, y);
        }
        22..=24 => rig.feed(0.23),
        25 => rig.host_sets("delta", 0.0),
        // The signal stops: the meters and the analyser fall.
        _ => rig.editor.tick(1.0 / 30.0),
    }
}

#[test]
fn a_partial_repaint_equals_a_full_one() {
    for scale in [1.0f32, 1.5, 2.0] {
        let (mut partial, mut full) = (Rig::new(), Rig::new());
        full.editor.set_always_full(true);
        let mut small = 0;
        for index in 0..30 {
            step(&mut partial, index);
            step(&mut full, index);
            let damage = partial.editor.damage();
            if matches!(&damage, Some(rects) if rects.iter().map(|r| r.w * r.h).sum::<f32>() < 0.5 * 980.0 * 640.0) {
                small += 1;
            }
            let (a, b) = (partial.editor.render(scale).pixels.to_vec(), full.editor.render(scale).pixels.to_vec());
            let width = (980.0 * scale).round() as usize;
            let differing: Vec<(usize, usize)> =
                a.iter().zip(&b).enumerate().filter(|(_, (x, y))| x != y).map(|(i, _)| (i % width, i / width)).collect();
            let corner = |pick: fn(usize, usize) -> usize, start: usize| {
                differing.iter().fold((start, start), |(x, y), p| (pick(x, p.0), pick(y, p.1)))
            };
            assert!(
                differing.is_empty(),
                "scale {scale}, step {index}: {} pixels differ from a full repaint, from {:?} to {:?}",
                differing.len(),
                corner(usize::min, usize::MAX),
                corner(usize::max, 0)
            );
        }
        assert!(small >= 5, "the session has partial repaints to compare, {small} steps");
    }
}

#[test]
fn an_idle_editor_repaints_nothing() {
    let mut rig = Rig::new();
    rig.editor.set_analyser_mode(SpectrumMode::Off);
    let _ = rig.editor.render(1.0);
    for _ in 0..5 {
        rig.editor.tick(1.0 / 30.0);
        assert_eq!(rig.editor.damage(), Some(Vec::new()), "no signal and no input: nothing to draw");
    }
}

/// `cargo test --release --test damage frame_cost -- --ignored --nocapture`
#[test]
#[ignore = "a benchmark: prints the time per frame"]
fn frame_cost() {
    for (name, mode) in [("live", SpectrumMode::Live), ("off", SpectrumMode::Off)] {
        for scale in [1.0f32, 2.0] {
            let mut rig = Rig::new();
            rig.editor.set_analyser_mode(mode);
            for _ in 0..4 {
                rig.feed(0.17);
            }
            let _ = rig.editor.render(scale);
            let (mut worst, mut total, mut dirty) = (0.0f64, 0.0f64, 0.0f32);
            const FRAMES: usize = 30;
            for frame in 0..FRAMES {
                // Noise-like audio, so the analyser and the meters change on every frame.
                rig.feed(0.17 + frame as f32 * 0.013);
                let started = std::time::Instant::now();
                let damage = rig.editor.damage();
                let _ = rig.editor.render(scale);
                let ms = started.elapsed().as_secs_f64() * 1000.0;
                dirty += damage.map_or(980.0 * 640.0, |rects| rects.iter().map(|r| r.w * r.h).sum::<f32>());
                worst = worst.max(ms);
                total += ms;
            }
            println!(
                "FRAME analyser={name} scale={scale} mean_ms={:.2} worst_ms={worst:.2} dirty_pct={:.0}",
                total / FRAMES as f64,
                dirty / FRAMES as f32 / (980.0 * 640.0) * 100.0
            );
        }
    }
}

/// `FREEQ_SHOTS=dir cargo test --release --test damage shots -- --ignored` writes pictures of
/// the editor's states, for a person to look at.
#[test]
#[ignore = "writes pictures"]
fn shots() {
    let Ok(dir) = std::env::var("FREEQ_SHOTS") else { return };
    let save = |rig: &mut Rig, name: &str, scale: f32| {
        let frame = rig.editor.render(scale);
        let mut bytes = format!("P6\n{} {}\n255\n", frame.width, frame.height).into_bytes();
        bytes.extend(frame.pixels.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]));
        std::fs::write(format!("{dir}/{name}.ppm"), bytes).unwrap();
    };
    let music = |rig: &mut Rig| {
        for step in [0.05, 0.17, 0.31, 0.9, 0.02, 0.6] {
            rig.feed(step);
        }
    };
    let mut rig = Rig::new();
    music(&mut rig);
    let node = rig.editor.node_point(2);
    rig.editor.mouse_move(node.0, node.1);
    save(&mut rig, "node-hover", 2.0);
    rig.editor.mouse_down(node.0, node.1, 1);
    rig.editor.mouse_move(node.0 + 150.0, node.1 + 150.0);
    save(&mut rig, "node-drag-cut", 2.0);
    rig.editor.mouse_up(0.0, 0.0);
    rig.host_sets("b6_type", 4.0);
    rig.host_sets("b6_gain", 5.0);
    rig.host_sets("b5_type", 2.0);
    rig.host_sets("b5_freq", 16000.0);
    rig.host_sets("phase", 1.0);
    rig.host_sets("trim", -3.0);
    rig.host_sets("autogain", 1.0);
    rig.host_sets("delta", 1.0);
    music(&mut rig);
    let (x, y) = middle(rig.editor.control_bounds(type_index(5) + 1));
    rig.editor.mouse_move(x, y);
    rig.editor.key_down(openplugin::core::editor::Key::Tab, Default::default());
    save(&mut rig, "card-hover-linear", 1.0);
    rig.editor.resize(784, 512);
    save(&mut rig, "smallest", 1.0);
    rig.editor.resize(1568, 1024);
    save(&mut rig, "largest", 1.0);
}
