//! SPACEc: what sends, return groups and `mute` sound like, written as lines
//! of the language. The rig is `delay_tests.rs`'s: 48 kHz, `main` at 120b, one
//! beat is 24000 frames. `dc` is a steady 0.5, so what comes out is the sum of
//! the levels it goes through; the click is one frame of 0.5.
//!
//! No line here starts a return: they start by themselves.

use super::delay_tests::{A, BEAT, Rig, echo, heard, near, only_at, peak, step};

const DC: &str = "voice v from \"dc\"";
const W: &str = "voice w from \"dc\"";
const K: &str = "voice k from \"click\"";
const S: &str = "voice s from \"sine\" loop=forward";
/// A return that adds nothing of its own.
const R: &str = "group r { }";
/// One that answers a sound after half a second, once.
const ECHO: &str = "group r { delay d time=500ms fb=0 mix=1 }";
const LATER: usize = 24_000;
/// 5 ms at 48 kHz.
const FADE: usize = 240;
/// Longer than any fade.
const REST: usize = 300;

// ---- measures ----

/// Every frame of `out` is `want`.
fn steady(out: &[f32], want: f32, what: &str) {
    for (f, s) in out.iter().enumerate() {
        near(*s, want, 1e-4, &format!("{what}, frame {f}"));
    }
}

/// After a fade's time, every frame is `want`.
fn settles(rig: &mut Rig, want: f32, what: &str) {
    let out = rig.play(1000);
    steady(&out[REST..], want, what);
}

/// `out` goes from `from` to `to` over 5 ms: always the same way, in no step
/// larger than 4 times that of a straight line, and still on its way after
/// half the time. The shape is the engine's business.
fn fades(out: &[f32], from: f32, to: f32, what: &str) {
    let size = from - to;
    // how much is left to go, 1 to 0
    let left: Vec<f32> = out.iter().map(|s| (s - to) / size).collect();
    let most = 4.0 / FADE as f32;
    assert!(left[0] > 1.0 - most, "{what}: starts with a step");
    assert!(step(&left) <= most, "{what}: a step of {}", step(&left));
    for w in left.windows(2) {
        assert!(w[1] <= w[0] + 1e-4, "{what}: turns back");
    }
    assert!(left[FADE / 2] > 0.05, "{what}: over too early");
    steady(&out[FADE + 2..], to, what);
}

#[test]
fn measures_a_fade() {
    let ramp = |frames: usize| -> Vec<f32> {
        (0..600)
            .map(|i| 1.0 - (i as f32 / frames as f32).min(1.0))
            .collect()
    };
    fades(&ramp(FADE), 1.0, 0.0, "straight");
    for frames in [1, 24, 480] {
        let caught = std::panic::catch_unwind(|| fades(&ramp(frames), 1.0, 0.0, ""));
        assert!(caught.is_err(), "{frames} frames passed for 5 ms");
    }
}

/// `v`, a steady 0.5, with a send of these settings to an empty group.
fn sending(settings: &str) -> Rig {
    let send = format!("v {{ send s to=r {settings} }}");
    Rig::new(1, &[DC, R, &send, "start v"])
}

fn state(rig: &Rig) -> String {
    rig.cp.state(None).unwrap()
}

// ---- how much is sent ----

#[test]
fn send_of_minus_6_db_adds_half_the_voice() {
    // the default is -6 dB: 0.5012
    for settings in ["", "level=-6db"] {
        let out = sending(settings).play(1000);
        steady(&out, A * 1.501_19, settings);
    }
    steady(&sending("level=0.5").play(1000), A * 1.5, "0.5");
    steady(&sending("level=1").play(1000), A * 2.0, "1");
    steady(&sending("level=2").play(1000), A * 3.0, "2");
}

#[test]
fn send_of_level_0_or_to_none_adds_nothing() {
    let dry = heard(&[DC, "start v"], 1000);
    assert_eq!(sending("level=0").play(1000), dry);
    let none = heard(&[DC, R, "v { send s to=none level=1 }", "start v"], 1000);
    assert_eq!(none, dry);
}

#[test]
fn the_voice_itself_plays_as_without_the_send() {
    let voice = [
        S,
        "s { filter f cutoff=900 q=3; delay d time=20ms }",
        "s { lfo w to=gain depth=0.3 freq=3hz; seq b 1 2.5 3 }",
    ];
    let mut plain: Vec<&str> = voice.to_vec();
    plain.push("start s");
    let dry = heard(&plain, 12_000);
    assert!(peak(&dry) > 0.05);
    for pre in ["yes", "no"] {
        let send = format!("s {{ send x to=r level=1 pre={pre} }}");
        // what is sent goes into a group that is at 0
        let mut lines = voice.to_vec();
        lines.extend([R, "r gain=0", &send, "start s"]);
        assert_eq!(heard(&lines, 12_000), dry, "pre={pre}");
    }
}

#[test]
fn send_takes_the_voice_after_its_effects_or_before_them() {
    // a delay with no wet sound is a plain gain of 0.5
    let fx = "delay d mix=0 gain=0.5";
    for (settings, sent) in [("", 0.5), ("pre=no", 0.5), ("pre=yes", 1.0)] {
        // wherever in the chain the send is written
        for chain in [
            format!("v {{ send s to=r level=1 {settings}; {fx} }}"),
            format!("v {{ {fx}; send s to=r level=1 {settings} }}"),
        ] {
            let out = heard(&[DC, R, &chain, "start v"], 1000);
            steady(&out, A * (0.5 + sent), &chain);
            // both are after the voice's gain
            let out = heard(&[DC, R, &chain, "v gain=0.5", "start v"], 1000);
            steady(&out, 0.5 * A * (0.5 + sent), &chain);
            let out = heard(&[DC, R, &chain, "v gain=0", "start v"], 1000);
            steady(&out, 0.0, &chain);
        }
    }
}

#[test]
fn pre_can_be_changed_while_it_plays() {
    let mut rig = Rig::new(1, &[DC, R, "v { delay d mix=0 gain=0.5 }"]);
    rig.lines(&["v { send s to=r level=1 }", "start v"]);
    settles(&mut rig, A, "after");
    rig.say("v.s pre=yes");
    settles(&mut rig, 1.5 * A, "before");
    rig.say("v.s pre=no");
    settles(&mut rig, A, "after again");
}

#[test]
fn a_panned_voice_arrives_panned() {
    for pan in ["-1", "-0.4", "0", "0.7", "1"] {
        for pre in ["yes", "no"] {
            let voice = format!("voice v from \"dc\" pan={pan}");
            let send = format!("v {{ send s to=r level=0.5 pre={pre} }}");
            let dry = Rig::new(2, &[&voice, "start v"]).play(200);
            let out = Rig::new(2, &[&voice, R, &send, "start v"]).play(200);
            assert!(peak(&dry) > 0.1);
            for (o, d) in out.iter().zip(&dry) {
                near(*o, 1.5 * d, 1e-5, &format!("pan={pan} pre={pre}"));
            }
        }
    }
}

#[test]
fn sends_add_up() {
    // two voices
    let mut rig = Rig::new(1, &[DC, W, R, "v { send s to=r level=0.5 }"]);
    rig.lines(&["w { send s to=r level=0.25 }", "start v w"]);
    steady(&rig.play(500), A * 2.75, "two voices");
    // four of one voice: two to the same group, one to another, one nowhere
    let mut rig = Rig::new(1, &[DC, R, "group q gain=0.5 { }"]);
    rig.say("v { send a to=r level=1; send b to=r level=0.5 }");
    rig.say("v { send c to=q level=1; send d to=none level=1 }");
    rig.say("start v");
    steady(&rig.play(500), A * 3.0, "four sends");
}

