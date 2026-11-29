// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Marcos Quirino Deida
//! OpenPlugin trait adapter. Audio-thread `process` only calls `EqDsp::process_block`.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use openplugin::core::{AaxIds, AuIds, EditorState};
use openplugin::dri::goodlookindri::spectrum::SampleRing;
use openplugin::prelude::*;

use crate::dsp::EqDsp;
use crate::params::{PARAM_COUNT, PARAMS};

static INFO: PluginInfo = PluginInfo::new(
    "https://github.com/MistaMin/FreEQ",
    "FreEQ",
    "OpenGrid",
    "0.2.1",
    Category::Eq,
    &PARAMS,
)
.with_url("https://github.com/MistaMin/FreEQ")
.with_email("contact@mistamin.com")
.with_editor(true);

/// What the engine shows its editor. The audio thread writes with atomics only.
pub struct Shared {
    /// The signal before the first band, for the analyser.
    pub pre: SampleRing,
    /// The signal after trim.
    pub post: SampleRing,
    /// Largest absolute sample since the editor last looked: input L and R, output L and R.
    peaks: [AtomicU32; 4],
    rate: AtomicU32,
    /// The autogain being applied, in dB.
    autogain: AtomicU32,
    /// Open editors. The rings are filled only while there is one.
    watchers: AtomicU32,
}

impl Shared {
    fn new() -> Self {
        Self {
            pre: SampleRing::new(),
            post: SampleRing::new(),
            peaks: std::array::from_fn(|_| AtomicU32::new(0)),
            rate: AtomicU32::new(48000.0f32.to_bits()),
            autogain: AtomicU32::new(0.0f32.to_bits()),
            watchers: AtomicU32::new(0),
        }
    }

    /// The peak of meter `index` since the last call, linear.
    pub fn take_peak(&self, index: usize) -> f32 {
        f32::from_bits(self.peaks[index].swap(0, Ordering::Relaxed))
    }

    pub fn sample_rate(&self) -> f32 {
        f32::from_bits(self.rate.load(Ordering::Relaxed))
    }

    /// The autogain being applied, in dB.
    pub fn autogain_db(&self) -> f32 {
        f32::from_bits(self.autogain.load(Ordering::Relaxed))
    }

    /// An editor started (`true`) or stopped looking.
    pub fn watch(&self, on: bool) {
        if on {
            self.watchers.fetch_add(1, Ordering::Relaxed);
        } else {
            let _ = self.watchers.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1));
        }
    }
}

/// Channels one and two, `frames` long, into `ring`.
fn publish(ring: &SampleRing, io: &[&mut [f32]], frames: usize) {
    match io {
        [left, right, ..] => ring.push(&[&left[..frames], &right[..frames]]),
        [mono] => ring.push(&[&mono[..frames]]),
        [] => {}
    }
}

pub struct EqPlugin {
    values: [f32; PARAM_COUNT],
    dsp: EqDsp,
    shared: Arc<Shared>,
}

impl EqPlugin {
    pub fn new() -> Self {
        let mut values = [0.0; PARAM_COUNT];
        for (index, param) in PARAMS.iter().enumerate() {
            values[index] = param.default;
        }
        let mut plugin = Self {
            values,
            dsp: EqDsp::new(),
            shared: Arc::new(Shared::new()),
        };
        plugin.dsp.prepare(48000.0, 2);
        plugin.dsp.set_params(&plugin.values);
        plugin
    }

    /// A plugin that renders offline from the start: what it plays does not depend on how fast
    /// it is run. For tests and measurements.
    pub fn offline() -> Self {
        let mut plugin = Self::new();
        plugin.dsp.set_offline(true);
        plugin
    }

    pub fn values(&self) -> &[f32; PARAM_COUNT] {
        &self.values
    }

    pub fn spectrum(&self) -> &[f32; crate::dsp::SPECTRUM_BINS] {
        self.dsp.spectrum()
    }

    pub fn magnitude_db(&self, hz: f32) -> f32 {
        self.dsp.magnitude_db(hz)
    }

    pub fn output_db(&self) -> [f32; 2] {
        self.dsp.output_db()
    }

