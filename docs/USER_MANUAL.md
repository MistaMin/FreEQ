# FreEQ User Manual

Version 0.2.1. FreEQ is a six-band equaliser.

![The FreEQ editor](images/editor.png)

## The editor

The same editor opens in every plugin format and in the standalone app (Windows and Linux in this version). Its window can be resized from 784 by 512 to 1568 by 1024 points, and keeps its shape.

- **The graph** shows the analyser, a curve for each band in its colour, their sum in white, and a numbered node for each band.
- **The band cards** under the graph each have five filter type keys and boxes for frequency, gain and Q.
- **The right side** has the input and output meters, trim and the phase mode.
- **The top** has the Autogain and Delta keys and the analyser keys.

The standalone app plays its own test signal through the equaliser. It does not read an audio input. Start it with `--silent` to run the signal without sound.

## Controls

Bands 1 to 6 each have the same four controls.

| Control | Range | What it does |
|---|---|---|
| Type | Peak, High Pass, Low Pass, Low Shelf, High Shelf | The filter shape |
| Freq | 20 Hz to 20000 Hz | Where the filter acts |
| Gain | -18 dB to +18 dB | Boost or cut. Pass filters ignore it |
| Q | 0.2 to 8 | Width or resonance |

| Control | Range | Default |
|---|---|---|
| Phase | Minimum, Linear, Analog ZL | Minimum |
| Trim | -24 dB to +24 dB | 0 dB |
| Autogain | Off, On | Off |
| Delta | Off, On | Off |

A new frequency, gain or Q is reached in about a twentieth of a second, without a step. A new filter type takes effect at once.

## Defaults

| Band | Type | Frequency | Gain | Q |
|---|---|---|---|---|
| 1 | High Pass | 50 Hz | 0 dB | 0.90 |
| 2 | Peak | 92 Hz | 0 dB | 0.98 |
| 3 | Peak | 500 Hz | +7.9 dB | 0.48 |
| 4 | Peak | 3339 Hz | +2.8 dB | 0.80 |
| 5 | Peak | 7885 Hz | 0 dB | 0.80 |
| 6 | Peak | 10992 Hz | 0 dB | 0.90 |

## Using the editor

![A node being dragged, with its values beside it](images/editor-node.png)

| To do this | Do this |
|---|---|
| Move a band | Drag its node. Left and right is frequency, up and down is gain |
| Set the Q of a band | Turn the mouse wheel over its node |
| Set the Q of a high pass or low pass | Drag its node up or down. A pass filter has no gain |
| Make a band flat | Double-click its node |
| Change a value in a box | Drag the box up or down, or turn the wheel over it |
| Make a fine change | Hold Shift or Command while dragging |
| Type a value | Double-click the box. `1.5 kHz` and `-3 dB` are accepted |
| Reset a value | Option-double-click the box |
| Choose a filter type | Click one of the five keys on the band's card |
| Choose a phase mode | Click Minimum, Linear or Analog ZL |
| Switch Autogain or Delta | Click its key at the top |
| Use the keyboard | Tab moves between controls. The arrow keys change the focused one |
| Open the host's menu for a parameter | Right-click its box or its node. Without a host menu, a box offers reset, copy, paste and type |

The node under the pointer shows its frequency, gain and Q beside it. Its band is brighter on the graph, and its card is outlined.

## Analyser

The analyser shows the input as a thin grey line and the output as a coloured fill. The keys at the top right set it:

| Key | What it does |
|---|---|
| LIVE | Follows the audio |
| FREEZE | Keeps the current picture |
| OFF | Draws nothing and runs no analysis |

## Autogain

Autogain keeps the output as loud as the input, so a boost does not sound better only because it is louder. It measures both with the loudness weighting of ITU-R BS.1770 over three seconds and turns the output up or down by the difference, by 24 dB at most. The key shows the amount in whole dB.

- In a pause the gain holds. It does not climb while there is nothing to measure.
- Trim comes after Autogain, so Trim still sets the final level.
- A new setting takes a few seconds to settle.

## Delta

Delta plays only what the equaliser adds or removes: the output of the bands minus the input. With every band flat it is silent. Use it to hear what a band does, then turn it off.

- While Delta is on, the key is amber and the graph says so. Delta is saved with the session, so look for the amber key if a session sounds thin.
- In linear phase the input is delayed by the same 512 samples, so the two line up.
- Delta is played without Autogain. Trim still applies.
- Delta fades in and out over 20 milliseconds.

## Phase modes

| Mode | Delay | Use |
|---|---|---|
| Minimum | none | Normal work |
| Linear | 512 samples, reported to the host | Same delay at every frequency |
| Analog ZL | none | Closer to an analogue curve in the top octave |

In Linear and Analog ZL, a change to a band is heard a few milliseconds after you make it. An offline bounce is exact.

## Meters

Stereo input and output meters. The input meter reads before the first band, the output meter after trim. A bar jumps to a new peak and falls at 20 dB per second. The hold marker waits 1.5 seconds, then falls at the same rate. The number above each pair is the highest peak since you last clicked the meters. It does not fall. Click the meters to clear both numbers and the hold markers.

## Installing

| Platform | File | Formats |
|---|---|---|
| macOS 11 or later (Apple silicon and Intel) | `.pkg` | VST3, Audio Unit, AAX, CLAP, LV2 |
| Windows 10 or later, x64 | `setup.exe` (unsigned) | VST3, CLAP, LV2, standalone |
| Linux x86_64, glibc 2.35 or later | `.tar.gz` | VST3, CLAP, LV2, standalone |

On Linux, unpack the archive over `/`, or copy the folders under `usr/lib` to `~/.vst3`, `~/.clap` and `~/.lv2`. The editor is an X11 window, and the standalone app plays through ALSA.

## License

The source is MIT. The official binaries are proprietary freeware under `BINARY_LICENSE.txt`. Copyright (c) 2026 Marcos Quirino Deida.

AAX and Pro Tools are trademarks of Avid Technology, Inc. VST is a trademark of Steinberg Media Technologies GmbH.
