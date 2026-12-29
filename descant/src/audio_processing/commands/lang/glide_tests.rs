//! GLDa's and GLDb's tests: the curve after `over`, and range glides, from
//! the language to the engine.

use super::Code;
use crate::audio_processing::commands::testing::*;
use crate::audio_processing::commands::*;
use crate::audio_processing::dsc_rand::set_session_seed;
use crate::audio_processing::dsc_time::sample_rate;

use crate::audio_processing::engine::glide::Curve;
use crate::audio_processing::engine::{Conductor, EngineRx, Event, VoiceParam, events::describe};
use crate::audio_processing::processes::Process;
use crate::audio_processing::test_util::{render, run, rx, setup, track, vid};

// a long mono track of a constant, 0.5: a voice's output is 0.5 times its gain
fn rig(lines: &[&str]) -> (CmdProcessor, Conductor) {
    sample_rate::set(48_000);
    set_session_seed(11);
    let (mut cp, mut c) = setup(
        1,
        vec![track("dc", 16384, 600_000), track("dc2", 16384, 600_000)],
    );
    c.apply(cp.boot());
    for line in lines {
        run(&mut cp, &mut c, line);
    }
    (cp, c)
}

// every command of a line, flat
fn flat(cmd: Command) -> Vec<Command> {
    match cmd {
        Command::Batch(b) => b.cmds.into_iter().flat_map(flat).collect(),
        other => vec![other],
    }
}

// what the SetParams of a line carry: parameter, frames, curve
fn sets(cp: &mut CmdProcessor, line: &str) -> Vec<(VoiceParam, u32, Curve)> {
    flat(lok(cp, line))
        .into_iter()
        .filter_map(|c| match c {
            Command::SetParam(a) => Some((a.param, a.frames, a.curve)),
            _ => None,
        })
        .collect()
}

fn session() -> CmdProcessor {
    let mut cp = lang_processor();
    lok(&mut cp, "voice v from \"kick\"");
    cp
}

fn curve_of(cp: &mut CmdProcessor, line: &str) -> Curve {
    let s = sets(cp, line);
    assert_eq!(s.len(), 1, "{line}");
    s[0].2
}

#[test]
fn over_takes_a_curve() {
    let mut cp = session();
    assert_eq!(curve_of(&mut cp, "v gain=0.5 over 2b exp"), Curve::Exp(4.0));
    assert_eq!(curve_of(&mut cp, "v gain=0.4 over 2b log"), Curve::Log(4.0));
    assert_eq!(
        curve_of(&mut cp, "v gain=0.3 over 2b out(2)"),
        Curve::Out(2.0)
    );
    assert_eq!(
        curve_of(&mut cp, "v gain=0.2 over 2b inout"),
        Curve::InOut(3.0)
    );
    assert_eq!(curve_of(&mut cp, "v gain=0.1 over 2b sine"), Curve::Sine);
    assert_eq!(
        curve_of(&mut cp, "v gain=0.6 over 2b smooth"),
        Curve::Smooth
    );
    assert_eq!(
        curve_of(&mut cp, "v gain=0.7 over 2b smoother"),
        Curve::Smoother
    );
    assert_eq!(
        curve_of(&mut cp, "v gain=0.8 over 2b s(12)"),
        Curve::S(12.0)
    );
    assert_eq!(curve_of(&mut cp, "v gain=0.9 over 2b s"), Curve::S(8.0));
    // `in` is a curve word too, with and without a strength
    assert_eq!(curve_of(&mut cp, "v gain=0.5 over 8 in"), Curve::In(3.0));
    assert_eq!(curve_of(&mut cp, "v gain=0.4 over 8 in(5)"), Curve::In(5.0));
    // no word, or `lin`: a straight line, as ever
    assert_eq!(curve_of(&mut cp, "v gain=0.3 over 2b"), Curve::Lin);
    assert_eq!(curve_of(&mut cp, "v gain=0.2 over 2b lin"), Curve::Lin);
    // a value without `over` has no glide and no curve
    let s = sets(&mut cp, "v gain=0.1");
    assert_eq!((s[0].1, s[0].2), (0, Curve::Lin));
    // each setting keeps its own curve
    let s = sets(&mut cp, "v gain=0 over 1b exp pan=1 over 2b s(12)");
    assert_eq!(s.len(), 2);
    assert_eq!(s[0].2, Curve::Exp(4.0));
    assert_eq!(s[1].2, Curve::S(12.0));
    // the duration is the same with or without a curve
    let a = sets(&mut cp, "v pitch=7st over 2b out(2)");
    let b = sets(&mut cp, "v pitch=0st over 2b");
    assert_eq!(a[0].1, b[0].1);
    assert_eq!(a[0].2, Curve::Out(2.0));
}

