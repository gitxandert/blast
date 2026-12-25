//! `loud`: an equal-loudness EQ. It applies the inverse of the ISO 226:2003
//! equal-loudness contour at `phon`, so every part of the spectrum sounds
//! about as loud: cuts where the ear is most sensitive (2-5 kHz), boosts
//! where it is least (the lows, 8-12 kHz), boosts capped at `max`.
//!
//! The curve is `C(f) = min(amount * (Lp(f, phon) - phon), max_db)`. A bank of
//! 12 biquads in series (a low shelf, ten bells, a high shelf) follows it. Its
//! band gains are the least-squares fit to `C` at 12 points: the interaction
//! matrix method (each band's dB response at each point, at a prototype gain,
//! divided by it; 24 points for 12 bands), its least-squares solver built
//! once per sample rate. Bands near Nyquist (centre above 0.4 of the sample
//! rate) and points above 0.45 of it are left out of the fit, so it stays
//! well-conditioned at every rate. The make-up (pink noise keeps its level)
//! is read off the fitted bank. Everything is fixed-size
//! arrays: refitting never allocates.

use super::biquad::{Biquad, Shape, coefs_db, gain_coefs};
use super::{Effect, FxCtx, FxSpec, FxType};
use crate::audio_processing::commands::lang::schema::{
    FX_GAIN, FX_MIX, SettingSpec, SettingType, setting,
};

const SETTINGS: &[SettingSpec] = &[
    setting(
        "phon",
        'p',
        SettingType::Number {
            min: 20.0,
            max: 90.0,
        },
        "60",
        "the listening level the correction is for, in phon: lower = more bass and treble lift",
        None,
    )
    .glides(),
    setting(
        "amount",
        'a',
        SettingType::Number { min: 0.0, max: 4.0 },
        "1",
        "how much of the correction is applied: 0 = none, 1 = all, up to 4 = four times as much (boosts still capped by `max`)",
        None,
    )
    .glides(),
    setting(
        "max",
        'x',
        SettingType::Number {
            min: 1.0,
            max: 16.0,
        },
        // 6 dB; defaults are plain numbers
        "1.9953",
        "the most the correction may boost, linear or decibels (12db); cuts are never limited",
        None,
    )
    .glides()
    .db(),
    FX_MIX,
    FX_GAIN,
];

/// Bands of the bank.
const N: usize = 14;

/// The bank's shape and centre, in order: shelf, ten bells (Q 1), shelf. A
/// shelf's `q` is its slope S = 1.
const BANDS: [(Shape, f64); N] = [
    (Shape::LowShelf, 40.0),
    (Shape::Peak, 63.0),
    (Shape::Peak, 125.0),
    (Shape::Peak, 250.0),
    (Shape::Peak, 500.0),
    (Shape::Peak, 1000.0),
    (Shape::Peak, 1600.0),
    (Shape::Peak, 2000.0),
    (Shape::Peak, 3150.0),
    (Shape::Peak, 4000.0),
    (Shape::Peak, 5000.0),
    (Shape::Peak, 8000.0),
    (Shape::Peak, 10_000.0),
    (Shape::HighShelf, 14_000.0),
];
const BAND_Q: f64 = 1.0;

/// Where the fit matches the curve: 25 Hz, each band's centre, 16 kHz, and
/// points between, so the fit is a least squares over more points than bands.
const K: usize = 25;
const POINTS: [f64; K] = [
    25.0, 40.0, 63.0, 90.0, 125.0, 180.0, 250.0, 350.0, 500.0, 700.0, 1000.0, 1250.0, 1600.0,
    2000.0, 2500.0, 3150.0, 4000.0, 5000.0, 6300.0, 8000.0, 10_000.0, 11_500.0, 13_000.0, 14_500.0,
    16_000.0,
];

/// How much the fit cares about the point at `f`: 1 kHz is the reference the
/// contour is relative to, so it is held tightest; the band centres count
/// more than the points between them.
fn weight(f: f64, sr: f64) -> f64 {
    if f > 0.45 * sr || f > 1.15 * top_band(sr) {
        // above what the sample rate can carry, or what the last band reaches
        // (it would only drag the bands below it): not fitted
        0.0
    } else if f == 1000.0 {
        10.0
    } else {
        1.0
    }
}

/// The centre of the highest band in the fit at `sr`.
fn top_band(sr: f64) -> f64 {
    (0..N)
        .filter(|&m| band_active(m, sr))
        .map(|m| BANDS[m].1)
        .fold(0.0, f64::max)
}

/// Whether band `m` is in the fit at `sr`: one whose centre is near Nyquist
/// is left out (gain 0), or the system is ill-conditioned.
fn band_active(m: usize, sr: f64) -> bool {
    BANDS[m].1 < 0.4 * sr
}

