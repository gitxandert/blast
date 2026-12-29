//! RNDc's tests: random parameter values, the language, the mirror and the
//! engine end to end.

use super::{Code, LangErr};
use crate::audio_processing::commands::testing::*;
use crate::audio_processing::commands::*;
use crate::audio_processing::dsc_rand::set_session_seed;
use crate::audio_processing::dsc_time::sample_rate;
use crate::audio_processing::engine::{Conductor, Event, VoiceParam};
use crate::audio_processing::processes::{Draw, LfoTarget, Process};
use crate::audio_processing::test_util::{render, run, setup, track};
use crate::file_parsing::decode_helpers::AudioFile;

// a long mono track of a constant, 0.5: a voice's output is 0.5 times its gain
fn dc() -> AudioFile {
    track("dc", 16384, 600_000)
}

fn rig(lines: &[&str]) -> (CmdProcessor, Conductor) {
    sample_rate::set(48_000);
    set_session_seed(11);
    let (mut cp, mut c) = setup(1, vec![dc(), track("dc2", 16384, 600_000)]);
    c.apply(cp.boot());
    for line in lines {
        run(&mut cp, &mut c, line);
    }
    (cp, c)
}

fn near(got: f32, want: f32, what: &str) {
    assert!(
        (got - want).abs() < 1e-5,
        "{what}: got {got}, wanted {want}"
    );
}

// the frames (not 0) at which the output changed
fn changes(out: &[f32]) -> Vec<usize> {
    (1..out.len())
        .filter(|&i| (out[i] - out[i - 1]).abs() > 1e-7)
        .collect()
}

fn rnds(cp: &CmdProcessor) -> usize {
    cp.engine_state.rnds.len()
}

// the random processes the engine holds
fn engine_rnds(c: &Conductor) -> usize {
    c.procs
        .iter()
        .filter(|(_, s)| matches!(s.process, Process::Rnd(_)))
        .count()
}

fn state(cp: &CmdProcessor) -> String {
    cp.state(None).unwrap()
}

// ---- the engine ----

#[test]
fn rnd_on_hit_rerolls() {
    // a tick is 100 frames: the seq hits every 100 frames
    let (_cp, mut c) = rig(&[
        "voice v from \"dc\" on 100f",
        "v gain=(pick(0.2, 0.4, 0.6, 0.8) every note)",
        "v { seq s 1 2 3 4 }",
        "start v",
    ]);
    let out = render(&mut c, 1, 1_200);
    let allowed = [0.1, 0.2, 0.3, 0.4];
    for (i, got) in out.iter().enumerate() {
        assert!(
            allowed.iter().any(|a| (got - a).abs() < 1e-5),
            "frame {i}: {got} is not one the draw gives"
        );
    }
    // it changes on hits and only on hits; the value is in place by the
    // frame after the hit (it lands in the hit's own frame: the roll runs
    // after the seq in the same frame)
    let hits: Vec<usize> = (0..12).map(|k| k * 100).collect();
    for at in changes(&out) {
        assert!(hits.contains(&at), "changed at {at}, not on a hit");
    }
    for k in 0..12 {
        let seg = &out[k * 100 + 1..(k + 1) * 100];
        assert!(seg.iter().all(|v| *v == seg[0]), "steady within hit {k}");
        assert_eq!(out[k * 100], seg[0], "the roll is in the hit's own frame");
    }
    assert!(changes(&out).len() >= 3, "it never re-rolled");
}

#[test]
fn rnd_every_4b_fires_on_beats() {
    // 120 bpm at 48 kHz: a beat is 24 000 frames, so 4b is 96 000
    let (_cp, mut c) = rig(&[
        "voice v from \"dc\" on 120b",
        "v gain=(roll(0.1, 0.9) every 4b)",
        "start v",
    ]);
    let out = render(&mut c, 1, 300_000);
    let at = changes(&out);
    assert_eq!(at.len(), 3, "{at:?}");
    for (got, want) in at.iter().zip([96_000usize, 192_000, 288_000]) {
        assert!(got.abs_diff(want) <= 1, "rolled at {got}, wanted {want}");
    }
    // the first value, drawn when the line applied, plays from frame 0
    assert!(out[0] >= 0.05 - 1e-5 && out[0] <= 0.45 + 1e-5);
}

