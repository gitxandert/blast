//! A glideable parameter, shared by effects and waves.

use super::glide::{Curve, Glide};

/// One parameter: its base value and the glide toward a new one (along a
/// curve, ending exactly on the target, as `VoiceState::set_param`).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Param {
    pub(crate) base: f32,
    glide: Glide,
    // changes whenever the parameter is set or starts a glide (`thenif`
    // compares it)
    pub(crate) generation: u32,
}

impl Param {
    pub(crate) const fn new(base: f32) -> Self {
        Self {
            base,
            glide: Glide::IDLE,
            generation: 0,
        }
    }

    // one frame of the glide; true while it has more
    pub(crate) fn advance(&mut self) -> bool {
        if !self.glide.running() {
            return false;
        }
        self.base = self.glide.advance(self.base);
        self.glide.running()
    }

    /// Sets the (already clamped) value `v`. With `frames > 0` it glides
    /// there along `curve` from where it is, replacing any glide in
    /// progress. Returns the frames the glide takes (0 if it jumped).
    pub(crate) fn set(&mut self, v: f32, frames: u32, curve: Curve) -> u32 {
        let generation = self.generation.wrapping_add(1);
        if frames == 0 {
            *self = Self::new(v);
            self.generation = generation;
            return 0;
        }
        let mut glide = Glide::IDLE;
        glide.set(self.base, v, frames, curve);
        *self = Self {
            base: self.base,
            glide,
            generation,
        };
        frames
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // the arithmetic `Param` and the voice's ramp always had: a running sum
    // of one step, landing exactly on the target
    #[test]
    fn lin_glides_are_bit_identical() {
        let (from, to, n) = (440.0_f32, 1234.5_f32, 1000_u32);
        let step = (to - from) / n as f32;
        let mut p = Param::new(from);
        assert_eq!(p.set(to, n, Curve::Lin), n);
        let mut want = from;
        for i in 1..=n {
            let more = p.advance();
            want = if i == n { to } else { want + step };
            assert_eq!(p.base.to_bits(), want.to_bits(), "frame {i}");
            assert_eq!(more, i < n);
        }
    }

    #[test]
    fn a_curved_glide_follows_its_curve() {
        let (from, to, n) = (100.0_f32, 5000.0_f32, 400_u32);
        let curve = Curve::Exp(4.0);
        let mut p = Param::new(from);
        p.set(to, n, curve);
        for i in 1..=n {
            p.advance();
            if [100, 200, 300].contains(&i) {
                let want = from + (to - from) * curve.at(i as f32 / n as f32);
                assert_eq!(p.base, want, "frame {i}");
            }
        }
        assert_eq!(p.base, to);
        // exp starts slow: a quarter in, it is well under a quarter of the way
        let mut q = Param::new(from);
        q.set(to, n, curve);
        for _ in 0..100 {
            q.advance();
        }
        assert!(q.base < from + (to - from) * 0.1, "{}", q.base);
    }
}
