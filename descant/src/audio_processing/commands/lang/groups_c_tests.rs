//! GROUPSc's tests: a group in several groups. Numbers in the section comments
//! are the plan's ("How it works").
//!
//! `drums` is in `verse` and in `chorus`. A test first plays the same thing
//! written out by hand, with two groups of different names (`one` and `two`),
//! which works as it always did, and then wants the same of the two `drums`.

use super::Code;
use super::groups_tests::{click, close, reloaded, there};
use super::nested_tests::{agreed, alike, all_told, buzz, has_group, notes, refused_with};
use super::reroll_tests::*;
use crate::audio_processing::commands::*;
use crate::audio_processing::engine::VoiceParam;
use crate::audio_processing::engine::arena::Limits;

// ---- helpers: by hand ----

const VERSE: &str = "group verse on c { drums; bass }";
const CHORUS: &str = "group chorus on e { drums; pad }";

/// The lines that make `drums` (`<>`, and `#` ends the names of groups in it),
/// what else there is, and `lines`.
fn twin(around: &[&str], kit: &[&str], lines: &[&str]) -> Vec<String> {
    let kit = kit
        .iter()
        .map(|l| l.replace("<>", "drums").replace('#', ""));
    let around = around.iter().map(ToString::to_string);
    let lines = lines.iter().map(ToString::to_string);
    around.chain(kit).chain(lines).collect()
}

/// The same with `one` and `two`.
fn hand(around: &[&str], kit: &[&str], lines: &[&str]) -> Vec<String> {
    let named = |name: &str, end: &str| -> Vec<String> {
        let line = |l: &&str| l.replace("<>", name).replace('#', end);
        kit.iter().map(line).collect()
    };
    let around = around.iter().map(ToString::to_string).collect();
    let lines = lines.iter().map(|l| by_hand(l)).collect();
    [around, named("one", ""), named("two", "2"), lines].concat()
}

/// `line` for `one` and `two`: `drums` alone is each of them.
fn by_hand(line: &str) -> String {
    let part = |p: &str| {
        let mut p = p.to_string();
        for (from, to) in [
            // (it ends there, as another has it)
            ("ungroup verse.drums", "remove one"),
            ("ungroup chorus.drums", "remove two"),
            ("chorus.drums.tops", "two.tops2"),
            ("chorus.drums.room", "two.room2"),
            ("verse.drums", "one"),
            ("chorus.drums", "two"),
        ] {
            p = p.replace(from, to);
        }
        let (one, two) = (p.replace("drums", "one"), p.replace("drums", "two"));
        match () {
            _ if one == p => p,
            _ if p.contains("verse ") => one,
            _ if p.contains("chorus ") => two,
            _ => format!("{one} and {two}"),
        }
    };
    let ands = |s: &str| s.split(" and ").map(part).collect::<Vec<_>>().join(" and ");
    let thens: Vec<String> = line.split(" then ").map(ands).collect();
    thens.join(" then ")
}

fn strs(lines: &[String]) -> Vec<&str> {
    lines.iter().map(String::as_str).collect()
}

// ---- helpers: what there is ----

/// Where a group is: `chorus/drums`. By hand it is called the same.
fn group_at(es: &EngineState, id: GroupId) -> String {
    let mut path = String::new();
    let mut next = Some(id);
    while let Some(g) = next.and_then(|g| es.groups.get(&g)) {
        let name = match g.name.trim_end_matches(|c: char| c.is_ascii_digit()) {
            "one" | "two" | "three" => "drums",
            name => name,
        };
        path = format!("{name}/{path}");
        next = g.parent;
    }
    path.trim_end_matches('/').to_string()
}

pub(super) fn voice_at(es: &EngineState, id: VoiceId) -> String {
    let v = &es.voices[&id];
    match v.group {
        Some(g) => format!("{}/{}", group_at(es, g), v.name),
        None => v.name.clone(),
    }
}

/// All there is, a line for each thing, wherever it is, with its settings and
/// what it is connected to.
fn shape(cp: &CmdProcessor) -> Vec<String> {
    let es = &cp.engine_state;
    let rate = |t: &TempoId| {
        let t = &es.tempos[t];
        format!("{:?} {}", t.unit, t.interval)
    };
    let fx = |at: &str, fx: &[FxRepr]| -> Vec<String> {
        let each = |(i, f): (usize, &FxRepr)| {
            let set = (&f.kind, &f.params, f.bypass, f.sidechain, f.tap_pre);
            format!("{at}/{} (effect {i}) {set:?}", f.name)
        };
        fx.iter().enumerate().map(each).collect()
    };
    let mut out = Vec::new();
    for (id, g) in &es.groups {
        let at = group_at(es, *id);
        let set = (g.gain, g.period, g.active, g.muted, g.tuning);
        let clock = (g.own, g.follow, rate(&g.tempo));
        out.push(format!("{at} (group) {set:?} {clock:?}"));
        out.extend(fx(&at, &g.fx));
    }
    for (id, v) in &es.voices {
        let at = voice_at(es, *id);
        let set = (v.source, v.params, v.period, v.active, v.muted, v.tuning);
        let more = (v.loop_mode, v.choir, v.slices);
        let clock = (v.own, v.follow, rate(&v.tempo));
        out.push(format!("{at} (voice) {set:?} {more:?} {clock:?}"));
        out.extend(fx(&at, &v.fx));
        for w in &v.waves {
            let set = (&w.shape, w.params, w.out);
            out.push(format!("{at}/{} (wave) {set:?}", w.name));
        }
    }
    for p in es.procs.values() {
        let at = match p.owner {
            ProcOwner::Voice(v) => voice_at(es, v),
            ProcOwner::Group(g) => group_at(es, g),
            ProcOwner::Session => String::new(),
        };
        let lfo = (p.lfo.as_ref()).map(|l| (l.shape, &l.target_text, l.rate, l.depth, l.paused));
        let env = p.env.as_ref().map(|e| (&e.shape, &e.target_text, e.paused));
        let set = (p.enabled, &p.seq, lfo, env, rate(&p.tempo));
        out.push(format!("{at}/{} (process) {set:?}", p.name));
    }
    // what they name, by where it is
    for line in &mut out {
        for id in es.voices.keys() {
            *line = line.replace(&format!("{id:?}"), &voice_at(es, *id));
        }
        for id in es.groups.keys() {
            *line = line.replace(&format!("{id:?}"), &group_at(es, *id));
        }
        for id in es.tempos.keys() {
            *line = line.replace(&format!("{id:?}"), &rate(id));
        }
    }
    out.sort();
    out
}

pub(super) fn same_shape(got: &CmdProcessor, want: &CmdProcessor, what: &str) {
    let (got, want) = (shape(got), shape(want));
    let only = |a: &[String], b: &[String]| -> Vec<String> {
        a.iter().filter(|l| !b.contains(l)).cloned().collect()
    };
    let (more, less) = (only(&got, &want), only(&want, &got));
    assert!(
        more.is_empty() && less.is_empty() && got.len() == want.len(),
        "{what}: there is\n{more:#?}\nand not\n{less:#?}"
    );
}

/// The group at `path` (`chorus/drums`).
pub(super) fn group(cp: &CmdProcessor, path: &str) -> GroupId {
    let es = &cp.engine_state;
    let mut at = es.groups.keys().filter(|g| group_at(es, **g) == path);
    let id = *at.next().unwrap_or_else(|| panic!("no {path}"));
    assert!(at.next().is_none(), "two at {path}");
    id
}

/// The voice at `path` (`chorus/drums/kick`).
pub(super) fn voice(cp: &CmdProcessor, path: &str) -> VoiceId {
    let es = &cp.engine_state;
    let mut at = es.voices.keys().filter(|v| voice_at(es, **v) == path);
    let id = *at.next().unwrap_or_else(|| panic!("no {path}"));
    assert!(at.next().is_none(), "two at {path}");
    id
}

pub(super) fn gain_of(cp: &CmdProcessor, path: &str) -> f32 {
    cp.engine_state.voices[&voice(cp, path)].params[VoiceParam::Gain.index()]
}

fn group_gain(cp: &CmdProcessor, path: &str) -> f32 {
    cp.engine_state.groups[&group(cp, path)].gain
}

// ---- helpers: sessions ----

