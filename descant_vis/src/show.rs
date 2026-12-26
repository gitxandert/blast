//! A show: pictures in order, looping, changing `every` so long and morphing
//! `over` so long, on a period of `in` beats, the way Descant counts.

use std::{fmt, str::FromStr};

use crate::morph::{Moment, Morph};

/// A length the way Descant writes it: a bare number counts periods (`in`),
/// `b` counts beats.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Dur {
    Periods(f64),
    Beats(f64),
}

impl Dur {
    /// The length in beats, with a period of `period` beats.
    pub fn beats(self, period: f64) -> f64 {
        match self {
            Dur::Periods(n) => n * period,
            Dur::Beats(n) => n,
        }
    }

    /// The number, without its unit.
    pub fn amount(self) -> f64 {
        match self {
            Dur::Periods(n) | Dur::Beats(n) => n,
        }
    }

    /// The same unit with another number.
    pub fn with_amount(self, n: f64) -> Self {
        match self {
            Dur::Periods(_) => Dur::Periods(n),
            Dur::Beats(_) => Dur::Beats(n),
        }
    }
}

impl fmt::Display for Dur {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Dur::Periods(n) => write!(f, "{n}"),
            Dur::Beats(n) => write!(f, "{n}b"),
        }
    }
}

impl FromStr for Dur {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let (number, beats) = match s.strip_suffix('b') {
            Some(n) => (n, true),
            None => (s, false),
        };
        let n: f64 = number
            .parse()
            .map_err(|_| format!("'{s}' isn't a length (a number of periods, or beats as 2b)"))?;
        if !(n.is_finite() && n >= 0.0) {
            return Err(format!("'{s}' must be 0 or more"));
        }
        Ok(if beats {
            Dur::Beats(n)
        } else {
            Dur::Periods(n)
        })
    }
}

/// When pictures change and how long a change takes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Timing {
    /// Beats per period: Descant's `in`.
    pub period: f64,
    /// A change on each multiple of this, from beat 0.
    pub every: Dur,
    /// How long a change takes, capped at `every`; 0 is instant.
    pub over: Dur,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            period: 4.0,
            every: Dur::Periods(1.0),
            over: Dur::Beats(1.0),
        }
    }
}

impl Timing {
    /// `every` in beats.
    pub fn every_beats(&self) -> f64 {
        self.every.beats(self.period)
    }

    /// `over` in beats, capped at `every`.
    pub fn over_beats(&self) -> f64 {
        self.over.beats(self.period).min(self.every_beats())
    }

    /// `over` brought down to `every` if it's longer (in `every`'s unit).
    pub fn capped(mut self) -> Self {
        if self.over.beats(self.period) > self.every_beats() {
            self.over = self.every;
        }
        self
    }

    fn check(&self) -> Result<(), ShowErr> {
        if !(self.period.is_finite() && self.period > 0.0) {
            return Err(ShowErr::BadPeriod);
        }
        let every = self.every_beats();
        if !(every.is_finite() && every > 0.0) {
            return Err(ShowErr::BadEvery);
        }
        let over = self.over.beats(self.period);
        if !(over.is_finite() && over >= 0.0) {
            return Err(ShowErr::BadOver);
        }
        Ok(())
    }
}

/// What to draw at one beat.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Frame {
    Still {
        picture: usize,
    },
    Morph {
        from: usize,
        to: usize,
        morph: Morph,
        at: Moment,
    },
}

/// Why a show can't be built or retimed.
#[derive(Clone, Debug, PartialEq)]
pub enum ShowErr {
    NoPictures,
    BadPeriod,
    BadEvery,
    BadOver,
}

impl fmt::Display for ShowErr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoPictures => write!(f, "a show needs at least one picture"),
            Self::BadPeriod => write!(f, "'in' must be more than 0 beats"),
            Self::BadEvery => write!(f, "'every' must be more than 0"),
            Self::BadOver => write!(f, "'over' must be 0 or more"),
        }
    }
}

impl std::error::Error for ShowErr {}

/// Pictures `0..pictures` in order from beat 0, looping.
#[derive(Clone, Debug, PartialEq)]
pub struct Show {
    pictures: usize,
    timing: Timing,
    /// How every change looks.
    pub morph: Morph,
}

