//! SPACEb: what `reverb` sounds like and how its tail ends, written as lines
//! of the language. The rig is `delay_tests.rs`'s: 48 kHz, `main` at 120b, one
//! beat is 24000 frames, and the click is one frame of 0.5.
//!
//! What is measured (decay time, echo density, correlation) is tried on made
//! up signals with known answers first, in `measures_*`.

use super::delay_tests::{A, BEAT, Rig, near, peak, step};
use super::tail_tests::faded;
use crate::audio_processing::dsc_rand::set_session_seed;
use crate::audio_processing::dsc_time::sample_rate;
use crate::audio_processing::test_util::{render, run, setup};
use crate::file_parsing::decode_helpers::AudioFile;

const K: &str = "voice k from \"click\"";
const S: &str = "voice s from \"sine\" loop=forward";
const DC: &str = "voice v from \"dc\"";
const SEC: usize = 48_000;

// ---- measures ----

pub(super) fn energy(x: &[f32]) -> f64 {
    x.iter().map(|&s| f64::from(s) * f64::from(s)).sum()
}

pub(super) fn rms(x: &[f32]) -> f64 {
    (energy(x) / x.len() as f64).sqrt()
}

/// Seconds to fall by 60 dB: a line fitted to the level of `x` in dB, in
/// blocks of 50 ms.
pub(super) fn decay_of(x: &[f32]) -> f64 {
    const BLOCK: usize = SEC / 20;
    let points: Vec<(f64, f64)> = x
        .as_chunks::<BLOCK>()
        .0
        .iter()
        .enumerate()
        .map(|(i, b)| (i as f64 / 20.0, 10.0 * energy(b).max(1e-30).log10()))
        .collect();
    let n = points.len() as f64;
    let (mt, ml) = (
        points.iter().map(|p| p.0).sum::<f64>() / n,
        points.iter().map(|p| p.1).sum::<f64>() / n,
    );
    let slope = points.iter().map(|p| (p.0 - mt) * (p.1 - ml)).sum::<f64>()
        / points.iter().map(|p| (p.0 - mt).powi(2)).sum::<f64>();
    -60.0 / slope
}

/// Normalised echo density (Abel and Huang 2006), the mean over windows of
/// 20 ms: the share of samples further out than one standard deviation, over
/// what it is for Gaussian noise. 1 is as dense as noise, 0 is a lone echo.
fn density(x: &[f32]) -> f64 {
    const WINDOW: usize = 960;
    let of = |w: &[f32]| {
        let sd = rms(w);
        let out = w.iter().filter(|s| f64::from(s.abs()) > sd).count();
        out as f64 / WINDOW as f64 / 0.317_310_5
    };
    let windows = x.as_chunks::<WINDOW>().0.iter();
    let n = windows.len() as f64;
    windows.map(|w| of(w)).sum::<f64>() / n
}

fn correlation(a: &[f32], b: &[f32]) -> f64 {
    let both: f64 = a
        .iter()
        .zip(b)
        .map(|(&x, &y)| f64::from(x) * f64::from(y))
        .sum();
    both / (energy(a) * energy(b)).sqrt()
}

/// How far the sound jumps between frames beside its own level: the largest
/// second difference over the peak of the 20 ms around it. A 440 Hz sine
/// gives 0.0033; a jump of a tenth of the level gives 0.1.
pub(super) fn jump(x: &[f32]) -> f32 {
    const HOP: usize = 480;
    let mut worst = 0.0f32;
    for at in (HOP..x.len() - 2 * HOP).step_by(HOP) {
        let around = peak(&x[at - HOP..at + 2 * HOP]);
        let bend = (at..at + HOP)
            .map(|i| (x[i + 1] - 2.0 * x[i] + x[i - 1]).abs())
            .fold(0.0, f32::max);
        if around > 1e-3 {
            worst = worst.max(bend / around);
        }
    }
    worst
}

/// The frequency of a tone, from its rising zero crossings.
fn pitch_of(x: &[f32]) -> f64 {
    let ups: Vec<f64> = x
        .windows(2)
        .enumerate()
        .filter(|(_, w)| w[0] < 0.0 && w[1] >= 0.0)
        .map(|(i, w)| i as f64 + f64::from(w[0] / (w[0] - w[1])))
        .collect();
    (ups.len() - 1) as f64 * SEC as f64 / (ups[ups.len() - 1] - ups[0])
}

/// The mean frequency by energy. Of several tones close together it is the
/// middle, where zero crossings hop about as they beat.
fn middle_of(x: &[f32]) -> f64 {
    let step = bright(x).sqrt();
    2.0 * (step / 2.0).asin() * SEC as f64 / std::f64::consts::TAU
}

/// Share of the energy that is high up (the first difference's, so a rising
/// weight): 2 for white noise, near 0 for a dull sound.
fn bright(x: &[f32]) -> f64 {
    let high: f64 = x.windows(2).map(|w| f64::from(w[1] - w[0]).powi(2)).sum();
    high / energy(x)
}

/// How far under a tone of `hz` everything further than 3 % from it is, in dB
/// (negative: under it): a windowed spectrum of 200 ms at a time, the worst.
fn beside(x: &[f32], hz: f64) -> f64 {
    const N: usize = 9600;
    let turn = std::f64::consts::TAU / N as f64;
    let mut worst = f64::MIN;
    for part in x.as_chunks::<N>().0 {
        // Blackman-Harris: a tone leaks less than -90 dB past four bins
        let seen: Vec<f64> = part
            .iter()
            .enumerate()
            .map(|(i, &s)| {
                let a = turn * i as f64;
                let w = 0.35875 - 0.48829 * a.cos() + 0.14128 * (2.0 * a).cos()
                    - 0.01168 * (3.0 * a).cos();
                w * f64::from(s)
            })
            .collect();
        let all: f64 = seen.iter().map(|s| s * s).sum();
        // the bins within 3 %, 5 Hz apart
        let bin = SEC as f64 / N as f64;
        let bins = (hz * 0.97 / bin).ceil() as usize..=(hz * 1.03 / bin) as usize;
        let near: f64 = bins
            .map(|k| {
                let (mut re, mut im) = (0.0, 0.0);
                for (i, s) in seen.iter().enumerate() {
                    let (sin, cos) = (turn * (k * i % N) as f64).sin_cos();
                    re += s * cos;
                    im += s * sin;
                }
                2.0 * (re * re + im * im) / N as f64
            })
            .sum();
        assert!(near > 1e-6, "no tone of {hz} Hz");
        worst = worst.max(10.0 * ((all - near).max(1e-15) / near).log10());
    }
    worst
}

