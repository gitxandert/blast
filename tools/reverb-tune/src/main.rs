//! Looks for an orthogonal 8x8 feedback matrix whose reverb rings as evenly
//! as possible, and compares it with a Hadamard matrix.
//!
//! The idea is from Dal Santo, Prawda, Schlecht, Välimäki, "Feedback Delay
//! Network Optimization" (arXiv 2402.11216): make the magnitude response of
//! the loop flat. They train by gradient; 28 rotations are few enough for a
//! random descent.
//!
//! `cargo run --release` (about a minute).

use std::f64::consts::TAU;

const N: usize = 8;
type M = [[f64; N]; N];

/// The loop lengths at `size=1`, in ms (as in `kinds/reverb.rs`).
const LOOP_MS: [f64; N] = [80.3, 88.1, 96.7, 104.9, 115.3, 126.1, 137.9, 149.7];
const SR: f64 = 48_000.0;
const SIZES: [f64; 3] = [0.2, 0.7, 1.0];

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

fn lengths(size: f64) -> [f64; N] {
    LOOP_MS.map(|ms| (ms * 0.1f64.powf(1.0 - size) * SR / 1000.0).round())
}

fn hadamard() -> M {
    let mut m = [[0.0; N]; N];
    for (i, row) in m.iter_mut().enumerate() {
        for (j, v) in row.iter_mut().enumerate() {
            let sign = if (i & j).count_ones() % 2 == 0 {
                1.0
            } else {
                -1.0
            };
            *v = sign / (N as f64).sqrt();
        }
    }
    m
}

fn householder() -> M {
    let mut m = [[-2.0 / N as f64; N]; N];
    for (i, row) in m.iter_mut().enumerate() {
        row[i] += 1.0;
    }
    m
}

fn rotate(m: &mut M, i: usize, j: usize, a: f64) {
    let (s, c) = a.sin_cos();
    for k in 0..N {
        let (x, y) = (m[i][k], m[j][k]);
        m[i][k] = c * x - s * y;
        m[j][k] = s * x + c * y;
    }
}

/// |H| of the loop at each frequency (radians a sample): in on every line
/// with sign `b`, out with sign `c`, `t60` in seconds.
fn response(m: &M, len: &[f64; N], b: &[f64; N], c: &[f64; N], t60: f64, w: f64) -> f64 {
    // y = D(Ay + b): (D^-1 - A) y = b, out = c.y
    let mut a = [[(0.0f64, 0.0f64); N + 1]; N];
    for i in 0..N {
        let g = 10f64.powf(3.0 * len[i] / (t60 * SR));
        let (s, co) = (w * len[i]).sin_cos();
        for j in 0..N {
            a[i][j] = (-m[i][j], 0.0);
        }
        a[i][i].0 += g * co;
        a[i][i].1 += g * s;
        a[i][N] = (b[i], 0.0);
    }
    for p in 0..N {
        let best = (p..N)
            .max_by(|&x, &y| {
                let n = |i: usize| a[i][p].0.hypot(a[i][p].1);
                n(x).total_cmp(&n(y))
            })
            .unwrap();
        a.swap(p, best);
        let (pr, pi) = a[p][p];
        let d = pr * pr + pi * pi;
        let row = a[p];
        for r in a.iter_mut().skip(p + 1) {
            let (xr, xi) = r[p];
            let f = ((xr * pr + xi * pi) / d, (xi * pr - xr * pi) / d);
            for k in p..=N {
                r[k].0 -= f.0 * row[k].0 - f.1 * row[k].1;
                r[k].1 -= f.0 * row[k].1 + f.1 * row[k].0;
            }
        }
    }
    let mut y = [(0.0f64, 0.0f64); N];
    for p in (0..N).rev() {
        let (mut r, mut i) = a[p][N];
        for k in p + 1..N {
            r -= a[p][k].0 * y[k].0 - a[p][k].1 * y[k].1;
            i -= a[p][k].0 * y[k].1 + a[p][k].1 * y[k].0;
        }
        let (pr, pi) = a[p][p];
        let d = pr * pr + pi * pi;
        y[p] = ((r * pr + i * pi) / d, (i * pr - r * pi) / d);
    }
    let (r, i) = (0..N).fold((0.0, 0.0), |s, k| {
        (s.0 + c[k] * y[k].0, s.1 + c[k] * y[k].1)
    });
    r.hypot(i)
}

