//! GROUPSb's tests: groups in groups. Numbers in the section comments are the
//! rules of the plan's "Part 2 in detail".
//!
//! Where it can, a test plays the nested groups and the same thing written
//! flat, and wants the same sound (rule 10).

use super::Code;
use super::groups_tests::{agree, click, close, level, reloaded, there};
use super::reroll_tests::*;
use crate::audio_processing::commands::testing::*;
use crate::audio_processing::commands::*;
use crate::audio_processing::engine::VoiceParam;
use crate::audio_processing::test_util::pcm;
use crate::file_parsing::AudioFile;

// ---- helpers: the mirror ----

/// `s1` in `stabs` in `harmony` in `song`, all on `main`.
const VOICES: &[&str] = &[
    "voice s1 from \"kick\" gain=0.4 { filter lo cutoff=1000; seq s 1 3 }",
    "voice pads from \"hat\" gain=0.2",
    "voice bass from \"bass\" gain=0.1",
];
const GROUPS: &[&str] = &[
    "group stabs gain=0.8 { s1; crush c bits=6 }",
    "group harmony gain=0.5 { pads; stabs }",
    "group song { bass; harmony }",
];

/// `lines` after `VOICES` and `GROUPS`.
fn song(lines: &[&str]) -> CmdProcessor {
    made_with(&[VOICES, GROUPS, lines].concat())
}

/// `lines` after `VOICES`.
fn voices(lines: &[&str]) -> CmdProcessor {
    made_with(&[VOICES, lines].concat())
}

/// `short` does what `long` does.
fn same(short: &str, long: &str) {
    let mut cp = song(&[]);
    let before = state(&cp);
    said(&mut cp, long);
    let want = state(&cp);
    assert_ne!(want, before, "'{long}' does nothing");
    assert_eq!(state(&song(&[short])), want, "'{short}' is not '{long}'");
}

fn group_gain(cp: &CmdProcessor, group: &str) -> f32 {
    cp.engine_state.groups[&gid(cp, group)].gain
}

pub(super) fn has_group(cp: &CmdProcessor, group: &str) -> bool {
    // (the name of one that is about to go is free already)
    let mut groups = cp.engine_state.groups.values();
    groups.any(|g| g.name == group)
}

/// `line` fails with `code`, and what it says has all of `words`.
pub(super) fn refused_with(cp: &mut CmdProcessor, line: &str, code: Code, words: &[&str]) {
    let e = refused(cp, line, code);
    let text = format!("{} {}", e.message, e.suggestion.unwrap_or_default());
    for w in words {
        assert!(text.contains(w), "{line}: no {w} in '{text}'");
    }
}

// ---- helpers: an engine that runs ----

/// Something else on every frame, for three seconds.
pub(super) fn buzz() -> AudioFile {
    let wave = |n: usize| {
        let t = n as f32 / 48_000.0;
        let sine = |f: f32| (std::f32::consts::TAU * f * t).sin();
        (6000.0 * sine(97.3) + 5000.0 * sine(611.7) + 3000.0 * sine(2718.3)) as i16
    };
    let samples: Vec<i16> = (0..144_000).map(wave).collect();
    AudioFile::new("buzz", "wav", 48_000, 1, 16, pcm(&samples))
}

/// Constants: `s1` sounds at 0.2, `pads` at 0.1 and `bass` at 0.05.
const LEVELS: &[&str] = &[
    "voice s1 from \"dc\" gain=0.4",
    "voice pads from \"dc\" gain=0.2",
    "voice bass from \"dc\" gain=0.1",
];

/// Every way to make the three groups: the inner ones have the lower
/// numbers, then the higher ones, then all of it is one block.
const WAYS: [&[&str]; 3] = [
    &[
        "group stabs { s1 }",
        "group harmony { pads; stabs }",
        "group song on c { bass; harmony }",
    ],
    &[
        "group song on c { bass }",
        "group harmony { pads }",
        "group stabs { s1 }",
        "song { harmony }",
        "harmony { stabs }",
    ],
    &["group song on c { bass; group harmony { pads; group stabs { s1 } } }"],
];

/// The constants in the three groups, made the first way.
fn constants(lines: &[&str]) -> Rig {
    rig(&[LEVELS, WAYS[0], lines].concat())
}

/// `agree`, and the groups are on the same clocks, playing, muted and as loud.
pub(super) fn agreed(r: &Rig) {
    agree(r);
    for (id, g) in &r.cp.engine_state.groups {
        let group = r.c.groups.get(id.index()).expect(&g.name);
        let engine = (group.state.tempo, group.state.active, group.mute.on());
        assert_eq!(engine, (g.tempo, g.active, g.muted), "{}", g.name);
        assert_eq!(group.fx.len(), g.fx.len(), "{}'s effects", g.name);
    }
}

/// What sounds after each line.
fn levels(r: &mut Rig, steps: &[(&str, f32)]) {
    for (line, want) in steps {
        close(level(r, line), *want, line);
        agreed(r);
    }
}

/// What sounds up to `until` if each of `steps` is typed at its frame.
/// `click` is one frame of 0.5 and `buzz` an uneven sound.
pub(super) fn sound(lines: &[&str], steps: &[(usize, &str)], until: usize) -> Vec<f32> {
    let mut r = rig_with(vec![click(), buzz()], lines);
    let mut out = Vec::new();
    for (at, line) in steps {
        out.extend(r.run_to(*at));
        r.line(line);
        agreed(&r);
    }
    out.extend(r.run_to(until));
    out
}

pub(super) fn alike(got: &[f32], want: &[f32], what: &str) {
    assert_eq!(got.len(), want.len());
    assert!(want.iter().any(|s| s.abs() > 0.02), "{what}: silent");
    let off = |i: &usize| (got[*i] - want[*i]).abs() > 1e-5;
    if let Some(i) = (0..want.len()).find(off) {
        panic!("{what}: at {i} it is {}, not {}", got[i], want[i]);
    }
}

/// The frames of `out` that sound like `amp`.
pub(super) fn notes(out: &[f32], amp: f32) -> Vec<usize> {
    let sounds = |i: &usize| (out[*i] - amp).abs() < 1e-3;
    (0..out.len()).filter(sounds).collect()
}

/// Everything that was said since the rig began, but for the lines' answers.
pub(super) fn all_told(r: &mut Rig) -> String {
    let rest = std::mem::take(&mut r.cp.outbox);
    [r.log.join("\n"), r.told.join("\n"), rest].join("\n")
}

// ---- 1. making them, and `state` ----

#[test]
fn state_writes_an_inner_group_where_it_is_however_it_was_made() {
    let want = "\
group harmony {
  voice pads from \"hat\"
  group stabs gain=0.8 {
    voice s1 from \"kick\"
  }
}";
    let two = ["voice s1 from \"kick\"", "voice pads from \"hat\""];
    let ways: [&[&str]; 7] = [
        &[
            "group stabs gain=0.8 { s1 }",
            "group harmony { pads; stabs }",
        ],
        &[
            "group harmony { pads }",
            "group stabs gain=0.8 { s1 }",
            "harmony { stabs }",
        ],
        &["group harmony { pads; group stabs gain=0.8 { s1 } }"],
        // it exists: this changes it and puts it in
        &[
            "group stabs { s1 }",
            "group harmony { pads; group stabs gain=0.8 }",
        ],
        &[
            "group stabs gain=0.8",
            "group harmony { pads; group stabs { s1 } }",
        ],
        &[
            "group harmony { pads; group stabs }",
            "stabs { s1 }",
            "stabs gain=0.8",
        ],
        &["group stabs gain=0.8 { s1 }\ngroup harmony { pads; stabs }"],
    ];
    for way in ways {
        let cp = made_with(&[&two, way].concat());
        let text = state(&cp);
        assert!(text.contains(want), "{way:?}:\n{text}");
        assert_eq!(text.matches("group ").count(), 2, "{way:?}:\n{text}");
        assert_eq!(text.matches("voice ").count(), 2, "{way:?}:\n{text}");
        reloaded(&cp);
    }
    // the voices made in the blocks too
    let cp = made_with(&[want]);
    assert!(state(&cp).contains(want), "{}", state(&cp));
    // put in again, nothing changes
    let mut cp = song(&[]);
    let before = state(&cp);
    for line in ["harmony { stabs }", "harmony { harmony.stabs }"] {
        assert_eq!(said(&mut cp, line).matches("W101").count(), 1, "{line}");
        assert_eq!(state(&cp), before, "{line}");
    }
    // declared there again, only what it says is new
    said(&mut cp, "group harmony { group stabs gain=0.3 }");
    assert_eq!(
        state(&cp),
        before.replace("stabs gain=0.8", "stabs gain=0.3")
    );
}