#[test]
fn over_takes_a_curve_on_every_kind_of_setting() {
    let mut cp = session();
    // an effect parameter
    lok(&mut cp, "v { filter lo cutoff=1000 }");
    let cmds = flat(lok(&mut cp, "v.lo cutoff=4000 over 1b exp(6)"));
    let Command::Fx(a) = &cmds[0] else {
        panic!("an Fx")
    };
    assert!(
        matches!(a.op, FxOp::Set { frames, curve: Curve::Exp(k), .. } if frames > 0 && k == 6.0)
    );
    // a group's gain
    lok(&mut cp, "group g { v }");
    let cmds = flat(lok(&mut cp, "g gain=0.5 over 4b smooth"));
    assert!(
        cmds.iter().any(
            |c| matches!(c, Command::GroupGain(a) if a.curve == Curve::Smooth && a.frames > 0)
        )
    );
    // a clock's rate
    lok(&mut cp, "clock a 120b");
    lok(&mut cp, "start a");
    let cmds = flat(lok(&mut cp, "clock a 140b over 8 sine"));
    assert!(
        matches!(&cmds[..], [Command::TempoSet(a)] if a.curve == Curve::Sine && a.frames > 0),
        "clock"
    );
    // a tuning
    lok(&mut cp, "tuning t edo=12");
    let cmds = flat(lok(&mut cp, "t edo=19 over 8b s(6)"));
    assert!(
        cmds.iter().any(|c| matches!(c,
            Command::Tuning(TuningArgs { op: TuningOp::Set { curve: Curve::S(k), frames, .. }, .. })
                if *k == 6.0 && *frames > 0)),
        "tuning"
    );
    // a seq's feel
    lok(&mut cp, "v { seq s 1 2 3 4 }");
    let cmds = flat(lok(&mut cp, "v.s chance=50 over 8 in"));
    let Some(Command::SeqEdit(a)) = cmds.iter().find(|c| matches!(c, Command::SeqEdit(_))) else {
        panic!("a SeqEdit")
    };
    assert!(
        matches!(a.feel[0], Some(f) if f.curve == Curve::In(3.0) && f.frames > 0),
        "{:?}",
        a.feel
    );
    // an lfo's depth
    lok(&mut cp, "v { lfo wob to=pan depth=0.5 freq=1hz }");
    let cmds = flat(lok(&mut cp, "v.wob depth=0.1 over 4 log"));
    let Some(Command::LfoEdit(a)) = cmds.iter().find(|c| matches!(c, Command::LfoEdit(_))) else {
        panic!("an LfoEdit")
    };
    assert!(
        matches!(a.depth, Some(f) if f.curve == Curve::Log(4.0) && f.frames > 0),
        "{:?}",
        a.depth
    );
}

#[test]
fn over_still_leaves_in_n_to_the_statement() {
    let mut cp = session();
    lok(&mut cp, "v { seq s 1 2 3 4 }");
    // `in 8` after an over is the period, not a curve
    let cmds = flat(lok(&mut cp, "v.s chance=50 over 8 in 8"));
    let Some(Command::SeqEdit(a)) = cmds.iter().find(|c| matches!(c, Command::SeqEdit(_))) else {
        panic!("a SeqEdit")
    };
    assert_eq!(a.period, 8);
    assert!(matches!(a.feel[0], Some(f) if f.curve == Curve::Lin));
}

#[test]
fn curve_strength_errors() {
    let mut cp = session();
    // out of range, on a curve without a strength, an unknown word
    for (line, want) in [
        ("v gain=0 over 1b exp(30)", "goes from 0.1 to 20"),
        ("v gain=0 over 1b exp(0)", "goes from 0.1 to 20"),
        ("v gain=0 over 1b in(9)", "goes from 1 to 8"),
        ("v gain=0 over 1b s(0.5)", "goes from 1 to 40"),
        ("v gain=0 over 1b sine(2)", "takes no strength"),
        ("v gain=0 over 1b lin(2)", "takes no strength"),
        ("v gain=0 over 1b wobble", "'wobble' is not a curve"),
    ] {
        let e = &lerr(&mut cp, line)[0];
        assert_eq!(e.code, Code::WrongType, "{line}: {e:?}");
        assert!(e.message.contains(want), "{line}: {}", e.message);
        // the hint lists the curves
        let hint = e.suggestion.as_deref().unwrap_or("");
        assert!(
            hint.contains("smoother") && hint.contains("inout"),
            "{hint}"
        );
    }
    // a malformed strength is a syntax error
    assert!(cp.parse("v gain=0 over 1b exp(").is_err());
    assert!(cp.parse("v gain=0 over 1b exp()").is_err());
    assert!(cp.parse("v gain=0 over 1b exp(2").is_err());
    // nothing changed
    assert_eq!(cp.engine_state.voices.len(), 1);
}

#[test]
fn random_timing_over_takes_a_curve() {
    let mut cp = session();
    let cmds = flat(lok(&mut cp, "v gain=(roll(0.1, 0.9) every 4b over 2b exp)"));
    let rnd = cmds
        .iter()
        .find_map(|c| match c {
            Command::Rnd(a) => Some(a),
            _ => None,
        })
        .expect("an Rnd");
    assert!(rnd.glide > 0);
    assert_eq!(rnd.curve, Curve::Exp(4.0));
    // the first value glides on the curve too
    let first = cmds.iter().find_map(|c| match c {
        Command::SetParam(a) => Some(a.curve),
        _ => None,
    });
    assert_eq!(first, Some(Curve::Exp(4.0)));
    // without a curve it is a line, with a strength it is kept
    let cmds = flat(lok(&mut cp, "v pan=(roll(-1, 1) every 4b over 2b)"));
    assert!(
        cmds.iter()
            .any(|c| matches!(c, Command::Rnd(a) if a.curve == Curve::Lin))
    );
    let cmds = flat(lok(&mut cp, "v pan=(roll(-1, 1) every 4b over 2b out(2))"));
    assert!(
        cmds.iter()
            .any(|c| matches!(c, Command::Rnd(a) if a.curve == Curve::Out(2.0)))
    );
    // state prints it back, and a new curve is a change
    let text = cp.state(None).unwrap();
    assert!(
        text.contains("pan=(roll(-1, 1) every 4b over 2b out(2))"),
        "{text}"
    );
    let cmds = flat(lok(&mut cp, "v pan=(roll(-1, 1) every 4b over 2b in)"));
    assert!(cmds.iter().any(|c| matches!(c, Command::Rnd(_))));
    // a bad curve in it is the same error
    let e = &lerr(&mut cp, "v pan=(roll(-1, 1) every 4b over 2b sine(2))")[0];
    assert_eq!(e.code, Code::WrongType);
    // `every` after `over` is still the old error
    let e = &lerr(&mut cp, "v pan=(roll(-1, 1) every note over 1b every 1b)")[0];
    assert_eq!(e.code, Code::Unexpected);
}

