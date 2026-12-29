//! GROUPSa's tests: a voice in several groups, and `ungroup` without the
//! click. Numbers in the section comments are the plan's ("How it works").
//!
//! Where it can, a test runs the line written out for each group first
//! (`drums.stab gain=0.3 and dub.stab gain=0.3`) and then the one with the
//! bare name, and wants the same.

use super::Code;
use super::reroll_tests::*;
use crate::audio_processing::commands::testing::*;
use crate::audio_processing::commands::{CmdProcessor, ProcOwner};
use crate::audio_processing::dsc_rand::set_session_seed;
use crate::audio_processing::engine::VoiceParam;
use crate::audio_processing::engine::arena::Limits;
use crate::audio_processing::test_util::pcm;
use crate::file_parsing::AudioFile;

// ---- helpers: the mirror ----

const STAB: &str = "voice stab from \"kick\" gain=0.5 { filter lo cutoff=1000; \
                    env amp decay=100ms; lfo vib to=pan depth=0.1; seq s 1 3 | trig }";
const DUB: &str = "group dub on 93b { stab; delay d time=0.75b }";

/// `stab` in `drums` and in `dub`.
const SHARED: &[&str] = &[
    STAB,
    "voice hat from \"hat\" { seq h 2 4 }",
    "group room { reverb r }",
    "group drums on 124b { stab; hat }",
    DUB,
];

/// `lines` after `SHARED`.
fn shared(lines: &[&str]) -> CmdProcessor {
    made_with(&[SHARED, lines].concat())
}

pub(super) fn there(cp: &CmdProcessor, voice: &str) -> bool {
    cp.engine_state.voice_id(voice).is_ok()
}

/// `short` leaves what `long`, the same written out, does.
fn same(short: &str, long: &str) {
    let mut cp = shared(&[]);
    let before = state(&cp);
    said(&mut cp, long);
    let want = state(&cp);
    assert_ne!(want, before, "'{long}' does nothing");
    assert_eq!(state(&shared(&[short])), want, "'{short}' is not '{long}'");
}

/// `line` with `<>` for each of the two, joined with `and`.
fn each(line: &str) -> String {
    ["drums.stab", "dub.stab"]
        .map(|v| line.replace("<>", v))
        .join(" and ")
}

/// `loads_back`; answers the session that was loaded.
pub(super) fn reloaded(cp: &CmdProcessor) -> CmdProcessor {
    loads_back(cp);
    let mut again = lang_processor();
    said(&mut again, &state(cp));
    again
}

fn gains(cp: &CmdProcessor) -> [f32; 2] {
    ["drums.stab", "dub.stab"].map(|v| mirror_gain(cp, v))
}

// ---- helpers: an engine that runs ----

/// `click` is one frame of 0.5.
pub(super) fn click() -> AudioFile {
    let mut samples = vec![0i16; 48_000];
    samples[0] = 16384;
    AudioFile::new("click", "wav", 48_000, 1, 16, pcm(&samples))
}

/// `stab`, a click at 0.4 in `drums` (1000 frames a beat) and at 0.1 in `dub`
/// (1500): what sounds is 0.2 and 0.05. Neither plays yet.
fn clicks(seq: &str) -> Rig {
    let stab = format!("voice stab from \"click\" gain=0.4 {{ {seq} }}");
    let lines = [
        &*stab,
        // before anything is on it: starting a clock starts all that is
        "clock e 1500f and start e",
        "group drums on c { stab }",
        "group dub on e { stab }",
        "drums.stab gain=0.4 and dub.stab gain=0.1",
    ];
    rig_with(vec![click()], &lines)
}

/// `stab`, a constant: 0.2 in `drums` and 0.05 in `dub`.
fn constants() -> Rig {
    rig(&[
        "voice stab from \"dc\" gain=0.4",
        "group drums on c { stab }",
        "group dub on c { stab }",
        "drums.stab gain=0.4 and dub.stab gain=0.1",
    ])
}

/// The frames of `out` that sound like `amp`.
fn hits(out: &[f32], amp: f32) -> Vec<usize> {
    let sounds = |i: &usize| (out[*i] - amp).abs() < 1e-3;
    (0..out.len()).filter(sounds).collect()
}

/// What sounds after `line` (once a mute's 5 ms are over).
pub(super) fn level(r: &mut Rig, line: &str) -> f32 {
    r.line(line);
    r.run(500)[499]
}

pub(super) fn close(got: f32, want: f32, what: &str) {
    assert!((got - want).abs() < 1e-3, "{what}: {got}, not {want}");
}