/// What is left under about 1 kHz (four one-pole lowpasses).
pub(super) fn lows(x: &[f32]) -> Vec<f32> {
    let k = 1.0 - (-std::f32::consts::TAU * 1000.0 / SEC as f32).exp();
    let mut z = [0.0f32; 4];
    x.iter()
        .map(|&s| {
            let mut v = s;
            for z in &mut z {
                *z += k * (v - *z);
                v = *z;
            }
            v
        })
        .collect()
}

/// What is left over about 6 kHz (four one-pole highpasses).
pub(super) fn highs(x: &[f32]) -> Vec<f32> {
    let k = 1.0 - (-std::f32::consts::TAU * 6000.0 / SEC as f32).exp();
    let mut z = [0.0f32; 4];
    x.iter()
        .map(|&s| {
            let mut v = s;
            for z in &mut z {
                *z += k * (v - *z);
                v -= *z;
            }
            v
        })
        .collect()
}

/// A repeatable sequence of numbers from 0 to 1.
pub(super) struct Dice(pub(super) u64);

impl Dice {
    pub(super) fn roll(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }

    fn between(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.roll()
    }

    // Gaussian noise, near enough: twelve rolls
    pub(super) fn noise(&mut self) -> f32 {
        ((0..12).map(|_| self.roll()).sum::<f64>() - 6.0) as f32 * 0.1
    }
}

pub(super) fn within(got: f64, want: f64, share: f64, what: &str) {
    assert!(
        (got / want - 1.0).abs() <= share,
        "{what}: got {got}, wanted {want} ± {}%",
        share * 100.0
    );
}

#[test]
fn measures_know_their_answers() {
    let mut dice = Dice(1);
    let noise: Vec<f32> = (0..2 * SEC).map(|_| dice.noise()).collect();
    for want in [1.0, 4.0, 20.0] {
        let fading: Vec<f32> = noise
            .iter()
            .enumerate()
            .map(|(i, s)| s * 10f32.powf(-3.0 * i as f32 / SEC as f32 / want))
            .collect();
        within(decay_of(&fading), f64::from(want), 0.03, "decay");
        // a decay doesn't look less dense
        assert!(density(&fading) > 0.95, "{}", density(&fading));
    }
    within(density(&noise), 1.0, 0.03, "noise is dense");
    // an echo every 100 samples: one in a hundred sticks out
    let sparse: Vec<f32> = (0..SEC)
        .map(|i| if i % 100 == 0 { noise[i] } else { 0.0 })
        .collect();
    assert!(density(&sparse) < 0.05, "{}", density(&sparse));

    let (a, b) = noise.split_at(SEC);
    assert!(correlation(a, b).abs() < 0.03);
    near(correlation(a, a) as f32, 1.0, 1e-6, "itself");
    let half: Vec<f32> = a.iter().zip(b).map(|(x, y)| x + y).collect();
    near(correlation(a, &half) as f32, 0.707, 0.02, "half shared");

    let mut tone: Vec<f32> = (0..SEC)
        .map(|i| 0.5 * (std::f32::consts::TAU * 440.0 * i as f32 / SEC as f32).sin())
        .collect();
    within(pitch_of(&tone), 440.0, 0.001, "pitch");
    within(middle_of(&tone), 440.0, 0.001, "one tone's middle");
    assert!(jump(&tone) < 0.004, "{}", jump(&tone));
    for s in &mut tone[20_000..] {
        *s += 0.05;
    }
    assert!(jump(&tone) > 0.05, "{}", jump(&tone));
    // a tone moving within 3 %, and with another beside it, 40 dB down
    let two = |other: f64| -> Vec<f32> {
        (0..9600)
            .map(|i| {
                let t = std::f64::consts::TAU * i as f64 / SEC as f64;
                ((2000.0 * t + (3.0 * t).sin()).sin() + other * (2100.0 * t).sin()) as f32
            })
            .collect()
    };
    assert!(beside(&two(0.0), 2000.0) < -80.0);
    near(beside(&two(0.01), 2000.0) as f32, -40.0, 0.5, "beside");
    within(bright(&noise), 2.0, 0.05, "white noise");
    assert!(bright(&lows(&noise)) < 0.05);
}

// ---- the rig ----

// a session whose random draws (the wobble's path, if it draws one) repeat, so
// two of them can be compared
fn seeded(ch: usize, lines: &[&str]) -> Rig {
    set_session_seed(1);
    Rig::new(ch, lines)
}

// `lines`, then `frames` of one channel
fn played(lines: &[&str], frames: usize) -> Vec<f32> {
    seeded(1, lines).play(frames)
}

// a click voice `k` with `reverb` settings, started
fn click_through(ch: usize, reverb: &str) -> Rig {
    let fx = format!("k {{ reverb r {reverb} }}");
    seeded(ch, &[K, &fx, "start k"])
}

// what a click makes of the reverb alone
fn wet(reverb: &str, frames: usize) -> Vec<f32> {
    click_through(1, &format!("mix=1 {reverb}")).play(frames)
}

// a channel of interleaved frames
pub(super) fn channel(out: &[f32], ch: usize, of: usize) -> Vec<f32> {
    out.iter().skip(ch).step_by(of).copied().collect()
}

// `a` and `b` are the same sound: apart by no more than a thousandth of it
pub(super) fn same(a: &[f32], b: &[f32], what: &str) {
    assert_eq!(a.len(), b.len(), "{what}");
    let level = peak(a).max(peak(b));
    assert!(level > 1e-3, "{what}: silent ({level})");
    for (i, (x, y)) in a.iter().zip(b).enumerate() {
        assert!(
            (x - y).abs() <= 1e-3 * level,
            "{what}: frame {i}: {x} against {y}, level {level}"
        );
    }
}

// ---- decay ----

// after the diffusion and the first rounds have run in, to `secs`
fn decays(settings: &str, want: f64, secs: f64) {
    let out = wet(settings, (secs * SEC as f64) as usize);
    let tail = &out[SEC * 2 / 5..];
    assert!(rms(&tail[..2400]) > 1e-5, "{settings}: no tail");
    within(decay_of(tail), want, 0.15, settings);
}

#[test]
fn reverb_decays_in_1s() {
    decays("decay=1s size=0.2 tone=20000 wobble=0", 1.0, 0.8);
    decays("decay=1s size=1 tone=20000 wobble=0", 1.0, 0.8);
}

#[test]
fn reverb_decays_in_4s_small() {
    decays("decay=4s size=0.2 tone=20000 wobble=0", 4.0, 1.2);
}

