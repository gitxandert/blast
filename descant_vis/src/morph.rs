//! Morphs: how one picture becomes the next over a morph's length.
//!
//! The settings are independent:
//! - **curve**: how progress moves through the length. `linear`; `ease`
//!   (slow at both ends); `log` (most of the way at once, then settling);
//!   `exp` (creeping, then rushing in).
//! - **pattern**: where the change happens first. Every cell gets a start
//!   time: `fade` starts them together, `wipe` left to right, `iris` from
//!   the center out, `clock` sweeping round from 12 o'clock, `blinds` down
//!   each of eight bands, `dissolve` in random order. `pixelate` moves the
//!   picture instead: it breaks into blocks and comes back as the next one.
//! - **scatter**: noise mixed into the start times, from blotches to
//!   per-cell speckle; edges harden as it rises.
//! - **stutter**: progress jumps back and forth on 32nd notes; at 1 every
//!   32nd is a coin flip between the pictures, weighted by progress.
//! - **glitch**: torn rows, stray cells and grain, worst halfway.
//! - **scramble**: cells that are changing show random glyphs (ASCII) or
//!   block shapes (half-block) until they settle.
//!
//! Every disorder is 0 at the start and end of a morph, so a morph always
//! begins on the old picture and lands exactly on the new one.

use std::f32::consts::PI;

use crate::{noise, pixels::Pixels};

/// How progress moves through a morph's length.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Curve {
    Linear,
    Ease,
    Log,
    Exp,
}

named!(Curve, "curve", {
    Linear => "linear",
    Ease => "ease",
    Log => "log",
    Exp => "exp",
});

// how steep `exp` and `log` are
const STEEP: f32 = 5.0;

impl Curve {
    /// Progress at `t`, both in `0..=1`; 0 and 1 map to themselves.
    pub fn apply(self, t: f32) -> f32 {
        let exp = |t: f32| ((STEEP * t).exp() - 1.0) / (STEEP.exp() - 1.0);
        match self {
            Curve::Linear => t,
            Curve::Ease => noise::smoothstep(t),
            Curve::Exp => exp(t),
            // exp mirrored: the same shape, fast first
            Curve::Log => 1.0 - exp(1.0 - t),
        }
    }
}

/// Where the change happens first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pattern {
    Fade,
    Wipe,
    Iris,
    Clock,
    Blinds,
    Dissolve,
    Pixelate,
}

named!(Pattern, "pattern", {
    Fade => "fade",
    Wipe => "wipe",
    Iris => "iris",
    Clock => "clock",
    Blinds => "blinds",
    Dissolve => "dissolve",
    Pixelate => "pixelate",
});

// the soft edge of a sweeping pattern, as a share of the morph
const EDGE: f32 = 0.1;
const BLINDS: usize = 8;
// scatter's blotches, in pixels
const BLOB: f32 = 6.0;

impl Pattern {
    // how much of the morph the cells' start times spread over
    fn spread(self) -> f32 {
        match self {
            Pattern::Fade | Pattern::Pixelate => 0.0,
            _ => 1.0 - EDGE,
        }
    }

    // a cell's place in the order of change, 0..=1
    fn order(self, x: usize, y: usize, w: usize, h: usize, seed: u64) -> f32 {
        let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
        let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
        match self {
            Pattern::Fade | Pattern::Pixelate => 0.5,
            Pattern::Wipe => fx / w as f32,
            Pattern::Iris => ((fx - cx).hypot(fy - cy) / cx.hypot(cy)).min(1.0),
            Pattern::Clock => {
                // clockwise from 12 o'clock (y grows downward)
                ((fx - cx).atan2(cy - fy) / (2.0 * PI)).rem_euclid(1.0)
            }
            Pattern::Blinds => {
                // whole text rows (two pixels each), so no cell straddles
                // two bands
                let band = (h / BLINDS / 2).max(1) * 2;
                ((y % band) as f32 + 0.5) / band as f32
            }
            Pattern::Dissolve => noise::unit(noise::mix(seed ^ ORDER, x as u64), y as u64),
        }
    }
}