// ---- 2. in another one too (GROUPSc), and never in itself ----

#[test]
fn a_group_in_another_can_go_in_a_second_or_move() {
    // the gain of each `stabs`
    let gains = |cp: &CmdProcessor| {
        let stabs = cp
            .engine_state
            .groups
            .values()
            .filter(|g| g.name == "stabs");
        let mut gains: Vec<f32> = stabs.map(|g| g.gain).collect();
        gains.sort_by(f32::total_cmp);
        gains
    };
    for (line, second) in [
        ("other { stabs }", "other.stabs"),
        ("group new { stabs }", "new.stabs"),
        // `song` holds `harmony`, but not `stabs` itself
        ("song { stabs }", "song.stabs"),
    ] {
        let mut cp = song(&["group other", line]);
        assert_eq!(gains(&cp), [0.8, 0.8], "{line}");
        said(&mut cp, &format!("{second} gain=0.3"));
        assert_eq!(gains(&cp), [0.3, 0.8], "{line}");
        said(&mut cp, "harmony.stabs gain=0.9");
        assert_eq!(gains(&cp), [0.3, 0.9], "{line}");
    }
    // out of `harmony` it is in `song`, and out of that in none
    let mut cp = song(&["group other", "ungroup harmony.stabs"]);
    said(&mut cp, "ungroup song.stabs and other { stabs }");
    let long = [
        GROUPS[0],
        "group harmony gain=0.5 { pads }",
        "group song { bass; harmony }",
        "group other { stabs }",
    ];
    assert_eq!(state(&cp), state(&voices(&long)));
}

#[test]
fn a_group_cant_hold_itself() {
    let mut cp = song(&["group a", "group b"]);
    for line in [
        "a { a }",
        "a { group a }",
        "group new { group new }",
        "stabs { song }",
        "harmony { song }",
        "stabs { group song }",
        "stabs { harmony }",
        // through the line itself
        "a { b } and b { a }",
        "group x { group y { group x } }",
    ] {
        refused(&mut cp, line, Code::WrongType);
    }
}

// ---- 3. names ----

#[test]
fn the_outer_names_may_be_written_in_front() {
    for (short, long) in [
        ("stabs gain=0.6", "harmony.stabs gain=0.6"),
        ("stabs gain=0.6", "song.harmony.stabs gain=0.6"),
        ("harmony gain=0.6", "song.harmony gain=0.6"),
        ("s1 gain=0.3", "stabs.s1 gain=0.3"),
        ("s1 gain=0.3", "harmony.stabs.s1 gain=0.3"),
        ("s1 gain=0.3", "song.harmony.stabs.s1 gain=0.3"),
        ("stabs.c bits=3", "harmony.stabs.c bits=3"),
        ("stabs.c bits=3", "song.harmony.stabs.c bits=3"),
        ("s1.lo cutoff=600", "harmony.stabs.s1.lo cutoff=600"),
        ("s1.lo cutoff=600", "song.harmony.stabs.s1.lo cutoff=600"),
        ("s1.s 2 4", "harmony.stabs.s1.s 2 4"),
        ("stabs { filter f }", "harmony.stabs { filter f }"),
        ("mute stabs", "mute harmony.stabs"),
        ("mute s1", "mute song.harmony.stabs.s1"),
        ("remove stabs.c", "remove harmony.stabs.c"),
        (
            "stabs s1 gain=0.3",
            "harmony.stabs harmony.stabs.s1 gain=0.3",
        ),
    ] {
        same(short, long);
    }
    // wherever a group is named
    for line in [
        "bass { send a to=<> }",
        "bass { comp c sidechain=<> }",
        "buffer b from=<>",
        "bass { seq p 1 2 | trig <> }",
        "voice x from \"snare\" on <>",
    ] {
        same(
            &line.replace("<>", "stabs"),
            &line.replace("<>", "harmony.stabs"),
        );
        reloaded(&song(&[&line.replace("<>", "stabs")]));
    }
}

#[test]
fn a_name_that_skips_a_group_is_unknown() {
    let mut cp = song(&[]);
    for name in ["harmony.s1", "song.s1", "song.stabs", "song.harmony.s1"] {
        for line in ["<> gain=0.3", "mute <>", "remove <>"] {
            let line = line.replace("<>", name);
            // (as for a voice of another group today: "is not in group")
            let voice = name.ends_with("s1");
            let code = if voice {
                Code::AmbiguousPath
            } else {
                Code::UnknownName
            };
            refused(&mut cp, &line, code);
        }
    }
    refused(&mut cp, "stabs.harmony gain=0.3", Code::UnknownName);
}

// ---- 4. the same voice name at two depths ----

#[test]
fn one_voice_name_at_two_depths_is_two_voices() {
    let mut cp = song(&["harmony { s1 }"]);
    assert_ne!(vid(&cp, "harmony.s1"), vid(&cp, "stabs.s1"));
    let gains = |cp: &CmdProcessor| ["harmony.s1", "stabs.s1"].map(|v| mirror_gain(cp, v));
    said(&mut cp, "harmony.s1 gain=0.1");
    assert_eq!(gains(&cp), [0.1, 0.4]);
    said(&mut cp, "harmony.stabs.s1 gain=0.2");
    assert_eq!(gains(&cp), [0.1, 0.2]);
    said(&mut cp, "s1 gain=0.3");
    assert_eq!(gains(&cp), [0.3, 0.3]);
    let words = ["harmony.s1", "stabs.s1"];
    refused_with(&mut cp, "buffer b from=s1", Code::AmbiguousPath, &words);
    said(&mut cp, "harmony.s1.lo cutoff=300");
    let again = reloaded(&cp);
    assert_eq!(gains(&again), [0.3, 0.3]);
}

#[test]
fn a_voice_plays_in_each_of_its_groups_at_any_depth() {
    // 0.2 in `stabs`, 0.1 in `harmony` around it and 0.05 in `dub`
    let mut r = constants(&[
        "remove pads bass",
        "harmony { s1 }",
        "harmony.s1 gain=0.2",
        "group dub on c gain=0.25 { stabs.s1 }",
    ]);
    levels(
        &mut r,
        &[
            ("start song", 0.3),
            ("start dub", 0.35),
            ("stop stabs", 0.15),
            ("start stabs", 0.35),
            ("stop harmony", 0.05),
            ("start harmony", 0.35),
            ("stop dub", 0.3),
            ("start s1 dub", 0.35),
            ("s1 gain=0.2", 0.225),
            ("remove harmony.stabs.s1", 0.125),
            ("remove harmony", 0.025),
            ("remove s1", 0.0),
        ],
    );
    assert!(r.cp.engine_state.voices.is_empty());
}

// ---- 5 and 6. playing ----

#[test]
fn a_voice_sounds_while_every_group_around_it_plays() {
    for way in WAYS {
        let mut r = rig(&[LEVELS, way].concat());
        levels(
            &mut r,
            &[
                ("start s1", 0.0),
                ("start stabs", 0.0),
                ("start harmony", 0.0),
                // it reaches everything inside
                ("start song", 0.35),
                ("stop stabs", 0.15),
                ("start stabs", 0.35),
                ("stop harmony", 0.05),
                ("start stabs", 0.05),
                ("start harmony", 0.35),
                ("stop s1", 0.15),
                ("start harmony", 0.35),
                ("stop song", 0.0),
                ("start harmony", 0.0),
                ("start song", 0.35),
                ("cut harmony", 0.05),
                ("start song", 0.35),
                ("cut song", 0.0),
            ],
        );
    }
}

#[test]
fn resume_leaves_what_was_stopped_or_paused_inside() {
    for way in WAYS {
        let mut r = rig(&[LEVELS, way, &["start song"]].concat());
        levels(
            &mut r,
            &[
                ("pause song", 0.0),
                ("resume song", 0.35),
                ("pause stabs", 0.15),
                ("pause song", 0.0),
                ("resume song", 0.15),
                ("resume stabs", 0.35),
                ("stop pads", 0.25),
                ("pause song", 0.0),
                ("resume song", 0.25),
                ("pause harmony", 0.05),
                ("resume harmony", 0.25),
                ("pause s1", 0.05),
                ("pause harmony", 0.05),
                ("resume harmony", 0.05),
                ("resume s1", 0.25),
                ("start harmony", 0.35),
            ],
        );
    }
}

