//! Glides (`over`): how a value gets from where it is to a target, and the
//! curve that shapes the way. Plain data, no allocation: the audio thread
//! steps these once per frame.

/// The shape of a glide: `at(t)` maps the progress `t` (0 to 1) to how far
/// along the value is. Every curve starts at 0, ends at 1 and rises, so a
/// glide still lands exactly on its target. `Copy` data: commands carry it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Curve {
    /// A straight line (today's glide).
    #[default]
    Lin,
    /// Slow start, fast end: `(e^(k·t) - 1) / (e^k - 1)`.
    Exp(f32),
    /// Fast start, slow end (the inverse of `Exp` at the same `k`).
    Log(f32),
    /// `t^k`: slow start.
    In(f32),
    /// `1 - (1 - t)^k`: slow end.
    Out(f32),
    /// `In` then `Out`, `k` each half: slow at both ends.
    InOut(f32),
    /// `(1 - cos πt) / 2`.
    Sine,
    /// Smoothstep, `3t² - 2t³`.
    Smooth,
    /// Smootherstep, `6t⁵ - 15t⁴ + 10t³`.
    Smoother,
    /// A logistic S rescaled to 0..1; steeper with `k`.
    S(f32),
}

/// What a curve word accepts: its default strength and range, or `None` for
/// a curve without a strength.
#[derive(Clone, Copy, Debug)]
pub struct CurveWord {
    pub word: &'static str,
    /// `(default, min, max)`
    pub strength: Option<(f32, f32, f32)>,
}

/// Every curve word, in the order `help over` lists them.
pub const CURVE_WORDS: &[CurveWord] = &[
    CurveWord {
        word: "lin",
        strength: None,
    },
    CurveWord {
        word: "exp",
        strength: Some((4.0, 0.1, 20.0)),
    },
    CurveWord {
        word: "log",
        strength: Some((4.0, 0.1, 20.0)),
    },
    CurveWord {
        word: "in",
        strength: Some((3.0, 1.0, 8.0)),
    },
    CurveWord {
        word: "out",
        strength: Some((3.0, 1.0, 8.0)),
    },
    CurveWord {
        word: "inout",
        strength: Some((3.0, 1.0, 8.0)),
    },
    CurveWord {
        word: "sine",
        strength: None,
    },
    CurveWord {
        word: "smooth",
        strength: None,
    },
    CurveWord {
        word: "smoother",
        strength: None,
    },
    CurveWord {
        word: "s",
        strength: Some((8.0, 1.0, 40.0)),
    },
];

/// Why a curve word and strength don't make a curve.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CurveError {
    UnknownWord,
    /// The curve takes no strength.
    NoStrength,
    /// The strength is outside `min..=max`.
    OutOfRange {
        min: f32,
        max: f32,
    },
}

impl Curve {
    /// The curve a word (and an optional strength) names.
    pub fn from_word(word: &str, strength: Option<f32>) -> Result<Curve, CurveError> {
        let entry = CURVE_WORDS
            .iter()
            .find(|c| c.word == word)
            .ok_or(CurveError::UnknownWord)?;
        let k = match (entry.strength, strength) {
            (None, None) => 0.0,
            (None, Some(_)) => return Err(CurveError::NoStrength),
            (Some((default, ..)), None) => default,
            (Some((_, min, max)), Some(k)) => {
                if !(min..=max).contains(&k) {
                    return Err(CurveError::OutOfRange { min, max });
                }
                k
            }
        };
        Ok(match word {
            "exp" => Curve::Exp(k),
            "log" => Curve::Log(k),
            "in" => Curve::In(k),
            "out" => Curve::Out(k),
            "inout" => Curve::InOut(k),
            "sine" => Curve::Sine,
            "smooth" => Curve::Smooth,
            "smoother" => Curve::Smoother,
            "s" => Curve::S(k),
            _ => Curve::Lin,
        })
    }