#[test]
fn rnd_every_by_other_clock() {
    // the voice's clock ticks every 100 frames; main (120 bpm) every 24 000
    let (_cp, mut c) = rig(&[
        "voice v from \"dc\" on 100f",
        "v gain=(roll(0.1, 0.9) every 1b by main)",
        "start v",
    ]);
    let out = render(&mut c, 1, 50_000);
    let at = changes(&out);
    assert_eq!(at.len(), 2, "{at:?}");
    for (got, want) in at.iter().zip([24_000usize, 48_000]) {
        assert!(got.abs_diff(want) <= 1, "rolled at {got}, wanted {want}");
    }
    // without `by` it counts on the voice's own clock
    let (_cp, mut c) = rig(&[
        "voice v from \"dc\" on 100f",
        "v gain=(roll(0.1, 0.9) every 1b)",
        "start v",
    ]);
    let out = render(&mut c, 1, 1_000);
    assert_eq!(changes(&out).len(), 9);
}

#[test]
fn rnd_over_glides_linearly() {
    let (_cp, mut c) = rig(&[
        "voice v from \"dc\" on 100f",
        "v gain=(roll(0.1, 0.9) every 4b over 2b)",
        "start v",
    ]);
    // the first value glides too (the voice isn't playing yet, so it jumps),
    // then the roll at frame 400 slides over 200 frames
    let out = render(&mut c, 1, 700);
    let (from, to) = (out[399], out[650]);
    assert!((from - to).abs() > 1e-4, "no change to glide");
    for k in 0..200 {
        let want = from + (to - from) * k as f32 / 200.0;
        near(out[400 + k], want, &format!("glide at {k}"));
    }
}

#[test]
fn rnd_paused_owner_no_burst() {
    // main keeps ticking while the voice is paused
    let (mut cp, mut c) = rig(&[
        "voice v from \"dc\" on 100f",
        "v gain=(roll(0.1, 0.9) every 1b by main)",
        "start v",
    ]);
    let before = render(&mut c, 1, 1_000);
    run(&mut cp, &mut c, "pause v");
    // four periods of main pass
    render(&mut c, 1, 100_000);
    run(&mut cp, &mut c, "resume v");
    let after = render(&mut c, 1, 30_000);
    // the first frame back is the value it had, and it rolls once, at the
    // next crossing, not once for every period it missed
    near(after[0], before[999], "no roll on resume");
    assert_eq!(changes(&after).len(), 1, "{:?}", changes(&after));
}

#[test]
fn rnd_plain_set_removes() {
    let (mut cp, mut c) = rig(&[
        "voice v from \"dc\" on 100f",
        "v gain=(roll(0.1, 0.9) every 1b)",
        "start v",
    ]);
    assert_eq!((rnds(&cp), engine_rnds(&c)), (1, 1));
    render(&mut c, 1, 500);
    run(&mut cp, &mut c, "v gain=1");
    assert_eq!(rnds(&cp), 0);
    let out = render(&mut c, 1, 1_000);
    assert_eq!(engine_rnds(&c), 0);
    assert!(out.iter().all(|v| (v - 0.5).abs() < 1e-6));

    // the same value as the first draw still removes it
    let (mut cp, mut c) = rig(&[
        "voice v from \"dc\" on 100f",
        "v gain=(pick(0.5, 0.5) every note)",
        "start v",
    ]);
    assert_eq!(rnds(&cp), 1);
    run(&mut cp, &mut c, "v gain=0.5");
    assert_eq!((rnds(&cp), engine_rnds(&c)), (0, 0));
}

#[test]
fn rnd_plain_glide_removes() {
    let (mut cp, mut c) = rig(&[
        "voice v from \"dc\" on 100f",
        "v gain=(roll(0.1, 0.9) every 1b)",
        "start v",
    ]);
    render(&mut c, 1, 50);
    run(&mut cp, &mut c, "v gain=0.2 over 2b");
    assert_eq!(rnds(&cp), 0);
    let out = render(&mut c, 1, 1_000);
    assert_eq!(engine_rnds(&c), 0);
    // it ends at the glide's value and stays there
    near(out[999], 0.1, "landed");
    assert!(changes(&out[300..]).is_empty());
}

#[test]
fn rnd_owner_removed_removes() {
    let (mut cp, mut c) = rig(&[
        "voice v from \"dc\" on 100f",
        "v gain=(roll(0.1, 0.9) every 1b)",
        "v pan=(pick(-0.5, 0.5) every note)",
        "voice w from \"dc2\"",
        "w pan=(pick(-0.5, 0.5) every note)",
        "start v",
    ]);
    assert_eq!((rnds(&cp), engine_rnds(&c)), (3, 3));
    run(&mut cp, &mut c, "remove v");
    render(&mut c, 1, 100);
    assert_eq!((rnds(&cp), engine_rnds(&c)), (1, 1));
    // a group's goes with the group
    run(&mut cp, &mut c, "group g { w }");
    run(&mut cp, &mut c, "g gain=(roll(0.5, 1) every note)");
    assert_eq!(rnds(&cp), 2);
    run(&mut cp, &mut c, "remove g");
    render(&mut c, 1, 100);
    assert_eq!((rnds(&cp), engine_rnds(&c)), (0, 0));
    // every ID went back
    assert_eq!(cp.engine_state.ids.procs.live(), 0);
}

