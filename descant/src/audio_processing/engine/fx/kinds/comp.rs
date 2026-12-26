//! `comp`: a feed-forward compressor that listens to its own input or, with
//! `sidechain=`, to another voice or group.
//!
//! One detector serves both keys: the mean of the key's channels (signed),
//! a one-pole highpass (`schp`), `abs`, in dB, through a soft-knee gain
//! computer. Attack and release are one-pole smoothers on the gain reduction
//! (in dB), so the reduction follows the instantaneous level: a sine settles
//! about 1 dB short of its peak's reduction, a square reads its peak. The
//! reduction is applied to every channel of the effect's own input (linked).

use super::{Effect, FxCtx, FxSpec, FxType};
use crate::audio_processing::commands::lang::schema::{
    FX_GAIN, FX_MIX, SettingSpec, SettingType, setting,
};

const SETTINGS: &[SettingSpec] = &[
    setting(
        "sidechain",
        's',
        SettingType::Word(&[]),
        "none",
        "what the compressor listens to: a voice, a group (drums.kick) or none (its own input). The key is the source's previous frame (about 21 us late); a stopped source is silence; a removed one is none (W110). A source that is the comp's own group, or one its voice is in, makes a feedback compressor (stable: it only lowers the gain). Not a number: it doesn't glide",
        None,
    ),
    setting(
        "tap",
        'p',
        SettingType::Word(&["post", "pre"]),
        "post",
        "where the sidechain is read: post = what the group or output hears; pre = the source before its gain (a voice: before gain, pan and effects; a group: before its effects and gain), so a voice at gain=0 can still drive the pump. An env or lfo on the source's gain doesn't reach a pre key. Does nothing without a sidechain",
        None,
    ),
    setting(
        "thresh",
        't',
        SettingType::Number {
            min: 0.001,
            max: 1.0,
        },
        // -18 dB; defaults are plain numbers
        "0.1259",
        "the level above which it compresses, in decibels (-24db) or linear (0.001..1)",
        None,
    )
    .glides()
    .db(),
    setting(
        "ratio",
        'r',
        SettingType::Number {
            min: 1.0,
            max: 20.0,
        },
        "4",
        "how much the level above thresh is divided by: 4 = 4:1, 20 is close to a limiter",
        None,
    )
    .glides(),
    setting(
        "attack",
        'a',
        SettingType::Number {
            min: 0.1,
            max: 200.0,
        },
        "10",
        "how fast it clamps down, 0.1..200: milliseconds (5ms; a bare number is ms), the time to reach 63 %",
        None,
    )
    .glides()
    .ms(),
    setting(
        "release",
        'e',
        SettingType::Number {
            min: 5.0,
            max: 2000.0,
        },
        "120",
        "how fast it lets go, 5..2000: milliseconds (200ms; a bare number is ms), the time to fall 63 %",
        None,
    )
    .glides()
    .ms(),
    setting(
        "knee",
        'k',
        SettingType::Number {
            min: 0.0,
            max: 24.0,
        },
        "6",
        "the width of the soft knee around thresh, in decibels, as a plain number (6, not 6db)",
        None,
    )
    .glides(),
    setting(
        "schp",
        'h',
        SettingType::Number {
            min: 20.0,
            max: 500.0,
        },
        "20",
        "a highpass on the key (what it listens to, not what it compresses), in Hz as a plain number; 20 = off-ish. Lets a kick's low end stop pumping a pad",
        None,
    )
    .glides(),
    FX_MIX,
    FX_GAIN,
];

/// The compressor: the smoothed reduction (dB), the key's highpass, and the
/// coefficients of the last settings.
#[derive(Clone, Copy, Debug)]
pub struct Comp {
    // the gain reduction now, in dB (>= 0)
    reduction: f32,
    // the key's one-pole lowpass; the highpass is the key minus it
    low: f32,
    // the settings the coefficients below were made for: attack, release,
    // schp (and the sample rate)
    made: [f32; 4],
    attack: f32,
    release: f32,
    hp: f32,
}

// 20 / ln(10): natural log to dB
const DB_PER_NEPER: f32 = 8.685_89;

impl Comp {
    // a one-pole smoother's step for a time constant in ms (63 % in `ms`)
    fn step(ms: f32, sr: f32) -> f32 {
        1.0 - (-1.0 / (ms * 0.001 * sr)).exp()
    }

    fn coefficients(&mut self, attack: f32, release: f32, schp: f32, sr: f32) {
        let now = [attack, release, schp, sr];
        if now != self.made {
            self.made = now;
            self.attack = Self::step(attack, sr);
            self.release = Self::step(release, sr);
            self.hp = 1.0 - (-std::f32::consts::TAU * schp / sr).exp();
        }
    }

    // the dB of reduction for a key level `l` (dB) over `thresh` (dB), with a
    // soft knee `w` (dB) wide
    fn gain_computer(l: f32, thresh: f32, ratio: f32, w: f32) -> f32 {
        let over = l - thresh;
        let slope = 1.0 - 1.0 / ratio;
        if 2.0 * over < -w {
            0.0
        } else if w > 0.0 && 2.0 * over.abs() <= w {
            slope * (over + w * 0.5).powi(2) / (2.0 * w)
        } else {
            slope * over
        }
    }
}

impl Effect for Comp {
    const SPEC: &'static FxSpec = &FxSpec::new(
        FxType::Comp,
        "comp",
        "a comp",
        "an effect: a compressor that listens to its own input, or to another voice or group with `sidechain=` (a kick that makes a pad pump); `pads.c sidechain=none` takes the sidechain away",
        &[],
        SETTINGS,
        &[],
    )
    .with_refs(2);

    fn new() -> Self {
        Self {
            reduction: 0.0,
            low: 0.0,
            made: [f32::NAN; 4],
            attack: 0.0,
            release: 0.0,
            hp: 0.0,
        }
    }

    fn run(&mut self, _variant: u8, p: &[f32], frame: &mut [f32], ctx: &FxCtx) {
        let (thresh, ratio, attack, release, knee, schp) = (p[0], p[1], p[2], p[3], p[4], p[5]);
        self.coefficients(attack, release, schp, ctx.sr);

        // the key: the sidechain's, or the mean of this frame as it comes in
        let key = ctx
            .key()
            .unwrap_or_else(|| frame.iter().sum::<f32>() / frame.len().max(1) as f32);
        self.low += self.hp * (key - self.low);
        let level = (key - self.low).abs().max(1e-6);

        let thresh_db = thresh.ln() * DB_PER_NEPER;
        let level_db = level.ln() * DB_PER_NEPER;
        let target = Self::gain_computer(level_db, thresh_db, ratio, knee);
        let coef = if target > self.reduction {
            self.attack
        } else {
            self.release
        };
        self.reduction += coef * (target - self.reduction);

        let gain = (-self.reduction / DB_PER_NEPER).exp();
        for s in frame.iter_mut() {
            *s *= gain;
        }
    }
}