impl Show {
    /// A show of `pictures` pictures. `over` longer than `every` is capped.
    pub fn new(pictures: usize, timing: Timing, morph: Morph) -> Result<Self, ShowErr> {
        if pictures == 0 {
            return Err(ShowErr::NoPictures);
        }
        timing.check()?;
        Ok(Self {
            pictures,
            timing: timing.capped(),
            morph,
        })
    }

    /// The timing, `over` capped.
    pub fn timing(&self) -> Timing {
        self.timing
    }

    /// Retimes the show; on an error nothing changes.
    pub fn set_timing(&mut self, timing: Timing) -> Result<(), ShowErr> {
        timing.check()?;
        self.timing = timing.capped();
        Ok(())
    }

    /// What to draw at `beat`. Before the first change (and at a clock that
    /// hasn't started) the first picture stands still.
    pub fn at(&self, beat: f64) -> Frame {
        self.frame(&Count::start(0.0), beat)
    }

    /// What to draw at `beat`, counting pictures as `count` says. Before
    /// `count` begins, what it begins with.
    pub fn frame(&self, count: &Count, beat: f64) -> Frame {
        let n = self.pictures as u64;
        let picture = |image: u64| (image % n) as usize;
        let place = self.place(count, beat);
        match place.done {
            None => Frame::Still {
                picture: picture(place.image),
            },
            Some(t) => Frame::Morph {
                // (a change always leads to an image after the first)
                from: picture(place.image.saturating_sub(1)),
                to: picture(place.image),
                morph: self.morph,
                at: Moment {
                    t: t as f32,
                    seed: place.image,
                    beat: if beat.is_finite() {
                        beat.max(count.from)
                    } else {
                        count.from
                    },
                },
            },
        }
    }

    /// The count that goes on at `from` with what shows at `beat`. `from` may
    /// be a beat of another clock, and the count may go to another show.
    pub fn recount(&self, count: &Count, beat: f64, from: f64) -> Count {
        Count {
            from,
            ..self.place(count, beat)
        }
    }

    // where `count` is at `beat`
    fn place(&self, count: &Count, beat: f64) -> Count {
        let every = self.timing.every_beats();
        let over = self.timing.over_beats();
        let beat = if beat.is_finite() {
            beat.max(count.from)
        } else {
            count.from
        };
        // the first multiple of `every` that changes the picture: after a
        // start; at the earliest where the change that was going on ends
        let first = match count.done {
            None => (count.from / every + SLACK).floor() + 1.0,
            Some(t) => {
                let end = count.from + (1.0 - t) * over;
                if beat < end {
                    return Count {
                        done: Some(t + (beat - count.from) / over),
                        ..*count
                    };
                }
                (end / every - SLACK).ceil()
            }
        };
        let change = (beat / every).floor();
        if change < first {
            return Count {
                done: None,
                ..*count
            };
        }
        let into = beat - change * every;
        Count {
            image: (count.image)
                .saturating_add((change - first) as u64)
                .saturating_add(1),
            done: (into < over).then(|| into / over),
            from: count.from,
        }
    }
}

// rounding of a beat count, in changes
const SLACK: f64 = 1e-9;

/// How many pictures a show has gone through, and where it goes on from. The
/// changes come on the multiples of `every` whatever the count began at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Count {
    /// Pictures since the start: 0 is the first.
    image: u64,
    /// How far the change to `image` had come, if it isn't over.
    done: Option<f64>,
    from: f64,
}

impl Count {
    /// The first picture, from `beat` on.
    pub fn start(beat: f64) -> Self {
        Self {
            image: 0,
            done: None,
            from: beat,
        }
    }

    /// The beat it goes on from.
    pub fn from(&self) -> f64 {
        self.from
    }

    /// The same picture, going on at `beat`.
    pub fn moved(self, beat: f64) -> Self {
        Self { from: beat, ..self }
    }

    /// The picture that is nearer, standing still.
    pub fn settled(self) -> Self {
        let image = match self.done {
            Some(t) if t < 0.5 => self.image.saturating_sub(1),
            _ => self.image,
        };
        Self {
            image,
            done: None,
            ..self
        }
    }

