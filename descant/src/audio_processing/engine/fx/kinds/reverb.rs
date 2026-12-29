//! `reverb`: a big artificial space in a line made on the command thread.
//!
//! Eight channels run inside. The input goes through a gap (`pre`), then four
//! diffusion steps that turn one click into thousands (each: eight short
//! delays, then all of them mixed), then a loop of eight longer delays that
//! feed each other through an orthogonal matrix. The structure is from
//! Geraint Luff's article "Let's Write A Reverb" (Signalsmith Audio, 2021);
//! the matrix is tuned so that no pitch rings out (`tools/reverb-tune`).
//!
//! Every path of `n` frames fades by what `n` frames take off, in the
//! diffusion too, so `decay` is the same at any `size`.
//!
//! Nothing here ever walks the line: `valid` is the number of frames written
//! since the last clear, and a read further back than that is silence.

use super::{Effect, FxCtx, FxMemory, FxSpec, FxType};
use crate::audio_processing::commands::lang::schema::{
    FX_GAIN, FX_MIX, SettingSpec, SettingType, UNIT, setting,
};
use crate::audio_processing::engine::voice::MAX_VOICE_CHANNELS;

const SETTINGS: &[SettingSpec] = &[
    setting(
        "size",
        's',
        UNIT,
        "0.7",
        "how big the space is, from a cupboard to a hall. It moves smoothly, up to about 5 seconds for a sudden change, and what rings slides in pitch: down as it grows, up as it shrinks",
        None,
    )
    .glides(),
    setting(
        "decay",
        'd',
        SettingType::Number {
            min: 100.0,
            max: 60_000.0,
        },
        "4000",
        "the time to fade by 60 dB, 100ms..60s (ms or s, a bare number is ms)",
        None,
    )
    .glides()
    .ms(),
    setting(
        "tone",
        'o',
        SettingType::Number {
            min: 200.0,
            max: 20_000.0,
        },
        "6000",
        "highs above it die four times as fast, in Hz as a plain number; 20000 is off",
        None,
    )
    .glides(),
    setting(
        "wobble",
        'w',
        UNIT,
        "0.3",
        "the space drifts slowly: 0 is still, 1 is a thick chorus",
        None,
    )
    .glides(),
    setting(
        "pre",
        'p',
        SettingType::Number {
            min: 0.0,
            max: 250.0,
        },
        "10",
        "the gap before the reverb, 0..250ms",
        None,
    )
    .glides()
    .ms(),
    FX_MIX_REVERB,
    FX_GAIN,
];

// `mix` as every effect, but mostly dry by default
const FX_MIX_REVERB: SettingSpec = SettingSpec {
    default: "0.3",
    ..FX_MIX
};

