![FreEQ 0.2.1](https://raw.githubusercontent.com/MistaMin/FreEQ/v0.2.1/docs/images/editor.png)

FreEQ 0.2.1 brings the editor into every plugin format, adds Autogain and Delta, and uses much less CPU. It is the first version with Windows and Linux builds.

This is a **pre-release**. It passed its tests, the format validators and the host tests listed below, but nobody has listened to it in a session yet.

## What's new

- **The editor opens in every plugin format.** 0.2.0 showed it in the standalone app only. It is a new design: a curve per band in its colour, the analyser's input and output, values beside the node you hold, type keys, and value boxes you can drag, wheel or type into. The window resizes.
- **Autogain** keeps the output as loud as the input. **Delta** plays only what the equaliser adds or removes.
- **Less CPU.** Minimum phase with all six bands uses about 0.045% of a core per instance, 0.118% in 0.2.0. Linear phase and Analog ZL use about 0.27% at a 64-sample buffer, where they used about 1.3%.
- **Band changes glide** to their new value, so automation does not step.
- **No memory allocation on the audio thread** in any mode.
- The plugin reports how long its filters ring, so a host does not cut the tail.
- Sessions saved with 0.2.0 in VST3, CLAP and Audio Unit open with their values.
- LV2 now exposes the parameters to the host.
- The number above the meters holds the highest peak until you click the meters.

The full list is in the [changelog](https://github.com/MistaMin/FreEQ/blob/v0.2.1/CHANGELOG.md).

## Download and install

| Platform | File | Formats |
|---|---|---|
| macOS 11 or later, Apple silicon and Intel | `FreEQ-0.2.1-macos.pkg` | VST3, Audio Unit, AAX, CLAP, LV2 |
| Windows 10 or later, x64 | `FreEQ-0.2.1-windows-x64-setup.exe` | VST3, CLAP, LV2, standalone |
| Linux x86_64, glibc 2.35 or later | `FreEQ-0.2.1-linux-x86_64.tar.gz` | VST3, CLAP, LV2, standalone |

- **macOS:** open the `.pkg` and choose the formats. It is signed with a Developer ID and notarized by Apple. The AAX is PACE-signed.
- **Windows:** run the installer and choose the formats. It is **not code-signed**, so Windows asks before running it.
- **Linux:** unpack the archive over `/`, or copy the folders under `usr/lib` to `~/.vst3`, `~/.clap` and `~/.lv2`.

The user manual is `FreEQ-User-Manual.pdf`.

## Known limits

- The **macOS installer has no standalone app** in this version. A `FreEQ.app` installed by 0.2.0 stays as it is.
- The **AAX** build passes the AAX Validator but has not been tried in Pro Tools. Its IDs changed, so a Pro Tools session saved with 0.2.0 will not find it.
- The **Windows** and **Linux** builds pass their tests and format validators on the build machines. They have not been tried in a DAW.
- In **linear phase** and **Analog ZL**, a band change is heard a few milliseconds after it is made (up to about 30 ms after a pause). A render the host marks as offline is exact. A host that renders faster than realtime without saying so applies an automated change in these two modes late.
- In REAPER, in VST3, CLAP and Audio Unit, the first render made by a script directly after it changes the phase mode is shifted by 512 samples. Later renders are right, and LV2 is not affected. Not tried with the mode changed by hand.
- A project saved by the 0.2.0 VST3 before any audio had run holds default values. That is a defect of 0.2.0, and 0.2.1 cannot recover those values.

## Tested

- 47 of 47 tests on macOS (Apple silicon, and Intel under Rosetta), Windows and Linux, and the SDK's conformance kit with no exception.
- macOS: `auval`, the VST3 validator (47 of 47), pluginval at strictness 10 (VST3 and Audio Unit), clap-validator (no failure, no warning) and the AAX Validator (6 of 6).
- REAPER on macOS, in VST3, CLAP, Audio Unit and LV2: loading, rendering, every parameter audible and shown in the editor, state after save and reopen, the editor opening and reopening.
- A headless host run in VST3, Audio Unit and LV2: every parameter audible, state after save and reopen.
- Windows and Linux: clap-validator, the LV2 validator on Linux, and a start of the standalone app, on the build machines. On Windows the validator gave one warning in the release build run: its denormal timing test, which runs for 10 ms, measured 3.15 times. The two runs before it, on the same code, had no warning.
- One benchmark case (32-sample blocks, minimum phase) was above its stored figure in one run of four on a busy machine.

## Builds

The macOS binaries were built from commit `313dee6`. The Windows and Linux files were built from commit `903b907` by the repository's GitHub workflow (run 46267784731). The commits after `313dee6` change documents only.

## License

Source: [MIT](https://github.com/MistaMin/FreEQ/blob/v0.2.1/LICENSE). The official binaries are proprietary freeware, free for personal and commercial use under the [binary license](https://github.com/MistaMin/FreEQ/blob/v0.2.1/BINARY_LICENSE.txt). Third-party notices: [THIRD_PARTY_LICENSES.md](https://github.com/MistaMin/FreEQ/blob/v0.2.1/THIRD_PARTY_LICENSES.md).

AAX and Pro Tools are trademarks of Avid Technology, Inc. VST is a trademark of Steinberg Media Technologies GmbH.
