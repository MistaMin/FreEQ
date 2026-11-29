// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Marcos Quirino Deida
//! Six series bands, each a peak, pass, or shelf. Minimum phase is six state-variable sections
//! in series, both channels in one loop. Linear phase is a symmetric FIR of that magnitude. Analog ZL designs
//! the same sections at 16× and renders a causal kernel with no latency.

use openplugin::dsp::{Delta, FilterType, LongConvolver, LoudnessMatch};

use crate::impulse::{self, Impulse};

use crate::params::{
    freq_index, gain_index, q_index, type_index, AUTOGAIN_INDEX, BANDS, DELTA_INDEX, PARAM_COUNT, PHASE_INDEX, TRIM_INDEX,
};

const MAX_CHANNELS: usize = 8;
pub(crate) const FIR_LEN: usize = 1024;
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

/// Writes zero over every sample that is not a number or too small to hear (a denormal). Neither
/// may reach a filter's state, and arithmetic on denormals is several times slower. One compare
/// and select per sample, no branch.
fn clean(samples: &mut [f32]) {
    for sample in samples.iter_mut() {
        let size = sample.abs();
        *sample = if (1.0e-30..f32::INFINITY).contains(&size) { *sample } else { 0.0 };
    }
}

fn block_peak(samples: &[f32]) -> f32 {
    samples.iter().fold(0.0f32, |peak, sample| peak.max(sample.abs()))
}

/// Samples between two steps of a gliding parameter.
const GLIDE_STEP: usize = 32;
/// Time constant of the glide, in seconds. A change is 99 percent done after five of these.
const GLIDE_SECONDS: f32 = 0.012;

/// One band: a trapezoidal state-variable filter (Zavalishin, Simper), with the same response
/// as the cookbook biquad the curves are drawn from. Its two states are the integrator states,
/// so a coefficient may change at any sample without the jump a direct-form state makes.
///
/// The update is written out as a two-state linear system. That puts the nine products side by
/// side, and the path from input to output is one multiply-add, so six bands in series cost
/// little more than one.
#[derive(Debug, Clone, Copy)]
struct Section {
    /// Output: `cx * x + c1 * s1 + c2 * s2`.
    cx: f64,
    c1: f64,
    c2: f64,
    /// Next first state: `px * x + p1 * s1 + p2 * s2`.
    px: f64,
    p1: f64,
    p2: f64,
    /// Next second state: `qx * x + q1 * s1 + q2 * s2`.
    qx: f64,
    q1: f64,
    q2: f64,
}

impl Section {
    fn design(kind: FilterType, sample_rate: f32, freq: f32, q: f32, gain_db: f32) -> Self {
        let fs = f64::from(sample_rate.max(1000.0));
        let f = f64::from(freq).clamp(10.0, fs * 0.499);
        let g0 = (std::f64::consts::PI * f / fs).tan();
        let k0 = 1.0 / f64::from(q.max(0.05));
        let a = 10.0_f64.powf(f64::from(gain_db) / 40.0);
        // g and k of the integrators, then the mix of input, band pass and low pass.
        let (g, k, m0, m1, m2) = match kind {
            FilterType::LowPass => (g0, k0, 0.0, 0.0, 1.0),
            FilterType::HighPass => (g0, k0, 1.0, -k0, -1.0),
            FilterType::LowShelf => (g0 / a.sqrt(), k0, 1.0, k0 * (a - 1.0), a * a - 1.0),
            FilterType::HighShelf => (g0 * a.sqrt(), k0, a * a, k0 * (1.0 - a) * a, 1.0 - a * a),
            _ => (g0, k0 / a, 1.0, k0 / a * (a * a - 1.0), 0.0),
        };
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        let a3 = g * a2;
        Self {
            cx: m0 + m1 * a2 + m2 * a3,
            c1: m1 * a1 + m2 * a2,
            c2: m2 * (1.0 - a3) - m1 * a2,
            px: 2.0 * a2,
            p1: 2.0 * a1 - 1.0,
            p2: -2.0 * a2,
            qx: 2.0 * a3,
            q1: 2.0 * a2,
            q2: 1.0 - 2.0 * a3,
        }
    }
}

/// The states of the six bands for two channels: `[band][channel]`.
#[derive(Debug, Clone, Copy)]
struct Pair {
    s1: [[f64; 2]; BANDS],
    s2: [[f64; 2]; BANDS],
}

impl Pair {
    const SILENT: Self = Self { s1: [[0.0; 2]; BANDS], s2: [[0.0; 2]; BANDS] };