// the spread of the response in dB: 0 is flat
fn cost(m: &M, lens: &[[f64; N]; 3], b: &[f64; N], c: &[f64; N], w: &[f64]) -> f64 {
    lens.iter()
        .map(|len| {
            let db = |w: &f64| 20.0 * response(m, len, b, c, 4.0, *w).max(1e-9).log10();
            spread(&w.iter().map(db).collect::<Vec<_>>())
        })
        .sum::<f64>()
        / lens.len() as f64
}

fn spread(v: &[f64]) -> f64 {
    let mean = v.iter().sum::<f64>() / v.len() as f64;
    (v.iter().map(|x| (x - mean) * (x - mean)).sum::<f64>() / v.len() as f64).sqrt()
}

/// What is heard: the loop played for 3 s without decay, and the spread
/// of its spectrum in dB. Even noise gives 5.6; more means some pitches ring.
fn heard(m: &M, size: f64, wobble: f64, seed: u64, b: &[f64; N], c: &[f64; N]) -> f64 {
    let len = lengths(size);
    let n = (3.0 * SR) as usize;
    let cap = 16_384usize;
    let mut line = vec![[0.0f64; N]; cap];
    let mut out = vec![0.0f64; n];
    let mut rng = Rng(77 + 104_729 * seed);
    // each line's slow random path: from, to, phase, step
    let mut path: [[f64; 4]; N] = std::array::from_fn(|_| {
        [
            rng.next() * 2.0 - 1.0,
            rng.next() * 2.0 - 1.0,
            rng.next(),
            (0.3 + 1.2 * rng.next()) / SR,
        ]
    });
    for t in 0..n {
        let mut y = [0.0; N];
        for i in 0..N {
            let p = &mut path[i];
            p[2] += p[3];
            if p[2] >= 1.0 {
                *p = [
                    p[1],
                    rng.next() * 2.0 - 1.0,
                    0.0,
                    (0.3 + 1.2 * rng.next()) / SR,
                ];
            }
            let s = p[2] * p[2] * (3.0 - 2.0 * p[2]);
            let d = len[i] + wobble * 0.003 * SR * (p[0] + (p[1] - p[0]) * s);
            let (k, f) = (d as usize, d.fract());
            let at = |k: usize| if k <= t { line[(t - k) % cap][i] } else { 0.0 };
            let (xm, x0, x1, x2) = (at(k - 1), at(k), at(k + 1), at(k + 2));
            let (c1, c2) = (0.5 * (x1 - xm), xm - 2.5 * x0 + 2.0 * x1 - 0.5 * x2);
            let c3 = 0.5 * (x2 - xm) + 1.5 * (x0 - x1);
            y[i] = ((c3 * f + c2) * f + c1) * f + x0;
        }
        out[t] = (0..N).map(|i| c[i] * y[i]).sum();
        for i in 0..N {
            line[t % cap][i] = (0..N).map(|j| m[i][j] * y[j]).sum::<f64>();
            if t == 0 {
                line[0][i] += b[i];
            }
        }
    }
    // a Hann window over the last 2 s, at random frequencies up to 8 kHz
    // (the interpolation dulls what is above)
    let tail = &out[SR as usize..];
    let mut db = Vec::new();
    for _ in 0..1500 {
        let w = TAU * (100.0 + 7900.0 * rng.next()) / SR;
        let (ds, dc) = w.sin_cos();
        let (mut s, mut co, mut re, mut im) = (0.0, 1.0, 0.0, 0.0);
        for (k, x) in tail.iter().enumerate() {
            let win = 0.5 - 0.5 * (TAU * k as f64 / tail.len() as f64).cos();
            re += win * x * co;
            im += win * x * s;
            (s, co) = (s * dc + co * ds, co * dc - s * ds);
        }
        db.push(20.0 * re.hypot(im).max(1e-12).log10());
    }
    spread(&db)
}