/// The mirror and the engine have the same voices, in the same groups, on the
/// same clocks, with the same gains and processes.
pub(super) fn agree(r: &Rig) {
    let (es, c) = (&r.cp.engine_state, &r.c);
    assert_eq!(c.voices.len(), es.voices.len(), "voices");
    for (id, v) in &es.voices {
        let voice = c.voices.get(id.index()).expect(&v.name);
        assert_eq!(voice.group, v.group, "{}'s group", v.name);
        assert_eq!(voice.state.tempo, v.tempo, "{}'s clock", v.name);
        let gain = v.params[VoiceParam::Gain.index()];
        assert_eq!(voice.state.get_param(VoiceParam::Gain), gain, "{}", v.name);
        assert_eq!(voice.fx.len(), v.fx.len(), "{}'s effects", v.name);
    }
    assert_eq!(c.groups.len(), es.groups.len(), "groups");
    for (id, g) in &es.groups {
        let group = c.groups.get(id.index()).expect(&g.name);
        assert_eq!(group.members, g.members, "{}'s members", g.name);
    }
    for (id, p) in &es.procs {
        let slot = c.procs.get(id.index()).expect(&p.name);
        assert_eq!((slot.owner, slot.tempo), (p.owner, p.tempo), "{}", p.name);
    }
    let voices = |o: ProcOwner| matches!(o, ProcOwner::Voice(_));
    let held = c.procs.iter().filter(|(_, p)| voices(p.owner)).count();
    let known = es.procs.values().filter(|p| voices(p.owner)).count();
    assert_eq!(held, known, "processes of voices");
}

// ---- 1 and 4. in a second group ----

#[test]
fn a_second_group_has_its_own_voice_with_all_the_first_has() {
    let mut cp = shared(&["stab.lo cutoff=700"]);
    assert_ne!(vid(&cp, "drums.stab"), vid(&cp, "dub.stab"));
    let es = &cp.engine_state;
    let [a, b] = ["drums.stab", "dub.stab"].map(|v| &es.voices[&vid(&cp, v)]);
    assert_eq!(a.params, b.params);
    assert!(a.procs.keys().eq(b.procs.keys()) && a.procs.len() == 3);
    assert_eq!(a.fx[0].params, b.fx[0].params);
    // two voices, not one shown twice
    said(&mut cp, "drums.stab.lo cutoff=300 and dub.stab gain=0.1");
    assert_eq!(gains(&cp), [0.5, 0.1]);
    let cutoff = |v| cp.engine_state.voices[&vid(&cp, v)].fx[0].params[0];
    assert_eq!((cutoff("drums.stab"), cutoff("dub.stab")), (300.0, 700.0));
}

#[test]
fn the_copy_is_the_same_as_one_written_out() {
    for voice in [
        "voice stab from \"kick\" on 100b in 8 gain=0.3 pan=0.2 loop=forward choir=3",
        "voice stab from \"kick\" { seq s 1%50 2~0.1 3 rot=1 in 4 | melo stab 60 67 order=urn }",
        "voice stab { wave a freq=220 out=no; wave b shape=saw fm=a index=2; env amp decay=90ms }",
        "voice stab from \"kick\" { filter lo cutoff=900; lfo w to=lo.cutoff depth=1; delay d time=0.5b }",
        "voice stab from \"kick\" { send s to=room level=0.3 pre=yes; env e to=gain hold=1b seed=4 }",
        "voice stab from \"kick\" gain=(roll(0.1, 0.4) every note) pan=0.1 = roll(0, 0.5)",
    ] {
        let start = ["group room { reverb r }", voice, "group drums { stab }"];
        let mut made = made_with(&start);
        said(&mut made, &format!("group dub on 93b {{ {voice} }}"));
        assert!(there(&made, "drums.stab"), "{voice}");
        let mut copied = made_with(&start);
        said(&mut copied, "group dub on 93b { stab }");
        assert_eq!(state(&copied), state(&made));
    }
}

#[test]
fn it_is_copied_as_it_is_at_that_moment() {
    let mut cp = shared(&["drums.stab gain=0.1", "dub.stab gain=0.2"]);
    said(&mut cp, "group third { dub.stab }");
    assert_eq!(mirror_gain(&cp, "third.stab"), 0.2);
    said(&mut cp, "dub.stab gain=0.3");
    assert_eq!(gains(&cp), [0.1, 0.3]);
    assert_eq!(mirror_gain(&cp, "third.stab"), 0.2);
    said(&mut cp, "stab gain=0.6");
    assert_eq!(gains(&cp), [0.6, 0.6]);
    assert_eq!(mirror_gain(&cp, "third.stab"), 0.6);
}