#[test]
fn reverb_decays_in_4s_big() {
    decays("decay=4s size=1 tone=20000 wobble=0", 4.0, 1.2);
}

#[test]
fn reverb_decays_in_20s_small() {
    decays("decay=20s size=0.2 tone=20000 wobble=0", 20.0, 2.2);
}

#[test]
fn reverb_decays_in_20s_big() {
    decays("decay=20s size=1 tone=20000 wobble=0", 20.0, 2.2);
}

#[test]
fn reverb_decays_as_set_with_the_default_wobble() {
    // judged under 1 kHz: moving reads may cost some of the highest highs. A
    // small space goes round most often
    let out = wet("decay=2s size=0.2 tone=20000", SEC);
    within(
        decay_of(&lows(&out)[SEC * 2 / 5..]),
        2.0,
        0.15,
        "with wobble",
    );
}

#[test]
fn reverb_decay_holds_while_size_moves() {
    let mut rig = click_through(1, "mix=1 decay=2s size=0.2 tone=20000 wobble=0");
    rig.play(SEC * 2 / 5);
    rig.say("k.r size=1 over 1b");
    let out = rig.play(BEAT);
    within(decay_of(&lows(&out)), 2.0, 0.25, "while size glides");
}

// ---- mix, gain, pre ----

#[test]
fn reverb_mix_0_is_no_reverb() {
    let run = |fx: &[&str]| {
        let mut rig = seeded(2, &[S, "s pan=0.3", K, "group g { s; k }"]);
        rig.lines(fx);
        rig.say("start g");
        rig.play(SEC / 5)
    };
    let without = run(&[]);
    for fx in [
        "g.s { reverb r mix=0 }",
        "g { reverb r mix=0 }",
        "g { reverb r mix=0 size=1 decay=60s pre=0 wobble=1 }",
    ] {
        assert_eq!(run(&[fx]), without, "{fx}");
    }
}

#[test]
fn reverb_mix_and_gain_are_as_every_effect() {
    // nothing wet yet on the first frame: dry times 1 - mix, 0.3 by default
    near(
        click_through(1, "").play(10)[0],
        0.7 * A,
        1e-4,
        "the default",
    );
    let wet = wet("wobble=0", SEC / 4);
    let half = click_through(1, "wobble=0 mix=0.5 gain=0.5").play(SEC / 4);
    near(half[0], 0.5 * 0.5 * A, 1e-4, "dry");
    let want: Vec<f32> = wet[1..].iter().map(|s| 0.25 * s).collect();
    same(&half[1..], &want, "wet, half of it at half the gain");
}

#[test]
fn reverb_pre_is_the_gap_before_it() {
    const LONG: usize = SEC * 3 / 10;
    let now = wet("pre=0 wobble=0", LONG);
    assert!(peak(&now[..SEC / 10]) > 1e-3, "sounds within 100 ms");
    // 10 ms is the default
    for (pre, frames) in [("", 480), ("pre=100", 4800), ("pre=0.25s", 12_000)] {
        let later = wet(&format!("{pre} wobble=0"), LONG);
        // a read between frames may reach a frame or two ahead
        assert_eq!(peak(&later[..frames - 2]), 0.0, "{pre}: too early");
        same(&later[frames..], &now[..LONG - frames], pre);
    }
}

#[test]
fn reverb_has_no_hole_before_the_loop_answers() {
    for size in ["0.2", "1"] {
        let out = wet(&format!("size={size} pre=0"), SEC * 3 / 10);
        let on = out.iter().position(|s| s.abs() > 1e-4).expect("a sound");
        assert!(on < SEC / 20, "size {size}: starts at {on}");
        let blocks: Vec<f64> = out[on..]
            .as_chunks::<1200>()
            .0
            .iter()
            .map(|b| rms(b))
            .collect();
        let loudest = blocks.iter().copied().fold(0.0, f64::max);
        for (i, b) in blocks.iter().enumerate() {
            assert!(*b > 0.02 * loudest, "size {size}: hole at {} ms", i * 25);
        }
    }
}

// ---- how it sounds ----

#[test]
fn reverb_is_as_dense_as_noise_from_100ms() {
    for settings in ["size=0.7 tone=20000 wobble=0", "tone=20000"] {
        let out = wet(settings, SEC * 2 / 5);
        for from in [100, 200, 300] {
            let got = density(&out[from * 48..(from + 100) * 48]);
            assert!(got > 0.9, "{settings}: {got} at {from} ms");
        }
    }
}

#[test]
fn reverb_left_and_right_differ() {
    for size in ["0", "0.7", "1"] {
        let out = click_through(2, &format!("mix=1 size={size}")).play(SEC / 4);
        let (l, r) = (channel(&out, 0, 2), channel(&out, 1, 2));
        let c = correlation(&l, &r);
        assert!(c.abs() < 0.3, "size {size}: {c}");
        let sides = 20.0 * (rms(&l) / rms(&r)).log10();
        assert!(sides.abs() < 3.0, "size {size}: {sides} dB to the left");
    }
}

#[test]
fn reverb_of_one_side_is_heard_on_both() {
    let mut rig = seeded(
        2,
        &["voice k from \"click\" pan=-1", "k { reverb r mix=1 }"],
    );
    rig.say("start k");
    let out = rig.play(SEC / 5);
    let (l, r) = (rms(&channel(&out, 0, 2)), rms(&channel(&out, 1, 2)));
    assert!(r > 0.25 * l && l > 0.25 * r, "left {l}, right {r}");
}

#[test]
fn reverb_in_8_channels() {
    let click = |on: &[usize]| -> Vec<f32> {
        let mut x = vec![0.0; 8 * 4800];
        for &c in on {
            x[c] = A;
        }
        x
    };
    // on every channel, on the sixth alone, and a mono voice
    let all: Vec<usize> = (0..8).collect();
    for (name, channels, samples) in [
        ("all", 8, click(&all)),
        ("one", 8, click(&[5])),
        ("mono", 1, click(&[0])[..4800].to_vec()),
    ] {
        sample_rate::set(48_000);
        let track = AudioFile::new("t", "wav", 48000, channels, 16, samples);
        let (mut cp, mut c) = setup(8, vec![track]);
        c.apply(cp.boot());
        for line in [
            "voice k from \"t\"",
            "k { reverb r mix=1 decay=1s }",
            "start k",
        ] {
            run(&mut cp, &mut c, line);
        }
        let out = render(&mut c, 8, SEC / 8);
        assert!(out.iter().all(|s| s.is_finite()), "{name}");
        let sides: Vec<Vec<f32>> = (0..8).map(|i| channel(&out, i, 8)).collect();
        let loudest = sides.iter().map(|s| rms(s)).fold(0.0, f64::max);
        assert!(loudest > 1e-4, "{name}: silent");
        for (i, side) in sides.iter().enumerate() {
            assert!(rms(side) > 0.1 * loudest, "{name}: channel {i} is quiet");
        }
        let c = correlation(&sides[0], &sides[1]);
        assert!(c.abs() < 0.3, "{name}: {c}");
        for i in 0..8 {
            for j in 0..i {
                let c = correlation(&sides[i], &sides[j]);
                assert!(c.abs() < 0.9, "{name}: {i} and {j} are the same: {c}");
            }
        }
    }
}

