// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Marcos Quirino Deida
//! Six series bands, each a peak, pass, or shelf. Minimum phase is the biquad
//! path. Linear phase is a symmetric FIR of that magnitude. Analog ZL designs
//! the same sections at 16× and renders a causal kernel with no latency.

use openplugin::dsp::{Biquad, BlockConvolver, Delta, FilterType, LoudnessMatch};

use crate::params::{
    freq_index, gain_index, q_index, type_index, AUTOGAIN_INDEX, BANDS, DELTA_INDEX, PARAM_COUNT, PHASE_INDEX, TRIM_INDEX,
};

const MAX_CHANNELS: usize = 8;
const FIR_LEN: usize = 1024;
/// The engine works through a block in pieces of at most this many samples.
const CHUNK: usize = 1024;
pub const SPECTRUM_BINS: usize = 64;

/// Bottom of the level meters, in dBFS.
pub const METER_FLOOR_DB: f32 = -80.0;
/// How fast a meter bar falls once the signal drops, in dB per second.
pub const METER_FALL_DB_PER_S: f32 = 20.0;
/// How long the peak marker stays put before it falls.
pub const METER_HOLD_S: f32 = 1.5;

/// One channel of a peak meter. The bar jumps to a new peak at once and falls at
/// [`METER_FALL_DB_PER_S`]. The hold marker waits [`METER_HOLD_S`], then falls at the same rate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeterReading {
    pub level_db: f32,
    pub hold_db: f32,
}

impl MeterReading {
    pub const SILENT: Self = Self { level_db: METER_FLOOR_DB, hold_db: METER_FLOOR_DB };
}

/// The ballistics behind a [`MeterReading`]. The engine keeps four and the editor keeps four of
/// its own, fed with the peaks the engine publishes, so a meter keeps falling when a host stops
/// calling `process`.
#[derive(Debug, Clone, Copy)]
pub struct Meter {
    reading: MeterReading,
    hold_left: f32,
}

impl Default for Meter {
    fn default() -> Self {
        Self::new()
    }
}

impl Meter {
    pub const fn new() -> Self {
        Self { reading: MeterReading::SILENT, hold_left: 0.0 }
    }

    pub fn reading(&self) -> MeterReading {
        self.reading
    }

    /// `peak` is the largest absolute sample of a block that lasted `seconds`.
    pub fn push(&mut self, peak: f32, seconds: f32) {
        let db = if peak < 1.0e-4 { METER_FLOOR_DB } else { (20.0 * peak.log10()).max(METER_FLOOR_DB) };
        let fall = METER_FALL_DB_PER_S * seconds;
        self.reading.level_db = db.max(self.reading.level_db - fall);
        if db >= self.reading.hold_db {
            self.reading.hold_db = db;
            self.hold_left = METER_HOLD_S;
        } else if self.hold_left > 1.0e-4 {
            // The epsilon absorbs f32 rounding in the countdown. Without it the marker waited
            // one extra block: 1.52 s instead of 1.51 s at 480-sample blocks.
            self.hold_left -= seconds;
        } else {
            self.reading.hold_db = (self.reading.hold_db - fall).max(self.reading.level_db);
        }
    }
}

fn block_peak(samples: &[f32]) -> f32 {
    samples.iter().fold(0.0f32, |peak, sample| peak.max(sample.abs()))
}

#[derive(Debug, Clone)]
struct Channel {
    bands: [Biquad; BANDS],
}

impl Channel {
    fn new() -> Self {
        Self {
            bands: std::array::from_fn(|_| Biquad::new()),
        }
    }

    fn reset(&mut self) {
        for band in &mut self.bands {
            band.reset();
        }
    }
}