/// Something of everything in it and in its voices.
pub(super) const KIT: &[&str] = &[
    "group <> gain=0.8 in 8 { voice kick from \"kick\" gain=0.4 }",
    "<> { voice hat from \"hat\" gain=0.2 pan=0.3 in 6 loop=forward }",
    "<>.kick { filter lo cutoff=900; seq s 1 3; wave w freq=220 }",
    "<>.hat { env amp decay=20ms; lfo w to=pan depth=0.2 freq=3b }",
    "<>.hat { seq h 2 4%50 | melo <>.hat 60 62 }",
    "<> { delay d time=0.75b; seq x 1 2.5 in 4; lfo g to=d.mix depth=0.1 freq=8b }",
];

/// `KIT` in `verse` and `chorus`, for lines that aren't played.
const AROUND: &[&str] = &[
    "clock c 124b",
    "clock e 140b",
    "voice bass from \"bass\" gain=0.1",
    "voice pad from \"snare\" gain=0.04",
];
pub(super) const BOTH: &[&str] = &[VERSE, CHORUS];

pub(super) fn made(kit: &[&str], lines: &[&str]) -> CmdProcessor {
    made_with(&strs(&twin(AROUND, kit, lines)))
}

pub(super) fn made_by_hand(kit: &[&str], lines: &[&str]) -> CmdProcessor {
    made_with(&strs(&hand(AROUND, kit, lines)))
}

/// `KIT` in both, after `lines`: the same by hand, and `state` loads back.
fn both(lines: &[&str]) -> CmdProcessor {
    let lines = [BOTH, lines].concat();
    let want = made_by_hand(KIT, &lines);
    let cp = made(KIT, &lines);
    same_shape(&cp, &want, &format!("{lines:?}"));
    same_shape(&reloaded(&cp), &cp, &format!("{lines:?}, loaded"));
    cp
}

/// Beside `drums`, for what is played: constants of 0.05 and 0.02.
const HEARD: &[&str] = &[
    "clock e 1500f",
    "start e",
    "voice bass from \"dc\" gain=0.1",
    "voice pad from \"dc\" gain=0.04",
];

struct Played {
    out: Vec<f32>,
    /// What is there in the end.
    rig: Rig,
    /// All it said.
    told: String,
}

fn play(lines: &[String], steps: &[(usize, String)], until: usize) -> Played {
    let mut rig = rig_with(vec![click(), buzz()], &strs(lines));
    let (mut out, mut told) = (Vec::new(), String::new());
    for (at, line) in steps {
        out.extend(rig.run_to(*at));
        told.push_str(&rig.line(line));
        // (what a line that waits will make is known here before it is there)
        if !line.contains(" then ") {
            agreed(&rig);
        }
    }
    out.extend(rig.run_to(until));
    agreed(&rig);
    told.push_str(&all_told(&mut rig));
    Played { out, rig, told }
}

/// Plays `lines` after `kit`, each of `steps` typed at its frame: by hand,
/// which `check` looks at, and then with two `drums`, which is the same.
fn heard(
    kit: &[&str],
    lines: &[&str],
    steps: &[(usize, &str)],
    until: usize,
    check: impl Fn(&[f32]),
) {
    let what = format!("{lines:?} {steps:?}");
    let by = steps.iter().map(|(at, l)| (*at, by_hand(l))).collect();
    let by: Vec<_> = by;
    let want = play(&hand(HEARD, kit, lines), &by, until);
    check(&want.out);
    let typed: Vec<_> = steps.iter().map(|(at, l)| (*at, l.to_string())).collect();
    let got = play(&twin(HEARD, kit, lines), &typed, until);
    alike(&got.out, &want.out, &what);
    same_shape(&got.rig.cp, &want.rig.cp, &what);
    let dropped = |p: &Played| p.told.matches("W103").count();
    assert_eq!(dropped(&got), dropped(&want), "{what}: {}", got.told);
}

/// What sounds after each line, by hand and then with two `drums`.
fn levels(kit: &[&str], lines: &[&str], steps: &[(&str, f32)]) {
    let at = |i: usize| (i + 1) * 600;
    let typed: Vec<_> = (steps.iter().enumerate())
        .map(|(i, (line, _))| (at(i), *line))
        .collect();
    heard(kit, lines, &typed, at(steps.len()), |out| {
        for (i, (line, want)) in steps.iter().enumerate() {
            close(out[at(i + 1) - 1], *want, line);
        }
    });
}

/// Constants: `kick` sounds at 0.2 and `hat` at 0.1.
const STEADY: &[&str] =
    &["group <> { voice kick from \"dc\" gain=0.4; voice hat from \"dc\" gain=0.2 }"];

/// An uneven sound through effects, patterns, envelopes and lfos.
const UNEVEN: &[&str] = &[
    "group <> gain=0.8 { voice kick from \"buzz\" gain=0.4 }",
    "<> { voice hat from \"buzz\" gain=0.3 rate=0.7 }",
    "<>.kick { filter lo cutoff=900; seq s 1 2.5 4 }",
    "<>.hat { env amp decay=20ms sustain=0.3; delay d time=9ms fb=0.5 mix=0.4 }",
    "<>.hat { lfo w to=pitch depth=2st freq=3b; seq h 2 3 | melo <>.hat 60 67 }",
    "<> { crush c bits=6; lfo g to=gain depth=0.3 freq=5b }",
];

// ---- 1. in a second group ----

#[test]
fn a_second_drums_has_all_that_the_first_has() {
    let want = made_by_hand(KIT, BOTH);
    let ways: [&[&str]; 4] = [
        BOTH,
        &[VERSE, "group chorus on e { pad }", "chorus { drums }"],
        &[VERSE, "group chorus on e { pad; verse.drums }"],
        &[CHORUS, "group verse on c { bass; chorus.drums }"],
    ];
    for way in ways {
        let mut cp = made(KIT, way);
        same_shape(&cp, &want, &format!("{way:?}"));
        same_shape(&reloaded(&cp), &want, &format!("{way:?}, loaded"));
        assert_ne!(group(&cp, "verse/drums"), group(&cp, "chorus/drums"));
        assert_eq!(cp.engine_state.voices.len(), 6);
        assert_eq!(cp.engine_state.groups.len(), 4);
        // put in again where it is, nothing changes
        for line in ["chorus { drums }", "verse { verse.drums }"] {
            let before = state(&cp);
            assert_eq!(said(&mut cp, line).matches("W101").count(), 1, "{line}");
            assert_eq!(state(&cp), before, "{line}");
        }
    }
}

#[test]
fn a_change_to_one_leaves_the_other() {
    for change in [
        "<> gain=0.3",
        "<> in 2",
        "<>.d time=0.5b mix=0.9",
        "<>.x 3",
        "<> { crush c bits=4 }",
        "<> { voice rim from \"snare\" }",
        "<> { bass }",
        "mute <>",
        "mute <>.kick",
        "remove <>.d",
        "remove <>.hat",
        "<>.kick gain=0.1",
        "<>.kick from \"snare\"",
        "<>.kick.lo cutoff=300",
        "<>.kick.s 1 2 4",
        "<>.hat.w depth=0.1",
        "<>.hat { drive e amount=9 }",
    ] {
        for (one, other) in [("chorus.drums", "verse"), ("verse.drums", "chorus")] {
            let line = change.replace("<>", one);
            let rest = |cp: &CmdProcessor| {
                let there = format!("{other}/drums");
                let lines = shape(cp).into_iter().filter(|l| l.starts_with(&there));
                lines.collect::<Vec<_>>()
            };
            let before = rest(&made_by_hand(KIT, BOTH));
            assert_eq!(rest(&both(&[&line])), before, "{line}");
        }
    }
}

#[test]
fn it_is_made_as_it_is_at_that_moment() {
    // (changed before it goes in the second)
    let lines = [
        VERSE,
        "drums gain=0.3 and hat.w depth=0.05",
        "kick.lo cutoff=200",
        CHORUS,
    ];
    let cp = made(KIT, &lines);
    same_shape(&cp, &made_by_hand(KIT, &lines), "changed before");
    let mut cp = both(&["verse.drums gain=0.1", "chorus.drums gain=0.2"]);
    said(&mut cp, "chorus.drums.kick gain=0.3");
    // a third one, like the one it was said of
    said(&mut cp, "group bridge { chorus.drums }");
    let gains = |cp: &CmdProcessor| {
        ["verse", "chorus", "bridge"].map(|g| {
            let kick = gain_of(cp, &format!("{g}/drums/kick"));
            (group_gain(cp, &format!("{g}/drums")), kick)
        })
    };
    assert_eq!(gains(&cp), [(0.1, 0.4), (0.2, 0.3), (0.2, 0.3)]);
    said(
        &mut cp,
        "chorus.drums gain=0.5 and bridge.drums.kick gain=0.7",
    );
    assert_eq!(gains(&cp), [(0.1, 0.4), (0.5, 0.3), (0.2, 0.7)]);
    said(&mut cp, "drums gain=0.6 and kick gain=0.2");
    assert_eq!(gains(&cp), [(0.6, 0.2); 3]);
    same_shape(&reloaded(&cp), &cp, "loaded");
}