/// The channels inside.
const N: usize = 8;
/// The diffusion steps, and how long each is at `size=1`, in ms.
const STEPS: usize = 4;
const STEP_MS: [f32; STEPS] = [20.0, 40.0, 75.0, 150.0];
/// Where each channel's delay sits in its eighth of a step.
const PLACE: [[f32; N]; STEPS] = [
    [0.21, 0.68, 0.37, 0.83, 0.12, 0.55, 0.29, 0.91],
    [0.73, 0.18, 0.59, 0.34, 0.88, 0.07, 0.64, 0.42],
    [0.11, 0.79, 0.46, 0.93, 0.27, 0.61, 0.05, 0.70],
    [0.52, 0.31, 0.86, 0.14, 0.67, 0.39, 0.95, 0.23],
];
/// Which channel goes where after a step's delays, and its sign.
const TO: [[usize; N]; STEPS] = [
    [3, 6, 0, 5, 1, 7, 4, 2],
    [5, 2, 7, 0, 6, 3, 1, 4],
    [1, 4, 6, 2, 7, 0, 5, 3],
    [6, 0, 3, 7, 2, 4, 1, 5],
];
const SIGN: [[f32; N]; STEPS] = [
    [1.0, -1.0, 1.0, 1.0, -1.0, 1.0, -1.0, -1.0],
    [-1.0, 1.0, 1.0, -1.0, 1.0, -1.0, 1.0, -1.0],
    [1.0, 1.0, -1.0, -1.0, -1.0, 1.0, 1.0, -1.0],
    [-1.0, 1.0, -1.0, 1.0, 1.0, -1.0, -1.0, 1.0],
];
/// The loop's delays at `size=1`, in ms.
const LOOP_MS: [f32; N] = [80.3, 88.1, 96.7, 104.9, 115.3, 126.1, 137.9, 149.7];
/// The loop's matrix, found by `tools/reverb-tune` for these delays.
const MATRIX: [[f32; N]; N] = [
    [
        -0.185118, -0.070976, 0.112742, -0.201992, 0.117235, -0.338156, -0.835650, -0.284214,
    ],
    [
        -0.096293, -0.539947, 0.543380, 0.304068, 0.214826, 0.326600, -0.159198, 0.365108,
    ],
    [
        0.097036, -0.325099, -0.238655, -0.507032, 0.236375, -0.404039, 0.093975, 0.585581,
    ],
    [
        0.529756, 0.347854, 0.678146, -0.083528, -0.046139, -0.343639, 0.070284, 0.079632,
    ],
    [
        -0.360988, 0.450909, 0.209086, -0.464512, 0.499924, 0.385207, 0.081425, 0.044080,
    ],
    [
        -0.426444, -0.357185, 0.357771, -0.366715, -0.380559, -0.168715, 0.386873, -0.324229,
    ],
    [
        0.017864, 0.145632, 0.004781, -0.314467, -0.686832, 0.378922, -0.324856, 0.398382,
    ],
    [
        0.594909, -0.353014, -0.058729, -0.391845, 0.124966, 0.420972, -0.027231, -0.413397,
    ],
];
/// The signs the eight channels are heard with.
const OUT: [f32; N] = [1.0, 1.0, -1.0, 1.0, 1.0, -1.0, -1.0, 1.0];

/// The longest `pre`, and the most `wobble` moves a loop delay, in ms.
const PRE_MS: f32 = 250.0;
const WOBBLE_MS: f32 = 3.0;
/// The scale of every length at `size=0`.
const SMALLEST: f32 = 0.1;
/// Frames a frame the longest delay may move. What goes round the loop is
/// bent by this every time: a growing space slides its tail down.
const SLEW: f32 = 0.03;
/// Frames a second, for the last part of a frame.
const LANDING: f32 = 1.0;
/// How fast `decay` and `tone` are followed, and how long a changed `pre`
/// crossfades, in seconds.
const SMOOTH_S: f32 = 0.03;
const FADE_S: f32 = 0.03;
// how much sooner highs above `tone` die, less one
const DAMP: f32 = 3.0;
// frames past the longest delay that the 4-point read may reach
const MARGIN: usize = 4;
// -90 dBFS
const QUIET: f32 = 3.162_277_7e-5;
// 60 dB in octaves: 3 * log2(10)
const OCTAVES_60_DB: f32 = 9.965_784;
// what this is below is silence: no denormals
const TINY: f32 = 1e-15;

const LINES: usize = STEPS + 1;

/// A slow random path between -1 and 1.
#[derive(Clone, Copy, Debug)]
struct Drift {
    from: [f32; N],
    to: [f32; N],
    phase: [f32; N],
    step: [f32; N],
    seed: u32,
}

impl Drift {
    fn new() -> Self {
        Self {
            from: [0.0; N],
            to: [0.0; N],
            // the first frame draws where each goes
            phase: [1.0; N],
            step: [0.0; N],
            seed: 0x9e37_79b9,
        }
    }

    // 0..1; the same every time, so that an export repeats
    fn draw(&mut self) -> f32 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 17;
        self.seed ^= self.seed << 5;
        (self.seed >> 8) as f32 / (1 << 24) as f32
    }

    fn next(&mut self, sr: f32) -> [f32; N] {
        let mut out = [0.0; N];
        for (i, out) in out.iter_mut().enumerate() {
            self.phase[i] += self.step[i];
            if self.phase[i] >= 1.0 {
                self.phase[i] = 0.0;
                self.from[i] = self.to[i];
                self.to[i] = self.draw() * 2.0 - 1.0;
                self.step[i] = (0.3 + 1.2 * self.draw()) / sr;
            }
            let p = self.phase[i];
            *out = self.from[i] + (self.to[i] - self.from[i]) * p * p * (3.0 - 2.0 * p);
        }
        out
    }
}