pub struct EqDsp {
    sample_rate: f32,
    values: [f32; PARAM_COUNT],
    phase_mode: u8,
    trim_lin: f32,
    fir: [f32; FIR_LEN],
    /// Neon overlap-save from the SDK. Replaces the scalar 2048-point complex transform.
    convolver: BlockConvolver,
    spectrum: [f32; SPECTRUM_BINS],
    input_meter: [Meter; 2],
    output_meter: [Meter; 2],
    /// Largest absolute sample of the last block, per channel: input, then output.
    block_peaks: [f32; 4],
    channels: Vec<Channel>,
    /// Delta listening: the bands' output minus the input, the input delayed by the latency.
    delta: Delta,
    /// Autogain: the gain that keeps the bands' output as loud as the input.
    loudness: LoudnessMatch,
    autogain: bool,
    /// The autogain being applied, in dB. Zero while Delta plays.
    auto_db: f32,
    /// Trim times autogain at the end of the last piece, so the next one ramps from it.
    gain_now: f32,
    tail: usize,
    /// The input of the piece being worked on, per channel.
    dry: Vec<Vec<f32>>,
    /// A copy of the bands' output for the loudness measurement, left and right.
    wet: [Vec<f32>; 2],
}

impl EqDsp {
    pub fn new() -> Self {
        let mut dsp = Self {
            sample_rate: 48000.0,
            values: defaults(),
            phase_mode: 0,
            trim_lin: 1.0,
            fir: identity_fir(),
            convolver: BlockConvolver::new(1),
            spectrum: [-100.0; SPECTRUM_BINS],
            input_meter: [Meter::new(); 2],
            output_meter: [Meter::new(); 2],
            block_peaks: [0.0; 4],
            channels: Vec::new(),
            delta: Delta::prepare(1, LINEAR_LATENCY, 48000.0, DELTA_GLIDE_MS),
            loudness: LoudnessMatch::new(48000.0),
            autogain: false,
            auto_db: 0.0,
            gain_now: 1.0,
            tail: 0,
            dry: Vec::new(),
            wet: [Vec::new(), Vec::new()],
        };
        dsp.apply_coeffs();
        dsp
    }

    pub fn prepare(&mut self, sample_rate: f32, channels: usize) {
        self.sample_rate = sample_rate.max(1000.0);
        let n = channels.clamp(1, MAX_CHANNELS);
        self.channels.clear();
        self.channels.resize(n, Channel::new());
        if self.convolver.channels() != n {
            self.convolver = BlockConvolver::new(n);
        }
        // A fresh convolver has no impulse yet, so the next design has to give it one.
        self.phase_mode = 0;
        self.delta = Delta::prepare(n, LINEAR_LATENCY, self.sample_rate, DELTA_GLIDE_MS);
        self.loudness = LoudnessMatch::new(self.sample_rate);
        self.dry = vec![vec![0.0; CHUNK]; n];
        self.wet = [vec![0.0; CHUNK], vec![0.0; CHUNK]];
        self.autogain = false;
        self.apply_coeffs();
        self.delta.snap();
        self.gain_now = self.trim_lin;
    }

    pub fn reset(&mut self) {
        for channel in &mut self.channels {
            channel.reset();
        }
        self.convolver.reset();
        self.delta.reset();
        self.delta.snap();
        self.loudness.reset();
        self.auto_db = 0.0;
        self.gain_now = self.trim_lin;
        self.input_meter = [Meter::new(); 2];
        self.output_meter = [Meter::new(); 2];
    }

    pub fn latency(&self) -> usize {
        if self.phase_mode == 1 { FIR_LEN / 2 } else { 0 }
    }

    pub fn spectrum(&self) -> &[f32; SPECTRUM_BINS] {
        &self.spectrum
    }

    pub fn sample_rate(&self) -> f32 {
        self.sample_rate
    }

    /// Output level of the left and right channel, after trim.
    pub fn output_db(&self) -> [f32; 2] {
        [self.output_meter[0].reading.level_db, self.output_meter[1].reading.level_db]
    }

    /// Left and right input meters, taken before the first band.
    pub fn input_meter(&self) -> [MeterReading; 2] {
        [self.input_meter[0].reading, self.input_meter[1].reading]
    }