/// How much of each disorder a morph has, each `0.0..=1.0`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Disorder {
    pub scatter: f32,
    pub stutter: f32,
    pub glitch: f32,
    pub scramble: f32,
}

impl Disorder {
    /// None of it.
    pub const NONE: Disorder = Disorder {
        scatter: 0.0,
        stutter: 0.0,
        glitch: 0.0,
        scramble: 0.0,
    };

    fn clamped(self) -> Self {
        let c = |v: f32| if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) };
        Self {
            scatter: c(self.scatter),
            stutter: c(self.stutter),
            glitch: c(self.glitch),
            scramble: c(self.scramble),
        }
    }
}

/// How a change looks: a curve, a pattern and some disorder.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Morph {
    pub curve: Curve,
    pub pattern: Pattern,
    pub disorder: Disorder,
}

impl Default for Morph {
    fn default() -> Self {
        Self {
            curve: Curve::Ease,
            pattern: Pattern::Fade,
            disorder: Disorder::NONE,
        }
    }
}

/// Where a morph is: `t` runs from 0 to 1 over its length. `seed` tells one
/// morph from another; `beat` times the disorders, which change on 16th or
/// 32nd notes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moment {
    pub t: f32,
    pub seed: u64,
    pub beat: f64,
}

/// A frame being drawn: its pixels and, per text cell (`width` ×
/// `height / 2`), a scramble glyph: 0 for none, else a random number the
/// renderer picks a glyph with.
#[derive(Clone, Debug, PartialEq)]
pub struct Canvas {
    pub px: Pixels,
    pub glyphs: Vec<u32>,
    // each pixel's progress, for scramble
    progress: Vec<f32>,
}

impl Canvas {
    /// A black canvas without glyphs.
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            px: Pixels::black(width, height),
            glyphs: vec![0; width * (height / 2)],
            progress: vec![0.0; width * height],
        }
    }
}

// salts, so the noise behind each effect is independent
const ORDER: u64 = 1;
const SCATTER: u64 = 2;
const ROW: u64 = 3;
const SHIFT: u64 = 4;
const STRAY: u64 = 5;
const GRAIN: u64 = 6;
const JUMP: u64 = 7;
const COIN: u64 = 8;
const SCRAMBLE: u64 = 9;
const GLYPH: u64 = 10;