#[test]
fn naming_it_again_where_it_is_changes_nothing() {
    let mut cp = shared(&[]);
    let before = state(&cp);
    for line in ["drums { stab }", "dub { stab }", "dub { dub.stab }"] {
        assert_eq!(said(&mut cp, line).matches("W101").count(), 1, "{line}");
        assert_eq!(state(&cp), before, "{line}");
    }
    assert_ne!(vid(&cp, "drums.stab"), vid(&cp, "dub.stab"));
}

#[test]
fn a_voice_with_a_source_in_another_groups_block_is_a_new_one() {
    for (new, gain) in [
        ("voice stab from \"hat\" gain=0.1", 0.1),
        ("voice stab { wave a shape=saw }", 1.0),
    ] {
        let mut cp = made_with(&[STAB, "group drums { stab }"]);
        said(&mut cp, &format!("group dub {{ {new} }}"));
        assert_eq!(gains(&cp), [0.5, gain], "{new}");
        let voice = |v| &cp.engine_state.voices[&vid(&cp, v)];
        assert_eq!(voice("drums.stab").procs.len(), 3);
        assert!(voice("dub.stab").procs.is_empty() && voice("dub.stab").fx.is_empty());
        said(&mut cp, "stab gain=0.3");
        assert_eq!(gains(&cp), [0.3, 0.3], "{new}");
        reloaded(&cp);
    }
}

#[test]
fn a_voice_without_a_source_there_is_a_copy_with_those_settings() {
    let start = [STAB, "group drums { stab }"];
    let mut cp = made_with(&start);
    said(&mut cp, "group dub { voice stab gain=0.1 }");
    let mut long = made_with(&start);
    said(&mut long, "group dub { stab } and dub.stab gain=0.1");
    assert_eq!(gains(&cp), [0.5, 0.1]);
    assert_eq!(state(&cp), state(&long));
    // and once `dub` has one, that is the one it changes
    said(&mut cp, "group dub { voice stab gain=0.2 }");
    said(&mut cp, "dub { voice stab from \"hat\" pan=0.3 }");
    assert_eq!(gains(&cp), [0.5, 0.2]);
    assert_eq!(cp.engine_state.voices.len(), 2);
    let source = |v: &str| state_of(&cp, v).contains("\"hat\"");
    assert!(!source("drums.stab") && source("dub.stab"));
}

// ---- 3. the bare name means all of them ----

#[test]
fn a_bare_name_is_the_line_written_out_for_each() {
    for line in [
        "<> gain=0.3",
        "<> gain=0.3 pan=-0.2 over 4b",
        "<> on 100b in 8",
        "<> from \"snare\"",
        "<> { filter hi cutoff=500 }",
        "<> { send aux to=room level=0.2 }",
        "<>.lo cutoff=600",
        "<>.amp decay=20ms",
        "<>.vib depth=0.3",
        "<>.s 1 2 4",
        "stop <>.lo",
        "remove <>.lo",
        "mute <>",
    ] {
        same(&line.replace("<>", "stab"), &each(line));
    }
    same("remove stab", "remove drums.stab dub.stab");
    same(
        "stab hat gain=0.2",
        "drums.stab dub.stab gain=0.2 and hat gain=0.2",
    );
    same(
        "hat.h | trig stab",
        "hat.h | trig drums.stab, trig dub.stab",
    );
}

#[test]
fn a_qualified_name_is_only_that_one() {
    let mut cp = shared(&["dub.stab gain=0.1", "dub.stab.lo cutoff=600"]);
    assert_eq!(gains(&cp), [0.5, 0.1]);
    let params = |cp: &CmdProcessor, v| cp.engine_state.voices[&vid(cp, v)].fx[0].params[0];
    assert_eq!(params(&cp, "drums.stab"), 1000.0);
    assert_eq!(params(&cp, "dub.stab"), 600.0);
    said(&mut cp, "remove dub.stab.lo");
    assert_eq!(params(&cp, "drums.stab"), 1000.0);
}

#[test]
fn a_part_that_only_some_have_reaches_those() {
    let mut cp = shared(&["dub.stab { filter hi cutoff=500 }", "stab.hi cutoff=600"]);
    let fx = |cp: &CmdProcessor, v| cp.engine_state.voices[&vid(cp, v)].fx.len();
    assert_eq!((fx(&cp, "drums.stab"), fx(&cp, "dub.stab")), (1, 2));
    assert!(state(&cp).contains("cutoff=600"));
    refused(&mut cp, "stab.nope cutoff=600", Code::UnknownName);
}