/// The prototype gain of the fit, and the band gain above which the make-up
/// is computed from the real response: a band's dB response is not linear in
/// its gain, and big boosts show it. (A second fit pass, rebuilding the matrix
/// at the found gains, was measured and dropped: it gained nothing within the
/// plan's bounds.)
const PROTO_DB: f64 = 12.0;
const BIG_GAIN_DB: f64 = 18.0;

/// Third-octave centres 20 Hz to 20 kHz: pink noise has equal power in each.
const THIRDS: [f64; 31] = [
    20.0, 25.0, 31.5, 40.0, 50.0, 63.0, 80.0, 100.0, 125.0, 160.0, 200.0, 250.0, 315.0, 400.0,
    500.0, 630.0, 800.0, 1000.0, 1250.0, 1600.0, 2000.0, 2500.0, 3150.0, 4000.0, 5000.0, 6300.0,
    8000.0, 10_000.0, 12_500.0, 16_000.0, 20_000.0,
];

/// ISO 226:2003 table 1: frequency, exponent `af`, magnitude `Lu` and
/// threshold `Tf`, at 20 Hz to 12.5 kHz (29 third-octave centres).
const ISO_F: [f64; 29] = [
    20.0, 25.0, 31.5, 40.0, 50.0, 63.0, 80.0, 100.0, 125.0, 160.0, 200.0, 250.0, 315.0, 400.0,
    500.0, 630.0, 800.0, 1000.0, 1250.0, 1600.0, 2000.0, 2500.0, 3150.0, 4000.0, 5000.0, 6300.0,
    8000.0, 10_000.0, 12_500.0,
];
const ISO_AF: [f64; 29] = [
    0.532, 0.506, 0.480, 0.455, 0.432, 0.409, 0.387, 0.367, 0.349, 0.330, 0.315, 0.301, 0.288,
    0.276, 0.267, 0.259, 0.253, 0.250, 0.246, 0.244, 0.243, 0.243, 0.243, 0.242, 0.242, 0.245,
    0.254, 0.271, 0.301,
];
const ISO_LU: [f64; 29] = [
    -31.6, -27.2, -23.0, -19.1, -15.9, -13.0, -10.3, -8.1, -6.2, -4.5, -3.1, -2.0, -1.1, -0.4, 0.0,
    0.3, 0.5, 0.0, -2.7, -4.1, -1.0, 1.7, 2.5, 1.2, -2.1, -7.1, -11.2, -10.7, -3.1,
];
const ISO_TF: [f64; 29] = [
    78.5, 68.7, 59.5, 51.1, 44.0, 37.5, 31.5, 26.5, 22.1, 17.9, 14.4, 11.4, 8.6, 6.2, 4.4, 3.0,
    2.2, 2.4, 3.5, 1.7, -1.3, -4.2, -6.0, -5.4, -1.5, 6.0, 12.6, 13.9, 12.3,
];

/// The SPL in dB that a tone at table entry `i` needs to sound as loud as
/// `phon` dB at 1 kHz (ISO 226:2003, equation 1).
fn iso_spl(i: usize, phon: f64) -> f64 {
    let af = ISO_AF[i];
    let a = 4.47e-3 * (10f64.powf(0.025 * phon) - 1.15)
        + (0.4 * 10f64.powf((ISO_TF[i] + ISO_LU[i]) / 10.0 - 9.0)).powf(af);
    10.0 / af * a.log10() - ISO_LU[i] + 94.0
}

/// `Lp - phon` at the 29 table frequencies: what an equaliser must do to even
/// out loudness at `phon`.
fn contour(phon: f64) -> [f64; 29] {
    let mut c = [0.0; 29];
    for (i, v) in c.iter_mut().enumerate() {
        *v = iso_spl(i, phon) - phon;
    }
    c
}

/// The contour at `f`: linear in dB over log frequency between table entries,
/// held at the ends.
fn contour_at(c: &[f64; 29], f: f64) -> f64 {
    if f <= ISO_F[0] {
        return c[0];
    }
    for i in 0..28 {
        if f <= ISO_F[i + 1] {
            let t = (f / ISO_F[i]).ln() / (ISO_F[i + 1] / ISO_F[i]).ln();
            return c[i] + t * (c[i + 1] - c[i]);
        }
    }
    c[28]
}

/// The correction `C(f)` in dB at `f` for the contour `c`.
fn correction_at(c: &[f64; 29], f: f64, amount: f64, max_db: f64) -> f64 {
    (amount * contour_at(c, f)).min(max_db)
}

/// The matrix of the fit: row `k` (point), column `m` (band): band `m`'s
/// response at point `k` in dB when it is set to `gp[m]`, divided by `gp[m]`.
fn matrix(sr: f64, gp: &[f64; N]) -> [[f64; N]; K] {
    let mut coefs = [[0.0; 5]; N];
    for (m, c) in coefs.iter_mut().enumerate() {
        *c = gain_coefs(BANDS[m].0, BANDS[m].1, BAND_Q, gp[m], sr);
    }
    let mut out = [[0.0; N]; K];
    for (k, row) in out.iter_mut().enumerate() {
        let f = POINTS[k].min(0.45 * sr);
        for (m, v) in row.iter_mut().enumerate() {
            if band_active(m, sr) {
                *v = coefs_db(&coefs[m], f, sr) / gp[m];
            }
        }
    }
    out
}

