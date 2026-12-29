//! The recordings a reverb can take (`reverb r from "hall"`): the ones inside
//! the program, and preparing any recording for the engine. All of it runs on
//! the command thread.

use std::sync::{Arc, Mutex, PoisonError};

use crate::audio_processing::engine::buffer::NoMemory;
use crate::audio_processing::engine::fx::space::{Kernel, LONGEST_S};
use crate::file_parsing::{conform, decode_bytes};

/// The recordings inside the program, by name. Who made them: `CREDITS.md`.
const PACKAGED: &[(&str, &[u8])] = &[("hall", include_bytes!("../../../spaces/hall.flac"))];

/// The names of the packaged recordings.
pub(crate) fn packaged_names<'a>() -> impl Iterator<Item = &'a str> {
    PACKAGED.iter().map(|(name, _)| *name)
}

/// The recording a reverb has, in the mirror.
#[derive(Clone, Debug)]
pub(crate) struct SpaceRepr {
    pub(crate) name: String,
    /// The track's samples; none for a packaged recording.
    pub(crate) track: Option<Sound>,
    /// `decay=` in ms, if it was given.
    pub(crate) decay: Option<f32>,
}

impl PartialEq for SpaceRepr {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name && self.decay == other.decay && self.track == other.track
    }
}

/// A sound: interleaved at the session's rate. Two are the same if they are
/// the same samples in memory.
#[derive(Clone, Debug)]
pub(crate) struct Sound {
    pub(crate) samples: Arc<[f32]>,
    pub(crate) channels: usize,
}

impl PartialEq for Sound {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.samples, &other.samples)
    }
}

/// Why a recording can't be used.
#[derive(Debug)]
pub(crate) enum SpaceErr {
    /// Nothing in it sounds, or it can't be read.
    Silent,
    /// It is asked to last longer than it does; its own decay in ms.
    Longer(f32),
    NoMemory(NoMemory),
}

struct Entry {
    repr: SpaceRepr,
    rate: u32,
    mono: bool,
    kernel: Arc<Kernel>,
}

/// The prepared recordings that are in use. A copy of a session (a script
/// that is being checked) shares them.
///
/// It holds every kernel the engine has: the audio thread may let go of its
/// own, and never frees one.
#[derive(Clone, Default)]
pub(crate) struct Spaces(Arc<Mutex<Vec<Entry>>>);

impl Spaces {
    /// The kernel for `repr`, for a session at `rate`.
    pub(crate) fn kernel(
        &self,
        repr: &SpaceRepr,
        rate: u32,
        mono: bool,
    ) -> Result<Arc<Kernel>, SpaceErr> {
        let mut held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        // the ones only this list still holds
        held.retain(|e| Arc::strong_count(&e.kernel) > 1);
        let found = held
            .iter()
            .find(|e| e.repr == *repr && e.rate == rate && e.mono == mono);
        if let Some(e) = found {
            return Ok(e.kernel.clone());
        }
        let sound = match &repr.track {
            Some(s) => s.clone(),
            None => packaged(&repr.name, rate).ok_or(SpaceErr::Silent)?,
        };
        let taps = shape(&sound, rate as f32, mono, repr.decay)?;
        let kernel = Arc::new(Kernel::new(&taps).map_err(SpaceErr::NoMemory)?);
        held.push(Entry {
            repr: repr.clone(),
            rate,
            mono,
            kernel: kernel.clone(),
        });
        Ok(kernel)
    }
}

fn packaged(name: &str, rate: u32) -> Option<Sound> {
    let (_, bytes) = PACKAGED.iter().find(|(n, _)| *n == name)?;
    let file = decode_bytes(&format!("{name}.flac"), bytes.to_vec()).ok()?;
    let file = conform(file, rate, 2);
    Some(Sound {
        channels: file.num_channels as usize,
        samples: file.samples.into(),
    })
}

// how much louder or softer steady noise comes out: as from the artificial
// reverb at its defaults (-0.75 dB, measured), as a power
const NOISE_POWER: f32 = 0.841;
// what is before the sound rises above this share of its peak is left out,
// but for a millisecond
const ONSET: f32 = 0.01;
// and what comes after it was last above this (-90 dB)
const OVER: f32 = 3.162_277_7e-5;
// the fade where a long recording is cut, in seconds
const CUT_FADE_S: f32 = 0.05;