#[test]
fn a_choir_is_sent_whole() {
    let voice = "voice s from \"sine\" loop=forward choir=3 choirmode=sim";
    let dry = heard(&[voice, "start s"], 2000);
    let out = heard(&[voice, R, "s { send x to=r level=1 }", "start s"], 2000);
    assert!(peak(&dry) > 0.3);
    for (o, d) in out.iter().zip(&dry) {
        near(*o, 2.0 * d, 1e-5, "choir");
    }
}

#[test]
fn the_returns_gain_and_effects_shape_what_is_sent() {
    let lines = [
        DC,
        "group r gain=0.5 { delay d mix=0 gain=0.5 }",
        "v { send s to=r level=1 }",
        "start v",
    ];
    let mut rig = Rig::new(1, &lines);
    settles(&mut rig, 1.25 * A, "a quarter of it");
    rig.say("r gain=1");
    settles(&mut rig, 1.5 * A, "half");
}

// ---- `level` moves ----

#[test]
fn a_raised_level_is_there_at_once() {
    let mut rig = sending("level=0");
    rig.play(1000);
    rig.say("v.s level=1");
    steady(&rig.play(500), 2.0 * A, "from the first frame");
    // and while it is still on its way down
    rig.say("v.s level=0");
    let falling = rig.play(100);
    assert!(falling[99] > 1.05 * A, "{}", falling[99]);
    rig.say("v.s level=1");
    steady(&rig.play(500), 2.0 * A, "again");
}

#[test]
fn a_new_send_starts_on_its_level() {
    let mut rig = Rig::new(1, &[DC, R, "start v"]);
    rig.play(1000);
    rig.say("v { send s to=r level=1 }");
    steady(&rig.play(500), 2.0 * A, "from the first frame");
}

// in the middle of a note, and in 5 ms whatever the distance
#[test]
fn a_lowered_level_falls_over_5_ms() {
    for (from, to) in [(1.0, 0.0), (1.0, 0.25), (4.0, 1.0), (8.0, 0.0)] {
        for seq in ["", "; seq b 1 2 3 4"] {
            let send = format!("v {{ send s to=r level={from}{seq} }}");
            let mut rig = Rig::new(1, &[DC, R, &send, "start v"]);
            // 1000 frames after a note, long before the next
            rig.play(BEAT + 1000);
            rig.say(&format!("v.s level={to}"));
            let what = format!("{from} to {to}{seq}");
            fades(&rig.play(600), A * (1.0 + from), A * (1.0 + to), &what);
        }
    }
}

#[test]
fn a_note_starts_on_its_level_at_once() {
    // drawn for each note, a beat of 6000 frames: from its first frame on, all
    // of a note is sent at the level that is still there 1000 frames later
    for level in ["(pick(0.25, 1) every note)", "(roll(0.2, 0.8) every note)"] {
        let send = format!("v {{ send s to=r level={level}; seq b 1 2 3 4 }}");
        let mut rig = Rig::new(1, &["clock main 480b", DC, R, &send, "start v"]);
        let out = rig.play(24 * 6000);
        let drawn: Vec<f32> = (0..24).map(|n| out[n * 6000 + 1000]).collect();
        assert!(
            drawn.windows(2).any(|w| w[1] < w[0] - 0.02),
            "{level}: no note is sent at less than the one before"
        );
        for (n, want) in drawn.iter().enumerate() {
            let note = &out[n * 6000..n * 6000 + 1000];
            steady(note, *want, &format!("{level}, note {n}"));
        }
    }
    // lowered on the frame a note starts: by the line that starts it, by one
    // due on the seq's step, and on its way down when the note comes
    // (without a seq: with one, `start` waits for the next step)
    let mut rig = sending("level=1");
    rig.play(1000);
    rig.say("v.s level=0.25 and start v");
    steady(&rig.play(500), 1.25 * A, "typed with start");

    let lines = [DC, R, "v { send s to=r level=1; seq b 1 2 3 4 }", "start v"];

    let mut rig = Rig::new(1, &lines);
    rig.play(100);
    rig.say("v.s level=0.25 at 1");
    let out = rig.play(BEAT + 500);
    steady(&out[..BEAT - 100], 2.0 * A, "the first note");
    steady(&out[BEAT - 100..], 1.25 * A, "the second");

    let mut rig = Rig::new(1, &lines);
    rig.play(BEAT - 100);
    rig.say("v.s level=0");
    let out = rig.play(600);
    assert!(out[99] > 1.05 * A, "still falling: {}", out[99]);
    steady(&out[100..], A, "the note ends the fall");
}

#[test]
fn a_level_glides() {
    let mut rig = sending("level=0");
    rig.play(1000);
    rig.say("v.s level=1 over 1b");
    let up = rig.play(BEAT + 500);
    near(up[BEAT / 4], 1.25 * A, 0.01, "a quarter up");
    near(up[BEAT / 2], 1.5 * A, 0.01, "half up");
    steady(&up[BEAT + REST..], 2.0 * A, "up");
    rig.say("v.s level=0 over 1b");
    let down = rig.play(BEAT + 500);
    near(down[BEAT / 2], 1.5 * A, 0.01, "half down");
    near(down[3 * BEAT / 4], 1.25 * A, 0.01, "three quarters down");
    steady(&down[BEAT + REST..], A, "down");
    for out in [up, down] {
        assert!(step(&out) < 4.0 * A / FADE as f32, "{}", step(&out));
    }
}

#[test]
fn an_lfo_moves_the_level() {
    let mut rig = Rig::new(1, &[DC, R, "v { send s to=r level=1 }"]);
    rig.lines(&["v { lfo w to=s.level depth=0.5 freq=1hz }", "start v"]);
    let out = rig.play(48_000);
    // 1 + 0.5 · sin: highest after a quarter, lowest after three
    near(out[12_000], 2.5 * A, 0.01, "top");
    near(out[24_000], 2.0 * A, 0.01, "middle");
    near(out[36_000], 1.5 * A, 0.01, "bottom");
}

#[test]
fn a_level_an_lfo_drops_falls_over_5_ms() {
    // a square of 1 s: 1.5 for half a second, then 0.5, in one long note
    let lfo = "v { lfo w to=s.level depth=0.5 freq=1s shape=square }";
    let mut rig = Rig::new(1, &[DC, R, "v { send s to=r level=1 }", lfo, "start v"]);
    let out = rig.play(49_000);
    let (high, low) = (2.5 * A, 1.5 * A);
    let at = out.iter().position(|s| *s < high - 1e-4).expect("it drops");
    assert!(at.abs_diff(LATER) <= 2, "{at}");
    steady(&out[..at], high, "high");
    fades(&out[at - 1..47_000], high, low, "the drop");
    // and up again at once
    let up = out[47_000..].iter().position(|s| *s > low + 1e-4);
    let up = 47_000 + up.expect("it rises");
    assert!(up.abs_diff(2 * LATER) <= 2, "{up}");
    steady(&out[up..], high, "high again");
}

#[test]
fn an_env_on_the_level_throws_the_start_of_each_note() {
    let mut rig = Rig::new(1, &[DC, R, "v { send s to=r level=0; seq b 1 2 }"]);
    rig.say("v { env e to=s.level depth=1 decay=100ms sustain=0 }");
    rig.say("start v");
    let out = rig.play(BEAT + 6000);
    for note in [0, BEAT] {
        // the env is on at the note's first frame, give or take one
        near(out[note + 1], 2.0 * A, 0.01, "the attack is sent whole");
        let after = &out[note + 4800 + REST..note + 6000];
        for s in after {
            near(*s, A, 0.005, "and then nothing");
        }
    }
}