// a voice playing 0.5 times its gain
#[test]
fn a_curved_voice_glide_runs_on_the_curve() {
    let (mut cp, mut c) = rig(&["voice v from \"dc\" on 100f", "start v"]);
    let out = render(&mut c, 1, 100);
    assert!((out[99] - 0.5).abs() < 1e-5);
    run(&mut cp, &mut c, "v gain=0 over 1000f exp");
    let out = render(&mut c, 1, 1000);
    let curve = Curve::Exp(4.0);
    // within a frame of the curve (the gain lands a frame before the sample
    // it shows in)
    let gain = |frame: usize| 0.5 * (1.0 - curve.at(frame as f32 / 1000.0));
    for at in [250, 500, 750] {
        let (lo, hi) = (gain(at + 1), gain(at - 1));
        assert!(
            out[at - 1] >= lo - 1e-5 && out[at - 1] <= hi + 1e-5,
            "at {at}: {} not in {lo}..{hi}",
            out[at - 1]
        );
    }
    assert!(out[999] < 0.01, "{}", out[999]);
    // the same glide as a line is far ahead a quarter in
    run(&mut cp, &mut c, "v gain=1");
    run(&mut cp, &mut c, "v gain=0 over 1000f");
    let out = render(&mut c, 1, 1000);
    assert!((out[249] - 0.5 * 0.75).abs() < 1e-3, "{}", out[249]);
    assert!(out[999] < 0.01, "{}", out[999]);
}

// `then` waits for the glide's length, whatever its curve
#[test]
fn then_waits_for_a_curved_glide() {
    let (mut cp, mut c) = rig(&[
        "voice v from \"dc\" on 100f",
        "voice w from \"dc2\" on 100f",
        "w gain=0.1",
        "start v",
        "start w",
    ]);
    render(&mut c, 1, 100);
    run(&mut cp, &mut c, "v gain=0 over 1000f exp then w gain=1");
    let w_gain = |c: &Conductor| c.voices.get(1).unwrap().state.get_param(VoiceParam::Gain);
    render(&mut c, 1, 990);
    assert_eq!(w_gain(&c), 0.1, "w must wait for the whole glide");
    render(&mut c, 1, 30);
    assert_eq!(w_gain(&c), 1.0);
    // a `thenif` agrees: the curved glide ran its course
    run(&mut cp, &mut c, "v gain=1 over 500f out thenif w gain=0.3");
    render(&mut c, 1, 600);
    assert_eq!(w_gain(&c), 0.3);
}

#[test]
fn a_tuning_takes_the_curve_of_its_longest_over() {
    // whichever setting comes first, the 8b glide and its curve win
    for line in [
        "t edo=19 over 8b exp period=1900c over 2b sine",
        "t edo=19 over 2b sine period=1900c over 8b exp",
    ] {
        let (mut cp, mut c) = rig(&["tuning t edo=12"]);
        run(&mut cp, &mut c, line);
        let t = c.tunings.iter().map(|(_, t)| t).next().expect("a tuning");
        assert_eq!(t.curve, Curve::Exp(4.0), "{line}");
        // 8 beats at 120 bpm
        assert_eq!(t.total, 4 * 48_000, "{line}");
    }
}

// ---- GLDb: range glides ----

// `v` and `w` playing on a clock of 100-frame ticks, `v` hit on every tick
fn playing(lines: &[&str]) -> (CmdProcessor, Conductor) {
    let mut all = vec![
        "voice v from \"dc\" on 100f",
        "voice w from \"dc2\" on 100f",
        "w gain=0.1",
        "v { seq s 1 2 3 4 }",
    ];
    all.extend(lines);
    all.extend(["start v", "start w"]);
    let (cp, mut c) = rig(&all);
    render(&mut c, 1, 10);
    (cp, c)
}

fn base(c: &Conductor, cp: &CmdProcessor, voice: &str, p: VoiceParam) -> f32 {
    let id = vid(cp, voice);
    c.voices.get(id.index()).unwrap().state.get_param(p)
}

fn gain(c: &Conductor, cp: &CmdProcessor) -> f32 {
    base(c, cp, "v", VoiceParam::Gain)
}

// the gain after each of the next `n` ticks, with the frames since the call
fn per_tick(c: &mut Conductor, cp: &CmdProcessor, n: usize) -> Vec<(f32, f32)> {
    (1..=n)
        .map(|k| {
            render(c, 1, 100);
            (100.0 * k as f32, gain(c, cp))
        })
        .collect()
}

fn within(x: f32, lo: f32, hi: f32, what: &str) {
    assert!(
        x >= lo - 0.01 && x <= hi + 0.01,
        "{what}: {x} is outside {lo}..{hi}"
    );
}

// every draw of a glide over 1000 frames lies in the range as it was then
fn inside(draws: &[(f32, f32)], from: (f32, f32), to: (f32, f32)) {
    for &(at, x) in draws {
        let t = (at / 1000.0).min(1.0);
        within(
            x,
            from.0 + (to.0 - from.0) * t,
            from.1 + (to.1 - from.1) * t,
            &format!("at {at}"),
        );
    }
}