#[test]
fn everything_inside_holds_its_place_while_an_outer_group_is_paused() {
    let voice =
        "voice s1 from \"click\" gain=0.4 { seq s 1 2 3 4; lfo w to=gain depth=0.2 freq=3b }";
    let nested = [
        voice,
        "group stabs on 1500f { s1 }",
        "group harmony { stabs }",
        "group song on c { harmony }",
    ];
    let flat = [voice, "group stabs on 1500f { s1 }"];
    let steps = |g: &str| {
        [
            (3700, "pause <>"),
            (5200, "resume <>"),
            (9000, "stop <>"),
            (10_100, "start <>"),
            (13_000, "cut <>"),
            (13_700, "start <>"),
        ]
        .map(|(at, line)| (at, line.replace("<>", g)))
    };
    let play = |lines: &[&str], first: &str, g: &str| {
        let steps = steps(g);
        let mut all = vec![(0, first)];
        all.extend(steps.iter().map(|(at, line)| (*at, line.as_str())));
        sound(lines, &all, 16_000)
    };
    let want = play(&flat, "start stabs", "stabs");
    // on its own clock, which stood still from 3700 to 5200
    let heard: Vec<usize> = (0..9000).filter(|i| want[*i].abs() > 0.05).collect();
    near(&heard, &[0, 1500, 3000, 6000, 7500]);
    for outer in ["song", "harmony", "stabs"] {
        alike(&play(&nested, "start song", outer), &want, outer);
    }
}

#[test]
fn trig_on_a_group_restarts_everything_inside() {
    let voices = [
        "voice s1 from \"click\" gain=0.4",
        "voice pads from \"click\" gain=0.2",
        "voice bass from \"click\" gain=0.1",
    ];
    // the seq in the outer block, and pipes to the outer and the middle one
    for (seq, flat) in [
        ("song { seq x 2 4 }", "song { seq x 2 4 }"),
        ("seq x on c 2 4 | trig song", "seq x on c 2 4 | trig song"),
        (
            "seq x on c 2 4 | trig harmony",
            "seq x on c 2 4 | trig pads, trig s1",
        ),
        (
            "seq x on c 2 4 | trig song.harmony",
            "seq x on c 2 4 | trig pads, trig s1",
        ),
    ] {
        // one that isn't started stays silent
        let steps = |stop| [(0, "start song"), (4500, stop)];
        let one = [&voices[..], &["group song on c { bass; pads; s1 }", flat]].concat();
        let want = sound(&one, &steps("stop s1"), 8500);
        let heard = (1..8500)
            .filter(|i| want[*i].abs() > 0.04)
            .collect::<Vec<_>>();
        near(&heard, &[1000, 3000, 5000, 7000]);
        for way in WAYS {
            let lines = [&voices, way, &[seq]].concat();
            alike(&sound(&lines, &steps("stop stabs"), 8500), &want, seq);
        }
    }
}

#[test]
fn reroll_on_a_group_draws_everything_inside() {
    let rolled = "gain=0.05 = roll(0.1, 0.9)";
    let set = |name: &str| format!("{name} {rolled}");
    let all = ["s1", "stabs", "pads", "harmony", "bass", "song"].map(set);
    let lines: Vec<&str> = all.iter().map(String::as_str).collect();
    let mut cp = song(&lines);
    said(&mut cp, "s1.lo cutoff=800 = roll(2000, 3000)");
    said(&mut cp, "reroll harmony");
    for (name, gain) in [
        ("s1", mirror_gain(&cp, "stabs.s1")),
        ("pads", mirror_gain(&cp, "harmony.pads")),
        ("stabs", group_gain(&cp, "stabs")),
        ("harmony", group_gain(&cp, "harmony")),
    ] {
        assert_ne!(gain, 0.05, "{name}");
        within(gain, 0.1, 0.9);
    }
    within(value(&cp, "cutoff="), 2000.0, 3000.0);
    assert_eq!(mirror_gain(&cp, "song.bass"), 0.05);
    assert_eq!(group_gain(&cp, "song"), 0.05);
}

// ---- 7. `all` ----

#[test]
fn all_reaches_each_thing_once() {
    for word in ["start", "stop", "pause", "resume", "cut"] {
        let mut cp = song(&["voice solo from \"snare\"", "start all"]);
        if word == "resume" {
            said(&mut cp, "pause all");
        }
        let mut targets = Vec::new();
        let mut todo = vec![lok(&mut cp, &format!("{word} all"))];
        while let Some(cmd) = todo.pop() {
            match cmd {
                Command::Batch(b) => todo.extend(b.cmds),
                Command::Start(a) => targets.push(a.target),
                Command::Stop(a) => targets.push(a.target),
                Command::Pause(a) => targets.push(a.target),
                Command::Resume(a) => targets.push(a.target),
                _ => {}
            }
        }
        for (i, t) in targets.iter().enumerate() {
            assert!(!targets[..i].contains(t), "{word} all: one of them twice");
        }
    }
    let mut r = constants(&["voice solo from \"dc\" on c gain=0.02"]);
    levels(
        &mut r,
        &[
            ("start all", 0.36),
            ("stop all", 0.0),
            ("start all", 0.36),
            ("pause all", 0.0),
            ("resume all", 0.36),
            ("cut", 0.0),
        ],
    );
}

#[test]
fn mute_all_is_the_outermost_and_unmute_all_is_everything() {
    let mut r = constants(&["voice solo from \"dc\" on c gain=0.02", "start all"]);
    levels(&mut r, &[("mute all", 0.0)]);
    let text = state(&r.cp);
    assert!(
        text.contains("mute song") && text.contains("mute solo"),
        "{text}"
    );
    for inside in ["harmony", "stabs", "s1", "pads", "bass"] {
        let muted = |l: &str| l.starts_with("mute ") && l.ends_with(inside);
        assert!(!text.lines().any(muted), "{inside} is muted:\n{text}");
    }
    levels(
        &mut r,
        &[
            ("unmute song", 0.35),
            ("mute stabs", 0.15),
            ("mute pads", 0.05),
            ("mute all", 0.0),
            ("unmute all", 0.36),
        ],
    );
    assert!(!state(&r.cp).contains("mute"));
}

/// `solo` sends as much as it plays to `room`, which holds nothing.
const SENDER: &str = "voice solo from \"dc\" on c gain=0.2 { send a to=room level=1 }";

#[test]
fn a_return_inside_a_group_stops_with_it() {
    let mut r = rig(&[
        "group room",
        "group song on c { room }",
        SENDER,
        "start song solo",
    ]);
    let plays = |r: &Rig| {
        let id = gid(&r.cp, "room");
        r.c.groups.get(id.index()).unwrap().state.active
    };
    levels(&mut r, &[("song gain=0.5", 0.15)]);
    assert!(plays(&r));
    levels(&mut r, &[("stop all", 0.0)]);
    assert!(!plays(&r), "it was left running");
    levels(&mut r, &[("start solo", 0.1), ("start song", 0.15)]);
}

#[test]
fn guard_a_return_in_no_group_is_left_running() {
    let mut r = rig(&["group room gain=0.5", SENDER, "start solo"]);
    levels(
        &mut r,
        &[
            ("solo gain=0.2", 0.15),
            ("stop all", 0.0),
            ("start solo", 0.15),
        ],
    );
}

// ---- 8. W113 ----

#[test]
fn it_names_the_outermost_group_that_isnt_playing() {
    for (before, line, want) in [
        (&[][..], "start s1", &[("s1", "song")][..]),
        (&[], "start stabs", &[("stabs", "song")]),
        (&[], "start harmony", &[("harmony", "song")]),
        (&[], "resume stabs", &[("stabs", "song")]),
        (&[], "start harmony.stabs", &[("stabs", "song")]),
        // the group in between plays, but not the one around it
        (&["start harmony"], "start s1", &[("s1", "song")]),
        (
            &["start song", "stop harmony"],
            "start s1",
            &[("s1", "harmony")],
        ),
        (
            &["start song", "stop harmony"],
            "start stabs",
            &[("stabs", "harmony")],
        ),
        (
            &["start song", "pause harmony"],
            "start stabs",
            &[("stabs", "harmony")],
        ),
        (
            &["start song", "stop stabs"],
            "start s1",
            &[("s1", "stabs")],
        ),
        (&["start song", "stop stabs"], "start stabs", &[]),
        (&["start song"], "start s1 stabs harmony", &[]),
        (&[], "start song", &[]),
        (&[], "start all", &[]),
        // judged at the end of the line
        (&[], "start stabs and start song", &[]),
        (&[], "start s1 and start song", &[]),
        (
            &[],
            "start stabs and ungroup harmony.stabs and ungroup song.stabs",
            &[],
        ),
        (
            &[],
            "start s1 and start harmony",
            &[("s1", "song"), ("harmony", "song")],
        ),
        // the group may start before a line that waits runs
        (&[], "wait 1 then start stabs", &[]),
        (&[], "start stabs at 4 by main", &[]),
    ] {
        let mut cp = song(before);
        let text = said(&mut cp, line);
        for (name, group) in want {
            let w = format!("W113 '{name}' is silent until its group plays: start {group}");
            assert_eq!(text.matches(&w).count(), 1, "{before:?}, {line}: '{text}'");
        }
        let count = text.matches("W113").count();
        assert_eq!(count, want.len(), "{before:?}, {line}: '{text}'");
    }
    // in a script it is judged at the end
    for (script, warns) in [
        ("start stabs\n", 1),
        ("start stabs\nstart song\n", 0),
        ("start stabs\nwait 1 by c\nstart song\n", 0),
        ("start song\nstop harmony\nwait 1 by c\nstart stabs\n", 1),
    ] {
        let mut r = constants(&[]);
        r.script(script);
        let text = r.log.join("\n");
        assert_eq!(text.matches("W113").count(), warns, "{script:?}: {text}");
    }
}

