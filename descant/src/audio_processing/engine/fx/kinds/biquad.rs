//! A biquad filter (RBJ cookbook), transposed direct form II, one memory per
//! channel.

use crate::audio_processing::engine::voice::MAX_VOICE_CHANNELS;

/// Which response the coefficients give.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Lowpass,
    Highpass,
    /// Constant 0 dB peak.
    Bandpass,
    Notch,
    /// A bell of `gain_db` at the centre (RBJ `peakingEQ`); see `set_gain`.
    Peak,
    /// Boosts or cuts everything below the corner by `gain_db`.
    LowShelf,
    /// Boosts or cuts everything above the corner by `gain_db`.
    HighShelf,
}

/// The normalised coefficients `[b0, b1, b2, a1, a2]` of a shape with a gain.
/// For the shelves `q` is the shelf slope S (1 is the steepest without
/// overshoot). Computed in `f64`; the cutoff is kept below 0.45 of `sr`.
pub fn gain_coefs(shape: Shape, f0: f64, q: f64, gain_db: f64, sr: f64) -> [f64; 5] {
    let f0 = f0.clamp(1.0, 0.45 * sr);
    let a = 10f64.powf(gain_db / 40.0);
    let w0 = std::f64::consts::TAU * f0 / sr;
    let (sin, cos) = w0.sin_cos();
    let (b, d) = match shape {
        Shape::LowShelf | Shape::HighShelf => {
            let s = q.max(0.01);
            let alpha = sin / 2.0 * ((a + 1.0 / a) * (1.0 / s - 1.0) + 2.0).max(0.0).sqrt();
            let sa = 2.0 * a.sqrt() * alpha;
            if shape == Shape::LowShelf {
                (
                    [
                        a * ((a + 1.0) - (a - 1.0) * cos + sa),
                        2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
                        a * ((a + 1.0) - (a - 1.0) * cos - sa),
                    ],
                    [
                        (a + 1.0) + (a - 1.0) * cos + sa,
                        -2.0 * ((a - 1.0) + (a + 1.0) * cos),
                        (a + 1.0) + (a - 1.0) * cos - sa,
                    ],
                )
            } else {
                (
                    [
                        a * ((a + 1.0) + (a - 1.0) * cos + sa),
                        -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
                        a * ((a + 1.0) + (a - 1.0) * cos - sa),
                    ],
                    [
                        (a + 1.0) - (a - 1.0) * cos + sa,
                        2.0 * ((a - 1.0) - (a + 1.0) * cos),
                        (a + 1.0) - (a - 1.0) * cos - sa,
                    ],
                )
            }
        }
        // Peak, and the shapes that have no gain (flat)
        _ => {
            let alpha = sin / (2.0 * q.max(0.01));
            (
                [1.0 + alpha * a, -2.0 * cos, 1.0 - alpha * a],
                [1.0 + alpha / a, -2.0 * cos, 1.0 - alpha / a],
            )
        }
    };
    [
        b[0] / d[0],
        b[1] / d[0],
        b[2] / d[0],
        d[1] / d[0],
        d[2] / d[0],
    ]
}

/// The magnitude in dB of coefficients `[b0, b1, b2, a1, a2]` at `f` Hz.
pub fn coefs_db(c: &[f64; 5], f: f64, sr: f64) -> f64 {
    let w = std::f64::consts::TAU * f / sr;
    let (c1, c2) = (w.cos(), (2.0 * w).cos());
    // |b0 + b1 z + b2 z²|² on the unit circle, with z = e^-jw
    let num = c[0] * c[0]
        + c[1] * c[1]
        + c[2] * c[2]
        + 2.0 * (c[0] * c[1] + c[1] * c[2]) * c1
        + 2.0 * c[0] * c[2] * c2;
    let den = 1.0 + c[3] * c[3] + c[4] * c[4] + 2.0 * (c[3] + c[3] * c[4]) * c1 + 2.0 * c[4] * c2;
    10.0 * (num.max(1e-300) / den.max(1e-300)).log10()
}

/// A filter's coefficients and per-channel memory.
#[derive(Clone, Copy, Debug)]
pub struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: [f32; MAX_VOICE_CHANNELS],
    z2: [f32; MAX_VOICE_CHANNELS],
}