/// Gauss-Jordan inverse with partial pivoting; `None` if singular.
fn invert(m: &[[f64; N]; N]) -> Option<[[f64; N]; N]> {
    let mut a = [[0.0; 2 * N]; N];
    for i in 0..N {
        a[i][..N].copy_from_slice(&m[i]);
        a[i][N + i] = 1.0;
    }
    for c in 0..N {
        let mut p = c;
        for r in c + 1..N {
            if a[r][c].abs() > a[p][c].abs() {
                p = r;
            }
        }
        if a[p][c].abs() < 1e-12 {
            return None;
        }
        a.swap(c, p);
        let d = a[c][c];
        for v in a[c].iter_mut() {
            *v /= d;
        }
        for r in 0..N {
            if r != c {
                let k = a[r][c];
                if k != 0.0 {
                    let pivot = a[c];
                    for (v, p) in a[r].iter_mut().zip(pivot) {
                        *v -= k * p;
                    }
                }
            }
        }
    }
    let mut out = [[0.0; N]; N];
    for i in 0..N {
        out[i].copy_from_slice(&a[i][N..]);
    }
    Some(out)
}

/// The weighted least-squares solver `(MᵀWM)⁻¹MᵀW` of a matrix; `None` if singular.
fn solver(m: &[[f64; N]; K], sr: f64) -> Option<[[f64; K]; N]> {
    let mut ata = [[0.0; N]; N];
    for (i, row) in ata.iter_mut().enumerate() {
        for (j, v) in row.iter_mut().enumerate() {
            *v = m
                .iter()
                .zip(POINTS)
                .map(|(r, f)| weight(f, sr) * r[i] * r[j])
                .sum();
        }
        if !band_active(i, sr) {
            // a left-out band has no column: its gain is 0
            row[i] = 1.0;
        }
    }
    let inv = invert(&ata)?;
    let mut out = [[0.0; K]; N];
    for (i, row) in out.iter_mut().enumerate() {
        for (k, v) in row.iter_mut().enumerate() {
            *v = weight(POINTS[k], sr) * (0..N).map(|j| inv[i][j] * m[k][j]).sum::<f64>();
        }
    }
    Some(out)
}

fn mul(m: &[[f64; K]; N], v: &[f64; K]) -> [f64; N] {
    let mut out = [0.0; N];
    for (o, row) in out.iter_mut().zip(m) {
        *o = row.iter().zip(v).map(|(a, b)| a * b).sum();
    }
    out
}

/// The band gains in dB that follow the correction for the contour `c`,
/// `amount` and `max_db`, given the solver of the prototype matrix.
fn fit_gains(inv: &[[f64; K]; N], c: &[f64; 29], amount: f64, max_db: f64, sr: f64) -> [f64; N] {
    let mut target = [0.0; K];
    for (t, f) in target.iter_mut().zip(POINTS) {
        *t = correction_at(c, f, amount, max_db);
    }
    // a backstop: a band never needs to cut deeper or boost more than this
    // (the cap plus 6 dB), scaled with an amount above 1
    let a = amount.max(1.0);
    let clamp = |g: f64| g.clamp(-24.0 * a, max_db.max(0.0) + 6.0 * a);
    let mut gains = mul(inv, &target).map(clamp);
    // above 1 the bells go past where the one-step fit (made at the
    // prototype gain) holds: refine on the bank's real response
    if amount > 1.0 {
        let worst = |g: &[f64; N], miss: &mut [f64; K]| {
            let now = bank_at_points(g, sr);
            let mut w = 0.0f64;
            for k in 0..K {
                miss[k] = target[k] - now[k];
                w = w.max(miss[k].abs());
            }
            w
        };
        let mut miss = [0.0; K];
        let mut best = worst(&gains, &mut miss);
        // damped steps, kept only when the worst miss shrinks
        let mut damp = 0.7;
        for _ in 0..REFINE {
            let step = mul(inv, &miss);
            let mut next = gains;
            for (g, d) in next.iter_mut().zip(step) {
                *g = clamp(*g + damp * d);
            }
            let mut next_miss = [0.0; K];
            let w = worst(&next, &mut next_miss);
            if w < best {
                (gains, miss, best) = (next, next_miss, w);
            } else {
                damp *= 0.5;
            }
        }
    }
    gains
}

/// Refinement steps of a fit with `amount` above 1.
const REFINE: usize = 6;

