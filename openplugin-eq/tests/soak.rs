//! Many seeds of the conformance kit, and a longer fuzz. Ignored in a plain `cargo test`;
//! the commit tester runs them with `--ignored`. OPENPLUGIN_SOAK_SEEDS sets the number of seeds.

use openplugin::testing::{conformance, Options, Report};
use openplugin_eq::EqPlugin;

openplugin::testing::install_allocator!();

/// Six bands of +18 dB on one frequency, +24 dB of trim and +24 dB of autogain on a full-scale input.
const MAX_OUTPUT: f32 = 6.4e7;

fn seeds() -> u64 {
    std::env::var("OPENPLUGIN_SOAK_SEEDS").ok().and_then(|s| s.parse().ok()).unwrap_or(24)
}

fn assert_conforms(report: &Report, what: &str) {
    assert!(report.failed_checks().is_empty(), "{what}:\n{report}");
}

fn options() -> Options {
    Options { max_output: MAX_OUTPUT, latency_depends_on_params: true, ..Options::default() }
}

#[test]
#[ignore]
fn soak_many_seeds() {
    for seed in 1..=seeds() {
        let report = conformance(EqPlugin::offline, Options { fuzz_sessions: 12, ..options() }.with_seed(seed));
        assert_conforms(&report, &format!("seed {seed}"));
    }
}

#[test]
#[ignore]
fn fuzz_long() {
    assert_conforms(&conformance(EqPlugin::offline, Options { fuzz_sessions: 32, ..options() }), "long fuzz");
}