#[test]
fn rnd_target_fx_removed_removes() {
    let (mut cp, mut c) = rig(&[
        "voice v from \"dc\" on 100f",
        "v { filter lo cutoff=800 }",
        "v.lo cutoff=(roll(500, 4000) every note)",
        "v.lo q=(pick(1, 2) every note)",
    ]);
    assert_eq!((rnds(&cp), engine_rnds(&c)), (2, 2));
    run(&mut cp, &mut c, "remove v.lo");
    render(&mut c, 1, 10);
    assert_eq!((rnds(&cp), engine_rnds(&c)), (0, 0));
    let out = std::mem::take(&mut cp.outbox);
    assert!(
        out.contains("W102") && out.contains("v.lo.cutoff"),
        "no warning for the dropped values: {out}"
    );
    // a new effect that reuses the ID isn't written to
    run(&mut cp, &mut c, "v { filter hi cutoff=800 }");
    assert_eq!(rnds(&cp), 0);
    // the same goes for a wave
    run(
        &mut cp,
        &mut c,
        "voice o { wave s1 shape=saw freq=220; wave s2 freq=330 }",
    );
    run(&mut cp, &mut c, "o.s1 gain=(roll(0.2, 0.5) every note)");
    assert_eq!(rnds(&cp), 1);
    run(&mut cp, &mut c, "remove o.s1");
    assert_eq!((rnds(&cp), engine_rnds(&c)), (0, 0));
}

#[test]
fn rnd_lfo_still_adds_on_top() {
    // a base of 0.4, and a square lfo of 0.1 around it: 0.3 and 0.5
    let (_cp, mut c) = rig(&[
        "voice v from \"dc\" on 100f",
        "v gain=(pick(0.4, 0.4) every note)",
        "v { lfo w to=gain depth=0.1 freq=2b shape=square }",
        "start v",
    ]);
    let out = render(&mut c, 1, 800);
    let (mut lo, mut hi) = (false, false);
    for got in &out {
        let low = (got - 0.5 * 0.3).abs() < 1e-5;
        let high = (got - 0.5 * 0.5).abs() < 1e-5;
        assert!(low || high, "{got} is not the base plus or minus the lfo");
        lo |= low;
        hi |= high;
    }
    assert!(lo && hi);
}

#[test]
fn rnd_group_gain_each_member_hit() {
    let (_cp, mut c) = rig(&[
        "voice a from \"dc\" on 100f",
        "voice b from \"dc2\" on 100f",
        "group g on 100f { a; b }",
        "a { seq s 1 }",
        "b { seq s 3 }",
        "g gain=(roll(0.2, 1) every note)",
        "start g",
    ]);
    let out = render(&mut c, 1, 1_300);
    // a hits at 0, 400, 800; b at 200, 600, 1000: the gain moves at each
    let at = changes(&out);
    for want in [200, 400, 600, 800, 1000, 1200] {
        assert!(at.contains(&want), "no roll at {want}: {at:?}");
    }
    for got in &at {
        assert!(got % 200 == 0, "rolled at {got}, between hits");
    }
}

#[test]
fn rnd_replaced_not_duplicated() {
    let (mut cp, mut c) = rig(&[
        "voice v from \"dc\" on 100f",
        "v gain=(roll(0.1, 0.9) every 1b)",
        "start v",
    ]);
    run(&mut cp, &mut c, "v gain=(roll(0.1, 0.9) every 2b)");
    assert_eq!((rnds(&cp), engine_rnds(&c)), (1, 1));
    run(&mut cp, &mut c, "v gain=(pick(0.3, 0.6) every note)");
    assert_eq!((rnds(&cp), engine_rnds(&c)), (1, 1));
    // the engine's process is the new one
    let spec = c
        .procs
        .iter()
        .find_map(|(_, s)| match &s.process {
            Process::Rnd(r) => Some(r.spec().1),
            _ => None,
        })
        .unwrap();
    assert_eq!(spec, LfoTarget::Voice(VoiceParam::Gain));
    // restating the same text changes nothing, and says so
    let out = local(&mut cp, "v gain=(pick(0.3, 0.6) every note)");
    assert!(out.is_empty() || out.contains("W101"), "{out}");
    assert_eq!(rnds(&cp), 1);
}