// ---- 9. mute ----

#[test]
fn mute_of_an_outer_group_silences_what_is_inside_and_sent() {
    for way in WAYS {
        // `s1` sounds twice: in `stabs`, and as much in `room`
        let more = [
            "group room on c",
            "s1 { send a to=room level=1 pre=yes }",
            "start song room",
        ];
        let mut r = rig(&[LEVELS, way, &more].concat());
        levels(
            &mut r,
            &[
                ("mute harmony", 0.05),
                ("unmute harmony", 0.55),
                ("mute song", 0.0),
                ("unmute song", 0.55),
                // a mute inside stays as it was
                ("mute stabs", 0.15),
                ("mute song", 0.0),
                ("unmute song", 0.15),
                ("mute harmony", 0.05),
                ("unmute stabs", 0.05),
                ("unmute harmony", 0.55),
                ("mute s1", 0.15),
                ("mute harmony", 0.05),
                ("unmute harmony", 0.15),
                ("unmute s1", 0.55),
            ],
        );
    }
}

// ---- 10. sound ----

/// An uneven sound with a pattern and echoes, one with an envelope, a plain one.
const UNEVEN: &[&str] = &[
    "voice s1 from \"buzz\" gain=0.4 { seq s 1 2.5 4; delay d time=9ms fb=0.5 mix=0.4 }",
    "voice pads from \"buzz\" gain=0.3 rate=0.7 { seq s 1 3; env amp decay=20ms sustain=0.3 }",
    "voice bass from \"dc\" gain=0.1",
];

#[test]
fn an_inner_group_with_nothing_on_it_isnt_heard() {
    // what is on the outer one makes it matter how the inside adds up
    for on_it in [
        "gain=1",
        "gain=0.7 { filter lo cutoff=900 q=2 }",
        "{ drive d amount=24; delay e time=13ms fb=0.6 mix=0.5 }",
        "{ comp c thresh=-20db ratio=8 attack=1ms }",
    ] {
        let set = format!("song {on_it}");
        let steps = [
            (0, "start song"),
            (2500, "song gain=0.2 over 3b"),
            (4100, "s1 gain=0.6"),
            (6300, "stop song"),
            (7000, "start song"),
            (9500, "mute song"),
        ];
        let flat = [UNEVEN, &["group song on c { bass; pads; s1 }", &set]].concat();
        let want = sound(&flat, &steps, 10_500);
        for way in WAYS {
            let got = sound(&[UNEVEN, way, &[&*set]].concat(), &steps, 10_500);
            alike(&got, &want, on_it);
        }
    }
}

/// `s1` through three groups with something on each, and the same as the
/// chain of `s1` itself.
const CHAIN: [&str; 3] = [
    "stabs gain=0.5 { drive a amount=20 }",
    "harmony gain=0.7 { filter lo cutoff=900 }",
    "song { crush b bits=6 }",
];
const FLAT_CHAIN: &str =
    "s1 { drive a amount=20 gain=0.5; filter lo cutoff=900 gain=0.7; crush b bits=6 }";
const ONE: &str = "voice s1 from \"buzz\" gain=0.6 { seq s 1 2 3 4 }";

#[test]
fn the_inner_mix_goes_through_the_outer_one_whatever_their_numbers() {
    let flat = [ONE, "group g on c { s1 }", FLAT_CHAIN];
    let want = sound(&flat, &[(0, "start g")], 3500);
    let makes = ["group stabs", "group harmony", "group song on c"];
    let joins = ["song { harmony }", "harmony { stabs }", "stabs { s1 }"];
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        let makes = order.map(|i| makes[i]);
        for back in [false, true] {
            let mut joins = joins;
            if back {
                joins.reverse();
            }
            let lines = [&[ONE], &makes[..], &joins, &CHAIN].concat();
            let got = sound(&lines, &[(0, "start song")], 3500);
            alike(&got, &want, &format!("{makes:?}, {joins:?}"));
        }
    }
    // numbers that three removed groups had, out of order
    let lines = [
        &[ONE, "group x", "group y", "group z", "group w"][..],
        &["remove z", "remove x", "remove y"],
        &["group song on c { group harmony { group stabs { s1 } } }"],
        &CHAIN,
    ];
    let got = sound(&lines.concat(), &[(0, "start song")], 3500);
    alike(&got, &want, "numbers used again");
}

#[test]
fn each_groups_gain_scales_all_that_is_in_it() {
    let mut r = constants(&["start song"]);
    levels(
        &mut r,
        &[
            ("harmony gain=0.5", 0.2),
            ("stabs gain=0.5", 0.15),
            ("song gain=2", 0.3),
            ("harmony gain=0", 0.1),
            ("harmony gain=1 and stabs gain=1 and song gain=1", 0.35),
        ],
    );
    // a fade of the outer one is the fade of a flat group
    let steps = [(0, "start song"), (1300, "song gain=0 over 4b smooth")];
    let flat = [UNEVEN, &["group song on c { bass; pads; s1 }"]].concat();
    let want = sound(&flat, &steps, 6000);
    assert!(want[5400..].iter().all(|s| s.abs() < 1e-6));
    let nested = [UNEVEN, WAYS[1]].concat();
    alike(&sound(&nested, &steps, 6000), &want, "the fade");
}

#[test]
fn eight_groups_deep_is_still_on_the_same_frame() {
    let mut lines = vec!["voice s1 from \"click\" gain=0.8".to_string()];
    lines.push("group g0 gain=0.9 { s1 }".into());
    for i in 1..8 {
        lines.push(format!("group g{i} gain=0.9 {{ g{} }}", i - 1));
    }
    lines.push("g7 on c".into());
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let out = sound(&lines, &[(0, "start g7")], 500);
    close(out[0], 0.4 * 0.9f32.powi(8), "the click");
    assert!(out[1..].iter().all(|s| s.abs() < 1e-4));
    reloaded(&made_with(
        &[&["voice s1 from \"kick\"", "clock c 100b"], &lines[1..]].concat(),
    ));
}

// ---- 11. what rings ----

#[test]
fn echoes_of_an_inner_group_ring_through_the_outer_one() {
    let flat = [
        UNEVEN[1],
        "voice s1 from \"buzz\" gain=0.6 { delay d time=20ms fb=0.7 mix=0.5 }",
        "group harmony on c { pads; s1 }",
        "harmony gain=0.5 { filter lo cutoff=900 }",
    ];
    let nested = [
        UNEVEN[1],
        "voice s1 from \"buzz\" gain=0.6",
        "group stabs { s1; delay d time=20ms fb=0.7 mix=0.5 }",
        "group harmony { pads; stabs }",
        "group song on c { harmony }",
        "harmony gain=0.5 { filter lo cutoff=900 }",
    ];
    let mut r = rig_with(vec![buzz()], &nested);
    r.line("start song");
    r.run(3000);
    r.line("stop harmony");
    let ring = r.run(2000);
    let loud = |out: &[f32]| out.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    assert!(loud(&ring[1000..]) > 0.01, "nothing rings");
    r.line("cut harmony");
    assert!(loud(&r.run(1000)[250..]) < 1e-6, "it rings on after cut");
    agreed(&r);

    // `stabs` stops, then the group around it, which plays again
    let steps = |inner: &'static str| {
        [
            (0, "start harmony"),
            (3000, inner),
            (5000, "harmony gain=0.8"),
            (6000, "stop harmony"),
            (7000, "start harmony"),
            (9000, "cut harmony"),
        ]
    };
    let want = sound(&flat, &steps("stop s1"), 10_000);
    let start = ["start song"];
    let got = sound(
        &[&nested[..], &start].concat(),
        &steps("stop stabs"),
        10_000,
    );
    alike(&got, &want, "stop stabs");
}

