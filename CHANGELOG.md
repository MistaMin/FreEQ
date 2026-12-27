# Changelog

## Unreleased

Built on the current OpenPlugin SDK. The sound, parameters, IDs and saved projects are unchanged.

- Linux VST3: the host no longer crashes when it closes the editor while its parameter menu is open, and Escape no longer opens a second menu.

## 0.2.1

- **The editor now opens in every plugin format.** 0.2.0 showed it in the standalone app only.
- New editor: a curve per band in its colour, the analyser's input and output, values beside the node you hold, type keys, and value boxes you can drag, wheel or type into. The window resizes.
- **Autogain**: keeps the output as loud as the input (BS.1770 loudness, three seconds, up to 24 dB).
- **Delta**: plays only what the equaliser adds or removes.
- The number above the meters holds the highest peak until you click the meters.
- The analyser has LIVE, FREEZE and OFF keys. A click on the graph no longer changes it.
- The plugin reports how long its filters ring, so a host does not cut the tail.
- Minimum phase is about 2.6 times lighter than in 0.2.0 with all six bands in use, and no longer builds an impulse on every parameter change.
- A change of frequency, gain or Q glides to its new value, so automation does not step.
- Linear phase and Analog ZL are about 4.5 times lighter at a 64-sample buffer. Their filter is now built on a background thread, and no mode allocates memory on the audio thread.
- The drawn curve is computed in 64 bits. At 40 Hz it was a thirtieth of a decibel off.
- The AAX build has fixed IDs and a page table. A Pro Tools session saved with 0.2.0 will not find it.
- The vendor shown by hosts is OpenGrid.
- Ported to the current OpenPlugin SDK.
- Windows x64 and Linux x86_64 builds.
- macOS binaries are universal (Apple silicon and Intel). The macOS installer no longer includes the standalone app.
- LV2 now exposes the parameters to the host.
- User manual added.

## 0.2.0

- New dark editor with one colour per band, filter-shape symbols, stereo meters with peak hold, spectrum modes.
- AAX build.
- Fixed: the meter hold marker fell one block late.

## 0.1.0

- First release.