impl Morph {
    /// Draws `a` becoming `b` at `at` into `out`. All three must be the same
    /// size.
    pub fn blend(&self, a: &Pixels, b: &Pixels, at: Moment, out: &mut Canvas) {
        debug_assert_eq!((a.width, a.height), (b.width, b.height));
        debug_assert_eq!((a.width, a.height), (out.px.width, out.px.height));
        let (w, h) = (a.width, a.height);
        let t = at.t.clamp(0.0, 1.0);
        let d = self.disorder.clamped();
        let p = stutter(self.curve.apply(t), d.stutter, at);
        // the disorders that damage the picture peak halfway
        let middle = if t > 0.0 && t < 1.0 {
            (PI * t).sin()
        } else {
            0.0
        };
        let glitch = d.glitch * middle;
        let base = self.pattern.spread();
        let spread = base + (1.0 - EDGE - base) * d.scatter;
        // the progress that puts the cells' mean progress on the curve
        let cells_p = paced(p, spread);
        let block = match self.pattern {
            Pattern::Pixelate => {
                let max = (w.min(h) / 8).max(2) as f32;
                1 + ((max - 1.0) * (PI * p).sin()).round() as usize
            }
            _ => 1,
        };
        let sixteenth = noise::mix(at.seed, (at.beat * 16.0).floor() as u64);

        for y in 0..h {
            let tear = if glitch > 0.0 && noise::unit(sixteenth ^ ROW, y as u64) < glitch {
                let r = noise::unit(sixteenth ^ SHIFT, y as u64) * 2.0 - 1.0;
                (r * glitch * w as f32 * 0.15).round() as isize
            } else {
                0
            };
            for x in 0..w {
                let i = y * w + x;
                let mut order = self.pattern.order(x, y, w, h, at.seed);
                if d.scatter > 0.0 {
                    // blotches at low scatter, speckle at high; every mix
                    // stays evenly spread, so no moment gets most cells
                    let blob =
                        noise::value_even(at.seed ^ SCATTER, x as f32 / BLOB, y as f32 / BLOB);
                    let white = noise::unit(noise::mix(at.seed ^ SCATTER, x as u64), y as u64);
                    let speckle = noise::even_mix(blob, white, d.scatter);
                    order = if base > 0.0 {
                        noise::even_mix(order, speckle, d.scatter)
                    } else {
                        // a fade's own order is no order at all
                        speckle
                    };
                }
                let local = if spread > 0.0 {
                    ((cells_p - spread * order) / (1.0 - spread)).clamp(0.0, 1.0)
                } else {
                    cells_p
                };
                let k = match self.pattern {
                    // the swap happens while the blocks are largest
                    Pattern::Pixelate => noise::smoothstep(((local - 0.35) / 0.3).clamp(0.0, 1.0)),
                    _ => local,
                };
                let sx = (x as isize - tear).rem_euclid(w as isize) as usize;
                let (sx, sy) = if block > 1 {
                    let center =
                        |v: usize, len: usize| (v / block * block + block / 2).min(len - 1);
                    (center(sx, w), center(y, h))
                } else {
                    (sx, y)
                };
                let (pa, pb) = (a.get(sx, sy), b.get(sx, sy));
                let mut px: [f32; 3] = std::array::from_fn(|c| pa[c] + (pb[c] - pa[c]) * k);
                if glitch > 0.0 {
                    let stray = noise::unit(sixteenth ^ STRAY, i as u64);
                    if stray < glitch * 0.25 {
                        px = if stray < glitch * 0.125 { pa } else { pb };
                    }
                    let grain = (noise::unit(sixteenth ^ GRAIN, i as u64) - 0.5) * glitch * 80.0;
                    px = px.map(|c| c + grain);
                }
                out.px.data[i] = px;
                out.progress[i] = k;
            }
        }
        self.scramble(d.scramble, at, out);
    }

    fn scramble(&self, amount: f32, at: Moment, out: &mut Canvas) {
        if amount <= 0.0 {
            out.glyphs.fill(0);
            return;
        }
        let w = out.px.width;
        let thirty_second = noise::mix(at.seed ^ SCRAMBLE, (at.beat * 32.0).floor() as u64);
        for (cell, glyph) in out.glyphs.iter_mut().enumerate() {
            let (x, row) = (cell % w, cell / w);
            let top = out.progress[2 * row * w + x];
            let bottom = out.progress[(2 * row + 1) * w + x];
            // a cell scrambles while it changes, most at its midpoint
            let chance = amount * (PI * (top + bottom) / 2.0).sin();
            *glyph = if noise::unit(thirty_second, cell as u64) < chance {
                // never 0, which means no glyph
                (noise::mix(thirty_second ^ GLYPH, cell as u64) as u32) | 1
            } else {
                0
            };
        }
    }
}

// The mean progress of cells whose start times are spread evenly over
// `spread` of the morph, each then taking the rest (`1 - spread`), at
// progress `q`: E[clamp((q - spread * o) / (1 - spread))] for o even in
// [0, 1), worked out exactly.
fn mean_progress(q: f32, spread: f32) -> f32 {
    let rest = 1.0 - spread;
    // cells done, and cells started
    let done = ((q - rest) / spread).clamp(0.0, 1.0);
    let started = (q / spread).clamp(0.0, 1.0);
    let ramp = (q * (started - done) - spread * (started * started - done * done) / 2.0) / rest;
    (done + ramp).clamp(0.0, 1.0)
}