#[test]
fn if_it_fails_for_one_nothing_changes() {
    // `x` is something else in each; a voice follows only one of them
    let mut cp = shared(&[
        "drums.stab { filter x cutoff=500 }",
        "dub.stab { drive x amount=4 }",
        "voice f from \"snare\" on dub.stab",
    ]);
    refused(&mut cp, "stab.x cutoff=700", Code::UnknownSetting);
    refused(&mut cp, "remove stab", Code::InUse);
    refused(
        &mut cp,
        "stab gain=0.3 and stab.nope q=1",
        Code::UnknownName,
    );
}

#[test]
fn a_warning_that_holds_for_all_comes_once() {
    let mut cp = shared(&["stab gain=0.3"]);
    let text = said(&mut cp, "stab gain=0.3");
    assert_eq!(text.matches("W101").count(), 1, "{text}");
    // silent in both, and it says what to start
    let text = said(&mut cp, "start stab");
    for want in ["W113", "drums", "dub"] {
        assert!(text.contains(want), "{text}");
    }
}

#[test]
fn a_groups_own_block_and_pipes_mean_its_own() {
    for (short, long) in [
        (
            "drums { seq m 1 3 | trig stab }",
            "drums { seq m 1 3 | trig drums.stab }",
        ),
        (
            "dub { seq m 1 3 | melo stab 60 62 }",
            "dub { seq m 1 3 | melo dub.stab 60 62 }",
        ),
        ("dub { voice stab gain=0.2 }", "dub.stab gain=0.2"),
    ] {
        same(short, long);
    }
}

#[test]
fn in_a_voices_own_seq_its_name_is_itself() {
    let mut r = clicks("seq s 1 2 in 2 | melo stab 60 72");
    r.line("start dub");
    r.run(2000);
    agree(&r);
    let pitch = |v| {
        let id = vid(&r.cp, v);
        let voice = r.c.voices.get(id.index()).unwrap();
        voice.state.get_param(VoiceParam::Pitch)
    };
    assert_eq!((pitch("drums.stab"), pitch("dub.stab")), (0.0, 12.0));
}

// ---- 8. where only one can be meant ----

#[test]
fn it_asks_where_only_one_can_be_meant() {
    let mut cp = shared(&[]);
    for (line, one) in [
        (
            "hat { comp c sidechain=stab }",
            "hat { comp c sidechain=dub.stab }",
        ),
        ("buffer b from=stab", "buffer b from=dub.stab"),
        ("hat on stab", "hat on dub.stab"),
    ] {
        let e = refused(&mut cp, line, Code::AmbiguousPath);
        let text = e.to_string();
        let names = ["drums.stab", "dub.stab"];
        assert!(names.iter().all(|n| text.contains(n)), "{text}");
        said(&mut cp, one);
    }
    // with one left there is nothing to ask
    said(&mut cp, "remove drums.stab");
    said(&mut cp, "hat.c sidechain=stab");
}

// ---- 2. tempo ----

#[test]
fn each_group_plays_it_at_its_own_tempo() {
    let mut r = clicks("seq s 1 2 3 4");
    r.line("start drums dub");
    agree(&r);
    let out = r.run(7000);
    // both at 0, 3000 and 6000
    near(&hits(&out, 0.25), &[0, 3000, 6000]);
    near(&hits(&out, 0.2), &[1000, 2000, 4000, 5000]);
    near(&hits(&out, 0.05), &[1500, 4500]);
}

#[test]
fn a_clock_of_its_own_is_its_tempo_in_both() {
    let mut r = rig_with(
        vec![click()],
        &[
            "clock e 1500f and start e",
            "voice stab from \"click\" on 800f gain=0.4 { seq s 1 2 3 4 }",
            "group drums on c { stab }",
            "group dub on e { stab }",
            "drums.stab gain=0.4 and dub.stab gain=0.1",
            "start dub",
        ],
    );
    near(&hits(&r.run(2000), 0.05), &[0, 800, 1600]);
    // it has a place of its own: `drums` begins at the top
    r.line("start drums");
    near(&hits(&r.run(2000), 0.2), &[0, 800, 1600]);
    agree(&r);
    // and a new tempo for one is not the other's
    r.line("dub.stab on 500f");
    agree(&r);
    assert!(state(&r.cp).contains("on 800f"));
}

#[test]
fn a_glide_in_beats_lasts_as_long_as_each_groups_beats() {
    let mut r = constants();
    r.line("clock e 2000f and start e and dub on e");
    r.line("start drums dub and stab gain=0 over 4b");
    r.run_to(4100);
    assert_eq!(r.gain("drums.stab"), 0.0);
    within(r.gain("dub.stab"), 0.02, 0.08);
    r.run_to(8100);
    assert_eq!(r.gain("dub.stab"), 0.0);
}

// ---- 1, 3 and 7. what is heard ----