fn descend(seed: u64, lens: &[[f64; N]; 3], b: &[f64; N], c: &[f64; N]) -> (f64, M) {
    let mut rng = Rng(seed);
    let mut m = hadamard();
    for i in 0..N {
        for j in i + 1..N {
            rotate(&mut m, i, j, (rng.next() - 0.5) * 3.0);
        }
    }
    let fresh = |rng: &mut Rng| -> Vec<f64> { (0..250).map(|_| TAU * 0.5 * rng.next()).collect() };
    let mut w = fresh(&mut rng);
    let mut best = cost(&m, lens, b, c, &w);
    let mut step = 0.5;
    for round in 0..3500 {
        if round % 250 == 249 {
            // other frequencies, so it doesn't learn these
            w = fresh(&mut rng);
            best = cost(&m, lens, b, c, &w);
            step *= 0.8;
        }
        let mut try_m = m;
        let i = (rng.next() * N as f64) as usize;
        let j = (i + 1 + (rng.next() * (N - 1) as f64) as usize) % N;
        rotate(&mut try_m, i, j, (rng.next() - 0.5) * 2.0 * step);
        let got = cost(&try_m, lens, b, c, &w);
        if got < best {
            (best, m) = (got, try_m);
        }
    }
    let check: Vec<f64> = (0..3000).map(|_| TAU * 0.5 * rng.next()).collect();
    (cost(&m, lens, b, c, &check), m)
}

fn main() {
    let lens = SIZES.map(lengths);
    let r = 1.0 / (N as f64).sqrt();
    let b: [f64; N] = [r, -r, r, r, -r, r, -r, -r];
    let c: [f64; N] = [r, r, -r, r, r, -r, -r, r];
    let (lens, b, c) = (&lens, &b, &c);
    let mut found: Vec<(f64, M)> = std::thread::scope(|s| {
        let runs: Vec<_> = (0..10u64)
            .map(|k| s.spawn(move || descend(0x9e37_79b9 + 7919 * k, lens, b, c)))
            .collect();
        runs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    let tuned = found[0].1;
    println!(
        "response spread of the runs, dB: {:.2?}",
        found.iter().map(|f| f.0).collect::<Vec<_>>()
    );
    let ms = [householder(), hadamard(), tuned];
    let mut rng = Rng(5);
    let w: Vec<f64> = (0..20_000).map(|_| TAU * 0.5 * rng.next()).collect();
    println!("\nspread of the still response, dB (less is better)");
    println!(
        "{:12} {:>10} {:>10} {:>10}",
        "", "householder", "hadamard", "tuned"
    );
    for (size, len) in SIZES.iter().zip(lens) {
        for t60 in [1.0, 4.0, 20.0] {
            let v = ms.map(|m| {
                let db = |w: &f64| 20.0 * response(&m, len, b, c, t60, *w).max(1e-9).log10();
                spread(&w.iter().map(db).collect::<Vec<_>>())
            });
            println!(
                "{size:.1} decay {t60:4} {:>10.2} {:>10.2} {:>10.2}",
                v[0], v[1], v[2]
            );
        }
    }
    println!("\nspread of what is heard, dB (even noise: 5.6; less is better)");
    println!(
        "{:12} {:>10} {:>10} {:>10}",
        "", "householder", "hadamard", "tuned"
    );
    // mean of 8 runs with other paths and frequencies, and the error of it
    std::thread::scope(|s| {
        let rows: Vec<_> = SIZES
            .iter()
            .map(|&size| {
                let runs: Vec<_> = (0..8u64)
                    .map(|k| {
                        let ms = &ms;
                        s.spawn(move || ms.map(|m| heard(&m, size, 0.3, k, b, c)))
                    })
                    .collect();
                (size, runs)
            })
            .collect();
        for (size, runs) in rows {
            let v: Vec<[f64; 3]> = runs.into_iter().map(|h| h.join().unwrap()).collect();
            let col = |i: usize| v.iter().map(|r| r[i]).collect::<Vec<_>>();
            let [x, y, z] = [0, 1, 2].map(|i| col(i).iter().sum::<f64>() / 8.0);
            let err = spread(&col(2)) / 7f64.sqrt();
            println!("{size:.1} wobble 0.3 {x:>10.2} {y:>10.2} {z:>10.2}  +-{err:.2}");
        }
    });
    println!("\ntuned:");
    for row in tuned {
        println!("    {:.6?},", row.map(|v| v as f32));
    }
}