#[test]
fn echoes_end_without_a_click_when_their_group_goes() {
    for (how, after) in [
        ("remove stabs", 0.0),
        ("ungroup stabs", 0.0),
        ("remove harmony", 0.0),
        ("remove song", 0.0),
        ("ungroup all", 0.0),
        ("cut song", 0.0),
        ("wait 1 by c then ungroup stabs", 0.0),
        ("wait 1 by c then remove harmony", 0.0),
        // `stabs` goes on in the next one out, and rings there
        ("ungroup harmony", 0.125),
        ("ungroup song", 0.125),
        ("ungroup harmony.stabs", 0.125),
    ] {
        let mut r = rig(&[
            "voice s1 from \"dc\" gain=0.5",
            "group stabs { s1; delay d time=100ms fb=0 tone=20000 mix=0.5 }",
            "group harmony { stabs }",
            "group song on c { harmony }",
            "start song",
        ]);
        r.run(6000);
        let mut all = vec![level(&mut r, "stop stabs")];
        close(all[0], 0.125, "the echoes ring");
        r.line(how);
        all.extend(r.run(1500));
        let jump = |w: &[f32]| (w[1] - w[0]).abs();
        let most = all.windows(2).map(jump).fold(0.0, f32::max);
        assert!(most < 0.005, "{how}: a jump of {most}");
        assert!((all[1500] - after).abs() < 1e-4, "{how}: {}", all[1500]);
        agreed(&r);
    }
}

// ---- 12. sidechains, buffers and sends ----

#[test]
fn a_sidechain_and_a_buffer_hear_all_of_an_outer_group() {
    let voices = [
        UNEVEN,
        &["voice ducked from \"dc\" on c gain=0.6 { comp k thresh=-40db ratio=10 attack=1ms }"],
    ]
    .concat();
    let flat = ["group stabs", "group harmony on c { pads; s1 }"];
    let nested = ["group stabs { s1 }", "group harmony on c { pads; stabs }"];
    let after = ["group song on c { bass }", "harmony gain=0.5"];
    let start = (0, "start harmony ducked");
    let play = |groups: &[&str], last: &str, more: &[(usize, &str)]| {
        let lines = [
            &voices,
            groups,
            &after,
            &["buffer b from=harmony length=2b on c", last],
        ];
        sound(&lines.concat(), &[&[start], more].concat(), 7000)
    };
    let key = "ducked.k sidechain=harmony";
    let mut heard = Vec::new();
    for tap in ["post", "pre"] {
        let key = format!("{key} tap={tap}");
        let want = play(&flat, &key, &[]);
        alike(&play(&nested, &key, &[]), &want, &key);
        heard.push(want);
    }
    // it is really the group that ducks it, and `pre` is louder
    let own = play(&flat, "stop stabs", &[]);
    let differ = |a: &[f32], b: &[f32]| a.iter().zip(b).any(|(x, y)| (x - y).abs() > 0.01);
    assert!(differ(&heard[0], &heard[1]) && differ(&heard[0], &own));

    let steps = [
        (1000, "start b"),
        (3500, "stop harmony ducked"),
        (4000, "voice re from b on c"),
        (4000, "start re"),
    ];
    let want = play(&flat, "stop stabs", &steps);
    assert!(want[4500..5500].iter().any(|s| s.abs() > 0.02), "no take");
    alike(&play(&nested, "stop stabs", &steps), &want, "the buffer");

    // two levels up, through the group between
    let mut r = constants(&[
        "voice ducked from \"dc\" on c gain=0.4 { comp k thresh=-40db ratio=20 sidechain=song }",
        "start ducked",
    ]);
    let alone = level(&mut r, "ducked gain=0.4");
    let ducked = level(&mut r, "start stabs harmony song") - 0.35;
    assert!(ducked < alone * 0.5, "{ducked}, {alone} alone");
    agreed(&r);
}

#[test]
fn what_is_sent_to_an_inner_group_comes_back_through_the_outer_one() {
    for way in WAYS {
        // `solo` sounds at 0.1 and sends 0.1 to `stabs`
        let solo = "voice solo from \"dc\" on c gain=0.2 { send a to=stabs level=1 }";
        let mut r = rig(&[LEVELS, way, &[solo, "start song solo"]].concat());
        levels(
            &mut r,
            &[
                ("stop pads bass s1", 0.2),
                ("harmony gain=0.5", 0.15),
                ("stabs gain=0.5", 0.125),
                ("song gain=2", 0.15),
                ("mute harmony", 0.1),
                ("unmute harmony", 0.15),
                ("stop song", 0.1),
                ("start song and stop pads bass s1", 0.15),
                ("solo.a to=harmony", 0.2),
                ("solo.a to=harmony.stabs", 0.15),
                // and one from inside to a group around it
                ("remove solo.a", 0.1),
                ("s1 { send b to=song level=1 }", 0.1),
                ("start s1", 0.6),
            ],
        );
        reloaded(&song(&[
            "bass { send a to=stabs }",
            "s1 { send b to=song }",
        ]));
    }
    // a return: its echoes go through what is on the group around it
    let voices = [
        "voice s1 from \"buzz\" on c gain=0.5 { seq s 1 3 }",
        "s1 { send a to=room level=0.8 }",
    ];
    let steps = [(0, "start song s1"), (3200, "stop s1"), (4600, "cut song")];
    let flat = [
        "group room gain=0.5 { delay d time=15ms fb=0.7 mix=1; filter lo cutoff=700 gain=0.6 }",
        "group song on c",
    ];
    let nested = [
        "group room { delay d time=15ms fb=0.7 mix=1 }",
        "group song on c gain=0.5 { room; filter lo cutoff=700 gain=0.6 }",
    ];
    let want = sound(&[&flat[..], &voices].concat(), &steps[..2], 4600);
    assert!(want[4000..].iter().any(|s| s.abs() > 0.005), "no echo");
    let got = sound(&[&nested[..], &voices].concat(), &steps, 5600);
    alike(&got[..4600], &want, "the return");
    assert!(got[4850..].iter().all(|s| s.abs() < 1e-6), "after the cut");
}

// ---- 13. clocks and tunings ----

#[test]
fn an_inner_group_without_a_clock_follows_the_outer_one() {
    let voice = "voice s1 from \"click\" gain=0.4 { seq s 1 2 3 4 }";
    let steps = [
        (0, "start song"),
        (4600, "song on c"),
        (8300, "song on 700f"),
    ];
    let flat = [voice, "group song on 1500f { s1 }"];
    let want = sound(&flat, &steps, 12_000);
    near(&notes(&want[..4600], 0.2), &[0, 1500, 3000, 4500]);
    for way in WAYS {
        let more = [
            "voice pads from \"dc\" gain=0",
            "voice bass from \"dc\" gain=0",
        ];
        let lines = [&[voice], &more[..], way, &["song on 1500f"]].concat();
        alike(&sound(&lines, &steps, 12_000), &want, "on the outer clock");
    }
    // put in while it plays: from then on as a voice put in is
    let steps = |inner| [(0, "start song"), (0, inner), (2300, "song { inner }")];
    let late = |lines: &[&str], start, join: &str| {
        let steps = steps(start).map(|(at, l)| (at, l.replace("song { inner }", join)));
        let steps = steps.each_ref().map(|(at, l)| (*at, l.as_str()));
        sound(
            &[&["clock main 1000f", "start main"], lines].concat(),
            &steps,
            9000,
        )
    };
    let want = late(&[voice, "group song on 1500f"], "start s1", "song { s1 }");
    let lines = [voice, "group stabs { s1 }", "group song on 1500f"];
    alike(
        &late(&lines, "start stabs", "song { stabs }"),
        &want,
        "put in",
    );
}

#[test]
fn an_inner_group_with_a_clock_of_its_own_keeps_it() {
    let voice = "voice s1 from \"click\" gain=0.4 { seq s 1 2 3 4 }";
    for on in ["on 1500f", "on slow"] {
        let mut r = rig_with(
            vec![click()],
            &[
                "clock slow 1500f",
                "start slow",
                voice,
                &format!("group stabs {on} {{ s1 }}"),
                "group harmony { stabs }",
                "group song on c { harmony }",
                "start song",
            ],
        );
        near(&notes(&r.run_to(5000), 0.2), &[0, 1500, 3000, 4500]);
        // the outer one moves alone
        r.line("song on 700f");
        near(&notes(&r.run_to(7000), 0.2), &[1000]);
        agreed(&r);
        let text = state(&r.cp);
        assert_eq!(text.matches(on).count(), 1, "{text}");
    }
    let cp = song(&["stabs on 93b", "song on 124b"]);
    let text = state(&cp);
    assert!(text.contains("group stabs on 93b"), "{text}");
    assert!(text.contains("group harmony gain=0.5 {"), "{text}");
    reloaded(&cp);
}

