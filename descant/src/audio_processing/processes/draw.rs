//! A value that may be drawn at random (`(roll(…) every …)`, or `pick`): fixed, a
//! range (optionally on a step grid), or one of up to 16 picks. Plain
//! `Copy` data, so it can sit in a command and be drawn on the audio thread
//! without allocating. The env draws one per hit (RNDb); parameters (RNDc)
//! and LFO settings (RNDd) reuse it.

use crate::audio_processing::dsc_rand::X128P;
use crate::audio_processing::engine::glide::Curve;

/// The most values `pick(…)` takes.
pub const MAX_PICK: usize = 16;

/// A setting's value: fixed, or drawn each time it's read.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Draw<T: Copy> {
    Fix(T),
    /// Uniform in `lo..=hi` (`lo <= hi`); with a `step`, one of
    /// `lo + k * step` that doesn't pass `hi`.
    Range {
        lo: T,
        hi: T,
        step: Option<T>,
    },
    /// One of `v[..n]`, uniformly.
    Pick {
        n: u8,
        v: [T; MAX_PICK],
    },
}

impl<T: Copy> Draw<T> {
    /// The value, if it is fixed.
    pub fn fixed(&self) -> Option<T> {
        match self {
            Draw::Fix(v) => Some(*v),
            _ => None,
        }
    }

    /// A pick of `values` (the first 16 count); `None` if there are none.
    pub fn pick(values: &[T]) -> Option<Self> {
        let first = *values.first()?;
        let mut v = [first; MAX_PICK];
        let n = values.len().min(MAX_PICK);
        v[..n].copy_from_slice(&values[..n]);
        Some(Draw::Pick { n: n as u8, v })
    }
}

// a uniform integer in 0..n (n > 0)
fn below(rng: &mut X128P, n: u64) -> u64 {
    ((u128::from(rng.next_u64()) * u128::from(n)) >> 64) as u64
}

impl Draw<f32> {
    /// One value. A fixed value leaves the rng alone.
    pub fn draw(&self, rng: &mut X128P) -> f32 {
        match *self {
            Draw::Fix(v) => v,
            Draw::Range { lo, hi, step: None } => (lo + rng.next_f32() * (hi - lo)).clamp(lo, hi),
            Draw::Range {
                lo,
                hi,
                step: Some(step),
            } => {
                // a little slack, so that 0.1 steps reach 1.0
                let count = ((((hi - lo) / step) + 1e-4).floor().max(0.0) as u64).saturating_add(1);
                (lo + below(rng, count) as f32 * step).min(hi)
            }
            Draw::Pick { n, v } => v[below(rng, u64::from(n.max(1))) as usize],
        }
    }

    /// The smallest and largest value it can give.
    pub fn bounds(&self) -> (f32, f32) {
        match *self {
            Draw::Fix(v) => (v, v),
            Draw::Range { lo, hi, .. } => (lo, hi),
            Draw::Pick { n, v } => v[..usize::from(n)]
                .iter()
                .fold((f32::MAX, f32::MIN), |(a, b), &x| (a.min(x), b.max(x))),
        }
    }
}

impl Draw<u32> {
    /// One value. A fixed value leaves the rng alone.
    pub fn draw(&self, rng: &mut X128P) -> u32 {
        match *self {
            Draw::Fix(v) => v,
            Draw::Range { lo, hi, step: None } => {
                lo + below(rng, u64::from(hi.saturating_sub(lo)) + 1) as u32
            }
            Draw::Range {
                lo,
                hi,
                step: Some(step),
            } => {
                let step = step.max(1);
                let count = u64::from(hi.saturating_sub(lo) / step) + 1;
                lo.saturating_add((below(rng, count) as u32).saturating_mul(step))
                    .min(hi)
            }
            Draw::Pick { n, v } => v[below(rng, u64::from(n.max(1))) as usize],
        }
    }
}

/// How a range glide was asked for (`over D [CURVE]`): frames and curve.
/// 0 frames lands at once. Plain data for commands.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RangeOver {
    pub frames: u32,
    pub curve: Curve,
}

/// The ends of a range and its step; a step of 0 is none (the finest there
/// is).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Ends<T> {
    pub lo: T,
    pub hi: T,
    pub step: T,
}

impl<T: Copy + Default> Ends<T> {
    /// A range of one value, without a step.
    pub fn at(v: T) -> Self {
        Ends {
            lo: v,
            hi: v,
            step: T::default(),
        }
    }
}