/// Where the line is written, and what the loop remembers. The line itself
/// is the slot's: the `pre` ring, one ring a diffusion step, the loop's.
/// Each ring holds frames of `N` and is a power of two long.
#[derive(Clone, Copy, Debug)]
pub struct Reverb {
    // the rate the layout and the steps below are for
    sr: f32,
    // the rings: where each starts (in samples) and its length less one
    pre_mask: usize,
    at: [usize; LINES],
    mask: [usize; LINES],
    // frames ever written (wraps), and how many back hold something
    write: usize,
    valid: usize,
    // each delay in frames now (the steps', then the loop's), what `size`
    // asks for, and the size that is for
    now: [[f32; N]; LINES],
    want: [[f32; N]; LINES],
    size: f32,
    moving: bool,
    landing: bool,
    // the gain of each delay, and of the loop's highs beside its lows; which
    // rows of `gains` are still to be made again
    gains: [[f32; N]; LINES],
    highs: [f32; N],
    stale: usize,
    // 1 / decay in frames and how much `tone` damps, smoothed (NaN until the
    // first frame), and what goes in for that decay
    rate: f32,
    damp: f32,
    drive: f32,
    tone: f32,
    coef: f32,
    coef_to: f32,
    low: [f32; N],
    // the input's rumble filter: last in, last out
    block: ([f32; MAX_VOICE_CHANNELS], [f32; MAX_VOICE_CHANNELS]),
    // `pre` in frames: heard, coming, and how far the crossfade is
    pre: usize,
    pre_next: usize,
    fade: f32,
    drift: Drift,
    wobble: f32,
    // frames in a row that were quiet
    quiet: u32,
    awake: bool,
}

fn frames(ms: f32, sr: f32) -> usize {
    (f64::from(ms) * f64::from(sr) / 1000.0).ceil() as usize
}

// how many frames each ring holds: `pre`, then the steps, then the loop
fn rings(sr: f32) -> [usize; LINES + 1] {
    let mut out = [0; LINES + 1];
    out[0] = (frames(PRE_MS, sr) + MARGIN).next_power_of_two();
    for (o, ms) in out[1..].iter_mut().zip(STEP_MS) {
        *o = (frames(ms, sr) + MARGIN).next_power_of_two();
    }
    out[LINES] = (frames(LOOP_MS[N - 1] + WOBBLE_MS, sr) + MARGIN).next_power_of_two();
    out
}

fn samples(_: f32, sr: f32, _: usize) -> usize {
    rings(sr).iter().sum::<usize>() * N
}

fn flush(v: f32) -> f32 {
    if v.is_finite() && v.abs() >= TINY {
        v
    } else {
        0.0
    }
}

// the step of a one-pole lowpass at `hz`
fn onepole(hz: f32, sr: f32) -> f32 {
    1.0 - (-std::f32::consts::TAU * hz / sr).exp()
}

// every channel into every other, without changing the energy
fn hadamard(v: &mut [f32; N]) {
    let mut half = N / 2;
    while half > 0 {
        let mut i = 0;
        while i < N {
            for j in i..i + half {
                let (a, b) = (v[j], v[j + half]);
                v[j] = a + b;
                v[j + half] = a - b;
            }
            i += 2 * half;
        }
        half /= 2;
    }
    for x in v {
        *x *= std::f32::consts::FRAC_1_SQRT_2 * 0.5;
    }
}

// a ring of a line, for reading `k` frames back
struct Ring<'a> {
    data: &'a mut [f32],
    mask: usize,
    write: usize,
    valid: usize,
}

impl Ring<'_> {
    fn put(&mut self, v: &[f32; N]) {
        let at = (self.write & self.mask) * N;
        self.data[at..at + N].copy_from_slice(v);
    }

    #[inline]
    fn whole(&self, k: usize, c: usize) -> f32 {
        if k > self.valid {
            return 0.0;
        }
        self.data[(self.write.wrapping_sub(k) & self.mask) * N + c]
    }

    // the 4-point (Catmull-Rom) read `d` frames back; exact on a whole frame
    #[inline]
    fn read(&self, d: f32, c: usize) -> f32 {
        let k = d as usize;
        let t = d - k as f32;
        if t == 0.0 {
            return self.whole(k, c);
        }
        // nothing is newer than the frame being written
        let xm = self.whole(k.saturating_sub(1), c);
        let x0 = self.whole(k, c);
        let (x1, x2) = (self.whole(k + 1, c), self.whole(k + 2, c));
        let c1 = 0.5 * (x1 - xm);
        let c2 = xm - 2.5 * x0 + 2.0 * x1 - 0.5 * x2;
        let c3 = 0.5 * (x2 - xm) + 1.5 * (x0 - x1);
        ((c3 * t + c2) * t + c1) * t + x0
    }
}

