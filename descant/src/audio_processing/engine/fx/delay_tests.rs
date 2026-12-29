//! SPACEa: what `delay` sounds like, written as lines of the language. The
//! rig here is shared with `tail_tests.rs`.
//!
//! 48 kHz, `main` at 120b: one beat is 24000 frames. The click track is one
//! frame of 0.5. A read between two frames may spread a click over a few
//! frames (4-point read), so an echo is measured as the sum of the frames
//! around where it is due.

use crate::audio_processing::commands::CmdReceiver;
use crate::audio_processing::commands::{CmdProcessor, CmdSender, cmd_queue};
use crate::audio_processing::dsc_time::sample_rate;
use crate::audio_processing::engine::{Conductor, EngineRx, Event};
use crate::audio_processing::test_util::{pcm, render, setup};
use crate::file_parsing::decode_helpers::AudioFile;

pub(super) const BEAT: usize = 24_000;
/// The click's one sample.
pub(super) const A: f32 = 0.5;

fn file(name: &str, samples: &[i16]) -> AudioFile {
    AudioFile::new(name, "wav", 48000, 1, 16, pcm(samples))
}

fn tracks() -> Vec<AudioFile> {
    let mut click = vec![0i16; 48_000];
    click[0] = 16384;
    // one second holds 440 whole cycles, so it loops without a seam
    let wave = |amp: f32, hz: f32| -> Vec<i16> {
        (0..48_000)
            .map(|i| (amp * (std::f32::consts::TAU * hz * i as f32 / 48_000.0).sin()) as i16)
            .collect()
    };
    let mut burst = vec![0i16; 48_000];
    for (i, s) in burst.iter_mut().enumerate().take(200) {
        *s = if (i / 24) % 2 == 0 { 16384 } else { -16384 };
    }
    let mut noise = vec![0i16; 48_000];
    let mut x: u32 = 12_345;
    for s in noise.iter_mut().take(64) {
        x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        *s = ((x >> 16) as i16) / 4;
    }
    vec![
        file("click", &click),
        file("sine", &wave(8192.0, 440.0)),
        file("full", &wave(32767.0, 100.0)),
        file("dc", &vec![16384i16; 400_000]),
        file("burst", &burst),
        file("noise", &noise),
    ]
}

/// A session driven the way the prompt drives it: lines are submitted to a
/// queue, so what they answer (warnings) is seen.
pub(super) struct Rig {
    pub cp: CmdProcessor,
    pub c: Conductor,
    tx: CmdSender,
    rx: CmdReceiver,
    erx: EngineRx,
    pub ch: usize,
}

impl Rig {
    pub fn new(ch: usize, lines: &[&str]) -> Rig {
        Rig::with(ch, Vec::new(), lines)
    }

    /// `new`, with `more` tracks beside the usual ones.
    pub fn with(ch: usize, more: Vec<AudioFile>, lines: &[&str]) -> Rig {
        sample_rate::set(48_000);
        let mut files = tracks();
        files.extend(more);
        let (mut cp, mut c) = setup(ch, files);
        c.apply(cp.boot());
        let erx = c.take_rx().expect("fresh conductor");
        let (tx, rx) = cmd_queue(64);
        let mut rig = Rig {
            cp,
            c,
            tx,
            rx,
            erx,
            ch,
        };
        rig.lines(lines);
        rig
    }

    /// Runs a line; answers what it printed. Panics if it is refused.
    pub fn say(&mut self, line: &str) -> String {
        let said = match self.cp.submit(line, &mut self.tx) {
            Ok(said) => said.unwrap_or_default(),
            Err(e) => panic!("'{line}' failed: {e}"),
        };
        while let Some(cmd) = self.rx.try_pop() {
            self.c.apply(cmd);
        }
        said
    }

    pub fn lines(&mut self, lines: &[&str]) {
        for line in lines {
            self.say(line);
        }
    }

    /// Starts a script; `play_script` sends the segments after a `wait`.
    pub fn script(&mut self, text: &str) {
        if let Err(e) = self.cp.run_text("test", text, &mut self.tx) {
            panic!("script failed: {e}");
        }
        while let Some(cmd) = self.rx.try_pop() {
            self.c.apply(cmd);
        }
    }

