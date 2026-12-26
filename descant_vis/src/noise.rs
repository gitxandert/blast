//! Stateless noise: the same inputs always give the same value, so a frame
//! depends only on its beat, never on the frames drawn before it.

use std::sync::OnceLock;

/// A 64-bit hash of `a` and `b` (SplitMix64's finalizer over their mix).
pub fn mix(a: u64, b: u64) -> u64 {
    let mut z = a ^ b.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// A value in `[0, 1)` from `a` and `b`.
pub fn unit(a: u64, b: u64) -> f32 {
    // the top 24 bits: exactly representable in an f32
    (mix(a, b) >> 40) as f32 / (1u32 << 24) as f32
}

/// Smooth value noise in `[0, 1)`: random values on an integer lattice,
/// blended between lattice points with smoothstep weights.
pub fn value(seed: u64, x: f32, y: f32) -> f32 {
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (smoothstep(x - x0), smoothstep(y - y0));
    // negative coordinates wrap: only distinctness matters
    let (ix, iy) = (x0 as i64 as u64, y0 as i64 as u64);
    let at = |dx: u64, dy: u64| unit(mix(seed, ix.wrapping_add(dx)), iy.wrapping_add(dy));
    let top = lerp(at(0, 0), at(1, 0), fx);
    let bottom = lerp(at(0, 1), at(1, 1), fx);
    lerp(top, bottom, fy)
}

/// Like [`value`], but evenly spread: every value in `[0, 1)` is as likely
/// as any other. (Value noise bunches around 0.5 between lattice points.)
pub fn value_even(seed: u64, x: f32, y: f32) -> f32 {
    even_value(value(seed, x, y))
}

// value noise's distribution, as 256 equal-share quantiles measured once
fn even_value(v: f32) -> f32 {
    const STEPS: usize = 256;
    static QUANTILES: OnceLock<Vec<f32>> = OnceLock::new();
    let q = QUANTILES.get_or_init(|| {
        let mut samples: Vec<f32> = (0..1u64 << 16)
            .map(|i| value(0x5EED, unit(i, 1) * 4096.0, unit(i, 2) * 4096.0))
            .collect();
        samples.sort_by(f32::total_cmp);
        (0..=STEPS)
            .map(|k| samples[k * (samples.len() - 1) / STEPS])
            .collect()
    });
    let i = q.partition_point(|&x| x <= v);
    if i == 0 {
        return 0.0;
    }
    if i > STEPS {
        return BELOW_1;
    }
    let (lo, hi) = (q[i - 1], q[i]);
    let within = if hi > lo { (v - lo) / (hi - lo) } else { 0.0 };
    (((i - 1) as f32 + within) / STEPS as f32).min(BELOW_1)
}

// the largest f32 below 1
const BELOW_1: f32 = 1.0 - f32::EPSILON / 2.0;

/// `a` and `b` (each evenly spread over `[0, 1)`) mixed with `b`'s share
/// `w`, evenly spread again. A plain weighted sum bunches toward the middle
/// (its density is a trapezoid); this maps it through that trapezoid's CDF.
pub fn even_mix(a: f32, b: f32, w: f32) -> f32 {
    let w = w.clamp(0.0, 1.0);
    let z = a + (b - a) * w;
    let (lo, hi) = if w < 0.5 { (w, 1.0 - w) } else { (1.0 - w, w) };
    if lo <= 0.0 {
        return z;
    }
    let even = if z < lo {
        z * z / (2.0 * lo * hi)
    } else if z <= hi {
        (2.0 * z - lo) / (2.0 * hi)
    } else {
        1.0 - (1.0 - z) * (1.0 - z) / (2.0 * lo * hi)
    };
    even.clamp(0.0, BELOW_1)
}

/// `t * t * (3 - 2t)`: 0 and 1 at the ends, flat at both.
pub fn smoothstep(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_is_repeatable_and_in_range() {
        for i in 0..10_000 {
            let u = unit(42, i);
            assert!((0.0..1.0).contains(&u));
            assert_eq!(u, unit(42, i));
        }
        assert_ne!(unit(1, 5), unit(2, 5));
    }

    #[test]
    fn unit_is_roughly_uniform() {
        let n = 100_000;
        let below_half = (0..n).filter(|&i| unit(7, i) < 0.5).count();
        assert!((below_half as f64 / n as f64 - 0.5).abs() < 0.01);
    }

    // the share of `values` in each quarter of [0, 1)
    fn quarters(values: impl Iterator<Item = f32>) -> [f64; 4] {
        let mut counts = [0usize; 4];
        let mut n = 0;
        for v in values {
            assert!((0.0..1.0).contains(&v), "{v}");
            counts[((v * 4.0) as usize).min(3)] += 1;
            n += 1;
        }
        counts.map(|c| c as f64 / n as f64)
    }

    #[test]
    fn even_value_noise_is_evenly_spread() {
        let grid = (0..200).flat_map(|y| (0..300).map(move |x| (x, y)));
        let raw = quarters(
            grid.clone()
                .map(|(x, y)| value(9, x as f32 / 6.0, y as f32 / 6.0)),
        );
        // the raw noise bunches in the middle quarters
        assert!(raw[0] < 0.2 && raw[3] < 0.2, "{raw:?}");
        let even = quarters(grid.map(|(x, y)| value_even(9, x as f32 / 6.0, y as f32 / 6.0)));
        assert!(even.iter().all(|q| (q - 0.25).abs() < 0.03), "{even:?}");
    }

    #[test]
    fn even_mixes_stay_evenly_spread() {
        for w in [0.0, 0.1, 0.3, 0.5, 0.8, 1.0] {
            let mixed = (0..100_000).map(|i| even_mix(unit(1, i), unit(2, i), w));
            let q = quarters(mixed);
            assert!(q.iter().all(|q| (q - 0.25).abs() < 0.01), "w {w}: {q:?}");
        }
        assert_eq!(even_mix(0.3, 0.9, 0.0), 0.3);
        assert_eq!(even_mix(0.3, 0.9, 1.0), 0.9);
    }

    #[test]
    fn value_noise_matches_the_lattice_and_stays_in_range() {
        assert_eq!(value(3, 2.0, 5.0), unit(mix(3, 2), 5));
        for i in 0..1000 {
            let v = value(3, i as f32 * 0.37 - 50.0, i as f32 * 0.11);
            assert!((0.0..1.0).contains(&v));
        }
    }
}