    /// Runs the bands marked in `active` over two channels, sample by sample. The two channels
    /// are the two lanes of one 64-bit vector, so a band costs nine vector multiplies for both.
    fn run(&mut self, sections: &[Section; BANDS], active: &[bool; BANDS], left: &mut [f32], right: &mut [f32]) {
        // The bands in use, with their states, in a row.
        let mut live = [(sections[0], lanes::ZERO, lanes::ZERO, 0usize); BANDS];
        let mut count = 0;
        for band in (0..BANDS).filter(|&band| active[band]) {
            live[count] = (sections[band], lanes::pair(self.s1[band]), lanes::pair(self.s2[band]), band);
            count += 1;
        }
        // One loop per number of bands: with the count fixed the compiler unrolls the bands and
        // keeps every state in a register. A count known only at run time put the states in
        // memory, and the wait for each store made the cascade twice as slow.
        match count {
            1 => cascade::<1>(&mut live, left, right),
            2 => cascade::<2>(&mut live, left, right),
            3 => cascade::<3>(&mut live, left, right),
            4 => cascade::<4>(&mut live, left, right),
            5 => cascade::<5>(&mut live, left, right),
            6 => cascade::<6>(&mut live, left, right),
            _ => {}
        }
        // A state that left the finite range is cleared, and one that has decayed to nothing is
        // set to nothing, so neither a bad sample nor a denormal stays in the filter.
        let settle = |v: f64| if v.is_finite() && v.abs() >= 1.0e-30 { v } else { 0.0 };
        for (_, s1, s2, band) in &live[..count] {
            self.s1[*band] = lanes::split(*s1).map(settle);
            self.s2[*band] = lanes::split(*s2).map(settle);
        }
    }
}

/// A band in use: its section, its two states for both channels, and which band it is.
type Live = (Section, lanes::Lanes, lanes::Lanes, usize);

/// The first `N` bands of `live` in series over two channels.
#[inline(always)]
fn cascade<const N: usize>(live: &mut [Live; BANDS], left: &mut [f32], right: &mut [f32]) {
    let sections: [Section; N] = std::array::from_fn(|band| live[band].0);
    let mut s1: [lanes::Lanes; N] = std::array::from_fn(|band| live[band].1);
    let mut s2: [lanes::Lanes; N] = std::array::from_fn(|band| live[band].2);
    for (l, r) in left.iter_mut().zip(right.iter_mut()) {
        let mut x = lanes::pair([f64::from(*l), f64::from(*r)]);
        for band in 0..N {
            let c = &sections[band];
            let y = lanes::mix(c.cx, x, c.c1, s1[band], c.c2, s2[band]);
            let next = lanes::mix(c.px, x, c.p1, s1[band], c.p2, s2[band]);
            s2[band] = lanes::mix(c.qx, x, c.q1, s1[band], c.q2, s2[band]);
            s1[band] = next;
            x = y;
        }
        let [a, b] = lanes::split(x);
        (*l, *r) = (a as f32, b as f32);
    }
    for band in 0..N {
        (live[band].1, live[band].2) = (s1[band], s2[band]);
    }
}

/// Two 64-bit lanes, one per channel: NEON on Arm, SSE2 on x86, plain arrays elsewhere. All three
/// compute `a*x + (b*s + c*t)` in that order without fusing, so every machine gives the same bits.
#[cfg(target_arch = "aarch64")]
mod lanes {
    use core::arch::aarch64::*;

    pub type Lanes = float64x2_t;
    pub const ZERO: Lanes = unsafe { core::mem::transmute([0.0f64; 2]) };

    #[inline(always)]
    pub fn pair(v: [f64; 2]) -> Lanes {
        // SAFETY: `[f64; 2]` and `float64x2_t` are both 16 bytes of two doubles.
        unsafe { core::mem::transmute(v) }
    }

    #[inline(always)]
    pub fn split(v: Lanes) -> [f64; 2] {
        // SAFETY: as in `pair`.
        unsafe { core::mem::transmute(v) }
    }

    #[inline(always)]
    pub fn mix(a: f64, x: Lanes, b: f64, s: Lanes, c: f64, t: Lanes) -> Lanes {
        // SAFETY: NEON is part of every aarch64 target.
        unsafe { vaddq_f64(vmulq_n_f64(x, a), vaddq_f64(vmulq_n_f64(s, b), vmulq_n_f64(t, c))) }
    }
}

#[cfg(target_arch = "x86_64")]
mod lanes {
    use core::arch::x86_64::*;

    pub type Lanes = __m128d;
    pub const ZERO: Lanes = unsafe { core::mem::transmute([0.0f64; 2]) };

    #[inline(always)]
    pub fn pair(v: [f64; 2]) -> Lanes {
        // SAFETY: `[f64; 2]` and `__m128d` are both 16 bytes of two doubles.
        unsafe { core::mem::transmute(v) }
    }

    #[inline(always)]
    pub fn split(v: Lanes) -> [f64; 2] {
        // SAFETY: as in `pair`.
        unsafe { core::mem::transmute(v) }
    }