// The progress `q` whose mean progress is `p`, so the share of the picture
// that has changed follows the curve however the start times spread: left
// alone, spread start times bunch the change into the middle of the morph.
fn paced(p: f32, spread: f32) -> f32 {
    if spread <= 0.0 || p <= 0.0 || p >= 1.0 {
        return p;
    }
    // mean_progress rises from 0 to 1; halve the bracket down to f32 noise
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for _ in 0..30 {
        let mid = (lo + hi) / 2.0;
        if mean_progress(mid, spread) < p {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    (lo + hi) / 2.0
}

// progress with stutter: jumps around the curve, and at 1 a coin flip
// weighted by progress, both new on every 32nd note
fn stutter(p: f32, amount: f32, at: Moment) -> f32 {
    if amount <= 0.0 {
        return p;
    }
    let tick = (at.beat * 32.0).floor() as u64;
    let jump = noise::unit(noise::mix(at.seed ^ JUMP, tick), 0) * 2.0 - 1.0;
    // the jumps vanish at the ends, so a morph still starts and lands
    let jumped = (p + jump * amount * 4.0 * p * (1.0 - p)).clamp(0.0, 1.0);
    let coin = f32::from(noise::unit(noise::mix(at.seed ^ COIN, tick), 0) < p);
    jumped + (coin - jumped) * amount * amount
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(v: f32) -> Pixels {
        Pixels {
            width: 16,
            height: 8,
            data: vec![[v; 3]; 128],
        }
    }

    fn blend_at(morph: Morph, t: f32, beat: f64) -> Canvas {
        let mut out = Canvas::new(16, 8);
        let at = Moment { t, seed: 9, beat };
        morph.blend(&solid(0.0), &solid(200.0), at, &mut out);
        out
    }

    fn blend(pattern: Pattern, disorder: Disorder, t: f32) -> Canvas {
        let morph = Morph {
            curve: Curve::Linear,
            pattern,
            disorder,
        };
        blend_at(morph, t, 3.3)
    }

    fn all(v: f32) -> Disorder {
        Disorder {
            scatter: v,
            stutter: v,
            glitch: v,
            scramble: v,
        }
    }

    fn values(c: &Canvas) -> Vec<f32> {
        c.px.data.iter().map(|p| p[0]).collect()
    }

    #[test]
    fn curves_keep_their_ends_and_shapes() {
        for &curve in Curve::ALL {
            assert_eq!(curve.apply(0.0), 0.0, "{curve}");
            assert!((curve.apply(1.0) - 1.0).abs() < 1e-6, "{curve}");
        }
        assert_eq!(Curve::Linear.apply(0.25), 0.25);
        assert_eq!(Curve::Ease.apply(0.25), 0.15625);
        // log is fast first, exp slow first, mirror images
        assert!(Curve::Log.apply(0.2) > 0.6);
        assert!(Curve::Exp.apply(0.2) < 0.1);
        assert!((Curve::Log.apply(0.3) - (1.0 - Curve::Exp.apply(0.7))).abs() < 1e-6);
    }

    #[test]
    fn every_morph_starts_on_the_old_picture_and_lands_on_the_new() {
        for &pattern in Pattern::ALL {
            for amount in [0.0, 0.5, 1.0] {
                let start = blend(pattern, all(amount), 0.0);
                assert!(
                    values(&start).iter().all(|&v| v == 0.0),
                    "{pattern} {amount}"
                );
                let end = blend(pattern, all(amount), 1.0);
                assert!(
                    values(&end).iter().all(|&v| v == 200.0),
                    "{pattern} {amount}"
                );
                assert!(end.glyphs.iter().all(|&g| g == 0), "{pattern} {amount}");
            }
        }
    }

    #[test]
    fn a_fade_changes_every_cell_together() {
        let half = blend(Pattern::Fade, Disorder::NONE, 0.5);
        assert!(values(&half).iter().all(|&v| v == 100.0));
    }

    #[test]
    fn sweeping_patterns_go_their_way() {
        let wipe = blend(Pattern::Wipe, Disorder::NONE, 0.5);
        assert_eq!(wipe.px.get(0, 4), [200.0; 3]);
        assert_eq!(wipe.px.get(15, 4), [0.0; 3]);
        let iris = blend(Pattern::Iris, Disorder::NONE, 0.3);
        assert_eq!(iris.px.get(8, 4), [200.0; 3]);
        assert_eq!(iris.px.get(0, 0), [0.0; 3]);
        // a quarter of the way round: the top right is done, the left isn't
        let clock = blend(Pattern::Clock, Disorder::NONE, 0.3);
        assert_eq!(clock.px.get(12, 0), [200.0; 3]);
        assert_eq!(clock.px.get(2, 4), [0.0; 3]);
        // 32 rows: 8 bands of 4 rows, each sweeping down
        let tall = |v| Pixels {
            width: 4,
            height: 32,
            data: vec![[v; 3]; 128],
        };
        let morph = Morph {
            curve: Curve::Linear,
            pattern: Pattern::Blinds,
            disorder: Disorder::NONE,
        };
        let mut out = Canvas::new(4, 32);
        let at = Moment {
            t: 0.5,
            seed: 1,
            beat: 0.0,
        };
        morph.blend(&tall(0.0), &tall(200.0), at, &mut out);
        for band in 0..8 {
            assert_eq!(out.px.get(0, band * 4), [200.0; 3], "band {band}");
            assert_eq!(out.px.get(0, band * 4 + 3), [0.0; 3], "band {band}");
        }
    }

    #[test]
    fn dissolve_changes_cells_in_random_order() {
        let half = values(&blend(Pattern::Dissolve, Disorder::NONE, 0.5));
        let done = half.iter().filter(|&&v| v == 200.0).count();
        let waiting = half.iter().filter(|&&v| v == 0.0).count();
        assert!(done > 20 && waiting > 20, "{done} {waiting}");
    }

    #[test]
    fn pixelate_is_blocky_halfway() {
        let mut a = solid(0.0);
        for (i, p) in a.data.iter_mut().enumerate() {
            *p = [(i % 16) as f32 * 10.0; 3];
        }
        let morph = Morph {
            curve: Curve::Linear,
            pattern: Pattern::Pixelate,
            disorder: Disorder::NONE,
        };
        let mut out = Canvas::new(16, 8);
        let at = Moment {
            t: 0.2,
            seed: 1,
            beat: 0.0,
        };
        morph.blend(&a, &a, at, &mut out);
        // neighbors in one block share a color
        assert_eq!(out.px.get(0, 0), out.px.get(1, 0));
        assert_ne!(out.px.get(0, 0), a.get(0, 0));
    }

    #[test]
    fn scatter_spreads_a_fade() {
        let clean = values(&blend(Pattern::Fade, Disorder::NONE, 0.3));
        assert!(clean.iter().all(|&v| v == clean[0]));
        let scattered = values(&blend(
            Pattern::Fade,
            Disorder {
                scatter: 0.5,
                ..Disorder::NONE
            },
            0.3,
        ));
        assert!(scattered.iter().any(|&v| v != scattered[0]));
        assert!(scattered.iter().all(|&v| (0.0..=200.0).contains(&v)));
    }

    #[test]
    fn scatter_keeps_the_pace_of_the_curve() {
        let (w, h) = (160, 80);
        let black = Pixels::black(w, h);
        let white = Pixels {
            data: vec![[255.0; 3]; w * h],
            ..Pixels::black(w, h)
        };
        // iris and clock sweep at a steady radius and angle by design, so
        // the area they cover isn't linear in progress
        for pattern in [
            Pattern::Fade,
            Pattern::Wipe,
            Pattern::Blinds,
            Pattern::Dissolve,
        ] {
            for scatter in [0.0, 0.2, 0.5, 0.8, 1.0] {
                let morph = Morph {
                    curve: Curve::Linear,
                    pattern,
                    disorder: Disorder {
                        scatter,
                        ..Disorder::NONE
                    },
                };
                for t in [0.1, 0.25, 0.5, 0.75, 0.9] {
                    let mut out = Canvas::new(w, h);
                    let at = Moment {
                        t,
                        seed: 3,
                        beat: 0.0,
                    };
                    morph.blend(&black, &white, at, &mut out);
                    let changed =
                        out.px.data.iter().map(|p| p[0]).sum::<f32>() / (255.0 * (w * h) as f32);
                    assert!(
                        (changed - t).abs() < 0.04,
                        "{pattern} scatter {scatter} at {t}: {changed}"
                    );
                }
            }
        }
    }

    #[test]
    fn mean_progress_inverts() {
        for spread in [0.1, 0.45, 0.9] {
            assert_eq!(mean_progress(0.0, spread), 0.0);
            assert_eq!(mean_progress(1.0, spread), 1.0);
            for p in [0.05, 0.3, 0.5, 0.7, 0.95] {
                assert!((mean_progress(paced(p, spread), spread) - p).abs() < 1e-4);
            }
        }
        // spread start times hold most cells back early on
        assert!(mean_progress(0.25, 0.45) < 0.15);
    }

    #[test]
    fn full_stutter_is_a_coin_flip_per_32nd() {
        let morph = Morph {
            curve: Curve::Linear,
            pattern: Pattern::Fade,
            disorder: Disorder {
                stutter: 1.0,
                ..Disorder::NONE
            },
        };
        let mut shown = Vec::new();
        for i in 0..64 {
            let c = blend_at(morph, 0.5, i as f64 / 32.0);
            let v = c.px.data[0][0];
            assert!(c.px.data.iter().all(|p| p[0] == v), "one value per frame");
            assert!(v == 0.0 || v == 200.0, "{v}");
            shown.push(v);
        }
        let new = shown.iter().filter(|&&v| v == 200.0).count();
        assert!((16..=48).contains(&new), "{new}");
        // one 32nd holds its value
        assert_eq!(
            blend_at(morph, 0.5, 1.0),
            blend_at(morph, 0.5, 1.0 + 1.0 / 64.0)
        );
    }

    #[test]
    fn glitch_damages_the_middle() {
        let px = values(&blend(
            Pattern::Fade,
            Disorder {
                glitch: 1.0,
                ..Disorder::NONE
            },
            0.5,
        ));
        assert!(px.iter().any(|v| !(0.0..=200.0).contains(v)));
        let mean = px.iter().sum::<f32>() / px.len() as f32;
        assert!((mean - 100.0).abs() < 30.0, "{mean}");
    }

    #[test]
    fn scramble_marks_changing_cells() {
        let scramble = |amount, t| {
            let d = Disorder {
                scramble: amount,
                ..Disorder::NONE
            };
            blend(Pattern::Fade, d, t).glyphs
        };
        assert_eq!(scramble(1.0, 0.5).len(), 16 * 4);
        assert!(scramble(1.0, 0.5).iter().all(|&g| g != 0));
        assert!(scramble(0.0, 0.5).iter().all(|&g| g == 0));
        let some = scramble(0.5, 0.5).iter().filter(|&&g| g != 0).count();
        assert!(some > 10 && some < 54, "{some}");
    }

    #[test]
    fn morphs_are_repeatable() {
        assert_eq!(
            blend(Pattern::Iris, all(0.8), 0.5),
            blend(Pattern::Iris, all(0.8), 0.5)
        );
    }

    #[test]
    fn names_parse_and_step() {
        for &p in Pattern::ALL {
            assert_eq!(p.name().parse::<Pattern>(), Ok(p));
        }
        assert_eq!("log".parse::<Curve>(), Ok(Curve::Log));
        assert!(
            "melt"
                .parse::<Pattern>()
                .unwrap_err()
                .contains("fade, wipe")
        );
        assert_eq!(Curve::Linear.step(-1), Curve::Exp);
        assert_eq!(Curve::Exp.step(1), Curve::Linear);
    }
}