#[test]
fn range_glide_draws_inside_the_moving_ends() {
    let (mut cp, mut c) = playing(&["v gain=(roll(0.1, 0.2) every 1b)"]);
    run(
        &mut cp,
        &mut c,
        "v gain=(roll(0.7, 0.8) every 1b) over 1000f",
    );
    let draws = per_tick(&mut c, &cp, 14);
    inside(&draws, (0.1, 0.2), (0.7, 0.8));
    within(draws[13].1, 0.7, 0.8, "after the glide");
}

#[test]
fn restating_with_over_draws_nothing() {
    let (mut cp, mut c) = playing(&["v gain=(roll(0.1, 0.2) every note)"]);
    render(&mut c, 1, 20);
    let was = gain(&c, &cp);
    run(
        &mut cp,
        &mut c,
        "v gain=(roll(0.7, 0.8) every note) over 1000f",
    );
    render(&mut c, 1, 30);
    assert_eq!(gain(&c, &cp), was, "the line itself draws nothing");
    // the next hit does
    render(&mut c, 1, 100);
    assert_ne!(gain(&c, &cp), was);
    // the same from a plain value
    let (mut cp, mut c) = playing(&["v gain=0.4"]);
    run(
        &mut cp,
        &mut c,
        "v gain=(roll(0.7, 0.8) every note) over 1000f",
    );
    render(&mut c, 1, 30);
    assert_eq!(gain(&c, &cp), 0.4);
}

#[test]
fn range_glide_on_a_stopped_voice_lands_and_draws() {
    let (mut cp, mut c) = rig(&["voice v from \"dc\" on 100f"]);
    run(
        &mut cp,
        &mut c,
        "v gain=(roll(0.2, 0.3) every note) over 1000f",
    );
    within(gain(&c, &cp), 0.2, 0.3, "landed");
    // and again, from a random value
    run(
        &mut cp,
        &mut c,
        "v gain=(roll(0.6, 0.7) every note) over 1000f",
    );
    within(gain(&c, &cp), 0.6, 0.7, "landed again");
    run(&mut cp, &mut c, "start v");
    let out = render(&mut c, 1, 50);
    within(out[0], 0.3, 0.35, "the first note");
    // a voice made with such a line
    run(
        &mut cp,
        &mut c,
        "voice u from \"dc\" on 100f gain=(roll(0.1, 0.2) every note) over 4b",
    );
    within(
        base(&c, &cp, "u", VoiceParam::Gain),
        0.1,
        0.2,
        "a new voice",
    );
}

#[test]
fn range_glide_from_a_fixed_value_opens_out() {
    let (mut cp, mut c) = playing(&["v gain=0.5"]);
    run(
        &mut cp,
        &mut c,
        "v gain=(roll(0.1, 0.9) every 1b) over 1000f",
    );
    inside(&per_tick(&mut c, &cp, 10), (0.5, 0.5), (0.1, 0.9));
    // a plain glide on it stops where it is
    let (mut cp, mut c) = playing(&["v gain=0"]);
    run(&mut cp, &mut c, "v gain=1 over 1000f");
    render(&mut c, 1, 500);
    let now = gain(&c, &cp);
    run(
        &mut cp,
        &mut c,
        "v gain=(roll(0.1, 0.2) every 1b) over 1000f",
    );
    render(&mut c, 1, 5);
    within(gain(&c, &cp), now, now, "the plain glide stopped");
    inside(&per_tick(&mut c, &cp, 10), (now, now), (0.1, 0.2));
}

#[test]
fn range_glide_from_a_pick() {
    let (mut cp, mut c) = playing(&["v gain=(pick(0.2, 0.6, 0.4) every 1b)"]);
    run(
        &mut cp,
        &mut c,
        "v gain=(roll(0.8, 0.9) every 1b) over 1000f",
    );
    inside(&per_tick(&mut c, &cp, 10), (0.2, 0.6), (0.8, 0.9));
}

#[test]
fn range_glide_from_hold_retrigger_is_refused() {
    let mut cp = session();
    lok(&mut cp, "v { env a decay=4f }");
    for line in [
        "v.a hold=(roll(1b, 2b) every note) over 4b",
        "v.a hold=1b over 4b",
    ] {
        let e = &lerr(&mut cp, line)[0];
        assert_eq!(e.code, Code::WrongType, "{line}");
        assert_eq!(e.suggestion.as_deref(), Some("set a hold length first"));
    }
    lok(&mut cp, "v.a hold=1b");
    lok(&mut cp, "v.a hold=(roll(1b, 2b) every note) over 4b");
}

#[test]
fn range_glide_during_a_range_glide_starts_where_it_is() {
    let (mut cp, mut c) = playing(&["v gain=(roll(0.0, 0.1) every 1b)"]);
    run(
        &mut cp,
        &mut c,
        "v gain=(roll(0.8, 0.9) every 1b) over 1000f",
    );
    render(&mut c, 1, 500);
    run(
        &mut cp,
        &mut c,
        "v gain=(roll(0.0, 0.1) every 1b) over 1000f",
    );
    inside(&per_tick(&mut c, &cp, 10), (0.4, 0.5), (0.0, 0.1));
}

#[test]
fn same_step_stays_on_the_grid() {
    let (mut cp, mut c) = playing(&["v gain=(roll(0.0, 0.2, 0.1) every 1b)"]);
    run(
        &mut cp,
        &mut c,
        "v gain=(roll(0.6, 1.0, 0.1) every 1b) over 1000f",
    );
    for (at, x) in per_tick(&mut c, &cp, 12) {
        let k = (x - 0.6) / 0.1;
        assert!((k - k.round()).abs() < 1e-4, "at {at}: {x} is off the grid");
    }
}