#[test]
fn rnd_works_with_a_voice_and_fx_made_in_the_same_line() {
    let (cp, mut c) = rig(&[
        "voice v from \"dc\" on 100f gain=(roll(0.2, 0.4) every note) { filter lo cutoff=(roll(500, 2000) every note); seq s 1 2 3 4 }",
        "start v",
    ]);
    assert_eq!((rnds(&cp), engine_rnds(&c)), (2, 2));
    render(&mut c, 1, 500);
}

// ---- the language ----

fn session() -> CmdProcessor {
    let mut cp = lang_processor();
    sample_rate::set(48_000);
    lok(&mut cp, "voice lead from \"kick\" on 100f");
    lok(&mut cp, "lead { filter lo cutoff=800 }");
    lok(&mut cp, "voice w { wave s1 shape=saw freq=220 }");
    cp
}

fn first_error(cp: &mut CmdProcessor, line: &str) -> LangErr {
    lerr(cp, line).remove(0)
}

fn args_of(cmd: Command) -> Vec<RndArgs> {
    match cmd {
        Command::Rnd(a) => vec![a],
        Command::Batch(b) => b.cmds.into_iter().flat_map(args_of).collect(),
        _ => Vec::new(),
    }
}

#[test]
fn random_timing_parses() {
    let mut cp = session();
    // every, by and over, in that order
    let a = args_of(lok(
        &mut cp,
        "lead pan=(pick(-0.5, 0, 0.5) every 1b by main over 0.5b)",
    ));
    assert_eq!(a.len(), 1);
    // 1b is 1 tick; 0.5b of a 100-frame tick is 50 frames
    assert_eq!(a[0].every, Some(1.0));
    assert_eq!(a[0].glide, 50);
    assert!(matches!(*a[0].draw, Draw::Pick { n: 3, .. }));
    // `by` is main's clock, not the voice's
    let main = cp.engine_state.main_id().unwrap();
    assert_eq!(a[0].tempo, TempoUse::Shared(main));
    // only over, only every, neither
    let a = args_of(lok(&mut cp, "lead pan=(roll(-1, 1) every note over 2b)"));
    assert_eq!((a[0].every, a[0].glide), (None, 200));
    let a = args_of(lok(&mut cp, "lead pan=(roll(-1, 1) every 4b)"));
    assert_eq!((a[0].every, a[0].glide), (Some(4.0), 0));
    let a = args_of(lok(&mut cp, "lead pan=(roll(-1, 1) every note)"));
    assert_eq!((a[0].every, a[0].glide), (None, 0));
    // a bare number is periods of the owner (4 ticks); time units convert
    let a = args_of(lok(&mut cp, "lead pan=(roll(-1, 1) every 2)"));
    assert_eq!(a[0].every, Some(8.0));
    let a = args_of(lok(&mut cp, "lead pan=(roll(-1, 1) every 1000ms)"));
    assert_eq!(a[0].every, Some(480.0));
    // on hit, with no clock
    let a = args_of(lok(&mut cp, "lead pan=(roll(-1, 1, 0.5) every note)"));
    assert_eq!((a[0].every, a[0].glide), (None, 0));
    assert!(matches!(*a[0].draw, Draw::Range { step: Some(_), .. }));
    // the arguments are in the parameter's units
    let a = args_of(lok(&mut cp, "lead gain=(roll(-12db, 0db) every note)"));
    assert!(
        matches!(*a[0].draw, Draw::Range { lo, hi, .. } if lo < 0.3 && (hi - 1.0).abs() < 1e-6)
    );
    let a = args_of(lok(&mut cp, "lead pitch=(pick(7st, 12st, 0st) every note)"));
    assert!(matches!(*a[0].draw, Draw::Pick { n: 3, .. }));
}

