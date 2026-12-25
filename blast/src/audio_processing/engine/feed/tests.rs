//! VISb's tests of the beats the audio thread tells: `publish` after each
//! block of a real `Conductor` at 48 kHz, with made-up times, against its own
//! positions.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::{Beat, ClockFeed};
use crate::audio_processing::blast_time::sample_rate;
use crate::audio_processing::commands::{CmdProcessor, TempoId};
use crate::audio_processing::engine::Conductor;
use crate::audio_processing::test_util::{ctx, render, run, setup};

const BLOCK: usize = 480;
/// 10 ms.
const BLOCK_TIME: Duration = Duration::from_millis(10);
const ZERO: Duration = Duration::ZERO;

struct Rig {
    cp: CmdProcessor,
    c: Conductor,
    feed: Arc<ClockFeed>,
    /// When the last block's callback began.
    started: Instant,
}

impl Rig {
    /// Clock `c` at 120b (2 beats a second), started.
    fn new() -> Rig {
        sample_rate::set(48000);
        let (mut cp, mut c) = setup(1, Vec::new());
        c.apply(cp.boot());
        let feed = c.feed();
        let mut r = Rig {
            cp,
            c,
            feed,
            started: Instant::now(),
        };
        r.say("clock c 120b");
        r.say("start c");
        r
    }

    fn say(&mut self, line: &str) {
        run(&mut self.cp, &mut self.c, line);
    }

    /// `n` callbacks, one block after another.
    fn blocks(&mut self, n: usize) {
        for _ in 0..n {
            self.started += BLOCK_TIME;
            render(&mut self.c, 1, BLOCK);
            self.c.publish(self.started, BLOCK);
        }
    }

    fn id(&self, name: &str) -> TempoId {
        ctx(&self.cp, name)
    }

    /// The engine's position: where the last block ends.
    fn position(&self, name: &str) -> f64 {
        let tempo = self.c.tempos.get(self.id(name).index()).unwrap();
        tempo.state.steps()
    }

    /// `after` the last callback began, with this latency.
    fn read(&self, name: &str, after: Duration, latency: Duration) -> Beat {
        self.feed
            .read(self.id(name), self.started + after, latency)
            .unwrap_or_else(|| panic!("no clock '{name}'"))
    }
}

#[track_caller]
fn near(got: f64, want: f64) {
    assert!((got - want).abs() < 1e-5, "{got}, not {want}");
}

const fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

#[test]
fn feed_beats_follow_the_formula() {
    let mut r = Rig::new();
    r.blocks(150);
    // 1.5 s at 2 beats a second
    near(r.position("c"), 3.0);
    for (after, latency) in [
        (0, 0),
        (3, 0),
        (10, 0),
        (10, 30),
        (25, 30),
        (400, 250),
        (1010, 7),
    ] {
        let beat = r.read("c", ms(after), ms(latency));
        let (after, latency) = (after as f64 / 1000.0, latency as f64 / 1000.0);
        near(beat.ahead, 3.0 + 2.0 * after);
        near(beat.heard, 3.0 + 2.0 * (after - 0.01 - latency));
    }
    // a block played as it is made: at its end the end is heard
    near(r.read("c", BLOCK_TIME, ZERO).heard, 3.0);
}

#[test]
fn feed_counts_the_frames_of_the_block() {
    let mut r = Rig::new();
    r.blocks(50);
    for frames in [64, 1000, 4800] {
        r.started += ms(100);
        render(&mut r.c, 1, frames);
        r.c.publish(r.started, frames);
        let p = r.position("c");
        let beat = r.read("c", ms(100), ms(20));
        let block = frames as f64 / 48000.0;
        near(beat.ahead, p + 2.0 * 0.1);
        near(beat.heard, p + 2.0 * (0.1 - block - 0.02));
        // the most is the block and a second
        let most = r.read("c", ms(5000), ZERO);
        near(most.ahead, p + 2.0 * (block + 1.0));
        near(most.heard, p + 2.0);
    }
}

#[test]
fn feed_stops_a_second_after_the_last_block() {
    let mut r = Rig::new();
    r.blocks(150);
    let last = r.read("c", ms(1010), ms(50));
    near(last.ahead, 3.0 + 2.0 * 1.01);
    near(last.heard, 3.0 + 2.0 * 0.95);
    for after in [1011, 2000, 1_000_000] {
        let beat = r.read("c", ms(after), ms(50));
        near(beat.ahead, last.ahead);
        near(beat.heard, last.heard);
    }
    // and goes on with the next one
    r.started += ms(5000);
    r.blocks(1);
    near(r.read("c", ZERO, ZERO).ahead, 3.02);
}