    /// Left and right output meters, taken after trim.
    pub fn output_meter(&self) -> [MeterReading; 2] {
        [self.output_meter[0].reading, self.output_meter[1].reading]
    }

    /// Input left and right, then output left and right, of the last block.
    pub fn block_peaks(&self) -> [f32; 4] {
        self.block_peaks
    }

    /// The autogain being applied, in dB.
    pub fn autogain_db(&self) -> f32 {
        self.auto_db
    }

    pub fn set_params(&mut self, values: &[f32; PARAM_COUNT]) {
        self.values = *values;
        self.apply_coeffs();
    }

    /// Magnitude of the minimum-phase biquad chain, in dB, including trim.
    pub fn magnitude_db(&self, hz: f32) -> f32 {
        let mut hr = 1.0f32;
        let mut hi = 0.0f32;
        for stage in host_stages(&self.values, self.sample_rate) {
            let (sr, si) = stage_response(&stage, hz, self.sample_rate);
            let nr = hr * sr - hi * si;
            hi = hr * si + hi * sr;
            hr = nr;
        }
        let mag = (hr * hr + hi * hi).sqrt().max(1.0e-8);
        20.0 * mag.log10() + self.values[TRIM_INDEX]
    }

    /// In-place block: the bands, then Delta, then autogain and trim. Channels beyond the
    /// prepared count are left as they are. Minimum phase skips a peak whose gain is 0 dB.
    pub fn process_block(&mut self, io: &mut [&mut [f32]], frames: usize) {
        let channels = io.len().min(self.channels.len()).min(self.dry.len());
        let frames = io.iter().take(channels).map(|channel| channel.len()).fold(frames, usize::min);
        self.block_peaks = [0.0; 4];
        let mut offset = 0;
        while offset < frames {
            let count = (frames - offset).min(CHUNK);
            self.process_piece(io, channels, offset, count);
            offset += count;
        }
    }

    fn process_piece(&mut self, io: &mut [&mut [f32]], channels: usize, offset: usize, count: usize) {
        let seconds = count as f32 / self.sample_rate;
        let delta_busy = self.delta.is_enabled() || self.delta.amount() > 0.0;
        // The delayed input has to stay current while it is delayed at all.
        let lined = delta_busy || self.latency() > 0;
        // Autogain keeps running while it glides back to unity after it is switched off.
        let matching = self.autogain || self.loudness.gain_db() != 0.0;
        for (channel, samples) in io.iter_mut().take(channels).enumerate() {
            let samples = &mut samples[offset..offset + count];
            if channel < 2 {
                let peak = block_peak(samples);
                self.block_peaks[channel] = self.block_peaks[channel].max(peak);
                self.input_meter[channel].push(peak, seconds);
            }
            if lined || matching {
                self.dry[channel][..count].copy_from_slice(samples);
            }
            if self.phase_mode == 0 {
                self.process_minimum(channel, samples);
            } else {
                self.convolver.process(channel, samples);
            }
        }
        let dry: [&[f32]; MAX_CHANNELS] =
            std::array::from_fn(|channel| self.dry.get(channel).map_or(&[][..], |samples| &samples[..count]));
        if matching {
            // The measurement works on a copy: its gain is applied below, with trim, so that it
            // can fade out while Delta fades in.
            let measured = channels.min(2);
            let [left, right] = &mut self.wet;
            let mut wet: [&mut [f32]; 2] = [&mut left[..count], &mut right[..count]];
            for (copy, samples) in wet.iter_mut().zip(io.iter().take(measured)) {
                copy.copy_from_slice(&samples[offset..offset + count]);
            }
            self.loudness.process(&dry[..measured], &mut wet[..measured]);
        }
        if lined {
            let mut rest = io.iter_mut().take(channels);
            let mut out: [&mut [f32]; MAX_CHANNELS] =
                std::array::from_fn(|_| rest.next().map_or(&mut [][..], |samples| &mut samples[offset..offset + count]));
            self.delta.process(&dry[..channels], &mut out[..channels]);
        }
        // Delta plays the difference without autogain. Trim applies to both.
        self.auto_db = self.loudness.gain_db() * (1.0 - self.delta.amount());
        let target = self.trim_lin * 10.0_f32.powf(self.auto_db / 20.0);
        let (from, step) = (self.gain_now, (target - self.gain_now) / count as f32);
        for (channel, samples) in io.iter_mut().take(channels).enumerate() {
            let samples = &mut samples[offset..offset + count];
            let mut peak = 0.0f32;
            if step == 0.0 {
                for sample in samples.iter_mut() {
                    *sample *= from;
                    peak = peak.max(sample.abs());
                }
            } else {
                for (index, sample) in samples.iter_mut().enumerate() {
                    *sample *= from + step * (index + 1) as f32;
                    peak = peak.max(sample.abs());
                }
            }
            self.push_output(channel, peak, count);
        }
        self.gain_now = target;
    }

