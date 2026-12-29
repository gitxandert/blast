//! REROLLb's tests: `reroll`, its glides, waiting lines and timers, and
//! variables that roll themselves. Numbers in the section comments are the
//! plan's.
//!
//! Many tests write a value and its recipe by hand (`gain=0.05 = roll(0.1,
//! 0.9)`): the value is one the recipe can't give, so whether it was drawn
//! again shows without luck.

use std::path::PathBuf;

use super::script_tests::TempDir;
use super::{Code, LangErr};
use crate::audio_processing::commands::testing::*;
use crate::audio_processing::commands::*;
use crate::audio_processing::dsc_rand::set_session_seed;
use crate::audio_processing::dsc_time::sample_rate;
use crate::audio_processing::engine::{Conductor, EngineRx, Event, VoiceParam, events::describe};
use crate::audio_processing::processes::Process;
use crate::audio_processing::processes::seq::SeqState;
use crate::audio_processing::test_util::{render, setup, track};
use crate::cli::Length;
use crate::export::render::{ExportErr, ExportOpts, render_script};
use crate::file_parsing::AudioFile;

// ---- helpers: the mirror ----

/// A session with nothing in it but `main`.
fn empty() -> CmdProcessor {
    sample_rate::set(48_000);
    set_session_seed(11);
    lang_processor()
}

pub(super) fn made_with(lines: &[&str]) -> CmdProcessor {
    let mut cp = empty();
    for line in lines {
        said(&mut cp, line);
    }
    cp
}

/// `lead` and `w`, with a value of every kind of thing they can hold, none of
/// which its recipe can give.
fn session() -> CmdProcessor {
    made_with(&[
        "voice lead from \"kick\" on 100f gain=0.05 = roll(0.1, 0.9)",
        "lead { filter lo cutoff=800 = roll(2000, 3000) }",
        "lead { env amp decay=100ms = roll(200ms, 300ms) }",
        "lead { lfo vib to=pan depth=0.02 = roll(0.1, 0.5) }",
        "lead { seq s 1%10 2%10 = 1..2%roll(20, 60) }",
        "lead { seq m 1 2 | melo lead 0 1 = 0 roll(20, 40, 1) }",
        "voice w from \"snare\" on 100f gain=0.05 = roll(0.1, 0.9)",
        "w { wave s1 shape=saw = pick(tri, square) freq=220 }",
    ])
}

/// Runs a line that must work; answers what it said (warnings included).
pub(super) fn said(cp: &mut CmdProcessor, line: &str) -> String {
    let mut text = match cp.parse(line) {
        Ok(Parsed::Engine(_)) => String::new(),
        Ok(Parsed::Local(text)) => text,
        Err(error) => panic!("'{line}' failed: {error}"),
    };
    text.push_str(&std::mem::take(&mut cp.outbox));
    text
}

pub(super) fn state(cp: &CmdProcessor) -> String {
    cp.state(None).unwrap()
}