    /// The curve as written after `over`: empty for `lin`, else `exp(4)` or
    /// `sine`. Not for the audio thread.
    pub fn text(self) -> String {
        match self {
            Curve::Lin => String::new(),
            Curve::Exp(k) => format!("exp({k})"),
            Curve::Log(k) => format!("log({k})"),
            Curve::In(k) => format!("in({k})"),
            Curve::Out(k) => format!("out({k})"),
            Curve::InOut(k) => format!("inout({k})"),
            Curve::Sine => "sine".to_string(),
            Curve::Smooth => "smooth".to_string(),
            Curve::Smoother => "smoother".to_string(),
            Curve::S(k) => format!("s({k})"),
        }
    }

    /// How far along a glide is at progress `t`, 0 to 1 (`t` is clamped).
    /// Exactly 0 at 0 and exactly 1 at 1.
    pub fn at(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        if t == 0.0 || t == 1.0 || self == Curve::Lin {
            return t;
        }
        let y = match self {
            Curve::Lin => t,
            Curve::Exp(k) => ((k * t).exp() - 1.0) / (k.exp() - 1.0),
            Curve::Log(k) => (1.0 + (k.exp() - 1.0) * t).ln() / k,
            Curve::In(k) => t.powf(k),
            Curve::Out(k) => 1.0 - (1.0 - t).powf(k),
            Curve::InOut(k) => {
                if t < 0.5 {
                    0.5 * (2.0 * t).powf(k)
                } else {
                    1.0 - 0.5 * (2.0 * (1.0 - t)).powf(k)
                }
            }
            Curve::Sine => (1.0 - (std::f32::consts::PI * t).cos()) * 0.5,
            Curve::Smooth => t * t * (3.0 - 2.0 * t),
            Curve::Smoother => t * t * t * (t * (t * 6.0 - 15.0) + 10.0),
            Curve::S(k) => {
                let g = |x: f32| 1.0 / (1.0 + (-k * (x - 0.5)).exp());
                (g(t) - g(0.0)) / (g(1.0) - g(0.0))
            }
        };
        y.clamp(0.0, 1.0)
    }
}

/// A value on its way to a target (`over`): `frames` steps along a curve,
/// ending exactly on the target. Used by every glide (a voice's parameters,
/// effect and wave parameters, a group's gain, the seq-wide values and the
/// lfo's) and reusable for anything else that glides.
///
/// A straight line steps by adding a fixed amount to the current value
/// (`advance`), or interpolates from the start (`advance_exact`); both are
/// the arithmetic those glides always had, so a `lin` glide renders
/// bit-identically. Other curves interpolate from the start.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Glide {
    from: f32,
    to: f32,
    step: f32,
    pos: u32,
    len: u32,
    curve: Curve,
}

impl Glide {
    /// A glide at rest.
    pub const IDLE: Glide = Glide {
        from: 0.0,
        to: 0.0,
        step: 0.0,
        pos: 0,
        len: 0,
        curve: Curve::Lin,
    };

    /// Heads for `to` from `from` over `frames` (0 frames: at rest).
    pub fn set(&mut self, from: f32, to: f32, frames: u32, curve: Curve) {
        *self = Glide {
            from,
            to,
            step: if frames == 0 {
                0.0
            } else {
                (to - from) / frames as f32
            },
            pos: 0,
            len: frames,
            curve,
        };
    }

    /// Stops the glide where it is.
    pub fn stop(&mut self) {
        self.len = 0;
        self.pos = 0;
    }

    /// Whether a glide is in progress.
    pub fn running(&self) -> bool {
        self.pos < self.len
    }

    /// The target.
    pub fn target(&self) -> f32 {
        self.to
    }

    /// One frame, from the current value `cur`: a straight line adds its
    /// step; a curve interpolates from the start. The last frame lands
    /// exactly on the target. `cur` comes back when nothing glides.
    pub fn advance(&mut self, cur: f32) -> f32 {
        if !self.running() {
            return cur;
        }
        self.pos += 1;
        if self.pos == self.len {
            self.to
        } else if self.curve == Curve::Lin {
            cur + self.step
        } else {
            self.at_pos()
        }
    }

    /// One frame, interpolating from the start whatever the curve.
    pub fn advance_exact(&mut self, cur: f32) -> f32 {
        if !self.running() {
            return cur;
        }
        self.pos += 1;
        if self.pos == self.len {
            self.to
        } else {
            self.at_pos()
        }
    }