    /// `play` in blocks, with the runner pumped after each, as the REPL does.
    pub fn play_script(&mut self, frames: usize) -> Vec<f32> {
        let mut out = Vec::new();
        for _ in 0..frames.div_ceil(64) {
            out.extend(self.play(64));
            let said = self.cp.pump(&mut self.tx);
            assert!(said.is_empty(), "{said:?}");
            while let Some(cmd) = self.rx.try_pop() {
                self.c.apply(cmd);
            }
        }
        out
    }

    /// Renders `frames`, then tells the mirror what the engine did.
    pub fn play(&mut self, frames: usize) -> Vec<f32> {
        let out = render(&mut self.c, self.ch, frames);
        for event in self.erx.events() {
            if let Event::ScheduleFired {
                seq_no,
                total,
                applied,
            } = event
            {
                self.cp
                    .engine_state
                    .note_schedule_fired(seq_no, total, applied);
            }
        }
        self.erx.drain_garbage();
        out
    }
}

/// `lines`, then `frames` of one channel.
pub(super) fn heard(lines: &[&str], frames: usize) -> Vec<f32> {
    Rig::new(1, lines).play(frames)
}

/// The sum of the frames around `f`: the size of an echo of the click.
pub(super) fn echo(out: &[f32], f: usize) -> f32 {
    out[f.saturating_sub(3)..(f + 4).min(out.len())]
        .iter()
        .sum()
}

pub(super) fn peak(x: &[f32]) -> f32 {
    x.iter().fold(0.0, |m, s| m.max(s.abs()))
}

pub(super) fn step(x: &[f32]) -> f32 {
    x.windows(2).fold(0.0, |m, w| m.max((w[1] - w[0]).abs()))
}

pub(super) fn near(got: f32, want: f32, tol: f32, what: &str) {
    assert!(
        (got - want).abs() <= tol,
        "{what}: got {got}, wanted {want} ± {tol}"
    );
}

/// Nothing sounds outside a few frames around each of `at`.
pub(super) fn only_at(out: &[f32], at: &[usize]) {
    for (f, s) in out.iter().enumerate() {
        if s.abs() > 1e-4 {
            assert!(
                at.iter().any(|&a| f.abs_diff(a) <= 3),
                "sound ({s}) at frame {f}, expected only around {at:?}"
            );
        }
    }
}

// a click voice `k` with `delay` settings, started
fn click_through(delay: &str) -> Rig {
    let fx = format!("k {{ delay d {delay} }}");
    Rig::new(1, &["voice k from \"click\"", &fx, "start k"])
}

#[test]
fn delay_lands_on_the_beat() {
    let out = click_through("time=1b fb=0 mix=1").play(3 * BEAT);
    let at = out.iter().position(|s| s.abs() > 0.25).expect("an echo");
    assert!(at.abs_diff(BEAT) <= 1, "{at}");
    near(echo(&out, BEAT), A, 0.005, "the echo");
    only_at(&out, &[BEAT]);
}

#[test]
fn delay_defaults_are_three_quarters_of_a_beat_and_mix_035() {
    let out = click_through("").play(2 * BEAT);
    // (1 - mix) · dry, then mix · wet at 0.75 · 24000 = 18000
    near(out[0], 0.65 * A, 0.003, "dry");
    near(echo(&out, 18_000), 0.35 * A, 0.003, "first echo, clean");
    // the second is fb = 0.4 times that in all, but dulled by tone = 4000:
    // spread out, so no single frame holds it
    let second = &out[35_990..36_200];
    near(second.iter().sum(), 0.35 * 0.4 * A, 0.004, "second echo");
    assert!(
        peak(second) < 0.8 * 0.35 * 0.4 * A,
        "second echo is as sharp as the first: {}",
        peak(second)
    );
}

#[test]
fn delay_mix_and_gain_are_as_every_effect() {
    let out = click_through("time=1b fb=0 mix=0.25 gain=0.5").play(BEAT + 100);
    near(out[0], 0.5 * 0.75 * A, 0.003, "dry");
    near(echo(&out, BEAT), 0.5 * 0.25 * A, 0.003, "wet");
}