#[test]
fn a_tuning_comes_from_the_nearest_group_that_has_one() {
    let mut r = rig(&[
        "tuning t19 edo=19",
        "tuning t24 edo=24",
        "tuning t6 edo=6",
        "voice s1 from \"dc\" { seq s 1..4 | melo s1 3 }",
        "group stabs { s1 }",
        "group harmony { stabs }",
        "group song on c tuning=t19 { harmony }",
        "start song",
    ]);
    for (line, edo) in [
        ("song gain=0.9", 19.0),
        ("harmony tuning=t24", 24.0),
        ("s1 tuning=t6", 6.0),
        ("s1 tuning=none", 24.0),
        ("stabs tuning=t6", 6.0),
        ("stabs tuning=none", 24.0),
        ("harmony tuning=none", 19.0),
        ("song tuning=t24", 24.0),
        ("ungroup harmony", 24.0),
        ("song tuning=t6", 6.0),
    ] {
        r.line(line);
        r.run(2000);
        agreed(&r);
        let id = vid(&r.cp, "stabs.s1");
        let pitch = &r.c.voices.get(id.index()).unwrap().state;
        let pitch = pitch.get_param(VoiceParam::Pitch);
        close(pitch, 3.0 * 12.0 / edo, line);
    }
}

// ---- 14. processes in an outer block ----

#[test]
fn what_moves_a_flat_group_moves_all_that_is_inside() {
    for (on_it, moves) in [
        ("{ lfo w to=gain depth=0.4 freq=3b }", "gain"),
        ("{ lfo w to=pitch depth=3st freq=2b shape=tri }", "pitch"),
        ("{ env e attack=2ms decay=15ms sustain=0.2 }", "gain"),
        (
            "{ env e to=pitch depth=12st decay=10ms sustain=0 }",
            "pitch",
        ),
        (
            "{ filter lo cutoff=400; env e to=lo.cutoff depth=3 decay=9ms sustain=0 }",
            "a filter, by an env",
        ),
        (
            "{ filter lo cutoff=400; lfo w to=lo.cutoff depth=2 freq=3b }",
            "a filter, by an lfo",
        ),
    ] {
        let set = format!("song {on_it}");
        let steps = [(0, "start song"), (5200, "stop s1"), (7100, "start stabs")];
        let flat_steps = [(0, "start song"), (5200, "stop s1"), (7100, "start s1")];
        let flat = [UNEVEN, &["group song on c { bass; pads; s1 }"]].concat();
        let still = sound(&flat, &flat_steps, 9000);
        let want = sound(&[&flat[..], &[&*set]].concat(), &flat_steps, 9000);
        assert!(still != want, "{moves} doesn't move");
        for way in WAYS {
            let got = sound(&[UNEVEN, way, &[&*set]].concat(), &steps, 9000);
            alike(&got, &want, moves);
        }
    }
}

#[test]
fn an_every_note_value_of_an_outer_group_sees_the_notes_inside() {
    for way in WAYS {
        let mut r = rig(&[
            &["voice s1 from \"dc\" { seq s 1 3 }"],
            &LEVELS[1..],
            way,
            &["song gain=(roll(0.1, 0.9) every note)", "start song"],
        ]
        .concat());
        let id = gid(&r.cp, "song");
        let mut at = |frame| {
            r.run_to(frame);
            r.c.groups.get(id.index()).unwrap().state.gain
        };
        // notes at 0, 2000 and 4000
        let gains = [500, 1900, 2100, 3900, 4100].map(&mut at);
        assert!(gains[0] == gains[1] && gains[2] == gains[3], "{gains:?}");
        assert!(gains[1] != gains[2] && gains[3] != gains[4], "{gains:?}");
        gains.iter().for_each(|g| within(*g, 0.1, 0.9));
    }
}

// ---- 15. taking out ----

#[test]
fn ungroup_leaves_the_groups_as_if_written_so() {
    let [stabs, harmony, _] = [GROUPS[0], GROUPS[1], GROUPS[2]];
    let empty = "group stabs gain=0.8 { crush c bits=6 }";
    let alone = "group harmony gain=0.5 { pads }";
    for (how, long) in [
        (
            "ungroup harmony",
            &[stabs, "group song { bass; pads; stabs }"][..],
        ),
        (
            "ungroup harmony.stabs",
            &[stabs, alone, "group song { bass; harmony; stabs }"],
        ),
        (
            "ungroup song.harmony.stabs",
            &[stabs, alone, "group song { bass; harmony; stabs }"],
        ),
        (
            "ungroup song.harmony",
            &[stabs, harmony, "group song { bass }"],
        ),
        ("ungroup song", &[stabs, harmony]),
        (
            "ungroup stabs",
            &["group harmony gain=0.5 { pads; s1 }", GROUPS[2]],
        ),
        (
            "ungroup stabs.s1",
            &[
                empty,
                "group harmony gain=0.5 { pads; stabs; s1 }",
                GROUPS[2],
            ],
        ),
        (
            "ungroup harmony.stabs.s1",
            &[
                empty,
                "group harmony gain=0.5 { pads; stabs; s1 }",
                GROUPS[2],
            ],
        ),
        ("ungroup harmony stabs", &["group song { bass; pads; s1 }"]),
        ("ungroup stabs harmony", &["group song { bass; pads; s1 }"]),
        ("ungroup all", &[]),
        ("ungroup song harmony stabs", &[]),
    ] {
        let mut cp = song(&[]);
        let id = vid(&cp, "stabs.s1");
        said(&mut cp, how);
        assert_eq!(state(&cp), state(&voices(long)), "{how}");
        assert_eq!(cp.engine_state.voices.len(), 3, "{how}");
        assert!(cp.engine_state.voices.contains_key(&id), "{how}");
        reloaded(&cp);
    }
}

#[test]
fn ungroup_isnt_heard_while_they_play() {
    // everything is on `main`: what leaves a group on another clock goes to
    // the next one out, and that is heard (`follow_tests`)
    let groups = [
        "group stabs { s1 }",
        "group harmony { pads; stabs }",
        "group song { bass; harmony }",
    ];
    let main = ["clock main 1500f"];
    let lines = [&main, UNEVEN, &groups].concat();
    let flat = ["group harmony { pads; s1 }", "group song { bass }"];
    let flat = [&main, UNEVEN, &flat].concat();
    let want = sound(&flat, &[(0, "start song harmony")], 12_000);
    for how in [
        "ungroup stabs",
        "ungroup stabs.s1",
        "ungroup harmony.stabs",
        "ungroup harmony",
        "ungroup song.harmony",
        "ungroup song",
        "ungroup all",
        "ungroup harmony.stabs and ungroup song.stabs",
        "wait 1 by c then ungroup harmony",
        "wait 1 by c then ungroup harmony.stabs",
    ] {
        let got = sound(&lines, &[(0, "start song"), (4300, how)], 12_000);
        alike(&got, &want, how);
    }
}

#[test]
fn what_was_silent_stays_silent_when_its_group_dissolves() {
    for (steps, starts) in [
        (
            &[("stop harmony", 0.05), ("ungroup harmony", 0.05)][..],
            "start stabs pads",
        ),
        (
            &[("pause harmony", 0.05), ("ungroup harmony", 0.05)],
            "start stabs pads",
        ),
        (
            &[("pause song", 0.0), ("ungroup song", 0.0)],
            "start harmony bass",
        ),
        (
            &[("pause song", 0.0), ("ungroup song.harmony", 0.0)],
            "start harmony song",
        ),
        (&[("stop stabs", 0.15), ("ungroup stabs", 0.15)], "start s1"),
        (&[("pause song", 0.0), ("ungroup all", 0.0)], "start all"),
    ] {
        let mut r = constants(&["start song"]);
        levels(&mut r, steps);
        levels(&mut r, &[(starts, 0.35)]);
    }
}

#[test]
fn one_by_that_name_already_there_stays_and_the_other_goes() {
    for how in [
        "ungroup stabs",
        "ungroup stabs.s1",
        "ungroup harmony.stabs.s1",
    ] {
        let mut cp = song(&["harmony { s1 }", "harmony.s1 gain=0.15"]);
        let stays = vid(&cp, "harmony.s1");
        said(&mut cp, how);
        assert_eq!(vid(&cp, "harmony.s1"), stays, "{how}");
        assert_eq!(mirror_gain(&cp, "harmony.s1"), 0.15, "{how}");
        assert_eq!(cp.engine_state.voices.len(), 3, "{how}");
        reloaded(&cp);
    }
    // to the top level: one that has a twin in another group goes
    let mut cp = song(&["group dub { s1 }", "dub.s1 gain=0.15", "ungroup song"]);
    let stays = vid(&cp, "dub.s1");
    said(&mut cp, "ungroup harmony stabs");
    assert!(!there(&cp, "s1") && there(&cp, "pads"));
    assert_eq!(vid(&cp, "dub.s1"), stays);
    said(&mut cp, "ungroup all");
    assert_eq!(mirror_gain(&cp, "s1"), 0.15);
    assert_eq!(cp.engine_state.voices.len(), 3);
    assert!(cp.engine_state.groups.is_empty());
}