    #[inline(always)]
    pub fn mix(a: f64, x: Lanes, b: f64, s: Lanes, c: f64, t: Lanes) -> Lanes {
        // SAFETY: SSE2 is part of every x86_64 target.
        unsafe {
            _mm_add_pd(_mm_mul_pd(x, _mm_set1_pd(a)), _mm_add_pd(_mm_mul_pd(s, _mm_set1_pd(b)), _mm_mul_pd(t, _mm_set1_pd(c))))
        }
    }
}

#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
mod lanes {
    pub type Lanes = [f64; 2];
    pub const ZERO: Lanes = [0.0; 2];

    #[inline(always)]
    pub fn pair(v: [f64; 2]) -> Lanes {
        v
    }

    #[inline(always)]
    pub fn split(v: Lanes) -> [f64; 2] {
        v
    }

    #[inline(always)]
    pub fn mix(a: f64, x: Lanes, b: f64, s: Lanes, c: f64, t: Lanes) -> Lanes {
        [a * x[0] + (b * s[0] + c * t[0]), a * x[1] + (b * s[1] + c * t[1])]
    }
}

/// A band's frequency, gain and Q on their way to the values the host set. Frequency and Q
/// glide on a logarithmic scale.
#[derive(Debug, Clone, Copy)]
struct Glide {
    log_freq: f32,
    gain: f32,
    log_q: f32,
}

impl Glide {
    fn target(values: &[f32; PARAM_COUNT], band: usize) -> Self {
        Self {
            log_freq: values[freq_index(band)].clamp(10.0, 30000.0).ln(),
            gain: values[gain_index(band)],
            log_q: values[q_index(band)].max(0.2).ln(),
        }
    }

    /// One step towards `to`. Returns whether it has arrived.
    fn step(&mut self, to: &Self, share: f32) -> bool {
        let near = |from: &mut f32, to: f32, close: f32| {
            *from += (to - *from) * share;
            if (to - *from).abs() < close {
                *from = to;
            }
            *from == to
        };
        // Evaluate all three: each has to move.
        let freq = near(&mut self.log_freq, to.log_freq, 1.0e-4);
        let gain = near(&mut self.gain, to.gain, 1.0e-3);
        let q = near(&mut self.log_q, to.log_q, 1.0e-3);
        freq && gain && q
    }
}

