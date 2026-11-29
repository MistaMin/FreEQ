//! Host behaviour the conformance kit does not drive.

use openplugin::prelude::*;
use openplugin_eq::EqPlugin;

fn run(plugin: &mut EqPlugin, buffers: &mut [Vec<f32>], frames: usize) {
    plugin.process(&mut ChannelsMut::new(buffers), frames);
}

fn finite(buffers: &[Vec<f32>]) -> bool {
    buffers.iter().flatten().all(|sample| sample.is_finite())
}

#[test]
fn process_before_prepare_is_defined() {
    let mut plugin = EqPlugin::offline();
    let mut buffers = vec![vec![0.5; 64]; 2];
    run(&mut plugin, &mut buffers, 64);
    assert!(finite(&buffers));
}

#[test]
fn a_rate_change_without_a_reset_keeps_working() {
    for mode in 0..3 {
        let mut plugin = EqPlugin::offline();
        plugin.set_param("phase", mode as f32);
        plugin.prepare(44100.0, 512, 2);
        run(&mut plugin, &mut vec![vec![0.25; 512]; 2], 512);
        plugin.prepare(96000.0, 512, 2); // a device switch: no reset in between
        assert_eq!(plugin.latency(), if mode == 1 { 512 } else { 0 });
        for _ in 0..100 {
            let mut buffers = vec![vec![0.25; 512]; 2];
            run(&mut plugin, &mut buffers, 512);
            assert!(finite(&buffers), "phase mode {mode}");
        }
    }
}

#[test]
fn every_frame_count_up_to_the_buffer_length_works() {
    for mode in 0..3 {
        let mut plugin = EqPlugin::offline();
        plugin.prepare(48000.0, 4096, 2);
        plugin.set_param("phase", mode as f32);
        plugin.set_param("autogain", 1.0);
        plugin.set_param("delta", 1.0);
        for frames in [0usize, 1, 2, 3, 7, 64, 333, 1023, 1024, 1025, 2047, 2048, 2049, 4096] {
            let mut buffers = vec![vec![0.1; 4096]; 2];
            run(&mut plugin, &mut buffers, frames);
            assert!(finite(&buffers), "frames = {frames}");
            assert!(buffers[0][frames..].iter().all(|&sample| sample == 0.1), "samples past {frames} are not touched");
        }
    }
}

#[test]
fn the_output_does_not_depend_on_the_block_size() {
    let render = |block: usize, mode: f32| {
        let mut plugin = EqPlugin::offline();
        plugin.prepare(48000.0, 4096, 2);
        plugin.set_param("phase", mode);
        let input: Vec<f32> = (0..16384).map(|i| (i as f32 * 0.07).sin() * 0.3 + (i as f32 * 0.9).sin() * 0.1).collect();
        let mut out = Vec::new();
        for piece in input.chunks(block) {
            let mut buffers = vec![piece.to_vec(), piece.to_vec()];
            run(&mut plugin, &mut buffers, piece.len());
            out.extend_from_slice(&buffers[0]);
        }
        out
    };
    for mode in [0.0, 1.0, 2.0] {
        let reference = render(512, mode);
        for block in [1usize, 64, 333, 2048, 4096] {
            let other = render(block, mode);
            let worst = reference.iter().zip(&other).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
            assert!(worst < 2.0e-4, "phase mode {mode}, block {block}: differs by {worst}");
        }
    }
}

#[test]
fn more_channels_than_prepared_are_left_alone() {
    let mut plugin = EqPlugin::offline();
    plugin.prepare(48000.0, 512, 2);
    let mut buffers = vec![vec![0.5; 512]; 4];
    run(&mut plugin, &mut buffers, 512);
    assert!(finite(&buffers));
    assert!(buffers[3].iter().all(|&sample| sample == 0.5));
}