/// A range on its way from where it was to the ends a `Draw` now holds (the
/// target). Plain data: a frame only moves the position, and the curve is
/// worked out when a value is drawn. At rest (`len == 0` or done) draws go
/// the `Draw`'s own way.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RangeGlide<T> {
    from: Ends<T>,
    pos: u32,
    len: u32,
    curve: Curve,
}

impl<T: Copy + Default> RangeGlide<T> {
    /// Whether the range is still moving.
    pub fn running(&self) -> bool {
        self.pos < self.len
    }

    /// One frame.
    pub fn advance(&mut self) {
        if self.running() {
            self.pos += 1;
        }
    }

    /// Heads from `from` to the target over `over`.
    pub fn start(&mut self, from: Ends<T>, over: RangeOver) {
        *self = RangeGlide {
            from,
            pos: 0,
            len: over.frames,
            curve: over.curve,
        };
    }

    /// The target is where the range is.
    pub fn stop(&mut self) {
        self.pos = 0;
        self.len = 0;
    }

    // how far along, 0..1
    fn t(&self) -> f32 {
        self.curve.at(self.pos as f32 / self.len.max(1) as f32)
    }
}

impl RangeGlide<f32> {
    /// The ends the range has now, on its way to `draw`'s.
    pub fn current(&self, draw: &Draw<f32>) -> Ends<f32> {
        let (lo, hi) = draw.bounds();
        let step = match draw {
            Draw::Range { step, .. } => step.unwrap_or(0.0),
            _ => 0.0,
        };
        let to = Ends { lo, hi, step };
        if !self.running() {
            return to;
        }
        let (t, f) = (self.t(), self.from);
        let mix = |a: f32, b: f32| a + (b - a) * t;
        Ends {
            lo: mix(f.lo, to.lo),
            hi: mix(f.hi, to.hi),
            step: mix(f.step, to.step),
        }
    }

    /// Where a glide to a new range with `step` starts from, when `old` is
    /// what was drawn: a `roll`'s ends and step as they are now; else the
    /// lowest and highest values, with the new step.
    pub fn start_ends(&self, old: &Draw<f32>, step: f32) -> Ends<f32> {
        let now = self.current(old);
        match old {
            Draw::Range { .. } => now,
            _ => Ends { step, ..now },
        }
    }

    /// One value of `draw`, from the range as it is now.
    pub fn draw(&self, draw: &Draw<f32>, rng: &mut X128P) -> f32 {
        if !self.running() {
            return draw.draw(rng);
        }
        let now = self.current(draw);
        let anchor = match *draw {
            // a plain value on its way
            Draw::Fix(_) => return now.lo,
            Draw::Range { lo, .. } => lo,
            Draw::Pick { .. } => return draw.draw(rng),
        };
        let (lo, hi) = (now.lo.min(now.hi), now.lo.max(now.hi));
        let step = now.step;
        // no step, or one too fine to tell from none
        let size = lo.abs().max(hi.abs()).max(anchor.abs());
        if step <= 0.0 || step <= size * 1e-6 || (hi - lo) / step > 1e7 {
            return (lo + rng.next_f32() * (hi - lo)).clamp(lo, hi);
        }
        // the grid is the target's: anchor + k * step, any whole k
        let first = ((lo - anchor) / step - 1e-4).ceil();
        let last = ((hi - anchor) / step + 1e-4).floor();
        if first <= last {
            let k = first + below(rng, (last - first) as u64 + 1) as f32;
            (anchor + k * step).clamp(lo, hi)
        } else {
            // none inside: the one nearest the middle
            anchor + ((0.5 * (lo + hi) - anchor) / step).round() * step
        }
    }
}

impl RangeGlide<u32> {
    /// The ends the range has now, on its way to `draw`'s. Frames are whole,
    /// so the finest step is 1.
    pub fn current(&self, draw: &Draw<u32>) -> Ends<u32> {
        let (lo, hi, step) = match *draw {
            Draw::Fix(v) => (v, v, 0),
            Draw::Range { lo, hi, step } => (lo, hi, step.unwrap_or(0)),
            Draw::Pick { n, v } => {
                let v = &v[..usize::from(n)];
                let lo = v.iter().copied().min().unwrap_or(0);
                (lo, v.iter().copied().max().unwrap_or(lo), 0)
            }
        };
        if !self.running() {
            return Ends { lo, hi, step };
        }
        let (t, f) = (f64::from(self.t()), self.from);
        let mix =
            |a: u32, b: u32| (f64::from(a) + (f64::from(b) - f64::from(a)) * t).round() as u32;
        Ends {
            lo: mix(f.lo, lo),
            hi: mix(f.hi, hi),
            step: mix(f.step.max(1), step.max(1)),
        }
    }