#[test]
fn delay_echoes_step_by_fb() {
    let out = click_through("time=1b fb=0.5 tone=20000 mix=1").play(5 * BEAT);
    // tone=20000: the lowpass is off, so echoes are exactly 1, fb, fb², fb³
    for (k, want) in [(1, A), (2, A / 2.0), (3, A / 4.0), (4, A / 8.0)] {
        near(echo(&out, k * BEAT), want, 0.003, &format!("echo {k}"));
    }
    only_at(&out, &[BEAT, 2 * BEAT, 3 * BEAT, 4 * BEAT]);
}

#[test]
fn delay_tone_dulls_each_echo() {
    let mut rig = Rig::new(
        1,
        &[
            "voice n from \"noise\"",
            "n { delay d time=50ms fb=0.7 tone=1000 mix=1 }",
            "start n",
        ],
    );
    let out = rig.play(4 * 2400);
    let dry = heard(&["voice n from \"noise\"", "start n"], 64);
    // the first echo is the sound itself
    for i in 0..64 {
        near(out[2400 + i], dry[i], 1e-3, "first echo");
    }
    // high-band energy over all energy, per echo
    let dull = |k: usize| {
        let x = &out[k * 2400 - 4..k * 2400 + 400];
        let high: f32 = x.windows(2).map(|w| (w[1] - w[0]).powi(2)).sum();
        high / x.iter().map(|s| s * s).sum::<f32>()
    };
    let (one, two, three) = (dull(1), dull(2), dull(3));
    assert!(two < 0.6 * one, "{one} {two}");
    assert!(three < 0.9 * two, "{two} {three}");
}

#[test]
fn delay_ms_and_beats() {
    for (time, frames) in [
        ("90ms", 4320),
        ("0.2s", 9600),
        // a bare number is milliseconds
        ("100", 4800),
        ("0.5b", 12_000),
        ("1ms", 48),
    ] {
        let out = click_through(&format!("time={time} fb=0 mix=1")).play(frames + 100);
        near(echo(&out, frames), A, 0.005, time);
        only_at(&out, &[frames]);
    }
}

#[test]
fn delay_time_in_beats_is_beats_of_the_owners_clock() {
    let mut rig = Rig::new(
        1,
        &[
            "clock fast 240b",
            "start fast",
            "voice k from \"click\" on fast",
            "k { delay d time=1b fb=0 mix=1 }",
            "start k",
        ],
    );
    let out = rig.play(BEAT);
    only_at(&out, &[BEAT / 2]);
    near(
        echo(&out, BEAT / 2),
        A,
        0.005,
        "a beat of the voice's clock",
    );
}

#[test]
fn delay_longer_than_length_is_heard_at_length() {
    // length defaults to 4 s = 192000 frames
    let out = click_through("time=5s fb=0 mix=1").play(250_000);
    near(echo(&out, 192_000), A, 0.005, "at length");
    only_at(&out, &[192_000]);
}

#[test]
fn delay_time_follows_a_tempo_glide() {
    let mut rig = Rig::new(
        1,
        &[
            "voice s from \"sine\" loop=forward",
            "s { delay d time=0.25b fb=0 mix=1 }",
            "start s",
        ],
    );
    rig.play(12_000);
    let before = rig.play(12_000);
    rig.say("clock main 60b over 4b");
    let gliding = rig.play(240_000);
    // the read slows down a little as the delay grows: no jump anywhere
    assert!(
        step(&gliding) <= 1.2 * step(&before),
        "{} against {}",
        step(&gliding),
        step(&before)
    );
    assert!(peak(&gliding[200_000..]) > 0.2);
    // 0.25 of a beat is now 0.25 s
    rig.lines(&[
        "cut s",
        "voice k from \"click\"",
        "k { delay d time=0.25b fb=0 mix=1 }",
    ]);
    rig.play(1000);
    rig.say("start k");
    let out = rig.play(BEAT);
    near(echo(&out, 12_000), A, 0.01, "after the glide");
}

// a looped 440 Hz sine through `delay`; the echo has settled
fn humming(delay: &str) -> (Rig, f32) {
    let fx = format!("s {{ delay d {delay} }}");
    let mut rig = Rig::new(1, &["voice s from \"sine\" loop=forward", &fx, "start s"]);
    rig.play(24_000);
    let dry = step(&rig.play(4800));
    (rig, dry)
}

