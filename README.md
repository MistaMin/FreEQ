# FreEQ

[![Release](https://img.shields.io/github/v/release/MistaMin/FreEQ?include_prereleases&color=4ad6c4)](https://github.com/MistaMin/FreEQ/releases/tag/v0.2.1)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Platform](https://img.shields.io/badge/macOS%20%7C%20Windows%20%7C%20Linux-lightgrey)

**A six-band equaliser with minimum-phase, linear-phase and zero-latency analogue-shaped modes**, by OpenGrid.

It is written in Rust on the [OpenPlugin SDK](https://github.com/MistaMin/OpenPluginSDK). The face and the live spectrum are drawn with GoodLookin DRI.

![FreEQ](docs/images/editor.png)

## Version 0.2.1

- The editor now opens in every plugin format, in a new resizable design.
- Autogain and Delta listening.
- Minimum phase is about 2.6 times lighter than in 0.2.0. Linear phase and Analog ZL are about 4.5 times lighter at small buffers.
- Band changes glide, so automation does not step.
- macOS binaries are universal, and Windows and Linux builds are new.

0.2.1 is a **pre-release**: it passed its tests, the format validators and the host tests in REAPER, but nobody has listened to it in a session yet. See [the limits](#limits-of-021) and the [release notes](docs/RELEASE_0.2.1.md).

## Features

- **One editor in every format.** VST3, Audio Unit, AAX, CLAP and LV2 open the same resizable window, and so does the standalone app on Windows and Linux.
- **Six bands.** Each is a peak, high pass, low pass, low shelf or high shelf, from 20 Hz to 20 kHz, with gain, frequency and Q.
- **A graph you work on.** Drag a node for frequency and gain, turn the wheel for Q, double-click to flatten. Each band draws its own curve in its colour, and the sum is in white.
- **Analyser.** The input is a line and the output is a fill, so you see what the equaliser did. LIVE, FREEZE and OFF.
- **Autogain and Delta.** Autogain keeps the output as loud as the input. Delta plays only what the equaliser changes.
- **Three phase modes.** Minimum phase (no delay), linear phase (512 samples) and Analog ZL (no delay, closer to the analogue shape in the top octave).
- **Meters.** Stereo input and output meters with peak hold.
- **Light on the CPU.** One minimum-phase instance uses about 0.02% of a core with one band and 0.04% with all six. Linear phase and Analog ZL use about 0.18% at a 512-sample buffer and about 0.27% at 64 samples or fewer. No mode allocates memory on the audio thread. See [FREEQ.md](FREEQ.md).

The [user manual](docs/USER_MANUAL.md) lists every control.

## Download

The files are on the [0.2.1 release page](https://github.com/MistaMin/FreEQ/releases/tag/v0.2.1).

| Platform | File | Formats |
|---|---|---|
| macOS 11 or later, Apple silicon and Intel | [`FreEQ-0.2.1-macos.pkg`](https://github.com/MistaMin/FreEQ/releases/download/v0.2.1/FreEQ-0.2.1-macos.pkg), signed and notarized | VST3, Audio Unit, AAX, CLAP, LV2 |
| Windows 10 or later, x64 | [`FreEQ-0.2.1-windows-x64-setup.exe`](https://github.com/MistaMin/FreEQ/releases/download/v0.2.1/FreEQ-0.2.1-windows-x64-setup.exe), not code-signed | VST3, CLAP, LV2, standalone |
| Linux x86_64, glibc 2.35 or later | [`FreEQ-0.2.1-linux-x86_64.tar.gz`](https://github.com/MistaMin/FreEQ/releases/download/v0.2.1/FreEQ-0.2.1-linux-x86_64.tar.gz) | VST3, CLAP, LV2, standalone |

The macOS installer of 0.2.1 has no standalone app. A `FreEQ.app` installed by 0.2.0 stays as it is.

The macOS and Windows installers let you choose the formats. On Linux, unpack the archive over `/`, or copy the folders under `usr/lib` to `~/.vst3`, `~/.clap` and `~/.lv2`.

## Limits of 0.2.1

- The **AAX** build passes the AAX Validator but has not been tried in Pro Tools. Its IDs changed, so a Pro Tools session saved with 0.2.0 will not find it.
- In **linear phase** and **Analog ZL**, a band change is heard a few milliseconds after it is made (up to about 30 ms after a pause): the new filter is built on a background thread, and the old one plays until it is ready. A render the host marks as offline waits for it and is exact. A host that renders faster than realtime without saying so applies an automated change in these two modes late.
- The **Windows** and **Linux** builds pass their tests and format validators on the build machines. They have not been tried in a DAW.
- The Windows installer is **not code-signed**, so Windows asks before running it.
- The standalone app plays a built-in test signal out loud (`--silent` runs it without sound). It has no audio input.

## Build

You need Rust and the OpenPlugin SDK checkout (it includes GoodLookin DRI) at the path named in [`openplugin-eq/Cargo.toml`](openplugin-eq/Cargo.toml).

```sh
cargo build --release --manifest-path openplugin-eq/Cargo.toml --bin openplugin-eq   # the standalone window
cargo test  --release --manifest-path openplugin-eq/Cargo.toml                       # 47 tests
openplugin-eq/target/release/openplugin-eq --smoke                                   # opens the window, draws and exits 0
```

The plugin bundles come from the SDK's `scripts/build_plugin.sh` ([`docs/BUILD.md`](https://github.com/MistaMin/OpenPluginSDK/blob/main/docs/BUILD.md)), with `--ttl-bin lv2_ttl` for LV2, and `--editor --tail --aax-pages --manufacturer OpenGrid`.

## Documents

- [docs/RELEASE_0.2.1.md](docs/RELEASE_0.2.1.md): the release notes of this version.
- [FREEQ.md](FREEQ.md): the filters, the test, the CPU numbers and the playback code.
- [FreEQ-Report.pdf](FreEQ-Report.pdf): the 0.1.0 measurement report.
- [docs/USER_MANUAL.md](docs/USER_MANUAL.md): the user manual.
- [CHANGELOG.md](CHANGELOG.md): what changed in each version.

## License

The source code is under the [MIT License](LICENSE).

The official compiled plug-ins, standalone application and installers are **proprietary freeware**: free to use for personal and commercial audio production under the [binary freeware license](BINARY_LICENSE.txt). They are not distributed under an open-source license. Third-party components and their licenses are listed in [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md), and the license texts are installed with the binaries.

Copyright (c) 2026 Marcos Quirino Deida.

AAX and Pro Tools are trademarks of Avid Technology, Inc. VST is a trademark of Steinberg Media Technologies GmbH.