pub(super) fn state_of(cp: &CmdProcessor, name: &str) -> String {
    cp.state(Some(name)).unwrap()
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

/// `VALUE` and `RECIPE` of the first `KEYVALUE = RECIPE` in `text`.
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

fn number(value: &str) -> f32 {
    value
        .trim_end_matches(|c: char| c.is_ascii_alphabetic() || c == '%')
        .parse()
        .unwrap_or_else(|_| panic!("not a number: {value}"))
}

/// The number at `key` in `text`.
pub(super) fn at_key(text: &str, key: &str) -> f32 {
    number(&shown(text, key).0)
}

/// The number at `key` in the whole state.
pub(super) fn value(cp: &CmdProcessor, key: &str) -> f32 {
    at_key(&state(cp), key)
}

fn var(cp: &CmdProcessor, name: &str) -> f32 {
    value(cp, &format!("let {name} = "))
}

pub(super) fn within(x: f32, lo: f32, hi: f32) {
    assert!((lo..=hi).contains(&x), "{x} is not in {lo}..{hi}");
}

pub(super) fn mirror_gain(cp: &CmdProcessor, voice: &str) -> f32 {
    cp.engine_state.voices[&vid(cp, voice)].params[VoiceParam::Gain.index()]
}

/// `line` fails with `code` and changes nothing.
pub(super) fn refused(cp: &mut CmdProcessor, line: &str, code: Code) -> LangErr {
    let before = state(cp);
    let e = lerr(cp, line).remove(0);
    assert_eq!(e.code, code, "{line}: {e:?}");
    assert_eq!(state(cp), before, "{line} changed something");
    e
}

/// The state text builds the same session in a fresh one, with another seed:
/// nothing is drawn again.
pub(super) fn loads_back(cp: &CmdProcessor) {
    let text = state(cp);
    set_session_seed(987_654);
    let mut again = lang_processor();
    if let Err(e) = again.parse(&text) {
        panic!("the printed session didn't apply: {e}\n{text}");
    }
    assert_eq!(state(&again), text);
}

// ---- helpers: an engine that runs ----

const SECOND: usize = 48_000;
pub(super) const BLOCK: usize = 256;

/// The runtime's loop: commands in, a block, events to the mirror, `pump`.
pub(super) struct Rig {
    pub(super) cp: CmdProcessor,
    pub(super) c: Conductor,
    pub(super) tx: CmdSender,
    rx: CmdReceiver,
    erx: EngineRx,
    /// What `pump` printed.
    pub(super) log: Vec<String>,
    /// What the engine's other events say.
    pub(super) told: Vec<String>,
    frame: usize,
}

/// `clock c` (1000 frames a beat, running) and `lines`; no frame is rendered
/// yet. `dc` and `dc2` are long constants of 0.5: a voice's output is half
/// its gain.
pub(super) fn rig(lines: &[&str]) -> Rig {
    rig_with(Vec::new(), lines)
}

/// `rig`, with `more` tracks beside the usual ones.
pub(super) fn rig_with(more: Vec<AudioFile>, lines: &[&str]) -> Rig {
    sample_rate::set(48_000);
    set_session_seed(11);
    let dc = |name| track(name, 16384, 700_000);
    let mut files = vec![dc("dc"), dc("dc2")];
    files.extend(more);
    let (mut cp, mut c) = setup(1, files);
    c.apply(cp.boot());
    let erx = c.take_rx().unwrap();
    let (tx, rx) = cmd_queue(256);
    let mut rig = Rig {
        cp,
        c,
        tx,
        rx,
        erx,
        log: Vec::new(),
        told: Vec::new(),
        frame: 0,
    };
    for line in ["clock c 1000f", "start c"].iter().chain(lines) {
        rig.line(line);
    }
    rig
}

/// `v` playing, its gain one its recipe can't give.
fn playing() -> Rig {
    rig(&[
        "voice v from \"dc\" on c gain=0.05 = roll(0.1, 0.9)",
        "start v",
    ])
}

impl Rig {
    pub(super) fn line(&mut self, line: &str) -> String {
        match self.try_line(line) {
            Ok(text) => text.unwrap_or_default(),
            Err(e) => panic!("'{line}' failed: {e}"),
        }
    }

    fn try_line(&mut self, line: &str) -> Result<Option<String>, CmdErr> {
        let text = self.cp.submit(line, &mut self.tx)?;
        self.apply_queue();
        Ok(text)
    }

    fn refused(&mut self, line: &str, code: Code) {
        let before = self.state();
        match self.try_line(line) {
            Err(CmdErr::Lang(errs)) => assert_eq!(errs[0].code, code, "{line}: {}", errs[0]),
            Err(e) => panic!("'{line}' failed with a family error: {e}"),
            Ok(_) => panic!("'{line}' should have failed"),
        }
        assert_eq!(self.state(), before, "{line} changed something");
    }

    fn apply_queue(&mut self) {
        while let Some(cmd) = self.rx.try_pop() {
            self.c.apply(cmd);
        }
    }

    /// Runs a script text as `--script` would.
    pub(super) fn script(&mut self, text: &str) {
        match self.cp.run_text("t", text, &mut self.tx) {
            Ok((_, warns)) => self.log.extend(warns.iter().map(ToString::to_string)),
            Err(e) => panic!("the script failed: {e}\n{text}"),
        }
        self.apply_queue();
    }

    pub(super) fn run(&mut self, frames: usize) -> Vec<f32> {
        let mut out = Vec::with_capacity(frames);
        let mut left = frames;
        while left > 0 {
            let n = left.min(BLOCK);
            self.apply_queue();
            out.extend(render(&mut self.c, 1, n));
            self.frame += n;
            left -= n;
            for event in self.erx.events() {
                match event {
                    Event::ScheduleFired {
                        seq_no,
                        total,
                        applied,
                    } => self
                        .cp
                        .engine_state
                        .note_schedule_fired(seq_no, total, applied),
                    Event::ChainDropped { .. } => {
                        self.log.push(describe(&event, &self.cp.engine_state));
                    }
                    _ => self.told.push(describe(&event, &self.cp.engine_state)),
                }
            }
            self.erx.drain_garbage();
            let texts = self.cp.pump(&mut self.tx);
            self.log.extend(texts);
        }
        out
    }

    pub(super) fn run_to(&mut self, frame: usize) -> Vec<f32> {
        let frames = frame - self.frame;
        self.run(frames)
    }

    fn state(&mut self) -> String {
        state(&self.cp)
    }

    pub(super) fn gain(&self, voice: &str) -> f32 {
        let id = vid(&self.cp, voice);
        let v = self.c.voices.get(id.index()).unwrap();
        v.state.get_param(VoiceParam::Gain)
    }

    pub(super) fn pan(&self, voice: &str) -> f32 {
        let id = vid(&self.cp, voice);
        let v = self.c.voices.get(id.index()).unwrap();
        v.state.get_param(VoiceParam::Pan)
    }

    fn position(&self, voice: &str) -> f64 {
        let id = vid(&self.cp, voice);
        self.c.voices.get(id.index()).unwrap().state.inst[0].position
    }

    /// The engine's seq `name` of `voice`.
    fn seq(&self, voice: &str, name: &str) -> &SeqState {
        let id = self.cp.engine_state.voices[&vid(&self.cp, voice)].procs[name];
        match &self.c.procs.get(id.index()).unwrap().process {
            Process::Seq(seq) => &seq.state,
            _ => panic!("{name} is not a seq"),
        }
    }

    /// The notes of the `melo` of seq `name`.
    fn notes(&self, voice: &str, name: &str) -> Vec<f32> {
        match &self.seq(voice, name).recv[0] {
            RecvSpec::Melo { notes, .. } => notes.clone(),
            _ => panic!("{name} has no melo"),
        }
    }

    fn cutoff(&self, voice: &str) -> f32 {
        let id = vid(&self.cp, voice);
        let fx = self.cp.engine_state.voices[&id].fx[0].id;
        // a filter's first parameter
        self.c
            .voices
            .get(id.index())
            .unwrap()
            .fx
            .base(fx, 0)
            .unwrap()
    }

    /// The engine's rate of a clock that is in bpm.
    pub(super) fn bpm(&self, clock: TempoId) -> f32 {
        // the engine holds frames a beat
        60.0 * 48_000.0 / self.c.tempos.get(clock.index()).unwrap().state.interval
    }
}

/// The frames of `out`, which started at `from`, where the output moved.
fn moves(out: &[f32], from: usize) -> Vec<usize> {
    (1..out.len())
        .filter(|&i| (out[i] - out[i - 1]).abs() > 1e-7)
        .map(|i| from + i)
        .collect()
}

pub(super) fn near(got: &[usize], want: &[usize]) {
    assert_eq!(got.len(), want.len(), "got {got:?}, want {want:?}");
    for (g, w) in got.iter().zip(want) {
        assert!(g.abs_diff(*w) <= 2, "got {got:?}, want {want:?}");
    }
}

/// Where the output moves up to `frame`.
pub(super) fn moves_to(r: &mut Rig, frame: usize) -> Vec<usize> {
    let from = r.frame;
    let out = r.run_to(frame);
    moves(&out, from)
}

// ---- 1. what it says ----

#[test]
fn reroll_alone_draws_everything_that_was_rolled() {
    let mut cp = session();
    said(&mut cp, "let x = 50 = roll(1000, 2000)");
    said(&mut cp, "clock k 90b = roll(100b, 130b)");
    said(&mut cp, "tuning t edo=12 = pick(19, 19)");
    said(&mut cp, "group g gain=0.05 = roll(0.1, 0.9)");
    said(&mut cp, "reroll");
    within(var(&cp, "x"), 1000.0, 2000.0);
    within(value(&cp, "clock k "), 100.0, 130.0);
    assert_eq!(value(&cp, "edo="), 19.0);
    within(value(&cp, "group g gain="), 0.1, 0.9);
    within(mirror_gain(&cp, "lead"), 0.1, 0.9);
    within(mirror_gain(&cp, "w"), 0.1, 0.9);
}

#[test]
fn an_objects_name_picks_that_object_only() {
    let mut cp = session();
    let w = state_of(&cp, "w");
    said(&mut cp, "reroll lead");
    within(mirror_gain(&cp, "lead"), 0.1, 0.9);
    assert_eq!(state_of(&cp, "w"), w);
}

#[test]
fn a_dotted_name_picks_one_effect_env_lfo_or_seq() {
    let mut cp = session();
    for (name, key, lo, hi) in [
        ("lead.lo", "cutoff=", 2000.0, 3000.0),
        ("lead.amp", "decay=", 200.0, 300.0),
        ("lead.vib", "depth=", 0.1, 0.5),
    ] {
        said(&mut cp, &format!("reroll {name}"));
        within(value(&cp, key), lo, hi);
        // the voice's own value is not the effect's
        assert_eq!(mirror_gain(&cp, "lead"), 0.05, "{name}");
    }
    let text = state(&cp);
    assert!(text.contains("seq s 1%10 2%10 = "), "{text}");
    said(&mut cp, "reroll lead.s");
    let text = state(&cp);
    assert!(!text.contains("1%10 2%10"), "{text}");
    assert!(text.contains("melo lead 0 1 = "), "{text}");
}

#[test]
fn several_names_of_any_kind() {
    let mut cp = session();
    said(&mut cp, "clock k 90b = roll(100b, 130b)");
    said(&mut cp, "tuning t edo=12 = pick(19, 19)");
    said(&mut cp, "let x = 50 = roll(1000, 2000)");
    said(&mut cp, "reroll w t k x");
    within(value(&cp, "clock k "), 100.0, 130.0);
    assert_eq!(value(&cp, "edo="), 19.0);
    within(var(&cp, "x"), 1000.0, 2000.0);
    within(mirror_gain(&cp, "w"), 0.1, 0.9);
    assert_eq!(mirror_gain(&cp, "lead"), 0.05);
}

#[test]
fn a_bare_name_means_the_object_and_dollar_means_the_variable() {
    let mut cp = session();
    said(&mut cp, "let w = 5 = roll(1000, 2000)");
    said(&mut cp, "reroll w");
    within(mirror_gain(&cp, "w"), 0.1, 0.9);
    assert_eq!(var(&cp, "w"), 5.0);
    said(&mut cp, "w gain=0.05 = roll(0.1, 0.9)");
    said(&mut cp, "reroll $w");
    within(var(&cp, "w"), 1000.0, 2000.0);
    assert_eq!(mirror_gain(&cp, "w"), 0.05);
}

#[test]
fn reroll_is_a_word_no_voice_or_group_can_have() {
    let mut cp = session();
    refused(&mut cp, "voice reroll from \"hat\"", Code::ReservedWord);
    refused(&mut cp, "group reroll", Code::ReservedWord);
}

#[test]
fn an_unknown_name_is_e301_with_a_suggestion_and_nothing_changes() {
    let mut cp = session();
    for line in ["reroll laed", "reroll w laed"] {
        let e = refused(&mut cp, line, Code::UnknownName);
        let hint = format!("{} {}", e.message, e.suggestion.unwrap_or_default());
        assert!(hint.contains("lead"), "{hint}");
    }
}

#[test]
fn and_takes_a_reroll() {
    let mut cp = session();
    said(&mut cp, "w pan=0.5 and reroll lead");
    within(mirror_gain(&cp, "lead"), 0.1, 0.9);
    assert!(state(&cp).contains("pan=0.5"));
}

#[test]
fn every_and_over_come_in_either_order() {
    let mut a = session();
    said(&mut a, "reroll lead every 8b over 2b exp");
    let mut b = session();
    said(&mut b, "reroll lead over 2b exp every 8b");
    let last = |cp: &CmdProcessor| state(cp).lines().last().unwrap().to_string();
    assert!(last(&a).starts_with("# reroll: "), "{}", last(&a));
    assert_eq!(last(&a), last(&b));
}

// ---- 2. what is drawn ----

#[test]
fn a_voice_takes_all_it_holds() {
    let mut cp = session();
    said(&mut cp, "reroll lead w");
    let text = state(&cp);
    within(mirror_gain(&cp, "lead"), 0.1, 0.9);
    within(at_key(&text, "cutoff="), 2000.0, 3000.0);
    within(at_key(&text, "decay="), 200.0, 300.0);
    within(at_key(&text, "depth="), 0.1, 0.5);
    for old in ["1%10 2%10", "melo lead 0 1 = ", "shape=saw"] {
        assert!(!text.contains(old), "{old}:\n{text}");
    }
}

#[test]
fn a_group_takes_its_own_and_its_members() {
    let mut cp = session();
    said(&mut cp, "group g gain=0.05 = roll(0.1, 0.9) { lead }");
    said(&mut cp, "g { filter hp cutoff=50 = roll(100, 900) }");
    said(&mut cp, "reroll g");
    within(value(&cp, "group g gain="), 0.1, 0.9);
    let text = state(&cp);
    assert!(!text.contains("cutoff=50 "), "{text}");
    assert!(!text.contains("cutoff=800 "), "{text}");
    within(mirror_gain(&cp, "g.lead"), 0.1, 0.9);
    // `w` is not in it
    assert_eq!(mirror_gain(&cp, "w"), 0.05);
}

#[test]
fn a_clock_made_by_on_is_the_voices_and_a_named_clock_is_only_itself() {
    let mut cp = made_with(&[
        "clock k 90b = roll(100b, 130b)",
        "voice a from \"kick\" on 90b = roll(100b, 130b)",
        "voice b from \"hat\" on k gain=0.05 = roll(0.1, 0.9)",
    ]);
    said(&mut cp, "reroll a b");
    within(at_key(&state_of(&cp, "a"), " on "), 100.0, 130.0);
    assert_eq!(value(&cp, "clock k "), 90.0);
    said(&mut cp, "b gain=0.05 = roll(0.1, 0.9)");
    said(&mut cp, "reroll k");
    within(value(&cp, "clock k "), 100.0, 130.0);
    assert_eq!(mirror_gain(&cp, "b"), 0.05);
}

#[test]
fn the_variables_a_picked_recipe_uses_are_drawn_also_through_others() {
    let mut cp = made_with(&[
        "let x = 50 = roll(1000, 2000)",
        "let y = ($x * 2)",
        "voice a from \"kick\" on 100f",
        "a { filter lo cutoff=($y / 2) }",
    ]);
    said(&mut cp, "reroll a");
    let x = var(&cp, "x");
    within(x, 1000.0, 2000.0);
    assert_eq!(var(&cp, "y"), 2.0 * x);
    assert_eq!(value(&cp, "cutoff="), x);
}

#[test]
fn followers_elsewhere_are_worked_out_again_and_keep_their_own_rolls() {
    let mut cp = made_with(&[
        "let x = 50 = roll(1000, 2000)",
        "let half = ($x / 2)",
        "voice a from \"kick\" on 100f gain=0.05 = roll(0.1, 0.9)",
        "a { filter lo cutoff=$x }",
        "voice b from \"hat\" on 100f",
        "b { filter hi cutoff=$half }",
    ]);
    said(&mut cp, "reroll x");
    let x = var(&cp, "x");
    within(x, 1000.0, 2000.0);
    assert_eq!(var(&cp, "half"), x / 2.0);
    assert_eq!(at_key(&state_of(&cp, "a"), "cutoff="), x);
    assert_eq!(at_key(&state_of(&cp, "b"), "cutoff="), x / 2.0);
    assert_eq!(mirror_gain(&cp, "a"), 0.05);
}

#[test]
fn a_variable_is_drawn_once_and_all_that_use_it_get_that_value() {
    let mut cp = made_with(&[
        "let x = 50 = roll(1000, 2000)",
        "voice a from \"kick\" on 100f",
        "a { filter lo cutoff=$x }",
        "voice b from \"hat\" on 100f",
        "b { filter lo cutoff=($x * 2) }",
    ]);
    for _ in 0..5 {
        said(&mut cp, "reroll a b x");
        let x = var(&cp, "x");
        within(x, 1000.0, 2000.0);
        assert_eq!(at_key(&state_of(&cp, "a"), "cutoff="), x);
        assert_eq!(at_key(&state_of(&cp, "b"), "cutoff="), 2.0 * x);
    }
}

#[test]
fn an_every_value_with_a_time_is_drawn_now_and_goes_on_in_its_time() {
    let mut r = rig(&[
        "voice v from \"dc\" on c",
        "v gain=(roll(0.1, 0.9) every 4b by main)",
        "start v",
    ]);
    r.run(1000);
    let first = r.gain("v");
    r.line("reroll v");
    r.run(100);
    let second = r.gain("v");
    assert_ne!(second, first);
    assert!(moves_to(&mut r, 95_000).is_empty());
    r.run(2000);
    assert_ne!(r.gain("v"), second, "it stopped drawing");
    let text = r.state();
    assert!(
        text.contains("gain=(roll(0.1, 0.9) every 4b by main)"),
        "{text}"
    );
}

#[test]
fn an_every_note_value_is_left_alone() {
    let mut r = rig(&[
        "voice v from \"dc\" on c pan=0 = roll(0.1, 0.9)",
        "v gain=(roll(0.1, 0.9) every note)",
        "start v",
    ]);
    r.run(100);
    let gain = r.gain("v");
    r.line("reroll v");
    r.run(100);
    within(r.pan("v"), 0.1, 0.9);
    assert_eq!(r.gain("v"), gain);
}

#[test]
fn every_note_ends_that_use_a_drawn_variable_move_from_the_next_note() {
    let mut r = rig(&[
        "let g = 0.05 = roll(0.6, 0.9)",
        "voice v from \"dc\" on c",
        "v gain=(pick($g, $g) every note)",
        "v { seq s 1 2 3 4 }",
        "start v",
    ]);
    r.run(1500);
    assert_eq!(r.gain("v"), 0.05);
    r.line("reroll g");
    let g = var(&r.cp, "g");
    within(g, 0.6, 0.9);
    let text = r.state();
    assert!(text.contains("(pick($g, $g) every note)"), "{text}");
    r.run(2000);
    assert!((r.gain("v") - g).abs() < 1e-5, "{}", r.gain("v"));
}

#[test]
fn plain_values_set_since_and_settings_never_rolled_stay() {
    let mut cp = session();
    said(&mut cp, "lead gain=0.5 pan=-0.25");
    said(&mut cp, "reroll lead");
    assert_eq!(mirror_gain(&cp, "lead"), 0.5);
    let text = state_of(&cp, "lead");
    assert!(text.contains("gain=0.5 pan=-0.25"), "{text}");
    within(at_key(&text, "cutoff="), 2000.0, 3000.0);
}

#[test]
fn a_playing_voice_plays_on() {
    let mut r = playing();
    r.run(1000);
    let before = r.position("v");
    r.line("reroll v");
    assert_eq!(r.position("v"), before);
    r.run(500);
    assert_eq!(r.position("v"), before + 500.0);
    within(r.gain("v"), 0.1, 0.9);
}

#[test]
fn a_seq_keeps_its_place_and_nothing_is_made_or_removed() {
    let mut r = rig(&[
        "voice v from \"dc\" on c",
        "v { seq s 1%10 2%10 3%10 4%10 = 1..4%roll(90, 99) in 4 }",
        "start v",
    ]);
    r.run(1500);
    let idx = r.seq("v", "s").idx;
    let procs = r.c.procs.iter().count();
    r.line("reroll v");
    assert_eq!(r.seq("v", "s").idx, idx);
    assert_eq!(r.c.procs.iter().count(), procs);
    r.run(200);
    let chance = r.seq("v", "s").chance.clone();
    assert!(
        chance.iter().all(|c| (90.0..=99.0).contains(c)),
        "{chance:?}"
    );
}

#[test]
fn the_engine_gets_what_state_says() {
    let mut r = rig(&[
        "voice v from \"dc\" on c gain=0.05 = roll(0.1, 0.9)",
        "v { filter lo cutoff=800 = roll(2000, 3000) }",
        "v { seq m 1 2 | melo v 0 1 = 0 roll(20, 40, 1) }",
        "group g gain=0.05 = roll(0.1, 0.9)",
    ]);
    let notes = r.notes("v", "m");
    r.line("reroll v g");
    r.run(10);
    assert!((r.gain("v") - mirror_gain(&r.cp, "v")).abs() < 1e-6);
    within(r.gain("v"), 0.1, 0.9);
    assert!((r.cutoff("v") - value(&r.cp, "cutoff=")).abs() < 0.01);
    within(r.cutoff("v"), 2000.0, 3000.0);
    assert_ne!(r.notes("v", "m"), notes);
    let g = r.c.groups.get(gid(&r.cp, "g").index()).unwrap().state.gain;
    within(g, 0.1, 0.9);
}

#[test]
fn all_of_it_lands_in_one_frame() {
    let mut r = rig(&[
        "voice a from \"dc\" on c gain=0.05 = roll(0.1, 0.4)",
        "voice b from \"dc2\" on c gain=0.05 = roll(0.6, 0.9)",
        "start a",
        "start b",
    ]);
    let last = r.run(100)[99];
    r.cp.submit("reroll", &mut r.tx).unwrap();
    let out = r.run(900);
    assert_ne!(out[0], last);
    let again = moves(&out, 100);
    assert!(again.is_empty(), "moved twice: {again:?}");
    within(r.gain("a"), 0.1, 0.4);
    within(r.gain("b"), 0.6, 0.9);
}

#[test]
fn the_seed_repeats_a_reroll() {
    let build = |seed| {
        let mut cp = session();
        set_session_seed(seed);
        said(&mut cp, "reroll");
        state(&cp)
    };
    assert_eq!(build(3), build(3));
    assert_ne!(build(3), build(4));
}

#[test]
fn the_recipe_stays_and_the_new_state_loads_back() {
    let mut cp = session();
    said(&mut cp, "let x = 50 = roll(1000, 2000)");
    said(&mut cp, "w { filter f cutoff=$x }");
    said(&mut cp, "reroll");
    let text = state(&cp);
    for recipe in [
        "= roll(0.1, 0.9)",
        "= roll(2000, 3000)",
        "= roll(200ms, 300ms)",
        "= roll(1000, 2000)",
        "= 1..2%roll(20, 60)",
        "= 0 roll(20, 40, 1)",
        "= pick(tri, square)",
        "= $x",
    ] {
        assert!(text.contains(recipe), "{recipe}:\n{text}");
    }
    loads_back(&cp);
}

#[test]
fn words_are_drawn_again_and_steps_stay_on_their_grid() {
    let mut cp = made_with(&[
        "voice w { wave s1 shape=pick(saw, tri) freq=220 }",
        "let n = roll(8, 32, 8)",
    ]);
    let mut shapes = std::collections::BTreeSet::new();
    let mut steps = std::collections::BTreeSet::new();
    for _ in 0..60 {
        said(&mut cp, "reroll");
        shapes.insert(shown(&state(&cp), "shape=").0);
        steps.insert(var(&cp, "n") as i32);
    }
    assert_eq!(shapes.len(), 2, "{shapes:?}");
    assert!(steps.iter().eq([8, 16, 24, 32].iter()), "{steps:?}");
}

#[test]
fn a_new_value_that_would_be_an_error_is_w114_and_the_rest_goes_on() {
    let mut cp = made_with(&[
        "voice a from \"kick\" on 100f gain=0.5 = roll(10, 20) pan=0 = roll(0.1, 0.9)",
        "a { filter lo cutoff=700 = ($nope * 500) }",
    ]);
    let out = said(&mut cp, "reroll a");
    assert!(out.contains("W114"), "{out}");
    assert!(out.contains("gain") && out.contains("cutoff"), "{out}");
    let text = state(&cp);
    assert!(text.contains("gain=0.5 = roll(10, 20)"), "{text}");
    assert!(text.contains("cutoff=700 = ($nope * 500)"), "{text}");
    assert_eq!(mirror_gain(&cp, "a"), 0.5);
    within(at_key(&text, "pan="), 0.1, 0.9);
}

#[test]
fn a_follower_that_goes_out_of_range_keeps_its_value() {
    let mut r = rig(&[
        "let x = pick(2, 2)",
        "voice v from \"dc\" on c gain=($x / 4)",
        "v { filter lo cutoff=($x * 50) }",
        "let x = 90 = roll(100, 200)",
    ]);
    // what was set from the first `x` follows the new one now
    let said = r.line("reroll x");
    assert!(said.contains("W114") && said.contains("gain"), "{said}");
    r.run(10);
    let x = var(&r.cp, "x");
    within(x, 100.0, 200.0);
    assert_eq!(r.gain("v"), 0.5);
    assert!((r.cutoff("v") - x * 50.0).abs() < 1.0);
    let text = r.state();
    assert!(text.contains("gain=0.5 = ($x / 4)"), "{text}");
}

#[test]
fn the_same_value_drawn_again_is_no_w101() {
    let mut cp = made_with(&[
        "let x = pick(2, 2)",
        "voice a from \"kick\" on 100f gain=pick(0.5, 0.5)",
        "a { filter lo cutoff=($x * 500) }",
    ]);
    for line in ["reroll", "reroll a", "reroll x"] {
        let out = said(&mut cp, line);
        assert!(!out.contains("W101"), "{line}: {out}");
    }
}

#[test]
fn nothing_rolled_is_e402_and_nothing_changes() {
    let mut cp = made_with(&["voice a from \"kick\" on 100f gain=0.5", "let p = 3"]);
    for line in ["reroll", "reroll a", "reroll p", "reroll $p"] {
        let e = refused(&mut cp, line, Code::WrongType);
        assert!(e.message.contains("nothing to reroll"), "{line}: {e}");
    }
}

#[test]
fn a_line_that_fails_rerolls_nothing() {
    let mut cp = session();
    said(&mut cp, "let x = 50 = roll(1000, 2000)");
    let before = state(&cp);
    for line in ["reroll and w gain=50", "reroll x lead and w pan=5"] {
        let e = lerr(&mut cp, line).remove(0);
        assert_eq!(e.code, Code::OutOfRange, "{line}: {e}");
        assert_eq!(state(&cp), before, "{line}");
    }
}

// ---- 2. `over` ----

#[test]
fn over_glides_from_the_value_now_to_the_one_state_says() {
    let mut r = playing();
    r.run(100);
    r.line("reroll v over 2000f");
    let to = mirror_gain(&r.cp, "v");
    within(to, 0.1, 0.9);
    r.run(1000);
    let mid = r.gain("v");
    assert!((mid - (0.05 + to) / 2.0).abs() < 0.01, "{mid} to {to}");
    r.run(1100);
    assert!((r.gain("v") - to).abs() < 1e-6);
}

#[test]
fn over_takes_a_curve() {
    let mut r = playing();
    r.line("reroll v over 2000f exp");
    let to = mirror_gain(&r.cp, "v");
    r.run(1000);
    let part = (r.gain("v") - 0.05) / (to - 0.05);
    assert!(part < 0.3, "a straight line: {part}");
    r.run(1100);
    assert!((r.gain("v") - to).abs() < 1e-6);
}

#[test]
fn a_bare_over_is_beats_of_main_for_everything() {
    // `v` is on a clock of 100 frames a beat; the reroll counts on main
    let mut r = rig(&[
        "voice v from \"dc\" on 100f gain=0.05 = roll(0.5, 0.9)",
        "start v",
    ]);
    r.line("reroll v over 1");
    r.run(12_000);
    let to = mirror_gain(&r.cp, "v");
    let mid = r.gain("v");
    assert!((mid - (0.05 + to) / 2.0).abs() < 0.01, "{mid} to {to}");
    r.run(12_100);
    assert!((r.gain("v") - to).abs() < 1e-6);
}

#[test]
fn a_running_clock_glides_and_a_stopped_one_changes_at_once() {
    let mut r = rig(&[
        "clock k 90b = roll(100b, 130b)",
        "start k",
        "clock s 90b = roll(100b, 130b)",
    ]);
    let (k, s) = (ctx(&r.cp, "k"), ctx(&r.cp, "s"));
    r.line("reroll k s over 2000f");
    let to = value(&r.cp, "clock k ");
    r.run(10);
    let stopped = value(&r.cp, "clock s ");
    within(stopped, 100.0, 130.0);
    assert!((r.bpm(s) - stopped).abs() < 0.01, "{}", r.bpm(s));
    r.run(990);
    let mid = r.bpm(k);
    assert!(mid > 92.0 && mid < to - 2.0, "{mid} to {to}");
    r.run(1100);
    assert!((r.bpm(k) - to).abs() < 0.01);
}

#[test]
fn a_tuning_glides() {
    let mut r = rig(&["tuning t edo=12 = pick(19, 19)"]);
    r.line("reroll t over 2000f");
    r.run(500);
    let t = r.c.tunings.iter().next().expect("a tuning").1;
    assert!((t.to.cents(1.0) - 1200.0 / 19.0).abs() < 0.01);
    assert_eq!(t.total, 2000);
    assert!(t.left > 0 && t.left < 2000, "{}", t.left);
}

#[test]
fn the_range_of_an_every_note_value_glides() {
    let mut r = rig(&[
        "let g = 0.1 = roll(0.7, 0.8)",
        "voice v from \"dc\" on 100f",
        "v gain=(roll($g, ($g + 0.01)) every note)",
        "v { seq s 1 2 3 4 }",
        "start v",
    ]);
    r.run(500);
    r.line("reroll g over 4000f");
    let to = var(&r.cp, "g");
    within(to, 0.7, 0.8);
    r.run(2000);
    let mid = r.gain("v");
    assert!(mid > 0.25 && mid < to - 0.15, "{mid} to {to}");
    r.run(2500);
    within(r.gain("v"), to - 0.001, to + 0.011);
}

#[test]
fn steps_and_melo_notes_change_in_one_go_when_the_glide_ends() {
    let mut r = rig(&[
        "voice v from \"dc\" on c",
        "v { seq h 1 2 = 1 roll(3, 8, 1) in 8 }",
        "v { seq m 1 2 | melo v 0 1 = 0 roll(20, 40, 1) }",
    ]);
    let (steps, notes) = (r.seq("v", "h").steps.clone(), r.notes("v", "m"));
    r.line("reroll v over 4000f");
    r.run(3500);
    assert_eq!(r.seq("v", "h").steps, steps, "too early");
    assert_eq!(r.notes("v", "m"), notes, "too early");
    r.run(1000);
    assert_ne!(r.seq("v", "h").steps, steps);
    assert_ne!(r.notes("v", "m"), notes);
}

#[test]
fn a_cycle_length_changes_when_the_glide_ends() {
    let mut r = rig(&[
        "voice v from \"dc\" on c in 4 = roll(8, 32, 8)",
        "v { seq s 1 2 }",
    ]);
    assert_eq!(r.seq("v", "s").period, 4);
    r.line("reroll v over 4000f");
    r.run(3500);
    assert_eq!(r.seq("v", "s").period, 4, "too early");
    r.run(1000);
    let n = value(&r.cp, " in ");
    within(n, 8.0, 32.0);
    assert_eq!(r.seq("v", "s").period, n as usize);
}

#[test]
fn an_own_clock_from_on_changes_when_the_glide_ends() {
    let mut r = rig(&["voice v from \"dc\" on 90b = roll(100b, 130b)", "start v"]);
    let own = r.cp.engine_state.voices[&vid(&r.cp, "v")].tempo;
    r.line("reroll v over 4000f");
    r.run(3500);
    assert!((r.bpm(own) - 90.0).abs() < 0.01, "too early");
    r.run(1000);
    let to = value(&r.cp, " on ");
    within(to, 100.0, 130.0);
    assert!((r.bpm(own) - to).abs() < 0.01);
}

#[test]
fn a_later_plain_set_wins_over_the_glide() {
    let mut r = rig(&[
        "voice v from \"dc\" on c gain=0.05 = roll(0.5, 0.9)",
        "v { seq h 1 2 = 1 roll(3, 8, 1) in 8 }",
        "start v",
    ]);
    r.line("reroll v over 4000f");
    r.run(1000);
    r.line("v gain=0.3");
    r.line("v.h 1 2 3");
    let steps = r.seq("v", "h").steps.clone();
    r.run(4000);
    assert_eq!(r.gain("v"), 0.3);
    assert_eq!(r.seq("v", "h").steps, steps);
    let text = r.state();
    assert!(!text.contains(" = "), "{text}");
}

// ---- 3. waiting ----

/// A waiting `line` shows the old values until it runs, a little after frame
/// 2000; then values, recipes and variables are all new.
fn waits(line: &str) {
    let mut r = rig(&[
        "let x = 50 = roll(1000, 2000)",
        "voice v from \"dc\" on c gain=0.05 = roll(0.1, 0.9)",
        "v { filter lo cutoff=$x }",
        "start v",
    ]);
    r.run(100);
    r.line(line);
    let before = r.state();
    for old in ["let x = 50 = roll", "gain=0.05 = roll", "cutoff=50 = $x"] {
        assert!(before.contains(old), "{line}: {old}:\n{before}");
    }
    r.run(1000);
    assert_eq!(r.state(), before, "{line}");
    assert_eq!(r.gain("v"), 0.05, "{line}");
    r.run(3000);
    within(r.gain("v"), 0.1, 0.9);
    let x = var(&r.cp, "x");
    within(x, 1000.0, 2000.0);
    assert!((r.cutoff("v") - x).abs() < 0.01, "{line}");
    assert_eq!(value(&r.cp, "cutoff="), x, "{line}");
}

#[test]
fn a_waiting_reroll_shows_the_old_values_until_it_runs() {
    waits("reroll after 2 by c");
    waits("reroll v at 2 by c");
    waits("v pan=0.5 over 2000f then reroll v");
    waits("v pan=0.5 over 2000f thenif reroll v");
}

#[test]
fn a_reroll_after_a_scripts_wait_waits() {
    let mut r = playing();
    let before = r.state();
    r.script("wait 2 by c\nreroll v\n");
    r.run(1500);
    assert_eq!(r.gain("v"), 0.05);
    let text = r.state();
    assert!(text.starts_with(&before), "{text}");
    r.run(1000);
    within(r.gain("v"), 0.1, 0.9);
}

#[test]
fn a_waiting_reroll_is_drawn_when_it_is_read() {
    let lines = [
        "let x = 5 = roll(1000000, 2000000)",
        "voice v from \"dc\" on c",
    ];
    let after = |line: &str| {
        let mut r = rig(&lines);
        set_session_seed(5);
        r.line(line);
        r.line("let y = roll(1000000, 2000000)");
        r.run(3000);
        (var(&r.cp, "x"), var(&r.cp, "y"))
    };
    assert_eq!(after("reroll x"), after("reroll x after 2 by c"));
}

#[test]
fn a_dropped_line_changes_nothing() {
    let mut r = rig(&[
        "let x = 50 = roll(1000, 2000)",
        "voice v from \"dc\" on c gain=0.05 = roll(0.1, 0.9)",
        "v { filter lo cutoff=$x }",
        "start v",
    ]);
    r.line("v pan=1 over 2000f thenif reroll v x every 1s");
    r.run(500);
    // cuts the glide short, which drops the line
    r.line("v pan=0");
    r.run(2 * SECOND + 5000);
    assert_eq!(var(&r.cp, "x"), 50.0);
    assert_eq!(r.gain("v"), 0.05);
    let text = r.state();
    assert!(!text.contains("# reroll"), "{text}");
}

#[test]
fn a_timer_in_a_waiting_line_starts_when_the_line_runs() {
    let mut r = playing();
    r.line("reroll v every 1s after 24 by c");
    let got = moves_to(&mut r, 2 * SECOND);
    near(&got, &[24_000, 72_000]);
}

// ---- 4. timers ----

#[test]
fn a_timer_rerolls_now_and_then_each_period() {
    let mut r = playing();
    r.line("reroll v every 1s");
    within(mirror_gain(&r.cp, "v"), 0.1, 0.9);
    r.run(10);
    within(r.gain("v"), 0.1, 0.9);
    let got = moves_to(&mut r, 2 * SECOND + 1000);
    near(&got, &[SECOND, 2 * SECOND]);
    assert!((r.gain("v") - mirror_gain(&r.cp, "v")).abs() < 1e-6);
}

#[test]
fn a_timer_does_not_drift_over_many_rounds() {
    let mut r = playing();
    r.line("clock main 113b");
    r.line("reroll v every 2b");
    // 2 beats at 113 bpm: 50973.45 frames
    let period = 2.0 * 60.0 * 48_000.0 / 113.0;
    let want: Vec<usize> = (1..=10).map(|k| (k as f64 * period) as usize).collect();
    let got = moves_to(&mut r, want[9] + 1000);
    near(&got, &want);
}

#[test]
fn a_timer_counts_on_the_clock_it_names() {
    let mut r = playing();
    r.line("clock d 2000f");
    r.line("start d");
    r.line("reroll v every 30b by d");
    let got = moves_to(&mut r, 2 * 60_000 + 1000);
    near(&got, &[60_000, 120_000]);
}

#[test]
fn every_is_at_least_a_second() {
    let mut r = playing();
    for line in [
        "reroll v every 999ms",
        "reroll v every 500ms",
        "reroll v every 1b",
        "reroll v every 47b by c",
    ] {
        r.refused(line, Code::OutOfRange);
    }
    r.line("reroll v every 2b");
}

#[test]
fn a_variable_that_makes_every_shorter_means_one_second() {
    let mut r = playing();
    r.line("let t = 2s = roll(100ms, 200ms)");
    r.line("reroll v t every $t");
    let got = moves_to(&mut r, 2 * SECOND + 1000);
    near(&got, &[SECOND, 2 * SECOND]);
}

#[test]
fn a_rolled_every_and_over_are_used_from_the_reroll_that_drew_them() {
    let mut r = playing();
    r.line("let t = 1s = pick(2s, 2s)");
    r.line("reroll v t every $t over $t");
    let first = mirror_gain(&r.cp, "v");
    r.run(SECOND);
    let mid = r.gain("v");
    assert!(
        (mid - (0.05 + first) / 2.0).abs() < 0.01,
        "{mid} to {first}"
    );
    r.run_to(2 * SECOND - 10);
    assert!((r.gain("v") - first).abs() < 0.001);
    // the next comes 2s after the first, and glides for 2s too
    r.run_to(3 * SECOND);
    let second = mirror_gain(&r.cp, "v");
    let mid = r.gain("v");
    assert!((mid - (first + second) / 2.0).abs() < 0.01, "{mid}");
}

#[test]
fn roll_straight_after_every_or_over_is_e208() {
    let mut r = playing();
    r.refused("reroll v every roll(1s, 2s)", Code::RandomNotHere);
    r.refused("reroll v over pick(1s, 2s)", Code::RandomNotHere);
}

#[test]
fn a_timer_draws_from_the_values_and_recipes_as_they_are_then() {
    let mut r = rig(&[
        "let x = pick(0.2, 0.2)",
        "voice v from \"dc\" on c gain=0.05 = roll(0.1, 0.9)",
        "v pan=$x",
        "start v",
    ]);
    r.line("reroll v every 2s");
    // well before the next one is drawn
    r.run_to(SECOND + SECOND / 4);
    r.line("v gain=0.5");
    r.line("let x = 0.2 = pick(0.3, 0.3)");
    r.run_to(2 * SECOND + 1000);
    assert_eq!(r.gain("v"), 0.5);
    assert_eq!(r.pan("v"), 0.3);
}

#[test]
fn timers_run_side_by_side() {
    let mut r = rig(&[
        "voice v from \"dc\" on c gain=0.05 = roll(0.1, 0.4)",
        "voice u from \"dc2\" on c gain=0.05 = roll(0.6, 0.9)",
        "start v",
        "start u",
    ]);
    r.line("reroll v every 2s");
    r.line("reroll u every 3s");
    let got = moves_to(&mut r, 4 * SECOND + 1000);
    near(&got, &[2 * SECOND, 3 * SECOND, 4 * SECOND]);
}

#[test]
fn the_same_names_in_any_order_replace_the_timer() {
    let mut r = rig(&[
        "voice v from \"dc\" on c gain=0.05 = roll(0.1, 0.4)",
        "voice u from \"dc2\" on c gain=0.05 = roll(0.6, 0.9)",
        "start v",
        "start u",
    ]);
    r.line("reroll v u every 1s");
    r.run(1000);
    r.line("reroll u v every 2s");
    let got = moves_to(&mut r, 2 * SECOND + 5000);
    near(&got, &[2 * SECOND + 1000]);
    let text = r.state();
    assert_eq!(text.matches("every").count(), 1, "{text}");
}

#[test]
fn a_seventeenth_timer_is_one_too_many() {
    let mut r = rig(&[]);
    for i in 0..17 {
        r.line(&format!("let x{i} = roll(1, 1000)"));
    }
    for i in 0..16 {
        r.line(&format!("reroll x{i} every 10s"));
    }
    r.refused("reroll x16 every 10s", Code::LimitReached);
    // replacing one is not one more, and a plain reroll isn't a timer
    r.line("reroll x3 every 20s");
    r.line("reroll x16");
}

#[test]
fn reroll_stop_ends_every_timer_and_a_glide_goes_on() {
    let mut r = playing();
    r.line("reroll v every 1s over 500ms");
    let to = mirror_gain(&r.cp, "v");
    r.run(6000);
    r.line("reroll stop");
    r.run(SECOND);
    assert!((r.gain("v") - to).abs() < 1e-6);
    assert!(moves_to(&mut r, 3 * SECOND).is_empty());
    let text = r.state();
    assert!(!text.contains("# reroll"), "{text}");
}

#[test]
fn reroll_stop_with_names_ends_that_timer_only() {
    let mut r = rig(&[
        "voice v from \"dc\" on c gain=0.05 = roll(0.1, 0.4)",
        "voice u from \"dc2\" on c gain=0.05 = roll(0.6, 0.9)",
        "start v",
        "start u",
    ]);
    r.line("reroll v u every 1s");
    r.line("reroll u every 3s");
    r.line("reroll stop u v");
    let got = moves_to(&mut r, 3 * SECOND + 1000);
    near(&got, &[3 * SECOND]);
}

#[test]
fn reroll_stop_with_nothing_to_stop() {
    let mut r = playing();
    let out = r.line("reroll stop");
    assert!(out.contains("W101"), "{out}");
    r.refused("reroll stop v", Code::WrongType);
    r.line("reroll v every 10s");
    r.line("let x = roll(1, 4)");
    r.refused("reroll stop x", Code::WrongType);
}

#[test]
fn a_scripts_written_end_ends_its_timers_and_no_others() {
    let mut r = rig(&[
        "voice v from \"dc\" on c gain=0.05 = roll(0.1, 0.4)",
        "voice u from \"dc2\" on c gain=0.05 = roll(0.6, 0.9)",
    ]);
    r.line("reroll u every 3s");
    r.script("start v\nstart u\nreroll v every 1s\nwait 72 by c\nend\n");
    r.run(SECOND);
    let first = r.gain("v");
    r.run(5000);
    let second = r.gain("v");
    assert_ne!(second, first);
    // the `end` is at 1.5s, so there is no round at 2s
    r.run_to(2 * SECOND + 5000);
    assert_eq!(r.gain("v"), second);
    let text = r.state();
    let line = text.lines().find(|l| l.starts_with("# reroll: "));
    let line = line.unwrap_or_else(|| panic!("the prompt's timer went:\n{text}"));
    assert!(
        line.contains("u every 3s") && !line.contains("v every"),
        "{line}"
    );
}

#[test]
fn a_script_that_comes_to_its_end_leaves_its_timers_running() {
    let mut r = playing();
    r.script("reroll v every 1s\nwait 4 by c\nv pan=0.5\n");
    let got = moves_to(&mut r, 2 * SECOND + 1000);
    // the pan moves the mono output too, or not; the timer's frames are there
    let timed: Vec<usize> = got.into_iter().filter(|f| *f > 10_000).collect();
    near(&timed, &[SECOND, 2 * SECOND]);
}

/// A folder with `demo.dsc` holding `text`, which the session sources.
fn source_demo(r: &mut Rig, tag: &str, text: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("dsc-rerollb-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("demo.dsc"), text).unwrap();
    r.cp.set_sources_dir(dir.clone());
    r.line("source demo");
    dir
}

#[test]
fn end_name_and_source_stop_end_a_scripts_timers() {
    for (tag, stop) in [("end", "end demo"), ("stop", "source demo stop")] {
        let mut r = rig(&["voice v from \"dc\" on c gain=0.05 = roll(0.1, 0.9)"]);
        let dir = source_demo(&mut r, tag, "reroll v every 1s\nwait 1000 by c\nstart v\n");
        r.run(1000);
        r.line(stop);
        let was = r.gain("v");
        r.run(SECOND + 5000);
        assert_eq!(r.gain("v"), was, "{stop}");
        let text = r.state();
        assert!(!text.contains("# reroll"), "{stop}: {text}");
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// A timer on `v`, then `line`: the timer ends and says so.
fn ends_and_says(setup: &[&str], timer: &str, line: &str) {
    let mut r = playing();
    for l in setup {
        r.line(l);
    }
    r.line(timer);
    r.run(1000);
    r.line(line);
    r.log.clear();
    r.run(2 * SECOND);
    assert!(
        r.log.iter().any(|l| l.contains("reroll")),
        "{line}: {:?}",
        r.log
    );
    let text = r.state();
    assert!(!text.contains("# reroll"), "{line}: {text}");
}

#[test]
fn a_timer_ends_and_says_so_when_its_target_or_its_clock_is_gone() {
    // all it names is gone
    ends_and_says(&[], "reroll v every 1s", "remove v");
    // nothing of it is rolled any more
    ends_and_says(&[], "reroll v every 1s", "v gain=0.5");
    // the clock it counts on
    ends_and_says(
        &["clock d 1000f", "start d"],
        "reroll v every 48b by d",
        "remove d",
    );
}

#[test]
fn a_timer_goes_on_while_something_it_names_is_left() {
    let mut r = playing();
    r.line("voice u from \"dc2\" on c gain=0.05 = roll(0.6, 0.9)");
    r.line("reroll v u every 1s");
    r.run(1000);
    r.line("remove u");
    let got = moves_to(&mut r, 2 * SECOND + 1000);
    near(&got, &[SECOND, 2 * SECOND]);
}

#[test]
fn state_ends_with_a_comment_for_the_timers_and_loads_back() {
    let mut cp = made_with(&[
        "clock c 120b",
        "let x = 50 = roll(1000, 2000)",
        "voice a from \"kick\" on c gain=0.05 = roll(0.1, 0.9)",
        // a clock is off until it is started itself, and can't be counted on
        "start c",
    ]);
    said(&mut cp, "reroll every 5m over 1m");
    let text = state(&cp);
    assert_eq!(text.lines().last(), Some("# reroll: every 300s over 60s"));
    said(&mut cp, "reroll x every 8b by c");
    let text = state(&cp);
    assert_eq!(
        text.lines().last(),
        Some("# reroll: every 300s over 60s; x every 8b by c")
    );
    let mut again = lang_processor();
    again.parse(&text).unwrap_or_else(|e| panic!("{e}\n{text}"));
    assert!(!state(&again).contains("# reroll"), "{}", state(&again));
}

/// A script exported with no `--length`, or with one.
fn export(tag: &str, script: &str, length: Option<Length>) -> Result<u64, ExportErr> {
    let dir = std::env::temp_dir().join(format!("dsc-rerollb-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut wav = hound::WavWriter::create(dir.join("assets/dc.wav"), spec).unwrap();
    for _ in 0..4800 {
        wav.write_sample(16384i16).unwrap();
    }
    wav.finalize().unwrap();
    std::fs::write(dir.join("t.dsc"), script).unwrap();
    let done = render_script(&ExportOpts {
        assets_dir: dir.join("assets"),
        sources_dir: dir.join("sources"),
        script: dir.join("t.dsc"),
        out: Some(dir.join("out.wav")),
        length,
        bits: 32,
        rate: Some(48_000),
        seed: 0,
        progress: false,
    });
    let _ = std::fs::remove_dir_all(&dir);
    done.map(|s| s.frames)
}

#[test]
fn an_export_with_a_timer_that_nothing_ends_needs_a_length() {
    sample_rate::set(48_000);
    let script = "voice k from \"dc\" gain=roll(0.1, 0.9)\nstart k\nwait 1s\n\
                  reroll k every 1s\n";
    let error = export("e207", script, None).expect_err("it rendered");
    assert!(error.to_string().starts_with("E207"), "{error}");
    let frames =
        export("length", script, Some(Length::Secs(2.0))).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(frames, 2 * SECOND as u64);
    let ends = format!("{script}wait 1s\nend\n");
    export("ends", &ends, None).unwrap_or_else(|e| panic!("{e}"));
}

// ---- 4. a variable that rolls itself ----

#[test]
fn a_variable_that_rolls_itself_draws_now_and_each_period() {
    let mut r = rig(&["voice v from \"dc\" on c", "start v"]);
    r.line("let x = (roll(1000, 2000) every 48b by c)");
    r.line("v gain=($x / 4000)");
    let x = var(&r.cp, "x");
    within(x, 1000.0, 2000.0);
    let got = moves_to(&mut r, 2 * SECOND + 1000);
    near(&got, &[SECOND, 2 * SECOND]);
    let now = var(&r.cp, "x");
    assert_ne!(now, x);
    assert!((r.gain("v") - now / 4000.0).abs() < 1e-5);
    let text = r.state();
    assert_eq!(
        shown(&text, "let x = ").1.as_deref(),
        Some("(roll(1000, 2000) every 48b by c)"),
        "{text}"
    );
}

#[test]
fn a_variable_that_rolls_itself_can_pick_and_glide() {
    let mut r = rig(&["voice v from \"dc\" on c", "start v"]);
    r.line("let y = (pick(3, 3) every 2b over 1b)");
    assert_eq!(var(&r.cp, "y"), 3.0);
    // written with its value: it draws first when its time comes
    r.line("let x = 0.2 = (pick(0.8, 0.8) every 2b over 2000f)");
    r.line("v gain=$x");
    r.run_to(SECOND + 1000);
    let mid = r.gain("v");
    assert!(mid > 0.3 && mid < 0.7, "{mid}");
    r.run(1500);
    assert_eq!(r.gain("v"), 0.8);
}

#[test]
fn a_loaded_self_rolling_variable_draws_nothing_at_first_and_its_timer_runs() {
    let mut r = rig(&[]);
    r.line("let x = 5 = (roll(1000, 2000) every 48b by c)");
    assert_eq!(var(&r.cp, "x"), 5.0);
    r.run_to(SECOND - 100);
    assert_eq!(var(&r.cp, "x"), 5.0);
    r.run_to(SECOND + 1000);
    within(var(&r.cp, "x"), 1000.0, 2000.0);
}

#[test]
fn let_again_ends_a_variables_timer() {
    for again in ["let x = 7", "let x = roll(1000, 2000)"] {
        let mut r = rig(&[
            "voice v from \"dc\" on c",
            "let x = (roll(1000, 2000) every 1s)",
        ]);
        r.run(1000);
        r.line(again);
        // `state` leaves a plain variable out, so `x` is read through a voice
        r.line("v gain=($x / 4000)");
        let was = mirror_gain(&r.cp, "v");
        r.run(2 * SECOND);
        r.line("v gain=($x / 4000)");
        assert_eq!(mirror_gain(&r.cp, "v"), was, "{again}");
        let text = r.state();
        assert!(!text.contains("every"), "{again}: {text}");
    }
}

#[test]
fn reroll_stop_ends_a_variables_timer_and_leaves_a_plain_roll() {
    for stop in ["reroll stop", "reroll stop x"] {
        let mut r = rig(&["let x = (roll(1000, 2000) every 1s)"]);
        r.line(stop);
        let text = r.state();
        assert_eq!(
            shown(&text, "let x = ").1.as_deref(),
            Some("roll(1000, 2000)"),
            "{stop}: {text}"
        );
        assert!(!text.contains("every"), "{stop}: {text}");
        let x = var(&r.cp, "x");
        r.run(SECOND + 1000);
        assert_eq!(var(&r.cp, "x"), x, "{stop}");
    }
}

#[test]
fn every_note_in_a_let_stays_e208() {
    let mut cp = empty();
    refused(
        &mut cp,
        "let x = (roll(1, 4) every note)",
        Code::RandomNotHere,
    );
}

// ---- 5. small changes to variables ----

#[test]
fn a_variable_made_from_itself_has_no_recipe_and_its_users_keep_theirs() {
    for lines in [
        &["let x = ($x * 2)"][..],
        &["let y = ($x + 1)", "let x = ($y * 2)"][..],
    ] {
        let mut cp = made_with(&[
            "let x = roll(1, 4)",
            "voice a from \"kick\" on 100f",
            "a { filter lo cutoff=($x * 100) }",
        ]);
        for line in lines {
            said(&mut cp, line);
        }
        let x = var(&cp, "x");
        let text = state(&cp);
        assert_eq!(shown(&text, "let x = ").1, None, "{text}");
        refused(&mut cp, "reroll x", Code::WrongType);
        said(&mut cp, "reroll a");
        let cutoff = value(&cp, "cutoff=");
        assert!((cutoff - x * 100.0).abs() < 0.1, "{cutoff} {x}");
        assert_eq!(
            shown(&state(&cp), "cutoff=").1.as_deref(),
            Some("($x * 100)")
        );
    }
}

#[test]
fn a_rolled_variable_set_plainly_is_used_by_the_next_reroll() {
    let mut cp = made_with(&[
        "let x = pick(2, 2)",
        "voice a from \"kick\" on 100f",
        "a { filter lo cutoff=($x * 500) }",
        "let x = 5",
    ]);
    assert_eq!(value(&cp, "cutoff="), 1000.0);
    said(&mut cp, "reroll a");
    assert_eq!(value(&cp, "cutoff="), 2500.0);
    assert_eq!(var(&cp, "x"), 5.0);
}

#[test]
fn drawn_values_have_four_digits_more_in_a_narrow_range() {
    let mut cp = made_with(&[
        "let a = roll(1, 4)",
        "let b = roll(440, 441)",
        "let c = roll(12000, 90000)",
    ]);
    for _ in 0..50 {
        said(&mut cp, "reroll");
        for (name, lo, hi, decimals) in [
            ("a", 1.0, 4.0, 3),
            ("b", 440.0, 441.0, 2),
            ("c", 12000.0, 90000.0, 0),
        ] {
            let text = shown(&state(&cp), &format!("let {name} = ")).0;
            within(number(&text), lo, hi);
            let got = text.split_once('.').map_or(0, |(_, d)| d.len());
            assert!(got <= decimals, "{name}: {text}");
        }
    }
}

// ---- what the review found ----

/// The timer of `reroll v every 1s` rerolls `v`'s gain at each second up to
/// the third.
fn three_rounds(r: &mut Rig, v: VoiceId) {
    let mut last = 0.05;
    for round in 0..4 {
        r.run_to(round * SECOND + 1000);
        let voice = r.c.voices.get(v.index()).unwrap();
        let now = voice.state.get_param(VoiceParam::Gain);
        assert_ne!(now, last, "no round {round}");
        within(now, 0.1, 0.9);
        last = now;
    }
}

/// From frame 168000, where a later line runs, `v` is at `gain` and its timer
/// is gone.
fn stays_after_the_line(r: &mut Rig, gain: f32) {
    for frame in [170_000, 4 * SECOND + 1000, 5 * SECOND + 1000] {
        r.run_to(frame);
        assert_eq!(r.gain("v"), gain, "at {frame}");
    }
    assert_eq!(mirror_gain(&r.cp, "v"), gain);
    let text = r.state();
    assert!(!text.contains("# reroll"), "{text}");
}

#[test]
fn a_timer_does_not_see_a_scripts_later_plain_set_before_it_runs() {
    let mut r = playing();
    let v = vid(&r.cp, "v");
    r.script("reroll v every 1s\nwait 168 by c\nv gain=0.5\n");
    three_rounds(&mut r, v);
    stays_after_the_line(&mut r, 0.5);
}

#[test]
fn a_timer_does_not_see_a_plain_set_that_waits_at_the_prompt() {
    let mut r = playing();
    let v = vid(&r.cp, "v");
    r.line("reroll v every 1s");
    r.line("v gain=0.5 at 168 by c");
    three_rounds(&mut r, v);
    stays_after_the_line(&mut r, 0.5);
}

#[test]
fn a_timer_does_not_see_a_scripts_later_remove_before_it_runs() {
    let mut r = playing();
    let v = vid(&r.cp, "v");
    r.script("reroll v every 1s\nwait 168 by c\nremove v\n");
    three_rounds(&mut r, v);
    r.run_to(5 * SECOND);
    let text = r.state();
    assert!(!text.contains("voice v"), "{text}");
    assert!(!text.contains("# reroll"), "{text}");
}

#[test]
fn a_timer_does_not_see_a_scripts_later_roll_before_it_runs() {
    let mut r = playing();
    let v = vid(&r.cp, "v");
    r.script("reroll v every 1s\nwait 168 by c\nv gain=roll(2, 3)\n");
    three_rounds(&mut r, v);
    r.run_to(167_000);
    within(r.gain("v"), 0.1, 0.9);
    // the new range from the line on, and the timer goes on in it
    r.run_to(170_000);
    within(r.gain("v"), 2.0, 3.0);
    let first = r.gain("v");
    r.run_to(4 * SECOND + 1000);
    within(r.gain("v"), 2.0, 3.0);
    assert_ne!(r.gain("v"), first);
}

#[test]
fn a_timer_of_everything_does_not_see_what_a_script_makes_later() {
    let mut r = playing();
    let v = vid(&r.cp, "v");
    r.script(
        "reroll every 1s\nwait 168 by c\n\
         voice u from \"dc2\" on c gain=roll(0.6, 0.9)\n",
    );
    three_rounds(&mut r, v);
    r.run_to(167_000);
    assert!(r.log.is_empty(), "{:?}", r.log);
    r.run_to(170_000);
    let first = r.gain("u");
    within(first, 0.6, 0.9);
    r.run_to(4 * SECOND + 1000);
    assert_ne!(r.gain("u"), first);
    assert!(r.log.is_empty(), "{:?}", r.log);
}

/// The mirror and the engine have the same gain and pan for `voice`.
fn agree(r: &Rig, voice: &str) {
    let params = r.cp.engine_state.voices[&vid(&r.cp, voice)].params;
    let mirror = (
        params[VoiceParam::Gain.index()],
        params[VoiceParam::Pan.index()],
    );
    assert_eq!((r.gain(voice), r.pan(voice)), mirror, "at {}", r.frame);
}

#[test]
fn a_reroll_after_and_in_a_scripts_later_line_takes_nothing_else_early() {
    let mut r = rig(&[
        "voice v from \"dc\" on c gain=0.05 = roll(0.1, 0.9)",
        "voice u from \"dc2\" on c gain=0.7",
        "start v",
        "start u",
    ]);
    let u = vid(&r.cp, "u");
    r.script("wait 48 by c\nv pan=0.5 and reroll v\nremove u\nwait 2 by c\nv pan=0\n");
    r.run_to(47_000);
    let text = r.state();
    assert!(text.contains("voice u"), "{text}");
    let out = r.run(100);
    let both = 0.5 * (r.gain("v") + 0.7);
    assert!(
        (out[99] - both).abs() < 1e-5,
        "u stopped early: {}",
        out[99]
    );
    agree(&r, "v");
    assert_eq!(r.gain("v"), 0.05);

    r.run_to(49_000);
    let text = r.state();
    assert!(!text.contains("voice u"), "{text}");
    assert!(r.c.voices.get(u.index()).is_none(), "u is still there");
    within(r.gain("v"), 0.1, 0.9);
    assert_eq!(r.pan("v"), 0.5);
    agree(&r, "v");

    r.run_to(52_000);
    assert_eq!(r.pan("v"), 0.0);
    agree(&r, "v");
    let text = r.state();
    assert!(text.contains(" = roll(0.1, 0.9)"), "{text}");
}

#[test]
fn a_scripts_let_after_its_reroll_wins() {
    let mut r = rig(&[
        "voice v from \"dc\" on c",
        "v { filter lo cutoff=500 }",
        "start v",
    ]);
    r.script(
        "let x = roll(1000, 2000)\nv.lo cutoff=$x\nwait 4 by c\nreroll x\n\
         wait 4 by c\nlet x = roll(10000, 11000)\nv.lo cutoff=$x\n",
    );
    r.run_to(12_000);
    let x = var(&r.cp, "x");
    within(x, 10_000.0, 11_000.0);
    assert_eq!(value(&r.cp, "cutoff="), x);
    assert!((r.cutoff("v") - x).abs() < 0.01, "{}", r.cutoff("v"));
}

#[test]
fn a_let_typed_after_a_waiting_reroll_wins() {
    let mut r = rig(&["let x = roll(1000, 2000)"]);
    r.line("reroll x at 8 by c");
    r.line("let x = roll(100, 200)");
    within(var(&r.cp, "x"), 100.0, 200.0);
    r.run_to(12_000);
    within(var(&r.cp, "x"), 100.0, 200.0);
}

#[test]
fn a_scripts_later_plain_let_ends_the_rolling_when_it_runs() {
    let mut r = rig(&["voice v from \"dc\" on c"]);
    r.script("let x = (roll(1000, 2000) every 1s)\nwait 168 by c\nlet x = 5000\n");
    let mut last = 0.0;
    for round in 0..4 {
        r.run_to(round * SECOND + 1000);
        let x = var(&r.cp, "x");
        within(x, 1000.0, 2000.0);
        assert_ne!(x, last, "no round {round}");
        last = x;
    }
    r.run_to(5 * SECOND + 1000);
    let text = r.state();
    assert!(!text.contains("every"), "{text}");
    r.line("v gain=($x / 10000)");
    assert_eq!(mirror_gain(&r.cp, "v"), 0.5);
}

#[test]
fn a_scripts_later_rolling_let_takes_over_when_it_runs() {
    let mut r = rig(&[]);
    r.script(
        "let x = (roll(1000, 2000) every 1s)\nwait 168 by c\n\
         let x = (roll(10000, 20000) every 1s)\n",
    );
    r.run_to(2 * SECOND + 1000);
    within(var(&r.cp, "x"), 1000.0, 2000.0);
    r.run_to(170_000);
    let first = var(&r.cp, "x");
    within(first, 10_000.0, 20_000.0);
    let text = r.state();
    assert_eq!(
        shown(&text, "let x = ").1.as_deref(),
        Some("(roll(10000, 20000) every 1s)"),
        "{text}"
    );
    r.run_to(168_000 + SECOND + 1000);
    let second = var(&r.cp, "x");
    within(second, 10_000.0, 20_000.0);
    assert_ne!(second, first);
}

/// An export with no `--length`, given 10 seconds: what it answered and the
/// files it left beside its script.
fn export_left(tag: &str, script: &str) -> (String, Vec<String>) {
    let dir = std::env::temp_dir().join(format!("dsc-rerollb-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut wav = hound::WavWriter::create(dir.join("assets/dc.wav"), spec).unwrap();
    for _ in 0..4800 {
        wav.write_sample(16384i16).unwrap();
    }
    wav.finalize().unwrap();
    std::fs::write(dir.join("t.dsc"), script).unwrap();
    let opts = ExportOpts {
        assets_dir: dir.join("assets"),
        sources_dir: dir.join("sources"),
        script: dir.join("t.dsc"),
        out: Some(dir.join("out.wav")),
        length: None,
        bits: 32,
        rate: Some(48_000),
        seed: 0,
        progress: false,
    };
    let (send, got) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let done = match render_script(&opts) {
            Ok(s) => format!("rendered {} frames", s.frames),
            Err(e) => e.to_string(),
        };
        let _ = send.send(done);
    });
    let done = got.recv_timeout(std::time::Duration::from_secs(10));
    let mut left: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|f| f.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|f| f != "assets" && f != "t.dsc")
        .collect();
    left.sort();
    let _ = std::fs::remove_dir_all(&dir);
    (done.expect("the export never ends"), left)
}

#[test]
fn an_export_of_a_glide_longer_than_its_period_is_e207_soon() {
    sample_rate::set(48_000);
    let script = "voice w from \"dc\" gain=roll(0.1, 0.9)\n\
                  w { seq h 1%roll(20, 90) 2 }\nstart w\nreroll w every 2s over 3s\n";
    let (done, left) = export_left("long", script);
    assert!(done.starts_with("E207"), "{done}");
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn a_scripts_end_leaves_the_timer_typed_again_after_reroll_stop() {
    let mut r = playing();
    r.script("reroll v every 1s\nwait 96 by c\nend\n");
    r.run_to(10_000);
    r.line("reroll stop");
    r.run_to(11_000);
    r.line("reroll v every 1s");
    // (the script's end stops nothing of `v`: it started no voice)
    r.run_to(100_000);
    let got = moves_to(&mut r, 160_000);
    near(&got, &[107_000, 155_000]);
    let text = r.state();
    assert!(text.contains("# reroll: v every 1s"), "{text}");
}

#[test]
fn an_every_typed_before_a_waiting_reroll_runs_ends_with_a_plain_set() {
    let mut r = playing();
    r.line("reroll v at 8 by c");
    r.run_to(1000);
    r.line("v gain=(roll(0.1, 0.9) every 4b by c)");
    r.run_to(14_000);
    r.line("v gain=0.2");
    for frame in [15_000, 19_000, 23_000, 27_000] {
        r.run_to(frame);
        assert_eq!(r.gain("v"), 0.2, "at {frame}");
    }
}

#[test]
fn an_every_typed_while_a_round_is_drawn_ends_with_a_plain_set() {
    let mut r = playing();
    r.line("reroll v every 1s");
    // past the half second: the next round is drawn
    r.run(38_000);
    r.line("v gain=(roll(0.5, 0.9) every 4b by c)");
    r.run(48_000);
    r.line("reroll stop");
    r.run(1000);
    r.line("v gain=0.2");
    for _ in 0..30 {
        r.run(1000);
        assert_eq!(r.gain("v"), 0.2, "at {}", r.frame);
    }
}

#[test]
fn a_plain_set_at_any_moment_stays_and_the_rest_is_still_rerolled() {
    for typed in [1000, 30_000, SECOND - 100, 2 * SECOND - 100] {
        let mut r = rig(&[
            "voice v from \"dc\" on c gain=0.05 = roll(0.1, 0.9) pan=0 = roll(0.1, 0.9)",
            "start v",
        ]);
        r.line("reroll v every 1s");
        r.run_to(typed);
        r.line("v gain=0.5");
        r.run(10);
        let mut pan = r.pan("v");
        let next = typed / SECOND + 1;
        for round in next..next + 3 {
            if r.frame < round * SECOND - 200 {
                r.run_to(round * SECOND - 200);
                assert_eq!(r.gain("v"), 0.5, "typed at {typed}, before {round}");
            }
            r.run_to(round * SECOND + 200);
            assert_eq!(r.gain("v"), 0.5, "typed at {typed}, after {round}");
            // the pan goes on, on time
            assert_ne!(r.pan("v"), pan, "typed at {typed}: no round {round}");
            pan = r.pan("v");
        }
        assert_eq!(mirror_gain(&r.cp, "v"), 0.5);
    }
}

/// `w` plays a wave whose shape a `reroll over` would change at frame 8000,
/// and a waiting line sets it to `saw` at 4000; in either order of typing.
fn waiting_shape_wins(first: &str, second: &str) {
    let mut r = rig(&[
        "voice w { wave s1 shape=sine = pick(tri, square) freq=220 }",
        "start w",
    ]);
    let mut saw = rig(&["voice w { wave s1 shape=saw freq=220 }", "start w"]);
    r.line(first);
    r.line(second);
    r.run_to(20_000);
    saw.run_to(20_000);
    let text = r.state();
    assert!(text.contains("shape=saw"), "{text}");
    assert!(!text.contains("pick("), "{text}");
    let (got, want) = (r.run(1000), saw.run(1000));
    let off = got.iter().zip(&want).map(|(a, b)| (a - b).abs());
    let off = off.fold(0.0, f32::max);
    assert!(off < 1e-3, "the engine doesn't play a saw: off by {off}");
}

#[test]
fn a_waiting_set_typed_during_a_glide_wins_over_its_end() {
    waiting_shape_wins("reroll w over 8000f", "w.s1 shape=saw at 4 by c");
}

#[test]
fn a_waiting_set_typed_before_a_glide_wins_over_its_end() {
    waiting_shape_wins("w.s1 shape=saw at 4 by c", "reroll w over 8000f");
}

#[test]
fn a_step_and_a_cycle_from_one_variable_change_together_at_the_end() {
    let mut r = rig(&[
        "let n = pick(4, 6)",
        "voice v from \"dc\" on c",
        "v { seq h 1 $n in $n }",
    ]);
    let first = var(&r.cp, "n");
    let offset = r.seq("v", "h").steps[1] - first;
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..8 {
        let said = r.line("reroll over 4000f");
        r.run(5000);
        let n = var(&r.cp, "n");
        seen.insert(n as i32);
        assert!(!said.contains("W114"), "{said}");
        assert!(r.log.is_empty(), "{:?}", r.log);
        assert_eq!(r.seq("v", "h").period, n as usize);
        assert_eq!(r.seq("v", "h").steps[1], n + offset);
        let text = r.state();
        assert!(
            text.contains("seq h 1 $n") || text.contains("= 1 $n"),
            "{text}"
        );
    }
    assert_eq!(seen.len(), 2, "n never changed both ways");
}

#[test]
fn a_reroll_beside_source_lets_the_sourced_script_run_to_its_end() {
    let mut r = playing();
    r.line("v { wave s1 shape=saw = pick(tri, square) freq=220 }");
    let dir = std::env::temp_dir().join(format!("dsc-rerollb-{}-beside", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let demo: String = ["0.1", "0.2", "0.3", "0.4"]
        .iter()
        .map(|pan| format!("wait 4 by c\nv pan={pan}\n"))
        .collect();
    std::fs::write(dir.join("demo.dsc"), demo).unwrap();
    r.cp.set_sources_dir(dir.clone());
    r.line("source demo and reroll over 2000f");
    r.run(48_000);
    let _ = std::fs::remove_dir_all(dir);
    assert_eq!(r.pan("v"), 0.4, "{:?}", r.log);
    within(r.gain("v"), 0.1, 0.9);
    assert!(r.cp.scripts_idle(), "{:?}", r.log);
    assert_eq!(r.cp.engine_state.scheduled_pending(), 0);
    let text = r.state();
    assert!(!text.contains("# scripts"), "{text}");
}

#[test]
fn the_timer_that_started_last_replaces_the_other() {
    let mut r = playing();
    // starts at frame 8000, after the one typed next
    r.line("reroll v every 2s at 8 by c");
    r.line("reroll v every 3s");
    r.run_to(10_000);
    let text = r.state();
    assert!(text.ends_with("# reroll: v every 2s"), "{text}");
    let got = moves_to(&mut r, 8000 + 4 * SECOND + 1000);
    near(&got, &[8000 + 2 * SECOND, 8000 + 4 * SECOND]);
}

#[test]
fn a_timer_counts_from_the_start_again_after_its_clock_was_stopped() {
    let mut r = playing();
    // the clock is well into its count when the timer starts
    r.run(3 * SECOND);
    r.line("reroll v every 48 by c");
    r.run(1000);
    r.line("stop c");
    let was = r.gain("v");
    r.run(2 * SECOND);
    assert_eq!(r.gain("v"), was, "a round while the clock was off");
    r.line("start c");
    let started = r.frame;
    r.run(SECOND - 500);
    assert_eq!(r.gain("v"), was, "too early");
    r.run(1000);
    let next = r.gain("v");
    assert_ne!(next, was, "no round 48 beats after frame {started}");
    r.run(SECOND);
    assert_ne!(r.gain("v"), next, "no round after that");
}

// ---- `state` and `state to` after a script's `wait` ----

/// `v` at gain 0.5, and a session whose files go to `<dir>/sources`.
fn stating(tag: &str) -> (Rig, TempDir) {
    let mut r = rig(&["voice v from \"dc\" on c gain=0.5"]);
    let dir = TempDir::new(&format!("stateto-{tag}"));
    r.cp.set_sources_dir(dir.0.join("sources"));
    (r, dir)
}

/// Starts a script text; answers what starting it printed.
fn started(r: &mut Rig, text: &str) -> String {
    let (said, _) =
        r.cp.run_text("t", text, &mut r.tx)
            .unwrap_or_else(|e| panic!("the script failed: {e}\n{text}"));
    r.apply_queue();
    said
}

/// The text of `sources/<name>.dsc`, if it was written.
fn wrote(dir: &TempDir, name: &str) -> Option<String> {
    std::fs::read_to_string(dir.0.join(format!("sources/{name}.dsc"))).ok()
}

fn wrote_gain(dir: &TempDir, name: &str) -> f32 {
    let text = wrote(dir, name).unwrap_or_else(|| panic!("no file {name}"));
    at_key(&text, "gain=")
}

/// Without the comments: what is running or waiting is not compared.
fn plain(text: &str) -> String {
    let lines: Vec<&str> = text.lines().filter(|l| !l.starts_with('#')).collect();
    lines.join("\n")
}

fn count(log: &[String], what: &str) -> usize {
    log.iter().map(|l| l.matches(what).count()).sum()
}

#[test]
fn state_to_after_waits_writes_when_each_wait_is_over() {
    let (mut r, dir) = stating("when");
    // the fourth segment is past what is read ahead at the start
    let said = started(
        &mut r,
        "wait 4 by c\nstate to a\nwait 4 by c\nv gain=0.6\nstate to b\n\
         wait 4 by c\nv gain=0.7\nwait 4 by c\nstate to d\nwait 4 by c\nv gain=0.8\n",
    );
    assert_eq!(said, "");
    for (name, frame, gain) in [("a", 4000, 0.5), ("b", 8000, 0.6), ("d", 16_000, 0.7)] {
        r.run_to(frame - 300);
        assert_eq!(wrote(&dir, name), None, "{name} is early");
        r.run_to(frame + 600);
        let text = wrote(&dir, name).unwrap_or_else(|| panic!("{name} is late"));
        assert_eq!(plain(&text), plain(&r.state()), "{name}");
        assert_eq!(at_key(&text, "gain="), gain, "{name}");
    }
}

#[test]
fn state_to_after_a_wait_has_what_waiting_lines_did_meanwhile() {
    let (mut r, dir) = stating("meanwhile");
    r.line("v gain=0.2 at 4 by c");
    started(
        &mut r,
        "v pan=0.3 after 2 by c\nwait 8 by c\nstate to a\nwait 4 by c\nv gain=0.9\n",
    );
    r.run_to(9000);
    let text = wrote(&dir, "a").unwrap();
    assert_eq!(at_key(&text, "gain="), 0.2, "{text}");
    assert_eq!(at_key(&text, "pan="), 0.3, "{text}");
}

#[test]
fn state_to_after_a_wait_is_between_the_lines_around_it() {
    let (mut r, dir) = stating("between");
    started(
        &mut r,
        "wait 4 by c\nstate to a\nv gain=0.6\nstate v to b\nv gain=0.7 and state v to d\n\
         v gain=0.8\n",
    );
    r.run_to(5000);
    assert_eq!(wrote_gain(&dir, "a"), 0.5);
    assert_eq!(wrote_gain(&dir, "b"), 0.6);
    assert_eq!(wrote_gain(&dir, "d"), 0.7);
    assert_eq!(r.gain("v"), 0.8);
}

#[test]
fn state_to_after_a_wait_sees_what_was_made_and_removed() {
    let (mut r, dir) = stating("made");
    started(
        &mut r,
        "wait 4 by c\nvoice u from \"dc2\" on c gain=0.3\nstate u to a\n\
         wait 4 by c\nstate u to b\nremove v\nstate to d\n",
    );
    r.run_to(3700);
    assert_eq!(wrote(&dir, "a"), None);
    r.run_to(9000);
    assert_eq!(wrote_gain(&dir, "a"), 0.3);
    assert_eq!(wrote_gain(&dir, "b"), 0.3);
    let text = wrote(&dir, "d").unwrap();
    assert!(text.contains("voice u "), "{text}");
    assert!(!text.contains("voice v "), "{text}");
}

#[test]
fn state_after_a_wait_is_printed_by_pump_once() {
    for line in ["state", "state v"] {
        let (mut r, _dir) = stating("printed");
        let said = started(
            &mut r,
            &format!("wait 4 by c\n{line}\nwait 4 by c\nv gain=0.6\n"),
        );
        assert_eq!(said, "", "{line}");
        r.run_to(3700);
        assert!(r.log.is_empty(), "{line}: {:?}", r.log);
        r.run_to(4600);
        assert_eq!(count(&r.log, "voice v "), 1, "{line}: {:?}", r.log);
        assert_eq!(count(&r.log, "gain=0.5"), 1, "{line}: {:?}", r.log);
        r.run_to(12_000);
        assert_eq!(count(&r.log, "voice v "), 1, "{line}: {:?}", r.log);
    }
}

#[test]
fn state_to_after_a_wait_has_the_value_a_variable_had_then() {
    let (mut r, dir) = stating("variable");
    started(
        &mut r,
        "let y = 50 = roll(1, 4)\nwait 4 by c\nstate to a\nreroll y\nwait 4 by c\nstate to b\n",
    );
    r.run_to(9000);
    let (a, b) = (wrote(&dir, "a").unwrap(), wrote(&dir, "b").unwrap());
    assert_eq!(at_key(&a, "let y = "), 50.0, "{a}");
    within(at_key(&b, "let y = "), 1.0, 4.0);
    assert_eq!(at_key(&b, "let y = "), var(&r.cp, "y"));
}

#[test]
fn state_to_after_a_wait_does_not_have_a_later_let() {
    let (mut r, dir) = stating("later-let");
    // `state` leaves out a plain variable that no recipe uses
    started(
        &mut r,
        "let x = 1\nv pan=roll(0, $x)\nwait 4 by c\nstate to a\nlet x = 2\n\
         wait 4 by c\nstate to b\n",
    );
    r.run_to(9000);
    let (a, b) = (wrote(&dir, "a").unwrap(), wrote(&dir, "b").unwrap());
    assert_eq!(at_key(&a, "let x = "), 1.0, "{a}");
    assert_eq!(at_key(&b, "let x = "), 2.0, "{b}");
}

#[test]
fn a_stopped_script_does_not_write_what_was_still_waiting() {
    let (mut r, dir) = stating("stopped");
    dir.write(
        "sources/demo.dsc",
        "wait 4 by c\nstate to a\nwait 4 by c\nstate to b\nstate\n",
    );
    r.line("source demo");
    r.run_to(5000);
    r.line("source demo stop");
    r.run_to(20_000);
    assert!(wrote(&dir, "a").is_some());
    assert_eq!(wrote(&dir, "b"), None);
    assert_eq!(count(&r.log, "voice v "), 0, "{:?}", r.log);
}

#[test]
fn a_script_whose_clock_is_removed_does_not_write() {
    let (mut r, dir) = stating("no-clock");
    r.line("clock d 1000f");
    r.line("start d");
    started(
        &mut r,
        "wait 4 by d\nstate to a\nwait 4 by c\nstate to b\nwait 4 by c\nstate to e\n",
    );
    r.run_to(2000);
    // the waiting segment is dropped, which must not pass for "it ran"
    r.line("remove d");
    r.run_to(20_000);
    for name in ["a", "b", "e"] {
        assert_eq!(wrote(&dir, name), None, "{name}");
    }
}

#[test]
fn state_to_after_a_wait_writes_once_and_a_failed_write_is_told_by_pump() {
    let (mut r, dir) = stating("once");
    // a folder in the way of the second file
    dir.write("sources/blocked.dsc/keep", "");
    let said = started(
        &mut r,
        "wait 4 by c\nstate to a\nwait 4 by c\nstate to blocked\nv gain=0.6\n\
         wait 4 by c\nstate to b\n",
    );
    assert_eq!(said, "");
    r.run_to(7700);
    assert_eq!(r.log, ["wrote sources/a.dsc"]);
    r.run_to(9000);
    assert_eq!(r.log.len(), 2, "{:?}", r.log);
    assert!(r.log[1].contains("E704"), "{:?}", r.log);
    r.run_to(13_000);
    assert_eq!(r.log[2..], ["wrote sources/b.dsc"]);
    assert_eq!(wrote_gain(&dir, "b"), 0.6);
}

#[test]
fn state_to_of_an_unknown_name_after_waits_fails_before_the_start() {
    let (mut r, dir) = stating("unknown");
    let before = r.state();
    let text = "v gain=0.6\nstate to a\nwait 4 by c\nv pan=0.1\nwait 4 by c\nv pan=0.2\n\
                wait 4 by c\nstate nosuch to x\n";
    match r.cp.run_text("t", text, &mut r.tx) {
        Err(CmdErr::Lang(errs)) => assert_eq!(errs[0].code, Code::UnknownName, "{}", errs[0]),
        Err(e) => panic!("a family error: {e}"),
        Ok(_) => panic!("the script started"),
    }
    r.apply_queue();
    r.run(20_000);
    assert_eq!(r.state(), before);
    assert!(!dir.0.join("sources").exists());
}

#[test]
fn state_to_before_any_wait_writes_at_once() {
    let (mut r, dir) = stating("at-once");
    let said = started(&mut r, "v gain=0.6\nstate to a\nwait 4 by c\nv gain=0.7\n");
    assert_eq!(said, "wrote sources/a.dsc");
    assert_eq!(wrote_gain(&dir, "a"), 0.6);
    // at the prompt too, with a script waiting
    assert_eq!(r.line("state to b"), "wrote sources/b.dsc");
    assert_eq!(wrote_gain(&dir, "b"), 0.6);
}

#[test]
fn check_of_a_script_with_waits_never_writes() {
    let (mut r, dir) = stating("check");
    let path = dir.write("t.dsc", "state to a\nwait 4 by c\nstate to b\nstate\n");
    assert_eq!(r.line(&format!("check \"{}\"", path.display())), "ok");
    r.run(9000);
    assert!(!dir.0.join("sources").exists());
    assert!(r.log.is_empty(), "{:?}", r.log);
}

#[test]
fn state_to_as_a_scripts_last_line_writes_with_and_without_an_end() {
    for end in ["", "end\n", "wait 4 by c\nend\n", "end after 4 by c\n"] {
        let (mut r, dir) = stating("last");
        started(
            &mut r,
            &format!("start v\nwait 4 by c\nv gain=0.6\nstate to a\n{end}"),
        );
        r.run_to(3700);
        assert_eq!(wrote(&dir, "a"), None, "{end:?}");
        r.run_to(12_000);
        assert!(wrote(&dir, "a").is_some(), "{end:?}: {:?}", r.log);
        assert_eq!(wrote_gain(&dir, "a"), 0.6, "{end:?}");
        assert_eq!(count(&r.log, "wrote"), 1, "{end:?}: {:?}", r.log);
        assert!(r.cp.scripts_idle(), "{end:?}");
    }
}