#[test]
fn delay_time_change_has_no_click() {
    // 48 frames further at once is 0.44 of a cycle of 440 Hz: without the
    // smoothing that is a jump of most of the amplitude
    for change in ["s.d time=101ms", "s.d time=0.202b"] {
        let (mut rig, dry) = humming("time=100ms fb=0 mix=1");
        rig.say(change);
        let out = rig.play(9600);
        assert!(step(&out) <= 1.5 * dry, "{change}: {} {dry}", step(&out));
    }
    // a glide over a second: the read speed changes by a fifth
    let (mut rig, dry) = humming("time=100ms fb=0 mix=1");
    rig.say("s.d time=300ms over 1s");
    let out = rig.play(72_000);
    assert!(step(&out) <= 1.5 * dry, "{} {dry}", step(&out));
}

#[test]
fn delay_time_glide_and_new_unit_arrive() {
    for (change, frames) in [
        ("k.d time=200ms over 1000f", 9600),
        ("k.d time=0.5b", 12_000),
    ] {
        let mut rig = click_through("time=100ms fb=0 mix=1");
        rig.play(12_000);
        rig.say(change);
        rig.play(24_000);
        rig.say("start k");
        let out = rig.play(frames + 100);
        near(echo(&out, frames), A, 0.01, change);
    }
    // and from beats to ms
    let mut rig = click_through("time=1b fb=0 mix=1");
    rig.play(1000);
    rig.say("k.d time=100ms");
    rig.play(48_000);
    rig.say("start k");
    near(echo(&rig.play(5000), 4800), A, 0.01, "beats to ms");
}

#[test]
fn delay_never_runs_away() {
    let mut rig = Rig::new(
        1,
        &[
            "voice f from \"full\" loop=forward",
            "f { delay d time=10ms fb=0.98 tone=20000 mix=1 }",
            "start f",
        ],
    );
    let mut last = 0.0;
    for _ in 0..20 {
        let out = rig.play(48_000);
        assert!(out.iter().all(|s| s.is_finite()));
        // x ≤ 1, and the fed-back part is bent below fb · 1
        assert!(peak(&out) <= 2.0, "{}", peak(&out));
        last = peak(&out);
    }
    assert!(last > 0.5, "{last}");
}

#[test]
fn delay_chorus() {
    let lines = [
        "voice s from \"sine\" loop=forward",
        "s { delay ch time=15ms fb=0 mix=0.5; lfo w to=ch.time depth=4ms freq=3s }",
        "start s",
    ];
    let out = heard(&lines, 192_000);
    let dry = heard(&[lines[0], lines[2]], 192_000);
    assert!(out.iter().all(|s| s.is_finite()));
    assert!(
        step(&out[2000..]) <= 1.1 * step(&dry),
        "{} {}",
        step(&out[2000..]),
        step(&dry)
    );
    // the lfo moves the delay
    let still = heard(
        &[lines[0], "s { delay ch time=15ms fb=0 mix=0.5 }", lines[2]],
        192_000,
    );
    let apart: Vec<f32> = out.iter().zip(&still).map(|(a, b)| a - b).collect();
    assert!(peak(&apart) > 0.05, "{}", peak(&apart));
}

// a click through `time` with an env holding `depth` on it from the start
fn pushed(time: &str, depth: &str, frames: usize) -> Vec<f32> {
    let fx = format!("k {{ delay d time={time} fb=0 mix=1; env e to=d.time depth={depth} }}");
    heard(&["voice k from \"click\"", &fx, "start k"], frames)
}

#[test]
fn delay_env_on_time_adds_milliseconds() {
    // 100 ms + 100 ms = 9600 frames, however the depth is written
    for depth in ["100ms", "0.1s", "100"] {
        let out = pushed("100ms", depth, 12_000);
        near(out[9590..9611].iter().sum(), A, 0.01, depth);
    }
    // on a time in beats too: 0.5b + 100 ms = 12000 + 4800
    let out = pushed("0.5b", "100ms", 20_000);
    near(out[16_790..16_811].iter().sum(), A, 0.01, "beats");
}

#[test]
fn delay_is_never_under_a_frame_nor_over_length() {
    let out = pushed("100ms", "-1000ms", 12_000);
    near(out[..4].iter().sum(), A, 0.01, "at least one frame");
    near(out[0], 0.0, 1e-3, "but not none");
    // 3.9 s + 500 ms is past the 4 s of length
    let out = pushed("3.9s", "500ms", 220_000);
    near(out[191_990..192_011].iter().sum(), A, 0.01, "length");
}

