//! Where the clocks are, for those who draw (VIS): the audio callback writes
//! every clock's position once a block, any thread reads it.
//!
//! Atomics only, set aside when the engine is made. The one writer makes
//! `version` odd while it writes; a reader that sees it odd, or changed when it
//! is done, reads again, so it never has half of two blocks.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering, fence};
use std::time::{Duration, Instant};

use crate::audio_processing::blast_time::blast_time::TempoState;
use crate::audio_processing::commands::TempoId;

// how far past its last word a clock is taken to go on, should the audio
// thread fall silent
const SILENCE: f64 = 1.0;

// a reader gives up (until its next frame) after so many tries
const TRIES: u32 = 100;

/// Where a clock is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Beat {
    /// Another one when the clock was started or stopped meanwhile.
    pub epoch: u32,
    /// The beat that is heard now.
    pub heard: f64,
    /// The beat the engine is at: at least that of any line that has run.
    pub ahead: f64,
}

#[derive(Default)]
struct Slot {
    // 0: no clock
    epoch: AtomicU32,
    // f64 bits: the position where the block ends, in beats
    beats: AtomicU64,
    // f64 bits: beats per second, 0 while it doesn't run
    rate: AtomicU64,
}

/// Every clock's position.
pub struct ClockFeed {
    version: AtomicU32,
    // when the block was begun, in ns since `zero`
    started: AtomicU64,
    // its length in ns
    block: AtomicU64,
    zero: Instant,
    slots: Box<[Slot]>,
}

impl ClockFeed {
    pub(super) fn new(clocks: usize) -> ClockFeed {
        ClockFeed {
            version: AtomicU32::new(0),
            started: AtomicU64::new(0),
            block: AtomicU64::new(0),
            zero: Instant::now(),
            slots: (0..clocks).map(|_| Slot::default()).collect(),
        }
    }

    /// Writes a block: `clocks` has every clock there is, in the order of
    /// their slots. The audio thread's end; nothing else may call it.
    pub(super) fn write<'a>(
        &self,
        started: Instant,
        block: Duration,
        sample_rate: f64,
        clocks: impl Iterator<Item = (usize, &'a TempoState)>,
    ) {
        let version = self.version.load(Ordering::Relaxed);
        self.version
            .store(version.wrapping_add(1), Ordering::Relaxed);
        fence(Ordering::Release);
        self.started
            .store(nanos(started.duration_since(self.zero)), Ordering::Relaxed);
        self.block.store(nanos(block), Ordering::Relaxed);
        let mut free = 0;
        for (at, clock) in clocks {
            self.clear(free..at);
            free = at + 1;
            let Some(slot) = self.slots.get(at) else {
                break;
            };
            let rate = if clock.active {
                sample_rate / f64::from(clock.interval)
            } else {
                0.0
            };
            slot.epoch.store(clock.epoch, Ordering::Relaxed);
            slot.beats.store(clock.steps().to_bits(), Ordering::Relaxed);
            slot.rate.store(rate.to_bits(), Ordering::Relaxed);
        }
        self.clear(free..self.slots.len());
        self.version
            .store(version.wrapping_add(2), Ordering::Release);
    }

    fn clear(&self, slots: std::ops::Range<usize>) {
        for slot in self.slots.get(slots).unwrap_or_default() {
            slot.epoch.store(0, Ordering::Relaxed);
        }
    }

    /// Where clock `t` is at `now`, if the output is heard `latency` after its
    /// callback. `None` for a clock the audio thread hasn't told of, and in the
    /// rare case that it was writing at every try: then the next frame will do.
    pub fn read(&self, t: TempoId, now: Instant, latency: Duration) -> Option<Beat> {
        let slot = self.slots.get(t.index())?;
        for _ in 0..TRIES {
            let version = self.version.load(Ordering::Acquire);
            let started = self.started.load(Ordering::Relaxed);
            let block = self.block.load(Ordering::Relaxed);
            let epoch = slot.epoch.load(Ordering::Relaxed);
            let beats = f64::from_bits(slot.beats.load(Ordering::Relaxed));
            let rate = f64::from_bits(slot.rate.load(Ordering::Relaxed));
            fence(Ordering::Acquire);
            if version % 2 == 1 || self.version.load(Ordering::Relaxed) != version {
                std::thread::yield_now();
                continue;
            }
            if epoch == 0 {
                return None;
            }
            let block = Duration::from_nanos(block).as_secs_f64();
            let started = self.zero + Duration::from_nanos(started);
            let since = (now.saturating_duration_since(started).as_secs_f64()).min(block + SILENCE);
            return Some(Beat {
                epoch,
                heard: beats + rate * (since - block - latency.as_secs_f64()),
                ahead: beats + rate * since,
            });
        }
        None
    }
}

fn nanos(d: Duration) -> u64 {
    u64::try_from(d.as_nanos()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests;