    /// As for `f32`: see there.
    pub fn start_ends(&self, old: &Draw<u32>, step: u32) -> Ends<u32> {
        let now = self.current(old);
        match old {
            Draw::Range { .. } => now,
            _ => Ends { step, ..now },
        }
    }

    /// One value of `draw`, from the range as it is now.
    pub fn draw(&self, draw: &Draw<u32>, rng: &mut X128P) -> u32 {
        if !self.running() {
            return draw.draw(rng);
        }
        let now = self.current(draw);
        let anchor = match *draw {
            Draw::Fix(_) => return now.lo,
            Draw::Range { lo, .. } => i64::from(lo),
            Draw::Pick { .. } => return draw.draw(rng),
        };
        let (lo, hi) = (now.lo.min(now.hi), now.lo.max(now.hi));
        let (lo, hi, step) = (i64::from(lo), i64::from(hi), i64::from(now.step.max(1)));
        // the first and last k with lo <= anchor + k * step <= hi
        let first = -(anchor - lo).div_euclid(step);
        let last = (hi - anchor).div_euclid(step);
        let v = if first <= last {
            anchor + (first + below(rng, (last - first) as u64 + 1) as i64) * step
        } else {
            // none inside: the one nearest the middle, never below 0
            let k = ((0.5 * (lo + hi) as f64 - anchor as f64) / step as f64).round() as i64;
            let v = anchor + k * step;
            if v < 0 { v.rem_euclid(step) } else { v }
        };
        u32::try_from(v).unwrap_or(u32::MAX)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draw_range_in_bounds() {
        let mut rng = X128P::new(1);
        let d = Draw::Range {
            lo: 0.25f32,
            hi: 0.75,
            step: None,
        };
        let mut seen = (f32::MAX, f32::MIN);
        for _ in 0..2000 {
            let v = d.draw(&mut rng);
            assert!((0.25..=0.75).contains(&v), "{v}");
            seen = (seen.0.min(v), seen.1.max(v));
        }
        assert!(seen.0 < 0.3 && seen.1 > 0.7, "{seen:?}");
        let d = Draw::Range {
            lo: 100u32,
            hi: 110,
            step: None,
        };
        let vs: Vec<u32> = (0..500).map(|_| d.draw(&mut rng)).collect();
        assert!(vs.iter().all(|v| (100..=110).contains(v)));
        assert!(vs.contains(&100) && vs.contains(&110));
    }

    #[test]
    fn draw_step_hits_grid_only() {
        let mut rng = X128P::new(2);
        // hi is on the grid: it can come
        let d = Draw::Range {
            lo: 0.5f32,
            hi: 2.0,
            step: Some(0.25),
        };
        let vs: Vec<f32> = (0..500).map(|_| d.draw(&mut rng)).collect();
        for v in &vs {
            let k = (v - 0.5) / 0.25;
            assert!((k - k.round()).abs() < 1e-4, "{v}");
        }
        assert!(vs.contains(&2.0));
        // hi is off the grid: it never comes
        let d = Draw::Range {
            lo: 0u32,
            hi: 10,
            step: Some(4),
        };
        let vs: Vec<u32> = (0..500).map(|_| d.draw(&mut rng)).collect();
        assert!(vs.iter().all(|v| [0, 4, 8].contains(v)));
        assert!(vs.contains(&0) && vs.contains(&4) && vs.contains(&8));
    }

    #[test]
    fn draw_pick_uniform() {
        let mut rng = X128P::new(3);
        let d = Draw::pick(&[10u32, 20, 30, 40]).unwrap();
        let mut counts = [0u32; 4];
        for _ in 0..10_000 {
            let v = d.draw(&mut rng);
            counts[(v / 10 - 1) as usize] += 1;
        }
        for c in counts {
            assert!((2200..2800).contains(&c), "{counts:?}");
        }
        let d = Draw::pick(&[1.0f32, 2.0]).unwrap();
        assert_eq!(d.bounds(), (1.0, 2.0));
    }

    #[test]
    fn draw_fix_touches_no_rng() {
        let mut a = X128P::new(4);
        let mut b = X128P::new(4);
        assert_eq!(Draw::Fix(7u32).draw(&mut a), 7);
        assert_eq!(Draw::Fix(0.5f32).draw(&mut a), 0.5);
        assert_eq!(a.next_u64(), b.next_u64());
        assert_eq!(Draw::Fix(3u32).fixed(), Some(3));
        let r = Draw::Range {
            lo: 1u32,
            hi: 2,
            step: None,
        };
        assert_eq!(r.fixed(), None);
    }

    // a glide from `from` to `to`, `pos` of 100 frames in
    fn at<T: Copy + Default>(from: Ends<T>, pos: u32) -> RangeGlide<T> {
        let mut g = RangeGlide::default();
        g.start(
            from,
            RangeOver {
                frames: 100,
                curve: Curve::Lin,
            },
        );
        (0..pos).for_each(|_| g.advance());
        g
    }

    fn range(lo: f32, hi: f32, step: Option<f32>) -> Draw<f32> {
        Draw::Range { lo, hi, step }
    }

    fn draws(g: &RangeGlide<f32>, d: &Draw<f32>) -> Vec<f32> {
        let mut rng = X128P::new(5);
        (0..400).map(|_| g.draw(d, &mut rng)).collect()
    }

    // every value is `anchor + k * step`, and there are a few of them
    fn on_grid(vs: &[f32], anchor: f32, step: f32) {
        for v in vs {
            let k = (v - anchor) / step;
            assert!((k - k.round()).abs() < 1e-4, "{v} on {anchor} + k*{step}");
        }
    }

    #[test]
    fn step_glides_to_another_step() {
        // step 1 to step 0.5: halfway it is 0.75, on the target's grid
        let from = Ends {
            lo: 0.0,
            hi: 4.0,
            step: 1.0,
        };
        let d = range(0.0, 4.0, Some(0.5));
        let vs = draws(&at(from, 50), &d);
        on_grid(&vs, 0.0, 0.75);
        assert!(vs.contains(&0.75) && vs.contains(&3.75), "{vs:?}");
        // a new anchor: the grid is the target's, negative `k` included
        let vs = draws(&at(from, 50), &range(2.0, 4.0, Some(0.5)));
        on_grid(&vs, 2.0, 0.75);
        assert!(vs.iter().any(|v| *v < 2.0));
        // at the end it is the plain draw
        let done = at(from, 100);
        assert!(!done.running());
        assert_eq!(draws(&done, &d), draws(&RangeGlide::default(), &d));
    }

    #[test]
    fn step_glides_to_none_and_from_none() {
        let from = Ends {
            lo: 0.0,
            hi: 4.0,
            step: 1.0,
        };
        // to none: halfway the step is 0.5
        on_grid(&draws(&at(from, 50), &range(0.0, 4.0, None)), 0.0, 0.5);
        // from none: halfway to 1 it is 0.5
        let from = Ends { step: 0.0, ..from };
        on_grid(&draws(&at(from, 50), &range(0.0, 4.0, Some(1.0))), 0.0, 0.5);
        // at the very start there is no grid
        let vs = draws(&at(from, 0), &range(0.0, 4.0, Some(1.0)));
        assert!(vs.iter().any(|v| v.fract() > 0.1));
        // frames: the finest step is 1
        let from = Ends {
            lo: 0u32,
            hi: 100,
            step: 0,
        };
        let d = Draw::Range {
            lo: 0u32,
            hi: 100,
            step: Some(21),
        };
        let mut rng = X128P::new(6);
        let g = at(from, 50);
        for _ in 0..200 {
            assert_eq!(g.draw(&d, &mut rng) % 11, 0);
        }
    }

    #[test]
    fn no_grid_value_takes_the_nearest() {
        // the range is on its way from 3.2..3.3 to 10..12 with step 10
        let from = Ends {
            lo: 3.2,
            hi: 3.3,
            step: 10.0,
        };
        let d = range(10.0, 12.0, Some(10.0));
        let vs = draws(&at(from, 0), &d);
        assert!(vs.iter().all(|v| *v == 0.0), "{vs:?}");
        let from = Ends {
            lo: 6u32,
            hi: 7,
            step: 10,
        };
        let d = Draw::Range {
            lo: 20u32,
            hi: 30,
            step: Some(10),
        };
        assert_eq!(at(from, 0).draw(&d, &mut X128P::new(1)), 10);
    }
}