#[test]
fn it_sounds_as_the_same_voices_written_out() {
    let start = (0, "start verse chorus");
    let differ = |out: &[f32]| assert!(notes(out, 0.0).len() < out.len() / 2);
    for steps in [
        // only the second one, only the first, and both
        &[(0, "start chorus")][..],
        &[(0, "start verse"), (4000, "start chorus")],
        &[
            start,
            (2100, "chorus.drums gain=0.3 over 2b"),
            (3300, "drums.kick.lo cutoff=400"),
            (4700, "chorus.drums.hat.d fb=0.8"),
            (5900, "verse.drums.c bits=3"),
            (6400, "kick gain=0.2"),
            (7700, "chorus.drums.kick.s 1 2 3 4"),
            (9200, "drums gain=0.5 over 3b"),
        ],
        &[
            start,
            (3100, "chorus.drums { filter f cutoff=500 }"),
            (4200, "stop chorus.drums"),
            (5300, "start drums"),
            (6400, "pause drums"),
            (7300, "resume chorus.drums"),
            (8100, "remove verse.drums"),
        ],
    ] {
        heard(UNEVEN, BOTH, steps, 11_000, differ);
    }
}

// ---- more of 1: how it is put in ----

#[test]
fn declared_in_another_group_it_is_a_copy_or_with_a_block_a_new_one() {
    let around = [VERSE, "group chorus on e { pad }"];
    for (set, more) in [("", &[][..]), (" gain=0.3", &["chorus.drums gain=0.3"])] {
        let want = made_by_hand(KIT, &[BOTH, more].concat());
        let line = format!("group chorus {{ group drums{set} }}");
        let cp = made(KIT, &[&around[..], &[&line]].concat());
        same_shape(&cp, &want, &line);
        same_shape(&reloaded(&cp), &want, &format!("{line}, loaded"));
    }
    // only what is written, and the first stays as it was
    let block = "{ voice snare from \"snare\" gain=0.3; filter f cutoff=700 }";
    for set in ["", " on 93b gain=0.3"] {
        let line = |name: &str| format!("group chorus {{ group {name}{set} {block} }}");
        let kit: Vec<String> = KIT.iter().map(|l| l.replace("<>", "one")).collect();
        let (verse, new) = (by_hand(VERSE), line("two"));
        let by = [&strs(&kit)[..], &[&verse, around[1], &new]].concat();
        let want = made_with(&[AROUND, &by].concat());
        let cp = made(KIT, &[&around[..], &[&line("drums")]].concat());
        same_shape(&cp, &want, &line("drums"));
        same_shape(&reloaded(&cp), &want, &format!("{set}, loaded"));
    }
}

#[test]
fn the_name_alone_copies_the_one_made_first() {
    let mut cp = both(&[
        "verse.drums gain=0.1 and chorus.drums gain=0.2",
        "chorus.drums.kick gain=0.3",
    ]);
    said(&mut cp, "group bridge on c { drums }");
    assert_eq!(group_gain(&cp, "bridge/drums"), 0.1);
    assert_eq!(gain_of(&cp, "bridge/drums/kick"), 0.4);
    // and neither of the two is touched
    assert_eq!(group_gain(&cp, "chorus/drums"), 0.2);
    assert_eq!(gain_of(&cp, "chorus/drums/kick"), 0.3);
    same_shape(&reloaded(&cp), &cp, "loaded");
}

#[test]
fn it_plays_at_once_where_both_groups_play() {
    let lines = [VERSE, "group chorus on e gain=0.1 { pad }"];
    // 0.05 of `bass`, 0.2 of `kick`, 0.1 of `hat`; a tenth of it in `chorus`,
    // with 0.02 of `pad`
    for steps in [
        &[
            ("start verse chorus", 0.352),
            ("chorus { drums }", 0.382),
            ("stop verse", 0.032),
        ][..],
        // what was stopped there is stopped here
        &[
            ("start verse chorus and stop hat", 0.252),
            ("chorus { drums }", 0.272),
            ("start chorus.drums.hat", 0.282),
        ],
        &[
            ("start verse chorus and stop drums", 0.052),
            ("chorus { drums }", 0.052),
            ("start chorus.drums", 0.082),
        ],
        // one of the two doesn't play
        &[
            ("start verse", 0.35),
            ("chorus { drums }", 0.35),
            ("start chorus", 0.382),
        ],
        &[
            ("start chorus", 0.002),
            ("chorus { drums }", 0.002),
            ("start chorus", 0.032),
        ],
    ] {
        let mut r = rig(&strs(&twin(HEARD, STEADY, &lines)));
        for (line, want) in steps {
            r.line(line);
            close(r.run(600)[599], *want, &format!("{steps:?}: {line}"));
            agreed(&r);
        }
    }
    // when a line that waits puts it in
    let mut r = rig(&strs(&twin(HEARD, STEADY, &lines)));
    r.line("start verse chorus");
    r.line("wait 2 by c then chorus { drums }");
    close(*r.run_to(1900).last().unwrap(), 0.352, "before");
    close(*r.run_to(3000).last().unwrap(), 0.382, "after");
    agreed(&r);
}

// ---- 2. names ----

#[test]
fn a_name_is_all_of_them_and_a_path_is_one() {
    // the plan's example
    let cp = both(&[
        "drums gain=0.5",
        "chorus.drums gain=0.3",
        "kick gain=0.2",
        "chorus.drums.kick gain=0.1",
    ]);
    assert_eq!(group_gain(&cp, "verse/drums"), 0.5);
    assert_eq!(group_gain(&cp, "chorus/drums"), 0.3);
    assert_eq!(gain_of(&cp, "verse/drums/kick"), 0.2);
    assert_eq!(gain_of(&cp, "chorus/drums/kick"), 0.1);
    for line in [
        "drums gain=0.4 in 2",
        "drums { crush c bits=5 }",
        "drums { voice rim from \"snare\" gain=0.3 }",
        "drums.d mix=0.7",
        "drums.x 2 4",
        "drums.kick gain=0.3",
        "drums.kick.lo cutoff=300",
        "chorus.drums.kick.lo cutoff=300",
        "verse.drums.hat.h 1 2",
        "kick.lo cutoff=300",
        "mute drums",
        "remove drums.d",
        "remove kick",
        "seq p on c 1 2 | trig drums",
        "seq p on c 1 2 | trig chorus.drums, trig verse.drums.kick",
    ] {
        // (a pipe takes each with a comma)
        if line.contains("trig drums") {
            let want = made_by_hand(KIT, &[VERSE, CHORUS, "seq p on c 1 2 | trig one, trig two"]);
            let cp = made(KIT, &[VERSE, CHORUS, line]);
            same_shape(&cp, &want, line);
            same_shape(&reloaded(&cp), &want, line);
            continue;
        }
        both(&[line]);
    }
    // a `kick` that isn't in a `drums`
    let cp = both(&[
        "bass { crush c }",
        "group more { voice kick from \"kick\" }",
    ]);
    let mut cp = reloaded(&cp);
    said(&mut cp, "kick gain=0.2 and drums.kick gain=0.3");
    let kicks = ["more/kick", "verse/drums/kick", "chorus/drums/kick"];
    assert_eq!(kicks.map(|k| gain_of(&cp, k)), [0.2, 0.3, 0.3]);
}

#[test]
fn a_path_that_leads_nowhere_is_refused() {
    let mut cp = both(&["group bridge { }"]);
    for (name, code) in [
        ("chorus.kick", Code::AmbiguousPath),
        ("bridge.drums", Code::UnknownName),
        ("bridge.drums.kick", Code::UnknownName),
        ("drums.nope", Code::UnknownName),
        ("chorus.drums.nope", Code::UnknownName),
        ("chorus.nope.kick", Code::UnknownName),
    ] {
        refused(&mut cp, &format!("{name} gain=0.3"), code);
        refused(&mut cp, &format!("mute {name}"), code);
    }
}