impl Reverb {
    // the layout for `sr`, or false if `line` is too short for it
    fn lay_out(&mut self, sr: f32, len: usize) -> bool {
        let rings = rings(sr);
        if rings.iter().sum::<usize>() * N > len {
            return false;
        }
        self.sr = sr;
        self.pre_mask = rings[0] - 1;
        let mut at = rings[0] * N;
        for (i, r) in rings[1..].iter().enumerate() {
            self.at[i] = at;
            self.mask[i] = r - 1;
            at += r * N;
        }
        true
    }

    // what `size` asks of every delay
    fn aim(&mut self, size: f32) {
        self.size = size;
        (self.moving, self.landing) = (true, false);
        let scale = SMALLEST.powf(1.0 - size) * self.sr / 1000.0;
        for (s, row) in self.want[..STEPS].iter_mut().enumerate() {
            for (c, w) in row.iter_mut().enumerate() {
                *w = (c as f32 + PLACE[s][c]) / N as f32 * STEP_MS[s] * scale;
            }
        }
        for (w, ms) in self.want[STEPS].iter_mut().zip(LOOP_MS) {
            *w = ms * scale;
        }
    }

    // whole frames, so that a space at rest dulls nothing. Only once it is
    // there: a length that moves from frame to frame in steps is rough.
    fn land(&mut self) {
        self.landing = true;
        for w in self.want.iter_mut().flatten() {
            *w = w.round();
        }
    }

    // every delay toward where it should be, the longest by `SLEW`, and all
    // of them slowly over the last part of a frame
    fn slide(&mut self) {
        let mut live = false;
        for s in 0..LINES {
            for c in 0..N {
                let full = match s < STEPS {
                    true => (c as f32 + PLACE[s][c]) / N as f32 * STEP_MS[s],
                    false => LOOP_MS[c],
                };
                let most = match self.landing {
                    true => LANDING / self.sr,
                    false => SLEW * full / LOOP_MS[N - 1],
                };
                let (now, want) = (self.now[s][c], self.want[s][c]);
                let left = want - now;
                self.now[s][c] = match left.abs() <= most {
                    true => want,
                    false => now + most.copysign(left),
                };
                live |= self.now[s][c] != want;
            }
        }
        if !live && !self.landing {
            self.land();
            live = true;
        }
        self.moving = live;
        self.stale = LINES;
    }

    // one row of gains; the loop's comes with its highs and the drive
    fn regain(&mut self, row: usize) {
        let per_frame = -OCTAVES_60_DB * self.rate;
        for c in 0..N {
            self.gains[row][c] = (per_frame * self.now[row][c]).exp2();
        }
        if row == STEPS {
            for c in 0..N {
                self.highs[c] = (per_frame * self.now[row][c] * DAMP * self.damp).exp2();
            }
            // what goes in, so that spaces are about as loud as each other:
            // a long decay piles up in the loop, and a short one fades in
            // the diffusion already (made up for by 12 dB at most). At the
            // input, so that what rings stays as it is.
            let power = |row: &[f32; N]| row.iter().map(|g| g * g).sum::<f32>() / N as f32;
            let lost: f32 = self.gains[..STEPS].iter().map(power).product();
            let kept = (1.0 - power(&self.gains[STEPS])).max(1e-6);
            self.drive = kept.powf(0.35) / lost.sqrt().max(0.25);
        }
    }

    // forgets the sound; the next one starts on its settings
    fn sleep(&mut self) {
        let fresh = Self::new();
        *self = Self {
            sr: self.sr,
            pre_mask: self.pre_mask,
            at: self.at,
            mask: self.mask,
            drift: self.drift,
            ..fresh
        };
    }
}