#[test]
fn an_effect_of_a_group_is_on_its_own_voice_only() {
    let mut r = clicks("");
    r.line("dub { delay d time=6.25ms fb=0 tone=20000 mix=1 }");
    r.line("start drums");
    let out = r.run(1000);
    near(&hits(&out, 0.2), &[0]);
    assert!(out[10..].iter().all(|s| s.abs() < 1e-4), "drums echoes");
    r.line("start dub");
    let out = r.run(1000);
    let echo: f32 = out[290..310].iter().sum();
    close(echo, 0.05, "dub's echo");
    assert!(out[..290].iter().all(|s| s.abs() < 1e-4), "dub is dry");
}

#[test]
fn start_stop_and_mute_reach_the_group_or_all() {
    let mut r = constants();
    for (line, want) in [
        // heard once the group plays
        ("start drums", 0.2),
        ("start dub", 0.25),
        ("stop dub", 0.2),
        ("start dub", 0.25),
        ("stop stab", 0.0),
        ("start stab", 0.25),
        ("stop drums.stab", 0.05),
        ("start stab", 0.25),
        ("mute stab", 0.0),
        ("unmute dub.stab", 0.05),
        ("unmute stab", 0.25),
        ("mute dub", 0.2),
        ("unmute dub", 0.25),
        ("cut stab", 0.0),
    ] {
        close(level(&mut r, line), want, line);
        agree(&r);
    }
}

#[test]
fn at_one_tempo_they_land_together_and_are_louder() {
    let mut r = clicks("seq s 1 2 3 4");
    r.line("dub on c and dub.stab gain=0.4");
    r.line("start drums dub");
    near(&hits(&r.run(4000), 0.4), &[0, 1000, 2000, 3000]);
}

#[test]
fn a_seq_of_one_is_paused_or_changed_alone() {
    let mut r = clicks("seq s 1 2 3 4");
    r.line("dub on c and start drums dub");
    r.run_to(500);
    r.line("pause dub.stab.s");
    r.line("drums.stab.s 1 3");
    let out = r.run_to(5500);
    near(&hits(&out, 0.2), &[1500, 3500]);
    assert!(hits(&out, 0.05).is_empty() && hits(&out, 0.25).is_empty());
    r.line("pause stab.s");
    assert!(r.run(4000).iter().all(|s| s.abs() < 1e-4));
}

// ---- 5. taking it out ----

#[test]
fn remove_and_ungroup_of_one_end_that_one() {
    for how in ["remove dub.stab", "ungroup dub.stab"] {
        let mut cp = shared(&[]);
        let id = vid(&cp, "drums.stab");
        said(&mut cp, how);
        assert!(!there(&cp, "dub.stab") && !there(&cp, "stab"), "{how}");
        assert_eq!(vid(&cp, "drums.stab"), id, "{how}");
        // as if it had never been in `dub`
        let never = DUB.replace("stab; ", "");
        let want = made_with(&[&SHARED[..4], &[&*never]].concat());
        assert_eq!(state(&cp), state(&want), "{how}");
    }
}

#[test]
fn the_last_one_stays_when_it_is_ungrouped() {
    let mut cp = shared(&["dub.stab gain=0.1", "ungroup drums.stab"]);
    assert!(!there(&cp, "stab"));
    said(&mut cp, "ungroup dub.stab");
    assert_eq!(mirror_gain(&cp, "stab"), 0.1);
    assert!(!there(&cp, "drums.stab") && !there(&cp, "dub.stab"));
}

#[test]
fn ungroup_of_the_bare_name_or_of_all_leaves_one_in_no_group() {
    for how in [
        "ungroup stab",
        "ungroup all",
        "ungroup drums dub",
        "ungroup drums.stab dub.stab",
    ] {
        let cp = shared(&[how]);
        assert!(there(&cp, "stab"), "{how}");
        let stabs = cp.engine_state.voices.values();
        assert_eq!(stabs.filter(|v| v.name.starts_with("stab")).count(), 1);
        reloaded(&cp);
    }
}

#[test]
fn a_group_that_goes_leaves_the_one_in_the_other() {
    for how in ["remove dub", "ungroup dub"] {
        let mut r = constants();
        close(level(&mut r, "start drums dub"), 0.25, how);
        close(level(&mut r, how), 0.2, how);
        agree(&r);
        assert!(there(&r.cp, "drums.stab") && !there(&r.cp, "stab"), "{how}");
        // the name again, and the freed ids
        r.line("group dub on c { stab }");
        close(level(&mut r, "start dub"), 0.4, how);
        close(level(&mut r, "remove stab"), 0.0, how);
        assert!(r.cp.engine_state.voices.is_empty(), "{how}");
        agree(&r);
    }
}