// ---- 3. tempo ----

/// What a voice in each `drums` hears after each line, in bpm.
fn tempos(kit: &[&str], who: &str, steps: &[(&str, f32, f32)]) {
    let lines = [VERSE, CHORUS, "verse on 124b", "chorus on 140b"];
    let go = |lines: Vec<String>, line: &dyn Fn(&str) -> String| {
        let mut r = rig_with(vec![click()], &strs(&lines));
        r.line("start verse chorus");
        for (said, verse, chorus) in steps {
            if !said.is_empty() {
                r.line(&line(said));
            }
            r.run(300);
            agreed(&r);
            for (g, want) in [("verse", verse), ("chorus", chorus)] {
                let v = voice(&r.cp, &format!("{g}/drums/{who}"));
                let got = r.bpm(r.cp.engine_state.voices[&v].tempo);
                assert!((got - want).abs() < 0.01, "{said}: {g} at {got}");
            }
        }
        r
    };
    let want = go(hand(HEARD, kit, &lines), &by_hand);
    let got = go(twin(HEARD, kit, &lines), &str::to_string);
    same_shape(&got.cp, &want.cp, &format!("{kit:?}"));
}

#[test]
fn each_plays_at_the_tempo_its_group_or_its_own_clock_gives() {
    let steady = STEADY[0];
    tempos(
        &[steady],
        "kick",
        &[
            ("", 124.0, 140.0),
            ("chorus on 150b", 124.0, 150.0),
            ("drums on 110b", 110.0, 110.0),
            ("chorus.drums on 80b", 110.0, 80.0),
            ("kick on 70b", 70.0, 70.0),
            ("chorus.drums.kick follow=group", 70.0, 80.0),
            ("kick follow=group", 110.0, 80.0),
            ("drums follow=group", 124.0, 150.0),
        ],
    );
    // with a clock of its own, private or shared: the plan's lines
    for on in ["on 93b", "on s"] {
        let own = steady.replace("<>", &format!("<> {on}"));
        let clock = "clock s 93b";
        for (first, second) in [
            (("drums follow=group", 124.0, 140.0), 93.0),
            (("chorus.drums follow=group", 93.0, 140.0), 93.0),
        ] {
            // (made twice by hand, which changes nothing)
            tempos(
                &[clock, &own],
                "hat",
                &[
                    ("", 93.0, 93.0),
                    first,
                    ("drums follow=own", second, second),
                    ("verse.drums follow=chorus", 140.0, 93.0),
                    ("verse.drums follow=own", 93.0, 93.0),
                    ("chorus.drums on 100b", 93.0, 100.0),
                    ("verse.drums on 50b", 50.0, 100.0),
                ],
            );
        }
    }
}

#[test]
fn both_are_heard_at_their_tempo() {
    let kit = |on: &str| format!("group <> {on} {{ voice kick from \"click\" gain=0.4 }}");
    let seq = "<>.kick { seq s 1 2 3 4 }";
    let lines = [VERSE, CHORUS, "chorus gain=0.25", "bass pad gain=0"];
    let start = (0, "start verse chorus");
    // 0.2 in `verse` and 0.05 in `chorus`
    heard(&[&kit(""), seq], &lines, &[start], 7000, |out| {
        near(&notes(out, 0.25), &[0, 3000, 6000]);
        near(&notes(out, 0.2), &[1000, 2000, 4000, 5000]);
        near(&notes(out, 0.05), &[1500, 4500]);
    });
    let own = kit("on 700f");
    heard(&[&own, seq], &lines, &[start], 3000, |out| {
        near(&notes(out, 0.25), &[0, 700, 1400, 2100, 2800]);
    });
    let steps = [(0, "chorus.drums follow=group"), start];
    heard(&[&own, seq], &lines, &steps, 3300, |out| {
        near(&notes(out, 0.2), &[700, 1400, 2100, 2800]);
        near(&notes(out, 0.05), &[1500, 3000]);
    });
}

// ---- 4. what is connected ----

#[test]
fn what_is_connected_inside_stays_inside() {
    let kit = [
        KIT,
        &[
            "<> { group room# { reverb r } }",
            "<>.hat { comp c sidechain=<>.kick; send near to=<>.room#; send far to=hall }",
            "<>.kick { seq t 2 | trig <>.hat, melo <>.hat 60 64; comp k sidechain=<> }",
            "<> { seq y 2 | trig <>.kick, trig ride; comp m sidechain=bass }",
            "<>.kick { seq u 4 | trig <>.room#, trig bass }",
        ],
    ]
    .concat();
    // each way that one of them can listen to another or to something outside
    let outside = ["group hall { reverb r }", "voice ride from \"hat\""];
    for clock in [
        "<>.hat on <>.kick",
        "<>.hat follow=<>.kick",
        "<>.room# follow=<>.hat",
        "<> follow=bass",
        "<>.kick follow=hall",
        "<>.kick on bass",
    ] {
        let kit = [&outside, &kit[..], &[clock]].concat();
        // (`outside` is said twice by hand, which changes nothing)
        let want = made_by_hand(&kit, BOTH);
        let cp = made(&kit, BOTH);
        same_shape(&cp, &want, clock);
        same_shape(&reloaded(&cp), &want, &format!("{clock}, loaded"));
    }
}

#[test]
fn it_ducks_and_sends_and_triggers_in_its_own_group() {
    // each `hat` ducks under the `kick` beside it, which isn't heard itself
    let ducks = [
        "group <> { voice kick from \"buzz\" gain=0; voice hat from \"dc\" gain=0.2 }",
        "<>.hat { comp c thresh=-50db ratio=20 attack=1ms sidechain=<>.kick tap=pre }",
    ];
    let steps = [
        (0, "start verse chorus"),
        (20_000, "stop chorus.drums.kick"),
        (60_000, "stop verse.drums.kick and start chorus.drums.kick"),
        (100_000, "stop kick"),
    ];
    let lines = [VERSE, CHORUS, "chorus.drums gain=0.5", "bass pad gain=0"];
    heard(&ducks, &lines, &steps, 140_000, |out| {
        // 0.1 and 0.05 of `hat`, and what is left of either
        let hats = [out[19_999], out[59_999], out[99_999], out[139_999]];
        close(hats[3], 0.15, "neither ducks");
        assert!(hats[0] < 0.03, "{hats:?}: both duck");
        within(hats[1], 0.05, 0.07);
        within(hats[2], 0.1, 0.12);
    });
    // `hat` sends to a group beside it and to one outside
    let sends = [
        "group hall on c",
        STEADY[0],
        "<> { group room# }",
        "<>.hat { send near to=<>.room# level=1; send far to=hall level=1 }",
        "start hall",
    ];
    levels(
        &sends,
        &[VERSE, CHORUS, "bass pad gain=0"],
        &[
            // `kick`, and `hat` three times
            ("start verse", 0.5),
            ("start chorus", 1.0),
            ("chorus.drums.room gain=0", 0.9),
            ("hall gain=0.5", 0.8),
            ("mute verse.drums", 0.35),
            ("mute hall", 0.3),
        ],
    );
    // `kick` plays `hat` on 2 and `bass` on 3, and is itself silent
    let kit = [
        "group <> { voice kick from \"dc\" gain=0; voice hat from \"click\" gain=0.4 }",
        "<>.kick { seq s 2 | trig <>.hat }",
    ];
    let steps = [
        (0, "start verse chorus"),
        (3200, "pause verse.drums.kick.s"),
        (7000, "stop chorus"),
    ];
    let lines = [
        "voice tom from \"click\" on c gain=0.1",
        "start tom",
        "drums.kick { seq t 3 | trig tom }",
        VERSE,
        CHORUS,
        "chorus gain=0.5",
        "bass pad gain=0",
    ];
    heard(&kit, &lines, &steps, 9500, |out| {
        near(&notes(out, 0.2), &[1000]);
        near(&notes(out, 0.1), &[1500]);
        // `tom` itself, and then from both
        near(&notes(out, 0.05), &[0, 2000, 3000, 6000]);
    });
}