    /// Which of `pictures` a count that doesn't change shows.
    pub fn picture(&self, pictures: usize) -> usize {
        (self.image % pictures.max(1) as u64) as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timing(period: f64, every: &str, over: &str) -> Timing {
        Timing {
            period,
            every: every.parse().expect("every"),
            over: over.parse().expect("over"),
        }
    }

    fn show(pictures: usize, timing: Timing) -> Show {
        Show::new(pictures, timing, Morph::default()).expect("show")
    }

    fn morph_t(frame: Frame) -> Option<(usize, usize, f32)> {
        match frame {
            Frame::Morph { from, to, at, .. } => Some((from, to, at.t)),
            Frame::Still { .. } => None,
        }
    }

    #[test]
    fn lengths_parse_like_descant() {
        assert_eq!("2".parse::<Dur>(), Ok(Dur::Periods(2.0)));
        assert_eq!("0.5b".parse::<Dur>(), Ok(Dur::Beats(0.5)));
        assert_eq!("0".parse::<Dur>(), Ok(Dur::Periods(0.0)));
        assert!("b".parse::<Dur>().is_err());
        assert!("-1b".parse::<Dur>().is_err());
        assert!("2s".parse::<Dur>().is_err());
        assert_eq!(Dur::Beats(1.5).to_string(), "1.5b");
        assert_eq!(Dur::Periods(2.0).to_string(), "2");
    }

    #[test]
    fn bare_lengths_count_periods() {
        let t = timing(8.0, "0.5", "1b");
        assert_eq!(t.every_beats(), 4.0);
        assert_eq!(t.over_beats(), 1.0);
    }

    #[test]
    fn changes_come_every_and_last_over() {
        // every 2 beats over half a beat
        let show = show(3, timing(4.0, "2b", "0.5b"));
        assert_eq!(show.at(1.9), Frame::Still { picture: 0 });
        assert_eq!(morph_t(show.at(2.0)), Some((0, 1, 0.0)));
        assert_eq!(morph_t(show.at(2.25)), Some((0, 1, 0.5)));
        assert_eq!(show.at(2.5), Frame::Still { picture: 1 });
        assert_eq!(morph_t(show.at(4.25)), Some((1, 2, 0.5)));
        // and loops
        assert_eq!(morph_t(show.at(6.25)), Some((2, 0, 0.5)));
        assert_eq!(show.at(7.0), Frame::Still { picture: 0 });
    }

    #[test]
    fn over_0_is_instant() {
        let show = show(2, timing(4.0, "1", "0"));
        assert_eq!(show.at(3.99), Frame::Still { picture: 0 });
        assert_eq!(show.at(4.0), Frame::Still { picture: 1 });
    }

    #[test]
    fn over_is_capped_at_every() {
        let mut show = show(2, timing(4.0, "1b", "3"));
        assert_eq!(show.timing().over, Dur::Beats(1.0));
        assert_eq!(morph_t(show.at(1.5)), Some((0, 1, 0.5)));
        show.set_timing(timing(4.0, "0.5", "1")).expect("retime");
        assert_eq!(show.timing().over, Dur::Periods(0.5));
    }

    #[test]
    fn the_first_picture_stands_until_the_first_change() {
        let show = show(2, Timing::default());
        for beat in [-3.0, 0.0, 0.5, 3.99, f64::NAN, f64::INFINITY] {
            assert_eq!(show.at(beat), Frame::Still { picture: 0 }, "beat {beat}");
        }
    }

    #[test]
    fn each_change_has_its_own_seed() {
        let show = show(2, Timing::default());
        let seed = |beat| match show.at(beat) {
            Frame::Morph { at, .. } => at.seed,
            Frame::Still { .. } => panic!("still at {beat}"),
        };
        assert_eq!((seed(4.5), seed(8.5), seed(12.5)), (1, 2, 3));
    }

    #[test]
    fn one_picture_morphs_into_itself() {
        assert_eq!(
            morph_t(show(1, Timing::default()).at(4.5)),
            Some((0, 0, 0.5))
        );
    }

    #[test]
    fn bad_shows_are_refused() {
        let morph = Morph::default();
        assert_eq!(
            Show::new(0, Timing::default(), morph),
            Err(ShowErr::NoPictures)
        );
        assert_eq!(
            Show::new(1, timing(0.0, "1", "1b"), morph),
            Err(ShowErr::BadPeriod)
        );
        assert_eq!(
            Show::new(1, timing(4.0, "0b", "0"), morph),
            Err(ShowErr::BadEvery)
        );
        let mut show = show(1, Timing::default());
        assert_eq!(
            show.set_timing(timing(4.0, "0", "0")),
            Err(ShowErr::BadEvery)
        );
        assert_eq!(show.timing(), Timing::default());
    }

    // ---- counting from a start (VISb) ----

    /// What the plan says a count shows, written out anew: image `idx` of the
    /// count is there or on its way (`t0` of the change to it is done), going
    /// on at `from`.
    #[derive(Clone, Copy, Debug)]
    struct Want {
        every: f64,
        over: f64,
        idx: u64,
        t0: Option<f64>,
        from: f64,
    }

    impl Want {
        /// The count's number of the image, and how far the change to it is.
        fn at(&self, beat: f64) -> (u64, Option<f64>) {
            let Some(end) = (self.t0).map(|t| self.from + (1.0 - t) * self.over) else {
                return self.after(beat, self.from);
            };
            if beat < self.from {
                (self.idx, self.t0)
            } else if beat < end {
                let t0 = self.t0.unwrap_or(0.0);
                (self.idx, Some(t0 + (beat - self.from) / self.over))
            } else {
                self.after(beat, end)
            }
        }

        // from the first multiple at or after `end`
        fn after(&self, beat: f64, end: f64) -> (u64, Option<f64>) {
            let next = (end / self.every).ceil() * self.every;
            if beat < next {
                return (self.idx, None);
            }
            let more = ((beat - next) / self.every).floor();
            let into = beat - next - more * self.every;
            let idx = self.idx + 1 + more as u64;
            (idx, (into < self.over).then(|| into / self.over))
        }

        /// Paused at `beat`, going on at `from`.
        fn again(&self, beat: f64, from: f64) -> Want {
            let (idx, t0) = self.at(beat);
            Want {
                idx,
                t0,
                from,
                ..*self
            }
        }

        fn check(&self, frame: Frame, beat: f64, pictures: usize) {
            let n = pictures as u64;
            let (idx, t) = self.at(beat);
            let to = (idx % n) as usize;
            let ok = match (frame, t) {
                (Frame::Still { picture }, None) => picture == to,
                (
                    Frame::Morph {
                        from, to: b, at, ..
                    },
                    Some(t),
                ) => {
                    b == to
                        && from == ((idx - 1) % n) as usize
                        && (f64::from(at.t) - t).abs() < 1e-5
                        && at.seed == idx
                }
                _ => false,
            };
            assert!(ok, "beat {beat}: {frame:?}, not {idx} {t:?} of {self:?}");
        }
    }

    /// Where a frame is on the round of pictures: 1.25 is a quarter of the way
    /// from picture 1 to the next.
    fn place(frame: Frame) -> f64 {
        match frame {
            Frame::Still { picture } => picture as f64,
            Frame::Morph { from, at, .. } => from as f64 + f64::from(at.t),
        }
    }

    /// How far `b` is ahead of `a` on the round, `-n/2..n/2`.
    fn ahead(a: Frame, b: Frame, pictures: usize) -> f64 {
        let n = pictures as f64;
        (place(b) - place(a) + n / 2.0).rem_euclid(n) - n / 2.0
    }

    /// Samples densely: a picture only goes on, as fast as a change does.
    fn smooth(frames: impl Fn(f64) -> Frame, from: f64, to: f64, over: f64, what: &str) {
        const N: usize = 5;
        let step = over / 64.0;
        let mut last = frames(from);
        for i in 1..=((to - from) / step) as usize {
            let beat = from + i as f64 * step;
            let frame = frames(beat);
            let d = ahead(last, frame, N);
            assert!(
                (-1e-4..=step / over + 1e-4).contains(&d),
                "{what}: {last:?} then {frame:?} at {beat}"
            );
            last = frame;
        }
    }

    const TIMINGS: [(f64, &str, &str); 6] = [
        (4.0, "2b", "1b"),
        (4.0, "1", "1b"),
        // a change all the time
        (4.0, "2b", "2b"),
        (3.0, "0.5", "0.25b"),
        (4.0, "0.5b", "0.125b"),
        (4.0, "3b", "0"),
    ];

    #[test]
    fn a_count_from_0_shows_what_at_shows() {
        for (period, every, over) in TIMINGS {
            for pictures in [1, 2, 3, 5] {
                let show = show(pictures, timing(period, every, over));
                let count = Count::start(0.0);
                for i in -16..400 {
                    let beat = f64::from(i) / 16.0;
                    assert_eq!(show.frame(&count, beat), show.at(beat), "{beat}");
                }
                for beat in [f64::NAN, f64::INFINITY] {
                    assert_eq!(show.frame(&count, beat), Frame::Still { picture: 0 });
                }
            }
        }
    }

    #[test]
    fn a_start_on_a_multiple_keeps_the_first_picture_for_a_whole_every() {
        let show = show(3, timing(4.0, "2b", "1b"));
        let count = Count::start(4.0);
        // (before it too: what is heard is behind)
        for beat in [3.0, 3.9, 4.0, 4.5, 5.0, 5.99] {
            assert_eq!(show.frame(&count, beat), Frame::Still { picture: 0 });
        }
        assert_eq!(morph_t(show.frame(&count, 6.0)), Some((0, 1, 0.0)));
        assert_eq!(morph_t(show.frame(&count, 6.5)), Some((0, 1, 0.5)));
        assert_eq!(show.frame(&count, 7.0), Frame::Still { picture: 1 });
        assert_eq!(morph_t(show.frame(&count, 8.5)), Some((1, 2, 0.5)));
        // and loops
        assert_eq!(morph_t(show.frame(&count, 10.5)), Some((2, 0, 0.5)));
        assert_eq!(show.frame(&count, 11.0), Frame::Still { picture: 0 });
    }

    #[test]
    fn a_start_next_to_a_multiple_changes_on_the_next_one() {
        let show = show(3, timing(4.0, "2b", "1b"));
        for (start, first) in [(3.999, 4.0), (4.001, 6.0), (0.001, 2.0), (5.0, 6.0)] {
            let count = Count::start(start);
            let before = show.frame(&count, first - 0.0005);
            assert_eq!(before, Frame::Still { picture: 0 }, "{start}");
            let at = |beat| morph_t(show.frame(&count, beat));
            assert_eq!(at(first), Some((0, 1, 0.0)), "{start}");
            assert_eq!(at(first + 0.5), Some((0, 1, 0.5)), "{start}");
            assert_eq!(at(first + 2.5), Some((1, 2, 0.5)), "{start}");
        }
    }

    #[test]
    fn a_change_says_its_beat_and_its_number_since_the_start() {
        let show = show(2, timing(4.0, "2b", "1b"));
        let count = Count::start(101.0);
        for (beat, seed) in [(102.25, 1), (104.25, 2), (106.25, 3), (112.25, 6)] {
            match show.frame(&count, beat) {
                Frame::Morph { at, .. } => assert_eq!((at.seed, at.beat), (seed, beat)),
                still => panic!("{still:?} at {beat}"),
            }
        }
    }

    #[test]
    fn starts_anywhere_show_what_the_plan_says() {
        for (period, every, over) in TIMINGS {
            let t = timing(period, every, over);
            for pictures in [1, 2, 3, 5] {
                let show = show(pictures, t);
                for s in 0..100 {
                    let start = f64::from(s) / 16.0;
                    let every = t.every_beats();
                    // on a multiple the first change is the one after it
                    let first = ((start / every).floor() + 1.0) * every;
                    let want = Want {
                        every,
                        over: t.over_beats(),
                        idx: 0,
                        t0: None,
                        from: first,
                    };
                    let count = Count::start(start);
                    for i in s..s + 160 {
                        let beat = f64::from(i) / 16.0;
                        want.check(show.frame(&count, beat), beat, pictures);
                    }
                }
            }
        }
    }

    #[test]
    fn a_pause_in_a_change_leaves_the_rest_of_it() {
        // every 2 over 1, paused at 4 and a part, going on at 7.25
        let show = show(3, timing(4.0, "2b", "1b"));
        let count = Count::start(0.0);
        // the first instant: all of it is left; the next multiple is 10
        let first = show.recount(&count, 4.0, 7.25);
        assert_eq!(morph_t(show.frame(&first, 7.25)), Some((1, 2, 0.0)));
        assert_eq!(morph_t(show.frame(&first, 7.75)), Some((1, 2, 0.5)));
        assert_eq!(show.frame(&first, 8.25), Frame::Still { picture: 2 });
        assert_eq!(show.frame(&first, 9.99), Frame::Still { picture: 2 });
        assert_eq!(morph_t(show.frame(&first, 10.25)), Some((2, 0, 0.25)));
        // halfway: half a beat is left, and the next is on 8
        let half = show.recount(&count, 4.5, 7.25);
        assert_eq!(morph_t(show.frame(&half, 7.25)), Some((1, 2, 0.5)));
        assert_eq!(morph_t(show.frame(&half, 7.5)), Some((1, 2, 0.75)));
        assert_eq!(show.frame(&half, 7.75), Frame::Still { picture: 2 });
        assert_eq!(morph_t(show.frame(&half, 8.25)), Some((2, 0, 0.25)));
        // until it goes on it holds
        for beat in [4.5, 6.0, 7.0, 7.2] {
            assert_eq!(
                morph_t(show.frame(&half, beat)),
                Some((1, 2, 0.5)),
                "{beat}"
            );
        }
    }

    #[test]
    fn a_change_that_ends_on_a_multiple_goes_straight_into_the_next() {
        // half a beat left at 7.5 ends on 8
        let some = show(3, timing(4.0, "2b", "1b"));
        let count = some.recount(&Count::start(0.0), 2.5, 7.5);
        assert_eq!(morph_t(some.frame(&count, 7.75)), Some((0, 1, 0.75)));
        assert_eq!(morph_t(some.frame(&count, 8.0)), Some((1, 2, 0.0)));
        // `over` as long as `every`: a change is always going
        let all = show(3, timing(4.0, "2b", "2b"));
        let count = all.recount(&Count::start(0.0), 3.0, 5.0);
        assert_eq!(morph_t(all.frame(&count, 5.5)), Some((0, 1, 0.75)));
        assert_eq!(morph_t(all.frame(&count, 6.0)), Some((1, 2, 0.0)));
        // off the grid the picture waits for it
        let count = all.recount(&Count::start(0.0), 3.0, 5.5);
        assert_eq!(all.frame(&count, 7.0), Frame::Still { picture: 1 });
        assert_eq!(morph_t(all.frame(&count, 8.5)), Some((1, 2, 0.25)));
    }

    #[test]
    fn a_pause_in_a_still_changes_on_the_grid_it_comes_back_to() {
        let show = show(3, timing(4.0, "2b", "1b"));
        let count = Count::start(0.0);
        // picture 1 at 3.5, back at 9.25 of this clock or 100.25 of another
        for (from, next) in [(9.25, 10.0), (100.25, 102.0), (0.25, 2.0)] {
            let again = show.recount(&count, 3.5, from);
            for beat in [from - 0.2, from, next - 0.01] {
                assert_eq!(show.frame(&again, beat), Frame::Still { picture: 1 });
            }
            assert_eq!(morph_t(show.frame(&again, next + 0.5)), Some((1, 2, 0.5)));
            assert_eq!(morph_t(show.frame(&again, next + 2.5)), Some((2, 0, 0.5)));
        }
        // the first picture, before any change
        let again = show.recount(&count, 1.0, 7.0);
        assert_eq!(show.frame(&again, 7.5), Frame::Still { picture: 0 });
        assert_eq!(morph_t(show.frame(&again, 8.5)), Some((0, 1, 0.5)));
    }

    // Pauses at every 16th of a beat, one after another, also inside a change
    // that goes on after a pause. A picture that stands and comes back exactly
    // on a multiple is left out: the plan doesn't say if it changes there.
    #[test]
    fn pauses_anywhere_show_what_the_plan_says() {
        for (period, every, over) in TIMINGS {
            let t = timing(period, every, over);
            for pictures in [1, 2, 3] {
                let show = show(pictures, t);
                for p in 0..80 {
                    let every = t.every_beats();
                    let mut want = Want {
                        every,
                        over: t.over_beats(),
                        idx: 0,
                        t0: None,
                        from: every,
                    };
                    let mut count = Count::start(0.0);
                    let mut beat = f64::from(p) / 16.0;
                    // (held for so long, then runs for so long)
                    for (held, runs) in [(3.3125, 0.4375), (0.0625, 5.1875), (50.6875, 9.0)] {
                        let from = beat + held;
                        let stands = want.at(beat).1.is_none();
                        if stands && (from / every).fract() == 0.0 {
                            break;
                        }
                        count = show.recount(&count, beat, from);
                        want = want.again(beat, from);
                        beat = from + runs;
                        for i in 0..=(runs * 16.0) as i32 {
                            let b = from + f64::from(i) / 16.0;
                            want.check(show.frame(&count, b), b, pictures);
                        }
                    }
                }
            }
        }
    }

    // lengths that aren't exact in binary too: the grid must not slip by one
    #[test]
    fn a_pause_and_resume_at_one_beat_changes_nothing() {
        for (every, over) in [
            ("2b", "1b"),
            ("2b", "2b"),
            ("0.3b", "0.3b"),
            ("0.1b", "0.1b"),
            ("0.7b", "0.35b"),
            ("0.333333b", "0.333333b"),
        ] {
            let show = show(5, timing(4.0, every, over));
            let every = show.timing().every_beats();
            let count = Count::start(0.0);
            for p in 1..200 {
                let pause = f64::from(p) * every * 0.173;
                let again = show.recount(&count, pause, pause);
                for i in 0..60 {
                    let beat = pause + f64::from(i) * every * 0.0831;
                    let d = ahead(show.frame(&count, beat), show.frame(&again, beat), 5);
                    assert!(d.abs() < 1e-3, "{every} {over} at {pause}: {d} at {beat}");
                }
            }
        }
    }

    #[test]
    fn a_pause_and_resume_where_it_started_changes_nothing() {
        // on a multiple: the first picture still has its whole `every`
        let show = show(3, timing(4.0, "2b", "1b"));
        let count = show.recount(&Count::start(4.0), 4.0, 4.0);
        assert_eq!(show.frame(&count, 5.5), Frame::Still { picture: 0 });
        assert_eq!(morph_t(show.frame(&count, 6.5)), Some((0, 1, 0.5)));
    }

    #[test]
    fn nothing_jumps_at_a_pause() {
        for (every, over) in [("2b", "1b"), ("2b", "2b"), ("0.3b", "0.3b"), ("3", "0.7b")] {
            let show = show(5, timing(4.0, every, over));
            let over = show.timing().over_beats();
            let count = Count::start(0.4);
            for p in 0..60 {
                let pause = 0.4 + f64::from(p) * 0.37;
                smooth(|b| show.frame(&count, b), 0.0, pause, over, "before");
                for from in [pause, pause + 0.01, pause + 3.21, pause + 1000.7, 0.13] {
                    let again = show.recount(&count, pause, from);
                    let what = format!("every {every}: {pause}, on at {from}");
                    let d = ahead(show.frame(&count, pause), show.frame(&again, from), 5);
                    assert!(d.abs() < 1e-4, "{what}: jumps by {d}");
                    // what is heard is behind at first
                    smooth(
                        |b| show.frame(&again, b),
                        from - 0.3,
                        from + 9.0,
                        over,
                        &what,
                    );
                }
            }
        }
    }

    // How long the rest of a change takes with another `over` isn't said, only
    // that what shows stays and goes on: no jump, the change ends on its
    // picture, and the next comes on a multiple of the new `every`.
    #[test]
    fn nothing_jumps_at_a_new_timing() {
        let timings = [
            timing(4.0, "2b", "1b"),
            timing(4.0, "4b", "3b"),
            timing(4.0, "1", "1"),
            timing(3.0, "1", "0.5b"),
            timing(4.0, "0.75b", "0.25b"),
        ];
        for (a, old) in timings.iter().enumerate() {
            for (b, new) in timings.iter().enumerate() {
                let (was, now) = (show(5, *old), show(5, *new));
                let count = Count::start(0.0);
                // the fastest either allows
                let over = old.over_beats().min(new.over_beats());
                let (every, new_over) = (new.every_beats(), new.over_beats());
                for p in 0..50 {
                    let beat = 0.05 + f64::from(p) * 0.31;
                    for from in [beat, beat + 7.77, 0.21] {
                        let again = was.recount(&count, beat, from);
                        let what = format!("{a} to {b} at {beat}, on at {from}");
                        let shows = was.frame(&count, beat);
                        let d = ahead(shows, now.frame(&again, from), 5);
                        assert!(d.abs() < 1e-4, "{what}: jumps by {d}");
                        let to = from + 3.0 * every + 3.0;
                        smooth(|b| now.frame(&again, b), from, to, over, &what);
                        // a while later every change is on the new grid
                        let end = from + old.over_beats().max(new_over);
                        let grid = (end / every).ceil() + 2.0;
                        let at = |part: f64| now.frame(&again, grid * every + part);
                        let half = morph_t(at(new_over / 2.0));
                        let t = half
                            .unwrap_or_else(|| panic!("{what}: no change on the grid"))
                            .2;
                        assert!((t - 0.5).abs() < 1e-3, "{what}: {t}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_new_every_takes_the_next_picture_on_its_own_grid() {
        let (two, three) = (
            show(5, timing(4.0, "2b", "1b")),
            show(5, timing(4.0, "3b", "1b")),
        );
        // picture 2 stands at 5.5; the next multiple of 3 is 6
        let count = two.recount(&Count::start(0.0), 5.5, 5.5);
        assert_eq!(three.frame(&count, 5.9), Frame::Still { picture: 2 });
        assert_eq!(morph_t(three.frame(&count, 6.5)), Some((2, 3, 0.5)));
        assert_eq!(three.frame(&count, 8.5), Frame::Still { picture: 3 });
        assert_eq!(morph_t(three.frame(&count, 9.5)), Some((3, 4, 0.5)));
        // nothing is caught up on: at 7.5 of `every 2b` it is picture 3
        let count = two.recount(&Count::start(0.0), 7.5, 7.5);
        assert_eq!(three.frame(&count, 8.9), Frame::Still { picture: 3 });
        assert_eq!(morph_t(three.frame(&count, 9.5)), Some((3, 4, 0.5)));
    }

    #[test]
    fn a_new_look_shows_in_the_middle_of_a_change() {
        let old = show(3, timing(4.0, "2b", "1b"));
        let mut new = old.clone();
        new.morph.pattern = crate::morph::Pattern::Wipe;
        let count = Count::start(0.0);
        for count in [count, old.recount(&count, 2.5, 2.5)] {
            match new.frame(&count, 2.5) {
                Frame::Morph { morph, at, .. } => {
                    assert_eq!((morph, at.t, at.seed), (new.morph, 0.5, 1));
                }
                still => panic!("{still:?}"),
            }
        }
    }

    #[test]
    fn one_picture_counts_like_any() {
        let show = show(1, timing(4.0, "2b", "1b"));
        let count = Count::start(1.0);
        assert_eq!(show.frame(&count, 1.5), Frame::Still { picture: 0 });
        assert_eq!(morph_t(show.frame(&count, 2.5)), Some((0, 0, 0.5)));
        let count = show.recount(&count, 2.5, 7.25);
        assert_eq!(morph_t(show.frame(&count, 7.5)), Some((0, 0, 0.75)));
        assert_eq!(show.frame(&count, 7.9), Frame::Still { picture: 0 });
    }

    // more changes than a number can count
    #[test]
    fn a_tiny_every_does_not_panic() {
        for every in [1e-22, 1e-300, f64::MIN_POSITIVE] {
            for over in [0.0, every / 2.0, every] {
                let timing = Timing {
                    period: 4.0,
                    every: Dur::Beats(every),
                    over: Dur::Beats(over),
                };
                let show = show(3, timing);
                let mut count = Count::start(0.5);
                for beat in [0.0, 0.5, 1.0, 1e6, 1e15] {
                    show.at(beat);
                    // (again and again: a count goes on from a huge one)
                    for _ in 0..3 {
                        let seen = match show.frame(&count, beat) {
                            Frame::Still { picture } => picture,
                            Frame::Morph { from, to, .. } => from.max(to),
                        };
                        assert!(seen < 3, "{seen}");
                        count = show.recount(&count, beat, beat + 0.25);
                    }
                }
            }
        }
    }
}