#[test]
fn reverb_tone_makes_the_highs_die_sooner() {
    // how much brightness is left 0.3 s later
    let left = |tone: &str| {
        let out = wet(&format!("{tone} wobble=0"), SEC * 3 / 5);
        bright(&out[SEC / 2..]) / bright(&out[SEC / 5..SEC * 3 / 10])
    };
    let (usual, open) = (left(""), left("tone=20000"));
    assert!(usual < 0.8, "the default: {usual}");
    assert!(open > 0.8, "tone=20000: {open}");
}

#[test]
fn reverb_highs_above_tone_die_four_times_as_fast() {
    for size in ["0.2", "1"] {
        // far above 1000 Hz: 4 s become 1 s
        let settings = format!("size={size} tone=1000 decay=4s wobble=0");
        let high = highs(&wet(&settings, SEC * 7 / 10));
        within(decay_of(&high[SEC * 2 / 5..]), 1.0, 0.25, &settings);
    }
    // and far under it nothing changes
    let low = lows(&wet("size=0.2 tone=8000 decay=1s wobble=0", SEC * 7 / 10));
    within(decay_of(&low[SEC * 2 / 5..]), 1.0, 0.25, "the lows");
}

// the level of a sine that plays on through the reverb, every 50 ms
fn sway(wobble: &str) -> f64 {
    let fx = format!("w {{ reverb r mix=1 decay=300ms size=0.5 {wobble} }}");
    let mut rig = seeded(1, &["voice w { wave s freq=3000 }", &fx, "start w"]);
    rig.play(SEC * 3 / 10);
    let levels: Vec<f64> = rig
        .play(SEC * 2 / 5)
        .as_chunks::<2400>()
        .0
        .iter()
        .map(|b| rms(b))
        .collect();
    let most = levels.iter().copied().fold(0.0, f64::max);
    let least = levels.iter().copied().fold(f64::MAX, f64::min);
    assert!(most > 1e-3, "{wobble}: silent");
    1.0 - least / most
}

#[test]
fn reverb_wobble_moves_a_steady_tone() {
    let still = sway("wobble=0");
    assert!(still < 0.01, "wobble=0 is still: {still}");
    // 0.3, the default
    let usual = sway("");
    assert!(usual > 0.03, "the default: {usual}");
    let thick = sway("wobble=1");
    assert!(thick > 0.1, "wobble=1: {thick}");
}

#[test]
fn reverb_adds_up_and_repeats_itself_when_still() {
    // two clicks are one click, and the same again later: started while it
    // plays, and started again while it rings
    const LONG: usize = SEC * 3 / 10;
    let alone = wet("decay=2s wobble=0", LONG);
    let twice = |lines: &[&str], settings: &str| {
        let mut rig = click_through(1, &format!("mix=1 decay=2s {settings}"));
        let mut out = rig.play(400);
        rig.lines(lines);
        out.extend(rig.play(5600));
        rig.say("start k");
        out.extend(rig.play(LONG - 6000));
        // take the first one out
        let second: Vec<f32> = out[6000..]
            .iter()
            .zip(&alone[6000..])
            .map(|(a, b)| a - b)
            .collect();
        second
    };
    let want = &alone[..LONG - 6000];
    same(&twice(&[], "wobble=0"), want, "playing");
    same(&twice(&["stop k"], "wobble=0"), want, "ringing");
    // with a wobble no two are the same
    let c = correlation(&twice(&[], "wobble=1"), want);
    assert!(c < 0.9, "{c}");
}

#[test]
fn reverb_does_not_hold_dc() {
    // the rumble filter at the input takes a constant out; in a loop of 60 s
    // it would add up to many times itself
    let mut rig = seeded(1, &[DC, "v { reverb r mix=1 decay=60s }", "start v"]);
    rig.play(SEC * 2 / 5);
    let out = rig.play(SEC / 5);
    let mean = |x: &[f32]| x.iter().sum::<f32>() / x.len() as f32;
    assert!(mean(&out).abs() <= 0.5 * A, "{}", mean(&out));
    rig.say("stop v");
    rig.play(SEC * 2 / 5);
    let out = rig.play(SEC / 5);
    assert!(mean(&out).abs() < 0.05, "left over: {}", mean(&out));
}

// ---- size ----

// a sine that has filled the reverb and plays on
fn humming(reverb: &str) -> Rig {
    let fx = format!("s {{ reverb r mix=1 {reverb} }}");
    let mut rig = seeded(1, &[S, &fx, "start s"]);
    rig.play(SEC / 4);
    rig
}

#[test]
fn reverb_sizes_are_different_spaces() {
    let sizes = ["0", "0.5", "1"];
    let outs = sizes.map(|s| wet(&format!("size={s} pre=0 wobble=0"), SEC / 5));
    for (i, a) in outs.iter().enumerate() {
        assert!(rms(a) > 1e-4, "size {}: silent", sizes[i]);
        for (j, b) in outs.iter().enumerate().take(i) {
            let c = correlation(a, b);
            assert!(c < 0.7, "{} and {}: {c}", sizes[i], sizes[j]);
        }
    }
}