#[test]
fn a_random_level_is_drawn_on_each_note() {
    // a beat is 6000 frames; what is sent is read 1000 after each note, when
    // a level that fell has settled
    let run = |level: &str| -> Vec<f32> {
        let send = format!("v {{ send s to=r level={level}; seq b 1 2 3 4 }}");
        let mut rig = Rig::new(1, &["clock main 480b", DC, R, &send, "start v"]);
        let out = rig.play(24 * 6000);
        (0..24).map(|n| out[n * 6000 + 1000] / A - 1.0).collect()
    };
    let picked = run("(pick(0.25, 1) every note)");
    for want in [0.25, 1.0] {
        assert!(
            picked.iter().any(|l| (l - want).abs() < 1e-3),
            "{want}: {picked:?}"
        );
    }
    for l in &picked {
        assert!(
            (l - 0.25).abs() < 1e-3 || (l - 1.0).abs() < 1e-3,
            "{picked:?}"
        );
    }
    let drawn = run("(roll(0.2, 0.8) every note)");
    assert!(
        drawn.iter().all(|l| (0.199..0.801).contains(l)),
        "{drawn:?}"
    );
    assert!(step(&drawn) > 0.05, "always the same: {drawn:?}");
}

#[test]
fn a_throw_sends_one_note_into_the_echo() {
    let mut rig = Rig::new(1, &[K, "group r { delay d time=150ms fb=0 mix=1 }"]);
    rig.lines(&["k { seq b 1 2 3 4; send s to=r level=0 }", "start k"]);
    let mut out = rig.play(100);
    // open for the note on the third beat, and closed before the next
    rig.say("k.s level=1 then wait 0.25b then k.s level=0 at 2");
    out.extend(rig.play(5 * BEAT));
    let notes = [0, BEAT, 2 * BEAT, 3 * BEAT, 4 * BEAT, 5 * BEAT];
    let mut at = notes.to_vec();
    at.push(2 * BEAT + 7200);
    only_at(&out, &at);
    for note in &notes[..5] {
        near(echo(&out, *note), A, 0.005, "the notes themselves");
    }
    near(echo(&out, 2 * BEAT + 7200), A, 0.005, "its echo, whole");
}

// ---- voices that ring, sends that are off ----

#[test]
fn a_stopped_voice_sends_its_own_echoes() {
    for (pre, sent) in [("no", 1.0), ("yes", 0.0)] {
        let fx = format!("k {{ delay d time=1b fb=0 mix=1; send s to=r level=1 pre={pre} }}");
        let mut rig = Rig::new(1, &[K, R, &fx, "start k"]);
        let mut out = rig.play(400);
        rig.say("stop k");
        out.extend(rig.play(BEAT));
        // the click itself is sent only before the effects
        near(out[0], (1.0 - sent) * A, 1e-3, "the click");
        near(echo(&out, BEAT), (1.0 + sent) * A, 0.005, "the echo");
    }
}

#[test]
fn a_member_that_rings_in_a_stopped_group_sends_its_echoes() {
    let mut rig = Rig::new(1, &[K, R, "group g { k }"]);
    rig.lines(&["k { delay d time=1b fb=0 mix=1; send s to=r level=1 }"]);
    rig.say("start g");
    rig.play(400);
    rig.say("stop g");
    let out = rig.play(BEAT);
    near(echo(&out, BEAT - 400), 2.0 * A, 0.005, "from both");
}

#[test]
fn a_stopped_send_sends_nothing_until_it_is_back() {
    for (off, on) in [("stop v.s", "start v.s"), ("pause v.s", "resume v.s")] {
        let mut rig = sending("level=1");
        rig.play(1000);
        rig.say(off);
        settles(&mut rig, A, off);
        // its settings may change meanwhile
        rig.say("v.s level=0.5");
        settles(&mut rig, A, off);
        rig.say(on);
        settles(&mut rig, 1.5 * A, on);
    }
    let mut rig = sending("level=1");
    rig.play(1000);
    rig.say("remove v.s");
    settles(&mut rig, A, "removed");
}

#[test]
fn a_resumed_send_starts_on_the_level_it_has_then() {
    for (off, on) in [("pause v.s", "resume v.s"), ("stop v.s", "start v.s")] {
        let mut rig = sending("level=1");
        rig.play(1000);
        rig.say(off);
        rig.play(1000);
        rig.say("v.s level=0.25");
        steady(&rig.play(10), A, off);
        rig.say(on);
        steady(&rig.play(500), 1.25 * A, &format!("{off}, {on}"));
    }
}

#[test]
fn what_was_sent_rings_on_when_its_voice_goes() {
    for how in [
        "stop k",
        "stop k.s",
        "k.s to=none",
        "remove k.s",
        "remove k",
    ] {
        let mut rig = Rig::new(1, &[K, ECHO, "k { send s to=r level=1 }", "start k"]);
        rig.play(400);
        rig.say(how);
        let out = rig.play(LATER + 1000);
        near(echo(&out, LATER - 400), A, 0.005, how);
        only_at(&out, &[LATER - 400]);
    }
}

// ---- groups ----

#[test]
fn a_send_skips_its_own_group() {
    let mut rig = Rig::new(1, &[DC, R, "group g gain=0.25 { v }"]);
    rig.lines(&["g { delay d mix=0 gain=0.5 }", "v { send s to=r level=1 }"]);
    rig.say("start g");
    steady(&rig.play(500), A * 1.125, "whole beside the group's");
    rig.say("g gain=0");
    settles(&mut rig, A, "only what is sent");
    rig.say("stop g");
    settles(&mut rig, 0.0, "it doesn't play");
    rig.lines(&["start g", "ungroup g.v"]);
    settles(&mut rig, 2.0 * A, "out of the group");
}

#[test]
fn a_moved_send_goes_there_and_starts_it() {
    let mut rig = Rig::new(1, &[DC, "group r gain=0.5 { }", "group q gain=0.25 { }"]);
    rig.lines(&["v { send s to=r level=1 }", "start v"]);
    settles(&mut rig, 1.5 * A, "r");
    rig.say("v.s to=q");
    settles(&mut rig, 1.25 * A, "q");
    rig.say("v.s to=none");
    settles(&mut rig, A, "none");
    rig.say("v.s to=r");
    settles(&mut rig, 1.5 * A, "r again");
}

#[test]
fn a_return_starts_whether_the_send_or_the_voice_comes_first() {
    // the voice plays already; it starts later; its send is made in its block
    for lines in [
        [DC, R, "start v", "v { send s to=r level=1 }"],
        [DC, R, "v { send s to=r level=1 }", "start v"],
        [
            R,
            "voice v from \"dc\" { send s to=r level=1 }",
            "r gain=1",
            "start v",
        ],
    ] {
        let mut rig = Rig::new(1, &[]);
        rig.lines(&lines);
        steady(&rig.play(500), 2.0 * A, &lines.join("; "));
    }
}

#[test]
fn a_return_stopped_by_name_stays_off_until_it_is_started() {
    for off in ["stop r", "pause r", "cut r", "stop r v"] {
        // before anything is sent to it
        let mut rig = Rig::new(1, &[DC, R, off]);
        rig.lines(&["v { send s to=r level=1 }", "start v"]);
        settles(&mut rig, A, off);
        rig.say("start r");
        settles(&mut rig, 2.0 * A, "started");
        // and while it runs; pointing at it again doesn't start it
        rig.lines(&[off, "start v"]);
        settles(&mut rig, A, off);
        rig.lines(&["v.s to=none", "v.s to=r"]);
        settles(&mut rig, A, "pointed at it again");
        rig.say("v { send t to=r level=1 }");
        settles(&mut rig, A, "another send");
        rig.lines(&["remove v.t", "start r"]);
        settles(&mut rig, 2.0 * A, "started again");
    }
    // a new group of the name was never stopped
    let mut rig = Rig::new(1, &[DC, R, "stop r", "remove r", R]);
    rig.lines(&["v { send s to=r level=1 }", "start v"]);
    settles(&mut rig, 2.0 * A, "a new one");
}

#[test]
fn start_all_and_resume_all_bring_a_stopped_return_back() {
    for (off, on) in [
        ("stop r", "start all"),
        ("stop r", "resume all"),
        ("pause r", "start all"),
        ("pause r", "resume all"),
    ] {
        let mut rig = sending("level=1");
        rig.play(1000);
        rig.say(off);
        settles(&mut rig, A, off);
        rig.say(on);
        settles(&mut rig, 2.0 * A, &format!("{off}, {on}"));
    }
}