#[test]
fn one_that_follows_a_voice_inside_goes_with_its_own() {
    for word in ["on ", "follow="] {
        let link = format!("<>.hat {word}<>.kick");
        let kit = [STEADY[0], "<>.kick on 110b", &link];
        tempos(
            &kit,
            "hat",
            &[
                ("", 110.0, 110.0),
                ("chorus.drums.kick on 80b", 110.0, 80.0),
                ("verse.drums.kick on 90b", 90.0, 80.0),
                ("kick on 100b", 100.0, 100.0),
                ("chorus.drums.kick follow=group", 100.0, 140.0),
            ],
        );
        // one outside is the same for both
        let link = format!("<>.hat {word}bass");
        tempos(
            &["bass on 60b", STEADY[0], &link],
            "hat",
            &[("", 60.0, 60.0), ("bass on 75b", 75.0, 75.0)],
        );
    }
}

// ---- 5. taking it out ----

#[test]
fn ungroup_or_remove_of_one_leaves_the_other_as_it_was() {
    let alone = "group chorus on e { pad }";
    let never = made(KIT, &[VERSE, alone]);
    for how in ["ungroup chorus.drums", "remove chorus.drums"] {
        let mut cp = both(&[]);
        let first = (group(&cp, "verse/drums"), voice(&cp, "verse/drums/kick"));
        said(&mut cp, how);
        same_shape(&cp, &never, how);
        same_shape(&reloaded(&cp), &never, how);
        let now = (group(&cp, "verse/drums"), voice(&cp, "verse/drums/kick"));
        assert_eq!(now, first, "{how}");
        // it can go in again
        said(&mut cp, "chorus { drums }");
        same_shape(&cp, &both(&[]), how);
        // heard
        let steps = [
            (0, "start verse chorus"),
            (4300, how),
            (6100, "kick gain=0.1"),
        ];
        heard(UNEVEN, BOTH, &steps, 9000, |_| {});
    }
    // the group around one goes
    for (how, by, bass) in [
        ("remove verse", "remove verse", false),
        ("ungroup verse", "remove one and ungroup verse", true),
    ] {
        let mut cp = made(KIT, &[VERSE, CHORUS, how]);
        same_shape(&cp, &made_by_hand(KIT, &[VERSE, CHORUS, by]), how);
        assert_eq!(there(&cp, "bass"), bass, "{how}");
        said(&mut cp, "drums gain=0.3");
        assert_eq!(group_gain(&cp, "chorus/drums"), 0.3, "{how}");
    }
}

#[test]
fn the_last_one_stays_in_no_group() {
    let changes = ["chorus.drums gain=0.3", "chorus.drums.kick.lo cutoff=300"];
    let mut cp = both(&changes);
    let last = group(&cp, "chorus/drums");
    said(&mut cp, "ungroup verse.drums");
    assert_eq!(group(&cp, "chorus/drums"), last);
    said(&mut cp, "ungroup chorus.drums");
    assert_eq!(group(&cp, "drums"), last);
    assert_eq!(group_gain(&cp, "drums"), 0.3);
    let alone = ["group verse on c { bass }", "group chorus on e { pad }"];
    let want = [&alone[..], &["drums gain=0.3", "drums.kick.lo cutoff=300"]];
    same_shape(&cp, &made(KIT, &want.concat()), "both out");
    // none is left
    let mut cp = both(&[]);
    said(&mut cp, "remove drums");
    let want = made_with(&[AROUND, &alone].concat());
    same_shape(&cp, &want, "remove drums");
    assert!(!has_group(&cp, "drums"));
    let mut r = rig(&strs(&twin(HEARD, STEADY, BOTH)));
    r.line("start verse chorus");
    close(r.run(600)[599], 0.67, "before");
    r.line("remove drums");
    close(r.run(600)[599], 0.07, "after");
    agreed(&r);
}

#[test]
fn ungroup_of_the_name_dissolves_all_of_them() {
    let mut cp = both(&["chorus.drums.kick gain=0.1", "ungroup drums"]);
    assert!(!has_group(&cp, "drums"));
    assert_eq!(gain_of(&cp, "verse/kick"), 0.4);
    assert_eq!(gain_of(&cp, "chorus/kick"), 0.1);
    assert_eq!(cp.engine_state.voices.len(), 6);
    said(&mut cp, "chorus.kick gain=0.2 and hat gain=0.3");
    assert_eq!(gain_of(&cp, "chorus/kick"), 0.2);
    assert_eq!(gain_of(&cp, "chorus/hat"), 0.3);
    // they go on
    levels(
        STEADY,
        &[VERSE, CHORUS, "chorus gain=0.1"],
        &[
            ("start verse chorus", 0.382),
            ("ungroup drums", 0.382),
            ("stop verse.kick", 0.182),
            ("stop chorus", 0.15),
        ],
    );
    let mut cp = both(&["chorus.drums { voice rim from \"snare\" }"]);
    said(&mut cp, "ungroup all");
    assert!(cp.engine_state.groups.is_empty());
    let mut names: Vec<_> = cp.engine_state.voices.values().map(|v| &*v.name).collect();
    names.sort_unstable();
    assert_eq!(names, ["bass", "hat", "kick", "pad", "rim"]);
    reloaded(&cp);
}

#[test]
fn out_of_a_group_in_another_it_goes_one_out() {
    let song = "group song on c { chorus }";
    let quiet = "chorus.drums gain=0.3";
    let want = made_by_hand(KIT, &[VERSE, CHORUS, song, quiet, "ungroup chorus.two"]);
    let mut cp = both(&[song, quiet]);
    let id = group(&cp, "song/chorus/drums");
    said(&mut cp, "ungroup chorus.drums");
    assert_eq!(group(&cp, "song/drums"), id);
    same_shape(&cp, &want, "in song");
    same_shape(&reloaded(&cp), &want, "in song, loaded");
    // `song` has one itself: that one stays, and the other ends
    let song = "group song on c { chorus; verse.drums }";
    let want = made(KIT, &[VERSE, "group chorus on e { pad }", song]);
    let mut cp = made(KIT, &[VERSE, CHORUS, song, quiet]);
    let id = group(&cp, "song/drums");
    said(&mut cp, "ungroup chorus.drums");
    assert_eq!(group(&cp, "song/drums"), id);
    same_shape(&cp, &want, "song has one");
    // it plays on, no longer a tenth as loud
    let lines = [
        VERSE,
        CHORUS,
        "chorus gain=0.1",
        "group song on c { chorus }",
    ];
    let mut r = rig(&strs(&twin(HEARD, STEADY, &lines)));
    for (line, want) in [
        ("start verse song", 0.382),
        ("ungroup chorus.drums", 0.652),
        ("stop song", 0.35),
    ] {
        r.line(line);
        close(r.run(600)[599], want, line);
        agreed(&r);
    }
}

#[test]
fn a_voice_on_the_clock_of_one_that_goes_keeps_its_tempo() {
    let kit = ["group <> on 93b { voice kick from \"kick\" }"];
    let lines = [VERSE, CHORUS, "voice ride from \"hat\" on chorus.drums"];
    let bpm = |cp: &CmdProcessor| {
        let es = &cp.engine_state;
        es.tempos[&es.voices[&voice(cp, "ride")].tempo].interval
    };
    let check = |mut cp: CmdProcessor| {
        assert_eq!(bpm(&cp), 93.0);
        said(&mut cp, "chorus.drums on 80b");
        assert_eq!(bpm(&cp), 80.0);
        said(&mut cp, "remove chorus");
        let mut again = reloaded(&cp);
        for cp in [&mut cp, &mut again] {
            assert_eq!(bpm(cp), 80.0);
            // it isn't on the clock of the one that is left
            said(cp, "verse.drums on 50b");
            assert_eq!(bpm(cp), 80.0);
        }
    };
    check(made(&kit, &lines));
}

// ---- 6. where only one can be meant ----

