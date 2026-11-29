// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Marcos Quirino Deida
//! The impulses of the FIR modes, built off the audio thread.
//!
//! Linear phase and Analog ZL play a 1024-tap impulse. Building one takes transforms and
//! memory, so the audio thread never does it. It writes the values it wants an impulse for
//! into a [`Request`] (atomic stores only), and one background thread, shared by every FreEQ
//! in the process, builds the impulse and hands it over through a bounded queue. The audio
//! thread takes it at the start of a block, and gives the old one back through a second queue
//! to be freed on the builder's thread.
//!
//! Only `prepare` and a render the host has called offline wait for the builder. In realtime
//! the impulse in use keeps playing until the new one is there, a few milliseconds later.
//!
//! An impulse comes in the two forms the engine plays: the SDK's overlap-save convolver, which
//! is the lighter one for large blocks, and the spectra for its partitioned convolver, which
//! costs the same at any block size.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{JoinHandle, Thread};
use std::time::Duration;

use openplugin::core::spsc::{self, Consumer, Producer};
use openplugin::dsp::{BlockConvolver, ConvolutionIr, ConvolverConfig, Layout};

use crate::dsp::{fir_impulse, FIR_LEN};
use crate::params::PARAM_COUNT;

/// The partitioned form: a direct head of 64 taps, then partitions of 64. Measured the lightest
/// of seven layouts for 1024 taps.
const PARTITION: usize = 64;

/// How often the builder looks for work: for a second after it built something, and otherwise.
const BUSY: Duration = Duration::from_millis(3);
const IDLE: Duration = Duration::from_millis(30);
const BUSY_LOOKS: u32 = 333;

/// The layout of the partitioned convolver: one channel, 1024 taps.
pub fn partitioned() -> ConvolverConfig {
    ConvolverConfig::uniform(Layout::Mono, PARTITION, FIR_LEN).unwrap_or_else(|_| ConvolverConfig::new(Layout::Mono, FIR_LEN))
}

/// One impulse, ready to play.
pub struct Impulse {
    /// The request it answers.
    pub serial: u64,
    /// For large blocks. It carries its own input history, so the engine primes it before use.
    pub overlap: BlockConvolver,
    /// For small blocks. No state: the engine's partitioned convolvers keep the history.
    pub spectra: ConvolutionIr,
}

impl Impulse {
    /// Builds the impulse of `values` at `rate` for `channels` channels. Allocates and plans
    /// transforms: for the builder's thread, or the main thread.
    pub fn build(values: &[f32; PARAM_COUNT], rate: f32, channels: usize, serial: u64, reuse: Option<BlockConvolver>) -> Option<Self> {
        let fir = fir_impulse(values, rate);
        let channels = channels.max(1);
        let mut overlap = reuse.filter(|old| old.channels() == channels).unwrap_or_else(|| BlockConvolver::new(channels));
        overlap.reset();
        overlap.set_kernel(&fir);
        let spectra = partitioned().build_ir(&[&fir]).ok()?;
        Some(Self { serial, overlap, spectra })
    }
}

/// What the audio thread wants an impulse for. Written with a sequence lock: the serial is odd
/// while the values are being written, and a reader that sees it change reads again later.
/// Every access is `SeqCst`: with one order over all of them, a read between two equal even
/// serials cannot contain a value of a later write.
struct Request {
    serial: AtomicU64,
    values: [AtomicU32; PARAM_COUNT],
    rate: AtomicU32,
    channels: AtomicU32,
}

impl Request {
    fn read(&self) -> Option<(u64, [f32; PARAM_COUNT], f32, usize)> {
        let before = self.serial.load(Ordering::SeqCst);
        if before % 2 == 1 {
            return None;
        }
        let values = std::array::from_fn(|index| f32::from_bits(self.values[index].load(Ordering::SeqCst)));
        let rate = f32::from_bits(self.rate.load(Ordering::SeqCst));
        let channels = self.channels.load(Ordering::SeqCst) as usize;
        (self.serial.load(Ordering::SeqCst) == before).then_some((before, values, rate, channels))
    }
}

/// The builder's end of one FreEQ.
struct Job {
    id: u64,
    request: Arc<Request>,
    ready: Producer<Box<Impulse>>,
    retired: Consumer<Box<Impulse>>,
    /// The serial of the last impulse built.
    built: u64,
    /// An impulse the queue had no room for yet.
    waiting: Option<Box<Impulse>>,
    /// The convolver of a retired impulse, to give the next one.
    spare: Option<BlockConvolver>,
}

impl Job {
    /// Frees what came back, hands over what waits, and builds if a newer request is there.
    /// Returns whether it built.
    fn work(&mut self) -> bool {
        while let Some(old) = self.retired.pop() {
            self.spare = Some(old.overlap);
        }
        if let Some(impulse) = self.waiting.take() {
            if let Err(back) = self.ready.push(impulse) {
                self.waiting = Some(back);
                return false;
            }
        }
        let Some((serial, values, rate, channels)) = self.request.read() else { return false };
        if serial == self.built {
            return false;
        }
        self.built = serial;
        if let Some(impulse) = Impulse::build(&values, rate, channels, serial, self.spare.take()) {
            if let Err(back) = self.ready.push(Box::new(impulse)) {
                self.waiting = Some(back);
            }
        }
        true
    }
}