#[test]
fn delay_length_change_clears() {
    let mut rig = click_through("time=1b fb=0.5 mix=1");
    rig.play(100);
    rig.say("k.d length=8s");
    let out = rig.play(3 * BEAT);
    assert_eq!(peak(&out), 0.0, "the echoes are gone");
    // the new memory works
    rig.say("start k");
    near(echo(&rig.play(2 * BEAT), BEAT), A, 0.005, "new note");
}

#[test]
fn delay_same_length_again_keeps_the_echoes() {
    let mut rig = click_through("time=1b fb=0 mix=1");
    rig.play(100);
    let said = rig.say("k.d length=4s");
    assert!(said.contains("W101"), "{said}");
    near(echo(&rig.play(BEAT), BEAT - 100), A, 0.005, "still there");
}

// a click voice with `pan`, through a pingpong on two channels
fn bounce(pan: &str, delay: &str, frames: usize) -> (Vec<f32>, Vec<f32>) {
    let voice = format!("voice k from \"click\"{pan}");
    let fx = format!("k {{ delay d time=1b fb=0.5 tone=20000 mix=1 {delay} }}");
    let out = Rig::new(2, &[&voice, &fx, "start k"]).play(frames);
    (
        out.iter().step_by(2).copied().collect(),
        out.iter().skip(1).step_by(2).copied().collect(),
    )
}

#[test]
fn delay_pingpong_alternates() {
    // a mono voice in the middle: A·cos 45° on each side, and so their mean
    let side = A * std::f32::consts::FRAC_1_SQRT_2;
    let (l, r) = bounce("", "pingpong=yes", 4 * BEAT);
    near(echo(&l, BEAT), side, 0.004, "echo 1 left");
    near(echo(&r, 2 * BEAT), side / 2.0, 0.004, "echo 2 right");
    near(echo(&l, 3 * BEAT), side / 4.0, 0.004, "echo 3 left");
    only_at(&l, &[BEAT, 3 * BEAT]);
    only_at(&r, &[2 * BEAT]);
    // hard left: the pair's mean is half of the left
    let (l, r) = bounce(" pan=-1", "pingpong=yes", 3 * BEAT);
    near(echo(&l, BEAT), A / 2.0, 0.004, "mean");
    near(echo(&r, 2 * BEAT), A / 4.0, 0.004, "mean, again");
    only_at(&l, &[BEAT]);
    only_at(&r, &[2 * BEAT]);
}

#[test]
fn delay_without_pingpong_keeps_its_side() {
    let (l, r) = bounce(" pan=-1", "", 3 * BEAT);
    near(echo(&l, BEAT), A, 0.004, "echo 1");
    near(echo(&l, 2 * BEAT), A / 2.0, 0.004, "echo 2");
    assert!(peak(&r) < 1e-4);
}

#[test]
fn delay_pingpong_in_mono_echoes_plainly() {
    let out = click_through("time=1b fb=0.5 tone=20000 mix=1 pingpong=yes").play(3 * BEAT);
    near(echo(&out, BEAT), A, 0.004, "echo 1");
    near(echo(&out, 2 * BEAT), A / 2.0, 0.004, "echo 2");
}

#[test]
fn two_delays_in_a_chain_add_their_times() {
    let out = heard(
        &[
            "voice k from \"click\"",
            "k { delay a time=100ms fb=0 mix=1; delay b time=150ms fb=0 mix=1 }",
            "start k",
        ],
        BEAT,
    );
    only_at(&out, &[12_000]);
    near(echo(&out, 12_000), A, 0.01, "100 ms + 150 ms");
}

#[test]
fn a_delay_on_a_voice_never_started_is_silent() {
    let out = heard(
        &["voice k from \"click\"", "k { delay d }", "k.d fb=0.9"],
        2 * BEAT,
    );
    assert_eq!(peak(&out), 0.0);
}

#[test]
fn delay_does_not_change_other_voices() {
    let other = ["voice s from \"sine\" loop=forward", "start s"];
    let alone = heard(&other, BEAT);
    let with = heard(
        &[
            other[0],
            other[1],
            "voice k from \"click\"",
            "k { delay d mix=1 }",
        ],
        BEAT,
    );
    assert_eq!(alone, with);
}