#[test]
fn random_timing_errors() {
    let mut cp = session();
    let e = first_error(&mut cp, "lead pan=(roll(-1, 1) by main)");
    assert_eq!(e.code, Code::WrongType, "{e:?}");
    assert!(e.message.contains("'by' needs 'every'"), "{}", e.message);
    let e = first_error(
        &mut cp,
        "lead pan=(roll(-1, 1) every note over 1b every 1b)",
    );
    assert_eq!(e.code, Code::Unexpected, "{e:?}");
    let e = first_error(&mut cp, "lead pan=(roll(-1, 1) every 0)");
    assert_eq!(e.code, Code::OutOfRange, "{e:?}");
    let e = first_error(&mut cp, "lead pan=(roll(-1, 1) every 1b over 0b)");
    assert_eq!(e.code, Code::OutOfRange, "{e:?}");
    // an unknown clock is the same error `at … by` gives
    let e = first_error(&mut cp, "lead pan=(roll(-1, 1) every 1b by nowhere)");
    assert_eq!(e.code, Code::UnknownName, "{e:?}");
    // timing on an env setting
    lok(&mut cp, "lead { env amp decay=100ms }");
    let e = first_error(&mut cp, "lead.amp decay=(roll(10ms, 50ms) every 1b)");
    assert_eq!(e.code, Code::RandomNotHere, "{e:?}");
    // a pick has no range to glide
    let e = first_error(&mut cp, "lead pan=(pick(-1, 1) every note) over 1b");
    assert_eq!(e.code, Code::WrongType, "{e:?}");
    assert_eq!(
        e.suggestion.as_deref(),
        Some("only the range of a roll glides")
    );
    // a hz is a rate, not a length
    let e = first_error(&mut cp, "lead pan=(roll(-1, 1) every 2hz)");
    assert_eq!(e.code, Code::WrongType, "{e:?}");
}

#[test]
fn random_param_not_allowed_here() {
    let mut cp = session();
    let new_text = "only env settings, lfo depth/freq/offset and voice, group, effect and wave parameters draw again and again";
    // a mode setting, a word setting, an lfo setting, the wave ratio
    for line in [
        "lead loop=(pick(off, forward) every note)",
        "lead loop=(roll(1, 2) every note)",
        "lead choir=(roll(1, 4) every note)",
        "lead { lfo wob to=pan depth=0.5 shape=(pick(sine, saw) every note) }",
        "w.s1 ratio=(roll(1, 2) every note)",
        "lead { seq s 1 2 | melo lead (roll(60, 62) every note) }",
        "lead.lo type=(pick(lp, hp) every note)",
    ] {
        let e = first_error(&mut cp, line);
        assert_eq!(e.code, Code::RandomNotHere, "{line}: {e:?}");
        assert!(e.message.contains(new_text), "{line}: {}", e.message);
    }
    // the parameters take them
    for line in [
        "lead gain=(roll(0, 2) every note)",
        "lead pan=(pick(-1, 1) every note)",
        "lead rate=(roll(0.5, 2) every note)",
        "lead pitch=(roll(-12st, 12st) every note)",
        "lead stretch=(roll(0.5, 2) every note)",
        "lead start=(roll(0, 0.2) every note)",
        "lead.lo cutoff=(roll(500, 4000) every note)",
        "lead.lo mix=(roll(0, 1) every note)",
        "w.s1 freq=(pick(220hz, 330hz) every note)",
        "w.s1 gain=(roll(-12db, 0db) every note)",
    ] {
        lok(&mut cp, line);
    }
    // the units rules of env draws apply: db on gain only, no mixing
    let e = first_error(&mut cp, "lead pan=(roll(-6db, 0.5) every note)");
    assert!(
        matches!(e.code, Code::WrongType | Code::RandomNotHere),
        "{e:?}"
    );
    // out of range, as a plain value
    let e = first_error(&mut cp, "lead pan=(roll(0, 3) every note)");
    assert_eq!(e.code, Code::OutOfRange, "{e:?}");
}

#[test]
fn state_prints_random_param_as_written() {
    let mut cp = session();
    lok(&mut cp, "lead gain=(roll(0.5, 1, 0.25) every 4b over 1b)");
    lok(&mut cp, "lead pan=(pick(-0.5, 0, 0.5) every note)");
    lok(&mut cp, "lead.lo cutoff=(roll(500, 2000) every 4b by main)");
    lok(&mut cp, "w.s1 gain=(roll(-12db, 0db) every note)");
    lok(&mut cp, "group g { lead }");
    lok(&mut cp, "g gain=(pick(0.5, 1) every 2b)");
    let text = state(&cp);
    assert!(
        text.contains("gain=(roll(0.5, 1, 0.25) every 4b over 1b)"),
        "{text}"
    );
    assert!(
        text.contains("pan=(pick(-0.5, 0, 0.5) every note)"),
        "{text}"
    );
    assert!(
        text.contains("filter lo cutoff=(roll(500, 2000) every 4b by main)"),
        "{text}"
    );
    assert!(
        text.contains("gain=(roll(-12db, 0db) every note)"),
        "{text}"
    );
    assert!(
        text.contains("group g") && text.contains("gain=(pick(0.5, 1) every 2b)"),
        "{text}"
    );
    // it isn't a named process
    assert!(!text.contains("seq") && !text.contains("%rnd"), "{text}");
    let names = cp.completions("pause lead.", 11);
    assert!(
        !names
            .iter()
            .any(|n| n.contains("gain") || n.contains("rnd")),
        "{names:?}"
    );
    assert!(cp.engine_state.procs.is_empty());
    // and it round-trips: the printed session builds the same one
    sample_rate::set(48_000);
    let mut script = lang_processor();
    let whole = script.parse(&text);
    assert!(whole.is_ok(), "the printed session didn't apply");
    assert_eq!(state(&script), text);
    // a plain value prints as plain again
    lok(&mut cp, "lead pan=0.25");
    let text = state(&cp);
    assert!(
        text.contains("pan=0.25") && !text.contains("pick(-0.5"),
        "{text}"
    );
}