/// The bank's response in dB at the fit's points, with band gains `gains`.
fn bank_at_points(gains: &[f64; N], sr: f64) -> [f64; K] {
    let mut out = [0.0; K];
    for m in (0..N).filter(|&m| band_active(m, sr)) {
        let c = gain_coefs(BANDS[m].0, BANDS[m].1, BAND_Q, gains[m], sr);
        for (o, f) in out.iter_mut().zip(POINTS) {
            *o += coefs_db(&c, f.min(0.45 * sr), sr);
        }
    }
    out
}

/// How many third-octave centres the sample rate carries.
fn thirds_below(sr: f64) -> usize {
    THIRDS.iter().filter(|&&f| f <= 0.45 * sr).count()
}

/// The per-band dB response per dB of gain at each third-octave centre (at
/// the prototype gain, like the fit).
fn makeup_matrix(sr: f64) -> [[f32; N]; 31] {
    let mut out = [[0.0; N]; 31];
    for (m, _) in BANDS
        .iter()
        .enumerate()
        .filter(|(m, _)| band_active(*m, sr))
    {
        let c = gain_coefs(BANDS[m].0, BANDS[m].1, BAND_Q, PROTO_DB, sr);
        for (row, &f) in out.iter_mut().zip(&THIRDS).take(thirds_below(sr)) {
            row[m] = (coefs_db(&c, f, sr) / PROTO_DB) as f32;
        }
    }
    out
}

/// The linear factor that keeps pink noise at its level: the reciprocal of
/// the root of the mean power gain of the bank (at `gains`) over the
/// third-octave centres, which carry equal power in pink noise.
fn makeup_for(sr: f64, pm: &[[f32; N]; 31], gains: &[f64; N]) -> f64 {
    let n = thirds_below(sr);
    let mean = pm[..n]
        .iter()
        .map(|row| {
            let db: f64 = row.iter().zip(gains).map(|(p, g)| f64::from(*p) * g).sum();
            10f64.powf(db / 10.0)
        })
        .sum::<f64>()
        / n as f64;
    1.0 / mean.sqrt()
}

/// The same from the bank's real response, for big gains, where the
/// linearisation at the prototype gain is off by a dB or two (only when a
/// band gain is above `BIG_GAIN_DB`, i.e. `max` above about 12 dB).
fn makeup_exact(sr: f64, gains: &[f64; N]) -> f64 {
    let mut coefs = [[0.0; 5]; N];
    for (m, c) in coefs.iter_mut().enumerate() {
        *c = gain_coefs(BANDS[m].0, BANDS[m].1, BAND_Q, gains[m], sr);
    }
    let n = thirds_below(sr);
    let mean = THIRDS[..n]
        .iter()
        .map(|&f| {
            let db: f64 = coefs.iter().map(|c| coefs_db(c, f, sr)).sum();
            10f64.powf(db / 10.0)
        })
        .sum::<f64>()
        / n as f64;
    1.0 / mean.sqrt()
}

/// The effect's memory: the bank, the inverse of its fit matrix, the sample
/// rate that was built for, what the bank was last fitted to, and the make-up.
#[derive(Clone, Copy, Debug)]
pub struct Loud {
    bank: [Biquad; N],
    inv: [[f32; K]; N],
    // dB per dB of each band at the third-octave centres, for the make-up
    pm: [[f32; N]; 31],
    sr: f32,
    // phon, amount, max; NaN = nothing fitted yet
    last: [f32; 3],
    // frames until the next refit may run
    wait: u32,
    makeup: f32,
}

/// Frames between refits while a setting moves.
const REFIT_EVERY: u32 = 32;

/// How many times longer a fit with `amount` above 1 waits.
const BIG_AMOUNT_SLOWER: u32 = 8;

impl Loud {
    fn build(&mut self, sr: f32) {
        self.sr = sr;
        self.pm = makeup_matrix(f64::from(sr));
        self.inv = match solver(&matrix(f64::from(sr), &[PROTO_DB; N]), f64::from(sr)) {
            Some(m) => m.map(|r| r.map(|v| v as f32)),
            // a sample rate the bank cannot fit: stay flat
            None => [[0.0; K]; N],
        };
        self.last = [f32::NAN; 3];
    }

    fn refit(&mut self, phon: f32, amount: f32, max: f32) {
        let sr = f64::from(self.sr);
        let c = contour(f64::from(phon));
        let max_db = 20.0 * f64::from(max).log10();
        let amount64 = f64::from(amount);
        let inv = self.inv.map(|r| r.map(f64::from));
        let gains = fit_gains(&inv, &c, amount64, max_db, sr);
        for (m, b) in self.bank.iter_mut().enumerate() {
            b.set_gain(
                BANDS[m].0,
                BANDS[m].1 as f32,
                BAND_Q as f32,
                gains[m] as f32,
                self.sr,
            );
        }
        self.makeup = if gains.iter().any(|g| g.abs() > BIG_GAIN_DB) {
            makeup_exact(sr, &gains)
        } else {
            makeup_for(sr, &self.pm, &gains)
        } as f32;
        self.last = [phon, amount, max];
        // a fit above amount 1 refines (about 35 times the work): while a
        // setting moves it refits a eighth as often
        self.wait = if amount > 1.0 {
            REFIT_EVERY * BIG_AMOUNT_SLOWER
        } else {
            REFIT_EVERY
        };
    }
}