#[test]
fn a_paused_return_is_resumed() {
    let mut rig = sending("level=1");
    rig.play(1000);
    rig.say("pause r");
    settles(&mut rig, A, "paused");
    rig.say("resume r");
    settles(&mut rig, 2.0 * A, "resumed");
}

#[test]
fn stop_all_and_pause_all_leave_a_return_running() {
    for how in ["stop all", "pause all"] {
        let mut rig = Rig::new(1, &[K, ECHO, "k { send s to=r level=1 }", "start k"]);
        let mut out = rig.play(400);
        rig.say(how);
        out.extend(rig.play(LATER));
        near(echo(&out, LATER), A, 0.005, &format!("{how}: it rings out"));
        rig.say("start k");
        let out = rig.play(LATER + 1000);
        near(out[0], A, 1e-3, &format!("{how}: the next note"));
        let again = format!("{how}: is heard in it again");
        near(echo(&out, LATER), A, 0.005, &again);
    }
}

#[test]
fn cut_silences_a_return_and_leaves_it_running() {
    for how in ["cut", "cut all"] {
        let mut rig = Rig::new(1, &[K, ECHO, "k { send s to=r level=1 }", "start k"]);
        rig.play(400);
        rig.say(how);
        assert_eq!(peak(&rig.play(LATER + 1000)), 0.0, "{how}: its echoes go");
        rig.say("start k");
        let out = rig.play(LATER + 1000);
        only_at(&out, &[0, LATER]);
        near(echo(&out, LATER), A, 0.005, how);
    }
}

#[test]
fn a_return_stopped_by_name_rings_out_and_takes_no_more() {
    for (how, rings) in [("stop r", A), ("pause r", A), ("cut r", 0.0)] {
        let mut rig = Rig::new(1, &[K, ECHO, "k { send s to=r level=1 }", "start k"]);
        rig.play(400);
        rig.say(how);
        let out = rig.play(LATER + 1000);
        near(echo(&out, LATER - 400), rings, 0.005, how);
        rig.say("start k");
        only_at(&rig.play(LATER + 1000), &[0]);
        rig.lines(&["start r", "start k"]);
        let out = rig.play(LATER + 1000);
        near(echo(&out, LATER), A, 0.005, "after start r");
    }
}

#[test]
fn a_group_with_members_hears_sends_while_it_plays() {
    let mut rig = Rig::new(1, &[DC, W, "group g gain=0.5 { w }"]);
    rig.lines(&["v { send s to=g level=1 }", "start v"]);
    settles(&mut rig, A, "a send doesn't start it");
    rig.lines(&["v.s to=none", "v.s to=g"]);
    settles(&mut rig, A, "nor does moving it there");
    rig.say("start g");
    settles(&mut rig, A + 0.5 * (A + A), "its member and the send");
    rig.say("stop g");
    settles(&mut rig, A, "stopped");
    // it is no return: `stop all` stops it
    rig.lines(&["start g", "stop all", "start v"]);
    settles(&mut rig, A, "after stop all");
}

#[test]
fn a_return_that_gets_a_member_goes_on_as_a_group() {
    let mut rig = sending("level=1");
    rig.lines(&[W, "start w"]);
    settles(&mut rig, 3.0 * A, "beside it");
    rig.lines(&["r { w }", "r gain=0.5"]);
    settles(&mut rig, 2.0 * A, "in it, playing");
    // like any other now
    rig.lines(&["stop all", "start v"]);
    settles(&mut rig, A, "stopped with the rest");
}

#[test]
fn a_voice_may_join_the_group_it_sends_to() {
    let mut rig = sending("level=0.5");
    rig.say("r gain=0.5");
    settles(&mut rig, 1.25 * A, "beside it");
    assert_eq!(rig.say("r { v }"), "");
    // itself and what it sends, both through the group
    settles(&mut rig, 0.5 * (A + 0.5 * A), "in it");
    rig.say("ungroup r.v");
    settles(&mut rig, 1.25 * A, "out of it");
}

#[test]
fn state_of_a_voice_in_the_group_it_sends_to_loads() {
    let mut rig = sending("level=0.5");
    rig.say("r { v }");
    let text = state(&rig);
    assert!(text.contains("send s to=r level=0.5"), "{text}");
    let mut fresh = Rig::new(1, &[]);
    fresh.say(&text);
    assert_eq!(state(&fresh), text);
}

// guard: passes before and after
#[test]
fn a_group_nobody_sends_to_waits_for_start() {
    let mut rig = Rig::new(1, &[DC, "group g { }", "start v", "g { v }"]);
    settles(&mut rig, 0.0, "made first, filled later");
    rig.say("start g");
    settles(&mut rig, A, "started");
}

#[test]
fn a_send_to_one_group_starts_no_other() {
    let mut rig = Rig::new(1, &[DC, W, R, "group g { }", "start w"]);
    rig.lines(&["v { send s to=r level=0 }", "g { w }"]);
    settles(&mut rig, 0.0, "g is as it was");
    rig.say("start g");
    settles(&mut rig, A, "started");
}

#[test]
fn a_returns_lfo_and_seq_run_with_it() {
    let mut rig = Rig::new(1, &[DC, R, "r { lfo w to=gain depth=0.5 freq=1hz }"]);
    rig.lines(&["v { send s to=r level=1 }", "start v"]);
    let out = rig.play(37_000);
    near(out[12_000], 2.5 * A, 0.01, "top");
    near(out[36_000], 1.5 * A, 0.01, "bottom");

    let mut rig = Rig::new(1, &[K, DC, R, "r { seq t 1 2 3 4 | trig k }"]);
    // nothing plays but what the seq triggers
    rig.lines(&["start k", "v { send s to=r }"]);
    let out = rig.play(3 * BEAT);
    for beat in [1, 2] {
        near(echo(&out, beat * BEAT), A, 0.005, "the seq's note");
    }
}

#[test]
fn an_lfo_on_a_groups_gain_moves_a_return_or_the_members() {
    let lfo = |g: &str| format!("{g} {{ lfo sway to=gain depth=0.5 freq=1hz }}");
    // 1 + 0.5 · sin: read at the top and at the bottom
    let ends = |rig: &mut Rig| {
        let out = rig.play(37_000);
        (out[12_000], out[36_000])
    };
    // a group with no members: all that is sent to it
    let mut rig = Rig::new(1, &[DC, R, "v { send s to=r level=0.5 }"]);
    rig.lines(&[&lfo("r"), "start v"]);
    let (top, bottom) = ends(&mut rig);
    near(top, A + 0.5 * A * 1.5, 0.01, "return, top");
    near(bottom, A + 0.5 * A * 0.5, 0.01, "return, bottom");
    rig.say("remove r.sway");
    settles(&mut rig, 1.5 * A, "without the lfo");
    // one with a member: the member, not what is sent to it
    let mut rig = Rig::new(1, &[DC, W, "group g { w }", &lfo("g")]);
    rig.lines(&["v { send s to=g level=1 }", "start g v"]);
    let (top, bottom) = ends(&mut rig);
    near(top, 2.0 * A + 1.5 * A, 0.01, "member, top");
    near(bottom, 2.0 * A + 0.5 * A, 0.01, "member, bottom");
}

// guard: passes before and after
#[test]
fn an_lfo_on_a_groups_gain_moves_its_members_once() {
    let mut rig = Rig::new(1, &[DC, "group g gain=0.5 { v }"]);
    rig.lines(&["g { lfo w to=gain depth=0.5 freq=1hz }", "start g"]);
    let out = rig.play(37_000);
    near(out[12_000], 0.5 * 1.5 * A, 0.01, "top");
    near(out[36_000], 0.5 * 0.5 * A, 0.01, "bottom");
}