    fn process_minimum(&mut self, channel: usize, samples: &mut [f32]) {
        let mut active = [true; BANDS];
        for (band, on) in active.iter_mut().enumerate() {
            let kind = filter_kind(self.values[type_index(band)]);
            *on = !(matches!(kind, FilterType::Peaking) && self.values[gain_index(band)].abs() < 1.0e-3);
        }
        let Some(state) = self.channels.get_mut(channel) else { return };
        if !active.contains(&true) {
            return;
        }
        for sample in samples.iter_mut() {
            let mut y = *sample;
            for (band, on) in state.bands.iter_mut().zip(active) {
                if on {
                    y = band.process_sample(y);
                }
            }
            *sample = y;
        }
    }

    fn push_output(&mut self, channel: usize, peak: f32, frames: usize) {
        if channel < 2 {
            self.block_peaks[2 + channel] = self.block_peaks[2 + channel].max(peak);
            self.output_meter[channel].push(peak, frames as f32 / self.sample_rate);
        }
    }

    /// How long the output rings after the input stops, in samples.
    pub fn tail(&self) -> usize {
        self.tail
    }

    fn apply_coeffs(&mut self) {
        let sr = self.sample_rate;
        let was_fir = self.phase_mode != 0;
        self.phase_mode = (self.values[PHASE_INDEX].round() as i32).clamp(0, 2) as u8;
        self.trim_lin = 10.0_f32.powf(self.values[TRIM_INDEX] / 20.0);
        let autogain = self.values[AUTOGAIN_INDEX] > 0.5;
        if autogain && !self.autogain {
            // Switched on: start from unity and measure afresh.
            self.loudness.reset();
        }
        self.autogain = autogain;
        self.loudness.set_enabled(autogain);
        self.delta.set_enabled(self.values[DELTA_INDEX] > 0.5);
        self.delta.set_latency(if self.phase_mode == 1 { LINEAR_LATENCY } else { 0 });
        for channel in &mut self.channels {
            configure_channel(channel, &self.values, sr);
        }
        // Minimum phase plays the biquads and never touches the convolver, so it builds no impulse.
        self.tail = match self.phase_mode {
            0 => ring_samples(&self.values, sr),
            _ => FIR_LEN,
        };
        if self.phase_mode == 0 {
            return;
        }
        let mut prototype = Channel::new();
        configure_channel(&mut prototype, &self.values, sr);
        self.fir = if self.phase_mode == 1 { design_linear(&prototype) } else { design_analog_zl(&self.values, sr) };
        if !was_fir {
            // The convolver's history is from the last time a FIR mode played.
            self.convolver.reset();
        }
        // shortcut: `set_kernel` makes one allocation, so a parameter change in a FIR mode allocates on
        // the audio thread. Remove this note when the SDK's convolver reuses its buffer.
        self.convolver.set_kernel(&self.fir);
    }
}