    fn at_pos(&self) -> f32 {
        let t = self.curve.at(self.pos as f32 / self.len as f32);
        self.from + (self.to - self.from) * t
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_curves() -> Vec<Curve> {
        let mut out = Vec::new();
        for c in CURVE_WORDS {
            match c.strength {
                None => out.push(Curve::from_word(c.word, None).unwrap()),
                Some((def, min, max)) => {
                    for k in [min, def, (min + max) / 2.0, max] {
                        out.push(Curve::from_word(c.word, Some(k)).unwrap());
                    }
                }
            }
        }
        out
    }

    #[test]
    fn curves_hit_both_ends_and_rise() {
        for c in all_curves() {
            assert_eq!(c.at(0.0), 0.0, "{c:?}");
            assert_eq!(c.at(1.0), 1.0, "{c:?}");
            let mut last = 0.0;
            for i in 0..=1000 {
                let y = c.at(i as f32 / 1000.0);
                assert!((0.0..=1.0).contains(&y), "{c:?} at {i}: {y}");
                assert!(y >= last - 1e-6, "{c:?} falls at {i}: {last} -> {y}");
                last = y;
            }
        }
    }

    #[test]
    fn log_is_the_inverse_of_exp() {
        for k in [0.5, 4.0, 12.0] {
            for i in 1..100 {
                let t = i as f32 / 100.0;
                let back = Curve::Log(k).at(Curve::Exp(k).at(t));
                assert!((back - t).abs() < 2e-3, "k {k} t {t}: {back}");
            }
        }
    }

    #[test]
    fn shapes_lean_the_way_they_are_named() {
        assert!(Curve::Exp(4.0).at(0.5) < 0.5);
        assert!(Curve::Log(4.0).at(0.5) > 0.5);
        assert!(Curve::In(3.0).at(0.5) < 0.5);
        assert!(Curve::Out(3.0).at(0.5) > 0.5);
        assert!((Curve::InOut(3.0).at(0.5) - 0.5).abs() < 1e-6);
        assert!((Curve::Sine.at(0.5) - 0.5).abs() < 1e-6);
        assert!((Curve::Smooth.at(0.5) - 0.5).abs() < 1e-6);
        assert!((Curve::S(8.0).at(0.5) - 0.5).abs() < 1e-5);
    }

    #[test]
    fn words_and_strengths() {
        assert_eq!(Curve::from_word("exp", None), Ok(Curve::Exp(4.0)));
        assert_eq!(Curve::from_word("out", Some(2.0)), Ok(Curve::Out(2.0)));
        assert_eq!(Curve::from_word("lin", None), Ok(Curve::Lin));
        assert_eq!(
            Curve::from_word("sine", Some(2.0)),
            Err(CurveError::NoStrength)
        );
        assert_eq!(
            Curve::from_word("in", Some(9.0)),
            Err(CurveError::OutOfRange { min: 1.0, max: 8.0 })
        );
        assert_eq!(
            Curve::from_word("wobble", None),
            Err(CurveError::UnknownWord)
        );
    }

    #[test]
    fn a_glide_lands_on_its_target() {
        for c in all_curves() {
            let mut g = Glide::IDLE;
            g.set(2.0, 10.0, 100, c);
            let mut v = 2.0;
            while g.running() {
                v = g.advance(v);
            }
            assert_eq!(v, 10.0, "{c:?}");
        }
    }

    // today's arithmetic: a running sum of one step, and an interpolation
    #[test]
    fn lin_glides_are_bit_identical() {
        let (from, to, n) = (0.3_f32, -1.7_f32, 1000_u32);
        let step = (to - from) / n as f32;
        let mut sum = Glide::IDLE;
        sum.set(from, to, n, Curve::Lin);
        let mut exact = Glide::IDLE;
        exact.set(from, to, n, Curve::Lin);
        let (mut v, mut want, mut ev) = (from, from, from);
        for i in 1..=n {
            v = sum.advance(v);
            want = if i == n { to } else { want + step };
            assert_eq!(v.to_bits(), want.to_bits(), "sum at {i}");
            ev = exact.advance_exact(ev);
            let line = if i == n {
                to
            } else {
                from + (to - from) * (i as f32 / n as f32)
            };
            assert_eq!(ev.to_bits(), line.to_bits(), "interp at {i}");
        }
    }
}