#[test]
fn it_asks_which_one_and_says_both_names() {
    for (line, name) in [
        ("bass { comp c sidechain=<> }", "drums"),
        ("bass { send a to=<> }", "drums"),
        ("bass on <>", "drums"),
        ("bass follow=<>", "drums"),
        ("buffer b from=<>", "drums"),
        ("bass { comp c sidechain=<> }", "drums.kick"),
        ("bass on <>", "drums.kick"),
        ("buffer b from=<>", "drums.kick"),
    ] {
        let paths = ["verse", "chorus"].map(|g| format!("{g}.{name}"));
        // the name of a voice alone is as unclear
        for short in [name, name.trim_start_matches("drums.")] {
            let mut cp = both(&[]);
            let asked = line.replace("<>", short);
            let words = paths.each_ref().map(|p| p.as_str());
            refused_with(&mut cp, &asked, Code::AmbiguousPath, &words);
            if short == "drums" {
                let text = "'drums' is in verse and chorus: say verse.drums or chorus.drums";
                refused_with(&mut cp, &asked, Code::AmbiguousPath, &[text]);
            }
            // with one left there is nothing to ask
            said(&mut cp, "remove verse.drums");
            said(&mut cp, &asked);
            reloaded(&cp);
        }
        for path in &paths {
            both(&[&line.replace("<>", path)]);
        }
    }
}

// ---- 7. in itself ----

#[test]
fn a_group_inside_itself_is_still_an_error() {
    let kit = [KIT, &["<> { group tops# { voice ride from \"hat\" } }"]].concat();
    let inside = [
        "drums { drums }",
        "drums { verse }",
        "tops { drums }",
        "tops { verse }",
        "drums.tops { verse.drums }",
    ];
    let mut cp = made(&kit, &[VERSE]);
    for line in inside {
        refused(&mut cp, line, Code::WrongType);
    }
    let mut cp = made(&kit, BOTH);
    for line in [
        "drums { verse }",
        "tops { verse }",
        "chorus.drums { chorus }",
        "chorus.drums { chorus.drums }",
        "chorus.drums.tops { chorus.drums }",
        "chorus.drums.tops { chorus }",
    ] {
        refused(&mut cp, line, Code::WrongType);
    }
}

// ---- limits, and lines that fail ----

#[test]
fn past_a_limit_the_whole_line_is_refused() {
    let list = |n: usize, each: &dyn Fn(usize) -> String| -> String {
        (0..n).map(each).collect::<Vec<_>>().join("; ")
    };
    // 128 voices, and 31 groups: twice, with what is around, it is just full
    let voices = list(128, &|i| format!("voice v{i} from \"kick\""));
    let groups = list(30, &|i| format!("group g{i} {{ }}"));
    let limits = Limits::default();
    assert_eq!((limits.voices, limits.groups), (256, 64));
    for (inside, extra, full) in [
        (voices, "voice more from \"hat\"", (256, 4)),
        (groups, "group more { }", (0, 64)),
    ] {
        let mut cp = made_with(&["group verse { }", "group chorus gain=0.5 { }"]);
        for line in [
            &*format!("group drums {{ {inside} }}"),
            "verse { drums }",
            extra,
        ] {
            said(&mut cp, line);
        }
        for line in [
            "chorus { drums }",
            "chorus gain=0.2 and chorus { drums }",
            "chorus { voice other from \"hat\"; drums }",
            "group third { drums }",
        ] {
            refused(&mut cp, line, Code::LimitReached);
        }
        said(&mut cp, "remove more");
        said(&mut cp, "chorus { drums }");
        let es = &cp.engine_state;
        assert_eq!((es.voices.len(), es.groups.len()), full);
        refused(&mut cp, "group third { verse.drums }", Code::LimitReached);
        reloaded(&cp);
    }
}

#[test]
fn a_line_that_fails_leaves_everything_as_it_was() {
    let alone = [VERSE, "group chorus on e { pad }"];
    let mut r = rig(&strs(&twin(HEARD, STEADY, &alone)));
    r.line("start verse chorus");
    let before = shape(&r.cp);
    for (line, code) in [
        ("chorus { drums; nope }", Code::UnknownName),
        ("chorus { drums } and nope gain=1", Code::UnknownName),
        (
            "chorus { drums } and chorus.drums.nope gain=1",
            Code::UnknownName,
        ),
        ("group new { drums } and new.drums { new }", Code::WrongType),
        ("wait 1 by c then chorus { drums; nope }", Code::UnknownName),
    ] {
        refused(&mut r.cp, line, code);
        assert_eq!(shape(&r.cp), before, "{line}");
        close(r.run(700)[699], 0.37, line);
        agreed(&r);
    }
    r.line("chorus { drums }");
    r.line("start chorus");
    close(r.run(600)[599], 0.67, "then it goes in");
    agreed(&r);
    // with two of them
    let before = shape(&r.cp);
    for (line, code) in [
        (
            "drums gain=0.1 and chorus.drums.nope gain=1",
            Code::UnknownName,
        ),
        (
            "remove chorus.drums and chorus.drums gain=1",
            Code::UnknownName,
        ),
        ("ungroup drums and bass on nope", Code::UnknownName),
    ] {
        refused(&mut r.cp, line, code);
        assert_eq!(shape(&r.cp), before, "{line}");
        close(r.run(700)[699], 0.67, line);
        agreed(&r);
    }
}

// ---- deeper, a third place, and nothing in it ----

/// `drums` in `verse`, `chorus` and `bridge`, with a group in it, and the first
/// two in `song`.
#[test]
fn a_group_in_it_goes_along_to_three_places() {
    let kit = |name: &str, tops: &str| {
        let kick = "voice kick from \"dc\" gain=0.4";
        let hat = "voice hat from \"dc\" gain=0.4";
        format!("group {name} {{ {kick}; group {tops} gain=0.5 {{ {hat} }} }}")
    };
    // 0.2 of `kick` and 0.1 of `hat` in each
    let by = [
        &kit("one", "tops"),
        &kit("two", "tops2"),
        &kit("three", "tops3"),
        "group verse on c { one }",
        "group chorus on c gain=0.1 { two }",
        "group song on c { verse; chorus }",
        "group bridge on c gain=0.01 { three }",
    ];
    let typed = [
        &kit("drums", "tops"),
        "group verse on c { drums }",
        "group chorus on c gain=0.1 { drums }",
        "group song on c { verse; chorus }",
        "group bridge on c gain=0.01 { chorus.drums }",
    ];
    let steps = [
        ("start song", "start song", 0.33),
        ("start bridge", "start bridge", 0.333),
        (
            "tops gain=1",
            "tops gain=1 and tops2 gain=1 and tops3 gain=1",
            0.444,
        ),
        ("chorus.drums.tops gain=0.5", "tops2 gain=0.5", 0.434),
        (
            "song.chorus.drums.tops.hat gain=0.2",
            "tops2.hat gain=0.2",
            0.429,
        ),
        ("bridge.drums.tops.hat gain=0", "tops3.hat gain=0", 0.427),
        ("hat gain=0.2", "hat gain=0.2", 0.328),
        ("stop drums", "stop one two three", 0.0),
        ("start drums", "start one two three", 0.328),
        ("mute verse.drums.tops", "mute tops", 0.228),
        // (out of `drums`, into `chorus`)
        ("ungroup chorus.drums.tops", "ungroup two.tops2", 0.228),
        ("remove song.verse.drums", "remove one", 0.028),
        ("remove drums", "remove two three", 0.005),
        ("remove chorus.tops", "remove tops2", 0.0),
    ];
    let mut by = rig(&by);
    let mut hand = Vec::new();
    for (_, line, want) in &steps {
        by.line(line);
        close(by.run(600)[599], *want, line);
        agreed(&by);
        hand.push(shape(&by.cp));
    }
    let mut r = rig(&typed);
    for ((line, _, want), hand) in steps.iter().zip(&hand) {
        r.line(line);
        close(r.run(600)[599], *want, line);
        agreed(&r);
        assert_eq!(shape(&r.cp), *hand, "{line}");
    }
}

#[test]
fn a_group_around_one_can_be_in_two_places_as_well() {
    let mut cp = both(&["group song { verse; chorus }", "group set { verse }"]);
    let kicks = [
        "song/verse/drums/kick",
        "song/chorus/drums/kick",
        "set/verse/drums/kick",
    ];
    let gains = |cp: &CmdProcessor| kicks.map(|k| gain_of(cp, k));
    for (line, want) in [
        ("kick gain=0.1", [0.1, 0.1, 0.1]),
        ("set.verse.drums.kick gain=0.2", [0.1, 0.1, 0.2]),
        ("chorus.drums.kick gain=0.3", [0.1, 0.3, 0.2]),
        ("verse.drums.kick gain=0.4", [0.4, 0.3, 0.4]),
        ("song.verse.drums.kick gain=0.5", [0.5, 0.3, 0.4]),
    ] {
        said(&mut cp, line);
        assert_eq!(gains(&cp), want, "{line}");
        same_shape(&reloaded(&cp), &cp, line);
    }
    assert_eq!(cp.engine_state.voices.len(), 9);
    said(&mut cp, "remove set.verse");
    assert_eq!(cp.engine_state.voices.len(), 6);
    assert_eq!(gain_of(&cp, kicks[0]), 0.5);
}