// ---- 16. removing ----

#[test]
fn remove_takes_all_that_is_inside() {
    let [_, pads, bass] = [VOICES[0], VOICES[1], VOICES[2]];
    let alone = "group harmony gain=0.5 { pads }";
    for (how, long) in [
        ("remove song", &[][..]),
        ("remove all", &[]),
        ("remove harmony", &[bass, "group song { bass }"]),
        ("remove song.harmony", &[bass, "group song { bass }"]),
        ("remove stabs", &[pads, bass, alone, GROUPS[2]]),
        ("remove harmony.stabs", &[pads, bass, alone, GROUPS[2]]),
        ("remove stabs harmony", &[bass, "group song { bass }"]),
    ] {
        let cp = song(&[how]);
        assert_eq!(state(&cp), state(&made_with(long)), "{how}");
    }
    // the one in another group stays
    let cp = song(&["group dub { s1 }", "remove harmony"]);
    assert!(there(&cp, "dub.s1") && !has_group(&cp, "stabs"));
    assert_eq!(cp.engine_state.voices.len(), 2);
    // made again, it plays again
    for how in ["remove song", "remove all", "wait 1 by c then remove song"] {
        let mut r = constants(&[]);
        for _ in 0..3 {
            levels(&mut r, &[("start song", 0.35)]);
            r.line(how);
            close(*r.run(1600).last().unwrap(), 0.0, how);
            agreed(&r);
            assert!(r.cp.engine_state.voices.is_empty(), "{how}");
            assert!(r.cp.engine_state.groups.is_empty(), "{how}");
            for line in LEVELS.iter().chain(WAYS[0]) {
                // `remove all` took the clock too
                if how == "remove all" && line.starts_with("group song") {
                    r.line("clock c 1000f and start c");
                }
                r.line(line);
            }
        }
    }
}

#[test]
fn what_named_something_inside_says_so_once() {
    let mut cp = song(&[
        "voice solo from \"snare\" { send a to=stabs; comp k sidechain=s1 }",
        "seq p 1 2 | trig stabs, trig solo",
    ]);
    let text = said(&mut cp, "remove song");
    for (code, n) in [("W110", 2), ("W102", 1), ("W103", 0)] {
        assert_eq!(text.matches(code).count(), n, "{code}: {text}");
    }
    let text = state(&cp);
    assert!(
        text.contains("to=none") && !text.contains("stabs"),
        "{text}"
    );
    reloaded(&cp);
}

// ---- 17. lines that wait, `then` and scripts ----

#[test]
fn groups_put_together_by_waiting_lines_in_any_order() {
    let joins = ["song { harmony }", "harmony { stabs }", "stabs { s1 }"];
    for order in [
        [1, 2, 3],
        [1, 3, 2],
        [2, 1, 3],
        [2, 3, 1],
        [3, 1, 2],
        [3, 2, 1],
    ] {
        let mut r = rig(&[
            LEVELS,
            &[
                "s1 on c",
                "group stabs on c",
                "group harmony on c { pads }",
                "group song on c { bass }",
                "start song harmony stabs s1",
            ],
        ]
        .concat());
        for (join, beat) in joins.iter().zip(order) {
            r.line(&format!("wait {beat} by c then {join}"));
        }
        // all of it plays throughout, wherever it is
        let out = r.run_to(4500);
        let low = out.iter().position(|s| (s - 0.35).abs() > 1e-3);
        assert_eq!(low, None, "{order:?}");
        agreed(&r);
        assert!(there(&r.cp, "stabs.s1"), "{order:?}");
        assert!(all_told(&mut r).trim().is_empty(), "{order:?}");
        // and it is one thing now
        levels(&mut r, &[("harmony gain=0", 0.05), ("stop song", 0.0)]);
    }
}

#[test]
fn a_group_made_by_a_waiting_line_goes_into_one_made_later() {
    let mut r = rig(&[
        LEVELS,
        &[
            "wait 1 by c then group stabs { s1 }",
            "wait 2 by c then group harmony { pads; stabs }",
            "wait 3 by c then group song on c { bass; harmony } then start song",
        ],
    ]
    .concat());
    r.run_to(1500);
    assert!(there(&r.cp, "stabs.s1") && !there(&r.cp, "harmony.pads"));
    r.run_to(2500);
    r.line("harmony.stabs gain=0.5");
    close(*r.run_to(2990).last().unwrap(), 0.0, "nothing plays yet");
    close(*r.run_to(4500).last().unwrap(), 0.25, "all of it");
    agreed(&r);
    let want = rig(&[LEVELS, WAYS[0], &["stabs gain=0.5"]].concat());
    assert_eq!(state(&r.cp), state(&want.cp));
}

/// `stabs` (0.2) beside `a`, which halves, and `b`, which quarters.
fn two_outer() -> Rig {
    rig(&[
        LEVELS[0],
        "group stabs on c { s1 }",
        "group a on c gain=0.5",
        "group b on c gain=0.25",
        "start stabs a b",
    ])
}

#[test]
fn a_waiting_line_takes_a_group_out_and_puts_it_in_another() {
    let mut r = two_outer();
    r.line("wait 1 by c then a { stabs }");
    r.line("wait 3 by c then ungroup a.stabs then b { stabs }");
    for (frame, want) in [(900, 0.2), (2900, 0.1), (3900, 0.05)] {
        close(*r.run_to(frame).last().unwrap(), want, "the level");
    }
    agreed(&r);
    r.line("b.stabs gain=0.5");
    close(level(&mut r, "stop a"), 0.025, "in b");
}

#[test]
fn two_waiting_lines_put_one_group_in_both_as_they_do_a_voice() {
    // `s1` itself, and then the group it is in
    let voice = || {
        rig(&[
            LEVELS[0],
            "s1 on c",
            "group a on c gain=0.5",
            "group b on c gain=0.25",
            "start s1 a b",
        ])
    };
    let makes: [(&str, &dyn Fn() -> Rig); 2] = [("s1", &voice), ("stabs", &two_outer)];
    for (name, make) in makes {
        // (beat, group) of each line, in the order typed, and what sounds in
        // between: the first one typed moves it, the second one copies it
        for (first, second, between) in [
            ((3, "a"), (1, "b"), 0.25),
            ((1, "b"), (3, "a"), 0.05),
            ((3, "b"), (1, "a"), 0.3),
            ((1, "a"), (3, "b"), 0.1),
        ] {
            let what = format!("{name}: {first:?}, {second:?}");
            let mut r = make();
            for (beat, group) in [first, second] {
                r.line(&format!("wait {beat} by c then {group} {{ {name} }}"));
            }
            for (frame, want) in [(900, 0.2), (2900, between), (3900, 0.15)] {
                close(*r.run_to(frame).last().unwrap(), want, &what);
            }
            agreed(&r);
            let gain = if name == "s1" { 0.2 } else { 0.5 };
            let half = format!("a.{name} gain={gain}");
            levels(&mut r, &[(&half, 0.1), ("stop b", 0.05), ("stop a", 0.0)]);
        }
    }
}

#[test]
fn a_waiting_line_that_would_close_a_circle_does_nothing_and_says_so() {
    let mut r = rig(&[
        &LEVELS[..2],
        &[
            "group a on c gain=0.5 { s1 }",
            "group b on c gain=0.25 { pads }",
            "start a b",
            "wait 2 by c then b { a }",
        ],
    ]
    .concat());
    let mut said = r.line("a { b }");
    // `pads` through both, `s1` through `a`: 0.0125 and 0.1
    for frame in [1500, 4500] {
        close(*r.run_to(frame).last().unwrap(), 0.1125, "in a");
        agreed(&r);
    }
    said.push_str(&all_told(&mut r));
    assert_eq!(said.matches("W103").count(), 1, "{said}");
    levels(
        &mut r,
        &[("stop b", 0.1), ("start b", 0.1125), ("stop a", 0.0)],
    );
}