#[test]
fn a_buffer_records_a_return() {
    let mut rig = sending("level=0.5");
    rig.lines(&["buffer take from=r length=2400f", "start take"]);
    rig.play(3000);
    rig.lines(&["remove v", "voice re from take", "start re"]);
    // what was sent, without the voice
    steady(&rig.play(2000), 0.5 * A, "the take");
}

const DUCK: &str = "comp c thresh=-30db ratio=8 knee=0 attack=0.1ms release=50ms";

/// The level of `w`, a steady sound that `DUCK` is on, beside a key that is a
/// 440 Hz sine (a comp's key is highpassed, so a steady one isn't heard): the
/// mean of 11 whole periods, once the comp has settled.
fn under(rig: &mut Rig) -> f32 {
    let out = rig.play(24_000);
    out[24_000 - 1200..].iter().sum::<f32>() / 1200.0
}

#[test]
fn a_return_keys_a_comp() {
    let mut rig = Rig::new(1, &[S, W, R, "s { send x to=r level=0 }"]);
    rig.say(&format!("w {{ {DUCK} sidechain=r }}"));
    rig.lines(&["start s", "start w"]);
    near(under(&mut rig), A, 0.01, "nothing is sent");
    rig.say("s.x level=1");
    let ducked = under(&mut rig);
    assert!(ducked < 0.5 * A, "{ducked}");
    rig.say("mute r");
    near(under(&mut rig), A, 0.01, "a muted return");
}

// ---- the group goes ----

#[test]
fn a_send_outlives_its_group() {
    for how in ["remove r", "ungroup r"] {
        let mut rig = sending("level=1");
        rig.play(1000);
        assert!(rig.say(how).contains("W110"), "{how}");
        settles(&mut rig, A, how);
        // other groups may get its place, and its name
        rig.lines(&["group q { }", "start q", R, "start r"]);
        settles(&mut rig, A, "a new group isn't the old one");
        rig.say("v.s to=r");
        settles(&mut rig, 2.0 * A, "pointed at the new one");
    }
}

#[test]
fn a_new_voice_in_an_old_place_has_no_send() {
    let mut rig = sending("level=1");
    rig.play(1000);
    rig.lines(&["remove v", DC, "start v"]);
    settles(&mut rig, A, "no send, and no mute");
}

// ---- mute ----

#[test]
fn mute_and_unmute_fade_over_5_ms() {
    for (lines, name) in [
        (vec![DC, "start v"], "v"),
        (vec![DC, "v { filter f cutoff=20000 }", "start v"], "v"),
        (vec![DC, "group g { v }", "start g"], "g"),
        (vec![DC, "group g { v }", "start g"], "g.v"),
        (vec![DC, "start v"], "all"),
        (vec![DC, "group g { v }", "start g"], "all"),
    ] {
        let mut rig = Rig::new(1, &lines);
        let level = rig.play(5000)[4999];
        near(level, A, 1e-3, "before");
        rig.say(&format!("mute {name}"));
        let out = rig.play(600);
        fades(&out, level, 0.0, &format!("mute {name}"));
        assert_eq!(peak(&out[FADE + 2..]), 0.0, "{name}: silent");
        rig.say(&format!("unmute {name}"));
        fades(&rig.play(600), 0.0, level, &format!("unmute {name}"));
    }
}

#[test]
fn a_mute_taken_back_halfway_has_no_step() {
    let mut rig = Rig::new(1, &[DC, "start v"]);
    rig.play(1000);
    rig.say("mute v");
    let mut out = rig.play(120);
    rig.say("unmute v");
    out.extend(rig.play(600));
    assert!(step(&out) <= 4.0 * A / FADE as f32, "{}", step(&out));
    steady(&out[120 + REST..], A, "back");
}

// what plays under a mute is what would have been heard without it
fn goes_on_under_mute(lines: &[&str], name: &str) {
    let (from, to, end) = (6000, 26_000, 36_000);
    let run = |mute: bool| {
        let mut rig = Rig::new(1, lines);
        let mut out = rig.play(from);
        if mute {
            rig.say(&format!("mute {name}"));
        }
        out.extend(rig.play(to - from));
        if mute {
            rig.say(&format!("unmute {name}"));
        }
        out.extend(rig.play(end - to));
        out
    };
    let (want, got) = (run(false), run(true));
    assert_eq!(got[..from], want[..from], "{name}: before");
    assert_eq!(peak(&got[from + FADE + 2..to]), 0.0, "{name}: muted");
    assert!(peak(&want[to + REST..]) > 0.05, "{name}: nothing to hear");
    for f in to + FADE + 2..end {
        near(got[f], want[f], 1e-6, &format!("{name}: frame {f}"));
    }
}

const BUSY: [&str; 3] = [
    S,
    "s { seq b 1 1.75 2.5 3 4; delay d time=0.25b fb=0.6 mix=0.5 }",
    "s { lfo w to=gain depth=0.4 freq=3hz; env e to=pitch depth=5st decay=200ms sustain=0 }",
];

#[test]
fn everything_goes_on_under_a_voices_mute() {
    let mut lines = BUSY.to_vec();
    lines.extend(["start s", "s gain=0.4 over 1b"]);
    goes_on_under_mute(&lines, "s");
    // as a member; its group has no tail of its own here
    let mut lines = BUSY.to_vec();
    lines.extend(["group g { s }", "g { seq x 2 4 }", "start g"]);
    goes_on_under_mute(&lines, "g.s");
}

#[test]
fn everything_goes_on_under_a_groups_mute() {
    let mut lines = BUSY.to_vec();
    lines.extend([
        "group g { s }",
        "g { reverb r decay=1s; seq x 2 4; lfo w to=gain depth=0.4 freq=3hz }",
        "start g",
        "g gain=0.5 over 1b",
    ]);
    goes_on_under_mute(&lines, "g");
}

#[test]
fn a_muted_things_echoes_go_on_unheard() {
    let k = "k { delay d time=1b fb=0.5 tone=20000 mix=1 }";
    let g = "g { delay d time=1b fb=0.5 tone=20000 mix=1 }";
    for (lines, name) in [
        (vec![K, k, "start k"], "k"),
        (vec![K, "group g { k }", g, "start g"], "g"),
        (vec![K, "group g { k }", g, "start g"], "g.k"),
    ] {
        let mut rig = Rig::new(1, &lines);
        let mut out = rig.play(400);
        rig.say(&format!("mute {name}"));
        out.extend(rig.play(30_000));
        rig.say(&format!("unmute {name}"));
        out.extend(rig.play(2 * BEAT));
        // the group's own echo isn't the muted member's any more
        let first = if name == "g.k" { A } else { 0.0 };
        near(echo(&out, BEAT), first, 0.005, &format!("{name}: muted"));
        near(
            echo(&out, 2 * BEAT),
            0.5 * A,
            0.005,
            &format!("{name}: after"),
        );
    }
}

#[test]
fn a_muted_voice_sends_nothing_and_what_was_sent_rings_on() {
    for (lines, name) in [
        (vec![DC, R, "v { send s to=r level=1 }", "start v"], "v"),
        (
            vec![
                DC,
                R,
                "group g { v }",
                "v { send s to=r level=1 }",
                "start g",
            ],
            "g",
        ),
        (
            vec![
                DC,
                R,
                "group g { v }",
                "v { send s to=r level=1 }",
                "start g",
            ],
            "g.v",
        ),
        (
            vec![DC, R, "v { send s to=r level=1 pre=yes }", "start v"],
            "v",
        ),
    ] {
        let mut rig = Rig::new(1, &lines);
        steady(&rig.play(1000), 2.0 * A, "before");
        rig.say(&format!("mute {name}"));
        fades(&rig.play(600), 2.0 * A, 0.0, &format!("mute {name}"));
        rig.say(&format!("unmute {name}"));
        settles(&mut rig, 2.0 * A, &format!("unmute {name}"));
    }
    for (lines, name) in [
        (vec![K, ECHO, "k { send s to=r level=1 }", "start k"], "k"),
        (
            vec![
                K,
                ECHO,
                "group g { k }",
                "k { send s to=r level=1 }",
                "start g",
            ],
            "g",
        ),
    ] {
        let mut rig = Rig::new(1, &lines);
        rig.play(400);
        rig.say(&format!("mute {name}"));
        let out = rig.play(LATER);
        near(echo(&out, LATER - 400), A, 0.005, name);
    }
}