impl Effect for Loud {
    const SPEC: &'static FxSpec = &FxSpec::new(
        FxType::Loud,
        "loud",
        "a loud",
        "an equal-loudness EQ: the inverse of the ISO 226 contour at `phon`, so every part of the spectrum sounds about as loud; boosts capped at `max`; pink noise keeps its level",
        &[],
        SETTINGS,
        &[],
    );

    fn new() -> Self {
        Self {
            bank: [Biquad::new(); N],
            inv: [[0.0; K]; N],
            pm: [[0.0; N]; 31],
            sr: 0.0,
            last: [f32::NAN; 3],
            wait: 0,
            makeup: 1.0,
        }
    }

    fn run(&mut self, _variant: u8, p: &[f32], frame: &mut [f32], ctx: &FxCtx) {
        let sr = ctx.sr;
        if sr != self.sr {
            self.build(sr);
        }
        self.wait = self.wait.saturating_sub(1);
        let now = [p[0], p[1], p[2]];
        if now != self.last && self.wait == 0 {
            self.refit(now[0], now[1], now[2]);
        }
        for (c, s) in frame.iter_mut().enumerate() {
            let mut x = *s;
            for b in self.bank.iter_mut() {
                x = b.run(c, x);
            }
            *s = x * self.makeup;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f32 = 48_000.0;

    fn bank_db(l: &Loud, f: f64) -> f64 {
        l.bank
            .iter()
            .map(|b| f64::from(b.response_db(f as f32, l.sr)))
            .sum()
    }

    // a fitted effect, the way `run` leaves it after its first frame
    fn fitted(phon: f32, amount: f32, max_db: f64) -> Loud {
        let mut l = Loud::new();
        l.build(SR);
        l.refit(phon, amount, 10f64.powf(max_db / 20.0) as f32);
        l
    }

    #[test]
    fn iso_table_pins() {
        let k = ISO_F.iter().position(|&f| f == 1000.0).unwrap();
        for phon in (20..=90).step_by(10) {
            let lp = iso_spl(k, f64::from(phon));
            assert!((lp - f64::from(phon)).abs() < 0.05, "{phon}: {lp}");
        }
        let at = |f: f64| iso_spl(ISO_F.iter().position(|&x| x == f).unwrap(), 40.0);
        assert!((at(100.0) - 64.4).abs() < 0.1, "{}", at(100.0));
        assert!((at(3150.0) - 35.6).abs() < 0.1, "{}", at(3150.0));
        // the 60-phon example of the plan (uncapped)
        let c = contour(60.0);
        for (f, want) in [
            (25.0, 44.0),
            (100.0, 19.0),
            (250.0, 7.5),
            (3150.0, -3.6),
            (10_000.0, 13.0),
        ] {
            let got = contour_at(&c, f);
            assert!((got - want).abs() < 1.0, "{f}: {got}");
        }
    }

    // the worst error of the bank against C(f), 24 points an octave from 25 Hz
    // to 16 kHz
    fn worst(l: &Loud, phon: f64, amount: f64, max_db: f64) -> (f64, f64) {
        let c = contour(phon);
        let mut worst = (0.0f64, 0.0);
        let mut f = 25.0f64;
        while f <= 16_000.0 {
            let e = bank_db(l, f) - correction_at(&c, f, amount, max_db);
            if e.abs() > worst.0.abs() {
                worst = (e, f);
            }
            f *= 2f64.powf(1.0 / 24.0);
        }
        worst
    }

    #[test]
    fn response_follows_the_curve() {
        let mut overall = 0.0f64;
        for phon in [40.0, 60.0, 80.0] {
            for max_db in [6.0, 12.0, 18.0, 24.0] {
                let l = fitted(phon as f32, 1.0, max_db);
                let (e, f) = worst(&l, phon, 1.0, max_db);
                // 24 dB is the setting's top: uncapped in practice
                let tol = if max_db >= 24.0 { 4.0 } else { 3.0 };
                assert!(
                    e.abs() <= tol,
                    "phon {phon} max {max_db}: {e:.2} dB at {f:.0} Hz"
                );
                overall = overall.max(e.abs());
                eprintln!("phon {phon} max {max_db} dB: worst {e:.2} dB at {f:.0} Hz");
            }
        }
        eprintln!("worst fit error over the plan's grid: {overall:.2} dB");
    }

    #[test]
    fn response_follows_a_partial_amount_and_extremes() {
        for phon in [20.0, 90.0] {
            for amount in [0.5, 1.0] {
                let l = fitted(phon as f32, amount, 18.0);
                let (e, f) = worst(&l, phon, f64::from(amount), 18.0);
                assert!(
                    e.abs() <= 3.0,
                    "phon {phon} amount {amount}: {e:.2} at {f:.0}"
                );
            }
        }
    }

    #[test]
    fn an_amount_above_1_scales_the_correction() {
        // the bank follows amount x C(f), capped at max, within a tolerance
        // that grows with the depth of the correction
        let mut worst_at = [0.0f64; 3];
        for phon in [20.0, 40.0, 60.0, 80.0, 90.0] {
            for (i, (amount, tol)) in [(2.0f32, 4.5), (3.0, 5.5), (4.0, 8.5)]
                .into_iter()
                .enumerate()
            {
                for max_db in [6.0, 12.0, 24.0] {
                    let l = fitted(phon as f32, amount, max_db);
                    let (e, f) = worst(&l, phon, f64::from(amount), max_db);
                    assert!(
                        e.abs() <= tol,
                        "phon {phon} amount {amount} max {max_db}: {e:.2} dB at {f:.0} Hz"
                    );
                    worst_at[i] = worst_at[i].max(e.abs());
                }
            }
        }
        eprintln!("worst fit error at amount 2, 3, 4: {worst_at:.2?} dB");
        // more amount: the sensitive region is cut deeper, the insensitive
        // one lifted more (up to max)
        let at = |amount: f32, f: f64| bank_db(&fitted(60.0, amount, 24.0), f);
        assert!(at(2.0, 3500.0) < at(1.0, 3500.0) - 2.0);
        assert!(at(4.0, 3500.0) < at(2.0, 3500.0) - 2.0);
        assert!(at(2.0, 100.0) > at(1.0, 100.0) + 3.0);
        assert!(at(2.0, 8000.0) > at(1.0, 8000.0) + 3.0);
    }

    #[test]
    fn an_amount_above_1_refits_an_eighth_as_often() {
        let mut l = Loud::new();
        l.build(SR);
        l.refit(60.0, 1.0, 1.9953);
        assert_eq!(l.wait, REFIT_EVERY);
        l.refit(60.0, 2.5, 1.9953);
        assert_eq!(l.wait, REFIT_EVERY * BIG_AMOUNT_SLOWER);
    }

    #[test]
    fn an_amount_up_to_1_fits_as_before() {
        // no refinement at 1 or below: the one-step fit
        let l = Loud::new();
        let mut l = l;
        l.build(SR);
        for amount in [0.0, 0.5, 1.0] {
            let c = contour(60.0);
            let inv = l.inv.map(|r| r.map(f64::from));
            let got = fit_gains(&inv, &c, amount, 6.0, f64::from(SR));
            let mut target = [0.0; K];
            for (t, f) in target.iter_mut().zip(POINTS) {
                *t = correction_at(&c, f, amount, 6.0);
            }
            let want = mul(&inv, &target).map(|g| g.clamp(-24.0, 12.0));
            assert_eq!(got, want, "amount {amount}");
        }
    }

    #[test]
    fn amount_zero_is_flat_with_no_makeup() {
        for phon in [20.0, 60.0, 90.0] {
            let l = fitted(phon, 0.0, 6.0);
            assert!((l.makeup - 1.0).abs() < 1e-6);
            let (e, _) = worst(&l, f64::from(phon), 0.0, 6.0);
            assert!(e.abs() < 0.1, "{e}");
        }
    }

    #[test]
    fn max_zero_db_never_boosts() {
        let l = fitted(40.0, 1.0, 0.0);
        let mut f = 25.0f64;
        while f <= 16_000.0 {
            assert!(bank_db(&l, f) < 0.5, "{f}: {}", bank_db(&l, f));
            f *= 2f64.powf(1.0 / 24.0);
        }
        assert!(bank_db(&l, 3150.0) < -2.0);
    }

    #[test]
    fn inverse_is_an_inverse() {
        let m = matrix(48_000.0, &[PROTO_DB; N]);
        let sol = solver(&m, 48_000.0).unwrap();
        // the solver times the matrix is the identity
        for (i, row) in sol.iter().enumerate() {
            for j in 0..N {
                let v: f64 = row.iter().zip(&m).map(|(s, r)| s * r[j]).sum();
                assert!((v - f64::from(u8::from(i == j))).abs() < 1e-9);
            }
        }
    }

    #[test]
    fn every_sample_rate_fits() {
        for sr in [
            8000.0f32, 11_025.0, 16_000.0, 22_050.0, 32_000.0, 44_100.0, 96_000.0,
        ] {
            let mut l = Loud::new();
            l.build(sr);
            assert!(l.inv.iter().flatten().any(|v| *v != 0.0), "sr {sr}: flat");
            let max_db = 20.0 * 1.9953f64.log10();
            l.refit(60.0, 1.0, 1.9953);
            let c = contour(60.0);
            let nyq = 0.45 * f64::from(sr);
            // a band can only shape what lies at or below the last one in
            // the fit (at 16 kHz that is 5 kHz, not 0.4 of the rate)
            let top = top_band(f64::from(sr));
            let mut f = 25.0f64;
            while f <= nyq {
                let got = bank_db(&l, f);
                // nothing runs away, anywhere the rate carries
                assert!(got <= max_db + 1.5 && got >= -10.0, "sr {sr}: {got} at {f}");
                if f <= top {
                    let e = got - correction_at(&c, f, 1.0, max_db);
                    assert!(e.abs() <= 3.0, "sr {sr}: {e} at {f}");
                }
                f *= 2f64.powf(1.0 / 12.0);
            }
            // a correction is applied: the cut around 3 kHz is there where
            // the rate carries it
            if 3150.0 < 0.4 * f64::from(sr) {
                assert!(bank_db(&l, 3150.0) < -2.0, "sr {sr}");
            }
            assert!(bank_db(&l, 100.0) > 3.0, "sr {sr}");
        }
    }

    // the bank's response at 100 Hz and 1 kHz, make-up included
    fn levels(l: &Loud) -> [f64; 2] {
        let m = 20.0 * f64::from(l.makeup).log10();
        [bank_db(l, 100.0) + m, bank_db(l, 1000.0) + m]
    }

    // runs `frames` frames with phon given by `phon_at`, and returns the levels
    // at each refit
    fn refit_levels(frames: usize, phon_at: impl Fn(usize) -> f32) -> Vec<[f64; 2]> {
        let mut l = Loud::new();
        let mut f = [0.0f32];
        let mut out = Vec::new();
        let mut last = [f32::NAN; 3];
        for i in 0..frames {
            l.run(
                0,
                &[phon_at(i), 1.0, 1.9953],
                &mut f,
                &FxCtx::new(SR, &[], 0),
            );
            if l.last != last {
                last = l.last;
                out.push(levels(&l));
            }
        }
        out
    }

    fn biggest_step(v: &[[f64; 2]]) -> f64 {
        v.windows(2)
            .flat_map(|w| [(w[1][0] - w[0][0]).abs(), (w[1][1] - w[0][1]).abs()])
            .fold(0.0, f64::max)
    }

    #[test]
    fn a_glide_steps_less_than_half_a_db_per_refit() {
        // phon 80 to 20 over 24000 frames (one beat at 120 bpm)
        let n = 24_000;
        let v = refit_levels(n + 64, |i| 80.0 - 60.0 * (i.min(n) as f32 / n as f32));
        assert!(v.len() > 700, "{}", v.len());
        let step = biggest_step(&v);
        eprintln!("biggest glide step: {step:.3} dB over {} refits", v.len());
        assert!(step <= 0.5, "{step}");
        // and the test can fail: a jump does step
        let jump = refit_levels(100, |i| if i < 40 { 80.0 } else { 20.0 });
        assert!(biggest_step(&jump) > 0.5, "{}", biggest_step(&jump));
    }

    // `run`'s defaults for the unrelated settings: phon, amount, max (dB)
    fn run_mono(l: &mut Loud, p: [f32; 3], x: &[f32]) -> Vec<f32> {
        x.iter()
            .map(|&v| {
                let mut f = [v];
                l.run(0, &p, &mut f, &FxCtx::new(SR, &[], 0));
                f[0]
            })
            .collect()
    }

    fn rms_db(x: &[f32]) -> f64 {
        let ms = x.iter().map(|v| f64::from(v * v)).sum::<f64>() / x.len() as f64;
        10.0 * ms.log10()
    }

    fn lin(db: f64) -> f32 {
        10f64.powf(db / 20.0) as f32
    }

    #[test]
    fn sines_settle_to_the_curve_plus_makeup() {
        let p = [60.0, 1.0, lin(6.0)];
        let c = contour(60.0);
        let mut probe = Loud::new();
        let mut f0 = [0.0f32];
        probe.run(0, &p, &mut f0, &FxCtx::new(SR, &[], 0));
        let up = f64::from(probe.makeup);
        for f in [100.0f64, 1000.0, 3150.0] {
            let mut l = Loud::new();
            let x: Vec<f32> = (0..48_000)
                .map(|i| (std::f64::consts::TAU * f * i as f64 / f64::from(SR)).sin() as f32)
                .collect();
            let y = run_mono(&mut l, p, &x);
            let got = rms_db(&y[24_000..]) - rms_db(&x[24_000..]);
            let want = correction_at(&c, f, 1.0, 6.0) + 20.0 * up.log10();
            assert!((got - want).abs() < 0.5, "{f} Hz: {got:.2} vs {want:.2}");
        }
    }

    // seeded pink noise: white through Kellet's filter
    fn pink(n: usize, seed: u64) -> Vec<f32> {
        let mut rng = crate::audio_processing::blast_rand::X128P::new(seed);
        let mut b = [0.0f32; 7];
        (0..n)
            .map(|_| {
                let w = rng.next_f32() * 2.0 - 1.0;
                b[0] = 0.99886 * b[0] + w * 0.055_517_9;
                b[1] = 0.99332 * b[1] + w * 0.075_075_9;
                b[2] = 0.96900 * b[2] + w * 0.153_852;
                b[3] = 0.86650 * b[3] + w * 0.310_485_6;
                b[4] = 0.55000 * b[4] + w * 0.532_952_2;
                b[5] = -0.7616 * b[5] - w * 0.016_898;
                let out = b[0] + b[1] + b[2] + b[3] + b[4] + b[5] + b[6] + w * 0.5362;
                b[6] = w * 0.115_926;
                out * 0.11
            })
            .collect()
    }

    // the band the make-up is defined over: 20 Hz to 20 kHz (a pink source
    // has power above 20 kHz that a boost there would add)
    fn band_limit(x: &[f32]) -> Vec<f32> {
        let mut bank = [Biquad::new(); 3];
        bank[0].set(Shape::Lowpass, 20_000.0, 0.5412, SR);
        bank[1].set(Shape::Lowpass, 20_000.0, 1.3066, SR);
        bank[2].set(Shape::Highpass, 20.0, std::f32::consts::FRAC_1_SQRT_2, SR);
        x.iter()
            .map(|&v| bank.iter_mut().fold(v, |a, b| b.run(0, a)))
            .collect()
    }

    #[test]
    fn pink_noise_keeps_its_level() {
        let x = band_limit(&pink(480_000, 5));
        for phon in [40.0f32, 60.0, 80.0] {
            for max_db in [6.0f64, 12.0] {
                let mut l = Loud::new();
                let y = run_mono(&mut l, [phon, 1.0, lin(max_db)], &x);
                let d = rms_db(&y[48_000..]) - rms_db(&x[48_000..]);
                assert!(d.abs() < 1.0, "phon {phon} max {max_db}: {d:.2} dB");
            }
        }
    }

    #[test]
    fn a_moving_setting_refits_at_most_every_32_frames() {
        let mut l = Loud::new();
        let mut f = [0.0f32];
        l.run(0, &[60.0, 1.0, 2.0], &mut f, &FxCtx::new(SR, &[], 0));
        assert_eq!(l.wait, REFIT_EVERY);
        let first = l.last;
        for i in 1..REFIT_EVERY {
            l.run(
                0,
                &[60.0 - i as f32, 1.0, 2.0],
                &mut f,
                &FxCtx::new(SR, &[], 0),
            );
            assert_eq!(l.last, first, "frame {i}");
        }
        l.run(0, &[20.0, 1.0, 2.0], &mut f, &FxCtx::new(SR, &[], 0));
        assert_eq!(l.last[0], 20.0);
    }

    // the make-up from the bank's real response, for comparison
    fn exact_makeup_db(l: &Loud) -> f64 {
        let n = thirds_below(f64::from(l.sr));
        let mean = THIRDS[..n]
            .iter()
            .map(|&f| 10f64.powf(bank_db(l, f) / 10.0))
            .sum::<f64>()
            / n as f64;
        -10.0 * mean.log10()
    }

    #[test]
    fn linearised_makeup_matches_the_bank() {
        let mut worst = 0.0f64;
        for phon in [20.0, 40.0, 60.0, 80.0, 90.0] {
            for max_db in [6.0, 12.0, 18.0, 24.0] {
                let l = fitted(phon, 1.0, max_db);
                let e = 20.0 * f64::from(l.makeup).log10() - exact_makeup_db(&l);
                eprintln!("makeup phon {phon} max {max_db}: {e:.3} dB");
                worst = worst.max(e.abs());
            }
        }
        assert!(worst < 0.3, "{worst}");
    }

    // `cargo test --release -- --ignored --nocapture loud_cost`
    #[test]
    #[ignore]
    fn loud_cost() {
        use std::time::Instant;
        let n = 2000u32;
        let t = Instant::now();
        let mut l = Loud::new();
        for _ in 0..n {
            l = std::hint::black_box(Loud::new());
            l.build(std::hint::black_box(SR));
        }
        eprintln!(
            "new+build: {:.1} us",
            t.elapsed().as_secs_f64() * 1e6 / f64::from(n)
        );
        for (name, amount, max) in [
            ("default max 6dB", 1.0, 1.9953f32),
            ("max 16 (24 dB)", 1.0, 16.0),
            ("amount 4, max 6dB", 4.0, 1.9953),
        ] {
            let t = Instant::now();
            for i in 0..n {
                l.refit(std::hint::black_box(20.0 + (i % 70) as f32), amount, max);
            }
            eprintln!(
                "refit {name}: {:.1} us",
                t.elapsed().as_secs_f64() * 1e6 / f64::from(n)
            );
        }
    }
}