#[test]
fn reverb_size_slides_a_ringing_tone_smoothly() {
    // what rings goes round many times and is bent on each round, so growing
    // slides it down, and shrinking up, by far more than one round's 3 %
    for (from, to, down) in [("0.8", "1", true), ("1", "0.8", false)] {
        let mut rig = humming(&format!("size={from} decay=20s wobble=0 pre=0"));
        rig.say("stop s");
        // the last of the sine leaves the diffusion
        rig.play(SEC * 2 / 5);
        rig.say(&format!("s.r size={to}"));
        // 100 ms seen every 50 ms; positive is the way it should go
        let slide = rig.play(SEC * 3 / 5);
        let pitches: Vec<f64> = slide
            .windows(4800)
            .step_by(2400)
            .map(|b| (middle_of(b) / 440.0).ln() * if down { -1.0 } else { 1.0 })
            .collect();
        let told = format!("{from} to {to}: {pitches:.3?}");
        assert!(pitches[0].abs() < 0.05, "it starts from its pitch: {told}");
        // the eight echoes beat, so a window may lean a little either way
        for w in pitches.windows(2) {
            let step = w[1] - w[0];
            assert!(step.abs() < 0.05, "it jumps by {step}: {told}");
        }
        assert!(jump(&slide) < SMOOTH, "a click: {}", jump(&slide));
        let part = |n: usize| pitches[3 * n..3 * n + 3].iter().sum::<f64>() / 3.0;
        assert!(part(0) < part(1) && part(1) < part(2), "the way: {told}");
        // more than one round's 3 %
        assert!(part(2) > 0.05, "it slides on: {told}");
        // the change settles and the old tail goes; a new note is in tune
        rig.play(SEC * 4 / 5);
        rig.say("s.r decay=200ms");
        rig.play(SEC * 2 / 5);
        rig.say("start s");
        rig.play(SEC / 5);
        let new = pitch_of(&rig.play(SEC / 5));
        within(new, 440.0, 0.002, "a new note");
    }
}

// a steady 2 kHz through a still reverb while `moves` changes its size slowly
fn clean_while(setup: &str, moves: &str) {
    let fx = format!("w {{ reverb r size=0.7 decay=2s tone=20000 wobble=0 pre=0 mix=1{setup} }}");
    let mut rig = seeded(1, &["voice w { wave s freq=2000 }", &fx, "start w"]);
    rig.play(SEC / 2);
    if !moves.is_empty() {
        rig.say(moves);
    }
    // until what was heard before the change, and the start of the sine, are
    // 45 dB down
    rig.play(SEC * 3 / 2);
    let off = beside(&rig.play(SEC * 4 / 5), 2000.0);
    assert!(off <= -45.0, "{setup}{moves}: {off} dB beside the sine");
}

#[test]
fn reverb_slow_size_glide_is_clean() {
    clean_while("", "w.r size=0.75 over 6s");
}

#[test]
fn reverb_slow_lfo_on_size_is_clean() {
    clean_while("; lfo l to=r.size depth=0.01 freq=8s", "");
}

#[test]
fn reverb_size_change_arrives() {
    // the whole range takes about 4 s, so an eighth of it half a second
    let want = wet("size=1 decay=300ms wobble=0", SEC / 4);
    let mut rig = seeded(
        1,
        &[
            K,
            "k { reverb r mix=1 size=0.875 decay=300ms wobble=0 }",
            // the click comes round every second, which keeps the voice at
            // work, and its tail is long gone by then
            "k loop=forward",
            "start k",
            "k.r size=1",
        ],
    );
    rig.play(SEC);
    let c = correlation(&rig.play(SEC / 4), &want);
    assert!(c > 0.9, "as if it had been made that big: {c}");
}

// ---- no jumps ----

// a steady 440 Hz gives 0.0033, a jump of a tenth of the level 0.1
pub(super) const SMOOTH: f32 = 0.03;

// one sine through a reverb that starts with `from`: each change, and the
// frames after it, may not jump
fn no_jumps(from: &str, changes: &[(&str, usize)]) {
    let mut rig = humming(from);
    // so that the ends are looked at too
    let mut last = rig.play(1440);
    for (change, frames) in changes {
        rig.say(&format!("s.r {change}"));
        let mut out = last.split_off(last.len() - 1440);
        out.extend(rig.play(*frames));
        assert!(out.iter().all(|s| s.is_finite()), "{change}");
        assert!(jump(&out) < SMOOTH, "{change}: {}", jump(&out));
        last = out;
    }
}

#[test]
fn reverb_size_glides_without_a_jump() {
    no_jumps(
        "size=0 decay=1s",
        // the way back is in `reverb_sudden_size_has_no_jump`
        &[("size=1 over 4b", 33 * BEAT / 8)],
    );
}

#[test]
fn reverb_sudden_size_has_no_jump() {
    no_jumps(
        "size=0 decay=1s",
        &[("size=1", SEC / 2), ("size=0", SEC * 3 / 10)],
    );
}

#[test]
fn reverb_decay_glides_without_a_jump() {
    no_jumps(
        "decay=100ms",
        &[
            ("decay=60s over 1b", 5 * BEAT / 4),
            ("decay=100ms over 0.5b", 3 * BEAT / 4),
        ],
    );
}

#[test]
fn reverb_sudden_decay_tone_and_wobble_have_no_jump() {
    no_jumps(
        "decay=100ms tone=200 wobble=0",
        &[
            ("decay=60s", SEC / 5),
            ("decay=500ms", SEC / 6),
            ("tone=20000", SEC / 6),
            ("wobble=1", SEC / 5),
            ("wobble=0", SEC / 6),
            ("tone=200", SEC / 6),
            ("decay=100ms", SEC / 6),
        ],
    );
}

#[test]
fn reverb_sudden_pre_has_no_jump() {
    no_jumps(
        "decay=300ms pre=0",
        &[
            ("pre=250ms", SEC * 2 / 5),
            ("pre=10ms", SEC / 5),
            // half a cycle of the sine further, the worst there is
            ("pre=11.136ms", SEC / 10),
            // each inside the crossfade of the one before
            ("pre=100ms", 480),
            ("pre=3ms", 480),
            ("pre=250ms", 480),
            ("pre=0", SEC / 5),
        ],
    );
}

#[test]
fn reverb_every_other_setting_glides_without_a_jump() {
    const BIT: usize = 2 * BEAT / 5;
    no_jumps(
        "decay=500ms tone=200 wobble=0 pre=0 gain=0.2",
        &[
            ("tone=20000 over 0.25b", BIT),
            ("wobble=1 over 0.25b", BIT),
            ("pre=250ms over 0.5b", BEAT),
            ("pre=0 over 0.5b", BEAT),
            ("gain=1 over 0.25b", BIT),
            ("mix=0 over 0.25b", BIT),
        ],
    );
}

#[test]
fn reverb_last_of_many_pres_is_where_it_ends() {
    let want = wet("pre=78.2ms wobble=0", BEAT / 2);
    let mut rig = click_through(1, "mix=1 pre=0 wobble=0");
    for pre in ["100ms", "3ms", "78.2ms"] {
        rig.say(&format!("k.r pre={pre}"));
        rig.play(480);
    }
    rig.play(SEC / 10);
    rig.lines(&["cut k", "start k"]);
    same(&rig.play(BEAT / 2)[300..], &want[300..], "the last pre");
}