pub struct EqDsp {
    sample_rate: f32,
    values: [f32; PARAM_COUNT],
    phase_mode: u8,
    trim_lin: f32,
    /// Where the impulses of the FIR modes come from: they are built on another thread.
    client: impulse::Client,
    /// The impulse in use. A FIR mode plays it once it is at least as new as `fresh_from`, and
    /// the minimum-phase bands until then: the same curve, without the mode's phase.
    impulse: Option<Box<Impulse>>,
    fresh_from: u64,
    /// The request `await_impulse` stopped waiting for, so that it does not wait for it twice.
    gave_up: u64,
    /// The host renders offline: a block waits for its impulse, so a render is exact.
    offline: bool,
    /// The SDK's partitioned convolvers, one per channel. They cost the same at any block size;
    /// the overlap-save one in the impulse costs one transform pair per call.
    long: Vec<LongConvolver>,
    /// Which of the two plays, how many small blocks came in a row, and whether each still
    /// has to be given the input history before it plays.
    overlapping: bool,
    small_blocks: u8,
    overlap_cold: bool,
    long_cold: bool,
    /// The last `FIR_LEN` input samples of each channel, as a ring written at `past_at`.
    past: Vec<[f32; FIR_LEN]>,
    past_at: usize,
    spectrum: [f32; SPECTRUM_BINS],
    input_meter: [Meter; 2],
    output_meter: [Meter; 2],
    /// Largest absolute sample of the last block, per channel: input, then output.
    block_peaks: [f32; 4],
    /// Channels prepared.
    channels: usize,
    /// The bands as they sound now, and whether each does anything.
    sections: [Section; BANDS],
    active: [bool; BANDS],
    /// Where each band's frequency, gain and Q are, and whether any is still on its way.
    glide: [Glide; BANDS],
    gliding: bool,
    /// The share of the way a gliding value moves per step.
    glide_share: f32,
    /// The filter states, two channels to a pair.
    pairs: Vec<Pair>,
    /// The second channel of a pair that has only one.
    spare: Vec<f32>,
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
            client: impulse::Client::new(),
            impulse: None,
            fresh_from: 0,
            gave_up: 0,
            offline: false,
            long: Vec::new(),
            overlapping: true,
            small_blocks: 0,
            overlap_cold: true,
            long_cold: true,
            past: Vec::new(),
            past_at: 0,
            spectrum: [-100.0; SPECTRUM_BINS],
            input_meter: [Meter::new(); 2],
            output_meter: [Meter::new(); 2],
            block_peaks: [0.0; 4],
            channels: 0,
            sections: [Section::design(FilterType::Peaking, 48000.0, 1000.0, 1.0, 0.0); BANDS],
            active: [false; BANDS],
            glide: std::array::from_fn(|band| Glide::target(&defaults(), band)),
            gliding: false,
            glide_share: 1.0,
            pairs: Vec::new(),
            spare: Vec::new(),
            delta: Delta::prepare(1, LINEAR_LATENCY, 48000.0, DELTA_GLIDE_MS),
            loudness: LoudnessMatch::new(48000.0),
            autogain: false,
            auto_db: 0.0,
            gain_now: 1.0,
            tail: 0,
            dry: Vec::new(),
            wet: [Vec::new(), Vec::new()],
        };
        dsp.apply_coeffs(true);
        dsp
    }

    pub fn prepare(&mut self, sample_rate: f32, channels: usize) {
        self.sample_rate = sample_rate.max(1000.0);
        let n = channels.clamp(1, MAX_CHANNELS);
        self.channels = n;
        self.pairs = vec![Pair::SILENT; n.div_ceil(2)];
        self.spare = vec![0.0; CHUNK];
        self.glide_share = 1.0 - (-(GLIDE_STEP as f32) / (GLIDE_SECONDS * self.sample_rate)).exp();
        self.long = (0..n).filter_map(|_| impulse::partitioned().build().ok()).collect();
        self.past = vec![[0.0; FIR_LEN]; n];
        self.past_at = 0;
        (self.overlapping, self.small_blocks) = (true, 0);
        // As if the mode had just been chosen: an impulse for this rate and these channels.
        self.phase_mode = 0;
        self.delta = Delta::prepare(n, LINEAR_LATENCY, self.sample_rate, DELTA_GLIDE_MS);
        self.loudness = LoudnessMatch::new(self.sample_rate);
        self.dry = vec![vec![0.0; CHUNK]; n];
        self.wet = [vec![0.0; CHUNK], vec![0.0; CHUNK]];
        self.autogain = false;
        self.apply_coeffs(true);
        self.arrive();
        // Here, on the main thread, and not in the first block.
        self.await_impulse();
        self.delta.snap();
        self.gain_now = self.trim_lin;
    }

    pub fn reset(&mut self) {
        self.pairs.fill(Pair::SILENT);
        self.arrive();
        self.forget();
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
        let old = std::mem::replace(&mut self.values, *values);
        // Trim, Autogain and Delta are not in the impulse.
        self.apply_coeffs(old[..=PHASE_INDEX] != values[..=PHASE_INDEX]);
        if self.phase_mode == 0 {
            // A new filter type takes effect at once. A new frequency, gain or Q is glided to.
            for band in 0..BANDS {
                if old[type_index(band)] != values[type_index(band)] {
                    self.design_band(band);
                }
                let (from, to) = (self.glide[band], Glide::target(values, band));
                self.gliding |= from.log_freq != to.log_freq || from.gain != to.gain || from.log_q != to.log_q;
            }
        }
    }

    /// Magnitude of the minimum-phase biquad chain, in dB, including trim.
    pub fn magnitude_db(&self, hz: f32) -> f32 {
        let mut hr = 1.0f32;
        let mut hi = 0.0f32;
        for band in 0..BANDS {
            let stage = stage_for_band(&self.values, band, self.sample_rate);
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
        let channels = io.len().min(self.channels).min(self.dry.len());
        let frames = io.iter().take(channels).map(|channel| channel.len()).fold(frames, usize::min);
        self.block_peaks = [0.0; 4];
        if self.phase_mode != 0 {
            self.take_impulses();
            if self.offline {
                self.await_impulse();
            }
            self.choose_convolver(frames);
        }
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
        let fir = self.phase_mode != 0;
        let playing = fir && self.impulse.as_ref().is_some_and(|impulse| impulse.serial >= self.fresh_from);
        if playing {
            self.prime(channels);
        } else {
            // Neither convolver is fed, so each needs the history when it plays again.
            (self.overlap_cold, self.long_cold) = (true, true);
        }
        for (channel, samples) in io.iter_mut().take(channels).enumerate() {
            let samples = &mut samples[offset..offset + count];
            clean(samples);
            if channel < 2 {
                let peak = block_peak(samples);
                self.block_peaks[channel] = self.block_peaks[channel].max(peak);
                self.input_meter[channel].push(peak, seconds);
            }
            if lined || matching {
                self.dry[channel][..count].copy_from_slice(samples);
            }
            if fir {
                if let Some(past) = self.past.get_mut(channel) {
                    let first = count.min(FIR_LEN - self.past_at);
                    past[self.past_at..self.past_at + first].copy_from_slice(&samples[..first]);
                    past[..count - first].copy_from_slice(&samples[first..]);
                }
            }
            if playing {
                match (self.impulse.as_mut(), self.long.get_mut(channel)) {
                    (Some(impulse), _) if self.overlapping => impulse.overlap.process(channel, samples),
                    (Some(impulse), Some(long)) => long.process_mono(&impulse.spectra, samples),
                    _ => {}
                }
            }
        }
        if fir {
            self.past_at = (self.past_at + count) % FIR_LEN;
        }
        if !playing {
            self.run_sections(io, channels, offset, count);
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
            // A value too small to hear is taken as zero before the multiply, so no denormal is
            // computed with and none leaves the plugin. The gain is never under -48 dB.
            let quiet = |y: f32| if y.abs() < 1.0e-30 { 0.0 } else { y };
            if step == 0.0 {
                for sample in samples.iter_mut() {
                    *sample = quiet(*sample) * from;
                    peak = peak.max(sample.abs());
                }
            } else {
                for (index, sample) in samples.iter_mut().enumerate() {
                    *sample = quiet(*sample) * (from + step * (index + 1) as f32);
                    peak = peak.max(sample.abs());
                }
            }
            self.push_output(channel, peak, count);
        }
        self.gain_now = target;
    }

    /// The minimum-phase bands over one piece. While a parameter glides, the piece is worked in
    /// steps and the moving bands get new coefficients at each. Once every band has arrived the
    /// whole piece is one run and the glide costs nothing.
    fn run_sections(&mut self, io: &mut [&mut [f32]], channels: usize, offset: usize, count: usize) {
        let mut done = 0;
        while done < count {
            let run = if self.gliding { GLIDE_STEP.min(count - done) } else { count - done };
            if self.gliding {
                self.glide_on();
            }
            if self.active.contains(&true) {
                let from = offset + done;
                for (pair, state) in io[..channels].chunks_mut(2).zip(self.pairs.iter_mut()) {
                    match pair {
                        [left, right] => state.run(&self.sections, &self.active, &mut left[from..from + run], &mut right[from..from + run]),
                        [only] => state.run(&self.sections, &self.active, &mut only[from..from + run], &mut self.spare[..run]),
                        _ => {}
                    }
                }
            }
            done += run;
        }
    }

    /// Moves every gliding band one step and gives it the coefficients of where it is now.
    fn glide_on(&mut self) {
        let mut arrived = true;
        for band in 0..BANDS {
            let to = Glide::target(&self.values, band);
            let here = &mut self.glide[band];
            if here.log_freq == to.log_freq && here.gain == to.gain && here.log_q == to.log_q {
                continue;
            }
            arrived &= here.step(&to, self.glide_share);
            self.design_band(band);
        }
        self.gliding = !arrived;
    }

    /// The section of `band` from where its glide is, and whether the band does anything.
    fn design_band(&mut self, band: usize) {
        let kind = filter_kind(self.values[type_index(band)]);
        let pass = matches!(kind, FilterType::HighPass | FilterType::LowPass);
        let here = self.glide[band];
        let gain = if pass { 0.0 } else { here.gain };
        let active = pass || gain.abs() >= 1.0e-3;
        if !active && self.active[band] {
            // A band that stops must not keep what it was ringing with for when it starts again.
            for pair in &mut self.pairs {
                pair.s1[band] = [0.0; 2];
                pair.s2[band] = [0.0; 2];
            }
        }
        self.active[band] = active;
        self.sections[band] = Section::design(kind, self.sample_rate, here.log_freq.exp(), here.log_q.exp(), gain);
    }

    /// Puts every band at its target at once: after `prepare` and `reset`, and in the FIR modes.
    fn arrive(&mut self) {
        for band in 0..BANDS {
            self.glide[band] = Glide::target(&self.values, band);
            self.design_band(band);
        }
        self.gliding = false;
    }

    /// Tells the engine whether the host renders offline. Offline, a block waits for the impulse
    /// of its values, so a render does not depend on how fast it runs.
    pub fn set_offline(&mut self, offline: bool) {
        self.offline = offline;
    }

    /// Takes every impulse the builder has finished and gives the old ones back. Does not lock,
    /// allocate or free.
    fn take_impulses(&mut self) {
        while let Some(new) = self.client.take() {
            if let Some(old) = self.impulse.replace(new) {
                self.client.retire(old);
            }
            // The new impulse's own convolver has heard nothing yet.
            self.overlap_cold = true;
        }
    }

    /// Waits until the impulse of the newest request is here, at most a quarter of a second per
    /// request. It sleeps: only for `prepare` and for a render the host has called offline.
    fn await_impulse(&mut self) {
        const TRIES: usize = 2500;
        if self.phase_mode == 0 || self.gave_up == self.client.asked() {
            return;
        }
        for _ in 0..TRIES {
            self.take_impulses();
            if self.impulse.as_ref().is_some_and(|impulse| impulse.serial == self.client.asked()) {
                return;
            }
            self.client.hurry();
            // rt-lint: allow(RT-4) reached from the audio path only in an offline render
            std::thread::sleep(std::time::Duration::from_micros(100));
        }
        self.gave_up = self.client.asked();
    }

    /// Picks the convolver for blocks of `frames`. The overlap-save one is the lighter above
    /// about 340 samples; the partitioned one below. It changes only after eight blocks in a
    /// row ask for the other, so a host that sends one odd block does not switch back and forth.
    fn choose_convolver(&mut self, frames: usize) {
        const SMALL: usize = 320;
        const IN_A_ROW: u8 = 8;
        self.small_blocks = if frames < SMALL { (self.small_blocks + 1).min(IN_A_ROW) } else { self.small_blocks.saturating_sub(1) };
        let overlapping = if self.overlapping { self.small_blocks < IN_A_ROW } else { self.small_blocks == 0 };
        if overlapping != self.overlapping {
            self.overlapping = overlapping;
            (self.overlap_cold, self.long_cold) = (true, true);
        }
    }

    /// Gives the convolver that plays next the last `FIR_LEN` input samples, if it has not been
    /// playing, so it carries on as if it had. One extra pass over 1024 samples per channel.
    fn prime(&mut self, channels: usize) {
        let cold = if self.overlapping { &mut self.overlap_cold } else { &mut self.long_cold };
        if !std::mem::take(cold) {
            return;
        }
        let Some(impulse) = self.impulse.as_mut() else { return };
        let Some(scratch) = self.spare.get_mut(..FIR_LEN) else { return };
        for (channel, past) in self.past.iter().take(channels).enumerate() {
            let (new, old) = past.split_at(self.past_at);
            scratch[..old.len()].copy_from_slice(old);
            scratch[old.len()..].copy_from_slice(new);
            if self.overlapping {
                impulse.overlap.process(channel, scratch);
            } else if let Some(long) = self.long.get_mut(channel) {
                long.reset();
                long.process_mono(&impulse.spectra, scratch);
            }
        }
    }

    /// Forgets the input the FIR modes have heard.
    fn forget(&mut self) {
        self.past.iter_mut().for_each(|past| past.fill(0.0));
        (self.overlap_cold, self.long_cold) = (true, true);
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

    /// Everything derived from the values. `bands_moved`: a band or the phase mode changed, so a
    /// FIR mode needs a new impulse.
    fn apply_coeffs(&mut self, bands_moved: bool) {
        let sr = self.sample_rate;
        let old_mode = self.phase_mode;
        let was_fir = old_mode != 0;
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
        self.tail = match self.phase_mode {
            0 => ring_samples(&self.values, sr),
            _ => FIR_LEN,
        };
        let mode_changed = old_mode != self.phase_mode;
        if was_fir && mode_changed {
            // The sections last ran before the FIR mode did.
            self.pairs.fill(Pair::SILENT);
        }
        if self.phase_mode == 0 {
            if was_fir {
                self.arrive();
            }
            return;
        }
        if !bands_moved {
            return;
        }
        // A FIR mode has no glide: its impulse is built from the values themselves.
        self.arrive();
        self.client.ask(&self.values, sr, self.channels);
        if mode_changed {
            // An impulse of the other mode, or of an earlier visit to this one, must not play.
            self.fresh_from = self.client.asked();
        }
        if !was_fir {
            // The history is from the last time a FIR mode played.
            self.forget();
        }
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

fn filter_kind(type_value: f32) -> FilterType {
    match type_value.round() as i32 {
        1 => FilterType::HighPass,
        2 => FilterType::LowPass,
        3 => FilterType::LowShelf,
        4 => FilterType::HighShelf,
        _ => FilterType::Peaking,
    }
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

/// The impulse of the FIR mode `values` select, at their settled values. Transforms on the stack:
/// for the builder's thread.
pub(crate) fn fir_impulse(values: &[f32; PARAM_COUNT], rate: f32) -> [f32; FIR_LEN] {
    if values[PHASE_INDEX].round() as i32 != 1 {
        return design_analog_zl(values, rate);
    }
    design_linear(&std::array::from_fn(|band| {
        let kind = filter_kind(values[type_index(band)]);
        let to = Glide::target(values, band);
        let gain = if matches!(kind, FilterType::HighPass | FilterType::LowPass) { 0.0 } else { to.gain };
        Section::design(kind, rate, to.log_freq.exp(), to.log_q.exp(), gain)
    }))
}

/// The impulse of the six sections, as far as it fits.
fn design_linear(sections: &[Section; BANDS]) -> [f32; FIR_LEN] {
    let mut ir = [0.0f32; FIR_LEN];
    let mut silence = [0.0f32; FIR_LEN];
    ir[0] = 1.0;
    let mut fresh = Pair::SILENT;
    fresh.run(sections, &[true; BANDS], &mut ir, &mut silence);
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

/// A cookbook biquad, for the curves and for the Analog ZL design. In 64 bits: at 40 Hz the
/// coefficients differ from 1 and 2 by parts in a hundred thousand, and 32 bits put the curve
/// a thirtieth of a decibel off.
struct Stage {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
}

fn bilinear_stage(filter: FilterType, design_rate: f32, freq: f32, q: f32, gain_db: f32) -> Stage {
    let sr = f64::from(design_rate.max(1000.0));
    let f0 = f64::from(freq).clamp(10.0, sr * 0.499);
    let q = f64::from(q.max(0.05));
    let w0 = std::f64::consts::TAU * f0 / sr;
    let cos_w0 = w0.cos();
    let alpha = w0.sin() / (2.0 * q);
    let a = 10.0_f64.powf(f64::from(gain_db) / 40.0);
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
    let w = std::f64::consts::TAU * f64::from(freq) / f64::from(rate.max(1.0));
    let z1_re = w.cos();
    let z1_im = -w.sin();
    let z2_re = z1_re * z1_re - z1_im * z1_im;
    let z2_im = 2.0 * z1_re * z1_im;
    let num_re = stage.b0 + stage.b1 * z1_re + stage.b2 * z2_re;
    let num_im = stage.b1 * z1_im + stage.b2 * z2_im;
    let den_re = 1.0 + stage.a1 * z1_re + stage.a2 * z2_re;
    let den_im = stage.a1 * z1_im + stage.a2 * z2_im;
    let den = den_re * den_re + den_im * den_im;
    if den < 1.0e-300 {
        return (1.0, 0.0);
    }
    (((num_re * den_re + num_im * den_im) / den) as f32, ((num_im * den_re - num_re * den_im) / den) as f32)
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A section has the response of the cookbook biquad the editor draws and the FIR modes are
    /// designed from: every type, boosts and cuts, wide and narrow, low and high, at three rates.
    #[test]
    fn a_section_has_the_response_of_the_drawn_biquad() {
        let kinds = [FilterType::Peaking, FilterType::HighPass, FilterType::LowPass, FilterType::LowShelf, FilterType::HighShelf];
        let mut worst = 0.0f64;
        for rate in [44100.0f32, 48000.0, 96000.0] {
            for kind in kinds {
                for (freq, q, gain) in [(40.0f32, 0.7f32, 12.0f32), (1000.0, 0.2, -18.0), (3000.0, 8.0, 18.0), (12000.0, 1.0, -6.0), (500.0, 2.5, 0.5)] {
                    let section = Section::design(kind, rate, freq, q, gain);
                    let stage = bilinear_stage(kind, rate, freq, q, gain);
                    // The impulse response, long enough for the sharpest low band to ring out.
                    let mut ir = vec![0.0f32; 1 << 17];
                    let mut silence = vec![0.0f32; 1 << 17];
                    ir[0] = 1.0;
                    let mut active = [false; BANDS];
                    active[0] = true;
                    let mut sections = [section; BANDS];
                    sections[0] = section;
                    Pair::SILENT.clone().run(&sections, &active, &mut ir, &mut silence);
                    for hz in [25.0f32, 100.0, 700.0, 1000.0, 2900.0, 8000.0, 15000.0] {
                        let w = std::f64::consts::TAU * f64::from(hz) / f64::from(rate);
                        let (mut re, mut im) = (0.0f64, 0.0f64);
                        for (n, &h) in ir.iter().enumerate() {
                            re += f64::from(h) * (w * n as f64).cos();
                            im -= f64::from(h) * (w * n as f64).sin();
                        }
                        let heard = 20.0 * re.hypot(im).max(1.0e-9).log10();
                        let (sr, si) = stage_response(&stage, hz, rate);
                        let drawn = 20.0 * f64::from(sr.hypot(si)).max(1.0e-9).log10();
                        if drawn > -60.0 {
                            worst = worst.max((heard - drawn).abs());
                            assert!((heard - drawn).abs() < 0.01, "{kind:?} at {rate} Hz, {freq} Hz Q {q} {gain} dB, measured at {hz} Hz: {heard:.4} against {drawn:.4}");
                        }
                    }
                }
            }
        }
        println!("PROBE case=section_response worst_db={worst:.5}");
    }

    /// `cargo test --release --lib cascade_cost -- --ignored --nocapture`: the six bands on a
    /// stereo second, here and through the SDK's four-lane biquad bank, in nanoseconds per frame.
    #[test]
    #[ignore = "a benchmark"]
    fn cascade_cost() {
        use openplugin::dsp::simd::BiquadBank4;
        /// A stereo block processed in place.
        type Stereo<'a> = Box<dyn FnMut(&mut [f32], &mut [f32]) + 'a>;
        let values: [(FilterType, f32, f32, f32); BANDS] = [
            (FilterType::HighPass, 50.0, 0.9, 0.0),
            (FilterType::Peaking, 92.0, 0.98, 4.0),
            (FilterType::Peaking, 500.0, 0.48, 7.9),
            (FilterType::Peaking, 3339.0, 0.8, 2.8),
            (FilterType::LowShelf, 7885.0, 0.8, -3.0),
            (FilterType::HighShelf, 10992.0, 0.9, 5.0),
        ];
        let sections: [Section; BANDS] = std::array::from_fn(|i| Section::design(values[i].0, 48000.0, values[i].1, values[i].2, values[i].3));
        let coeffs: Vec<[f32; 5]> = values.iter().map(|v| {
            let s = bilinear_stage(v.0, 48000.0, v.1, v.2, v.3);
            [s.b0 as f32, s.b1 as f32, s.b2 as f32, s.a1 as f32, s.a2 as f32]
        }).collect();
        let noise: Vec<f32> = (0..512u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 8) as f32 / 8_388_608.0 - 1.0).collect();
        const BLOCKS: usize = 20_000;
        let time = |mut run: Stereo<'_>| {
            let mut best = f64::MAX;
            for _ in 0..5 {
                let (mut l, mut r) = (noise.clone(), noise.clone());
                let started = std::time::Instant::now();
                for _ in 0..BLOCKS {
                    l.copy_from_slice(&noise);
                    r.copy_from_slice(&noise);
                    run(&mut l, &mut r);
                    std::hint::black_box((&l, &r));
                }
                best = best.min(started.elapsed().as_secs_f64() * 1.0e9 / (BLOCKS * 512) as f64);
            }
            best
        };
        let mut pair = Pair::SILENT;
        let here = time(Box::new(|l, r| pair.run(&sections, &[true; BANDS], l, r)));
        let mut bank = BiquadBank4::new(&coeffs);
        let (mut c, mut d) = (vec![0.0f32; 512], vec![0.0f32; 512]);
        let sdk = time(Box::new(|l, r| bank.process([l, r, &mut c, &mut d])));
        let mut first = BiquadBank4::new(&coeffs[..3]);
        let mut second = BiquadBank4::new(&coeffs[3..]);
        let (mut e, mut g) = (vec![0.0f32; 512], vec![0.0f32; 512]);
        let split = time(Box::new(|l, r| {
            first.process([l, r, &mut e, &mut g]);
            let (mut x, mut y) = ([0.0f32; 512], [0.0f32; 512]);
            second.process([l, r, &mut x, &mut y]);
        }));
        let mut one_band = [false; BANDS];
        one_band[2] = true;
        let mut single = Pair::SILENT;
        let one = time(Box::new(|l, r| single.run(&sections, &one_band, l, r)));
        let check = time(Box::new(|l, r| {
            let bad = l.iter().chain(r.iter()).fold(0u32, |bad, sample| bad | u32::from(!sample.is_finite()));
            std::hint::black_box(bad);
        }));
        let nothing = time(Box::new(|_, _| {}));
        // The FIR modes: the convolver in use against the SDK's partitioned one, 1024 taps, stereo.
        use openplugin::dsp::{BlockConvolver, ConvolverConfig, Layout};
        let impulse: Vec<f32> = (0..FIR_LEN).map(|n| if n == 512 { 1.0 } else { 0.001 * ((n * 7919) % 97) as f32 / 97.0 }).collect();
        for block in [64usize, 512] {
            let time_fir = |mut run: Stereo<'_>| {
                let mut best = f64::MAX;
                for _ in 0..5 {
                    let (mut l, mut r) = (noise[..block].to_vec(), noise[..block].to_vec());
                    let started = std::time::Instant::now();
                    let blocks = 2_000 * 512 / block;
                    for _ in 0..blocks {
                        l.copy_from_slice(&noise[..block]);
                        r.copy_from_slice(&noise[..block]);
                        run(&mut l, &mut r);
                        std::hint::black_box((&l, &r));
                    }
                    best = best.min(started.elapsed().as_secs_f64() * 1.0e9 / (blocks * block) as f64);
                }
                best
            };
            let mut overlap_save = BlockConvolver::new(2);
            overlap_save.set_kernel(&impulse);
            let now = time_fir(Box::new(|l, r| {
                overlap_save.process(0, l);
                overlap_save.process(1, r);
            }));
            let mut line = format!("FIR block={block} ns_per_frame block_convolver={now:.1}");
            for stages in [&[64usize, 512][..], &[32, 256], &[128], &[64], &[32], &[128, 512], &[16, 128, 512]] {
                let config = ConvolverConfig::new(Layout::Stereo, FIR_LEN).with_stages(stages).unwrap();
                let mut long = config.build().unwrap();
                let ir = config.build_ir(&[&impulse, &impulse]).unwrap();
                let cost = time_fir(Box::new(|l, r| long.process_stereo(&ir, l, r)));
                line += &format!(" partitioned{stages:?}={cost:.1}");
            }
            println!("{line}");
        }
        println!("CASCADE ns_per_frame sections_f64={here:.2} one_section={one:.2} finite_check={check:.2} copy_only={nothing:.2} sdk_bank_six={sdk:.2} sdk_bank_three_and_three={split:.2}");
    }
}