// ---- 6. chance and rolls ----

#[test]
fn a_roll_is_one_value_for_both_and_reroll_draws_one_again() {
    let mut cp = shared(&["stab gain=roll(0.1, 0.4)"]);
    let [first, other] = gains(&cp);
    within(first, 0.1, 0.4);
    assert_eq!(first, other);
    said(&mut cp, "reroll stab");
    let [second, other] = gains(&cp);
    assert_eq!(second, other);
    assert_ne!(second, first);
    said(&mut cp, "reroll dub.stab");
    assert_eq!(gains(&cp)[0], second);
    assert_ne!(gains(&cp)[1], second);
    reloaded(&cp);
}

#[test]
fn a_chance_is_drawn_by_each_for_itself() {
    let mut r = clicks("seq s 1..4%50");
    r.line("dub on c and start drums dub");
    let out = r.run(64_000);
    let alone = [0.2, 0.05].map(|amp| hits(&out, amp).len());
    // 63 steps after the start; one in four each, unless they draw as one
    assert!(alone.iter().all(|n| *n > 2), "{alone:?}");
}

#[test]
fn an_every_note_value_is_drawn_by_each_for_itself() {
    let mut r = clicks("seq s 1 2 3 4");
    r.line("dub on c and stab gain=(roll(0.1, 0.4) every note)");
    r.line("start drums dub");
    r.run(3500);
    let [a, b] = ["drums.stab", "dub.stab"].map(|v| r.gain(v));
    within(a, 0.1, 0.4);
    within(b, 0.1, 0.4);
    assert_ne!(a, b);
}

// ---- lines that wait ----

#[test]
fn a_waiting_line_changes_those_there_when_it_was_typed() {
    let mut r = rig(&[
        "voice stab from \"dc\" gain=0.4",
        "group drums on c { stab }",
        "wait 2 by c then stab gain=0.2",
        "group dub on c { stab }",
        "start drums dub",
    ]);
    r.run_to(1900);
    assert_eq!((r.gain("drums.stab"), r.gain("dub.stab")), (0.4, 0.4));
    r.run_to(2100);
    assert_eq!((r.gain("drums.stab"), r.gain("dub.stab")), (0.2, 0.4));
    r.line("wait 2 by c then stab gain=0.3");
    r.run(3000);
    assert_eq!((r.gain("drums.stab"), r.gain("dub.stab")), (0.3, 0.3));
    agree(&r);
}

#[test]
fn a_line_without_a_clock_counts_on_the_first_groups() {
    let mut r = constants();
    r.line("clock e 3000f and start e and dub on e");
    r.line("start drums dub");
    r.line("stab gain=0.3 after 2");
    r.run_to(1900);
    assert_eq!((r.gain("drums.stab"), r.gain("dub.stab")), (0.4, 0.1));
    r.run_to(2100);
    assert_eq!((r.gain("drums.stab"), r.gain("dub.stab")), (0.3, 0.3));
}

#[test]
fn a_waiting_line_loses_one_of_them_as_if_written_out() {
    let line = "<> gain=0.3";
    let run = |line: String| {
        let mut r = constants();
        r.line(&format!("wait 2 by c then {line}"));
        r.line("remove dub.stab");
        r.run(4000);
        agree(&r);
        (r.gain("drums.stab"), state(&r.cp))
    };
    let want = run(each(line));
    assert_eq!(run(line.replace("<>", "stab")), want);
}

#[test]
fn joining_and_leaving_can_wait() {
    let mut r = rig(&[
        "voice stab from \"dc\" gain=0.4",
        "group drums on c { stab }",
        "group dub on c",
        "start drums",
        "wait 1 by c then dub { stab } then start dub",
        "wait 3 by c then remove dub.stab",
    ]);
    close(*r.run_to(900).last().unwrap(), 0.2, "drums");
    assert!(!there(&r.cp, "dub.stab"));
    // (`dub.stab` has no name in the mirror while its removal waits)
    close(*r.run_to(2000).last().unwrap(), 0.4, "both");
    assert!(there(&r.cp, "drums.stab"));
    agree(&r);
    close(*r.run_to(4000).last().unwrap(), 0.2, "drums again");
    assert!(there(&r.cp, "drums.stab") && !there(&r.cp, "dub.stab"));
    agree(&r);
}

// ---- state, scripts, limits ----

