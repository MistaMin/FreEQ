//! The analyser keys: live, freeze, off.

mod common;

use common::{middle, Rig};
use openplugin::core::Editor;
use openplugin::dri::goodlookindri::scene::Cmd;
use openplugin_eq::SpectrumMode;

/// Column fills inside the graph. With every band flat only the analyser draws any.
fn fills(rig: &mut Rig) -> usize {
    let (x, y, w, h) = rig.editor.graph_bounds();
    let inside = |r: &openplugin::dri::goodlookindri::scene::Rect| r.x >= x - 1.0 && r.right() <= x + w + 1.0 && r.y >= y - 1.0 && r.bottom() <= y + h + 1.0;
    rig.editor.scene().cmds.iter().filter(|cmd| matches!(cmd, Cmd::FillRect { rect, .. } if inside(rect) && rect.w < 20.0)).count()
}

fn flat() -> Rig {
    let mut rig = Rig::new();
    for band in 1..=6 {
        rig.host_sets(&format!("b{band}_type"), 0.0);
        rig.host_sets(&format!("b{band}_gain"), 0.0);
    }
    rig
}

fn select(rig: &mut Rig, mode: SpectrumMode) {
    let (x, y) = middle(rig.editor.analyser_key_bounds(mode));
    rig.click(x, y);
}

#[test]
fn the_keys_select_the_mode_and_a_click_on_the_graph_changes_nothing() {
    let mut rig = Rig::new();
    assert_eq!(rig.editor.analyser_mode(), SpectrumMode::Live);
    for mode in [SpectrumMode::Frozen, SpectrumMode::Off, SpectrumMode::Live, SpectrumMode::Off] {
        select(&mut rig, mode);
        assert_eq!(rig.editor.analyser_mode(), mode);
    }
    select(&mut rig, SpectrumMode::Live);

    // Empty graph: 200 Hz at -9 dB, away from every default node. Also in a resized window.
    for size in [(980, 640), (1400, 914)] {
        rig.editor.resize(size.0, size.1);
        let (x, y, w, h) = rig.editor.graph_bounds();
        rig.click(x + w / 3.0, y + h * 0.75);
        assert_eq!(rig.editor.analyser_mode(), SpectrumMode::Live, "a click on empty graph leaves the analyser alone");
    }
    assert!(rig.gestures.borrow().is_empty(), "no parameter moved");
}

#[test]
fn frozen_keeps_its_picture_and_off_draws_none() {
    let mut rig = flat();
    for _ in 0..3 {
        rig.feed(0.17);
    }
    let live_frames = rig.editor.analyser().frames_analysed();
    let live_db = rig.editor.analyser().display_db().to_vec();
    assert!(live_frames >= 1 && fills(&mut rig) > 8, "live analyses and paints");

    // Frozen: new audio arrives, the picture and the frame count stay.
    select(&mut rig, SpectrumMode::Frozen);
    rig.feed(0.61);
    assert_eq!(rig.editor.analyser().frames_analysed(), live_frames, "frozen runs no FFT");
    assert_eq!(rig.editor.analyser().display_db(), &live_db[..], "frozen keeps the picture");
    assert!(fills(&mut rig) > 8, "frozen still paints");

    // Off: nothing analysed, nothing painted, the curve still there.
    select(&mut rig, SpectrumMode::Off);
    rig.feed(0.61);
    assert_eq!(rig.editor.analyser().frames_analysed(), live_frames, "off runs no FFT");
    assert_eq!(fills(&mut rig), 0, "off paints no spectrum");
    let curves = rig.editor.scene().cmds.iter().filter(|cmd| matches!(cmd, Cmd::StrokePoly { .. })).count();
    assert!(curves > 40, "the EQ curve is still drawn, {curves} pieces");

    // Live again: the FFT picks up the audio that arrived meanwhile.
    select(&mut rig, SpectrumMode::Live);
    rig.feed(0.61);
    assert!(rig.editor.analyser().frames_analysed() > live_frames, "live again analyses");
    assert_ne!(rig.editor.analyser().display_db(), &live_db[..], "and shows the new audio");
    assert!(fills(&mut rig) > 8);
}

#[test]
fn the_engine_fills_the_rings_only_while_an_editor_looks() {
    let mut rig = flat();
    rig.feed(0.17);
    let position = rig.plugin.borrow().shared().post.position();
    assert!(position > 0, "an open editor gets the audio");
    rig.editor.bind(None);
    rig.feed(0.17);
    assert_eq!(rig.plugin.borrow().shared().post.position(), position, "with no editor the engine does not fill the ring");
}