#[test]
fn rnd_every_follows_its_owner_to_another_clock() {
    let (mut cp, mut c) = rig(&[
        "voice v from \"dc\" on 100f",
        "v gain=(roll(0.1, 0.9) every 1b)",
        "start v",
    ]);
    // 100-frame ticks: a roll each 100 frames
    assert_eq!(changes(&render(&mut c, 1, 1_000)).len(), 9);
    // on a clock of 250-frame ticks, it counts those
    run(&mut cp, &mut c, "v on 250f");
    let out = render(&mut c, 1, 1_000);
    let at = changes(&out);
    assert!(at.len() <= 5 && at.len() >= 3, "{at:?}");
}

// ---- review round 1 ----

// a clock `c` of 1000-frame ticks, running, and two voices on it
fn on_c(extra: &[&str]) -> (CmdProcessor, Conductor) {
    let mut lines = vec![
        "clock c 1000f",
        "start c",
        "voice kick from \"dc\" on c",
        "voice hat from \"dc2\" on c",
    ];
    lines.extend(extra);
    rig(&lines)
}

// tells the mirror what the engine's waiting lines did
fn pump(cp: &mut CmdProcessor, rx: &mut crate::audio_processing::engine::EngineRx) {
    for e in rx.events() {
        if let crate::audio_processing::engine::Event::ScheduleFired {
            seq_no,
            total,
            applied,
        } = e
        {
            cp.engine_state.note_schedule_fired(seq_no, total, applied);
        }
    }
}

fn code_of(cp: &mut CmdProcessor, line: &str) -> Code {
    lerr(cp, line)[0].code
}

fn rnd_tempo(cp: &CmdProcessor, c: &Conductor) -> (TempoId, TempoId) {
    let id = *cp.engine_state.rnds.keys().next().unwrap();
    (
        cp.engine_state.rnds[&id].tempo,
        c.procs.get(id.index()).unwrap().tempo,
    )
}

#[test]
fn rnd_pending_is_not_reachable_from_a_line_typed_now() {
    let (mut cp, mut c) = on_c(&["kick { filter lo cutoff=800 }"]);
    run(
        &mut cp,
        &mut c,
        "wait 2 by c then kick pan=(roll(-1, 1) every note)",
    );
    run(
        &mut cp,
        &mut c,
        "wait 2 by c then kick.lo cutoff=(roll(500, 2000) every note)",
    );
    assert_eq!(rnds(&cp), 2);
    // a plain set, a replacement, a removal of the effect
    assert_eq!(code_of(&mut cp, "kick pan=0"), Code::NotCreatedYet);
    assert_eq!(
        code_of(&mut cp, "kick pan=(pick(0, 1) every note)"),
        Code::NotCreatedYet
    );
    assert_eq!(code_of(&mut cp, "kick.lo cutoff=900"), Code::NotCreatedYet);
    assert_eq!(code_of(&mut cp, "remove kick.lo"), Code::NotCreatedYet);
    // and the owner can't move off the clock the Rnd will be made on
    run(&mut cp, &mut c, "clock d 500f");
    assert_eq!(code_of(&mut cp, "kick on d"), Code::NotCreatedYet);
    assert_eq!(rnds(&cp), 2);
    // the waiting lines then run: nothing panicked, and the engine has them
    let mut rx = crate::audio_processing::test_util::rx(&mut c);
    render(&mut c, 1, 3_000);
    pump(&mut cp, &mut rx);
    assert_eq!(engine_rnds(&c), 2);
    // once made, they can be changed
    run(&mut cp, &mut c, "kick pan=0");
    assert_eq!(rnds(&cp), 1);
}

