//! The SDK's conformance kit: realtime safety, hostile input, parameters, state, latency, tail,
//! reset and layouts. Debug builds run `Options::quick()`; release builds every rate and block size.

use openplugin::prelude::Plugin;
use openplugin::testing::alloc::measure;
use openplugin::testing::{conformance, Check, Options};
use openplugin_eq::params::{PARAMS, PHASE_INDEX};
use openplugin_eq::EqPlugin;

openplugin::testing::install_allocator!();

/// The real ceiling on a full-scale input: six bands of +18 dB on one frequency, +24 dB of trim
/// and +24 dB of autogain is +156 dB.
const MAX_OUTPUT: f32 = 6.4e7;

/// One exception, with its reason. In linear phase and Analog ZL a parameter change gives the
/// SDK's `BlockConvolver` a new impulse through `set_kernel`, and that call makes one allocation
/// (its documentation says it allocates). The fix belongs in the SDK. Everything else has to
/// pass, and `the_audio_path_allocates_only_there` pins the exception to that one call.
#[test]
fn conforms() {
    let mut options = if cfg!(debug_assertions) { Options::quick() } else { Options::default() };
    options.max_output = MAX_OUTPUT;
    // Linear phase reports 512 samples, the other two modes none.
    options.latency_depends_on_params = true;
    let report = conformance(EqPlugin::new, options);
    println!("{report}");
    let failed = report.failed_checks();
    assert!(failed.iter().all(|check| *check == Check::NoAlloc), "failed: {failed:?}");
    if let Some(failure) = &report.result(Check::NoAlloc).first_failure {
        assert!(failure.message.starts_with("set_param made 1 allocations"), "an allocation elsewhere: {}", failure.message);
    }
}

#[test]
fn the_audio_path_allocates_only_there() {
    for mode in 0..3 {
        let mut plugin = EqPlugin::new();
        plugin.prepare(48000.0, 512, 2);
        plugin.set_param("phase", mode as f32);
        plugin.set_param("autogain", 1.0);
        plugin.set_param("delta", 1.0);
        let mut left = [0.1f32; 512];
        let mut right = [0.1f32; 512];
        let (_, process) = measure(|| {
            for _ in 0..8 {
                plugin.process(&mut [&mut left[..], &mut right[..]], 512);
            }
        });
        assert_eq!((process.allocs, process.frees), (0, 0), "process, phase mode {mode}");
        for (index, info) in PARAMS.iter().enumerate().filter(|(index, _)| *index != PHASE_INDEX) {
            let value = info.from_normalized(0.7);
            let (_, set) = measure(|| plugin.set_param(info.id, value));
            let allowed = if mode == 0 { 0 } else { 1 };
            assert!(set.allocs <= allowed, "set_param {} in phase mode {mode}: {} allocations", PARAMS[index].id, set.allocs);
        }
    }
}