    /// Left and right input meters, before the first band.
    pub fn input_meter(&self) -> [crate::dsp::MeterReading; 2] {
        self.dsp.input_meter()
    }

    /// Left and right output meters, after trim.
    pub fn output_meter(&self) -> [crate::dsp::MeterReading; 2] {
        self.dsp.output_meter()
    }

    pub fn sample_rate(&self) -> f32 {
        self.dsp.sample_rate()
    }

    /// What the editor reads: the analyser rings and the meter peaks.
    pub fn shared(&self) -> Arc<Shared> {
        self.shared.clone()
    }

    /// In-place stereo block, for the standalone's audio callback.
    pub fn process_stereo(&mut self, left: &mut [f32], right: &mut [f32]) {
        let frames = left.len().min(right.len());
        self.run(&mut [left, right], frames);
    }

    fn run(&mut self, io: &mut [&mut [f32]], frames: usize) {
        let watched = self.shared.watchers.load(Ordering::Relaxed) > 0;
        let shown = io.iter().take(2).map(|channel| channel.len()).fold(frames, usize::min);
        if watched {
            publish(&self.shared.pre, io, shown);
        }
        self.dsp.process_block(io, frames);
        if watched {
            publish(&self.shared.post, io, shown);
            self.shared.autogain.store(self.dsp.autogain_db().to_bits(), Ordering::Relaxed);
            for (slot, peak) in self.shared.peaks.iter().zip(self.dsp.block_peaks()) {
                if peak > f32::from_bits(slot.load(Ordering::Relaxed)) {
                    slot.store(peak.to_bits(), Ordering::Relaxed);
                }
            }
        }
    }
}

impl Default for EqPlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for EqPlugin {
    fn info(&self) -> &'static PluginInfo {
        &INFO
    }

    fn prepare(&mut self, sample_rate: f32, _max_block: usize, channels: usize) {
        self.dsp.prepare(sample_rate, channels);
        self.shared.rate.store(self.dsp.sample_rate().to_bits(), Ordering::Relaxed);
        self.dsp.set_params(&self.values);
    }

    fn reset(&mut self) {
        self.dsp.reset();
    }

    fn set_offline(&mut self, offline: bool) {
        self.dsp.set_offline(offline);
    }

    fn latency(&self) -> usize {
        self.dsp.latency()
    }

    // A filter rings after its input stops: seconds for a sharp band at 20 Hz.
    fn tail(&self) -> Tail {
        Tail::from_samples(self.dsp.tail())
    }

    fn set_param(&mut self, id: &str, value: f32) -> bool {
        let Some(index) = PARAMS.iter().position(|param| param.id == id) else {
            return false;
        };
        self.values[index] = PARAMS[index].clamp(value);
        self.dsp.set_params(&self.values);
        true
    }

    fn param(&self, id: &str) -> Option<f32> {
        PARAMS
            .iter()
            .position(|param| param.id == id)
            .map(|index| self.values[index])
    }

    fn process(&mut self, io: &mut [&mut [f32]], frames: usize) {
        self.run(io, frames);
    }

    // An equaliser reads no MIDI. Without this the VST3 lists a parameter for every MIDI controller.
    fn note_ports(&self) -> NotePorts {
        NotePorts { input: false, output: false }
    }

    // The state is the parameters and nothing else, so a save or load never touches the engine.
    fn state_is_parameters_only(&self) -> bool {
        true
    }

    // The Audio Unit codes of 0.1.0 and 0.2.0. Sessions find the plugin by them, so they stay.
    fn au_ids(&self) -> Option<AuIds> {
        Some(AuIds { subtype: *b"FrEQ", manufacturer: *b"MstM" })
    }

    // Fixed from 0.2.1 on, with OpenGrid's manufacturer code. 0.2.0 used IDs hashed from the plugin
    // id, which cannot go in a page table.
    fn aax_ids(&self) -> Option<AaxIds> {
        Some(AaxIds { manufacturer: *b"OpGd", product: *b"FrEQ", mono: *b"FrEM", stereo: *b"FrES" })
    }

    fn editor_state(&self) -> Option<EditorState> {
        Some(self.shared.clone())
    }
}
