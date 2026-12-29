//! REROLLa's tests: `roll`, `pick`, `every note`, and values that remember how
//! they were made. Numbers in the section comments are the plan's.

use std::collections::BTreeSet;

use super::{Code, LangErr};
use crate::audio_processing::commands::testing::*;
use crate::audio_processing::commands::*;
use crate::audio_processing::dsc_rand::set_session_seed;
use crate::audio_processing::dsc_time::sample_rate;
use crate::audio_processing::engine::{Conductor, Event, VoiceParam};
use crate::audio_processing::processes::{Draw, Process};
use crate::audio_processing::test_util::{render, run, rx, setup, track};

// ---- helpers ----

/// A session with nothing in it but `main`.
fn empty() -> CmdProcessor {
    sample_rate::set(48_000);
    set_session_seed(11);
    lang_processor()
}

/// `lead` (with a filter `lo`, an env `amp` and an lfo `vib`) and a voice of
/// one wave, `w`.
fn session() -> CmdProcessor {
    let mut cp = empty();
    said(&mut cp, "voice lead from \"kick\" on 100f");
    said(&mut cp, "lead { filter lo cutoff=800 }");
    said(&mut cp, "lead { env amp decay=100ms }");
    said(&mut cp, "lead { lfo vib to=pan depth=0.2 }");
    said(&mut cp, "voice w { wave s1 shape=saw freq=220 }");
    cp
}

/// Runs a line that must work; answers what it said (warnings included).
fn said(cp: &mut CmdProcessor, line: &str) -> String {
    let mut text = match cp.parse(line) {
        Ok(Parsed::Engine(_)) => String::new(),
        Ok(Parsed::Local(text)) => text,
        Err(error) => panic!("'{line}' failed: {error}"),
    };
    text.push_str(&std::mem::take(&mut cp.outbox));
    text
}

fn state(cp: &CmdProcessor) -> String {
    cp.state(None).unwrap()
}