/// Samples until the minimum-phase bands have rung down by 120 dB. A section's ring decays as
/// `exp(-pi f t / Q)`. A boost of `A` sharpens a peak's poles by `A`, and the sections' times add.
fn ring_samples(values: &[f32; PARAM_COUNT], sample_rate: f32) -> usize {
    const DOWN_120_DB: f32 = 13.8;
    let mut seconds = 0.0f32;
    for band in (0..BANDS).filter(|&band| !band_is_flat(values, band)) {
        let pass = matches!(filter_kind(values[type_index(band)]), FilterType::HighPass | FilterType::LowPass);
        let sharpened = if pass { 1.0 } else { 10.0_f32.powf(values[gain_index(band)].abs() / 40.0) };
        let q = values[q_index(band)].max(0.2) * sharpened;
        seconds += DOWN_120_DB * q / (std::f32::consts::PI * values[freq_index(band)].max(20.0));
    }
    (seconds * sample_rate).ceil() as usize
}

/// How long Delta takes to fade in or out, in milliseconds.
const DELTA_GLIDE_MS: f32 = 20.0;

/// Samples of delay the linear-phase mode reports.
pub const LINEAR_LATENCY: usize = FIR_LEN / 2;

/// One band's magnitude in dB at each of `freqs`, written to `out`. The editor draws every band
/// and their sum with it. `mode` is the phase parameter: Analog ZL designs at 16 times the rate,
/// so its top octave differs from the other two.
pub fn band_curve(values: &[f32; PARAM_COUNT], band: usize, sample_rate: f32, freqs: &[f32], out: &mut [f32]) {
    let zl = values[PHASE_INDEX].round() as i32 == 2;
    let rate = if zl { sample_rate * 16.0 } else { sample_rate };
    let stage = stage_for_band(values, band, rate);
    for (db, &hz) in out.iter_mut().zip(freqs) {
        let (re, im) = stage_response(&stage, hz, rate);
        *db = 20.0 * (re * re + im * im).sqrt().max(1.0e-8).log10();
    }
}

/// Whether a band changes the sound: a peak or shelf at 0 dB does not.
pub fn band_is_flat(values: &[f32; PARAM_COUNT], band: usize) -> bool {
    !matches!(filter_kind(values[type_index(band)]), FilterType::HighPass | FilterType::LowPass) && values[gain_index(band)].abs() < 1.0e-3
}

fn configure_channel(channel: &mut Channel, values: &[f32; PARAM_COUNT], sr: f32) {
    for band in 0..BANDS {
        let kind = filter_kind(values[type_index(band)]);
        let freq = values[freq_index(band)];
        let q = values[q_index(band)].max(0.2);
        let gain = if matches!(kind, FilterType::HighPass | FilterType::LowPass) {
            0.0
        } else {
            values[gain_index(band)]
        };
        channel.bands[band].configure(kind, sr, freq, q, gain);
    }
}

fn filter_kind(type_value: f32) -> FilterType {
    match type_value.round() as i32 {
        1 => FilterType::HighPass,
        2 => FilterType::LowPass,
        3 => FilterType::LowShelf,
        4 => FilterType::HighShelf,
        _ => FilterType::Peaking,
    }
}

fn host_stages(values: &[f32; PARAM_COUNT], rate: f32) -> Vec<Stage> {
    let mut stages = Vec::with_capacity(BANDS);
    for band in 0..BANDS {
        stages.push(stage_for_band(values, band, rate));
    }
    stages
}

fn stage_for_band(values: &[f32; PARAM_COUNT], band: usize, rate: f32) -> Stage {
    let kind = filter_kind(values[type_index(band)]);
    let gain = if matches!(kind, FilterType::HighPass | FilterType::LowPass) {
        0.0
    } else {
        values[gain_index(band)]
    };
    bilinear_stage(kind, rate, values[freq_index(band)], values[q_index(band)].max(0.2), gain)
}