#[test]
fn a_group_with_nothing_in_it_can_be_in_two() {
    both_of(&["group <> { }"], &["chorus.drums gain=0.3"]);
    let echo = "group <> gain=0.7 { delay d time=0.5b; reverb r }";
    both_of(
        &[echo],
        &["chorus.drums.d fb=0.2", "bass { send a to=verse.drums }"],
    );
    // `bass` sends to one of them, as much as it plays
    levels(
        &["group <> { }"],
        &[VERSE, CHORUS, "pad gain=0"],
        &[
            ("start verse chorus", 0.05),
            ("bass { send a to=chorus.drums level=1 }", 0.1),
            ("verse.drums gain=0", 0.1),
            ("chorus.drums gain=0.5", 0.075),
            ("bass.a to=verse.drums", 0.05),
            ("drums gain=1", 0.1),
        ],
    );
}

/// `both`, with another `kit`.
fn both_of(kit: &[&str], lines: &[&str]) {
    let lines = [BOTH, lines].concat();
    let cp = made(kit, &lines);
    same_shape(&cp, &made_by_hand(kit, &lines), &format!("{lines:?}"));
    same_shape(&reloaded(&cp), &cp, &format!("{lines:?}, loaded"));
}

// ---- state ----

#[test]
fn state_loads_back_when_the_two_are_different() {
    // (`both` compares what is loaded with what was there)
    for lines in [
        &["remove chorus.drums.hat", "remove chorus.drums.d"][..],
        &["remove verse.drums.kick", "verse.drums { crush c bits=5 }"],
        &[
            "chorus.drums { voice rim from \"snare\" }",
            "remove chorus.drums.kick",
        ],
        &[
            "remove verse.drums.kick.lo",
            "chorus.drums.kick.s 1 | trig bass",
        ],
        &["chorus.drums on 90b", "verse.drums follow=group"],
        &[
            "drums on 93b",
            "chorus.drums follow=group",
            "bass follow=chorus.drums",
        ],
        &[
            "mute chorus.drums",
            "mute verse.drums.hat",
            "stop chorus.drums.d",
        ],
        &["bass { comp c sidechain=chorus.drums; send a to=verse.drums }"],
        &["seq p on c 1 2 | trig chorus.drums.kick, trig verse.drums"],
        &["buffer b from=chorus.drums", "voice re from b"],
        &["remove verse.drums.hat", "remove verse.drums.kick"],
    ] {
        let cp = both(lines);
        // and the names reach what they did
        let mut again = reloaded(&cp);
        let more = "drums gain=0.35 and chorus gain=0.6";
        said(&mut again, more);
        same_shape(&again, &both(&[lines, &[more]].concat()), more);
    }
    // of one of them, and of all
    let cp = both(&["chorus.drums gain=0.3"]);
    let has = |name: &str| {
        let text = state_of(&cp, name);
        [text.contains("gain=0.8"), text.contains("gain=0.3")]
    };
    assert_eq!(has("verse.drums"), [true, false]);
    assert_eq!(has("chorus.drums"), [false, true]);
    assert_eq!(has("drums"), [true, true]);
}

#[test]
fn a_script_plays_as_the_lines_typed() {
    // the plan's example
    let script = |kits: &str, first: &str, second: &str, last: &str| {
        format!(
            "voice bass from \"dc\" gain=0.1\n\
             voice pad from \"dc\" gain=0.04\n\
             {kits}\n\
             group verse on 2400b {{ {first}; bass }}\n\
             group chorus on 2700b {{ {second}; pad }}     # drums again\n\
             start verse chorus\n\
             wait 2 by c\n\
             {last}\n\
             wait 1 by c\n\
             stop verse\n"
        )
    };
    let kit = |name: &str| {
        let voice = |v, seq| format!("voice {v} from \"buzz\" gain=0.4 {{ seq s {seq} }}");
        let (kick, hat) = (voice("kick", "1 3"), voice("hat", "2 2.5 4"));
        format!("group {name} {{\n  {kick}\n  {hat}\n}}")
    };
    let play = |text: &str| {
        let mut r = rig_with(vec![buzz()], &[]);
        r.script(text);
        let out = r.run(6000);
        agreed(&r);
        assert!(r.log.is_empty(), "{:?}", r.log);
        (out, r)
    };
    let last = "drums gain=0.5 and chorus.drums.kick gain=0.1";
    let kits = [kit("one"), kit("two")].join("\n");
    let (want, by) = play(&script(&kits, "one", "two", &by_hand(last)));
    let (got, r) = play(&script(&kit("drums"), "drums", "drums", last));
    alike(&got, &want, "the script");
    same_shape(&r.cp, &by.cp, "the script");
}

// ---- lines that wait ----

#[test]
fn a_waiting_line_puts_it_in_a_second_group() {
    let alone = [VERSE, "group chorus on e { pad }", "start verse chorus"];
    let put = "chorus { drums }";
    for steps in [
        // (`then start`: what goes in isn't playing there)
        &[(0, "wait 2 by c then chorus { drums } then start chorus")][..],
        &[
            (0, "wait 2 by c then chorus { drums } then start chorus"),
            (0, "wait 4 by c then chorus.drums gain=0.3"),
            (0, "wait 6 by c then drums.kick gain=0.1"),
        ],
        &[
            (0, "wait 2 by c then chorus { drums } then start chorus"),
            (0, "wait 4 by c then remove chorus.drums"),
        ],
        &[
            (0, "wait 2 by c then chorus { drums } then start chorus"),
            (4000, "chorus.drums.hat gain=0.1"),
            (5000, "ungroup chorus.drums"),
        ],
        &[(
            0,
            "chorus gain=0.5 over 2b then chorus { drums } then start chorus",
        )],
    ] {
        heard(UNEVEN, &alone, steps, 9000, |_| {});
    }
    // not there before, and there after
    let mut r = rig(&strs(&twin(HEARD, STEADY, &alone)));
    r.line(&format!("wait 2 by c then {put} then start chorus"));
    close(*r.run_to(1900).last().unwrap(), 0.37, "before");
    close(*r.run_to(3000).last().unwrap(), 0.67, "after");
    agreed(&r);
    close(*r.run_to(3500).last().unwrap(), 0.67, "and on");
    same_shape(
        &r.cp,
        &rig(&strs(&twin(
            HEARD,
            STEADY,
            &[&alone[..], &[put, "start chorus"]].concat(),
        )))
        .cp,
        "as typed",
    );
}

#[test]
fn a_waiting_line_that_names_both_or_one() {
    let lines = [VERSE, CHORUS, "start verse chorus"];
    for steps in [
        &[(0, "wait 2 by c then drums gain=0.3")][..],
        &[(0, "wait 2 by c then chorus.drums gain=0.3")],
        &[(0, "wait 2 by c then chorus.drums.kick.lo cutoff=300")],
        &[(0, "wait 2 by c then kick gain=0.1")],
        &[(0, "wait 2 by c then ungroup chorus.drums")],
        &[(0, "wait 2 by c then ungroup drums")],
        &[(0, "wait 2 by c then remove drums")],
        &[
            (0, "wait 2 by c then stop verse.drums"),
            (0, "wait 4 by c then start drums"),
        ],
        &[(
            0,
            "chorus.drums gain=0 over 2b then remove chorus.drums then verse.drums gain=0.5",
        )],
        &[
            (0, "wait 2 by c then chorus.drums gain=0.2"),
            (0, "wait 4 by c then remove chorus.drums"),
            (3000, "drums gain=0.6"),
        ],
        // one of them is gone when it would run
        &[
            (0, "wait 3 by c then chorus.drums gain=0.3"),
            (1500, "remove chorus.drums"),
        ],
    ] {
        heard(UNEVEN, &lines, steps, 9000, |_| {});
    }
}

/// `STEADY` with a group in it, whose `ride` sounds at 0.05.
const INNER: &[&str] = &[
    STEADY[0],
    "<> { group inner# { voice ride from \"dc\" gain=0.1 } }",
];