#[test]
fn a_muted_return_is_silent_and_goes_on() {
    let r = "group r { delay d time=500ms fb=0.5 tone=20000 mix=1 }";
    let mut rig = Rig::new(1, &[K, r, "k { send s to=r level=1 }", "mute r"]);
    rig.play(REST);
    rig.say("start k");
    let mut out = rig.play(30_000);
    only_at(&out, &[0]);
    rig.say("unmute r");
    out.extend(rig.play(20_000));
    near(echo(&out, 2 * LATER), 0.5 * A, 0.005, "its second echo");
}

#[test]
fn a_buffer_of_a_muted_thing_holds_silence() {
    for (from, name) in [("v", "v"), ("g", "g")] {
        let take = format!("buffer take from={from} length=2400f");
        let mut rig = Rig::new(1, &[DC, "group g { v }", "start g", &take]);
        rig.play(REST);
        rig.say(&format!("mute {name}"));
        rig.play(REST);
        rig.say("start take");
        rig.play(3000);
        rig.lines(&["remove g", "voice re from take", "start re"]);
        assert_eq!(peak(&rig.play(2000)), 0.0, "{name}");
    }
}

#[test]
fn a_muted_key_is_silent_after_its_gain_and_heard_before_it() {
    for (key, tap, ducks) in [
        ("s", "post", false),
        ("s", "pre", true),
        ("g", "post", false),
        ("g", "pre", true),
    ] {
        let what = format!("sidechain={key} tap={tap}");
        let mut rig = Rig::new(1, &[S, W, "group g { s }"]);
        rig.say(&format!("w {{ {DUCK} {what} }}"));
        rig.lines(&["start g", "start w"]);
        let before = under(&mut rig);
        assert!(before < 0.5 * A, "{what}: {before}");
        rig.say(&format!("mute {key}"));
        let after = under(&mut rig);
        if ducks {
            assert!(after < 0.5 * A, "{what}: {after}");
        } else {
            near(after, A, 0.01, &what);
        }
    }
}

// notes of 200 frames on every beat, `name` muted on the second and unmuted on
// the third: the second isn't heard at all, the others are, whole
fn mutes_a_whole_note(lines: &[&str], name: &str) {
    let what = format!("{name}: {}", lines.join("; "));
    let want = heard(lines, 3 * BEAT);
    let mut rig = Rig::new(1, lines);
    let mut got = rig.play(100);
    rig.lines(&[&format!("mute {name} at 1"), &format!("unmute {name} at 2")]);
    got.extend(rig.play(3 * BEAT - 100));
    assert!(peak(&want[BEAT..2 * BEAT]) > 0.4, "{what}: no second note");
    assert!(got[..BEAT] == want[..BEAT], "{what}: the first note");
    assert_eq!(peak(&got[BEAT..2 * BEAT]), 0.0, "{what}: the second note");
    assert!(
        got[2 * BEAT..] == want[2 * BEAT..],
        "{what}: the third note"
    );
}

const B: &str = "voice b from \"burst\"";

#[test]
fn a_note_on_the_frame_of_a_mute_is_not_heard_and_of_an_unmute_is_whole() {
    let seq = "b { seq x 1 2 3 4 }";
    let g = "group g { b }";
    mutes_a_whole_note(&[B, seq, "start b"], "b");
    mutes_a_whole_note(&[B, seq, g, "start g"], "g");
    mutes_a_whole_note(&[B, seq, g, "start g"], "g.b");
    for pre in ["yes", "no"] {
        let send = format!("b {{ send s to=r level=1 pre={pre} }}");
        mutes_a_whole_note(&[B, seq, R, &send, "start b"], "b");
        mutes_a_whole_note(&[B, seq, R, &send, g, "start g"], "g");
    }
}

#[test]
fn a_note_during_the_fade_of_a_mute_is_not_heard() {
    let lines = [B, "b { seq x 1 2 3 4 }", "group g { b }", "start g"];
    for name in ["g", "g.b"] {
        let want = heard(&lines, BEAT);
        let mut rig = Rig::new(1, &lines);
        let first = rig.play(BEAT - 100);
        assert!(first[..] == want[..BEAT - 100], "{name}: the first note");
        rig.say(&format!("mute {name}"));
        assert_eq!(peak(&rig.play(BEAT)), 0.0, "{name}");
    }
}

#[test]
fn a_mute_on_a_note_fades_what_sounds_on_across_it() {
    // echoes that ring: half of what is heard is the note, half its echo
    let fx = "v { delay d time=100ms fb=0 mix=0.5; seq x 1 2 3 4 }";
    let mut rig = Rig::new(1, &[DC, fx, "start v"]);
    rig.play(100);
    rig.lines(&["mute v at 1", "unmute v at 2"]);
    let out = rig.play(2 * BEAT + 500);
    let (on, off) = (BEAT - 100, 2 * BEAT - 100);
    fades(&out[on..off], A, 0.0, "mute, echoes");
    fades(&out[off..], 0.0, A, "unmute, echoes");
    // another member, a steady one, beside clicks on the beats
    let mut rig = Rig::new(1, &[DC, K, "k { seq x 1 2 3 4 }", "group g { v; k }"]);
    rig.say("start g");
    rig.play(100);
    rig.lines(&["mute g at 1", "unmute g at 2"]);
    let out = rig.play(2 * BEAT + 500);
    // the click on the mute's frame isn't heard, the steady one fades
    fades(&out[on..off], A, 0.0, "mute, another member");
    let back = &out[off - 1..];
    assert!(
        step(back) <= 4.0 * A / FADE as f32,
        "a jump: {}",
        step(back)
    );
    steady(&back[REST..], A, "unmute, another member");
}

// `g` holds `long` and `short`, in either order, and is muted from beat 1 to
// beat 2; `long` plays its one note between, on 1.5, and `short` one on 2
fn unmuted_on_a_note(long: &str, short: &str, order: &str) -> (Vec<f32>, Vec<f32>) {
    let lines = [
        long,
        short,
        "l { seq x 2.5 in 8 }",
        "n { seq x 1 3 in 8 }",
        order,
        "start g",
    ];
    let want = heard(&lines, 3 * BEAT);
    let mut rig = Rig::new(1, &lines);
    rig.play(100);
    rig.lines(&["mute g at 1", "unmute g at 2"]);
    let got = rig.play(3 * BEAT - 100);
    assert_eq!(
        peak(&got[BEAT - 100..2 * BEAT - 100]),
        0.0,
        "{order}: muted"
    );
    (
        got[2 * BEAT - 101..].to_vec(),
        want[2 * BEAT - 1..].to_vec(),
    )
}

const ORDERS: [&str; 2] = ["group g { l; n }", "group g { n; l }"];

#[test]
fn unmute_of_a_group_fades_in_a_note_that_began_during_the_mute() {
    for order in ORDERS {
        let (got, want) = unmuted_on_a_note("voice l from \"dc\"", "voice n from \"click\"", order);
        near(want[0], A, 1e-4, "the long note is there");
        near(want[1], 2.0 * A, 1e-4, "and the click on the frame");
        assert!(
            step(&got) <= 4.0 * A / FADE as f32,
            "{order}: {}",
            step(&got)
        );
        steady(&got[REST..], A, order);
    }
}