/// The recording as it is applied: a channel or two, from its onset, no
/// longer than it is heard, with `decay` (ms), as loud as it should be.
fn shape(
    sound: &Sound,
    rate: f32,
    mono: bool,
    decay: Option<f32>,
) -> Result<Vec<Vec<f32>>, SpaceErr> {
    let n = sound.channels.max(1);
    let mut taps: Vec<Vec<f32>> = (0..n.min(2))
        .map(|c| {
            let of = sound.samples.iter().skip(c).step_by(n);
            // a broken sample is silence
            of.map(|x| if x.is_finite() { *x } else { 0.0 }).collect()
        })
        .collect();
    if mono && let [a, b] = &mut taps[..] {
        for (a, b) in a.iter_mut().zip(b) {
            *a = 0.5 * (*a + *b);
        }
        taps.truncate(1);
    }
    let len = sound.samples.len() / n;
    let peak = |taps: &[Vec<f32>], i: usize| {
        taps.iter()
            .map(|t| t.get(i).map_or(0.0, |x| x.abs()))
            .fold(0.0, f32::max)
    };
    let top = (0..len).map(|i| peak(&taps, i)).fold(0.0, f32::max);
    if !top.is_finite() || top <= 0.0 {
        return Err(SpaceErr::Silent);
    }
    let onset = (0..len)
        .find(|&i| peak(&taps, i) > ONSET * top)
        .unwrap_or(0);
    let from = onset.saturating_sub((rate / 1000.0) as usize);
    let longest = (LONGEST_S * rate) as usize;
    for t in &mut taps {
        t.resize(len, 0.0);
        t.drain(..from);
    }
    // of all of it, before it is cut
    let own = decay.map(|_| decay_ms(&taps, rate));
    for t in &mut taps {
        if t.len() > longest {
            t.truncate(longest);
            let fade = (CUT_FADE_S * rate) as usize;
            for (i, x) in t.iter_mut().rev().take(fade).enumerate() {
                *x *= (i + 1) as f32 / fade as f32;
            }
        }
    }

    if let (Some(ms), Some(own)) = (decay, own) {
        // its own as it is told in the error is fine
        if ms > own.ceil() {
            return Err(SpaceErr::Longer(own));
        }
        let per_frame = -3.0 * (1.0 / f64::from(ms) - 1.0 / f64::from(own.max(ms))) * 1000.0;
        for t in &mut taps {
            for (i, x) in t.iter_mut().enumerate() {
                *x *= 10f64.powf(per_frame * i as f64 / f64::from(rate)) as f32;
            }
        }
    }

    let len = taps[0].len();
    let top = (0..len).map(|i| peak(&taps, i)).fold(0.0, f32::max);
    let end = (0..len)
        .rev()
        .find(|&i| peak(&taps, i) > OVER * top)
        .map_or(1, |i| i + 1);
    let power: f64 = taps
        .iter()
        .flat_map(|t| t[..end].iter().map(|x| f64::from(*x).powi(2)))
        .sum();
    let scale = (f64::from(NOISE_POWER) * taps.len() as f64 / power).sqrt() as f32;
    for t in &mut taps {
        t.truncate(end);
        for x in t {
            *x *= scale;
        }
    }
    Ok(taps)
}

/// The time a recording takes to fade by 60 dB, in ms: backward integration
/// (Schroeder 1965) down to where its noise floor starts, and a line fitted
/// from -5 to -35 dB, or as far as there is.
fn decay_ms(taps: &[Vec<f32>], rate: f32) -> f32 {
    // power in blocks of 5 ms
    let block = ((rate * 0.005) as usize).max(1);
    let len = taps.first().map_or(0, Vec::len);
    let power: Vec<f64> = (0..len)
        .step_by(block)
        .map(|i| {
            let sum = |t: &Vec<f32>| -> f64 {
                let part = &t[i..(i + block).min(t.len())];
                part.iter().map(|x| f64::from(*x).powi(2)).sum()
            };
            taps.iter().map(sum).sum()
        })
        .collect();
    let blocks = power.len();
    // the floor is what the last tenth holds; the sound ends where it was
    // last twice as loud
    let tail = &power[blocks - blocks.div_ceil(10)..];
    let floor = tail.iter().sum::<f64>() / tail.len().max(1) as f64;
    let end = power
        .iter()
        .rposition(|p| *p > 2.0 * floor)
        .map_or(blocks, |i| i + 1);
    let mut left = 0.0;
    let mut curve: Vec<f64> = power[..end]
        .iter()
        .rev()
        .map(|p| {
            left += p - floor.min(*p);
            left
        })
        .collect();
    curve.reverse();
    let all = curve.first().copied().unwrap_or(0.0);
    if all <= 0.0 {
        return 0.0;
    }
    let points: Vec<(f64, f64)> = curve
        .iter()
        .enumerate()
        .map(|(i, e)| (i as f64, 10.0 * (e / all).max(1e-30).log10()))
        .filter(|(_, db)| (-35.0..=-5.0).contains(db))
        .collect();
    if points.len() < 2 {
        // over in a block or two
        return (end as f64 * block as f64 * 1000.0 / f64::from(rate)) as f32;
    }
    let n = points.len() as f64;
    let (mx, my) = points
        .iter()
        .fold((0.0, 0.0), |(a, b), (x, y)| (a + x / n, b + y / n));
    let (mut xy, mut xx) = (0.0, 0.0);
    for (x, y) in &points {
        xy += (x - mx) * (y - my);
        xx += (x - mx).powi(2);
    }
    let slope = xy / xx;
    if slope >= 0.0 {
        return 0.0;
    }
    (-60.0 / slope * block as f64 * 1000.0 / f64::from(rate)) as f32
}