#[test]
fn reverb_moved_by_an_lfo_and_an_env() {
    let run = |moves: &str| {
        let fx = format!("s {{ reverb r mix=1 decay=400ms tone=2000 pre=20ms; {moves} }}");
        seeded(1, &[S, &fx, "start s"]).play(SEC * 3 / 10)
    };
    let plain = run("");
    // slow and small enough to be no more than a bend
    for by in [
        "lfo w to=r.size depth=0.2 freq=1hz",
        "lfo w to=r.tone depth=1000 freq=1hz",
        "lfo w to=r.pre depth=5 freq=1hz",
        "env e to=r.decay depth=300 attack=300ms",
        "env e to=r.wobble depth=0.3 attack=300ms",
    ] {
        let out = run(by);
        assert!(out.iter().all(|s| s.is_finite()), "{by}");
        let jump = jump(&out[SEC / 5..]);
        assert!(jump < SMOOTH, "{by}: {jump}");
        let apart: Vec<f32> = out.iter().zip(&plain).map(|(a, b)| a - b).collect();
        assert!(peak(&apart) > 1e-3, "{by}: nothing moves");
    }
}

// ---- it never runs away ----

// one setting line of the whole range, its ends included
fn any_settings(dice: &mut Dice) -> String {
    let mut pick = |lo: f64, hi: f64| match dice.roll() {
        r if r < 0.15 => lo,
        r if r > 0.85 => hi,
        _ => dice.between(lo, hi),
    };
    format!(
        "size={:.3} decay={:.0}ms tone={:.0} wobble={:.3} pre={:.1}ms mix=1",
        pick(0.0, 1.0),
        pick(100.0, 60_000.0),
        pick(200.0, 20_000.0),
        pick(0.0, 1.0),
        pick(0.0, 250.0)
    )
}

const LOUD: &str = "voice n { wave h shape=noise }";

// loud input for `on` frames, then what is left for `off`: the level may not
// rise any more
fn stays_calm(rig: &mut Rig, on: usize, off: usize, what: &str) {
    let mut most = 0.0f64;
    for _ in 0..on.div_ceil(4800) {
        let out = rig.play(4800);
        assert!(out.iter().all(|s| s.is_finite()), "{what}");
        most = most.max(rms(&out));
    }
    assert!(most > 1e-3, "{what}: silent");
    rig.say("stop n");
    // what is still in `pre` and the diffusion arrives
    most = most.max(rms(&rig.play(SEC / 2)));
    let mut levels = Vec::new();
    for _ in 0..off.div_ceil(SEC / 4) {
        let out = rig.play(SEC / 4);
        assert!(out.iter().all(|s| s.is_finite()), "{what}");
        levels.push(rms(&out));
    }
    // two resonances close together beat, so a quarter second may be
    // a little louder than the one before; never than the loudest so far
    let told = format!("{what}: {most}, then {levels:?}");
    assert!(levels.iter().all(|l| *l <= 1.1 * most), "it grows: {told}");
    assert!(levels.windows(2).all(|w| w[1] <= 1.5 * w[0]), "{told}");
    assert!(
        levels[levels.len() - 1] <= 1.4 * levels[0],
        "it grows: {told}"
    );
}

#[test]
fn reverb_stays_calm_with_random_settings() {
    // a hundred settings, one after another in the same reverb, half of them
    // gliding in
    let mut dice = Dice(7);
    let mut rig = seeded(1, &[LOUD, "n { reverb r mix=1 }", "start n"]);
    for i in 0..100 {
        let settings = any_settings(&mut dice);
        let over = if i % 2 == 0 { " over 5ms" } else { "" };
        rig.say(&format!("n.r {settings}{over}"));
        let out = rig.play(480);
        assert!(out.iter().all(|s| s.is_finite()), "{settings}");
        assert!(peak(&out) < 100.0, "{settings}: {}", peak(&out));
    }
    rig.say("n.r size=0.3 decay=60s tone=20000 pre=0");
    stays_calm(&mut rig, SEC / 4, SEC / 2, "after a hundred");
}

#[test]
fn reverb_stays_calm_at_its_longest() {
    for settings in [
        "size=0 decay=60s tone=20000 wobble=1 pre=0",
        "size=1 decay=60s tone=20000 wobble=0 pre=0",
    ] {
        let fx = format!("n {{ reverb r mix=1 {settings} }}");
        let mut rig = seeded(1, &[LOUD, &fx, "start n"]);
        stays_calm(&mut rig, SEC / 5, SEC / 2, settings);
    }
}

/// The whole of it: a hundred settings, 30 s of loud input each, in stereo.
/// `cargo test --release -p descant reverb_soak -- --ignored`
#[test]
#[ignore = "50 minutes of sound; run by hand in release"]
fn reverb_soak() {
    std::thread::scope(|scope| {
        for t in 0..10u64 {
            scope.spawn(move || {
                let mut dice = Dice(100 + t);
                for _ in 0..10 {
                    let settings = any_settings(&mut dice);
                    let fx = format!("n {{ reverb r {settings} }}");
                    let mut rig = seeded(2, &[LOUD, &fx, "start n"]);
                    stays_calm(&mut rig, 30 * SEC, 5 * SEC, &settings);
                }
            });
        }
    });
}

#[test]
fn reverb_lines_from_the_plan() {
    let mut rig = seeded(
        2,
        &[
            "voice pads from \"sine\" loop=forward",
            "voice snare from \"burst\"",
        ],
    );
    let mut out = Vec::new();
    for line in [
        "pads { reverb r size=0.8 decay=6s mix=0.4 }",
        "snare { reverb r size=0.2 decay=500ms wobble=0 }",
        "start pads snare",
        "pads.r decay=20s over 8b",
        "pads.r size=0.2 and pads.r decay=1s over 4b",
    ] {
        assert_eq!(rig.say(line), "", "{line}");
        out.extend(rig.play(BEAT / 6));
    }
    assert!(out.iter().all(|s| s.is_finite()));
    assert!(peak(&out) > 0.1);
}

#[test]
fn reverb_does_not_change_other_voices() {
    let alone = played(&[S, "start s"], BEAT);
    let with = played(&[S, "start s", K, "k { reverb r mix=1 }"], BEAT);
    assert_eq!(alone, with);
    // a reverb on a voice that never plays is silent
    assert_eq!(peak(&played(&[K, "k { reverb r }"], BEAT)), 0.0);
}