#[test]
fn every_and_inner_over_change_at_once() {
    let (mut cp, mut c) = playing(&["v gain=(roll(0.1, 0.2) every 1b)"]);
    run(
        &mut cp,
        &mut c,
        "v gain=(roll(0.5, 0.6) every 2b over 50f) over 100000f",
    );
    render(&mut c, 1, 1);
    let spec = c
        .procs
        .iter()
        .find_map(|(_, s)| match &s.process {
            Process::Rnd(r) => Some((r.spec().2, r.spec().3)),
            _ => None,
        })
        .unwrap();
    assert_eq!(spec, (Some(2.0), 50));
}

// what the output is after each hit of the next `n` ticks
fn levels(c: &mut Conductor, n: usize) -> Vec<(f32, f32)> {
    (1..=n)
        .map(|k| {
            let out = render(c, 1, 100);
            // the hit inside this stretch is at its frame 90
            (100.0 * k as f32 - 10.0, out[95])
        })
        .collect()
}

#[test]
fn env_setting_range_glides_at_triggers() {
    let (mut cp, mut c) = rig(&[
        "voice v from \"dc\" on 100f",
        "v { seq s 1 2 3 4 }",
        "v { env a sustain=(roll(0.1, 0.2) every note) }",
        "start v",
    ]);
    render(&mut c, 1, 10);
    run(
        &mut cp,
        &mut c,
        "v.a sustain=(roll(0.8, 0.9) every note) over 1000f",
    );
    // the source is 0.5 and the env's level is the sustain it drew
    for (at, x) in levels(&mut c, 14) {
        let t: f32 = (at / 1000.0).min(1.0);
        within(2.0 * x, 0.1 + 0.7 * t, 0.2 + 0.7 * t, "sustain");
    }
}

#[test]
fn env_plain_over_glides() {
    let (mut cp, mut c) = rig(&[
        "voice v from \"dc\" on 100f",
        "v { seq s 1 2 3 4 }",
        "v { env a sustain=0.2 }",
        "start v",
    ]);
    render(&mut c, 1, 10);
    run(&mut cp, &mut c, "v.a sustain=0.8 over 1000f");
    // no jump between hits
    let held = render(&mut c, 1, 50);
    assert!(held.iter().all(|x| (x - 0.1).abs() < 1e-4));
    for (at, x) in levels(&mut c, 14) {
        let t: f32 = (at / 1000.0).min(1.0);
        within(x, 0.1 + 0.3 * t - 0.02, 0.1 + 0.3 * t + 0.02, "sustain");
    }
}

#[test]
fn lfo_setting_range_glides_at_cycles() {
    // a square wave of 400 frames: the first half of a cycle adds depth
    let (mut cp, mut c) = rig(&[
        "voice v from \"dc\" on 100f",
        "v gain=0.5",
        "v { lfo wob to=gain shape=square depth=(roll(0.0, 0.1) every note) }",
        "start v",
    ]);
    render(&mut c, 1, 10);
    run(
        &mut cp,
        &mut c,
        "v.wob depth=(roll(0.4, 0.5) every note) over 4000f",
    );
    render(&mut c, 1, 390);
    for k in 1..=12 {
        let out = render(&mut c, 1, 400);
        let depth = 2.0 * out[10] - 0.5;
        let t = ((400.0 * k as f32) / 4000.0).min(1.0);
        within(depth, 0.4 * t, 0.1 + 0.4 * t, "depth");
    }
}

// the engine's events fed to the mirror; the texts the REPL would print
fn printed(cp: &mut CmdProcessor, rx: &mut EngineRx) -> Vec<String> {
    let mut texts = Vec::new();
    for e in rx.events() {
        match e {
            Event::ScheduleFired {
                seq_no,
                total,
                applied,
            } => cp.engine_state.note_schedule_fired(seq_no, total, applied),
            other => texts.push(describe(&other, &cp.engine_state)),
        }
    }
    texts
}

#[test]
fn then_waits_for_a_range_glide() {
    let (mut cp, mut c) = playing(&[]);
    run(
        &mut cp,
        &mut c,
        "v gain=(roll(0.2, 0.3) every note) over 1000f then w gain=1",
    );
    render(&mut c, 1, 990);
    assert_eq!(base(&c, &cp, "w", VoiceParam::Gain), 0.1);
    render(&mut c, 1, 30);
    assert_eq!(base(&c, &cp, "w", VoiceParam::Gain), 1.0);
    // nothing to wait for on a stopped owner
    let (mut cp, mut c) = rig(&["voice v from \"dc\"", "voice w from \"dc2\""]);
    run(
        &mut cp,
        &mut c,
        "v gain=(roll(0.2, 0.3) every note) over 1000f then w gain=0.3",
    );
    render(&mut c, 1, 2);
    assert_eq!(base(&c, &cp, "w", VoiceParam::Gain), 0.3);
}

// `line` glides for 1000 frames and `after` is typed halfway: what W105 (if
// any) said, and whether `w` was set at the end
fn chain(setup: &[&str], line: &str, after: &[&str]) -> (Vec<String>, bool) {
    let (mut cp, mut c) = playing(setup);
    let mut rx = rx(&mut c);
    run(&mut cp, &mut c, &format!("{line} thenif w gain=0.3"));
    render(&mut c, 1, 500);
    for l in after {
        run(&mut cp, &mut c, l);
    }
    let mut texts = Vec::new();
    for _ in 0..10 {
        render(&mut c, 1, 100);
        texts.extend(printed(&mut cp, &mut rx));
    }
    assert_eq!(c.schedule.waiting(), 0, "{line}");
    let ran = base(&c, &cp, "w", VoiceParam::Gain) == 0.3;
    texts.retain(|t| t.contains("W105"));
    (texts, ran)
}