#[test]
fn a_waiting_remove_or_ungroup_takes_what_is_in_it_then() {
    for (line, after) in [("remove harmony", 0.05), ("ungroup harmony", 0.37)] {
        let mut r = constants(&["voice late from \"dc\" gain=0.04", "start song"]);
        r.line(&format!("wait 2 by c then {line}"));
        // (typed now, so it is in by then)
        r.line("group more { late }");
        r.line("harmony { more } and start more");
        close(*r.run_to(1900).last().unwrap(), 0.37, "before");
        close(*r.run_to(3900).last().unwrap(), after, line);
        agreed(&r);
        assert!(!has_group(&r.cp, "harmony"), "{line}");
        let left = has_group(&r.cp, "more") && has_group(&r.cp, "stabs");
        assert_eq!(left, line.starts_with("ungroup"), "{line}");
        levels(&mut r, &[("stop song", 0.0)]);
    }
    // when a fade ends
    let mut r = constants(&["start song"]);
    r.line("harmony gain=0 over 2b then remove harmony then bass gain=0.4");
    within(*r.run_to(1000).last().unwrap(), 0.15, 0.25);
    assert!(has_group(&r.cp, "stabs"));
    close(*r.run_to(3000).last().unwrap(), 0.2, "only bass");
    assert!(!has_group(&r.cp, "harmony") && !has_group(&r.cp, "stabs"));
    assert_eq!(r.cp.engine_state.voices.len(), 1);
    agreed(&r);
}

#[test]
fn a_script_plays_them_as_the_lines_typed() {
    let mut r = rig(&[]);
    r.script(
        "group song on c {\n\
         \x20 voice bass from \"dc\" gain=0.1\n\
         \x20 group harmony {\n\
         \x20   voice pads from \"dc\" gain=0.2\n\
         \x20   group stabs { voice s1 from \"dc\" gain=0.4 }\n\
         \x20 }\n\
         }\n\
         start song\n\
         wait 2 by c\n\
         harmony gain=0.5\n\
         harmony.stabs.s1 gain=0.2\n\
         wait 2 by c\n\
         ungroup harmony.stabs\n\
         group late { voice low from \"dc\" gain=0.04 }\n\
         harmony { late }\n\
         start late\n\
         wait 2 by c\n\
         remove harmony\n",
    );
    for (frame, want) in [
        (1900, 0.35),
        // 0.05 + (0.1 + 0.1) / 2
        (3900, 0.15),
        // 0.05 + 0.1 + (0.1 + 0.02) / 2
        (5900, 0.21),
        (7900, 0.15),
    ] {
        close(*r.run_to(frame).last().unwrap(), want, "the level");
    }
    assert!(r.log.is_empty(), "{:?}", r.log);
    agreed(&r);
}

#[test]
fn a_group_put_into_one_that_plays_plays_on() {
    let mut r = rig(&[
        LEVELS,
        &[
            "group song on c { bass }",
            "group stabs on c { s1 }",
            "group late on c { pads }",
            "start song stabs",
        ],
    ]
    .concat());
    levels(
        &mut r,
        &[
            ("song { stabs }", 0.25),
            // one that isn't playing stays so
            ("song { late }", 0.25),
            ("start late", 0.35),
            ("stop song", 0.0),
            ("start song", 0.35),
            // into one that isn't playing: silent until that plays
            ("group more on c", 0.35),
            ("ungroup song.late", 0.35),
            ("more { late }", 0.25),
            ("start more", 0.35),
        ],
    );
    // it goes on where it was in its pattern
    let lines = [
        UNEVEN,
        &["group song on c { bass; pads }", "group stabs on c { s1 }"],
    ];
    let start = (0, "start song stabs");
    let want = sound(&lines.concat(), &[start], 9000);
    let got = sound(&lines.concat(), &[start, (2700, "song { stabs }")], 9000);
    alike(&got, &want, "put in");
}

// ---- `state` ----

#[test]
fn state_loads_back_whatever_is_inside() {
    for lines in [
        &[][..],
        &["harmony on 93b", "stabs in 8", "song on 124b"],
        &["mute stabs", "mute harmony", "mute s1"],
        &[
            "stop stabs.c",
            "harmony { filter f; delay d }",
            "stop harmony.f",
        ],
        &["harmony { seq x 1 2 }", "stabs { seq y 1 3 | trig pads }"],
        &["harmony { lfo w to=gain depth=0.3; env e to=pitch depth=2st }"],
        &[
            "harmony gain=(roll(0.1, 0.4) every note)",
            "stabs gain=0.3 = roll(0.1, 0.4)",
        ],
        &["tuning ji edo=19", "harmony tuning=ji", "s1 tuning=ji"],
        &["bass { comp k sidechain=harmony; send a to=stabs }"],
        &["harmony { comp k sidechain=stabs }", "buffer b from=stabs"],
        &["harmony { s1 }", "group dub { stabs.s1 }", "s1 pan=0.2"],
        &[
            "song { group more { group empty } }",
            "voice x from \"kick\" on stabs",
        ],
    ] {
        let cp = song(lines);
        let mut again = reloaded(&cp);
        // it is the same inside, not only on paper
        for line in ["song.harmony.stabs gain=0.35", "remove harmony"] {
            said(&mut again, line);
            assert_eq!(
                state(&again),
                state(&song(&[lines, &[line]].concat())),
                "{lines:?}"
            );
        }
    }
}

#[test]
fn state_of_a_group_prints_everything_inside() {
    let cp = song(&["mute stabs", "stabs { seq y 1 3 | trig pads }"]);
    let text = state_of(&cp, "harmony");
    for want in [
        "group harmony gain=0.5 {",
        "  voice pads from \"hat\" gain=0.2",
        "  group stabs gain=0.8 {",
        "    voice s1 from \"kick\" gain=0.4",
        "    crush c bits=6",
        "filter lo",
        "seq s 1 3",
        "seq stabs.y 1 3 | trig pads",
    ] {
        assert!(text.contains(want), "no '{want}' in:\n{text}");
    }
    let muted = |l: &str| l.starts_with("mute ") && l.ends_with("stabs");
    assert!(text.lines().any(muted), "{text}");
    assert!(!text.contains("bass") && !text.contains("song"), "{text}");
    let text = state_of(&cp, "stabs");
    assert!(
        text.contains("seq s 1 3") && !text.contains("hat"),
        "{text}"
    );
}

// ---- what must not change ----

#[test]
fn guard_only_voices_and_groups_go_into_a_group() {
    let mut cp = voices(&["clock k 93b", "seq p 1 2 | trig s1", "group g { bass }"]);
    refused(&mut cp, "g { k }", Code::WrongType);
    refused(&mut cp, "g { p }", Code::WrongType);
    refused(&mut cp, "g { nope }", Code::UnknownName);
    refused(&mut cp, "group new { nope }", Code::UnknownName);
    refused(&mut cp, "g.bass.nope gain=1", Code::UnknownName);
    refused(&mut cp, "nope.g gain=1", Code::UnknownName);
}

#[test]
fn guard_flat_groups_play_as_they_did() {
    let mut r = rig(&[
        LEVELS,
        &["group a on c { s1; pads }", "group b on c { bass; pads }"],
    ]
    .concat());
    levels(
        &mut r,
        &[
            ("start a", 0.3),
            ("start b", 0.45),
            ("a gain=0.5", 0.3),
            ("mute b", 0.15),
            ("stop a", 0.0),
            ("unmute b", 0.15),
            ("pause b.pads", 0.05),
            ("pause b", 0.0),
            ("resume b", 0.05),
            ("start all", 0.3),
            ("mute all", 0.0),
            ("unmute all", 0.3),
            ("remove a", 0.15),
            ("ungroup b", 0.15),
            ("stop all", 0.0),
        ],
    );
    reloaded(&voices(&["group a { s1; pads }", "group b { bass; pads }"]));
    // a group on a clock of its own, and a seq that starts it again
    let mut r = rig_with(
        vec![click()],
        &[
            "voice s1 from \"click\" gain=0.4 { seq s 1 2.5 }",
            "group g on 1500f gain=0.5 { s1; filter f mix=0 }",
            "seq x on c 3 | trig g",
            "start g",
        ],
    );
    near(&notes(&r.run_to(7000), 0.1), &[0, 2000, 2250, 6000]);
    let text = state(&r.cp);
    let want = "\
group g on 1500f gain=0.5 {
  voice s1 from \"click\" gain=0.4
  filter f mix=0
}
s1 { seq s 1 2.5 }";
    assert!(text.contains(want), "{text}");
    agreed(&r);
}

#[test]
fn guard_ungroup_of_a_flat_group_isnt_heard() {
    // (on `main`, where what leaves it stays)
    let flat = ["group g { bass; pads; s1 }"];
    let flat = [&["clock main 1500f"], UNEVEN, &flat].concat();
    let want = sound(&flat, &[(0, "start g")], 9000);
    for how in ["ungroup g", "ungroup g.s1", "wait 1 by c then ungroup g"] {
        let got = sound(&flat, &[(0, "start g"), (4300, how)], 9000);
        alike(&got, &want, how);
    }
}
