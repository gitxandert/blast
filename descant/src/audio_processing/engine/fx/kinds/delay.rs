//! `delay`: an echo in a line made on the command thread.
//!
//! The line holds interleaved frames in a ring. The wet signal is what comes
//! out of it; what goes in is `x + fb · soft(lowpass(read))`, so the first
//! echo is clean and each later one is duller and `fb` times as loud.
//!
//! Nothing here ever walks the line: clearing sets `valid`, the number of
//! frames written since, and a read further back than that is silence.

use super::{Effect, FxCtx, FxMemory, FxSpec, FxType};
use crate::audio_processing::commands::lang::schema::{
    FX_GAIN, FX_MIX, SettingSpec, SettingType, setting,
};
use crate::audio_processing::engine::voice::MAX_VOICE_CHANNELS;

const SETTINGS: &[SettingSpec] = &[
    setting(
        "pingpong",
        'p',
        SettingType::Word(&["no", "yes"]),
        "no",
        "echoes alternate left and right (channels in pairs): each pair's mean goes in on the left, left feeds right, right feeds left. A mono channel echoes plainly. Not a number: it doesn't glide",
        None,
    ),
    setting(
        "time",
        't',
        SettingType::Number {
            min: 1.0,
            max: 60_000.0,
        },
        "0.75b",
        "between echoes: beats of the owner's clock (0.75b, which follows the tempo) or a time (90ms, 0.2s; a bare number is ms) from 1ms to 60s. Never longer than length",
        None,
    )
    .glides()
    .ms()
    .beats(),
    setting(
        "fb",
        'f',
        SettingType::Number {
            min: 0.0,
            max: 0.98,
        },
        "0.4",
        "how much of each echo feeds the next",
        None,
    )
    .glides(),
    setting(
        "tone",
        'o',
        SettingType::Number {
            min: 200.0,
            max: 20_000.0,
        },
        "4000",
        "a lowpass in the feedback, in Hz as a plain number: each echo is duller than the last; 20000 is off",
        None,
    )
    .glides(),
    setting(
        "length",
        'l',
        SettingType::Number {
            min: 50.0,
            max: 60_000.0,
        },
        "4000",
        "the memory, 50ms..60s (ms or s, a bare number is ms; not beats): the longest time it can echo at. Changing it clears the echoes",
        None,
    )
    .ms(),
    FX_MIX_DELAY,
    FX_GAIN,
];

// `mix` as every effect, but mostly dry by default
const FX_MIX_DELAY: SettingSpec = SettingSpec {
    default: "0.35",
    ..FX_MIX
};

// frames past the longest time that the 4-point read may reach
const MARGIN: usize = 4;
// -90 dBFS
const QUIET: f32 = 3.162_277_7e-5;
// how fast a change of `time` is followed, seconds
const SMOOTH_S: f64 = 0.02;

/// Where the line is written, and what the loop remembers. The line itself
/// is the slot's.
#[derive(Clone, Copy, Debug)]
pub struct Delay {
    // the frame written next, and how many frames back hold something
    write: usize,
    valid: usize,
    // the delay in frames, smoothed; NaN until the first frame
    smooth: f64,
    // the smoother's step and the sample rate it is for
    step: (f64, f32),
    // the lowpass of each channel, and the (tone, sr) of its coefficient
    low: [f32; MAX_VOICE_CHANNELS],
    tone: (f32, f32),
    coef: f32,
    // frames in a row that were quiet going in and coming out
    quiet: u32,
    awake: bool,
    // what was added to the smoothed time on the last frame, in frames
    added: f64,
    // after a start over echoes: what is left of the step the modulation
    // made then; `restarted` until the first frame after it
    offset: f64,
    restarted: bool,
}

// unity up to 0.9, then bends toward 1
fn soft(v: f32) -> f32 {
    let a = v.abs();
    if a <= 0.9 {
        v
    } else {
        (0.9 + 0.1 * ((a - 0.9) * 10.0).tanh()).copysign(v)
    }
}

// what is written to the line: no denormals, nothing that isn't a number
fn flush(v: f32) -> f32 {
    if v.is_finite() && v.abs() >= 1e-15 {
        v
    } else {
        0.0
    }
}

// the 4-point (Catmull-Rom) read between `x0` and `x1`; `x0` exactly at 0
fn hermite(xm: f32, x0: f32, x1: f32, x2: f32, t: f32) -> f32 {
    let c1 = 0.5 * (x1 - xm);
    let c2 = xm - 2.5 * x0 + 2.0 * x1 - 0.5 * x2;
    let c3 = 0.5 * (x2 - xm) + 1.5 * (x0 - x1);
    ((c3 * t + c2) * t + c1) * t + x0
}

fn samples(length_ms: f32, sr: f32, channels: usize) -> usize {
    let frames = (f64::from(length_ms) * f64::from(sr) / 1000.0).ceil() as usize;
    (frames + MARGIN) * channels.clamp(1, MAX_VOICE_CHANNELS)
}

