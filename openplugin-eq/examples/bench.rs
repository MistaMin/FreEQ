//! `cargo run --release --example bench -- --out bench/baseline.json` stores the baseline;
//! `-- --baseline bench/baseline.json` fails when a case got slower (the commit tester runs it).

fn main() -> std::process::ExitCode {
    openplugin::testing::bench::cli(openplugin_eq::EqPlugin::new, std::env::args().skip(1))
}