#[test]
fn rnd_timed_plain_set_is_refused_with_a_message() {
    let (mut cp, mut c) = on_c(&["kick pan=(roll(-1, 1) every note)"]);
    for line in [
        "kick pan=0 after 2 by c",
        "kick pan=(pick(0, 1) every note) after 2 by c",
        "wait 2 by c then kick pan=0.5",
    ] {
        let e = lerr(&mut cp, line).remove(0);
        assert_eq!(e.code, Code::CannotWait, "{line}: {e:?}");
        assert!(
            e.message.contains(
                "kick pan has a random value: end it or replace it with a line that doesn't wait (no at/after/wait)"
            ),
            "{line}: {}",
            e.message
        );
    }
    // a line that doesn't wait still works
    run(&mut cp, &mut c, "kick pan=0");
    assert_eq!(rnds(&cp), 0);
    // a line that waits with `then` may make one where there is none
    run(
        &mut cp,
        &mut c,
        "wait 2 by c then kick pan=(pick(0, 1) every note)",
    );
}

#[test]
fn rnd_steps_are_in_the_parameters_units() {
    let mut cp = session();
    for line in [
        "lead gain=(roll(-12db, 0db, 3db) every note)",
        "lead gain=(roll(0.25, 1, 3db) every note)",
        "lead pitch=(roll(0.5, 2, 0.25) every note)",
        "lead pitch=(roll(0.5, 2, 1) every note)",
        "lead pitch=(roll(-12st, 12st, 1x) every note)",
    ] {
        let e = first_error(&mut cp, line);
        assert_eq!(e.code, Code::WrongType, "{line}: {e:?}");
    }
    let e = first_error(&mut cp, "lead pitch=(roll(0.5, 2, 0.25) every note)");
    assert_eq!(
        e.suggestion.as_deref(),
        Some("write the step in st or c: pitch=(roll(-12st, 12st, 1st) every note)")
    );
    // a zero step is out of range
    let e = first_error(&mut cp, "lead gain=(roll(0, 1, 0) every note)");
    assert_eq!(e.code, Code::OutOfRange, "{e:?}");
    // the right units give the right grid
    let mut rng = crate::audio_processing::dsc_rand::X128P::new(5);
    let a = args_of(lok(&mut cp, "lead gain=(roll(0.25, 1, 0.25) every note)"));
    for _ in 0..40 {
        let x = a[0].draw.draw(&mut rng);
        assert!(
            [0.25, 0.5, 0.75, 1.0].iter().any(|g| (x - g).abs() < 1e-5),
            "{x}"
        );
    }
    let a = args_of(lok(
        &mut cp,
        "lead pitch=(roll(-12st, 12st, 1st) every note)",
    ));
    for _ in 0..40 {
        let x = a[0].draw.draw(&mut rng);
        assert!((x - x.round()).abs() < 1e-4 && x.abs() <= 12.0, "{x}");
    }
    let a = args_of(lok(&mut cp, "lead pitch=(roll(0.5, 2, 1st) every note)"));
    assert!(matches!(*a[0].draw, Draw::Range { step: Some(s), .. } if (s - 1.0).abs() < 1e-6));
    // whatever the step, the draw can't overflow
    let bad = Draw::Range {
        lo: 0.0,
        hi: 1.0,
        step: Some(0.0),
    };
    let _ = bad.draw(&mut rng);
    let bad = Draw::Range {
        lo: 0.0,
        hi: f32::MAX,
        step: Some(f32::MIN_POSITIVE),
    };
    let _ = bad.draw(&mut rng);
}

#[test]
fn rnd_clock_in_use_by_a_random_value() {
    let (mut cp, mut c) = on_c(&["clock d 500f", "kick pan=(roll(-1, 1) every 1 by d)"]);
    let e = lerr(&mut cp, "remove d").remove(0);
    assert_eq!(e.code, Code::InUse, "{e:?}");
    assert!(e.message.contains("random value kick.pan"), "{}", e.message);
    // after the Rnd lets go, d can go
    run(&mut cp, &mut c, "kick pan=0");
    run(&mut cp, &mut c, "remove d");
}

