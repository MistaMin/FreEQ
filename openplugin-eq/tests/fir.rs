//! Linear phase and Analog ZL: the impulse comes from a builder thread, and one of two
//! convolvers plays it, picked by the size of the host's blocks.

use openplugin::prelude::*;
use openplugin_eq::EqPlugin;

const SR: f32 = 48000.0;

fn noise(count: usize) -> Vec<f32> {
    let mut state = 0x2468_ace1u32;
    (0..count)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((state >> 8) as f32 / 8_388_608.0 - 1.0) * 0.2
        })
        .collect()
}

fn shaped(mut plugin: EqPlugin, mode: f32) -> EqPlugin {
    plugin.prepare(SR, 1024, 2);
    plugin.set_param("b2_gain", 9.0);
    plugin.set_param("b5_gain", -7.0);
    plugin.set_param("phase", mode);
    plugin
}

/// Runs `input` through `plugin` in blocks whose sizes repeat `sizes`, and returns the left output.
fn render(plugin: &mut EqPlugin, input: &[f32], sizes: &[usize]) -> Vec<f32> {
    let mut out = Vec::with_capacity(input.len());
    let mut sizes = sizes.iter().cycle();
    while out.len() < input.len() {
        let frames = (*sizes.next().unwrap_or(&512)).min(input.len() - out.len());
        let block = &input[out.len()..out.len() + frames];
        let mut io = vec![block.to_vec(), block.to_vec()];
        plugin.process(&mut ChannelsMut::new(&mut io), frames);
        out.extend(&io[0]);
    }
    out
}

fn worst(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).fold(0.0f32, |worst, (x, y)| worst.max((x - y).abs()))
}

#[test]
fn both_convolvers_play_the_same_and_change_over_without_a_step() {
    let input = noise(48000);
    // Thirty small blocks, then a dozen large ones, again and again: the engine goes from one
    // convolver to the other and back several times.
    let mixed: Vec<usize> = std::iter::repeat_n(64, 30).chain(std::iter::repeat_n(512, 12)).chain(std::iter::repeat_n(17, 40)).chain([1024; 6]).collect();
    for mode in [1.0, 2.0] {
        let large = render(&mut shaped(EqPlugin::offline(), mode), &input, &[512]);
        assert!(large.iter().any(|s| s.abs() > 0.05), "mode {mode} plays");
        for (name, sizes) in [("small blocks", &[64usize][..]), ("mixed blocks", &mixed[..])] {
            let other = render(&mut shaped(EqPlugin::offline(), mode), &input, sizes);
            let off = worst(&large, &other);
            // -100 dB against the 0.2 peak of the input.
            assert!(off < 2.0e-6, "mode {mode}, {name}: {off} from the large-block render");
        }
    }
}

#[test]
fn realtime_plays_the_bands_until_the_impulse_is_there_and_then_the_same_as_offline() {
    for mode in [1.0, 2.0] {
        let mut live = shaped(EqPlugin::new(), 0.0);
        let mut exact = shaped(EqPlugin::offline(), 0.0);
        // The mode is chosen while audio runs, as a user does.
        let warm = noise(4096);
        let _ = (render(&mut live, &warm, &[64]), render(&mut exact, &warm, &[64]));
        let input = noise(64 * 6000);
        let mut blocks = input.chunks(64);
        let mut settle = |live: &mut EqPlugin, exact: &mut EqPlugin, what: &str| {
            let mut same = 0;
            let mut waited = 0;
            while same < 50 {
                let block = blocks.next().unwrap_or_else(|| panic!("mode {mode}: {what} never matched the offline render"));
                let (a, b) = (render(live, block, &[64]), render(exact, block, &[64]));
                assert!(a.iter().all(|s| s.is_finite() && s.abs() < 4.0), "mode {mode}: {what} stays finite and bounded");
                same = if worst(&a, &b) < 2.0e-6 { same + 1 } else { 0 };
                if same == 0 {
                    waited += 1;
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            }
            waited
        };
        for plugin in [&mut live, &mut exact] {
            plugin.set_param("phase", mode);
        }
        let waited = settle(&mut live, &mut exact, "the mode change");
        assert!(waited < 500, "mode {mode}: the impulse took {waited} blocks");
        for plugin in [&mut live, &mut exact] {
            plugin.set_param("b2_gain", -6.0);
        }
        settle(&mut live, &mut exact, "the new gain");
    }
}

/// `cargo test --release --test fir fir_cost -- --ignored --nocapture`: nanoseconds per stereo
/// frame of the FIR modes at each block size.
#[test]
#[ignore]
fn fir_cost() {
    let input = noise(1 << 20);
    for mode in [1.0, 2.0] {
        let mut line = format!("FIR mode={mode}");
        for block in [16usize, 32, 64, 128, 256, 512, 1024] {
            let mut plugin = shaped(EqPlugin::offline(), mode);
            let _ = render(&mut plugin, &input[..block * 64], &[block]);
            let (mut left, mut right) = (vec![0.0f32; block], vec![0.0f32; block]);
            let mut best = f64::MAX;
            for _ in 0..5 {
                let started = std::time::Instant::now();
                for chunk in input.chunks_exact(block) {
                    left.copy_from_slice(chunk);
                    right.copy_from_slice(chunk);
                    plugin.process(&mut [&mut left[..], &mut right[..]], block);
                }
                best = best.min(started.elapsed().as_secs_f64() * 1.0e9 / (input.len() / block * block) as f64);
            }
            line += &format!(" {block}={best:.1}");
        }
        println!("{line} ns_per_frame");
    }
}