#[test]
fn unmute_of_a_group_on_a_note_is_whole_if_the_others_have_ended() {
    for order in ORDERS {
        // the other's note is 480 frames long
        let (got, want) = unmuted_on_a_note(
            "voice l from \"dc\" end=0.0012",
            "voice n from \"burst\"",
            order,
        );
        assert_eq!(want[0], 0.0, "{order}: the other note is over");
        assert!(peak(&want[1..]) > 0.4, "{order}: a note on the frame");
        assert!(got[1..] == want[1..], "{order}: the note isn't whole");
    }
}

#[test]
fn unmute_of_something_stopped_whose_echoes_ring_fades() {
    let g = "group g { v }";
    for (lines, name) in [
        (vec![DC, g, "g { delay d time=1b fb=0 mix=1 }"], "g"),
        (vec![DC, g, "v { delay d time=1b fb=0 mix=1 }"], "g"),
        (vec![DC, "v { delay d time=1b fb=0 mix=1 }"], "v"),
    ] {
        let mut rig = Rig::new(1, &lines);
        rig.say(&format!("start {name}"));
        rig.play(2 * BEAT);
        rig.say(&format!("mute {name}"));
        rig.play(REST);
        rig.say(&format!("stop {name}"));
        assert_eq!(peak(&rig.play(1000)), 0.0, "{lines:?}: muted");
        rig.say(&format!("unmute {name}"));
        fades(&rig.play(600), 0.0, A, &format!("{lines:?}"));
    }
}

#[test]
fn mute_of_a_voice_heard_only_through_a_pre_send_fades() {
    let fx = "v { delay d mix=0 gain=0; send s to=r level=1 pre=yes }";
    let mut rig = Rig::new(1, &[DC, R, fx, "start v"]);
    steady(&rig.play(1000), A, "only what is sent");
    rig.say("mute v");
    fades(&rig.play(600), A, 0.0, "mute");
    rig.say("unmute v");
    fades(&rig.play(600), 0.0, A, "unmute");
}

// as a group's `gain=0`, its mute comes after its members' own taps
#[test]
fn a_muted_group_leaves_its_members_buffers_and_keys_alone() {
    let take = "buffer take from=v length=2400f";
    let mut rig = Rig::new(1, &[DC, "group g { v }", "start g", take, "mute g"]);
    settles(&mut rig, 0.0, "muted");
    rig.say("start take");
    rig.play(3000);
    rig.lines(&["remove g", "voice re from take", "start re"]);
    steady(&rig.play(2000), A, "the take");

    for tap in ["post", "pre"] {
        let mut rig = Rig::new(1, &[S, W, "group g { s }"]);
        rig.say(&format!("w {{ {DUCK} sidechain=s tap={tap} }}"));
        rig.lines(&["start g", "start w", "mute g"]);
        let ducked = under(&mut rig);
        assert!(ducked < 0.5 * A, "tap={tap}: {ducked}");
    }
}

#[test]
fn a_mute_stays_until_unmute() {
    for lines in [
        &["stop v", "start v"][..],
        &["pause v", "resume v"],
        &["cut v", "start v"],
        &["start v"],
        &["stop all", "start all"],
        &["v gain=0.9"],
        &["v from \"full\"", "v from \"dc\"", "start v"],
        &["group g { v }", "start g"],
        &["group g { v }", "start g", "ungroup g.v"],
        &["group g { v }", "start g", "ungroup g"],
    ] {
        let what = lines.join("; ");
        let mut rig = Rig::new(1, &[DC, "start v", "mute v"]);
        rig.play(REST);
        for line in lines {
            rig.say(line);
            assert_eq!(peak(&rig.play(500)), 0.0, "{what}: after {line}");
        }
        rig.say("unmute v");
        let out = rig.play(1000);
        assert!(out[999] > 0.8 * A, "{what}: {}", out[999]);
    }
    // and one muted before it ever played
    let mut rig = Rig::new(1, &[DC, "mute v"]);
    rig.play(REST);
    rig.say("start v");
    assert_eq!(peak(&rig.play(500)), 0.0, "from the first frame");
    // a new voice of the name is heard
    rig.lines(&["remove v", DC, "start v"]);
    settles(&mut rig, A, "a new one");
}

#[test]
fn a_mute_belongs_to_its_object() {
    // in and out of a muted group
    let mut rig = Rig::new(1, &[DC, W, "group g { w }", "start g", "start v"]);
    rig.play(100);
    rig.say("mute g");
    settles(&mut rig, A, "only v");
    rig.say("g { v }");
    settles(&mut rig, 0.0, "v too");
    rig.say("stop g.w");
    rig.say("ungroup g.v");
    settles(&mut rig, A, "out of it");
    // `mute all` mutes the group, not its members; `unmute all` everything
    let mut rig = Rig::new(1, &[DC, W, "group g { v }", "start g", "start w"]);
    rig.play(100);
    rig.say("mute all");
    settles(&mut rig, 0.0, "all");
    rig.say("ungroup g.v");
    settles(&mut rig, A, "v wasn't");
    rig.lines(&["mute v", "group g { v }"]);
    settles(&mut rig, 0.0, "all again");
    rig.say("unmute g w");
    settles(&mut rig, A, "v still is");
    rig.say("unmute all");
    settles(&mut rig, 2.0 * A, "members too");
}

#[test]
fn a_muted_member_and_a_muted_group_are_two_things() {
    let mut rig = Rig::new(1, &[DC, "group g { v }", "start g"]);
    rig.lines(&["mute g", "mute g.v"]);
    settles(&mut rig, 0.0, "both");
    rig.say("unmute g");
    settles(&mut rig, 0.0, "the member");
    rig.lines(&["mute g", "unmute g.v"]);
    settles(&mut rig, 0.0, "the group");
    rig.say("unmute g");
    settles(&mut rig, A, "neither");
}

// ---- waiting lines and scripts ----

#[test]
fn a_mute_can_wait_for_a_beat() {
    let mut rig = Rig::new(1, &[DC, "start v"]);
    rig.play(100);
    rig.say("mute v at 1");
    assert!(!state(&rig).contains("mute"), "{}", state(&rig));
    let out = rig.play(BEAT + 500);
    let at = BEAT - 100;
    steady(&out[..at - 1], A, "until the beat");
    fades(&out[at..], A, 0.0, "on it");
    assert!(state(&rig).contains("mute v"), "{}", state(&rig));
    rig.say("wait 1 by main then unmute all");
    rig.play(BEAT + 500);
    assert!(!state(&rig).contains("mute"), "{}", state(&rig));
    settles(&mut rig, A, "unmuted");
}

#[test]
fn then_after_a_mute_goes_on_at_once() {
    let mut rig = Rig::new(1, &[DC, W, "start v w"]);
    rig.play(100);
    rig.say("mute v then w gain=0");
    let out = rig.play(600);
    near(out[1], A, 0.02, "w is gone, v has just begun to fade");
    assert_eq!(peak(&out[FADE + 2..]), 0.0);
}

#[test]
fn a_waiting_mute_is_dropped_with_its_voice() {
    let mut rig = Rig::new(1, &[DC, "start v"]);
    rig.play(100);
    rig.say("mute v at 1");
    assert!(rig.say("remove v").contains("W103"));
    // the new voice has the old one's place
    rig.lines(&[DC, "start v"]);
    steady(&rig.play(2 * BEAT), A, "never muted");
}

#[test]
fn a_waiting_line_makes_a_send_and_starts_its_return() {
    for (before, line) in [
        (R, "wait 1 by main then v { send s to=r level=1 }"),
        (
            "v gain=1",
            "wait 1 by main then group r { } and v { send s to=r level=1 }",
        ),
        (
            "v gain=1",
            "wait 1 by main then group r { } then v { send s to=r level=1 }",
        ),
    ] {
        let mut rig = Rig::new(1, &[DC, "start v"]);
        rig.lines(&[before, line]);
        assert!(!state(&rig).contains("send"), "{line}");
        let out = rig.play(BEAT + 500);
        steady(&out[..BEAT - 1], A, line);
        steady(&out[BEAT + 1..], 2.0 * A, line);
        assert!(state(&rig).contains("send s to=r level=1"), "{line}");
    }
}