// a reader can have looked at its watch just before a new block came
#[test]
fn feed_takes_a_time_before_the_block() {
    let mut r = Rig::new();
    r.blocks(150);
    let before = r.started - ms(3);
    let beat = r.feed.read(r.id("c"), before, ZERO).unwrap();
    assert!((2.9..=3.00001).contains(&beat.ahead), "{}", beat.ahead);
    assert!((2.9..=3.00001).contains(&beat.heard), "{}", beat.heard);
}

#[test]
fn feed_a_paused_clock_stands() {
    let mut r = Rig::new();
    r.blocks(150);
    let epoch = r.read("c", ZERO, ZERO).epoch;
    r.say("pause c");
    for _ in 0..3 {
        r.blocks(20);
        for after in [0, 7, 500, 9000] {
            let beat = r.read("c", ms(after), ms(40));
            near(beat.ahead, 3.0);
            near(beat.heard, 3.0);
            assert_eq!(beat.epoch, epoch);
        }
    }
    r.say("resume c");
    r.blocks(1);
    let beat = r.read("c", BLOCK_TIME, ZERO);
    near(beat.heard, 3.02);
    near(beat.ahead, 3.04);
    assert_eq!(beat.epoch, epoch, "it goes on, it doesn't start again");
}

#[test]
fn feed_a_stop_and_a_start_are_new_epochs_at_0() {
    let mut r = Rig::new();
    r.blocks(150);
    let running = r.read("c", ZERO, ZERO).epoch;
    r.say("stop c");
    r.blocks(1);
    let stopped = r.read("c", ms(500), ms(40));
    near(stopped.ahead, 0.0);
    near(stopped.heard, 0.0);
    assert_ne!(stopped.epoch, running);
    r.say("start c");
    r.blocks(10);
    let again = r.read("c", BLOCK_TIME, ZERO);
    near(again.heard, 0.2);
    assert!(again.epoch != stopped.epoch && again.epoch != running);
    // stopped and started between two blocks: new too
    r.say("stop c");
    r.say("start c");
    r.blocks(1);
    let once = r.read("c", BLOCK_TIME, ZERO);
    near(once.heard, 0.02);
    assert_ne!(once.epoch, again.epoch);
    // it stays while it runs
    r.blocks(50);
    assert_eq!(r.read("c", ZERO, ZERO).epoch, once.epoch);
}

#[test]
fn feed_a_new_tempo_goes_on_from_the_beat() {
    let mut r = Rig::new();
    r.blocks(150);
    let epoch = r.read("c", ZERO, ZERO).epoch;
    r.say("clock c 240b");
    r.blocks(1);
    let beat = r.read("c", BLOCK_TIME, ZERO);
    near(beat.heard, 3.04);
    near(beat.ahead, 3.08);
    near(r.read("c", ms(510), ZERO).heard, 5.04);
    assert_eq!(beat.epoch, epoch);
}

#[test]
fn feed_a_glide_moves_without_a_jump() {
    let mut r = Rig::new();
    r.blocks(100);
    r.say("clock c 360b over 2b");
    let mut last = r.read("c", BLOCK_TIME, ZERO).heard;
    let mut fastest: f64 = 0.0;
    for _ in 0..150 {
        r.blocks(1);
        let p = r.position("c");
        for part in 0..=10 {
            let beat = r.read("c", ms(part), ZERO);
            // on from what was heard, no faster than the clock gets
            let step = beat.heard - last;
            assert!((-0.0005..0.0075).contains(&step), "{step} at {last}");
            fastest = fastest.max(step);
            last = beat.heard;
        }
        near(last, p);
    }
    // it is at 360b by now: 6 beats a second
    assert!(fastest > 0.0055, "{fastest}");
    let rate = r.read("c", ms(510), ZERO).heard - r.read("c", BLOCK_TIME, ZERO).heard;
    near(rate / 0.5, 6.0);
}

