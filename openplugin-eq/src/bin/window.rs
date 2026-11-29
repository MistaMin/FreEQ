// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Marcos Quirino Deida
//! The standalone app: the plugin's own editor in a window, over a built-in test signal.
//!
//! The audio callback renders the signal through the equaliser. The editor is the one the
//! plugin formats show, and its gestures set the engine's parameters.
//!
//! `openplugin-eq --silent` runs the signal without playing it.
//! `openplugin-eq --smoke` opens the window, draws for a moment and exits 0 when the frame is
//! not blank. `openplugin-eq --render FILE [WIDTH HEIGHT SCALE]` writes one frame as a PPM
//! picture without opening a window.
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, SampleRate, Stream};
use openplugin::core::editor::Gesture;
use openplugin::core::{Editor, EditorHost};
#[cfg(target_os = "macos")]
use openplugin::dri::cocoa::run_window;
#[cfg(windows)]
use openplugin::dri::win32::run_window;
#[cfg(target_os = "linux")]
use openplugin::dri::x11::run_window;
use openplugin::prelude::Plugin;
use openplugin_eq::params::PARAMS;
use openplugin_eq::{EqPlugin, FreEqEditor};

struct Engine {
    plugin: EqPlugin,
    left: Vec<f32>,
    right: Vec<f32>,
    phase: f32,
}

impl Engine {
    fn new(sample_rate: f32) -> Self {
        let mut plugin = EqPlugin::new();
        plugin.prepare(sample_rate, 512, 2);
        Self { plugin, left: vec![0.0; 512], right: vec![0.0; 512], phase: 0.0 }
    }

    /// The test signal, three tones and noise, through the equaliser.
    fn render_block(&mut self, frames: usize) {
        if self.left.len() < frames {
            self.left.resize(frames, 0.0);
            self.right.resize(frames, 0.0);
        }
        let rate = self.plugin.sample_rate().max(1000.0);
        for index in 0..frames {
            self.phase = (self.phase + 1.0) % rate;
            let t = self.phase;
            let noise = ((t as u32).wrapping_mul(1_664_525).wrapping_add(1_013_904_223) >> 16) as f32 / 32768.0 - 1.0;
            let x = (t * 0.13).sin() * 0.18 + (t * 0.051).sin() * 0.10 + (t * 0.79).sin() * 0.05 + noise * 0.04;
            self.left[index] = x;
            self.right[index] = x;
        }
        self.plugin.process_stereo(&mut self.left[..frames], &mut self.right[..frames]);
    }
}

type Shared = Arc<Mutex<Engine>>;

fn locked(engine: &Shared) -> std::sync::MutexGuard<'_, Engine> {
    engine.lock().unwrap_or_else(|error| error.into_inner())
}

fn open_output(engine: Shared) -> Option<Stream> {
    let host = cpal::default_host();
    let device = host.default_output_device()?;
    let range = device.supported_output_configs().ok()?.find(|config| {
        config.channels() >= 2
            && config.sample_format() == SampleFormat::F32
            && config.min_sample_rate() <= SampleRate(48000)
            && config.max_sample_rate() >= SampleRate(48000)
    })?;
    let config: cpal::StreamConfig = range.with_sample_rate(SampleRate(48000)).into();
    let channels = config.channels as usize;
    let stream = device
        .build_output_stream(
            &config,
            move |data: &mut [f32], _| {
                let frames = data.len() / channels.max(1);
                let mut engine = locked(&engine);
                engine.render_block(frames);
                for index in 0..frames {
                    data[index * channels] = engine.left[index];
                    data[index * channels + 1] = engine.right[index];
                }
            },
            |error| eprintln!("audio {error}"),
            None,
        )
        .ok()?;
    stream.play().ok()?;
    Some(stream)
}

/// The plugin's editor, bound to `engine`: its gestures set the engine's parameters.
fn editor_for(engine: &Shared) -> FreEqEditor {
    let sink = engine.clone();
    let host = EditorHost::new(move |gesture| {
        if let Gesture::Perform(index, value) = gesture {
            if let Some(info) = PARAMS.get(index as usize) {
                locked(&sink).plugin.set_param(info.id, value);
            }
        }
    });
    let mut editor = FreEqEditor::new(host);
    editor.bind(Some(locked(engine).plugin.shared()));
    editor
}

/// Half a second of audio and ticks, so the meters and the analyser have something to show.
fn warm(engine: &Shared, editor: &mut dyn Editor) {
    for _ in 0..15 {
        locked(engine).render_block(1600);
        editor.tick(1.0 / 30.0);
    }
}

fn colours(pixels: &[u32]) -> usize {
    let mut seen: Vec<u32> = pixels.iter().step_by(7).copied().collect();
    seen.sort_unstable();
    seen.dedup();
    seen.len()
}

fn render_ppm(path: &str, width: u32, height: u32, scale: f32) -> i32 {
    let engine = Arc::new(Mutex::new(Engine::new(48000.0)));
    let mut editor = editor_for(&engine);
    editor.resize(width, height);
    warm(&engine, &mut editor);
    let frame = editor.render(scale);
    let mut bytes = format!("P6\n{} {}\n255\n", frame.width, frame.height).into_bytes();
    bytes.extend(frame.pixels.iter().flat_map(|pixel| [(pixel >> 16) as u8, (pixel >> 8) as u8, *pixel as u8]));
    match std::fs::write(path, bytes) {
        Ok(()) => {
            println!("wrote {path} ({}x{})", frame.width, frame.height);
            0
        }
        Err(error) => {
            eprintln!("{path}: {error}");
            1
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--render") {
        let path = args.get(1).map(String::as_str).unwrap_or("openplugin-eq.ppm");
        let number = |index: usize| args.get(index).and_then(|text| text.parse::<f32>().ok());
        let (width, height) = (number(2).unwrap_or(980.0), number(3).unwrap_or(640.0));
        std::process::exit(render_ppm(path, width as u32, height as u32, number(4).unwrap_or(1.0)));
    }
    let smoke = args.iter().any(|arg| arg == "--smoke");
    let engine = Arc::new(Mutex::new(Engine::new(48000.0)));
    // `--silent` runs the signal for the meters and the analyser without playing it.
    let silent = args.iter().any(|arg| arg == "--silent");
    let stream = if silent { None } else { open_output(engine.clone()) };
    let live = stream.is_some();
    if !live && !silent {
        eprintln!("no 48 kHz output; the signal runs without sound");
    }
    let editor = editor_for(&engine);
    let mut ticks = 0;
    // Called before every tick of the window.
    let poll = Box::new(move |editor: &mut dyn Editor| {
        if !live {
            locked(&engine).render_block(1600);
        }
        ticks += 1;
        if smoke && ticks == 20 {
            let frame = editor.render(1.0);
            let (width, height, seen) = (frame.width, frame.height, colours(frame.pixels));
            if seen >= 64 {
                println!("smoke ok ticks={ticks} size={width}x{height} colours={seen}");
                std::process::exit(0);
            }
            eprintln!("smoke failed: the frame has {seen} colours");
            std::process::exit(1);
        }
    });
    let code = run_window("FreEQ", Box::new(editor), Some(poll));
    drop(stream);
    std::process::exit(code);
}