#[test]
fn two_reverbs_and_a_delay_in_a_chain() {
    // the delay's one echo comes out of the reverb a beat late
    let one = wet("decay=1s wobble=0", BEAT / 4);
    let mut rig = seeded(
        1,
        &[
            K,
            "k { delay d time=0.5b fb=0 mix=1; reverb r mix=1 decay=1s wobble=0 }",
            "start k",
        ],
    );
    let out = rig.play(BEAT * 3 / 4);
    assert!(peak(&out[..BEAT / 2 - 3]) < 1e-6);
    let c = correlation(&out[BEAT / 2..], &one);
    assert!(c > 0.95, "{c}");
    // two in a row, and the second isn't the first again
    let out = played(
        &[
            K,
            "k { reverb a mix=1 decay=1s; reverb b mix=1 size=0.2 decay=1s }",
            "start k",
        ],
        BEAT / 4,
    );
    assert!(out.iter().all(|s| s.is_finite()) && rms(&out) > 1e-5);
}

// ---- tails ----

const TAIL: &str = "k { reverb r mix=1 decay=2s }";

#[test]
fn reverb_rings_out_after_stop_and_pause() {
    // the click is all the voice says, so ending it changes nothing; the
    // wobble goes on as it was
    let mut through = seeded(1, &[K, TAIL, "start k"]);
    let want = through.play(SEC / 4);
    assert!(rms(&want[SEC / 5..]) > 1e-4);
    for how in ["stop k", "stop all", "pause k"] {
        let mut rig = seeded(1, &[K, TAIL, "start k"]);
        let mut got = rig.play(400);
        rig.say(how);
        got.extend(rig.play(SEC / 4 - 400));
        same(&got, &want, how);
    }
}

#[test]
fn reverb_of_a_group_and_of_a_member_ring_out() {
    let lines = |on: &str| [K.into(), "group g { k }".into(), format!("{on} {TAIL_FX}")];
    for (on, how) in [("g", "stop g"), ("g.k", "stop g"), ("g.k", "stop g.k")] {
        let lines = lines(on);
        let mut lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        lines.extend(["g gain=0.5", "start g"]);
        let want = seeded(1, &lines).play(SEC / 8);
        let mut rig = seeded(1, &lines);
        let mut got = rig.play(400);
        rig.say(how);
        got.extend(rig.play(SEC / 8 - 400));
        same(&got, &want, &format!("{on}, {how}"));
    }
}

const TAIL_FX: &str = "{ reverb r mix=1 decay=2s }";

#[test]
fn reverb_state_shows_a_ringing_voice_stopped() {
    let mut rig = seeded(1, &[K, TAIL]);
    let stopped = rig.cp.state(None).unwrap();
    rig.say("start k");
    rig.play(400);
    rig.say("stop k");
    assert!(peak(&rig.play(BEAT / 4)) > 1e-3, "it rings");
    assert_eq!(rig.cp.state(None).unwrap(), stopped);
}

#[test]
fn reverb_goes_quiet_and_sleeps() {
    let mut rig = click_through(1, "mix=1 decay=300ms");
    rig.play(400);
    rig.say("stop k");
    let out = rig.play(3 * SEC);
    // -90 dB is passed at about 450 ms; a longest path later it sleeps, and
    // that is exact silence
    assert!(peak(&out[..SEC / 10]) > 1e-3);
    assert_eq!(peak(&out[5 * SEC / 2..]), 0.0);
    // nothing old comes back when it could last longer
    rig.say("k.r decay=60s size=1");
    assert_eq!(peak(&rig.play(BEAT / 4)), 0.0);
}

#[test]
fn reverb_is_not_put_to_sleep_before_it_has_spoken() {
    // a quarter of a second of silence between the click and its reverb
    let mut rig = click_through(1, "mix=1 pre=250ms size=1 wobble=0");
    rig.play(100);
    rig.say("stop k");
    let out = rig.play(SEC * 2 / 5);
    let want = wet("pre=250ms size=1 wobble=0", SEC * 2 / 5 + 100);
    same(&out, &want[100..], "the gap is waited out");
}

#[test]
fn reverb_glides_while_it_rings() {
    let mut rig = click_through(1, "mix=1 decay=1s tone=20000 wobble=0");
    rig.play(400);
    rig.say("stop k");
    rig.play(SEC / 5);
    rig.say("k.r decay=30s over 0.25b");
    rig.play(SEC * 2 / 5);
    let out = rig.play(SEC * 2 / 5);
    assert!(decay_of(&out) > 10.0, "held up: {}", decay_of(&out));
    // let go again
    rig.say("k.r decay=500ms over 0.1b");
    rig.play(SEC / 5);
    within(decay_of(&rig.play(SEC / 4)), 0.5, 0.35, "let go");
    // and fades to nothing
    rig.say("k.r gain=0 over 0.1b");
    let out = rig.play(BEAT / 5);
    assert!(peak(&out[..1000]) > 1e-5);
    assert_eq!(peak(&out[BEAT / 10 + 10..]), 0.0);
}

#[test]
fn stopping_or_removing_the_reverb_silences_a_ringing_voice() {
    for how in ["stop k.r", "remove k.r", "pause k.r"] {
        let mut rig = seeded(1, &[K, TAIL, "start k"]);
        rig.play(400);
        rig.say("stop k");
        assert!(peak(&rig.play(BEAT / 4)) > 1e-3);
        rig.say(how);
        assert_eq!(peak(&rig.play(BEAT / 4)), 0.0, "{how}");
        if how == "pause k.r" {
            rig.say("resume k.r");
            assert!(peak(&rig.play(BEAT / 4)) > 1e-3, "its memory was kept");
        }
    }
}

#[test]
fn a_reverb_taken_off_a_playing_voice_leaves_it_dry() {
    let dry = played(&[S, "start s"], 6000);
    for how in ["pause s.r", "remove s.r"] {
        let mut rig = seeded(1, &[S, "s { reverb r mix=0.5 }", "start s"]);
        rig.play(3000);
        rig.say(how);
        assert_eq!(rig.play(3000), dry[3000..], "{how}");
    }
    // `stop` forgot what it held
    let mut rig = seeded(1, &[K, TAIL, "start k"]);
    rig.play(4000);
    rig.lines(&["stop k.r", "start k.r"]);
    assert_eq!(peak(&rig.play(BEAT / 4)), 0.0);
}