impl Effect for Delay {
    const SPEC: &'static FxSpec = &FxSpec::new(
        FxType::Delay,
        "delay",
        "a delay",
        "an effect: echoes, in beats or ms; they ring out after stop and pause (cut silences them); a short time with an lfo on it is a chorus",
        &[],
        SETTINGS,
        &[],
    )
    .with_flags(1)
    .with_memory(FxMemory {
        samples,
        length: Some("length"),
    });

    fn new() -> Self {
        Self {
            write: 0,
            valid: 0,
            smooth: f64::NAN,
            step: (0.0, 0.0),
            low: [0.0; MAX_VOICE_CHANNELS],
            tone: (0.0, 0.0),
            coef: 1.0,
            quiet: 0,
            awake: false,
            added: 0.0,
            offset: 0.0,
            restarted: false,
        }
    }

    // without its line a delay has nothing to say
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
        let cap = line.len() / n.max(1);
        if n == 0 || cap <= MARGIN {
            return self.run(variant, p, frame, ctx);
        }
        let (time, fb, tone, length) = (p[0], p[1], p[2], p[3]);
        let sr = ctx.sr;
        let per_ms = f64::from(sr) / 1000.0;

        let target = f64::from(time)
            * match ctx.beats {
                true => f64::from(ctx.frames_per_beat),
                false => per_ms,
            };
        if self.step.1 != sr {
            self.step = (1.0 - (-1.0 / (SMOOTH_S * f64::from(sr))).exp(), sr);
        }
        // a new (or cleared) line starts on its value
        if self.smooth.is_nan() || (target - self.smooth).abs() < 1e-4 {
            self.smooth = target;
        } else {
            self.smooth += self.step.0 * (target - self.smooth);
        }
        let modulation = f64::from(ctx.time_mod) * per_ms;
        if self.restarted {
            self.restarted = false;
            self.offset = self.added - modulation;
        } else if self.offset != 0.0 {
            self.offset -= self.step.0 * self.offset;
            if self.offset.abs() < 1e-4 {
                self.offset = 0.0;
            }
        }
        self.added = modulation + self.offset;
        let longest = (f64::from(length) * per_ms).min((cap - MARGIN) as f64);
        let delay = (self.smooth + self.added).min(longest).max(1.0);
        let whole = delay as usize;
        let part = (delay - whole as f64) as f32;

        if self.tone != (tone, sr) {
            self.tone = (tone, sr);
            self.coef = match tone >= 20_000.0 {
                true => 1.0,
                false => 1.0 - (-std::f32::consts::TAU * tone / sr).exp(),
            };
        }

        // where the four frames around the read are, `k` frames back: at
        // least 1 (what is written this frame isn't there yet), and silence
        // past what was written since the last clear. No division: this runs
        // for every ringing voice.
        let (write, valid) = (self.write, self.valid);
        let base = |k: usize| -> Option<usize> {
            let k = k.max(1);
            (k <= valid).then(|| {
                let back = write + cap - k;
                (if back >= cap { back - cap } else { back }) * n
            })
        };
        let taps = [
            base(whole - 1),
            base(whole),
            base(whole + 1),
            base(whole + 2),
        ];
        let mut read = [0.0f32; MAX_VOICE_CHANNELS];
        let mut back = [0.0f32; MAX_VOICE_CHANNELS];
        for c in 0..n {
            let [xm, x0, x1, x2] = taps.map(|at| at.map_or(0.0, |at| line[at + c]));
            read[c] = hermite(xm, x0, x1, x2, part);
            let low = match self.coef >= 1.0 {
                true => read[c],
                false => self.low[c] + self.coef * (read[c] - self.low[c]),
            };
            self.low[c] = flush(low);
            back[c] = fb * soft(self.low[c]);
        }

        let mut level = 0.0f32;
        let mut c = 0;
        while c < n {
            let at = write * n + c;
            if ctx.pingpong && c + 1 < n {
                let mean = (frame[c] + frame[c + 1]) * 0.5;
                line[at] = flush(mean + back[c + 1]);
                line[at + 1] = flush(back[c]);
                level = level.max(line[at].abs()).max(line[at + 1].abs());
                c += 2;
            } else {
                line[at] = flush(frame[c] + back[c]);
                level = level.max(line[at].abs());
                c += 1;
            }
        }
        for c in 0..n {
            level = level.max(read[c].abs());
            frame[c] = read[c];
        }
        self.write = if write + 1 >= cap { 0 } else { write + 1 };
        self.valid = (valid + 1).min(cap);

        if level >= QUIET {
            self.quiet = 0;
            self.awake = true;
        } else {
            self.quiet = self.quiet.saturating_add(1);
            // quiet for as long as the delay: the line counts as empty, so
            // a longer time later doesn't bring back old sound
            if self.quiet as usize >= whole + 2 {
                self.awake = false;
                self.valid = 0;
                self.low = [0.0; MAX_VOICE_CHANNELS];
                // and what comes next starts on its time, however long the
                // owner sat quiet
                self.smooth = f64::NAN;
                self.offset = 0.0;
            }
        }
    }

    fn restart(&mut self) {
        self.restarted = true;
    }

    fn ringing(&self) -> bool {
        self.awake
    }
}