#[test]
fn feed_each_clock_has_its_own_beat() {
    let mut r = Rig::new();
    for i in 0..20 {
        r.say(&format!("clock k{i} {}b", 60 + 6 * i));
        if i != 7 {
            r.say(&format!("start k{i}"));
        }
    }
    r.blocks(100);
    for i in 0..20 {
        let beat = r.read(&format!("k{i}"), BLOCK_TIME, ZERO);
        let rate = if i == 7 {
            0.0
        } else {
            1.0 + 0.1 * f64::from(i)
        };
        near(beat.heard, rate);
        near(beat.ahead, rate * 1.01);
    }
    near(r.read("c", BLOCK_TIME, ZERO).heard, 2.0);
}

#[test]
fn feed_a_clock_is_known_once_a_block_had_it() {
    let mut r = Rig::new();
    let read = |r: &Rig, id| r.feed.read(id, r.started, ZERO).is_some();
    let c = r.id("c");
    assert!(!read(&r, c));
    r.blocks(1);
    assert!(read(&r, c));
    r.say("clock d 60b");
    let d = r.id("d");
    assert!(!read(&r, d));
    r.blocks(1);
    assert!(read(&r, d) && read(&r, c));
    // removed: gone with the next block
    r.say("remove d");
    r.blocks(1);
    assert!(!read(&r, d) && read(&r, c));
    // far past every clock there is
    assert!(!read(&r, TempoId(100_000)));
}

#[test]
fn feed_a_clock_in_the_place_of_another_starts_anew() {
    let mut r = Rig::new();
    r.say("clock d 60b");
    r.say("start d");
    r.blocks(100);
    let (old, was) = (r.id("d"), r.read("d", BLOCK_TIME, ZERO));
    near(was.heard, 1.0);
    // with a block between, and without
    for between in [1, 0] {
        r.say("remove d");
        r.blocks(between);
        r.say("clock d 180b");
        r.say("start d");
        r.blocks(10);
        let new = r.read("d", BLOCK_TIME, ZERO);
        near(new.heard, 0.3);
        assert_ne!(new.epoch, was.epoch);
        if r.id("d") != old {
            assert!(r.feed.read(old, r.started, ZERO).is_none());
        }
    }
}

// The clock is set anew before each `publish`, so that every epoch has one
// position and one rate; a value put together from two of them fits none.
#[test]
fn feed_a_reader_never_sees_half_a_write() {
    let mut r = Rig::new();
    let id = r.id("c");
    r.blocks(1);
    let (started, feed) = (r.started, Arc::clone(&r.feed));
    // (so late that the time counted is the same for all: 1.01 s)
    let now = started + ms(5000);
    let done = Arc::new(AtomicBool::new(false));
    let over = Arc::clone(&done);
    let reader = std::thread::spawn(move || {
        let mut seen: Vec<(u32, f64, f64)> = Vec::new();
        loop {
            let last = over.load(Ordering::Acquire);
            // (`None` if the writer kept getting in its way: no value, then)
            let beat = (feed.read(id, now, ZERO)).map(|b| (b.epoch, b.heard, b.ahead));
            if let Some(beat) = beat
                && seen.last() != Some(&beat)
            {
                seen.push(beat);
            }
            if last {
                assert!(beat.is_some(), "nobody writes any more");
                return seen;
            }
        }
    });
    let epoch = |r: &Rig| r.c.tempos.get(id.index()).unwrap().state.epoch;
    let mut wrote = HashMap::from([(epoch(&r), (0.02, 2.0))]);
    for i in 0..3000 {
        r.say("stop c");
        let rate = if i % 2 == 0 { 2.0 } else { 16.0 };
        r.say(&format!("clock c {}b", rate * 60.0));
        r.say("start c");
        render(&mut r.c, 1, BLOCK);
        wrote.insert(epoch(&r), (rate / 100.0, rate));
        r.c.publish(started, BLOCK);
    }
    done.store(true, Ordering::Release);
    let seen = reader.join().expect("the reader");
    assert!(seen.len() > 1, "it saw nothing of the writing");
    // the feed's epoch may be a number of its own: then only the pairs count
    let own = seen.iter().any(|(e, ..)| !wrote.contains_key(e));
    for (epoch, heard, ahead) in seen {
        let fits = |&(p, rate): &(f64, f64)| {
            (heard - (p + rate)).abs() < 1e-5 && (ahead - (p + rate * 1.01)).abs() < 1e-5
        };
        let ok = if own {
            wrote.values().any(fits)
        } else {
            fits(&wrote[&epoch])
        };
        assert!(ok, "epoch {epoch}: {heard}, {ahead}");
    }
}