#[test]
fn a_waiting_line_moves_a_send() {
    let mut rig = sending("level=1");
    rig.say("group q gain=0.5 { }");
    rig.say("wait 1 by main then v.s to=q then wait 1 by main then v.s to=none");
    assert!(state(&rig).contains("to=r"), "{}", state(&rig));
    let out = rig.play(BEAT + 1000);
    steady(&out[..BEAT - 1], 2.0 * A, "r");
    steady(&out[BEAT + REST..], 1.5 * A, "q, started by it");
    assert!(state(&rig).contains("to=q"), "{}", state(&rig));
    rig.play(BEAT);
    assert!(state(&rig).contains("to=none"), "{}", state(&rig));
    settles(&mut rig, A, "none");
}

// the line carries the return's start with it, as a waiting `start r` would
#[test]
fn a_waiting_send_starts_a_return_that_was_stopped_meanwhile() {
    for off in ["stop r", "pause r", "cut r"] {
        let mut rig = Rig::new(1, &[DC, R, "start v"]);
        rig.say("wait 1 by main then v { send s to=r level=1 }");
        rig.lines(&[off]);
        let out = rig.play(BEAT + 500);
        steady(&out[..BEAT - 1], A, off);
        steady(&out[BEAT + 1..], 2.0 * A, &format!("{off}, then the send"));
        rig.say("stop r");
        settles(&mut rig, A, "stopped for good");
    }
}

#[test]
fn waiting_sends_that_run_in_another_order_than_typed_start_the_return() {
    let lines = [
        DC,
        W,
        R,
        "v { send s to=none level=1 }",
        "w { send s to=none level=1 }",
        "start v w",
        "wait 3 by main then v.s to=r",
        "wait 1 by main then w.s to=r",
    ];
    let mut rig = Rig::new(1, &lines);
    let out = rig.play(3 * BEAT + 500);
    steady(&out[..BEAT - 1], 2.0 * A, "neither");
    steady(&out[BEAT + 1..3 * BEAT - 1], 3.0 * A, "the later line");
    steady(&out[3 * BEAT + 1..], 4.0 * A, "both");
    // the first line goes with its voice
    let mut rig = Rig::new(1, &lines);
    rig.play(100);
    assert!(rig.say("remove v").contains("W103"));
    let out = rig.play(BEAT + 500);
    steady(&out[..BEAT - 101], A, "w alone");
    steady(&out[BEAT - 99..], 2.0 * A, "and its send");
}

#[test]
fn a_waiting_send_leaves_a_running_return_alone() {
    let run = |line: &str| {
        let mut rig = Rig::new(1, &[DC, W, R, "r { lfo sway to=gain depth=0.5 freq=1hz }"]);
        rig.lines(&["w { send s to=none level=1 }", "v { send s to=r level=1 }"]);
        // `w` doesn't play: it has nothing to send
        rig.lines(&["start v", line]);
        rig.play(2 * BEAT)
    };
    let want = run("v gain=1");
    near(want[12_000], 2.5 * A, 0.01, "the lfo moves it");
    for line in [
        "wait 0.5 by main then w.s to=r",
        "wait 0.5 by main then w { send t to=r }",
    ] {
        for (f, (g, w)) in run(line).iter().zip(&want).enumerate() {
            near(*g, *w, 1e-6, &format!("{line}, frame {f}"));
        }
    }
}

#[test]
fn a_waiting_removal_takes_the_group_from_its_sends() {
    for how in ["remove r", "ungroup r"] {
        let mut rig = sending("level=1");
        rig.say(&format!("wait 1 by main then {how}"));
        let out = rig.play(BEAT + 1000);
        steady(&out[..BEAT - 1], 2.0 * A, "until then");
        steady(&out[BEAT + REST..], A, how);
        let text = state(&rig);
        assert!(!text.contains("group r"), "{how}: {text}");
        assert!(text.contains("send s to=none level=1"), "{how}: {text}");
        rig.lines(&[R, "v.s to=r"]);
        settles(&mut rig, 2.0 * A, "a new one");
    }
}

#[test]
fn a_waiting_send_is_dropped_with_its_group_or_voice() {
    let mut rig = Rig::new(1, &[DC, R, "start v"]);
    rig.say("wait 1 by main then v { send s to=r level=1 }");
    assert!(rig.say("remove r").contains("W103"));
    rig.lines(&[R, "start r"]);
    steady(&rig.play(BEAT + 1000), A, "never made");
    assert!(!state(&rig).contains("send"));

    let mut rig = Rig::new(1, &[DC, R, "start v"]);
    rig.say("wait 1 by main then v { send s to=r level=1 }");
    assert!(rig.say("remove v").contains("W103"));
    rig.lines(&[DC, "start v"]);
    steady(&rig.play(BEAT + 1000), A, "not on the new voice");
}

#[test]
fn a_script_sends_mutes_and_unmutes() {
    let mut rig = Rig::new(1, &[DC, "start v"]);
    rig.script(
        "group r { }\nv { send s to=r level=1 }\nwait 1\nmute v\nwait 1\nunmute v\n\
         v.s level=0\nwait 1\nv.s to=none\nwait 4\n",
    );
    let mut heard = Vec::new();
    for _ in 0..4 {
        rig.play_script(BEAT / 2);
        heard.push(rig.play(1)[0]);
        rig.play_script(BEAT / 2);
    }
    for (beat, (got, want)) in heard.iter().zip([2.0, 0.0, 1.0, 1.0]).enumerate() {
        near(*got, want * A, 1e-4, &format!("beat {beat}"));
    }
}

#[test]
fn a_scripts_end_stops_the_returns_it_started_by_name_only() {
    for (start, runs_on) in [
        ("start all", true),
        ("start v and start main", true),
        ("start v", true),
        ("start r and start v", false),
    ] {
        let mut rig = Rig::new(1, &[]);
        rig.script(&format!(
            "{DC}\n{R}\nv {{ send s to=r level=1 }}\n{start}\nwait 1\nend\n"
        ));
        rig.play_script(BEAT / 2);
        near(rig.play(1)[0], 2.0 * A, 1e-4, start);
        rig.play_script(BEAT);
        // only `v`: `start main` would start the return with it. A voice plays,
        // and so does a return, while the clock that `end` stopped stands still
        rig.say("start v");
        let want = if runs_on { 2.0 * A } else { A };
        settles(&mut rig, want, &format!("{start}, after the end"));
    }
}

// ---- state ----

#[test]
fn what_state_prints_sounds_the_same() {
    let lines = [
        DC,
        W,
        K,
        "voice x from \"dc\"",
        "group r { delay d time=20ms fb=0.5 mix=0.5 }",
        "group q gain=0.5 { }",
        "group g gain=0.7 { w; x }",
        "v { send s to=r level=0.3; filter f cutoff=3000; send t to=q pre=yes }",
        "w { delay d mix=0 gain=0.5; send s to=q level=0 }",
        "w { send t to=r level=0.8 }",
        "k { send s to=none; send t to=r }",
        "mute x",
        "stop w.t",
    ];
    let mut rig = Rig::new(1, &lines);
    let text = state(&rig);
    let mut fresh = Rig::new(1, &[]);
    fresh.say(&text);
    assert_eq!(state(&fresh), text);
    for rig in [&mut rig, &mut fresh] {
        rig.play(REST);
        rig.say("start g v k");
    }
    let (a, b) = (rig.play(4000), fresh.play(4000));
    assert!(peak(&a) > 0.5);
    for (x, y) in a.iter().zip(&b) {
        near(*x, *y, 1e-6, "loaded");
    }
}