/// Every FreEQ in the process and the one thread that builds for them. The thread runs only
/// while there is a FreEQ: the last one to go stops and joins it, so no thread of this library
/// is left when a host unloads it.
struct Hub {
    jobs: Vec<Job>,
    next_id: u64,
    /// The running thread and the flag that stops it.
    thread: Option<(JoinHandle<()>, Arc<AtomicBool>)>,
}

static HUB: Mutex<Hub> = Mutex::new(Hub { jobs: Vec::new(), next_id: 1, thread: None });

fn hub() -> MutexGuard<'static, Hub> {
    HUB.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn run(stop: Arc<AtomicBool>) {
    let mut quiet = BUSY_LOOKS;
    while !stop.load(Ordering::Acquire) {
        let mut built = false;
        for job in hub().jobs.iter_mut() {
            built |= job.work();
        }
        if built {
            // Look again at once: a value being dragged asks again while this one was built.
            quiet = 0;
            continue;
        }
        quiet = quiet.saturating_add(1);
        std::thread::park_timeout(if quiet < BUSY_LOOKS { BUSY } else { IDLE });
    }
}

/// The audio thread's end: asks for impulses and takes them. Made and dropped on the main thread.
pub struct Client {
    id: u64,
    request: Arc<Request>,
    ready: Consumer<Box<Impulse>>,
    retired: Producer<Box<Impulse>>,
    /// An old impulse the return queue had no room for.
    stalled: Option<Box<Impulse>>,
    builder: Thread,
    /// The serial of the newest request.
    asked: u64,
}

impl Client {
    pub fn new() -> Self {
        let request = Arc::new(Request {
            serial: AtomicU64::new(0),
            values: std::array::from_fn(|_| AtomicU32::new(0)),
            rate: AtomicU32::new(48000.0f32.to_bits()),
            channels: AtomicU32::new(1),
        });
        let (ready_tx, ready) = spsc::channel(2);
        let (retired, retired_rx) = spsc::channel(8);
        let mut hub = hub();
        let id = hub.next_id;
        hub.next_id += 1;
        hub.jobs.push(Job { id, request: request.clone(), ready: ready_tx, retired: retired_rx, built: 0, waiting: None, spare: None });
        if hub.thread.is_none() {
            let stop = Arc::new(AtomicBool::new(false));
            let flag = stop.clone();
            hub.thread = std::thread::Builder::new().name("freeq-impulse".into()).spawn(move || run(flag)).ok().map(|handle| (handle, stop));
        }
        // With no thread nothing is ever built, and the FIR modes play the minimum-phase bands.
        let builder = hub.thread.as_ref().map_or_else(std::thread::current, |(handle, _)| handle.thread().clone());
        Self { id, request, ready, retired, stalled: None, builder, asked: 0 }
    }

    /// Asks for the impulse of `values`. Atomic stores only: for the audio thread.
    pub fn ask(&mut self, values: &[f32; PARAM_COUNT], rate: f32, channels: usize) {
        self.request.serial.store(self.asked + 1, Ordering::SeqCst);
        for (slot, value) in self.request.values.iter().zip(values) {
            slot.store(value.to_bits(), Ordering::SeqCst);
        }
        self.request.rate.store(rate.to_bits(), Ordering::SeqCst);
        self.request.channels.store(channels as u32, Ordering::SeqCst);
        self.asked += 2;
        self.request.serial.store(self.asked, Ordering::SeqCst);
    }

    /// The serial of the newest request. An impulse answers it when it has the same serial.
    pub fn asked(&self) -> u64 {
        self.asked
    }

    /// The next finished impulse, if one is ready and the last old one has gone back. Does not
    /// lock, allocate or free.
    pub fn take(&mut self) -> Option<Box<Impulse>> {
        if let Some(old) = self.stalled.take() {
            if let Err(old) = self.retired.push(old) {
                self.stalled = Some(old);
                return None;
            }
        }
        self.ready.pop()
    }

    /// Gives an impulse back to be freed on the builder's thread. Call once per [`Self::take`].
    pub fn retire(&mut self, old: Box<Impulse>) {
        if let Err(old) = self.retired.push(old) {
            self.stalled = Some(old);
        }
    }

    /// Wakes the builder now. A system call: for the main thread or an offline render, never
    /// for realtime playback.
    pub fn hurry(&self) {
        self.builder.unpark();
    }
}

impl Default for Client {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let finished = {
            let mut hub = hub();
            hub.jobs.retain(|job| job.id != self.id);
            if hub.jobs.is_empty() { hub.thread.take() } else { None }
        };
        // Joined outside the lock: the thread takes it once more before it sees the flag.
        if let Some((thread, stop)) = finished {
            stop.store(true, Ordering::Release);
            thread.thread().unpark();
            let _ = thread.join();
        }
    }
}