impl Effect for Reverb {
    const SPEC: &'static FxSpec = &FxSpec::new(
        FxType::Reverb,
        "reverb",
        "a reverb",
        "an effect: a big, lush space around the sound, or a recorded one (from \"hall\"; tone is then 20000 and pre 0ms by default, decay only shortens it, and there is no size or wobble); it rings out after stop and pause (cut silences it)",
        &[],
        SETTINGS,
        &[],
    )
    .with_memory(FxMemory {
        samples,
        length: None,
    })
    .with_from();

    fn new() -> Self {
        Self {
            sr: 0.0,
            pre_mask: 0,
            at: [0; LINES],
            mask: [0; LINES],
            write: 0,
            valid: 0,
            now: [[0.0; N]; LINES],
            want: [[0.0; N]; LINES],
            size: f32::NAN,
            moving: false,
            landing: false,
            gains: [[0.0; N]; LINES],
            highs: [1.0; N],
            stale: 0,
            rate: f32::NAN,
            damp: 0.0,
            drive: 0.0,
            tone: 0.0,
            coef: 0.0,
            coef_to: 0.0,
            low: [0.0; N],
            block: ([0.0; MAX_VOICE_CHANNELS], [0.0; MAX_VOICE_CHANNELS]),
            pre: 0,
            pre_next: 0,
            fade: 1.0,
            drift: Drift::new(),
            wobble: 0.0,
            quiet: 0,
            awake: false,
        }
    }

    // without its line a reverb has nothing to say
    fn run(&mut self, _variant: u8, _p: &[f32], frame: &mut [f32], _ctx: &FxCtx) {
        frame.fill(0.0);
    }

    fn run_line(
        &mut self,
        variant: u8,
        p: &[f32],
        frame: &mut [f32],
        ctx: &FxCtx,
        line: &mut [f32],
    ) {
        let n = frame.len().min(MAX_VOICE_CHANNELS);
        let sr = ctx.sr;
        if n == 0 || (self.sr != sr && !self.lay_out(sr, line.len())) {
            return self.run(variant, p, frame, ctx);
        }
        let mut level = frame.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        // empty, and nothing goes in
        if !self.awake && level < TINY {
            return frame.fill(0.0);
        }
        let (size, decay, tone, wobble, pre) = (p[0], p[1], p[2], p[3], p[4]);
        let per_ms = sr / 1000.0;

        // what the settings ask for, at a pace that doesn't click or bend
        let rate = 1.0 / (decay * per_ms);
        let damp = if tone >= 20_000.0 { 0.0 } else { 1.0 };
        let pre = (pre * per_ms).round() as usize;
        if self.rate.is_nan() {
            // a new (or silent) space starts on its settings
            self.aim(size);
            self.land();
            self.now = self.want;
            self.moving = false;
            (self.rate, self.damp) = (rate, damp);
            for row in 0..LINES {
                self.regain(row);
            }
            self.wobble = wobble;
            self.tone = tone;
            self.coef_to = onepole(tone, sr);
            self.coef = self.coef_to;
            (self.pre, self.pre_next, self.fade) = (pre, pre, 1.0);
        }
        if size != self.size {
            self.aim(size);
        }
        if self.moving {
            self.slide();
        }
        let step = 1.0 / (SMOOTH_S * sr);
        let toward = |now: f32, to: f32, close: f32| match (to - now).abs() <= close {
            true => to,
            false => now + step * (to - now),
        };
        if rate != self.rate || damp != self.damp {
            self.rate = toward(self.rate, rate, rate * 1e-3);
            self.damp = toward(self.damp, damp, 1e-3);
            self.stale = LINES;
        }
        // a row a frame: 40 powers at once would show
        if self.stale > 0 {
            self.stale -= 1;
            self.regain(self.write % LINES);
        }
        if tone != self.tone {
            self.tone = tone;
            self.coef_to = onepole(tone, sr);
        }
        self.coef = toward(self.coef, self.coef_to, self.coef_to * 1e-3);
        let most = SLEW / (WOBBLE_MS * per_ms);
        self.wobble += (wobble - self.wobble).clamp(-most, most);

        // in: a frame of up to 8 channels, spread over the 8 inside with the
        // energy each brings, without its rumble (a pole at 10 Hz)
        let pole = 1.0 - std::f32::consts::TAU * 10.0 / sr;
        let mut clean = [0.0f32; MAX_VOICE_CHANNELS];
        for c in 0..n {
            let x = if frame[c].is_finite() { frame[c] } else { 0.0 };
            let y = x - self.block.0[c] + pole * self.block.1[c];
            self.block.0[c] = x;
            self.block.1[c] = flush(y);
            clean[c] = self.block.1[c];
        }
        let mut v = [0.0f32; N];
        for (i, v) in v.iter_mut().enumerate() {
            let c = i % n;
            let copies = N / n + usize::from(c < N % n);
            *v = clean[c] * self.drive * (N as f32 / (n * copies) as f32).sqrt();
        }

        let (write, valid) = (self.write, self.valid);
        let (first, rest) = line.split_at_mut(self.at[0]);
        let mut ring = Ring {
            data: first,
            mask: self.pre_mask,
            write,
            valid,
        };
        ring.put(&v);
        if self.fade >= 1.0 && pre != self.pre {
            (self.pre_next, self.fade) = (pre, 0.0);
        }
        for (c, v) in v.iter_mut().enumerate() {
            *v = ring.whole(self.pre, c);
        }
        if self.fade < 1.0 {
            self.fade = (self.fade + 1.0 / (FADE_S * sr)).min(1.0);
            for (c, v) in v.iter_mut().enumerate() {
                *v += self.fade * (ring.whole(self.pre_next, c) - *v);
            }
            if self.fade >= 1.0 {
                self.pre = self.pre_next;
            }
        }

        // one click into many
        for s in 0..STEPS {
            let from = self.at[s] - self.at[0];
            let mut ring = Ring {
                data: &mut rest[from..from + (self.mask[s] + 1) * N],
                mask: self.mask[s],
                write,
                valid,
            };
            ring.put(&v);
            let mut u = [0.0f32; N];
            for c in 0..N {
                u[TO[s][c]] = SIGN[s][c] * self.gains[s][c] * ring.read(self.now[s][c], c);
            }
            hadamard(&mut u);
            v = u;
        }

        // the loop
        let from = self.at[STEPS] - self.at[0];
        let mut ring = Ring {
            data: &mut rest[from..from + (self.mask[STEPS] + 1) * N],
            mask: self.mask[STEPS],
            write,
            valid,
        };
        let mut y = [0.0f32; N];
        let drift = match self.wobble > 0.0 {
            true => self.drift.next(sr),
            false => [0.0; N],
        };
        let deep = self.wobble * WOBBLE_MS * per_ms;
        for c in 0..N {
            let x = ring.read(self.now[STEPS][c] + deep * drift[c], c);
            self.low[c] = flush(self.low[c] + self.coef * (x - self.low[c]));
            let high = self.highs[c];
            y[c] = self.gains[STEPS][c] * (high * x + (1.0 - high) * self.low[c]);
        }
        let mut next = v;
        for (row, next) in MATRIX.iter().zip(&mut next) {
            for (m, y) in row.iter().zip(&y) {
                *next += m * y;
            }
            *next = flush(*next);
            level = level.max(next.abs());
        }
        ring.put(&next);

        // out: the early sound and the tail, each channel hearing the eight
        // with other signs
        let mut out = [0.0f32; N];
        for c in 0..N {
            out[c] = OUT[c] * (v[c] + y[c]);
        }
        hadamard(&mut out);
        frame[..n].copy_from_slice(&out[..n]);
        level = out[..n].iter().fold(level, |m, v| m.max(v.abs()));

        self.write = write.wrapping_add(1);
        self.valid = (valid + 1).min(isize::MAX as usize);
        if level >= QUIET {
            self.quiet = 0;
            self.awake = true;
        } else {
            self.quiet = self.quiet.saturating_add(1);
            // quiet for longer than any way through takes
            let longest = PRE_MS + STEP_MS.iter().sum::<f32>() + LOOP_MS[N - 1] + WOBBLE_MS;
            if self.quiet as usize > frames(longest, sr) {
                self.sleep();
            }
        }
    }

    fn ringing(&self) -> bool {
        self.awake
    }
}
