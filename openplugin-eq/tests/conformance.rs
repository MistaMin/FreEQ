//! The SDK's conformance kit: realtime safety, hostile input, parameters, state, latency, tail,
//! reset and layouts. Debug builds run `Options::quick()`; release builds every rate and block size.

use openplugin::prelude::Plugin;
use openplugin::testing::alloc::measure;
use openplugin::testing::{conformance, Options};
use openplugin_eq::params::{PARAMS, PHASE_INDEX};
use openplugin_eq::EqPlugin;

openplugin::testing::install_allocator!();

/// The real ceiling on a full-scale input: six bands of +18 dB on one frequency, +24 dB of trim
/// and +24 dB of autogain is +156 dB.
const MAX_OUTPUT: f32 = 6.4e7;

/// No exceptions. The kit runs the plugin as an offline render, so that what it plays does not
/// depend on how fast the kit runs it; `the_audio_path_never_allocates` covers realtime too.
#[test]
fn conforms() {
    let mut options = if cfg!(debug_assertions) { Options::quick() } else { Options::default() };
    options.max_output = MAX_OUTPUT;
    // Linear phase reports 512 samples, the other two modes none.
    options.latency_depends_on_params = true;
    let report = conformance(EqPlugin::offline, options);
    println!("{report}");
    let failed = report.failed_checks();
    assert!(failed.is_empty(), "failed: {failed:?}");
}

#[test]
fn the_audio_path_never_allocates() {
    // Offline a block waits for its impulse; in realtime it takes it when it is there. Neither
    // may allocate, or free the impulse it replaces.
    for (mode, offline) in (0..3).flat_map(|mode| [(mode, true), (mode, false)]) {
        let mut plugin = if offline { EqPlugin::offline() } else { EqPlugin::new() };
        plugin.prepare(48000.0, 512, 2);
        plugin.set_param("phase", mode as f32);
        plugin.set_param("autogain", 1.0);
        plugin.set_param("delta", 1.0);
        let mut left = [0.1f32; 512];
        let mut right = [0.1f32; 512];
        let mut blocks = |plugin: &mut EqPlugin, count: usize| {
            let (_, made) = measure(|| {
                for _ in 0..count {
                    plugin.process(&mut [&mut left[..], &mut right[..]], 512);
                }
            });
            made.allocs + made.frees
        };
        assert_eq!(blocks(&mut plugin, 8), 0, "the first blocks, phase mode {mode}, offline {offline}");
        for info in PARAMS.iter().enumerate().filter(|(index, _)| *index != PHASE_INDEX).map(|(_, info)| info) {
            let value = info.from_normalized(0.7);
            let (_, set) = measure(|| plugin.set_param(info.id, value));
            assert_eq!((set.allocs, set.frees), (0, 0), "set_param {} in phase mode {mode}", info.id);
            if !offline {
                // Time for the builder, so that these blocks do take a new impulse.
                std::thread::sleep(std::time::Duration::from_millis(8));
            }
            assert_eq!(blocks(&mut plugin, 4), 0, "the blocks after {} in phase mode {mode}, offline {offline}", info.id);
        }
    }
}