#[test]
fn removing_the_owner_fades_in_5ms() {
    for (lines, how) in [
        (vec![DC, "v { reverb r mix=0 }", "start v"], "remove v"),
        (
            vec![DC, "group g { v }", "g { reverb r mix=0 }", "start g"],
            "remove g",
        ),
        (
            vec![DC, "group g { v }", "g.v { reverb r mix=0 }", "start g"],
            "remove g",
        ),
    ] {
        let mut rig = seeded(1, &lines);
        near(rig.play(1000)[999], A, 1e-3, how);
        rig.say(how);
        faded(&rig.play(600), A);
    }
    // while it rings: gone, and the name is free for a new one
    let mut rig = seeded(1, &[K, TAIL, "start k"]);
    rig.play(400);
    rig.say("stop k");
    let before = rig.play(6000);
    rig.say("remove k");
    let out = rig.play(BEAT);
    near(
        out[0],
        before[5999],
        step(&before) + 0.01 * A,
        "no step at the start",
    );
    assert_eq!(peak(&out[242..]), 0.0, "gone after 5 ms");
    rig.lines(&[K, TAIL]);
    assert_eq!(peak(&rig.play(BEAT / 4)), 0.0, "the new one is empty");
    rig.say("start k");
    assert!(peak(&rig.play(BEAT / 4)) > 1e-3, "and works");
}

#[test]
fn cut_silences_a_reverb() {
    for (first, how) in [
        ("stop k", "cut"),
        ("stop k", "cut k"),
        ("k gain=1", "cut"),
        ("k gain=1", "cut k"),
    ] {
        let mut rig = seeded(1, &[K, TAIL, "start k"]);
        rig.play(400);
        rig.say(first);
        assert!(peak(&rig.play(3000)) > 1e-3);
        assert_eq!(rig.say(how), "", "{how}");
        let out = rig.play(BEAT / 4);
        assert_eq!(peak(&out[242..]), 0.0, "{first}, {how}");
    }
    // nothing old under the next note
    let fresh = wet("decay=2s wobble=0", BEAT / 2);
    let mut rig = click_through(1, "mix=1 decay=2s wobble=0");
    rig.play(1000);
    rig.say("cut k and start k");
    let out = rig.play(BEAT / 2);
    same(&out[300..], &fresh[300..], "starts anew");
}

#[test]
fn cut_of_a_member_leaves_the_groups_reverb() {
    let lines = [
        K,
        "group g { k }",
        "g { reverb r mix=1 decay=2s wobble=0 }",
        "g.k { reverb m mix=0.5 pre=250ms decay=1s }",
        "start g",
    ];
    let mut rig = seeded(1, &lines);
    rig.play(400);
    rig.say("cut g.k");
    let out = rig.play(BEAT);
    // the dry half of the click is in the group's reverb already; what the
    // member would have added 250 ms later is gone
    let want: Vec<f32> = wet("decay=2s wobble=0", BEAT + 400)[400..]
        .iter()
        .map(|s| 0.5 * s)
        .collect();
    same(&out, &want, "the group's own");
    rig.say("cut g");
    assert_eq!(peak(&rig.play(BEAT)[242..]), 0.0);
}

#[test]
fn a_buffer_records_a_ringing_reverb() {
    let mut rig = seeded(
        1,
        &[
            K,
            "k { reverb r mix=1 decay=2s wobble=0 }",
            "buffer take from=k length=12000f",
            "start k take",
        ],
    );
    let mut want = rig.play(400);
    rig.say("stop k");
    want.extend(rig.play(11_600));
    rig.play(1000);
    rig.lines(&["cut k", "voice re from take"]);
    rig.play(1000);
    rig.say("start re");
    let c = correlation(&rig.play(11_000), &want[..11_000]);
    assert!(c > 0.99, "{c}");
}

// ---- waiting lines ----

#[test]
fn a_waiting_line_makes_a_reverb_and_waiting_lines_change_it() {
    let mut rig = seeded(1, &[K]);
    rig.say("wait 1 by main then k { reverb r mix=1 wobble=0 }");
    assert!(!rig.cp.state(None).unwrap().contains("reverb"));
    rig.play(BEAT + 100);
    assert!(rig.cp.state(None).unwrap().contains("reverb r"));
    for line in [
        "k.r size=0.2 at 1",
        "k.r decay=500ms at 1",
        "k.r tone=2000 at 1",
        "k.r pre=100ms at 1",
        "k.r gain=0.5 at 1",
        // typed after one that waits: the waiting one still wins
        "k.r gain=0.8",
    ] {
        rig.say(line);
    }
    rig.play(4 * BEAT);
    let text = rig.cp.state(None).unwrap();
    for word in [
        "size=0.2",
        "decay=500ms",
        "tone=2000",
        "wobble=0",
        "pre=100ms",
        "mix=1",
        "gain=0.5",
    ] {
        assert!(text.contains(word), "{word}: {text}");
    }
    // the engine has them too. The voice slept through the change of size,
    // so `size` isn't compared here
    rig.say("k.r size=0.7 decay=4s tone=6000");
    rig.say("cut k and start k");
    let out = rig.play(BEAT);
    assert_eq!(peak(&out[..4798]), 0.0, "pre");
    assert!(peak(&out[4800..]) > 1e-3);
}

#[test]
fn a_waiting_reverb_is_dropped_with_its_owner() {
    let mut rig = seeded(1, &[K]);
    rig.say("wait 1 by main then k { reverb r }");
    let said = rig.say("remove k");
    assert!(said.contains("W103"), "{said}");
    assert_eq!(peak(&rig.play(2 * BEAT)), 0.0);
    // a waiting change goes with its reverb
    let mut rig = seeded(1, &[K, TAIL, "k.r size=1 at 1"]);
    let said = rig.say("remove k.r");
    assert!(said.contains("W103"), "{said}");
    rig.play(2 * BEAT);
    rig.lines(&[TAIL, "start k"]);
    assert!(peak(&rig.play(BEAT / 4)) > 1e-3, "a new one works");
}

#[test]
fn cut_a_reverb_at_a_beat_and_in_a_script() {
    let mut rig = seeded(1, &[K, TAIL, "start k", "cut k at 1"]);
    let out = rig.play(BEAT + 1000);
    assert!(peak(&out[BEAT - 1000..BEAT - 2]) > 1e-4);
    assert_eq!(peak(&out[BEAT + 244..]), 0.0);
    let mut rig = seeded(1, &[K]);
    rig.script("k { reverb r mix=1 }\nstart k\nwait 0.5\ncut\n");
    rig.play_script(BEAT / 2 + 500);
    assert_eq!(peak(&rig.play(BEAT / 4)), 0.0);
}