fn design_linear(proto: &Channel) -> [f32; FIR_LEN] {
    let mut scratch = proto.clone();
    scratch.reset();
    let mut ir = [0.0f32; FIR_LEN];
    ir[0] = run_bands(&mut scratch, 1.0);
    for sample in ir.iter_mut().skip(1) {
        *sample = run_bands(&mut scratch, 0.0);
    }
    let mut re = ir;
    let mut im = [0.0f32; FIR_LEN];
    fft(&mut re, &mut im, false);
    for index in 0..FIR_LEN {
        let mag = (re[index] * re[index] + im[index] * im[index]).sqrt();
        re[index] = mag;
        im[index] = 0.0;
    }
    fft(&mut re, &mut im, true);
    let mut fir = [0.0f32; FIR_LEN];
    let mid = FIR_LEN / 2;
    for index in 0..FIR_LEN {
        fir[(index + mid) % FIR_LEN] = re[index];
    }
    fir
}

fn run_bands(channel: &mut Channel, x: f32) -> f32 {
    let mut y = x;
    for band in &mut channel.bands {
        y = band.process_sample(y);
    }
    y
}

fn design_analog_zl(values: &[f32; PARAM_COUNT], host_rate: f32) -> [f32; FIR_LEN] {
    let design_rate = host_rate * 16.0;
    let stages: [Stage; BANDS] = std::array::from_fn(|band| stage_for_band(values, band, design_rate));
    let mut re = [0.0f32; FIR_LEN];
    let mut im = [0.0f32; FIR_LEN];
    for bin in 0..=FIR_LEN / 2 {
        let freq = if bin == 0 { 1.0 } else { bin as f32 * host_rate / FIR_LEN as f32 };
        let mut hr = 1.0f32;
        let mut hi = 0.0f32;
        for stage in &stages {
            let (sr, si) = stage_response(stage, freq, design_rate);
            let nr = hr * sr - hi * si;
            hi = hr * si + hi * sr;
            hr = nr;
        }
        re[bin] = hr;
        im[bin] = hi;
        if bin > 0 && bin < FIR_LEN / 2 {
            re[FIR_LEN - bin] = hr;
            im[FIR_LEN - bin] = -hi;
        }
    }
    fft(&mut re, &mut im, true);
    let mut fir = [0.0f32; FIR_LEN];
    let keep = FIR_LEN / 2;
    for i in 0..keep {
        let fade = if i > keep - 64 { (keep - 1 - i) as f32 / 64.0 } else { 1.0 };
        fir[i] = re[i] * fade;
    }
    fir
}

struct Stage {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
}

fn bilinear_stage(filter: FilterType, design_rate: f32, freq: f32, q: f32, gain_db: f32) -> Stage {
    let sr = design_rate.max(1000.0);
    let f0 = freq.clamp(10.0, sr * 0.499);
    let q = q.max(0.05);
    let w0 = std::f32::consts::TAU * f0 / sr;
    let cos_w0 = w0.cos();
    let alpha = w0.sin() / (2.0 * q);
    let a = 10.0_f32.powf(gain_db / 40.0);
    let (b0, b1, b2, a0, a1, a2) = match filter {
        FilterType::LowPass => {
            let b1 = 1.0 - cos_w0;
            let b0 = b1 * 0.5;
            (b0, b1, b0, 1.0 + alpha, -2.0 * cos_w0, 1.0 - alpha)
        }
        FilterType::HighPass => {
            let b0 = (1.0 + cos_w0) * 0.5;
            (b0, -(1.0 + cos_w0), b0, 1.0 + alpha, -2.0 * cos_w0, 1.0 - alpha)
        }
        FilterType::LowShelf => {
            let a_plus = a + 1.0;
            let a_minus = a - 1.0;
            let s = 2.0 * a.sqrt() * alpha;
            (
                a * (a_plus - a_minus * cos_w0 + s),
                2.0 * a * (a_minus - a_plus * cos_w0),
                a * (a_plus - a_minus * cos_w0 - s),
                a_plus + a_minus * cos_w0 + s,
                -2.0 * (a_minus + a_plus * cos_w0),
                a_plus + a_minus * cos_w0 - s,
            )
        }
        FilterType::HighShelf => {
            let a_plus = a + 1.0;
            let a_minus = a - 1.0;
            let s = 2.0 * a.sqrt() * alpha;
            (
                a * (a_plus + a_minus * cos_w0 + s),
                -2.0 * a * (a_minus + a_plus * cos_w0),
                a * (a_plus + a_minus * cos_w0 - s),
                a_plus - a_minus * cos_w0 + s,
                2.0 * (a_minus - a_plus * cos_w0),
                a_plus - a_minus * cos_w0 - s,
            )
        }
        _ => (1.0 + alpha * a, -2.0 * cos_w0, 1.0 - alpha * a, 1.0 + alpha / a, -2.0 * cos_w0, 1.0 - alpha / a),
    };
    let inv = 1.0 / a0;
    Stage { b0: b0 * inv, b1: b1 * inv, b2: b2 * inv, a1: a1 * inv, a2: a2 * inv }
}