impl Biquad {
    /// A filter that passes its input until `set` gives it a response.
    pub const fn new() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1: [0.0; MAX_VOICE_CHANNELS],
            z2: [0.0; MAX_VOICE_CHANNELS],
        }
    }

    /// Computes the coefficients for `shape` at `cutoff` Hz and `q`, for
    /// sample rate `sr`. The cutoff is kept below 0.45 of the sample rate.
    pub fn set(&mut self, shape: Shape, cutoff: f32, q: f32, sr: f32) {
        if matches!(shape, Shape::Peak | Shape::LowShelf | Shape::HighShelf) {
            return self.set_gain(shape, cutoff, q, 0.0, sr);
        }
        let cutoff = cutoff.clamp(1.0, 0.45 * sr);
        let w0 = std::f32::consts::TAU * cutoff / sr;
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * q.max(0.01));
        let (b0, b1, b2) = match shape {
            Shape::Lowpass => ((1.0 - cos) * 0.5, 1.0 - cos, (1.0 - cos) * 0.5),
            Shape::Highpass => ((1.0 + cos) * 0.5, -(1.0 + cos), (1.0 + cos) * 0.5),
            Shape::Bandpass => (alpha, 0.0, -alpha),
            Shape::Notch => (1.0, -2.0 * cos, 1.0),
            // handled above
            Shape::Peak | Shape::LowShelf | Shape::HighShelf => (1.0, 0.0, 0.0),
        };
        let a0 = 1.0 + alpha;
        self.b0 = b0 / a0;
        self.b1 = b1 / a0;
        self.b2 = b2 / a0;
        self.a1 = -2.0 * cos / a0;
        self.a2 = (1.0 - alpha) / a0;
    }

    /// Computes the coefficients of a `Peak`, `LowShelf` or `HighShelf` of
    /// `gain_db` at `f0` Hz (`q` is the slope S of a shelf). The memory is
    /// kept, so the gain can move while audio runs.
    pub fn set_gain(&mut self, shape: Shape, f0: f32, q: f32, gain_db: f32, sr: f32) {
        let c = gain_coefs(
            shape,
            f64::from(f0),
            f64::from(q),
            f64::from(gain_db),
            f64::from(sr),
        );
        self.b0 = c[0] as f32;
        self.b1 = c[1] as f32;
        self.b2 = c[2] as f32;
        self.a1 = c[3] as f32;
        self.a2 = c[4] as f32;
    }

    /// The magnitude of the current coefficients at `f` Hz, in dB.
    #[cfg(test)]
    pub fn response_db(&self, f: f32, sr: f32) -> f32 {
        let c = [self.b0, self.b1, self.b2, self.a1, self.a2].map(f64::from);
        coefs_db(&c, f64::from(f), f64::from(sr)) as f32
    }

    /// Filters one sample of channel `c` (below `MAX_VOICE_CHANNELS`).
    /// Memory that has decayed below `TINY` is set to 0, so a silent tail
    /// never turns subnormal (slow on x86).
    #[inline]
    pub fn run(&mut self, c: usize, x: f32) -> f32 {
        let y = self.b0 * x + self.z1[c];
        self.z1[c] = flush(self.b1 * x - self.a1 * y + self.z2[c]);
        self.z2[c] = flush(self.b2 * x - self.a2 * y);
        y
    }
}

/// Below this a filter's memory is 0: about -300 dBFS, far under hearing,
/// and far above `f32::MIN_POSITIVE` (1.2e-38), where subnormals begin.
const TINY: f32 = 1e-15;

#[inline]
fn flush(z: f32) -> f32 {
    if z.abs() < TINY { 0.0 } else { z }
}

impl Default for Biquad {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The recurrence `run` had before the flush.
    fn plain(b: &mut Biquad, x: f32) -> f32 {
        let y = b.b0 * x + b.z1[0];
        b.z1[0] = b.b1 * x - b.a1 * y + b.z2[0];
        b.z2[0] = b.b2 * x - b.a2 * y;
        y
    }

    #[test]
    fn a_silent_tail_never_goes_subnormal() {
        let mut plain_subnormal = false;
        for (shape, f0, q) in [
            (Shape::Lowpass, 2000.0, 0.7),
            (Shape::Highpass, 300.0, 2.0),
            (Shape::Bandpass, 1000.0, 8.0),
            (Shape::Notch, 50.0, 0.5),
            (Shape::Peak, 40.0, 4.0),
            (Shape::LowShelf, 30.0, 1.0),
        ] {
            let mut b = Biquad::new();
            if matches!(shape, Shape::Peak | Shape::LowShelf) {
                b.set_gain(shape, f0, q, 12.0, 48_000.0);
            } else {
                b.set(shape, f0, q, 48_000.0);
            }
            let mut p = b;
            // a tone: the flush changes nothing while the signal is loud
            for i in 0..4800 {
                let x = (i as f32 * 0.05).sin() * 0.5;
                assert_eq!(
                    b.run(0, x).to_bits(),
                    plain(&mut p, x).to_bits(),
                    "{shape:?} frame {i}"
                );
            }
            // then 10 s of silence: the memory never turns subnormal and ends
            // at 0 or under -200 dBFS (rounding can hold a pole pair in a
            // tiny limit cycle, but a normal float costs nothing extra)
            for i in 0..480_000 {
                b.run(0, 0.0);
                plain(&mut p, 0.0);
                for z in [b.z1[0], b.z2[0]] {
                    assert!(z == 0.0 || z.is_normal(), "{shape:?}: subnormal at {i}");
                }
                plain_subnormal |= [p.z1[0], p.z2[0]].iter().any(|z| z.is_subnormal());
            }
            for z in [b.z1[0], b.z2[0]] {
                assert!(
                    z.abs() < 1e-10,
                    "{shape:?}: memory still {z:e} after 10 s of silence"
                );
            }
        }
        // the check can fail: without the flush, a tail does go subnormal
        assert!(plain_subnormal, "no shape's unflushed tail went subnormal");
    }
}