/// The length of the balanced `(…)` or `"…"` that `s` starts with.
fn group_len(s: &str) -> usize {
    let (mut depth, mut quoted) = (0usize, false);
    for (i, ch) in s.char_indices() {
        match ch {
            '"' => {
                quoted = !quoted;
                if !quoted && depth == 0 {
                    return i + 1;
                }
            }
            '(' if !quoted => depth += 1,
            ')' if !quoted => {
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
            _ => {}
        }
    }
    panic!("unbalanced: {s}")
}

/// The length of the value or recipe that `s` starts with.
fn term_len(s: &str) -> usize {
    let end = |c: char| c.is_whitespace() || matches!(c, ';' | '}' | '(' | '"');
    let word = s.find(end).unwrap_or(s.len());
    if s[word..].starts_with('(') || (word == 0 && s.starts_with('"')) {
        word + group_len(&s[word..])
    } else {
        word
    }
}

/// `VALUE` and `RECIPE` of the first `KEYVALUE = RECIPE` in `text`; `key` ends
/// right before the value (`gain=`, `in `, `let x = `).
fn shown(text: &str, key: &str) -> (String, Option<String>) {
    let at = text
        .find(key)
        .unwrap_or_else(|| panic!("no '{key}' in:\n{text}"));
    let rest = &text[at + key.len()..];
    let n = term_len(rest);
    let recipe = rest[n..]
        .strip_prefix(" = ")
        .map(|r| r[..term_len(r)].to_string());
    (rest[..n].to_string(), recipe)
}

/// The number a value starts with (`93b`, `-6db` as a gain, `3st`, `12`).
fn number(value: &str) -> f32 {
    if let Some(db) = value.strip_suffix("db") {
        return 10f32.powf(db.parse::<f32>().unwrap() / 20.0);
    }
    value
        .trim_end_matches(|c: char| c.is_ascii_alphabetic())
        .parse()
        .unwrap_or_else(|_| panic!("not a number: {value}"))
}

/// The number at `key`, which must have been made by `recipe`.
fn made(cp: &CmdProcessor, key: &str, recipe: &str) -> f32 {
    let text = state(cp);
    let (value, got) = shown(&text, key);
    assert_eq!(got.as_deref(), Some(recipe), "{key} in:\n{text}");
    number(&value)
}

/// `key` shows `value`, with no recipe.
fn plain(cp: &CmdProcessor, key: &str, value: &str) {
    let text = state(cp);
    assert_eq!(
        shown(&text, key),
        (value.to_string(), None),
        "{key} in:\n{text}"
    );
}

fn param(cp: &CmdProcessor, voice: &str, p: VoiceParam) -> f32 {
    cp.engine_state.voices[&vid(cp, voice)].params[p.index()]
}

fn first_error(cp: &mut CmdProcessor, line: &str) -> LangErr {
    lerr(cp, line).remove(0)
}

/// `line` is `code` every time it is run, and changes nothing.
fn always(cp: &mut CmdProcessor, line: &str, code: Code) -> LangErr {
    let before = state(cp);
    let mut last = None;
    for _ in 0..30 {
        let e = first_error(cp, line);
        assert_eq!(e.code, code, "{line}: {e:?}");
        assert_eq!(state(cp), before, "{line} changed something");
        last = Some(e);
    }
    last.unwrap()
}

/// An error's message and hint.
fn words(e: &LangErr) -> String {
    format!("{} / {}", e.message, e.suggestion.as_deref().unwrap_or(""))
}

/// The state text builds the same session in a fresh one, with another seed:
/// nothing is drawn again.
fn loads_back(cp: &CmdProcessor) -> String {
    let text = state(cp);
    set_session_seed(987_654);
    let mut again = lang_processor();
    if let Err(e) = again.parse(&text) {
        panic!("the printed session didn't apply: {e}\n{text}");
    }
    assert_eq!(state(&again), text);
    text
}

// ---- the engine side ----

fn rig(lines: &[&str]) -> (CmdProcessor, Conductor) {
    sample_rate::set(48_000);
    set_session_seed(11);
    let dc = |name| track(name, 16384, 600_000);
    let (mut cp, mut c) = setup(1, vec![dc("dc"), dc("dc2")]);
    c.apply(cp.boot());
    for line in lines {
        run(&mut cp, &mut c, line);
    }
    (cp, c)
}

// the frames (not 0) at which the output changed
fn changes(out: &[f32]) -> Vec<usize> {
    (1..out.len())
        .filter(|&i| (out[i] - out[i - 1]).abs() > 1e-7)
        .collect()
}

fn engine_rnds(c: &Conductor) -> usize {
    c.procs
        .iter()
        .filter(|(_, s)| matches!(s.process, Process::Rnd(_)))
        .count()
}

/// Renders `frames` and tells the mirror which waiting lines ran.
fn play(
    cp: &mut CmdProcessor,
    c: &mut Conductor,
    events: &mut crate::audio_processing::engine::EngineRx,
    frames: usize,
) {
    render(c, 1, frames);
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
}

fn args_of(cmd: Command) -> Vec<RndArgs> {
    match cmd {
        Command::Rnd(a) => vec![a],
        Command::Batch(b) => b.cmds.into_iter().flat_map(args_of).collect(),
        _ => Vec::new(),
    }
}

// ---- 1. what it means ----

#[test]
fn roll_draws_once_and_stays() {
    let (cp, mut c) = rig(&[
        "voice v from \"dc\" on 100f",
        "v gain=roll(0.2, 0.8)",
        "v { seq s 1 2 3 4 }",
        "start v",
    ]);
    let gain = param(&cp, "v", VoiceParam::Gain);
    assert!((0.2..=0.8).contains(&gain), "{gain}");
    assert!((made(&cp, "gain=", "roll(0.2, 0.8)") - gain).abs() < 1e-5);
    assert_eq!(engine_rnds(&c), 0);
    assert!(cp.engine_state.rnds.is_empty());
    // the engine plays the same value, note after note
    let out = render(&mut c, 1, 1_200);
    assert!(out.iter().all(|x| (x - 0.5 * gain).abs() < 1e-5));
}

#[test]
fn roll_with_a_step_counts_from_the_lower_end() {
    let mut cp = empty();
    let mut seen = BTreeSet::new();
    let mut down = BTreeSet::new();
    for _ in 0..200 {
        said(&mut cp, "let x = roll(8, 32, 8)");
        seen.insert(made(&cp, "let x = ", "roll(8, 32, 8)") as i32);
        // either way round; 10 is not on the grid from 1
        said(&mut cp, "let x = roll(10, 1, 3)");
        down.insert(made(&cp, "let x = ", "roll(10, 1, 3)") as i32);
    }
    assert_eq!(seen, BTreeSet::from([8, 16, 24, 32]));
    assert_eq!(down, BTreeSet::from([1, 4, 7, 10]));
}

#[test]
fn both_ends_either_way_round_without_a_step() {
    let mut cp = session();
    let (mut lo, mut hi) = (false, false);
    for _ in 0..200 {
        said(&mut cp, "lead pan=roll(0.5, -0.5)");
        let pan = param(&cp, "lead", VoiceParam::Pan);
        assert!((-0.5..=0.5).contains(&pan), "{pan}");
        lo |= pan < -0.4;
        hi |= pan > 0.4;
    }
    assert!(lo && hi);
}

#[test]
fn pick_takes_every_value_of_the_list_and_no_other() {
    let mut cp = empty();
    let mut seen = BTreeSet::new();
    for _ in 0..300 {
        said(&mut cp, "let x = pick(2, 3, 5, 7)");
        seen.insert(made(&cp, "let x = ", "pick(2, 3, 5, 7)") as i32);
    }
    assert_eq!(seen, BTreeSet::from([2, 3, 5, 7]));
    let sixteen = "pick(1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16)";
    said(&mut cp, &format!("let y = {sixteen}"));
    let y = made(&cp, "let y = ", sixteen);
    assert!((1.0..=16.0).contains(&y) && y.fract() == 0.0, "{y}");
}

// the average over many draws of `param` set by `line`
fn average(line: &str, p: VoiceParam) -> f32 {
    let mut cp = session();
    let mut sum = 0.0;
    for _ in 0..400 {
        said(&mut cp, line);
        sum += param(&cp, "lead", p);
    }
    sum / 400.0
}

#[test]
fn db_without_a_step_is_uniform_in_linear_gain() {
    // linear: 0.505; uniform in db would be 0.215
    let got = average("lead gain=roll(-40db, 0db)", VoiceParam::Gain);
    assert!((0.44..0.57).contains(&got), "{got}");
}

#[test]
fn pitch_without_a_step_is_uniform_in_semitones() {
    // uniform in the ratio would average about +2.4 semitones
    let got = average("lead pitch=roll(0.5, 2)", VoiceParam::Pitch);
    assert!(got.abs() < 1.2, "{got}");
    let got = average("lead pitch=roll(-1200c, 12st)", VoiceParam::Pitch);
    assert!(got.abs() < 1.2, "{got}");
}

#[test]
fn every_note_lowers_to_the_random_process() {
    let mut cp = session();
    let one = |cp: &mut CmdProcessor, line| {
        let mut a = args_of(lok(cp, line));
        assert_eq!(a.len(), 1, "{line}");
        a.remove(0)
    };
    let a = one(&mut cp, "lead gain=(roll(0.2, 0.4) every note)");
    assert_eq!((a.every, a.glide), (None, 0));
    assert!(matches!(*a.draw, Draw::Range { step: None, .. }));
    let a = one(&mut cp, "lead pan=(pick(-0.5, 0.5) every note)");
    assert_eq!((a.every, a.glide), (None, 0));
    assert!(matches!(*a.draw, Draw::Pick { n: 2, .. }));
    // over 1b on a 100-frame tick
    let a = one(&mut cp, "lead pitch=(roll(-2st, 2st) every note over 1b)");
    assert_eq!((a.every, a.glide), (None, 100));
    let a = one(
        &mut cp,
        "lead start=(roll(0, 0.2) every 4b by main over 1b out)",
    );
    assert_eq!((a.every, a.glide), (Some(4.0), 100));
    assert_eq!(
        a.tempo,
        TempoUse::Shared(cp.engine_state.main_id().unwrap())
    );
}

#[test]
fn every_note_rerolls_on_each_note_only() {
    let (cp, mut c) = rig(&[
        "voice v from \"dc\" on 100f",
        "v gain=(pick(0.2, 0.4, 0.6, 0.8) every note)",
        "v { seq s 1 2 3 4 }",
        "start v",
    ]);
    assert_eq!(engine_rnds(&c), 1);
    let at = changes(&render(&mut c, 1, 1_200));
    assert!(at.len() >= 3, "it never re-rolled: {at:?}");
    assert!(at.iter().all(|f| f % 100 == 0), "{at:?}");
    assert!(state(&cp).contains("gain=(pick(0.2, 0.4, 0.6, 0.8) every note)"));
}

#[test]
fn every_note_on_env_and_lfo_settings() {
    let mut cp = session();
    said(&mut cp, "lead.amp decay=(roll(10ms, 50ms) every note)");
    said(&mut cp, "lead.amp sustain=(pick(0.3, 0.6) every note)");
    said(&mut cp, "lead.vib depth=(roll(0.1, 0.3) every note)");
    said(&mut cp, "lead.vib freq=(pick(1b, 2b) every note)");
    said(&mut cp, "lead.vib offset=(roll(-0.2, 0.2) every note)");
    let text = state(&cp);
    for want in [
        "decay=(roll(10ms, 50ms) every note)",
        "sustain=(pick(0.3, 0.6) every note)",
        "depth=(roll(0.1, 0.3) every note)",
        "freq=(pick(1b, 2b) every note)",
        "offset=(roll(-0.2, 0.2) every note)",
    ] {
        assert!(text.contains(want), "{want}:\n{text}");
    }
    // they are not parameters' processes
    assert!(cp.engine_state.rnds.is_empty());
    loads_back(&cp);
}

#[test]
fn bare_parentheses_are_the_plain_roll() {
    let mut cp = session();
    said(&mut cp, "lead gain=(roll(0.1, 0.3))");
    assert!(cp.engine_state.rnds.is_empty());
    let g = made(&cp, "gain=", "roll(0.1, 0.3)");
    assert!((0.1..=0.3).contains(&g), "{g}");
}

#[test]
fn over_after_a_plain_roll_or_pick_glides_to_one_value() {
    for (line, recipe) in [
        ("v gain=roll(0.2, 0.4) over 2b", "roll(0.2, 0.4)"),
        ("v gain=pick(0.25, 0.3) over 2b", "pick(0.25, 0.3)"),
    ] {
        let (mut cp, mut c) = rig(&["voice v from \"dc\" on 100f", "start v"]);
        render(&mut c, 1, 10);
        run(&mut cp, &mut c, line);
        assert_eq!(engine_rnds(&c), 0, "{line}");
        let g = param(&cp, "v", VoiceParam::Gain);
        assert!((made(&cp, "gain=", recipe) - g).abs() < 1e-5);
        let out = render(&mut c, 1, 600);
        assert!(changes(&out).len() > 100, "{line}: it jumped");
        assert!((out[599] - 0.5 * g).abs() < 1e-5, "{line}: {}", out[599]);
    }
}

#[test]
fn over_after_every_note_moves_the_range() {
    let mut cp = session();
    said(&mut cp, "lead pan=(roll(-0.5, 0.5) every note) over 60s");
    assert_eq!(cp.engine_state.rnds.len(), 1);
    said(&mut cp, "lead pan=(roll(0, 1) every note) over 60s");
    assert_eq!(cp.engine_state.rnds.len(), 1);
    said(
        &mut cp,
        "lead.amp decay=(roll(10ms, 50ms) every note) over 60s",
    );
    let text = state(&cp);
    assert!(text.contains("pan=(roll(0, 1) every note)"), "{text}");
    assert!(
        text.contains("decay=(roll(10ms, 50ms) every note)"),
        "{text}"
    );
    always(
        &mut cp,
        "lead pan=(pick(0, 1) every note) over 60s",
        Code::WrongType,
    );
}

#[test]
fn a_glide_time_can_be_rolled() {
    let mut ends = BTreeSet::new();
    for seed in 0..24 {
        let (mut cp, mut c) = rig(&["voice v from \"dc\" on 100f", "start v"]);
        render(&mut c, 1, 10);
        set_session_seed(seed);
        run(&mut cp, &mut c, "v gain=0 over roll(2b, 6b, 2b)");
        let out = render(&mut c, 1, 800);
        let end = out.iter().position(|x| x.abs() < 1e-6).expect("no end");
        // 200, 400 or 600 frames
        let near = (end + 100) / 200;
        assert!(
            (1..=3).contains(&near) && end.abs_diff(near * 200) <= 3,
            "{end}"
        );
        ends.insert(near);
        // the value itself was written plainly
        plain(&cp, "gain=", "0");
    }
    assert_eq!(ends, BTreeSet::from([1, 2, 3]));
}

// ---- 2. where roll and pick go ----

#[test]
fn words_are_picked() {
    let mut cp = session();
    said(&mut cp, "w.s1 shape=pick(saw, tri)");
    said(&mut cp, "lead.lo type=pick(lp, hp)");
    said(&mut cp, "lead loop=pick(forward, pingpong)");
    said(&mut cp, "lead { lfo x to=pick(pan, gain) depth=0.1 }");
    let text = state(&cp);
    for (key, recipe, allowed) in [
        ("shape=", "pick(saw, tri)", ["saw", "tri"]),
        ("type=", "pick(lp, hp)", ["lp", "hp"]),
        ("loop=", "pick(forward, pingpong)", ["forward", "pingpong"]),
        ("lfo x to=", "pick(pan, gain)", ["pan", "gain"]),
    ] {
        let (value, got) = shown(&text, key);
        assert_eq!(got.as_deref(), Some(recipe), "{key}\n{text}");
        // the default type, lp, is printed too
        assert!(allowed.contains(&value.as_str()), "{key}{value}");
    }
    loads_back(&cp);
}

#[test]
fn tuning_lists_and_roots_are_picked() {
    let mut cp = empty();
    said(
        &mut cp,
        "tuning k cents=pick(\"0 200\", \"0 300\") root=pick(0st, 3st)",
    );
    let text = loads_back(&cp);
    let (cents, recipe) = shown(&text, "cents=");
    assert_eq!(recipe.as_deref(), Some("pick(\"0 200\", \"0 300\")"));
    assert!(cents.starts_with('"'), "{cents}");
    assert_eq!(shown(&text, "root=").1.as_deref(), Some("pick(0st, 3st)"));
}

#[test]
fn seq_settings_take_a_roll() {
    let mut cp = session();
    said(&mut cp, "lead { seq s 1 3 chance=roll(20, 60) }");
    let c = made(&cp, "chance=", "roll(20, 60)");
    assert!((20.0..=60.0).contains(&c), "{c}");
    let es = &cp.engine_state;
    let steps = &es.procs[&es.voices[&vid(&cp, "lead")].procs["s"]].seq.steps;
    assert!(steps.iter().all(|s| (s.chance - c).abs() < 1e-3));
    loads_back(&cp);
}

#[test]
fn a_clock_rate_is_rolled() {
    let mut cp = empty();
    said(&mut cp, "clock c roll(80b, 130b)");
    let rate = made(&cp, "clock c ", "roll(80b, 130b)");
    assert!((80.0..=130.0).contains(&rate), "{rate}");
    let c = cp.engine_state.context_id("c").unwrap();
    assert!((cp.engine_state.tempos[&c].interval - rate).abs() < 1e-3);
    // main can glide to one
    said(&mut cp, "clock main roll(80b, 130b) over 8b");
    let rate = made(&cp, "clock main ", "roll(80b, 130b)");
    assert!((80.0..=130.0).contains(&rate), "{rate}");
    loads_back(&cp);
}

#[test]
fn a_private_clock_rate_is_rolled() {
    let mut cp = session();
    said(&mut cp, "lead on roll(80b, 130b)");
    let rate = made(&cp, " on ", "roll(80b, 130b)");
    assert!((80.0..=130.0).contains(&rate), "{rate}");
    loads_back(&cp);
}

#[test]
fn a_cycle_length_is_rolled() {
    let mut cp = empty();
    said(&mut cp, "voice v from \"kick\" in roll(8, 32, 8)");
    let n = made(&cp, " in ", "roll(8, 32, 8)");
    assert!([8.0, 16.0, 24.0, 32.0].contains(&n), "{n}");
    assert_eq!(cp.engine_state.voices[&vid(&cp, "v")].period, n as u32);
    loads_back(&cp);
    // not sure to be whole, or not sure to be at least 1
    for line in [
        "v in roll(8, 32)",
        "v in roll(8, 9, 0.5)",
        "v in pick(4, 2.5)",
        "v in roll(0, 8, 8)",
    ] {
        let before = state(&cp);
        for _ in 0..30 {
            assert!(cp.parse(line).is_err(), "{line} was taken");
            assert_eq!(state(&cp), before, "{line}");
        }
    }
}

#[test]
fn one_draw_for_a_whole_range_of_steps() {
    let mut cp = session();
    said(&mut cp, "lead { seq h 1..2%pick(47, 47) }");
    let text = state(&cp);
    assert!(
        text.contains("seq h 1%47 2%47 = 1..2%pick(47, 47)"),
        "{text}"
    );
    said(&mut cp, "lead { seq g 1..4%roll(20, 60) }");
    let es = &cp.engine_state;
    let steps = &es.procs[&es.voices[&vid(&cp, "lead")].procs["g"]].seq.steps;
    assert_eq!(steps.len(), 4);
    let chance = steps[0].chance;
    assert!((20.0..=60.0).contains(&chance), "{chance}");
    assert!(steps.iter().all(|s| s.chance == chance));
    assert!(state(&cp).contains("= 1..4%roll(20, 60)"), "{}", state(&cp));
    loads_back(&cp);
}

#[test]
fn step_numbers_range_ends_and_jitter_are_rolled() {
    let mut cp = session();
    said(&mut cp, "lead { seq a 1 roll(2, 4, 1) }");
    said(&mut cp, "lead { seq b 1..roll(2, 4, 1) }");
    said(&mut cp, "lead { seq c 1 3~roll(0.01, 0.05) }");
    let es = &cp.engine_state;
    let lead = &es.voices[&vid(&cp, "lead")];
    let steps = |n: &str| &es.procs[&lead.procs[n]].seq.steps;
    let at = steps("a")[1].at;
    assert!([1.0, 2.0, 3.0].contains(&at), "{at}");
    assert!((2..=4).contains(&steps("b").len()));
    let jitter = steps("c")[1].early;
    assert!((0.01..=0.05).contains(&jitter), "{jitter}");
    let text = loads_back(&cp);
    for want in [
        "= 1 roll(2, 4, 1)",
        "= 1..roll(2, 4, 1)",
        "= 1 3~roll(0.01, 0.05)",
    ] {
        assert!(text.contains(want), "{want}:\n{text}");
    }
}

#[test]
fn melo_notes_are_rolled() {
    let mut cp = session();
    said(
        &mut cp,
        "lead { seq s 1 2 | melo lead 0 roll(1, 7, 1) pick(7, 12) }",
    );
    let text = loads_back(&cp);
    let line = &text[text.find("melo lead ").expect("no melo") + 10..];
    let (notes, recipe) = line.split_once(" = ").expect("no recipe");
    let notes: Vec<f32> = notes.split_whitespace().map(number).collect();
    assert_eq!(notes.len(), 3, "{text}");
    assert_eq!(notes[0], 0.0);
    assert!((1.0..=7.0).contains(&notes[1]) && notes[1].fract() == 0.0);
    assert!([7.0, 12.0].contains(&notes[2]));
    assert!(recipe.starts_with("0 roll(1, 7, 1) pick(7, 12)"), "{text}");
}

#[test]
fn variables_hold_words_pitches_texts_and_durations() {
    let mut cp = session();
    said(&mut cp, "let s = saw");
    said(&mut cp, "let r = 3st");
    said(&mut cp, "let t = \"0 200 400\"");
    said(&mut cp, "w.s1 shape=$s");
    said(&mut cp, "tuning k cents=$t root=$r");
    said(&mut cp, "lead pitch=$r");
    assert_eq!(param(&cp, "lead", VoiceParam::Pitch), 3.0);
    let text = state(&cp);
    // plain variables: no recipe, no let line
    assert!(!text.contains("let ") && !text.contains('$'), "{text}");
    assert!(text.contains("shape=saw"), "{text}");
    assert!(text.contains("root="), "{text}");
}

#[test]
fn a_variable_of_the_wrong_kind_is_e402() {
    let mut cp = session();
    said(&mut cp, "let s = saw");
    said(&mut cp, "let t = \"0 200\"");
    said(&mut cp, "let r = 3st");
    for line in [
        "lead gain=($s * 2)",
        "lead gain=$s",
        "lead gain=$t",
        "lead pan=($r + 1)",
        "let y = ($s * 2)",
    ] {
        always(&mut cp, line, Code::WrongType);
    }
    // a picked word is just as much a word
    said(&mut cp, "let p = pick(saw, tri)");
    always(&mut cp, "lead gain=$p", Code::WrongType);
}

#[test]
fn rolled_words_pitches_texts_and_durations_are_remembered() {
    let mut cp = session();
    said(&mut cp, "let s = pick(saw, saw)");
    said(&mut cp, "let r = pick(0st, 3st)");
    said(&mut cp, "let t = pick(\"0 200\", \"0 200\")");
    said(&mut cp, "let d = roll(180s, 720s)");
    said(&mut cp, "w.s1 shape=$s");
    said(&mut cp, "tuning k cents=$t root=$r");
    let text = loads_back(&cp);
    assert!(text.contains("let s = saw = pick(saw, saw)"), "{text}");
    assert!(text.contains("shape=saw = $s"), "{text}");
    assert_eq!(
        shown(&text, "let r = ").1.as_deref(),
        Some("pick(0st, 3st)")
    );
    assert_eq!(
        shown(&text, "let t = ").1.as_deref(),
        Some("pick(\"0 200\", \"0 200\")")
    );
    assert_eq!(
        shown(&text, "let d = ").1.as_deref(),
        Some("roll(180s, 720s)")
    );
    assert_eq!(shown(&text, "cents=").1.as_deref(), Some("$t"));
    assert_eq!(shown(&text, "root=").1.as_deref(), Some("$r"));
}

#[test]
fn several_names_each_draw_and_so_does_each_roll_of_a_line() {
    let mut cp = session();
    said(&mut cp, "lead w gain=roll(0.1, 0.3)");
    let (a, b) = (
        param(&cp, "lead", VoiceParam::Gain),
        param(&cp, "w", VoiceParam::Gain),
    );
    assert!(a != b, "{a} {b}");
    assert_eq!(state(&cp).matches("= roll(0.1, 0.3)").count(), 2);
    said(&mut cp, "lead gain=roll(0.4, 0.9) pan=roll(0.4, 0.9)");
    assert!(param(&cp, "lead", VoiceParam::Gain) != param(&cp, "lead", VoiceParam::Pan));
    // and a block's
    said(
        &mut cp,
        "lead.lo cutoff=roll(100, 9000) q=roll(1, 8, 1) over 1b",
    );
    loads_back(&cp);
}

#[test]
fn draws_repeat_with_the_seed() {
    let build = |seed| {
        let mut cp = session();
        set_session_seed(seed);
        said(&mut cp, "let x = roll(0, 1000000)");
        said(
            &mut cp,
            "lead gain=roll(0.1, 0.9) pan=pick(-1, -0.5, 0, 0.5, 1)",
        );
        said(&mut cp, "clock c roll(80b, 130b)");
        state(&cp)
    };
    assert_eq!(build(3), build(3));
    assert_ne!(build(3), build(4));
}

// ---- 3. errors ----

#[test]
fn a_bad_end_or_value_is_an_error_every_time() {
    let mut cp = session();
    for line in [
        "lead gain=roll(0.1, 50)",
        "lead gain=roll(50, 0.1)",
        "lead gain=pick(0.5, 0.5, 0.5, 50)",
        "lead gain=(roll(0.1, 50) every note)",
        "lead pan=pick(0, 3)",
        "clock c roll(80b, 0b)",
    ] {
        always(&mut cp, line, Code::OutOfRange);
    }
    always(
        &mut cp,
        "lead { seq h roll(1, 40) in 8 }",
        Code::StepOutsideCycle,
    );
    always(
        &mut cp,
        "lead { seq h 1..2%roll(20, 160) }",
        Code::OutOfRange,
    );
}

#[test]
fn a_bad_word_is_the_same_error_as_written_plainly() {
    let mut cp = session();
    for (picked, plain) in [
        ("w.s1 shape=pick(saw, blob)", "w.s1 shape=blob"),
        ("lead.lo type=pick(lp, nope)", "lead.lo type=nope"),
        ("lead.vib to=pick(pan, nothing)", "lead.vib to=nothing"),
        (
            "tuning k cents=pick(\"0 200\", \"x\")",
            "tuning k cents=\"x\"",
        ),
    ] {
        let code = first_error(&mut cp, plain).code;
        always(&mut cp, picked, code);
    }
}

#[test]
fn rand_is_gone() {
    let mut cp = session();
    for line in [
        "lead gain=rand(0.1, 0.3)",
        "lead gain=(rand(0.1, 0.3) every 4b)",
        "lead.amp decay=rand(10ms, 50ms)",
        "let x = rand(1, 4)",
        "clock c rand(80b, 130b)",
        "lead { seq h 1 rand(2, 4, 1) }",
    ] {
        let e = always(&mut cp, line, Code::Unexpected);
        let text = words(&e);
        assert!(
            text.contains("roll(") && text.contains("every note"),
            "{line}: {text}"
        );
    }
}

#[test]
fn over_and_by_inside_need_every() {
    let mut cp = session();
    for line in [
        "lead pan=(roll(-1, 1) over 1b)",
        "lead pan=(pick(-1, 1) over 1b)",
    ] {
        let e = always(&mut cp, line, Code::WrongType);
        assert!(words(&e).contains("every note"), "{}", words(&e));
    }
    always(
        &mut cp,
        "lead pan=(roll(-1, 1) every note by main)",
        Code::WrongType,
    );
}

#[test]
fn every_where_one_draw_makes_sense_is_e208() {
    let mut cp = session();
    for line in [
        "clock c (roll(80b, 130b) every note)",
        "lead in (roll(8, 32, 8) every note)",
        "lead { seq h 1 (roll(2, 4, 1) every note) }",
        "lead { seq h 1 2 | melo lead (roll(1, 7, 1) every note) }",
        "lead { seq h 1 2 chance=(roll(20, 60) every note) }",
        "lead { seq h 1 2 chance=(roll(20, 60) every 4b) }",
        "w.s1 shape=(pick(saw, tri) every note)",
        "tuning k edo=12 root=(pick(0st, 3st) every note)",
    ] {
        let e = always(&mut cp, line, Code::RandomNotHere);
        assert!(words(&e).contains("every"), "{line}: {}", words(&e));
    }
    // and a time on an env or lfo setting, as before
    for line in [
        "lead.amp decay=(roll(10ms, 50ms) every 4b)",
        "lead.vib depth=(roll(0.1, 0.3) every 4b)",
    ] {
        always(&mut cp, line, Code::RandomNotHere);
    }
}

#[test]
fn roll_in_an_expression_is_e208() {
    let mut cp = session();
    for line in [
        "lead gain=(roll(1, 4) * 2)",
        "lead gain=(2 * roll(1, 4))",
        "let y = (pick(1, 4) + 1)",
    ] {
        let e = always(&mut cp, line, Code::RandomNotHere);
        let text = words(&e);
        assert!(text.contains("let ") && text.contains('$'), "{text}");
    }
}

#[test]
fn nested_and_after_every_wait_at_after_is_e208() {
    let mut cp = session();
    for line in [
        "lead gain=roll(roll(0.1, 0.2), 0.5)",
        "lead gain=roll(0.1, 0.5, pick(0.1, 0.2))",
        "lead gain=pick(roll(0.1, 0.2), 0.5)",
        "lead pan=(roll(0, 1) every roll(1b, 4b))",
        "wait roll(1, 4) then lead pan=0.5",
        "lead pan=0.5 at roll(1, 4)",
        "lead pan=0.5 after pick(1, 4)",
    ] {
        always(&mut cp, line, Code::RandomNotHere);
    }
}

#[test]
fn words_texts_and_mixed_units_in_roll_are_e402() {
    let mut cp = session();
    for line in [
        "w.s1 shape=roll(saw, tri)",
        "let s = roll(saw, tri)",
        "let t = roll(\"0 200\", \"0 300\")",
        "lead gain=0 over roll(1b, 2s)",
        "lead gain=0 over roll(1b, 200ms)",
        "let d = roll(1b, 2s)",
        "lead.vib freq=roll(1hz, 2b)",
    ] {
        always(&mut cp, line, Code::WrongType);
    }
    // pick may mix them, and so may a roll on every note of an env
    said(&mut cp, "lead.amp decay=(roll(1b, 200ms) every note)");
    said(&mut cp, "lead gain=0 over pick(1b, 2s)");
    said(&mut cp, "let d = pick(1b, 2s)");
}

#[test]
fn wrong_counts_and_steps() {
    let mut cp = session();
    let seventeen = "lead gain=pick(1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1)";
    for line in [
        "lead gain=roll(1)",
        "lead gain=roll(0, 1, 0.5, 1)",
        "lead gain=pick(1)",
        seventeen,
    ] {
        always(&mut cp, line, Code::WrongType);
    }
    always(&mut cp, "lead gain=roll(0, 1, 0)", Code::OutOfRange);
    always(&mut cp, "lead gain=roll(0, 1, -0.5)", Code::OutOfRange);
}

#[test]
fn melo_keeps_its_rand_setting() {
    let mut cp = session();
    said(
        &mut cp,
        "lead { seq s 1 2 | melo lead 60 63 order=random rand=0.2 }",
    );
    let text = state(&cp);
    assert!(
        text.contains("melo lead 60 63 order=random rand=0.2"),
        "{text}"
    );
}

// ---- 4. typed again ----

#[test]
fn typed_again_draws_again_and_only_that_line() {
    let mut cp = session();
    said(&mut cp, "lead pan=roll(-1, 1)");
    said(&mut cp, "lead gain=roll(0.1, 0.9)");
    let pan = made(&cp, "pan=", "roll(-1, 1)");
    let first = made(&cp, "gain=", "roll(0.1, 0.9)");
    said(&mut cp, "lead gain=roll(0.1, 0.9)");
    assert_ne!(made(&cp, "gain=", "roll(0.1, 0.9)"), first);
    assert_eq!(made(&cp, "pan=", "roll(-1, 1)"), pan);
}

#[test]
fn the_same_value_again_is_no_w101() {
    let mut cp = session();
    for line in [
        "lead gain=pick(0.5, 0.5)",
        "w.s1 shape=pick(saw, saw)",
        "clock c pick(90b, 90b)",
        "let x = pick(2, 2)",
    ] {
        said(&mut cp, line);
        let out = said(&mut cp, line);
        assert!(!out.contains("W101"), "{line}: {out}");
    }
}

#[test]
fn an_expression_or_every_typed_again_draws_nothing() {
    let mut cp = session();
    said(&mut cp, "let x = roll(1, 4)");
    said(&mut cp, "lead.lo cutoff=($x * 500)");
    said(&mut cp, "lead pan=(roll(-1, 1) every note)");
    for line in [
        "lead.lo cutoff=($x * 500)",
        "lead pan=(roll(-1, 1) every note)",
    ] {
        let before = state(&cp);
        let out = said(&mut cp, line);
        assert!(out.contains("W101"), "{line}: {out}");
        assert_eq!(state(&cp), before);
    }
    assert_eq!(cp.engine_state.rnds.len(), 1);
}

#[test]
fn let_again_leaves_what_was_set_from_it() {
    let mut cp = session();
    said(&mut cp, "let x = pick(2, 2)");
    said(&mut cp, "lead.lo cutoff=($x * 500)");
    said(&mut cp, "let x = pick(3, 3)");
    assert_eq!(made(&cp, "cutoff=", "($x * 500)"), 1000.0);
    assert_eq!(made(&cp, "let x = ", "pick(3, 3)"), 3.0);
    said(&mut cp, "lead.lo q=$x");
    assert_eq!(made(&cp, "q=", "$x"), 3.0);
    loads_back(&cp);
    // a plain one: the setting still remembers, so x is still printed
    said(&mut cp, "let x = 7");
    assert_eq!(made(&cp, "cutoff=", "($x * 500)"), 1000.0);
    plain(&cp, "let x = ", "7");
    loads_back(&cp);
}

#[test]
fn a_plain_roll_ends_every() {
    let (mut cp, mut c) = rig(&[
        "voice v from \"dc\" on 100f",
        "v gain=(roll(0.1, 0.9) every note)",
        "start v",
    ]);
    render(&mut c, 1, 50);
    run(&mut cp, &mut c, "v gain=roll(0.1, 0.3)");
    render(&mut c, 1, 50);
    assert!(cp.engine_state.rnds.is_empty());
    assert_eq!(engine_rnds(&c), 0);
    let g = made(&cp, "gain=", "roll(0.1, 0.3)");
    assert!((render(&mut c, 1, 10)[9] - 0.5 * g).abs() < 1e-5);
    // and `every` over a remembered value forgets it
    run(&mut cp, &mut c, "v gain=(roll(0.1, 0.9) every note)");
    plain(&cp, "gain=", "(roll(0.1, 0.9) every note)");
}

#[test]
fn a_waiting_plain_roll_cannot_end_every() {
    let (mut cp, mut c) = rig(&[
        "clock c 1000f",
        "start c",
        "voice v from \"dc\" on c",
        "v gain=(roll(0.1, 0.9) every note)",
    ]);
    for line in [
        "v gain=roll(0.1, 0.3) after 2 by c",
        "wait 2 by c then v gain=pick(0.1, 0.3)",
    ] {
        always(&mut cp, line, Code::CannotWait);
    }
    run(&mut cp, &mut c, "v gain=roll(0.1, 0.3)");
}

#[test]
fn waiting_lines_draw_when_read_and_show_once_run() {
    let lines = [
        "clock c 1000f",
        "start c",
        "voice a from \"dc\" on c",
        "voice b from \"dc2\" on c",
    ];
    // what the second draw of the seed is when nothing waits
    let (mut now, mut c) = rig(&lines);
    set_session_seed(5);
    run(&mut now, &mut c, "a gain=roll(0.1, 0.9)");
    run(&mut now, &mut c, "b gain=roll(0.1, 0.9)");
    for waiting in [
        "wait 2 by c then a gain=roll(0.1, 0.9)",
        "a gain=roll(0.1, 0.9) after 2 by c",
        "a gain=roll(0.1, 0.9) at 2 by c",
    ] {
        let (mut cp, mut c) = rig(&lines);
        let mut events = rx(&mut c);
        render(&mut c, 1, 10);
        set_session_seed(5);
        run(&mut cp, &mut c, waiting);
        run(&mut cp, &mut c, "b gain=roll(0.1, 0.9)");
        assert_eq!(state(&cp).matches("= roll(").count(), 1, "{waiting}");
        play(&mut cp, &mut c, &mut events, 4_000);
        for v in ["a", "b"] {
            assert_eq!(
                param(&cp, v, VoiceParam::Gain),
                param(&now, v, VoiceParam::Gain),
                "{waiting}: {v}"
            );
        }
        assert_eq!(state(&cp).matches("= roll(0.1, 0.9)").count(), 2);
    }
}

#[test]
fn a_waiting_line_with_a_bad_end_is_refused_when_read() {
    let mut cp = session();
    always(
        &mut cp,
        "wait 2 then lead gain=roll(0.1, 50)",
        Code::OutOfRange,
    );
    always(
        &mut cp,
        "lead gain=roll(0.1, 50) after 2 by main",
        Code::OutOfRange,
    );
}

// ---- 5. values that remember ----

#[test]
fn state_prints_value_and_recipe_on_every_kind_of_line() {
    let mut cp = empty();
    said(&mut cp, "let x = pick(2, 2)");
    said(&mut cp, "clock c pick(93b, 93b)");
    said(&mut cp, "voice lead from \"kick\" gain=pick(0.25, 0.25)");
    said(&mut cp, "lead { filter lo cutoff=($x * 500) }");
    let text = state(&cp);
    for want in [
        "let x = 2 = pick(2, 2)",
        "clock c 93b = pick(93b, 93b)",
        "gain=0.25 = pick(0.25, 0.25)",
        "cutoff=1000 = ($x * 500)",
    ] {
        assert!(text.contains(want), "{want}:\n{text}");
    }
    loads_back(&cp);
}

#[test]
fn defaults_with_a_recipe_are_printed() {
    let mut cp = session();
    said(&mut cp, "clock main pick(120b, 120b)");
    said(&mut cp, "lead in pick(4, 4)");
    said(
        &mut cp,
        "lead gain=pick(1, 1) pan=pick(0, 0) loop=pick(off, off)",
    );
    said(&mut cp, "w.s1 shape=pick(sine, sine) gain=pick(1, 1)");
    said(&mut cp, "lead.amp sustain=pick(1, 1)");
    said(&mut cp, "lead.vib shape=pick(sine, sine) offset=pick(0, 0)");
    said(&mut cp, "group g gain=pick(1, 1)");
    let text = loads_back(&cp);
    for want in [
        "clock main 120b = pick(120b, 120b)",
        "in 4 = pick(4, 4)",
        "gain=1 = pick(1, 1)",
        "pan=0 = pick(0, 0)",
        "loop=off = pick(off, off)",
        "shape=sine = pick(sine, sine)",
        "sustain=1 = pick(1, 1)",
        "offset=0 = pick(0, 0)",
    ] {
        assert!(text.contains(want), "{want}:\n{text}");
    }
    assert!(text.contains("group g gain=1 = pick(1, 1)"), "{text}");
}

#[test]
fn recipes_are_printed_in_canonical_form() {
    let mut cp = session();
    said(&mut cp, "let x = pick( 20,20 )");
    said(&mut cp, "lead pan=roll( -0.5,0.5 )");
    assert!(state(&cp).contains("= roll(-0.5, 0.5)"), "{}", state(&cp));
    for (written, printed) in [
        ("($x*500)", "($x * 500)"),
        ("((($x*500)+1))", "($x * 500 + 1)"),
        ("(($x+1)*(2))", "(($x + 1) * 2)"),
        ("(($x*30)/($x-1))", "($x * 30 / ($x - 1))"),
    ] {
        said(&mut cp, &format!("lead.lo cutoff={written}"));
        assert_eq!(
            shown(&state(&cp), "cutoff=").1.as_deref(),
            Some(printed),
            "{written}"
        );
    }
    said(&mut cp, "lead.lo q=roll(($x/20),($x/10))");
    assert_eq!(
        shown(&state(&cp), " q=").1.as_deref(),
        Some("roll(($x / 20), ($x / 10))")
    );
    loads_back(&cp);
}

#[test]
fn variables_made_from_rolled_ones_are_rolled_and_printed_first() {
    let mut cp = session();
    said(&mut cp, "let p = 3");
    said(&mut cp, "let unused = 9");
    said(&mut cp, "let x = pick(2, 2)");
    said(&mut cp, "let y = ($x * $p)");
    said(&mut cp, "let z = $y");
    said(&mut cp, "lead gain=($z / 12)");
    assert_eq!(made(&cp, "gain=", "($z / 12)"), 0.5);
    assert_eq!(made(&cp, "let y = ", "($x * $p)"), 6.0);
    assert_eq!(made(&cp, "let z = ", "$y"), 6.0);
    let text = loads_back(&cp);
    let at = |what: &str| text.find(what).unwrap_or_else(|| panic!("{what}:\n{text}"));
    assert!(at("let p = 3") < at("let y = "), "{text}");
    assert!(at("let x = ") < at("let y = "), "{text}");
    assert!(at("let y = ") < at("let z = "), "{text}");
    assert!(at("let z = ") < at("gain="), "{text}");
    assert!(!text.contains("unused"), "{text}");
}

#[test]
fn a_rolled_variable_nothing_uses_is_printed() {
    let mut cp = empty();
    said(&mut cp, "let x = pick(2, 2)");
    assert!(
        state(&cp).contains("let x = 2 = pick(2, 2)"),
        "{}",
        state(&cp)
    );
    loads_back(&cp);
}

#[test]
fn plain_variables_leave_no_trace() {
    let mut cp = session();
    said(&mut cp, "let g = 0.5");
    said(&mut cp, "lead gain=$g");
    said(&mut cp, "lead.lo cutoff=($g * 1000)");
    plain(&cp, "gain=", "0.5");
    plain(&cp, "cutoff=", "500");
    assert!(!state(&cp).contains("let "), "{}", state(&cp));
}

#[test]
fn every_with_a_rolled_variable_shows_both() {
    let mut cp = session();
    said(&mut cp, "let lo = pick(213, 213)");
    said(&mut cp, "lead.lo cutoff=(roll($lo, 800) every note)");
    let text = loads_back(&cp);
    assert!(
        text.contains("cutoff=(roll(213, 800) every note) = (roll($lo, 800) every note)"),
        "{text}"
    );
    assert!(text.contains("let lo = 213 = pick(213, 213)"), "{text}");
}

#[test]
fn a_whole_session_loads_back_without_drawing() {
    let mut cp = session();
    for line in [
        "let x = roll(1, 4)",
        "let s = pick(saw, tri)",
        "clock c roll(80b, 130b)",
        "tuning k edo=pick(12, 19) root=pick(0st, 3st)",
        "voice m from \"snare\" on roll(80b, 130b) gain=roll(-12db, 0db) tuning=k",
        "voice n from \"hat\" on c in roll(8, 32, 8) pitch=roll(-5st, 5st)",
        "group g gain=roll(0.1, 0.9) { m; n }",
        "g { filter hp cutoff=roll(100, 900) }",
        "lead.lo cutoff=($x * 500)",
        "w.s1 shape=$s freq=roll(100, 400)",
        "lead { seq s 1 roll(2, 3, 1) 4%roll(20, 60) | melo lead 0 roll(1, 7, 1) }",
        "packet p { seq a 1 roll(2, 4, 1) in 4 } | trig m",
        "lead.amp decay=roll(10ms, 50ms) hold=pick(1b, 2b)",
        "lead.vib depth=roll(0.1, 0.3) freq=pick(1b, 2b)",
        "n pan=(roll(-1, 1) every 4b by main over 1b)",
    ] {
        said(&mut cp, line);
    }
    let text = loads_back(&cp);
    for recipe in [
        "roll(1, 4)",
        "roll(8, 32, 8)",
        "roll(-12db, 0db)",
        "roll(10ms, 50ms)",
        "pick(1b, 2b)",
        "roll(100, 900)",
        "pick(12, 19)",
    ] {
        assert!(text.contains(&format!("= {recipe}")), "{recipe}:\n{text}");
    }
}

#[test]
fn a_recipe_written_by_hand_is_not_evaluated() {
    let mut cp = session();
    said(&mut cp, "let x = 99 = roll(1, 4)");
    said(&mut cp, "lead gain=0.9 = roll(0.1, 0.3)");
    said(&mut cp, "lead.lo cutoff=700 = ($nope * 500)");
    assert_eq!(made(&cp, "let x = ", "roll(1, 4)"), 99.0);
    assert_eq!(param(&cp, "lead", VoiceParam::Gain), 0.9);
    assert_eq!(made(&cp, "gain=", "roll(0.1, 0.3)"), 0.9);
    assert_eq!(made(&cp, "cutoff=", "($nope * 500)"), 700.0);
}

#[test]
fn a_recipe_without_roll_pick_or_variable_is_e201() {
    let mut cp = session();
    for line in [
        "lead gain=0.5 = 0.5",
        "lead gain=0.5 = (1 + 2)",
        "let x = 2 = 3",
        "lead gain=0.5 = rand(0.1, 0.9)",
    ] {
        always(&mut cp, line, Code::Unexpected);
    }
}

#[test]
fn setting_plainly_ends_the_recipe() {
    let mut cp = session();
    said(&mut cp, "let g = 0.4");
    for (again, shows) in [
        ("lead gain=0.4", "0.4"),
        ("lead gain=0.7", "0.7"),
        ("lead gain=0.7 over 2b", "0.7"),
        ("lead gain=$g", "0.4"),
        ("lead w gain=0.6", "0.6"),
    ] {
        said(&mut cp, "lead gain=pick(0.4, 0.4)");
        said(&mut cp, again);
        plain(&cp, "gain=", shows);
    }
    // another setting leaves it
    said(&mut cp, "lead gain=pick(0.4, 0.4)");
    said(&mut cp, "lead pan=0.5");
    said(&mut cp, "lead pan=roll(-1, 1)");
    said(&mut cp, "lead.lo cutoff=900");
    assert_eq!(made(&cp, "gain=", "pick(0.4, 0.4)"), 0.4);
}

#[test]
fn setting_a_clock_cycle_steps_or_notes_plainly_ends_the_recipe() {
    let mut cp = session();
    said(&mut cp, "clock c pick(93b, 93b)");
    said(&mut cp, "clock c 93b");
    plain(&cp, "clock c ", "93b");
    said(&mut cp, "lead in pick(8, 8)");
    said(&mut cp, "lead in 8");
    plain(&cp, " in ", "8");
    said(&mut cp, "lead on pick(90b, 90b)");
    said(&mut cp, "lead on 90b");
    plain(&cp, " on ", "90b");
    said(
        &mut cp,
        "lead { seq s 1 pick(3, 3) | melo lead pick(2, 2) 5 }",
    );
    said(&mut cp, "lead.s 1 3");
    assert!(!state(&cp).contains("pick(3, 3)"), "{}", state(&cp));
    assert!(state(&cp).contains("pick(2, 2)"), "{}", state(&cp));
    said(&mut cp, "lead.s | melo lead 2 5");
    assert!(!state(&cp).contains("pick("), "{}", state(&cp));
}

#[test]
fn a_removed_object_takes_its_recipes_with_it() {
    let mut cp = session();
    for (set, remove, make) in [
        (
            "lead.lo cutoff=pick(700, 700)",
            "remove lead.lo",
            "lead { filter lo cutoff=700 }",
        ),
        ("clock c pick(70b, 70b)", "remove c", "clock c 70b"),
        (
            "lead { seq h 1..2%pick(47, 47) }",
            "remove lead.h",
            "lead { seq h 1..2%47 }",
        ),
        (
            "lead.amp decay=pick(70ms, 70ms)",
            "remove lead.amp",
            "lead { env amp decay=70ms }",
        ),
        (
            "lead.vib depth=pick(0.7, 0.7)",
            "remove lead.vib",
            "lead { lfo vib to=pan depth=0.7 }",
        ),
        (
            "group g gain=pick(0.7, 0.7)",
            "remove g",
            "group g gain=0.7",
        ),
        ("tuning k edo=pick(17, 17)", "remove k", "tuning k edo=17"),
        (
            "voice v from \"hat\" gain=pick(0.7, 0.7) { filter f cutoff=pick(70, 70) }",
            "remove v",
            "voice v from \"hat\" gain=0.7 { filter f cutoff=70 }",
        ),
    ] {
        said(&mut cp, set);
        assert!(state(&cp).contains("= "), "{set}:\n{}", state(&cp));
        said(&mut cp, remove);
        said(&mut cp, make);
        assert!(!state(&cp).contains("pick("), "{make}:\n{}", state(&cp));
    }
    // a wave, which needs another to leave behind
    said(&mut cp, "wave w.s2 gain=pick(0.7, 0.7)");
    said(&mut cp, "remove w.s2");
    said(&mut cp, "wave w.s2 gain=0.7");
    assert!(!state(&cp).contains("pick("), "{}", state(&cp));
}

#[test]
fn a_wave_frequency_and_ratio_replace_each_other() {
    let mut cp = session();
    said(&mut cp, "w.s1 freq=pick(330, 330)");
    said(&mut cp, "w.s1 ratio=2");
    assert!(!state(&cp).contains("pick("), "{}", state(&cp));
    said(&mut cp, "w.s1 ratio=pick(3, 3)");
    said(&mut cp, "w.s1 freq=440");
    assert!(!state(&cp).contains("pick("), "{}", state(&cp));
    plain(&cp, "freq=", "440");
}

#[test]
fn seq_feel_and_steps_replace_each_other() {
    let mut cp = session();
    said(&mut cp, "lead { seq s 1 3 jitter=pick(0.1, 0.1) }");
    said(&mut cp, "lead.s late=0.05");
    assert!(!state(&cp).contains("pick("), "{}", state(&cp));
    said(&mut cp, "lead.s early=pick(0.02, 0.02)");
    said(&mut cp, "lead.s jitter=0.1");
    assert!(!state(&cp).contains("pick("), "{}", state(&cp));
    said(&mut cp, "lead { seq e steps=pick(3, 3) grid=8 in 8 }");
    said(&mut cp, "lead.e 1 3");
    assert!(!state(&cp).contains("pick("), "{}", state(&cp));
    said(&mut cp, "lead { seq h 1 pick(3, 3) }");
    said(&mut cp, "lead.h steps=3");
    assert!(!state(&cp).contains("pick("), "{}", state(&cp));
}

#[test]
fn tuning_sources_replace_each_other() {
    let mut cp = empty();
    said(&mut cp, "tuning k cents=pick(\"200\", \"200\")");
    said(&mut cp, "k edo=19");
    assert!(!state(&cp).contains("pick("), "{}", state(&cp));
    said(&mut cp, "k edo=pick(12, 12)");
    said(&mut cp, "k ratios=\"3/2\"");
    assert!(!state(&cp).contains("pick("), "{}", state(&cp));
}

#[test]
fn a_failed_line_leaves_recipes_as_they_were() {
    let mut cp = session();
    said(&mut cp, "lead gain=pick(0.4, 0.4)");
    said(&mut cp, "let x = pick(2, 2)");
    let before = state(&cp);
    for line in [
        "lead gain=0.5 and lead pan=5",
        "lead pan=roll(-1, 1) and lead gain=50",
        "lead gain=roll(0.1, 0.9) and lead pan=5",
        "let x = 5\nlead pan=5",
        "let y = roll(1, 4)\nlead pan=5",
        "remove lead\nw gain=50",
    ] {
        assert!(cp.parse(line).is_err(), "{line}");
        assert_eq!(state(&cp), before, "{line}");
    }
}

#[test]
fn a_waiting_plain_set_ends_the_recipe_when_it_runs() {
    let (mut cp, mut c) = rig(&[
        "clock c 1000f",
        "start c",
        "voice v from \"dc\" on c",
        "v gain=pick(0.4, 0.4)",
    ]);
    let mut events = rx(&mut c);
    render(&mut c, 1, 10);
    run(&mut cp, &mut c, "wait 2 by c then v gain=0.5");
    assert_eq!(made(&cp, "gain=", "pick(0.4, 0.4)"), 0.4);
    play(&mut cp, &mut c, &mut events, 4_000);
    plain(&cp, "gain=", "0.5");
    // and a waiting recipe arrives over a plain value typed meanwhile
    run(&mut cp, &mut c, "wait 2 by c then v gain=pick(0.2, 0.2)");
    run(&mut cp, &mut c, "v gain=0.9");
    plain(&cp, "gain=", "0.9");
    play(&mut cp, &mut c, &mut events, 4_000);
    assert_eq!(made(&cp, "gain=", "pick(0.2, 0.2)"), 0.2);
}

#[test]
fn a_waiting_recipe_for_a_removed_voice_goes_nowhere() {
    let (mut cp, mut c) = rig(&["clock c 1000f", "start c", "voice v from \"dc\" on c"]);
    let mut events = rx(&mut c);
    render(&mut c, 1, 10);
    run(&mut cp, &mut c, "wait 2 by c then v gain=pick(0.2, 0.2)");
    run(&mut cp, &mut c, "remove v");
    run(&mut cp, &mut c, "voice v from \"dc\" on c");
    play(&mut cp, &mut c, &mut events, 4_000);
    assert!(!state(&cp).contains("pick("), "{}", state(&cp));
}

#[test]
fn blocks_groups_and_packets_remember() {
    let mut cp = empty();
    said(
        &mut cp,
        "voice v from \"kick\" gain=pick(0.3, 0.3) { filter lo cutoff=pick(700, 700); \
         seq s 1 pick(3, 3); env amp decay=pick(70ms, 70ms); lfo l to=pan depth=pick(0.2, 0.2) }",
    );
    said(&mut cp, "group g gain=pick(0.6, 0.6) { v }");
    said(
        &mut cp,
        "g { filter hp cutoff=pick(90, 90); lfo q to=gain depth=pick(0.1, 0.1) }",
    );
    said(&mut cp, "packet p { seq a 1 pick(2, 2) in 4 } | trig v");
    let text = loads_back(&cp);
    for want in [
        "gain=0.3 = pick(0.3, 0.3)",
        "cutoff=700 = pick(700, 700)",
        "= 1 pick(3, 3)",
        "decay=70ms = pick(70ms, 70ms)",
        "depth=0.2 = pick(0.2, 0.2)",
        "gain=0.6 = pick(0.6, 0.6)",
        "cutoff=90 = pick(90, 90)",
        "depth=0.1 = pick(0.1, 0.1)",
        "= 1 pick(2, 2)",
    ] {
        assert!(text.contains(want), "{want}:\n{text}");
    }
}

#[test]
fn a_script_of_rolls_applies_and_loads_back() {
    let mut cp = empty();
    said(
        &mut cp,
        "let x = roll(1, 4, 1)\nclock c roll(80b, 130b)\nvoice v from \"kick\" on c gain=($x / 4)\n\
         v { seq s 1 roll(2, 4, 1) }",
    );
    let x = made(&cp, "let x = ", "roll(1, 4, 1)");
    assert_eq!(param(&cp, "v", VoiceParam::Gain), x / 4.0);
    loads_back(&cp);
}

// ---- 7. settled during the build ----

#[test]
fn a_whole_number_setting_needs_a_whole_step() {
    let mut cp = session();
    // (line up to the value, the rest of the line)
    for (head, tail) in [
        ("lead choir=", ""),
        ("lead slices=", ""),
        ("lead { seq e steps=", " grid=8 in 8 }"),
        ("lead { seq e steps=2 grid=", " in 8 }"),
        ("lead { seq e 1 3 seed=", " }"),
    ] {
        // the error a fraction gives there
        let code = first_error(&mut cp, &format!("{head}2.5{tail}")).code;
        assert!(matches!(code, Code::WrongType | Code::OutOfRange), "{head}");
        let start = if head.contains("grid=") {
            "4, 8"
        } else {
            "1, 4"
        };
        always(&mut cp, &format!("{head}roll({start}){tail}"), code);
    }
    said(&mut cp, "lead choir=roll(1, 4, 1)");
    said(&mut cp, "lead slices=roll(2, 8, 1)");
    said(
        &mut cp,
        "lead { seq e steps=roll(1, 4, 1) grid=roll(8, 16, 1) seed=roll(1, 4, 1) in 8 }",
    );
    let choir = made(&cp, "choir=", "roll(1, 4, 1)");
    assert!([1.0, 2.0, 3.0, 4.0].contains(&choir), "{choir}");
    loads_back(&cp);
}

#[test]
fn steps_that_can_meet_are_an_error_every_time() {
    let mut cp = session();
    for line in [
        "lead { seq s 1 roll(1, 4, 1) }",
        "lead { seq s 1 3 pick(2, 3) }",
    ] {
        let e = always(&mut cp, line, Code::WrongType);
        assert!(words(&e).contains("listed twice"), "{}", words(&e));
    }
}

#[test]
fn every_note_in_a_let_is_e208() {
    let mut cp = session();
    always(
        &mut cp,
        "let x = (roll(1, 4) every note)",
        Code::RandomNotHere,
    );
    always(
        &mut cp,
        "let x = (pick(1, 4) every note)",
        Code::RandomNotHere,
    );
}

#[test]
fn every_without_parentheses_is_e201_with_the_hint() {
    let mut cp = session();
    for line in [
        "lead gain=roll(0.1, 0.3) every note",
        "lead pan=pick(0, 1) every note",
        "let x = roll(1, 4) every note",
    ] {
        let e = always(&mut cp, line, Code::Unexpected);
        let text = words(&e);
        assert!(
            text.contains('(') && text.contains("every note)"),
            "{line}: {text}"
        );
    }
}

#[test]
fn state_of_one_object_has_the_lets_it_uses() {
    let mut cp = session();
    said(&mut cp, "let x = pick(2, 2)");
    said(&mut cp, "let y = ($x * 500)");
    said(&mut cp, "let other = pick(5, 5)");
    said(&mut cp, "lead.lo cutoff=$y");
    let text = cp.state(Some("lead")).unwrap();
    let at = |what: &str| text.find(what).unwrap_or_else(|| panic!("{what}:\n{text}"));
    assert!(at("let x = 2 = pick(2, 2)") < at("let y = "), "{text}");
    assert!(
        at("let y = 1000 = ($x * 500)") < at("cutoff=1000 = $y"),
        "{text}"
    );
    assert!(!text.contains("other"), "{text}");
    // an object that uses none has none
    let text = cp.state(Some("w")).unwrap();
    assert!(!text.contains("let "), "{text}");
}

#[test]
fn a_plain_set_to_the_same_value_is_w101_and_ends_the_recipe() {
    let mut cp = session();
    for (rolled, plainly, key, value) in [
        ("lead gain=pick(0.4, 0.4)", "lead gain=0.4", "gain=", "0.4"),
        ("lead in pick(8, 8)", "lead in 8", " in ", "8"),
        ("clock c pick(93b, 93b)", "clock c 93b", "clock c ", "93b"),
        (
            "w.s1 shape=pick(tri, tri)",
            "w.s1 shape=tri",
            "shape=",
            "tri",
        ),
    ] {
        said(&mut cp, rolled);
        let out = said(&mut cp, plainly);
        assert!(out.contains("W101"), "{plainly}: {out}");
        plain(&cp, key, value);
    }
}

#[test]
fn a_recipe_written_by_hand_is_not_checked() {
    let mut cp = session();
    said(&mut cp, "lead gain=0.5 = roll(1, 50)");
    assert_eq!(made(&cp, "gain=", "roll(1, 50)"), 0.5);
}

// ---- what must not change ----

#[test]
fn plain_lines_print_as_before() {
    let mut cp = session();
    said(&mut cp, "lead gain=0.5 pan=-0.25 in 8");
    said(&mut cp, "lead { seq s 1..4 chance=70 }");
    said(&mut cp, "lead { seq t 1 2%35 }");
    said(&mut cp, "clock main 124b");
    let text = state(&cp);
    for want in [
        "clock main 124b",
        "in 8 gain=0.5 pan=-0.25",
        "seq s 1 2 3 4 chance=70",
        "seq t 1 2%35",
    ] {
        assert!(text.contains(want), "{want}:\n{text}");
    }
    assert!(!text.contains(" = ") && !text.contains("let "), "{text}");
    loads_back(&cp);
}

#[test]
fn plain_errors_are_as_before() {
    let mut cp = session();
    always(&mut cp, "lead gain=50", Code::OutOfRange);
    always(&mut cp, "lead { seq h 9 in 8 }", Code::StepOutsideCycle);
    always(&mut cp, "lead in 2.5", Code::OutOfRange);
}

#[test]
fn a_plain_expression_typed_again_is_w101() {
    let mut cp = session();
    said(&mut cp, "let x = 2");
    said(&mut cp, "lead.lo cutoff=($x * 500)");
    let out = said(&mut cp, "lead.lo cutoff=($x * 500)");
    assert!(out.contains("W101"), "{out}");
}

#[test]
fn a_plain_glide_still_takes_its_time() {
    let (mut cp, mut c) = rig(&["voice v from \"dc\" on 100f", "start v"]);
    render(&mut c, 1, 10);
    run(&mut cp, &mut c, "v gain=0 over 4b");
    let out = render(&mut c, 1, 800);
    let end = out.iter().position(|x| x.abs() < 1e-6).expect("no end");
    assert!(end.abs_diff(400) <= 3, "{end}");
}