#[test]
fn rnd_follows_its_owner_in_the_same_command() {
    let (mut cp, mut c) = on_c(&[
        "clock d 300f",
        "start d",
        "voice lead from \"dc\" on d",
        "start lead",
    ]);
    run(&mut cp, &mut c, "lead pan=(roll(-1, 1) every 1)");
    let own = rnd_tempo(&cp, &c).1;
    // a move that waits: the Rnd stays until it applies, then goes with it
    let mut events = crate::audio_processing::test_util::rx(&mut c);
    run(&mut cp, &mut c, "lead on c after 2 by c");
    let cid = cp.engine_state.context_names["c"];
    let (mirror, engine) = rnd_tempo(&cp, &c);
    assert_eq!(mirror, own, "the mirror records the move when it runs");
    assert_eq!(engine, own, "the engine hasn't moved it yet");
    render(&mut c, 1, 3_000);
    for e in events.events() {
        if let Event::ScheduleFired {
            seq_no,
            total,
            applied,
        } = e
        {
            cp.engine_state.note_schedule_fired(seq_no, total, applied);
        }
    }
    let (mirror, engine) = rnd_tempo(&cp, &c);
    assert_eq!((mirror, engine), (cid, cid));
    assert!(c.tempos.get(cid.index()).is_some());
    // a move typed now, onto a clock of its own: the old own clock frees
    // only after the Rnd has left it
    run(&mut cp, &mut c, "lead on 200f");
    let (mirror, engine) = rnd_tempo(&cp, &c);
    assert_eq!(mirror, engine);
    assert!(c.tempos.get(engine.index()).is_some());
}

#[test]
fn rnd_by_takes_only_a_clock() {
    let (mut cp, mut c) = on_c(&[
        "hat { seq s 1 2 on 200f }",
        "kick { filter lo cutoff=800 }",
        "group g { voice m from \"dc2\" }",
        "voice w { wave s1 freq=220 }",
    ]);
    for by in ["hat", "hat.s", "g", "kick.lo", "w.s1", "g.m"] {
        let line = format!("kick pan=(roll(-1, 1) every 1 by {by})");
        let e = lerr(&mut cp, &line).remove(0);
        assert!(
            matches!(e.code, Code::WrongType | Code::UnknownName),
            "{line}: {e:?}"
        );
    }
    let e = lerr(&mut cp, "kick pan=(roll(-1, 1) every 1 by hat.s)").remove(0);
    assert_eq!(
        e.suggestion.as_deref(),
        Some("by takes a clock: name a clock, or leave by off to count on the owner's clock")
    );
    assert_eq!(
        code_of(&mut cp, "kick pan=(roll(-1, 1) every 1 by nowhere)"),
        Code::UnknownName
    );
    assert_eq!(rnds(&cp), 0);
    // a clock works, and so does main
    run(&mut cp, &mut c, "kick pan=(roll(-1, 1) every 1 by c)");
    run(&mut cp, &mut c, "hat pan=(roll(-1, 1) every 1 by main)");
    assert_eq!(rnds(&cp), 2);
    // the owners can go or move: they hold no clock the Rnds need
    run(&mut cp, &mut c, "remove g");
    run(&mut cp, &mut c, "remove hat");
    run(&mut cp, &mut c, "clock d 500f");
    run(&mut cp, &mut c, "kick on d");
    assert_eq!(rnds(&cp), 1);
}

#[test]
fn rnd_by_state_round_trips_with_a_later_clock() {
    let mut cp = lang_processor();
    sample_rate::set(48_000);
    lok(&mut cp, "voice lead from \"kick\" on 100f");
    lok(&mut cp, "clock slow 60b");
    lok(
        &mut cp,
        "lead pan=(pick(-0.5, 0.5) every 1b by slow over 0.5b)",
    );
    lok(&mut cp, "lead { filter lo cutoff=800 }");
    lok(&mut cp, "lead.lo cutoff=(roll(500, 2000) every 2b by main)");
    let text = state(&cp);
    assert!(
        text.contains("by slow") && text.contains("by main"),
        "{text}"
    );
    let mut again = lang_processor();
    assert!(
        again.parse(&text).is_ok(),
        "the printed session didn't apply:\n{text}"
    );
    assert_eq!(state(&again), text);
}

#[test]
fn rnd_pending_errors_say_where() {
    let (mut cp, mut c) = on_c(&["clock d 500f", "kick { filter lo cutoff=800 }"]);
    run(
        &mut cp,
        &mut c,
        "wait 2 by c then kick.lo cutoff=(roll(500, 2000) every note)",
    );
    for line in ["kick on d", "remove kick.lo"] {
        let e = lerr(&mut cp, line).remove(0);
        assert_eq!(e.code, Code::NotCreatedYet, "{line}");
        assert!(e.span.col > 0, "{line}: no position: {e:?}");
    }
}