#[test]
fn state_loads_back_whatever_differs() {
    for lines in [
        &[][..],
        &["dub.stab gain=0.1", "dub.stab.lo cutoff=600"],
        &["dub.stab.s 1 2 3 | melo stab 60 62"],
        &["remove dub.stab.lo", "drums.stab { crush b bits=4 }"],
        &["dub.stab on 100b", "stab in 8", "mute dub.stab"],
        &[
            "hat.h | trig stab",
            "voice f from \"snare\" on dub.stab",
            "seq p 1 2 | trig drums.stab",
        ],
        &[
            "stab { send aux to=room }",
            "hat { comp c sidechain=dub.stab }",
            "buffer b from=drums.stab",
        ],
        &["group third { dub.stab }", "third.stab pan=0.3"],
    ] {
        let cp = shared(lines);
        let mut again = reloaded(&cp);
        assert_eq!(gains(&again), gains(&cp), "{lines:?}");
        // and the names reach what they did
        said(&mut again, "stab gain=0.35");
        assert_eq!(gains(&again), [0.35, 0.35], "{lines:?}");
    }
}

#[test]
fn a_script_plays_as_the_lines_typed() {
    let mut r = rig(&[]);
    r.script(
        "group drums on c { voice kick from \"dc\" gain=0.1; voice stab from \"dc2\" gain=0.4 }\n\
         group dub on 1500f { stab; delay d time=0.75b mix=0 }\n\
         start drums dub\n\
         wait 2 by c\n\
         stab gain=0.2\n\
         dub.stab gain=0.1\n\
         wait 2 by c\n\
         stop dub\n",
    );
    close(*r.run_to(1900).last().unwrap(), 0.45, "0.1 + 0.4 + 0.4");
    close(*r.run_to(3900).last().unwrap(), 0.2, "0.1 + 0.2 + 0.1");
    close(*r.run_to(5900).last().unwrap(), 0.15, "0.1 + 0.2");
    assert!(r.log.is_empty(), "{:?}", r.log);
    agree(&r);
}

#[test]
fn it_counts_as_two_voices() {
    let limits = Limits {
        voices: 3,
        ..Limits::default()
    };
    let mut cp = processor_with(&["kick", "hat"], limits);
    cp.boot();
    for line in &SHARED[1..4] {
        let line = line.replace("{ stab; hat }", "{ voice stab from \"kick\"; hat }");
        said(&mut cp, &line);
    }
    said(&mut cp, "group dub { stab }");
    refused(&mut cp, "group third { hat }", Code::LimitReached);
    said(&mut cp, "remove dub.stab");
    said(&mut cp, "group third { hat }");
}

// ---- `ungroup` without the click ----

/// `g` echoes a constant when `how` ends the group: 0.125 of echo, and as
/// much of `v` itself unless `first` silenced it. `after` is what sounds in
/// the end.
fn no_click(first: Option<&str>, how: &str, after: f32) {
    let mut r = rig(&[
        "voice v from \"dc\" on c gain=0.5",
        "group g on c { v }",
        "g { delay d time=100ms fb=0 tone=20000 mix=0.5 }",
        "start g",
    ]);
    r.run(6000);
    if let Some(line) = first {
        r.line(line);
    }
    let last = r.run(500)[499];
    close(last, first.map_or(0.25, |_| 0.125), "the echoes ring");
    r.line(how);
    let out = r.run(2000);
    // it may wait up to a beat; an even fade moves 0.0005 a frame
    let all: Vec<f32> = std::iter::once(last).chain(out).collect();
    let jump = |w: &[f32]| (w[1] - w[0]).abs();
    let (at, most) = (all.windows(2).map(jump).enumerate())
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap();
    assert!(most < 0.005, "{first:?}, {how}: a jump of {most} at {at}");
    let fades = all.windows(2).position(|w| jump(w) > 1e-6).unwrap_or(0);
    for s in &all[fades + 240 + 10..] {
        assert!((s - after).abs() < 1e-4, "{first:?}, {how}: {s} after 5 ms");
    }
}

#[test]
fn ungroup_fades_the_echoes_that_ring() {
    // the group stopped, or playing
    for first in ["stop g", "v gain=0"] {
        for how in ["ungroup g", "ungroup all", "wait 1 by c then ungroup g"] {
            no_click(Some(first), how, 0.0);
        }
    }
}

// half echo, then all itself: neither a gap nor a bump between the two
#[test]
fn guard_ungroup_of_a_playing_group_leaves_a_steady_sound_steady() {
    no_click(None, "ungroup g", 0.25);
}

#[test]
fn ungroup_of_one_of_several_ends_it_as_remove_does() {
    let run = |how: &str| {
        let mut r = clicks("delay d time=6.25ms fb=0.9 mix=0.5; seq s 1 2");
        r.line("start drums dub");
        let mut out = r.run(1000);
        r.line(how);
        out.extend(r.run(3000));
        agree(&r);
        out
    };
    let (left, removed) = (run("ungroup dub.stab"), run("remove dub.stab"));
    let differs = left.iter().zip(&removed).position(|(a, b)| a != b);
    assert_eq!(differs, None, "the first frame that differs");
}