const RANGE: &str = "v gain=(roll(0.2, 0.3) every note) over 1000f";
const ENV: &str = "v.a attack=(roll(1f, 4f) every note) over 1000f";
const LFO: &str = "v.wob depth=(roll(0.2, 0.3) every note) over 1000f";
const SEQ: &str = "v.s chance=50 over 1000f";
const PROCS: &[&str] = &[
    "v { env a attack=2f decay=2f to=pan depth=0.1 }",
    "v { lfo wob to=pan depth=0.1 }",
];

#[test]
fn thenif_survives_rolls() {
    for line in [RANGE, ENV, LFO, SEQ] {
        let (warned, ran) = chain(PROCS, line, &[]);
        assert!(ran && warned.is_empty(), "{line}: {warned:?}");
    }
    let every = "v gain=(roll(0.2, 0.3) every 1b over 20f) over 1000f";
    let (warned, ran) = chain(&[], every, &[]);
    assert!(ran && warned.is_empty(), "{warned:?}");
}

// `after` cuts `line` short: `w` is not set and W105 names `what`
fn cut(setup: &[&str], line: &str, after: &str, what: &str) {
    let (warned, ran) = chain(setup, line, &[after]);
    assert!(!ran, "{line} / {after}");
    assert_eq!(warned.len(), 1, "{line} / {after}: {warned:?}");
    assert!(
        warned[0].contains(&format!("the glide on {what} was cut short")),
        "{}",
        warned[0]
    );
}

#[test]
fn thenif_sees_a_range_glide_replaced() {
    // another range, a plain value, a plain glide, a rand without over
    for after in [
        "v gain=(roll(0.5, 0.6) every note) over 100f",
        "v gain=0.5",
        "v gain=0.5 over 100f",
        "v gain=(roll(0.5, 0.6) every note)",
    ] {
        cut(&[], RANGE, after, "v.gain");
    }
}

#[test]
fn w105_names_the_setting() {
    cut(PROCS, ENV, "v.a attack=3f", "v.a.attack");
    cut(PROCS, LFO, "v.wob depth=0.5", "v.wob.depth");
    cut(PROCS, SEQ, "v.s chance=70", "v.s.chance");
    cut(
        &["v { filter lo }"],
        "v.lo cutoff=(roll(800, 3000) every note) over 1000f",
        "v.lo cutoff=500",
        "v.lo.cutoff",
    );
}

#[test]
fn thenif_ignores_another_setting() {
    for (line, after) in [
        (ENV, "v.a decay=3f"),
        (LFO, "v.wob offset=0.2"),
        (SEQ, "v.s late=0.1"),
        (RANGE, "v pan=0.5"),
    ] {
        let (warned, ran) = chain(PROCS, line, &[after]);
        assert!(ran && warned.is_empty(), "{line} / {after}: {warned:?}");
    }
}

#[test]
fn thenif_on_a_removed_owner_is_silent() {
    let (warned, _) = chain(&[], RANGE, &["remove v"]);
    assert!(warned.is_empty(), "{warned:?}");
}

#[test]
fn a_new_period_lands_an_lfo_freq_range_glide() {
    let (mut cp, mut c) = playing(&["v { lfo wob to=pan depth=1 freq=(roll(1, 2) every note) }"]);
    let gliding = |c: &Conductor| {
        c.procs.iter().any(|(_, s)| match &s.process {
            Process::Lfo(l) => l.freq_gliding(),
            _ => false,
        })
    };
    run(
        &mut cp,
        &mut c,
        "v.wob freq=(roll(3, 4) every note) over 100000f",
    );
    render(&mut c, 1, 100);
    assert!(gliding(&c));
    run(&mut cp, &mut c, "v in 8");
    render(&mut c, 1, 1);
    assert!(!gliding(&c));
}

#[test]
fn pick_over_is_refused() {
    let mut cp = session();
    lok(&mut cp, "v { lfo wob to=pan depth=0.1 }");
    lok(&mut cp, "v { env a decay=4f }");
    for line in [
        "v gain=(pick(0.2, 0.3) every note) over 1b",
        "v gain=(pick(0.2, 0.3) every 1b) over 1b",
        "v.wob depth=(pick(0.2, 0.3) every note) over 1b",
        "v.a decay=(pick(1b, 2b) every note) over 1b",
    ] {
        let e = &lerr(&mut cp, line)[0];
        assert_eq!(e.code, Code::WrongType, "{line}");
        assert_eq!(
            e.suggestion.as_deref(),
            Some("only the range of a roll glides")
        );
    }
}

#[test]
fn waiting_line_cant_retarget() {
    let mut cp = session();
    lok(&mut cp, "v gain=(roll(0.2, 0.3) every note)");
    for line in [
        "v gain=(roll(0.5, 0.6) every note) over 1b at 4",
        "v gain=(roll(0.5, 0.6) every note) over 1b after 4",
        "v pan=1 over 1b then v gain=(roll(0.5, 0.6) every note) over 1b",
    ] {
        assert_eq!(lerr(&mut cp, line)[0].code, Code::CannotWait, "{line}");
    }
}

#[test]
fn state_prints_the_new_range_and_restating_changes_nothing() {
    let (mut cp, mut c) = playing(&["v gain=(roll(0.1, 0.2) every note)"]);
    run(
        &mut cp,
        &mut c,
        "v gain=(roll(0.7, 0.8) every note) over 1000f log",
    );
    let state = cp.state(None).unwrap();
    assert!(
        state.contains("gain=(roll(0.7, 0.8) every note)"),
        "{state}"
    );
    assert!(!state.contains("over 1000f"), "{state}");
    assert!(matches!(
        cp.parse("v gain=(roll(0.7, 0.8) every note) over 1000f log"),
        Ok(Parsed::Local(_))
    ));
}

