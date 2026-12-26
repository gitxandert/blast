//! A standalone clock in beats, for running without Descant. Its verbs are
//! Descant's: start, stop (which rewinds), pause, resume, and tempo changes
//! that keep the place in the bar. Times are passed in, so it's testable
//! without sleeping.

use std::time::{Duration, Instant};

/// A clock counting beats at a tempo. A new clock is stopped at beat 0.
#[derive(Clone, Debug, PartialEq)]
pub struct Clock {
    bpm: f64,
    // the beat at `since`, or the beat it holds while not running
    beats: f64,
    // when it last started or resumed, while running
    since: Option<Instant>,
}

/// The slowest and fastest tempos a clock takes.
pub const BPM_RANGE: (f64, f64) = (1.0, 999.0);

impl Clock {
    /// A stopped clock at `bpm` (clamped to [`BPM_RANGE`]).
    pub fn new(bpm: f64) -> Self {
        Self {
            bpm: clamp_bpm(bpm),
            beats: 0.0,
            since: None,
        }
    }

    /// The tempo.
    pub fn bpm(&self) -> f64 {
        self.bpm
    }

    /// Whether it's counting.
    pub fn running(&self) -> bool {
        self.since.is_some()
    }

    /// The beat at `now`.
    pub fn beats_at(&self, now: Instant) -> f64 {
        match self.since {
            Some(since) => {
                self.beats + now.saturating_duration_since(since).as_secs_f64() * self.bpm / 60.0
            }
            None => self.beats,
        }
    }

    /// Counts from beat 0.
    pub fn start(&mut self, now: Instant) {
        self.beats = 0.0;
        self.since = Some(now);
    }

    /// Stops and rewinds to beat 0.
    pub fn stop(&mut self) {
        self.beats = 0.0;
        self.since = None;
    }

    /// Holds the current beat.
    pub fn pause(&mut self, now: Instant) {
        self.beats = self.beats_at(now);
        self.since = None;
    }

    /// Counts on from the held beat; does nothing while running.
    pub fn resume(&mut self, now: Instant) {
        if self.since.is_none() {
            self.since = Some(now);
        }
    }

    /// Changes the tempo from `now` on, without a jump in the beat.
    pub fn set_bpm(&mut self, bpm: f64, now: Instant) {
        self.rebase(now);
        self.bpm = clamp_bpm(bpm);
    }

    /// Moves the beat by `beats` (negative moves back), to line up with
    /// music by ear.
    pub fn nudge(&mut self, beats: f64, now: Instant) {
        self.rebase(now);
        self.beats += beats;
    }

    // folds the time since `since` into `beats`
    fn rebase(&mut self, now: Instant) {
        if self.since.is_some() {
            self.beats = self.beats_at(now);
            self.since = Some(now);
        }
    }
}

fn clamp_bpm(bpm: f64) -> f64 {
    if bpm.is_nan() {
        return 120.0;
    }
    bpm.clamp(BPM_RANGE.0, BPM_RANGE.1)
}

/// Tap tempo: the mean interval of recent taps.
#[derive(Clone, Debug, Default)]
pub struct Taps {
    taps: Vec<Instant>,
}

// a longer gap starts a new run of taps
const TAP_GAP: Duration = Duration::from_secs(2);
// the taps a tempo is averaged over
const TAP_WINDOW: usize = 8;

