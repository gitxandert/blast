//! How loud an export came out: its highest sample, and its loudness over
//! the whole length after ITU-R BS.1770-4 (K-weighting, blocks of 400 ms
//! every 100 ms, the two gates). Every channel counts the same.

// a biquad in direct form 2, transposed
#[derive(Clone, Copy, Default)]
struct Section {
    b: [f64; 3],
    a: [f64; 2],
    z: [f64; 2],
}

impl Section {
    fn run(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

// the standard gives both filters at 48 kHz; these are the analogue ones
// behind them, for any rate (as libebur128 has them)
fn k_weighting(rate: f64) -> [Section; 2] {
    let parts = |f0: f64, q: f64| {
        let k = (std::f64::consts::PI * f0 / rate).tan();
        let a0 = 1.0 + k / q + k * k;
        let a = [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0];
        (k, a0, a)
    };
    let q = 0.707_175_236_955_419_6;
    let (k, a0, a) = parts(1_681.974_450_955_533, q);
    let high = 10f64.powf(3.999_843_853_973_347 / 20.0);
    let band = high.powf(0.499_666_774_154_541_6);
    let shelf = Section {
        b: [
            (high + band * k / q + k * k) / a0,
            2.0 * (k * k - high) / a0,
            (high - band * k / q + k * k) / a0,
        ],
        a,
        z: [0.0; 2],
    };
    let (_, _, a) = parts(38.135_470_876_024_44, 0.500_327_037_323_877_3);
    let low = Section {
        b: [1.0, -2.0, 1.0],
        a,
        z: [0.0; 2],
    };
    [shelf, low]
}

/// Listens to what is written.
pub(super) struct Meter {
    filters: Vec<[Section; 2]>,
    // frames in 100 ms, and so far in this one
    step: usize,
    at: usize,
    // the energy of this 100 ms, and of every one before
    now: f64,
    steps: Vec<f64>,
    peak: f32,
}

impl Meter {
    pub(super) fn new(rate: u32, channels: usize) -> Self {
        Self {
            filters: vec![k_weighting(f64::from(rate)); channels],
            step: (rate as usize / 10).max(1),
            at: 0,
            now: 0.0,
            steps: Vec::new(),
            peak: 0.0,
        }
    }

    /// Takes whole interleaved frames.
    pub(super) fn hear(&mut self, samples: &[f32]) {
        for frame in samples.chunks_exact(self.filters.len()) {
            for (x, [shelf, low]) in frame.iter().zip(&mut self.filters) {
                self.peak = self.peak.max(x.abs());
                let y = low.run(shelf.run(f64::from(*x)));
                self.now += y * y;
            }
            self.at += 1;
            if self.at == self.step {
                self.steps.push(self.now);
                (self.at, self.now) = (0, 0.0);
            }
        }
    }

    /// The highest sample, 1 being 0 dBFS.
    pub(super) fn peak(&self) -> f32 {
        self.peak
    }

    /// In LUFS; none under 400 ms or when it never gets over -70.
    pub(super) fn loudness(&self) -> Option<f64> {
        let lufs = |power: f64| -0.691 + 10.0 * power.log10();
        let mean = |over: f64, blocks: &[f64]| {
            let loud: Vec<f64> = blocks.iter().copied().filter(|p| *p > over).collect();
            (!loud.is_empty()).then(|| loud.iter().sum::<f64>() / loud.len() as f64)
        };
        let blocks: Vec<f64> = self
            .steps
            .windows(4)
            .map(|w| w.iter().sum::<f64>() / (4 * self.step) as f64)
            .collect();
        let quiet = 10f64.powf((-70.0 + 0.691) / 10.0);
        let first = mean(quiet, &blocks)?;
        mean(quiet.max(first / 10.0), &blocks).map(lufs)
    }
}