fn stage_response(stage: &Stage, freq: f32, rate: f32) -> (f32, f32) {
    let w = std::f32::consts::TAU * freq / rate.max(1.0);
    let z1_re = w.cos();
    let z1_im = -w.sin();
    let z2_re = z1_re * z1_re - z1_im * z1_im;
    let z2_im = 2.0 * z1_re * z1_im;
    let num_re = stage.b0 + stage.b1 * z1_re + stage.b2 * z2_re;
    let num_im = stage.b1 * z1_im + stage.b2 * z2_im;
    let den_re = 1.0 + stage.a1 * z1_re + stage.a2 * z2_re;
    let den_im = stage.a1 * z1_im + stage.a2 * z2_im;
    let den = den_re * den_re + den_im * den_im;
    if den < 1.0e-20 {
        return (1.0, 0.0);
    }
    ((num_re * den_re + num_im * den_im) / den, (num_im * den_re - num_re * den_im) / den)
}

fn identity_fir() -> [f32; FIR_LEN] {
    let mut fir = [0.0; FIR_LEN];
    fir[FIR_LEN / 2] = 1.0;
    fir
}

fn fft(re: &mut [f32], im: &mut [f32], inverse: bool) {
    let n = re.len();
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = std::f32::consts::TAU / len as f32 * if inverse { 1.0 } else { -1.0 };
        let wlen_re = ang.cos();
        let wlen_im = ang.sin();
        let mut i = 0;
        while i < n {
            let mut w_re = 1.0f32;
            let mut w_im = 0.0f32;
            for k in 0..len / 2 {
                let u_re = re[i + k];
                let u_im = im[i + k];
                let v_re = re[i + k + len / 2] * w_re - im[i + k + len / 2] * w_im;
                let v_im = re[i + k + len / 2] * w_im + im[i + k + len / 2] * w_re;
                re[i + k] = u_re + v_re;
                im[i + k] = u_im + v_im;
                re[i + k + len / 2] = u_re - v_re;
                im[i + k + len / 2] = u_im - v_im;
                let next_re = w_re * wlen_re - w_im * wlen_im;
                w_im = w_re * wlen_im + w_im * wlen_re;
                w_re = next_re;
            }
            i += len;
        }
        len <<= 1;
    }
    if inverse {
        let scale = 1.0 / n as f32;
        for value in re.iter_mut() {
            *value *= scale;
        }
        for value in im.iter_mut() {
            *value *= scale;
        }
    }
}

fn defaults() -> [f32; PARAM_COUNT] {
    let mut values = [0.0; PARAM_COUNT];
    for (index, param) in crate::params::PARAMS.iter().enumerate() {
        values[index] = param.default;
    }
    values
}

impl Default for EqDsp {
    fn default() -> Self {
        Self::new()
    }
}