#[test]
fn fx_and_group_range_glides_start_from_the_value_now() {
    let (mut cp, mut c) = playing(&["v { filter lo cutoff=400 }", "group g { w }", "start g"]);
    let cutoff = |c: &Conductor| c.voices.get(0).unwrap().fx.base(0, 0).unwrap();
    let group = |c: &Conductor| c.groups.get(0).unwrap().state.gain;
    run(
        &mut cp,
        &mut c,
        "v.lo cutoff=(roll(1000, 1100) every 100f) over 1000f",
    );
    run(
        &mut cp,
        &mut c,
        "g gain=(roll(0.1, 0.2) every 100f) over 1000f",
    );
    render(&mut c, 1, 5);
    assert_eq!((cutoff(&c), group(&c)), (400.0, 1.0));
    for k in 1..=12 {
        render(&mut c, 1, 100);
        let t = (100.0 * k as f32 / 1000.0).min(1.0);
        let at = cutoff(&c);
        assert!(at >= 400.0 + 600.0 * t - 2.0 && at <= 400.0 + 700.0 * t + 2.0);
        within(group(&c), 1.0 - 0.9 * t, 1.0 - 0.8 * t, "group gain");
    }
}

#[test]
fn removing_the_owner_drops_a_thenif_on_its_range_glide() {
    let (mut cp, mut c) = playing(&[]);
    run(
        &mut cp,
        &mut c,
        "v gain=(roll(0.2, 0.4) every note) over 1000f thenif w gain=0.3",
    );
    assert_eq!(c.schedule.waiting(), 1);
    // the mirror warns (W103) as it takes the removal
    cp.outbox.clear();
    run(&mut cp, &mut c, "remove v");
    let out = std::mem::take(&mut cp.outbox);
    assert!(out.contains("W103"), "{out}");
    assert!(cp.engine_state.waiting.is_empty());
    render(&mut c, 1, 10);
    assert_eq!(c.schedule.waiting(), 0);
}

// every base value of a stopped owner's effect or wave, after `lines`
fn bases(lines: &[&str]) -> Vec<f32> {
    let (_, c) = rig(lines);
    let voice = c.voices.get(0).unwrap();
    let group = c.groups.get(0);
    (0..8)
        .flat_map(|p| {
            [
                voice.fx.base(0, p),
                voice.waves.base(0, p),
                group.and_then(|g| g.fx.base(0, p)),
            ]
        })
        .flatten()
        .collect()
}

#[test]
fn a_range_with_an_inner_over_lands_on_a_stopped_owner() {
    const VOICE: &str = "voice v from \"dc\" on 100f";
    let cases: [(&[&str], &str); 3] = [
        (&[VOICE, "v { filter lo }"], "v.lo cutoff"),
        (&["voice v on 100f { wave a freq=440 }"], "v.a freq"),
        (&[VOICE, "group g { v }", "g { filter lo }"], "g.lo cutoff"),
    ];
    for (setup, what) in cases {
        // a random value made with `over`, and one retargeted
        for first in ["300", "(roll(300, 310) every 400b)"] {
            let set = format!("{what}={first}");
            let range = format!("{what}=(roll(5000, 6000) every 400b over 1000f) over 2000f");
            let mut lines = setup.to_vec();
            lines.extend([set.as_str(), range.as_str()]);
            let got = bases(&lines);
            assert!(
                got.iter().any(|x| (5000.0..=6000.0).contains(x)),
                "{what} from {first}: {got:?}"
            );
        }
    }
}

// the loudest sample of a wave under an env on its gain, once it sustains
fn wave_peak(depth: &str) -> f32 {
    let env = format!("u {{ env e sustain=0.5 to=a.gain depth={depth} }}");
    let (_, mut c) = rig(&[
        "voice u on 100000f { wave a freq=2000 gain=0.25 }",
        &env,
        "start u",
    ]);
    render(&mut c, 1, 500);
    render(&mut c, 1, 500)
        .iter()
        .fold(0.0, |m, x| m.max(x.abs()))
}

#[test]
fn an_env_depth_on_a_waves_gain_is_not_clamped() {
    // the level is 1 - depth + depth * 0.5
    let one = wave_peak("1");
    assert!(one > 0.01, "{one}");
    within(wave_peak("2") / one, -0.001, 0.001, "depth=2");
    within(wave_peak("-0.5") / one, 2.45, 2.55, "depth=-0.5");
}

#[test]
fn a_depth_drawn_off_gains_scale_is_clamped() {
    let (mut cp, mut c) = rig(&[
        "voice v from \"dc\" on 100f",
        "v { seq s 1 2 3 4 }",
        "v { env a sustain=0 depth=0 }",
        "start v",
    ]);
    render(&mut c, 1, 10);
    // while the range is narrow, no grid value lies inside: -0.2 is nearest
    run(
        &mut cp,
        &mut c,
        "v.a depth=(roll(0.4, 1, 0.6) every note) over 5000f",
    );
    for x in render(&mut c, 1, 1000) {
        assert!(x.abs() <= 0.5001, "{x}");
    }
}

#[test]
fn a_range_never_takes_a_groups_gain_below_zero() {
    let (mut cp, mut c) = playing(&["group g { w }", "start g", "g gain=0"]);
    run(
        &mut cp,
        &mut c,
        "g gain=(roll(0.4, 1, 0.6) every 100f) over 5000f",
    );
    for _ in 0..20 {
        render(&mut c, 1, 100);
        let gain = c.groups.get(0).unwrap().state.gain;
        assert!(gain >= 0.0, "{gain}");
    }
}