// ---- what must not change ----

/// `drums` with `stab` and `hat`, and `kick` in no group.
const ONE: &[&str] = &[
    STAB,
    "voice kick from \"kick\" gain=0.7 { seq k 1 2 3 4 }",
    "group drums on 124b { stab; voice hat from \"hat\" gain=0.4 }",
];

#[test]
fn guard_the_state_of_one_group_reads_as_before() {
    let cp = made_with(ONE);
    let want = "\
group drums on 124b {
  voice stab from \"kick\" gain=0.5
  voice hat from \"hat\" gain=0.4
}
voice kick from \"kick\" gain=0.7";
    let text = state(&cp);
    assert!(text.contains(want), "{text}");
    assert_eq!(text.matches("\nstab {").count(), 1, "{text}");
    reloaded(&cp);
}

#[test]
fn guard_in_one_group_the_bare_name_is_the_path() {
    for line in [
        "<> gain=0.3",
        "<>.lo cutoff=600",
        "<> on 100b",
        "<> { filter hi }",
        "kick { comp c sidechain=<> }",
        "buffer b from=<>",
        "kick on <>",
        "kick.k | trig <>",
        "ungroup <>",
        "remove <>",
    ] {
        let run = |name| {
            let cp = made_with(&[ONE, &[&*line.replace("<>", name)]].concat());
            reloaded(&cp);
            state(&cp)
        };
        assert_eq!(run("stab"), run("drums.stab"), "{line}");
    }
}

#[test]
fn guard_a_voice_in_no_group_moves_in() {
    for join in ["drums { kick }", "drums { voice kick gain=0.7 }"] {
        let mut cp = made_with(ONE);
        let id = vid(&cp, "kick");
        said(&mut cp, join);
        assert_eq!(vid(&cp, "drums.kick"), id, "{join}");
        assert!(!there(&cp, "kick"), "{join}");
        assert_eq!(cp.engine_state.voices.len(), 3);
        assert!(said(&mut cp, "drums { kick }").contains("W101"));
        // out again, it is the same voice still
        said(&mut cp, "ungroup drums.kick");
        assert_eq!(vid(&cp, "kick"), id, "{join}");
    }
}

#[test]
fn guard_voice_typed_outside_changes_the_grouped_one() {
    let mut cp = made_with(ONE);
    said(&mut cp, "voice stab gain=0.2");
    assert_eq!(mirror_gain(&cp, "drums.stab"), 0.2);
    assert_eq!(cp.engine_state.voices.len(), 3);
}

#[test]
fn a_group_is_never_in_itself() {
    let mut cp = made_with(ONE);
    for line in ["group dub { drums }", "group song { dub }"] {
        said(&mut cp, line);
    }
    for line in ["dub { song }", "drums { song }", "drums { drums }"] {
        refused(&mut cp, line, Code::WrongType);
    }
}

#[test]
fn guard_one_group_plays_waits_mutes_and_sends_as_before() {
    let mut r = rig(&[
        "voice stab from \"dc\" gain=0.4",
        "voice kick from \"dc2\" on c gain=0.2",
        "group room { }",
        "group drums on c { stab }",
        "start kick",
    ]);
    for (line, want) in [
        ("start drums", 0.3),
        ("mute stab", 0.1),
        ("unmute drums.stab", 0.3),
        ("stab { send s to=room level=1 }", 0.5),
        ("mute room", 0.3),
        ("remove stab.s", 0.3),
        ("unmute room", 0.3),
        ("ungroup drums", 0.3),
        ("stop kick", 0.2),
    ] {
        close(level(&mut r, line), want, line);
        agree(&r);
    }
    r.line("wait 1 by c then stab gain=0.2");
    close(*r.run(1500).last().unwrap(), 0.1, "it waited");
    agree(&r);
}

#[test]
fn guard_a_seeded_script_with_one_group_repeats() {
    let run = || {
        let mut r = clicks_in_one();
        set_session_seed(5);
        r.line("stab gain=roll(0.1, 0.4) and start drums");
        r.run(8000)
    };
    let out = run();
    assert_eq!(out, run());
    assert!(out.iter().any(|s| *s > 0.04), "silent");
}

fn clicks_in_one() -> Rig {
    rig_with(
        vec![click()],
        &[
            "voice stab from \"click\" { seq s 1..4%50 }",
            "group drums on c { stab }",
        ],
    )
}
