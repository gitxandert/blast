use super::tuning::*;
use crate::audio_processing::engine::glide::Curve;

// n equal steps of `period` cents, root at 0
pub(super) fn edo(n: usize, period: f32) -> Table {
    let steps: Vec<f32> = (1..n).map(|i| period * i as f32 / n as f32).collect();
    Table::new(&steps, period, 0.0)
}

fn near(a: f32, b: f32, tol: f32) {
    assert!((a - b).abs() <= tol, "{a} is not within {tol} of {b}");
}

#[test]
fn edo12_matches_midi() {
    let t = edo(12, 1200.0);
    for d in -24..=36 {
        near(t.cents(d as f32), d as f32 * 100.0, 1e-3);
    }
}

#[test]
fn edo19_period_degree() {
    let t = edo(19, 1200.0);
    near(t.cents(19.0), 1200.0, 1e-3);
    near(t.cents(1.0), 1200.0 / 19.0, 1e-3);
}

#[test]
fn ratio_fifth() {
    let fifth = 1200.0 * (1.5f64).log2() as f32;
    let t = Table::new(&[fifth], 1200.0, 0.0);
    near(t.cents(1.0), 701.955, 0.001);
    // two degrees a period
    assert_eq!(t.n, 2);
    near(t.cents(2.0), 1200.0, 1e-3);
    near(t.cents(3.0), 1200.0 + 701.955, 0.001);
}

#[test]
fn bohlen_pierce() {
    let period = 1200.0 * (3.0f64).log2() as f32;
    let t = edo(13, period);
    near(t.cents(13.0), 1901.955, 0.001);
}

#[test]
fn negative_and_fractional() {
    let t = edo(12, 1200.0);
    near(t.cents(-1.0), -100.0, 1e-3);
    near(t.cents(-12.0), -1200.0, 1e-3);
    near(t.cents(3.5), 350.0, 1e-3);
    near(t.cents(-0.5), -50.0, 1e-3);
    let t19 = edo(19, 1200.0);
    near(t19.cents(-19.0), -1200.0, 1e-3);
    // the last degree of a period runs on to the next root
    near(t19.cents(18.5), (18.5 / 19.0) * 1200.0, 1e-3);
}

#[test]
fn root_offsets_every_degree() {
    let mut t = edo(12, 1200.0);
    t.root = -300.0;
    near(t.cents(0.0), -300.0, 1e-3);
    near(t.cents(12.0), 900.0, 1e-3);
}

fn gliding(from: Table, to: Table, frames: u32) -> Tuning {
    let mut t = Tuning::at_rest(Box::new(from.clone()), Box::new(from));
    t.to = Box::new(to);
    t.left = frames;
    t.total = frames;
    t
}

#[test]
fn glide_linear() {
    let n = 400;
    let mut t = gliding(edo(12, 1200.0), edo(24, 1200.0), n);
    // a note held on degree 6: 600 c in 12-EDO, 300 c in 24-EDO
    let start = t.from.cents(6.0);
    near(start, 600.0, 1e-3);
    for (step, want) in [(n / 4, 525.0), (n / 4, 450.0), (n / 4, 375.0)] {
        for _ in 0..step {
            t.advance();
        }
        near(t.cents_now(6.0, start), want, 0.01);
    }
    for _ in 0..n / 4 {
        t.advance();
    }
    near(t.cents_now(6.0, start), 300.0, 1e-3);
    assert!(!t.gliding());
    assert_eq!(t.progress(), 1.0);
}

#[test]
fn restated_glide_no_jump() {
    let n = 400;
    let mut t = gliding(edo(12, 1200.0), edo(24, 1200.0), n);
    let mut from = t.from.cents(6.0);
    for _ in 0..n / 2 {
        t.advance();
    }
    let before = t.cents_now(6.0, from);
    near(before, 450.0, 0.01);
    // a second Set half-way: the voice starts from where it is
    from = before;
    let next = edo(19, 1200.0);
    t.from = std::mem::replace(&mut t.to, Box::new(next));
    t.left = n;
    t.total = n;
    near(t.cents_now(6.0, from), before, 1e-3);
    for _ in 0..n {
        t.advance();
    }
    near(t.cents_now(6.0, from), 6.0 * 1200.0 / 19.0, 1e-3);
}

#[test]
fn tuning_glide_takes_a_curve() {
    let n = 400;
    let mut t = gliding(edo(12, 1200.0), edo(24, 1200.0), n);
    t.curve = Curve::Out(3.0);
    // degree 6 goes from 600 c to 300 c; `out` is fast at first
    let start = t.from.cents(6.0);
    for _ in 0..n / 4 {
        t.advance();
    }
    let f = Curve::Out(3.0).at(0.25);
    near(t.cents_now(6.0, start), 600.0 + (300.0 - 600.0) * f, 0.01);
    assert!(t.progress() > 0.5);
    for _ in 0..3 * n / 4 {
        t.advance();
    }
    near(t.cents_now(6.0, start), 300.0, 1e-3);
    assert_eq!(t.progress(), 1.0);
}