impl Taps {
    /// Records a tap. From the second tap of a run on, returns its tempo.
    pub fn tap(&mut self, now: Instant) -> Option<f64> {
        if self
            .taps
            .last()
            .is_some_and(|&last| now.saturating_duration_since(last) > TAP_GAP)
        {
            self.taps.clear();
        }
        if self.taps.len() == TAP_WINDOW {
            self.taps.remove(0);
        }
        self.taps.push(now);
        let (&first, &last) = (self.taps.first()?, self.taps.last()?);
        let intervals = (self.taps.len() - 1) as f64;
        let mean = last.saturating_duration_since(first).as_secs_f64() / intervals;
        (mean > 0.0).then(|| 60.0 / mean)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(s: f64) -> Duration {
        Duration::from_secs_f64(s)
    }

    #[test]
    fn counts_beats_while_running() {
        let t0 = Instant::now();
        let mut clock = Clock::new(120.0);
        assert_eq!(clock.beats_at(t0 + secs(5.0)), 0.0);
        clock.start(t0);
        assert_eq!(clock.beats_at(t0 + secs(1.5)), 3.0);
    }

    #[test]
    fn pause_holds_and_resume_continues() {
        let t0 = Instant::now();
        let mut clock = Clock::new(60.0);
        clock.start(t0);
        clock.pause(t0 + secs(2.0));
        assert!(!clock.running());
        assert_eq!(clock.beats_at(t0 + secs(10.0)), 2.0);
        clock.resume(t0 + secs(10.0));
        clock.resume(t0 + secs(11.0));
        assert_eq!(clock.beats_at(t0 + secs(12.0)), 4.0);
    }

    #[test]
    fn stop_rewinds() {
        let t0 = Instant::now();
        let mut clock = Clock::new(60.0);
        clock.start(t0);
        clock.stop();
        assert_eq!(clock.beats_at(t0 + secs(3.0)), 0.0);
        clock.resume(t0 + secs(3.0));
        assert_eq!(clock.beats_at(t0 + secs(4.0)), 1.0);
    }

    #[test]
    fn tempo_changes_keep_the_beat() {
        let t0 = Instant::now();
        let mut clock = Clock::new(60.0);
        clock.start(t0);
        clock.set_bpm(120.0, t0 + secs(4.0));
        assert_eq!(clock.beats_at(t0 + secs(4.0)), 4.0);
        assert_eq!(clock.beats_at(t0 + secs(5.0)), 6.0);
        // stopped: the tempo changes, the beat doesn't move
        clock.pause(t0 + secs(5.0));
        clock.set_bpm(30.0, t0 + secs(9.0));
        assert_eq!(clock.beats_at(t0 + secs(9.0)), 6.0);
        assert_eq!(clock.bpm(), 30.0);
    }

    #[test]
    fn tempos_are_clamped() {
        assert_eq!(Clock::new(0.0).bpm(), BPM_RANGE.0);
        assert_eq!(Clock::new(5000.0).bpm(), BPM_RANGE.1);
        assert_eq!(Clock::new(f64::NAN).bpm(), 120.0);
    }

    #[test]
    fn nudge_moves_the_beat() {
        let t0 = Instant::now();
        let mut clock = Clock::new(60.0);
        clock.start(t0);
        clock.nudge(-0.25, t0 + secs(2.0));
        assert_eq!(clock.beats_at(t0 + secs(3.0)), 2.75);
    }

    #[test]
    fn taps_average_their_intervals() {
        let t0 = Instant::now();
        let mut taps = Taps::default();
        assert_eq!(taps.tap(t0), None);
        assert_eq!(taps.tap(t0 + secs(0.5)), Some(120.0));
        assert_eq!(taps.tap(t0 + secs(1.1)), Some(60.0 / 0.55));
        // a long gap starts over
        assert_eq!(taps.tap(t0 + secs(10.0)), None);
        assert_eq!(taps.tap(t0 + secs(11.0)), Some(60.0));
    }

    #[test]
    fn taps_keep_a_window() {
        let t0 = Instant::now();
        let mut taps = Taps::default();
        // slow taps, then fast ones crowd them out
        for i in 0..4 {
            taps.tap(t0 + secs(i as f64));
        }
        let mut bpm = None;
        for i in 1..=TAP_WINDOW {
            bpm = taps.tap(t0 + secs(3.0 + i as f64 * 0.25));
        }
        assert_eq!(bpm, Some(240.0));
    }
}