#[test]
fn a_range_glide_ended_on_its_own_line_is_not_watched() {
    // as the plain version: the rest runs
    let plain = chain(&[], "v gain=1 over 1000f and v gain=0.5", &[]);
    assert_eq!(plain, (vec![], true));
    for line in [
        "v gain=(roll(0.2, 0.3) every note) over 1000f and v gain=0.5",
        "v gain=(roll(0.2, 0.3) every note) over 1000f and v gain=(roll(0.6, 0.7) every note)",
    ] {
        for after in [&[][..], &["v pan=(roll(0, 0.1) every note)"][..]] {
            assert_eq!(chain(&[], line, after), plain, "{line} {after:?}");
        }
    }
    // ended and started again: the later one is watched
    let again = "v gain=(roll(0.2, 0.3) every note) over 1000f and v gain=0.5 and v gain=(roll(0.6, 0.7) every note) over 1000f";
    let (warns, ran) = chain(&[], again, &["v gain=1"]);
    assert!(!ran && warns.len() == 1, "{warns:?}");
    assert!(warns[0].contains("v.gain"), "{warns:?}");
}

// ---- NAMES: one glide for several names ----

// `playing`, with a third voice `x`
const THIRD: &[&str] = &["voice x from \"dc\" on 100f", "start x"];

#[test]
fn several_names_glide_together() {
    let (mut cp, mut c) = playing(THIRD);
    let gains = |c: &Conductor, cp: &CmdProcessor| {
        ["v", "w", "x"].map(|n| base(c, cp, n, VoiceParam::Gain))
    };
    assert_eq!(gains(&c, &cp), [1.0, 0.1, 1.0]);
    run(&mut cp, &mut c, "v w gain=0 over 10b");
    render(&mut c, 1, 500);
    let [v, w, x] = gains(&c, &cp);
    within(v, 0.49, 0.51, "v halfway");
    within(w, 0.049, 0.051, "w halfway");
    assert_eq!(x, 1.0);
    render(&mut c, 1, 510);
    assert_eq!(gains(&c, &cp), [0.0, 0.0, 1.0]);

    // a wrong second name: the first one is left alone too
    assert!(cp.parse("v nope gain=0.7").is_err());
    render(&mut c, 1, 200);
    assert_eq!(gains(&c, &cp), [0.0, 0.0, 1.0]);
    // and the mirror didn't take it: the same value is still a change
    run(&mut cp, &mut c, "v w gain=0.7");
    render(&mut c, 1, 10);
    assert_eq!(gains(&c, &cp), [0.7, 0.7, 1.0]);
}

#[test]
fn thenif_after_several_names_sees_a_cut_of_either() {
    // (what is typed halfway, the glide W105 names)
    for (after, what) in [
        (None, None),
        (Some("v gain=0.5"), Some("v.gain")),
        (Some("w gain=0.5"), Some("w.gain")),
        (Some("x pan=0.5"), None),
    ] {
        let (mut cp, mut c) = playing(THIRD);
        let mut rx = rx(&mut c);
        run(&mut cp, &mut c, "v w gain=0 over 1000f thenif x gain=0.3");
        render(&mut c, 1, 500);
        if let Some(line) = after {
            run(&mut cp, &mut c, line);
        }
        assert_eq!(base(&c, &cp, "x", VoiceParam::Gain), 1.0, "{after:?}");
        let mut texts = Vec::new();
        for _ in 0..10 {
            render(&mut c, 1, 100);
            texts.extend(printed(&mut cp, &mut rx));
        }
        texts.retain(|t| t.contains("W105"));
        let ran = base(&c, &cp, "x", VoiceParam::Gain) == 0.3;
        assert_eq!(ran, what.is_none(), "{after:?}");
        match what {
            Some(what) => {
                assert_eq!(texts.len(), 1, "{after:?}: {texts:?}");
                assert!(
                    texts[0].contains(&format!("the glide on {what} was cut short")),
                    "{}",
                    texts[0]
                );
            }
            None => assert!(texts.is_empty(), "{after:?}: {texts:?}"),
        }
    }
}

#[test]
fn each_of_several_names_draws_its_own_value() {
    // the same seed, so the written-out line draws the same two values
    let drawn = |line: &str| {
        let (mut cp, mut c) = playing(&["w { seq s 1 2 3 4 }"]);
        run(&mut cp, &mut c, line);
        render(&mut c, 1, 200);
        ["v", "w"].map(|n| base(&c, &cp, n, VoiceParam::Gain))
    };
    let both = drawn("v w gain=(roll(0.2, 0.9) every note)");
    assert_eq!(
        both,
        drawn("v gain=(roll(0.2, 0.9) every note) and w gain=(roll(0.2, 0.9) every note)")
    );
    assert_ne!(both[0], both[1]);
    for g in both {
        within(g, 0.2, 0.9, "a draw");
    }
}

#[test]
fn removing_one_of_several_names_does_what_it_does_to_the_and_form() {
    // an `after` line goes as a whole; after a `then` only the statement
    // that names what is gone does
    for (wait, line, w) in [("", " after 5 by d", 0.1), ("wait 5b by d then ", "", 0.3)] {
        for set in ["v w gain=0.3", "v gain=0.3 and w gain=0.3"] {
            let line = format!("{wait}{set}{line}");
            let (mut cp, mut c) = playing(&["clock d 100f", "start d"]);
            run(&mut cp, &mut c, &line);
            render(&mut c, 1, 100);
            run(&mut cp, &mut c, "remove v");
            assert_eq!(base(&c, &cp, "w", VoiceParam::Gain), 0.1, "{line}");
            render(&mut c, 1, 600);
            assert_eq!(base(&c, &cp, "w", VoiceParam::Gain), w, "{line}");
            assert_eq!(c.schedule.waiting(), 0, "{line}");
        }
    }
}