/// Types `first` and `then` as lines that wait, and at once: the same is left,
/// and none is dropped.
fn waits_as_typed(lines: &[&str], first: &str, then: &str, level: f32) -> CmdProcessor {
    let lines = twin(HEARD, INNER, &[lines, &["start verse chorus"]].concat());
    let mut typed = rig(&strs(&lines));
    typed.line(first);
    typed.line(then);
    close(typed.run(600)[599], level, "typed");
    agreed(&typed);
    let mut r = rig(&strs(&lines));
    r.line(&format!("wait 2 by c then {first}"));
    r.line(&format!("wait 4 by c then {then}"));
    close(*r.run_to(6000).last().unwrap(), level, "waited");
    let told = all_told(&mut r);
    assert!(!told.contains("W103"), "{first}, {then}: {told}");
    agreed(&r);
    same_shape(&r.cp, &typed.cp, &format!("{first}, {then}"));
    r.cp
}

#[test]
fn two_waiting_lines_that_dissolve_groups_both_run() {
    let (first, then) = ("ungroup inner", "ungroup all");
    // in one place, and in two: one of each is left
    for chorus in ["group chorus on e { pad }", CHORUS] {
        let cp = waits_as_typed(&[VERSE, chorus], first, then, 0.42);
        assert!(cp.engine_state.groups.is_empty(), "{chorus}");
        assert_eq!(cp.engine_state.voices.len(), 5, "{chorus}");
    }
}

#[test]
fn a_waiting_copy_is_of_what_an_earlier_waiting_line_left() {
    let lines = [VERSE, "group chorus on e { pad }"];
    let put = "chorus { drums } then start chorus";
    let cp = waits_as_typed(&lines, "ungroup inner", put, 0.77);
    assert!(!has_group(&cp, "inner"));
    for at in ["verse/drums/ride", "chorus/drums/ride"] {
        assert_eq!(gain_of(&cp, at), 0.1);
    }
}

// ---- playing, and rolls ----

#[test]
fn start_stop_and_mute_reach_all_or_one() {
    let lines = [VERSE, CHORUS, "chorus gain=0.1"];
    // 0.3 and 0.05 in `verse`, a tenth of 0.3 and 0.02 in `chorus`
    levels(
        STEADY,
        &lines,
        &[
            ("start verse", 0.35),
            ("start chorus", 0.382),
            ("stop drums", 0.052),
            ("start drums", 0.382),
            ("stop chorus.drums", 0.352),
            ("start chorus.drums", 0.382),
            ("mute drums", 0.052),
            ("unmute verse.drums", 0.352),
            ("unmute drums", 0.382),
            ("stop drums.kick", 0.162),
            ("start kick", 0.382),
            ("mute chorus.drums.kick", 0.362),
            ("unmute kick", 0.382),
            ("pause drums", 0.052),
            ("resume chorus.drums", 0.082),
            ("resume drums", 0.382),
            ("cut drums", 0.052),
            ("start drums", 0.382),
            ("stop verse", 0.032),
            ("start verse", 0.382),
            ("stop all", 0.0),
            ("start all", 0.382),
        ],
    );
    // silent in both, and it says what to start
    let text = said(&mut both(&[]), "start drums");
    for want in ["W113", "drums", "verse", "chorus"] {
        assert!(text.contains(want), "{text}");
    }
}

#[test]
fn reroll_reaches_all_or_one() {
    let rolled = "= roll(0.1, 0.9)";
    let lines = [
        &format!("drums gain=0.05 {rolled}"),
        &format!("kick gain=0.05 {rolled}"),
        "drums.kick.lo cutoff=800 = roll(2000, 3000)",
    ];
    let gains = |cp: &CmdProcessor| {
        let of = |g: &str| {
            let drums = group_gain(cp, &format!("{g}/drums"));
            [drums, gain_of(cp, &format!("{g}/drums/kick"))]
        };
        [of("verse"), of("chorus")]
    };
    let drawn = |g: [f32; 2]| g.iter().for_each(|g| within(*g, 0.1, 0.9));
    for (line, verse, chorus) in [
        ("reroll drums", true, true),
        ("reroll chorus.drums", false, true),
        ("reroll verse.drums", true, false),
        ("reroll chorus", false, true),
        ("reroll", true, true),
    ] {
        let mut cp = both(&lines);
        assert_eq!(gains(&cp), [[0.05; 2]; 2]);
        said(&mut cp, line);
        for (now, new) in gains(&cp).into_iter().zip([verse, chorus]) {
            match new {
                true => drawn(now),
                false => assert_eq!(now, [0.05; 2], "{line}"),
            }
        }
        same_shape(&reloaded(&cp), &cp, line);
    }
    // of one voice
    let mut cp = both(&lines);
    said(&mut cp, "reroll chorus.drums.kick");
    let [verse, chorus] = gains(&cp);
    assert_eq!((verse, chorus[0]), ([0.05; 2], 0.05));
    within(chorus[1], 0.1, 0.9);
    // one value for both, as with a voice in two
    let mut cp = both(&[]);
    for line in ["drums gain=roll(0.1, 0.4)", "reroll drums"] {
        said(&mut cp, line);
        let [verse, chorus] = gains(&cp);
        within(verse[0], 0.1, 0.4);
        assert_eq!(verse[0], chorus[0], "{line}");
    }
}

// ---- what must not change ----

#[test]
fn guard_a_group_in_one_group_is_as_it_was() {
    let alone = "group chorus on e { pad }";
    // the bare name is the path
    for line in [
        "<> gain=0.3",
        "<>.d mix=0.2",
        "<> on 100b",
        "<>.kick gain=0.1",
        "mute <>",
        "bass { comp c sidechain=<>; send a to=<> }",
        "pad on <>",
        "buffer b from=<>",
        "remove <>",
        // and it moves as it did
        "ungroup verse.drums and chorus { <> }",
        "ungroup verse.drums then chorus { drums }",
    ] {
        let run = |name| {
            let line = line.replace("<>", name);
            // (out of `verse` there is no such path)
            let line = line.replace("chorus { verse.drums", "chorus { drums");
            let cp = made(KIT, &[VERSE, alone, &line]);
            assert!(cp.engine_state.voices.len() <= 4, "{line}");
            reloaded(&cp);
            shape(&cp)
        };
        assert_eq!(run("drums"), run("verse.drums"), "{line}");
    }
    let text = state(&made(&["group <> { voice kick from \"kick\" }"], &[VERSE]));
    let want = "\
group verse on c {
  voice bass from \"bass\" gain=0.1
  group drums {
    voice kick from \"kick\"
  }
}";
    assert!(text.contains(want), "{text}");
    let steps = [
        (0, "start verse chorus"),
        (3100, "ungroup verse.drums and chorus { drums }"),
        (6200, "chorus.drums gain=0.4"),
    ];
    let steps = steps.map(|(at, l)| (at, l.to_string()));
    let lines = twin(HEARD, STEADY, &[VERSE, alone]);
    let out = play(&lines, &steps, 7000).out;
    for (at, want) in [(3000, 0.37), (6000, 0.37), (6999, 0.19)] {
        close(out[at], want, "it moves");
    }
}

#[test]
fn guard_a_voice_in_two_groups_is_as_it_was() {
    // in a flat group, and in one that is in another
    let mut r = rig(&[
        "voice stab from \"dc\" gain=0.4",
        "voice bass from \"dc\" gain=0.1",
        "group drums on c { stab }",
        "group verse on c { drums; bass }",
        "group dub on c { stab }",
        "start verse dub",
    ]);
    for (line, want) in [
        ("stab gain=0.2", 0.25),
        ("dub.stab gain=0.4", 0.35),
        ("verse.drums.stab gain=0", 0.25),
        ("drums.stab gain=0.6", 0.55),
        ("stop drums", 0.25),
        ("start stab", 0.25),
        ("start drums", 0.55),
        ("mute dub.stab", 0.35),
        ("unmute stab", 0.55),
        ("ungroup dub.stab", 0.35),
        ("dub { stab } and start dub", 0.65),
        ("ungroup drums", 0.65),
        ("remove stab", 0.05),
    ] {
        r.line(line);
        close(r.run(600)[599], want, line);
        agreed(&r);
    }
    assert_eq!(r.cp.engine_state.voices.len(), 1);
}
