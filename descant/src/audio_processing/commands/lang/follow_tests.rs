//! FOLLOW's tests: which tempo a voice or group plays at, `on` and `follow=`.
//! Numbers in the section comments are the plan's details.
//!
//! `s1` sounds on every beat. A test plays it where the plan puts it and
//! compares with an `s1` in no group that is moved with `s1 on X`, which
//! works as it always did.

use super::Code;
use super::groups_tests::{click, close, reloaded};
use super::nested_tests::{agreed, alike, all_told, notes, sound};
use super::reroll_tests::*;
use crate::audio_processing::commands::testing::*;
use crate::audio_processing::commands::*;
use crate::audio_processing::test_util::{render, track};

// ---- helpers ----

/// Clocks and what else can be followed: the voice `solo` and the group
/// `drums`, which aren't heard. `main` is where they are with nothing said.
const TEMPOS: &[&str] = &[
    "clock main 700f",
    "clock slow 1500f",
    "clock mid 1100f",
    "clock quick 800f",
    "clock far 900f",
    "start slow mid quick far",
    "voice solo from \"dc\" on 1300f gain=0",
    "group drums on 1700f { voice tom from \"dc\" gain=0 }",
    "start solo drums",
];

/// `s1` with `more` said about it. It sounds at 0.2 on every beat.
fn s1(more: &str) -> String {
    format!("voice s1 from \"click\" {more} gain=0.4 {{ seq s 1 2 3 4 }}")
}

fn play(lines: &[&str], steps: &[(usize, &str)], until: usize) -> Vec<f32> {
    sound(&[TEMPOS, lines].concat(), steps, until)
}

/// `s1` in no group, moved to each clock at its frame.
fn moved(at: &[(usize, &str)], until: usize) -> Vec<f32> {
    let lines: Vec<String> = at.iter().map(|(_, c)| format!("s1 on {c}")).collect();
    let mut steps: Vec<(usize, &str)> = Vec::new();
    for ((frame, _), line) in at.iter().zip(&lines) {
        steps.push((*frame, line));
        if *frame == 0 {
            steps.push((0, "start s1"));
        }
    }
    play(&[&s1("")], &steps, until)
}

/// `lines` are played, and at each frame a line is typed that leaves `s1` on
/// that clock.
fn goes(lines: &[&str], steps: &[(usize, &str, &str)], until: usize) {
    let typed: Vec<_> = steps.iter().map(|s| (s.0, s.1)).collect();
    let clocks: Vec<_> = steps.iter().map(|s| (s.0, s.2)).collect();
    let got = play(lines, &typed, until);
    alike(
        &got,
        &moved(&clocks, until),
        &format!("{lines:?} {steps:?}"),
    );
}

/// The frames from one note of `s1` to the next, if they are all the same.
fn beat(out: &[f32], what: &str) -> usize {
    let at = notes(out, 0.2);
    assert!(at.len() > 2, "{what}: notes at {at:?}");
    let gap = at[1] - at[0];
    let even = |w: &[usize]| (w[1] - w[0]).abs_diff(gap) <= 2;
    assert!(at.windows(2).all(even), "{what}: notes at {at:?}");
    gap
}

/// `s1` sounds on each beat of a clock that began with `out`.
fn beats_of(out: &[f32], frames: usize, what: &str) {
    let want: Vec<usize> = (0..out.len()).step_by(frames).collect();
    let got = notes(out, 0.2);
    let same = got.len() == want.len();
    let same = same && got.iter().zip(&want).all(|(g, w)| g.abs_diff(*w) <= 2);
    assert!(same, "{what}: notes at {got:?}, not {want:?}");
}

/// The engine's rate of what `voice` hears, in bpm.
fn hears(r: &Rig, voice: &str) -> f32 {
    r.bpm(r.cp.engine_state.voices[&vid(&r.cp, voice)].tempo)
}

fn refused_naming(cp: &mut CmdProcessor, line: &str, code: Code, words: &[&str]) {
    let e = refused(cp, line, code);
    for w in words {
        assert!(e.message.contains(w), "{line}: no {w} in '{}'", e.message);
    }
}

// ---- the table ----

/// What is said about a voice (level 0) or the group around it (1), the one
/// around that (2)...: its `on` with the frames of it, and its `follow=`.
type Said = (Option<(&'static str, usize)>, &'static str);

const OWN: [[(&str, usize); 2]; 4] = [
    [("on 1400f", 1400), ("on slow", 1500)],
    [("on 1350f", 1350), ("on quick", 800)],
    [("on 1250f", 1250), ("on c", 1000)],
    [("on 1650f", 1650), ("on far", 900)],
];
const FOLLOW: [(&str, usize); 3] = [
    ("follow=mid", 1100),
    ("follow=solo", 1300),
    ("follow=drums", 1700),
];

/// The table of the plan. None: it has no tempo to give (detail 1).
fn table(levels: &[Said]) -> Option<usize> {
    let ((own, follow), out) = levels.split_first()?;
    let own = own.map(|(_, frames)| frames);
    match *follow {
        "" | "follow=own" => own.or_else(|| table(out)),
        "follow=group" => table(out).or(own),
        name => FOLLOW.iter().find(|f| f.0 == name).map(|f| f.1),
    }
}

/// The lines that make it, in one of four orders.
fn made(levels: &[Said], way: usize) -> Vec<String> {
    let on = |l: &Said| l.0.map_or("", |o| o.0);
    let name = |i: usize| match i {
        0 => "s1".to_string(),
        _ => format!("g{i}"),
    };
    let depth = levels.len();
    let nest = (1..depth).map(|i| format!("g{i} {{ {} }}", name(i - 1)));
    let mut lines = Vec::new();
    match way {
        // all said where they are made, from the inside
        0 => {
            for (i, l) in levels.iter().enumerate() {
                let said = format!("{} {}", on(l), l.1);
                lines.push(match i {
                    0 => s1(&said),
                    _ => format!("group g{i} {said} {{ {} }}", name(i - 1)),
                });
            }
        }
        // the same, from the outside
        1 => {
            for (i, l) in levels.iter().enumerate().skip(1).rev() {
                lines.push(format!("group g{i} {} {}", on(l), l.1));
            }
            lines.push(s1(&format!("{} {}", on(&levels[0]), levels[0].1)));
            lines.extend(nest.rev());
        }
        // made and put together first; said from the inside, or the outside
        _ => {
            lines.push(s1(""));
            lines.extend((1..depth).map(|i| format!("group g{i}")));
            lines.extend(nest);
            let mut said = Vec::new();
            for (i, l) in levels.iter().enumerate() {
                let both = [on(l), l.1].map(|t| (!t.is_empty()).then_some(t));
                said.extend(both.iter().flatten().map(|t| format!("{} {t}", name(i))));
            }
            if way == 3 {
                said.reverse();
            }
            lines.extend(said);
        }
    }
    lines.push(format!("start {}", name(depth - 1)));
    lines
}

/// Every `step`th way to say `follows` or nothing at each of `depth` levels.
fn every(depth: usize, follows: &[&'static str], step: usize) {
    let each = 3 * follows.len();
    for case in (0..each.pow(depth as u32)).step_by(step) {
        let levels: Vec<Said> = (0..depth)
            .map(|i| {
                let n = case / each.pow(i as u32) % each;
                let own = [None, Some(OWN[i][0]), Some(OWN[i][1])][n % 3];
                (own, follows[n / 3])
            })
            .collect();
        let want = table(&levels).unwrap_or(700);
        let lines = made(&levels, (case / step) % 4);
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        let mut r = rig_with(vec![click()], &[TEMPOS, &lines].concat());
        beats_of(&r.run(4400), want, &format!("{lines:?}"));
        agreed(&r);
    }
}

#[test]
fn what_a_voice_plays_at() {
    let all = [
        "",
        "follow=own",
        "follow=group",
        "follow=mid",
        "follow=solo",
        "follow=drums",
    ];
    // in no group, and in one that has a tempo or none
    every(1, &all, 1);
    every(2, &all, 5);
}

#[test]
fn what_a_group_two_or_three_deep_plays_at() {
    every(3, &["", "follow=group", "follow=mid"], 7);
    every(4, &["", "follow=group", "follow=drums"], 61);
}

// ---- the plan's examples ----

/// The lines of an example: what `voice` hears after each one, in bpm. Once
/// with the rates as they are, and once ten times as fast to hear them.
fn example(lines: &[&str], voice: &str, steps: &[(&str, f32, bool)]) {
    let mut r = rig_with(vec![click()], lines);
    r.line("start all");
    let fast = |l: &str| {
        let ten = |w: &str| match w.strip_suffix('b').map(str::parse::<u32>) {
            Some(Ok(n)) => format!("{n}0b"),
            _ => w.to_string(),
        };
        l.split(' ').map(ten).collect::<Vec<_>>().join(" ")
    };
    let quick: Vec<String> = lines.iter().map(|l| fast(l)).collect();
    let quick: Vec<&str> = quick.iter().map(String::as_str).collect();
    let mut q = rig_with(vec![click()], &quick);
    q.line("start all");
    for (line, bpm, warns) in steps {
        let mut text = String::new();
        if !line.is_empty() {
            text = r.line(line);
            q.line(&fast(line));
        }
        assert_eq!(
            text.matches("W115").count(),
            *warns as usize,
            "{line}: {text}"
        );
        let got = hears(&r, voice);
        assert!((got - bpm).abs() < 0.01, "{line}: {got}, not {bpm}");
        agreed(&r);
        r.run(300);
        agreed(&r);
        let gap = beat(&q.run(15_000)[1..], line) as f32;
        let want = 48_000.0 * 6.0 / bpm;
        assert!((gap - want).abs() < 2.0, "{line}: {gap} frames, not {want}");
    }
}

#[test]
fn the_plans_first_example() {
    let on = "gain=0.4 { seq s 1 2 3 4 }";
    let off = "gain=0";
    for (kick, hat, voice) in [(off, on, "hat"), (on, off, "kick")] {
        let kick = format!("voice kick from \"click\" {kick}");
        let hat = format!("voice hat from \"click\" {hat}");
        let lines = [&*kick, &*hat, "group drums on 124b { kick; hat }"];
        let mut steps = [
            ("", 124.0, false),
            ("hat on 80b", 80.0, false),
            ("hat follow=group", 124.0, false),
            ("hat on 90b", 124.0, true),
            ("hat follow=own", 90.0, false),
        ];
        if voice == "kick" {
            steps.iter_mut().for_each(|s| s.1 = 124.0);
        }
        example(&lines, &format!("drums.{voice}"), &steps);
    }
}

#[test]
fn the_plans_second_example() {
    let voice = s1("");
    let lines = [
        &*voice,
        "group stabs on 93b { s1 }",
        "group song on 124b { stabs }",
    ];
    let steps = [
        ("", 93.0, false),
        ("stabs follow=group", 124.0, false),
        ("ungroup song.stabs", 93.0, false),
    ];
    example(&lines, "stabs.s1", &steps);
}

// ---- 1, 2. worked out again when something changes ----

#[test]
fn a_change_further_out_arrives_and_the_nearest_tempo_counts() {
    let voice = s1("");
    let lines = [
        &*voice,
        "group stabs { s1 }",
        "group harmony { stabs }",
        "group song on c { harmony }",
    ];
    let steps = [
        (0, "start song", "c"),
        (2300, "song on slow", "slow"),
        (6200, "harmony on mid", "mid"),
        (8100, "song on quick", "mid"),
        (10_300, "harmony follow=group", "quick"),
        (12_700, "song follow=solo", "solo"),
        (16_100, "stabs on slow", "slow"),
        (19_300, "stabs follow=group", "solo"),
        (22_100, "song follow=own", "quick"),
        (24_500, "harmony follow=own", "mid"),
        (27_100, "s1 on c", "c"),
        (30_300, "s1 follow=group", "mid"),
        (33_200, "s1 follow=drums", "drums"),
        (37_100, "song on far", "drums"),
        (41_300, "s1 follow=own", "c"),
    ];
    goes(&lines, &steps, 44_000);
}

// ---- 2, 3. put in a group, and taken out ----

#[test]
fn a_voice_goes_in_and_out_of_groups_while_it_plays() {
    // on its own, in `song` (on c), in `stabs` (on slow) and in `bare`
    for (said, [own, song, stabs, bare]) in [
        ("", ["main", "c", "slow", "main"]),
        ("follow=group", ["main", "c", "slow", "main"]),
        ("on quick", ["quick"; 4]),
        ("on quick follow=group", ["quick", "c", "slow", "quick"]),
        ("on quick follow=mid", ["mid"; 4]),
        ("follow=solo", ["solo"; 4]),
    ] {
        let voice = s1(said);
        let lines = [
            &*voice,
            "group song on c",
            "group stabs on slow",
            "group bare",
        ];
        for [out1, out2, out3] in [
            ["ungroup song.s1", "ungroup stabs.s1", "ungroup bare.s1"],
            ["ungroup song", "ungroup stabs", "ungroup bare"],
            ["ungroup all"; 3],
        ] {
            let steps = [
                (0, "start s1 song", own),
                (2300, "song { s1 }", song),
                (5200, out1, own),
                (8300, "group stabs on slow { s1 } and start stabs", stabs),
                (12_100, out2, own),
                (15_200, "group bare { s1 } and start bare", bare),
                (18_100, out3, own),
            ];
            goes(&lines, &steps, 21_000);
        }
    }
}

#[test]
fn out_of_an_inner_group_it_goes_to_the_next_one_out() {
    let voice = s1("");
    for (stabs, how, clocks) in [
        // `s1` itself, up through all of them
        (
            "on slow",
            ["ungroup stabs.s1", "ungroup harmony.s1", "ungroup song.s1"],
            ["slow", "mid", "c", "main"],
        ),
        // the group it is in
        (
            "",
            [
                "ungroup harmony.stabs",
                "ungroup song.stabs",
                "ungroup stabs",
            ],
            ["mid", "c", "main", "main"],
        ),
        (
            "on slow follow=group",
            [
                "ungroup harmony.stabs",
                "ungroup song.stabs",
                "ungroup stabs",
            ],
            ["mid", "c", "slow", "main"],
        ),
        // the ones around it
        (
            "",
            ["ungroup harmony", "ungroup song", "ungroup stabs"],
            ["mid", "c", "main", "main"],
        ),
        (
            "on slow",
            ["ungroup harmony", "ungroup stabs", "ungroup song"],
            ["slow", "slow", "c", "main"],
        ),
        (
            "on slow",
            ["ungroup song", "ungroup stabs", "ungroup harmony"],
            ["slow", "slow", "mid", "main"],
        ),
    ] {
        let stabs = format!("group stabs {stabs} {{ s1 }}");
        let lines = [
            &*voice,
            &*stabs,
            "group harmony on mid { stabs }",
            "group song on c { harmony }",
        ];
        let steps = [
            (0, "start song", clocks[0]),
            (3300, how[0], clocks[1]),
            (7200, how[1], clocks[2]),
            (10_400, how[2], clocks[3]),
        ];
        goes(&lines, &steps, 13_000);
        let steps = [(0, "start song", clocks[0]), (3300, "ungroup all", "main")];
        goes(&lines, &steps, 7000);
    }
}

// ---- 4. following a voice, a group or a clock ----

#[test]
fn follow_with_a_name_does_what_on_does_and_keeps_its_own() {
    let kick = "voice kick from \"dc\" gain=0";
    let groups = ["group band on mid", "group song on c", "start band song"];
    for (said, own) in [("on slow follow=kick", Some("slow")), ("on kick", None)] {
        let alone = s1(said);
        // through another voice, and through the group around it
        let via = format!("voice via from \"dc\" gain=0 {said}");
        let via_s1 = s1(&said.replace("kick", "via"));
        let inside = s1("");
        let group = format!("group stabs {said} {{ s1 }}");
        for (lines, who) in [
            (vec![kick, &alone], "s1"),
            (vec![kick, &via, &via_s1], "s1"),
            (vec![kick, &inside, &group], "stabs"),
        ] {
            let lines = [&lines[..], &groups].concat();
            let start = format!("start kick {who}");
            let mut steps = vec![
                (0, &*start, "main"),
                (2300, "kick on slow", "slow"),
                (6100, "kick follow=mid", "mid"),
                (9200, "kick follow=own", "slow"),
                (13_300, "kick follow=group", "slow"),
                (16_100, "band { kick }", "mid"),
                (19_400, "band on quick", "quick"),
                (22_100, "band follow=song", "c"),
                (25_300, "ungroup band.kick", "slow"),
            ];
            let back = format!("{who} follow=own");
            if let Some(own) = own {
                steps.push((29_200, "kick on mid", "mid"));
                steps.push((29_900, "kick follow=own", "mid"));
                steps.push((33_100, &back, own));
            }
            goes(&lines, &steps, 38_000);
        }
    }
}

#[test]
fn it_keeps_the_rate_that_on_gave_it() {
    let alone = s1("on 1500f");
    let inside = s1("");
    let voice = [&*alone, "group song on c { s1 }"];
    let group = [
        &*inside,
        "group stabs on 1500f { s1 }",
        "group song on c { stabs }",
    ];
    for (lines, who) in [(&voice[..], "s1"), (&group, "stabs")] {
        for follow in ["group", "mid"] {
            for between in ["", "stop song", "pause song"] {
                for (on, frames) in [("", 1500), ("<> on 1600f", 1600)] {
                    let [to, on, back] = ["<> follow=<f>", on, "<> follow=own"]
                        .map(|l| l.replace("<>", who).replace("<f>", follow));
                    let mut steps = vec![(0, "start song"), (4300, &*to)];
                    if !on.is_empty() {
                        steps.push((6100, &on));
                    }
                    if !between.is_empty() {
                        steps.extend([(8200, between), (9400, "start song")]);
                    }
                    steps.push((13_300, &back));
                    let out = play(lines, &steps, 21_000);
                    let what = format!("{steps:?}");
                    let other = if follow == "mid" { 1100 } else { 1000 };
                    near(&[beat(&out[..4300], &what)], &[1500]);
                    near(&[beat(&out[4301..8200], &what)], &[other]);
                    near(&[beat(&out[13_301..], &what)], &[frames]);
                }
            }
        }
    }
}

#[test]
fn followed_many_times_it_leaves_no_clocks_behind() {
    let voice = s1("on 1500f");
    let mut r = rig_with(vec![click()], TEMPOS);
    let clocks = |r: &Rig| (r.cp.engine_state.tempos.len(), r.c.tempos.len());
    let before = clocks(&r);
    assert_eq!(before.0, before.1);
    for line in [&*voice, "group song on 1200f { s1 }", "start song"] {
        r.line(line);
    }
    let made = clocks(&r);
    for i in 0..200 {
        r.line(["s1 follow=group", "s1 follow=mid", "s1 follow=solo"][i % 3]);
        r.line("s1 on 1400f");
        r.run(i % 7);
        r.line("s1 on 1500f");
        r.line("s1 follow=own");
        r.run(i % 5);
        assert_eq!(clocks(&r), made, "after {i}");
    }
    agreed(&r);
    near(&[beat(&r.run(9000)[1..], "its own")], &[1500]);
    r.line("s1 follow=group");
    r.line("remove song");
    r.run(500);
    assert_eq!(clocks(&r), before, "after remove song");
}

// ---- 5. W115 ----

#[test]
fn on_while_it_follows_changes_its_own_clock_and_says_so_once() {
    for (line, warns) in [
        ("hat on 90b", &["hat"][..]),
        ("hat on slow", &["hat"]),
        ("hat on kick", &["hat"]),
        ("drums.hat on 90b gain=0.3", &["hat"]),
        ("hat follow=kick and hat on 90b", &["hat"]),
        ("stabs on 90b", &["stabs"]),
        ("song.stabs on 90b", &["stabs"]),
        ("hat on 90b and stabs on 90b", &["hat", "stabs"]),
        // nothing is told apart from it, or it listens to its own
        ("kick on 90b", &[]),
        ("drums on 90b", &[]),
        ("hat gain=0.3", &[]),
        ("hat follow=own", &[]),
        ("hat follow=own and hat on 90b", &[]),
        // a declaration that states both, new or again
        ("voice new from \"hat\" on 90b follow=kick", &[]),
        ("voice tom from \"snare\" on 90b follow=kick", &[]),
        ("group new on 90b follow=kick { tom }", &[]),
        ("song { group new on 90b follow=group }", &[]),
    ] {
        let mut cp = made_with(&[
            "clock slow 60b",
            "voice kick from \"kick\"",
            "voice tom from \"snare\" on 80b follow=kick",
            "group drums on 124b { voice hat from \"hat\" on 80b follow=group }",
            "group song on 100b { group stabs on 80b follow=group }",
        ]);
        let text = said(&mut cp, line);
        let told: Vec<&str> = text.lines().filter(|l| l.contains("W115")).collect();
        assert_eq!(told.len(), warns.len(), "{line}: '{text}'");
        for name in warns {
            let word = |l: &&&str| l.split(|c: char| !c.is_alphanumeric()).any(|w| w == *name);
            let names = told.iter().filter(word).count();
            assert_eq!(names, 1, "{line}: {name} in '{text}'");
        }
        reloaded(&cp);
    }
    // it isn't heard, until it listens to its own
    let voice = s1("on quick");
    let lines = [&*voice, "group song on c { s1 }"];
    let steps = [
        (0, "start song", "quick"),
        (2300, "s1 follow=group", "c"),
        (5100, "s1 on slow", "c"),
        (8300, "s1 follow=own", "slow"),
    ];
    goes(&lines, &steps, 13_000);
    // a script and a waiting line say it once too
    let text = format!(
        "group song on c {{ {} }}\nstart song\ns1 on slow\n",
        s1("on quick follow=group")
    );
    let mut r = rig_with(vec![click()], TEMPOS);
    r.script(&text);
    assert_eq!(all_told(&mut r).matches("W115").count(), 1);
    r = rig_with(vec![click()], TEMPOS);
    r.script(text.split("s1 on slow").next().unwrap());
    let mut told = r.line("wait 1 by c then s1 on slow");
    r.run(2000);
    told += &all_told(&mut r);
    assert_eq!(told.matches("W115").count(), 1, "{told}");
    agreed(&r);
}

// ---- 6. `state` ----

#[test]
fn state_writes_both_and_loads_back() {
    for (lines, want) in [
        (
            &["voice hat from \"hat\" on 80b follow=mid"][..],
            &["voice hat from \"hat\" on 80b follow=mid"][..],
        ),
        (
            &["voice hat from \"hat\" on 80b", "hat follow=mid gain=0.5"],
            &["voice hat from \"hat\" on 80b follow=mid gain=0.5"],
        ),
        (
            &["voice hat from \"hat\"", "hat follow=mid"],
            &["voice hat from \"hat\" follow=mid"],
        ),
        // in no group it is kept as well
        (
            &["voice hat from \"hat\" on 80b follow=group"],
            &["voice hat from \"hat\" on 80b follow=group"],
        ),
        (
            &[
                "voice hat from \"hat\" on mid follow=group",
                "group g { hat }",
            ],
            &["  voice hat from \"hat\" on mid follow=group"],
        ),
        (
            &[
                "voice hat from \"hat\"",
                "group a on 93b { hat }",
                "group b on 124b { a }",
                "a follow=group",
            ],
            &["group b on 124b {", "  group a on 93b follow=group {"],
        ),
        // what is followed has a path of its own
        (
            &[
                "voice kick from \"kick\" on 80b",
                "voice hat from \"hat\" on 90b follow=kick",
                "group a { kick }",
                "group b on hat follow=a",
            ],
            &[
                "voice hat from \"hat\" on 90b follow=kick",
                // (hat is printed after b)
                "b on hat follow=a",
            ],
        ),
        // `follow=own` is left out
        (
            &["voice hat from \"hat\" on 80b follow=own"],
            &["voice hat from \"hat\" on 80b"],
        ),
        (
            &["voice hat from \"hat\" on 80b follow=mid", "hat follow=own"],
            &["voice hat from \"hat\" on 80b"],
        ),
    ] {
        let cp = made_with(&[&["clock mid 90b"], lines].concat());
        let text = state(&cp);
        for line in want {
            let there = text.lines().any(|l| l == *line);
            assert!(there, "{lines:?}: no '{line}' in\n{text}");
        }
        assert!(!text.contains("follow=own"), "{text}");
        reloaded(&cp);
        // what was loaded knows its own clock
        if text.contains("voice hat from \"hat\" on 80b follow=mid") {
            let mut again = reloaded(&cp);
            said(&mut again, "hat follow=own");
            assert!(!state(&again).contains("follow"), "{}", state(&again));
            assert!(state(&again).contains("on 80b"), "{}", state(&again));
        }
    }
}

// ---- 7. circles, and removing what is followed ----

#[test]
fn a_circle_is_refused_through_groups_too() {
    let voices = [
        "voice a from \"kick\" on 93b",
        "voice b from \"hat\" on 80b",
        "voice m from \"snare\"",
        "voice n from \"bass\" on 70b",
    ];
    let circle = "follow itself";
    for (more, line) in [
        (&[][..], "a follow=a"),
        (&["b follow=a"], "a follow=b"),
        (&["b follow=a"], "a on b"),
        (&["b on a"], "a follow=b"),
        (&["b follow=a", "m follow=b"], "a follow=m"),
        (&["group g"], "g follow=g"),
        // a group and a voice that hears it
        (&["group g { m }"], "g follow=m"),
        (&["group g { m }"], "g follow=g.m"),
        (&["group g on 90b { n }", "n follow=group"], "g follow=n"),
        // the voice begins to listen to the group that follows it
        (&["group g { n }", "g follow=n"], "n follow=group"),
        (&["group g { n }", "g follow=n"], "n follow=g"),
        (&["group g on n { n }"], "n follow=group"),
        // two deep
        (&["group g { m }", "group h { g }"], "h follow=g"),
        (&["group g { m }", "group h { g }"], "h follow=m"),
        (
            &["group g on 90b { m }", "group h { g }", "h follow=m"],
            "g follow=group",
        ),
    ] {
        let mut cp = made_with(&[&voices, more].concat());
        refused_naming(&mut cp, line, Code::WrongType, &[circle]);
    }
    // one that has its own clock may be followed by the group around it
    let mut cp = made_with(&[&voices[..], &["group g { n; m }", "g follow=n"]].concat());
    reloaded(&cp);
    // and what there is nothing of, or can't be listened to
    refused(&mut cp, "a follow=nope", Code::UnknownName);
    said(&mut cp, "a { seq s 1 }");
    for line in ["a.s follow=b", "a { seq t 1 follow=b }", "a follow=80b"] {
        assert!(cp.parse(line).is_err(), "{line}");
    }
}

#[test]
fn a_group_that_would_close_a_circle_leaves_nothing_broken() {
    // (today `g on m` and then `g { m }` is taken, and doesn't load back)
    for lines in [
        &["group g follow=m"][..],
        &["group g on m"],
        &["group g", "group h follow=m { g }"],
    ] {
        for wait in ["", "wait 1 by c then "] {
            let lines = [&["voice m from \"dc\""], lines].concat();
            let mut r = rig(&lines);
            let before = state(&r.cp);
            let line = format!("{wait}g {{ m }}");
            if r.cp.submit(&line, &mut r.tx).is_err() {
                assert_eq!(state(&r.cp), before, "{lines:?}");
            }
            r.run(3000);
            agreed(&r);
            r.run(1000);
            agreed(&r);
            // (`rig` has a track that `reloaded` hasn't)
            let text = state(&r.cp).replace("\"dc\"", "\"kick\"");
            let clean: Vec<&str> = text.lines().filter(|l| !l.starts_with('#')).collect();
            reloaded(&made_with(&[&clean.join("\n")]));
        }
    }
}

#[test]
fn what_is_followed_cant_be_removed_until_nothing_does() {
    let mut cp = made_with(&[
        "clock slow 60b",
        "clock mid 80b",
        "voice kick from \"kick\" on 93b",
        "voice hat from \"hat\" on slow follow=kick",
        "voice tom from \"snare\" follow=mid",
        "voice bell from \"bass\" on kick follow=group",
        "group g on slow follow=kick { bell }",
    ]);
    for (line, who) in [
        ("remove kick", &["hat"][..]),
        // the clock from `on`, though it listens to something else
        ("remove slow", &["hat"]),
        ("remove mid", &["tom"]),
        ("remove slow mid", &[]),
    ] {
        refused_naming(&mut cp, line, Code::InUse, who);
    }
    said(&mut cp, "tom follow=own");
    said(&mut cp, "remove mid");
    said(&mut cp, "hat follow=own");
    refused(&mut cp, "remove slow", Code::InUse);
    said(&mut cp, "hat on 90b");
    refused(&mut cp, "remove kick", Code::InUse);
    said(&mut cp, "g follow=own");
    // `bell` has it from `on`, and listens to its group
    refused_naming(&mut cp, "remove kick", Code::InUse, &["bell"]);
    said(&mut cp, "g.bell on 90b");
    said(&mut cp, "remove kick");
    reloaded(&cp);
}

#[test]
fn a_followed_group_that_goes_leaves_its_clock() {
    // as with `on` today: a clock by its name
    for said in ["on band", "on slow follow=band"] {
        let voice = s1(said);
        for how in ["ungroup band", "remove band"] {
            let lines = [
                "group band on mid { voice x from \"dc\" gain=0 }",
                &*voice,
                "start band s1",
            ];
            let mut r = rig_with(vec![click()], &[TEMPOS, &lines].concat());
            let mut out = r.run(2300);
            r.line(how);
            agreed(&r);
            out.extend(r.run(5000));
            agreed(&r);
            alike(&out, &moved(&[(0, "mid")], 7300), &format!("{said}, {how}"));
        }
    }
}

// ---- 8. the word ----

#[test]
fn own_is_a_reserved_word() {
    let mut cp = made_with(&["voice kick from \"kick\""]);
    for line in [
        "voice own from \"hat\"",
        "group own",
        "clock own 80b",
        "tuning own edo=19",
        "kick { seq own 1 }",
        "kick { filter own }",
    ] {
        for word in ["group", "own"] {
            // (`group` is one already)
            refused(&mut cp, &line.replace("own", word), Code::ReservedWord);
        }
    }
}

// ---- 9. seqs and lfos ----

#[test]
fn seqs_and_lfos_without_an_on_go_with_their_voice() {
    // a constant under two seqs, an lfo and a glide in beats; `t` names a clock
    // and stays on it
    let voice = "voice s1 from \"dc\" on quick gain=0.4 { \
                 seq s 1 2.5; seq t 1 3 on slow; \
                 lfo w to=gain depth=0.3 freq=3b }";
    let lines = [voice, "group song on c { s1 }"];
    let follows = [
        (0, "start song"),
        (2300, "s1 follow=group"),
        (3100, "s1 gain=0.2 over 3b"),
        (7400, "s1 follow=mid"),
        (10_300, "s1 follow=own"),
    ];
    let flat = [
        (0, "start s1"),
        (2300, "s1 on c"),
        (3100, "s1 gain=0.2 over 3b"),
        (7400, "s1 on mid"),
        (10_300, "s1 on quick"),
    ];
    let until = 14_000;
    // (a glide's target is in the mirror before the engine is there, so
    // `agree` is left out)
    let run = |lines: &[&str], steps: &[(usize, &str)]| {
        let mut r = rig_with(vec![click()], &[TEMPOS, lines].concat());
        let mut out = Vec::new();
        for (at, line) in steps {
            out.extend(r.run_to(*at));
            r.line(line);
        }
        out.extend(r.run_to(until));
        agreed(&r);
        out
    };
    let got = run(&lines, &follows);
    alike(&got, &run(&lines[..1], &flat), "s1");
    let still = run(&lines[..1], &[flat[0], flat[2]]);
    assert!(got.iter().zip(&still).any(|(a, b)| (a - b).abs() > 0.01));
}

// ---- a voice in several groups ----

#[test]
fn a_voice_in_two_groups_listens_in_each() {
    // which of the two is heard: `s1` in `drums2` or in `dub`
    for (first, second, drums, dub) in [
        // with its own clock, both, then one, then both again
        ("s1 follow=own", "", "quick", "quick"),
        ("s1 follow=group", "", "slow", "mid"),
        ("drums2.s1 follow=group", "", "slow", "quick"),
        ("dub.s1 follow=group", "", "quick", "mid"),
        ("s1 follow=group", "dub.s1 follow=own", "slow", "quick"),
        ("drums2.s1 follow=dub", "", "mid", "quick"),
        ("s1 follow=c", "drums2.s1 follow=group", "slow", "c"),
        ("s1 follow=group", "drums2 on far", "far", "mid"),
        ("s1 follow=group", "ungroup drums2.s1", "", "mid"),
    ] {
        for (heard, quiet, want) in [("drums2", "dub", drums), ("dub", "drums2", dub)] {
            if want.is_empty() {
                continue;
            }
            let voice = s1("on quick");
            let quiet = format!("{quiet}.s1 gain=0");
            let lines = [
                &*voice,
                "group drums2 on slow { s1 }",
                "group dub on mid { s1 }",
                &quiet,
            ];
            let mut steps = vec![(0, "start drums2 dub"), (3300, first)];
            if !second.is_empty() {
                steps.push((3300, second));
            }
            let got = play(&lines, &steps, 9000);
            let flat = moved(&[(0, "quick"), (3300, want)], 9000);
            alike(&got, &flat, &format!("{heard}: {first}, {second}"));
        }
    }
}

// ---- lines that wait (REQ-171) ----

/// `alike`, but for the block after each of the first `beats` beats of `c`: what
/// a waiting line put in a group may be moved along with it one block late.
fn alike_soon(got: &[f32], want: &[f32], beats: usize, what: &str) {
    let settled = |out: &[f32]| -> Vec<f32> {
        let late = |i: usize| (1..=beats).contains(&(i / 1000)) && i % 1000 < BLOCK;
        let keep = |(i, s): (usize, &f32)| if late(i) { 0.0 } else { *s };
        out.iter().enumerate().map(keep).collect()
    };
    alike(&settled(got), &settled(want), what);
}

/// Types `lines`, then the `ops` at the beats of `c` in `due`: when they are
/// due, or at once as waiting lines in `order`. What is heard, and `state`.
fn ordered(
    lines: &[&str],
    ops: &[&str],
    due: &[usize],
    order: Option<&[usize]>,
) -> (Vec<f32>, String) {
    let mut r = rig_with(vec![click()], &[TEMPOS, lines].concat());
    let mut out = Vec::new();
    if let Some(order) = order {
        for &i in order {
            r.line(&format!("wait {} by c then {}", due[i], ops[i]));
            agreed(&r);
        }
    }
    for beat in 1..=ops.len() {
        out.extend(r.run_to(beat * 1000));
        if order.is_none() {
            r.line(ops[due.iter().position(|d| *d == beat).unwrap()]);
        }
        // when it has just run, and a moment later
        out.extend(r.run(BLOCK));
        out.extend(r.run(1));
        agreed(&r);
        out.extend(r.run(500));
        agreed(&r);
    }
    out.extend(r.run_to(ops.len() * 1000 + 3500));
    agreed(&r);
    let told = all_told(&mut r);
    assert!(!told.contains("W103"), "{ops:?} at {due:?}: {told}");
    (out, state(&r.cp))
}

#[test]
fn req_171_a_waiting_join_takes_the_clock_the_group_has_then() {
    let voice = s1("");
    let groups = ["group song", "group stabs { }"];
    for (put, start) in [
        (&["song { s1 }"][..], "start s1 song"),
        (&["song { stabs }", "stabs { s1 }"], "start s1 stabs song"),
    ] {
        for change in ["song on mid", "song follow=mid", "song follow=solo"] {
            let lines = [&[&*voice][..], &groups, &[start]].concat();
            let ops = [put, &[change]].concat();
            let n = ops.len();
            let clock = change.split([' ', '=']).next_back().unwrap();
            // the change runs on each of the beats, and is typed first or last
            for at in 1..=n {
                let mut due: Vec<usize> = (1..=n).filter(|d| *d != at).collect();
                due.push(at);
                let forth: Vec<usize> = (0..n).collect();
                let back: Vec<usize> = std::iter::once(n - 1).chain(0..n - 1).collect();
                let (typed, text) = ordered(&lines, &ops, &due, None);
                let want = moved(&[(0, "main"), (n * 1000, clock)], n * 1000 + 3500);
                alike(&typed, &want, &format!("{ops:?} typed at {due:?}"));
                for order in [forth, back] {
                    let (got, end) = ordered(&lines, &ops, &due, Some(&order));
                    let what = format!("{ops:?} at {due:?} in order {order:?}");
                    alike_soon(&got, &typed, n, &what);
                    assert_eq!(end, text, "{what}");
                }
            }
        }
    }
}

#[test]
fn waiting_lines_do_what_typed_ones_do_whatever_order_they_run_in() {
    // which of the four runs on which beat, the first before the second
    let mut orders = Vec::new();
    for i in 0..256usize {
        let due = [i / 64, i / 16 % 4, i / 4 % 4, i % 4];
        if (0..4).all(|b| due.contains(&b)) && due[0] < due[1] {
            orders.push(due.map(|b| b + 1));
        }
    }
    assert_eq!(orders.len(), 12);
    let mut case = 0;
    for own in ["", "on quick"] {
        // the voice, or the group it is in, goes in and out of `song`
        let (plain, said) = (s1(""), s1(own));
        let stabs = format!("group stabs {own} {{ s1 }}");
        for (make, who) in [(vec![&*said], "s1"), (vec![&*plain, &*stabs], "stabs")] {
            for inside in [false, true] {
                let put = format!("song {{ {who} }}");
                let out = format!("ungroup song.{who}");
                let song = if inside {
                    format!("group song on c {{ {who} }}")
                } else {
                    "group song on c".to_string()
                };
                let start = format!("start song {who}");
                let lines = [&make[..], &[&song, &start]].concat();
                let (first, second) = if inside { (&out, &put) } else { (&put, &out) };
                for others in [
                    ["<> follow=group", "song on mid"],
                    ["<> follow=group", "<> on slow"],
                    ["<> follow=solo", "song follow=drums"],
                    ["<> on slow", "song on mid"],
                ] {
                    let others = others.map(|l| l.replace("<>", who));
                    let ops = [&**first, &**second, &*others[0], &*others[1]];
                    // a third of the orders each time
                    case += 1;
                    for due in orders.iter().skip(case % 3).step_by(3) {
                        let (want, text) = ordered(&lines, &ops, due, None);
                        for order in [[0, 1, 2, 3], [3, 2, 0, 1]] {
                            let what = format!("{lines:?}: {ops:?} at {due:?}, {order:?}");
                            let (got, end) = ordered(&lines, &ops, due, Some(&order));
                            alike_soon(&got, &want, 4, &what);
                            assert_eq!(end, text, "{what}");
                        }
                    }
                }
            }
        }
    }
}

// ---- REQ-172 ----

#[test]
fn req_172_state_has_what_is_followed_first() {
    let chain = [
        "voice s1 from \"kick\"",
        "voice s2 from \"hat\"",
        "voice s3 from \"snare\"",
        "voice solo from \"bass\" on 110b",
        "group g1 { s1 }",
        "group g2 { s2 }",
        "group g3 { g2 }",
    ];
    for links in [
        &["g1 <>solo"][..],
        // a chain of them, in and against the order they were made
        &["g1 <>solo", "s3 <>g1", "g3 <>s3"],
        &["g3 <>solo", "s3 <>g3", "g1 <>s3"],
        &["g3 <>solo", "g1 <>g2", "s3 <>g1.s1", "solo <>c9"],
        &["s2 <>s3", "s3 <>g1", "g1 <>solo"],
        &["g1 <>g2.s2", "g2 <>s3", "s3 <>solo"],
        // a voice inside another group
        &["g3 <>g1.s1", "g1 on 80b"],
        &["g1 <>g3", "g3 { s3 }", "g3.s3 <>solo"],
    ] {
        for word in ["on ", "follow="] {
            let links: Vec<String> = links.iter().map(|l| l.replace("<>", word)).collect();
            let links: Vec<&str> = links.iter().map(String::as_str).collect();
            let cp = made_with(&[&["clock c9 70b"], &chain[..], &links].concat());
            let again = reloaded(&cp);
            // the same clocks, whatever they are called inside
            for name in ["g1.s1", "g3.g2.s2", "solo"] {
                let rate = |cp: &CmdProcessor| {
                    let es = &cp.engine_state;
                    let last = name.rsplit('.').next().unwrap();
                    let v = es.voices.values().find(|v| v.name == last).unwrap();
                    es.tempos[&v.tempo].interval
                };
                assert_eq!(rate(&cp), rate(&again), "{links:?}: {name}");
            }
        }
    }
}

#[test]
fn req_172_two_groups_that_need_each_other_load_back() {
    // `h` holds what `g` follows and what follows `g`: whichever is printed
    // first names something of the other
    for word in ["on ", "follow="] {
        let links = ["group g <>h.a", "h.b <>g"].map(|l| l.replace("<>", word));
        let cp = made_with(&[
            "voice a from \"kick\" on 110b",
            "voice b from \"hat\"",
            "group h { a; b }",
            &links[0],
            &links[1],
        ]);
        reloaded(&cp);
    }
}

// ---- what must not change ----

#[test]
fn guard_every_on_plays_as_it_did() {
    let plain = s1("");
    for (on, frames) in [
        ("on 1400f", 1400),
        ("on slow", 1500),
        ("on main", 700),
        ("on solo", 1300),
        ("on drums", 1700),
        ("on drums.tom", 1700),
        ("", 700),
    ] {
        let voice = s1(on);
        let on_group = format!("group g {on} {{ s1 }}");
        let outer = format!("group h {on} {{ g }}");
        for lines in [
            &[&*voice, "start s1"][..],
            &[&voice, "group g { s1 }", "start g"],
            &[&plain, &on_group, "start g"],
            &[&plain, "group g { s1 }", &outer, "start h"],
        ] {
            beats_of(&play(lines, &[], 5000), frames, &format!("{lines:?}"));
        }
        // the voice's or the inner group's counts before the ones around it
        if !on.is_empty() {
            for lines in [
                &[&*voice, "group g on c { s1 }", "start g"][..],
                &[&plain, &on_group, "group h on c { g }", "start h"],
            ] {
                beats_of(&play(lines, &[], 5000), frames, &format!("{lines:?}"));
            }
        }
    }
}

#[test]
fn guard_on_moves_a_voice_or_group_that_plays_as_it_did() {
    // what the other tests compare with
    let out = moved(&[(0, "c"), (4300, "slow"), (9100, "1300f")], 15_000);
    near(&notes(&out[..4300], 0.2), &[0, 1000, 2000, 3000, 4000]);
    near(&notes(&out[4301..9100], 0.2), &[199, 1699, 3199, 4699]);
    near(&[beat(&out[9101..], "a rate")], &[1300]);
    // a group, one around it, and what the voice follows
    let plain = s1("");
    let follows = s1("on g");
    let steps = [
        (0, "start all", "c"),
        (2300, "g on slow", "slow"),
        (6100, "g on solo", "solo"),
        (9200, "g on drums", "drums"),
        (13_300, "g on mid", "mid"),
    ];
    goes(&[&plain, "group g on c { s1 }"], &steps, 17_000);
    goes(&["group g on c", &follows], &steps, 17_000);
    let nested = [&*plain, "group i { s1 }", "group g on c { i }"];
    goes(&nested, &steps, 17_000);
    // with an `on` of its own a voice stays on it, in and out of groups
    let own = s1("on quick");
    let steps = [
        (0, "start s1 g", "quick"),
        (2300, "g { s1 }", "quick"),
        (5200, "g on mid", "quick"),
        (7100, "ungroup g.s1", "quick"),
    ];
    goes(&[&own, "group g on c"], &steps, 11_000);
}

// ---- what the review found ----

/// `rig`, with the tracks that a fresh session has too.
fn kit(lines: &[&str]) -> Rig {
    let files = ["kick", "hat"].map(|name| track(name, 16384, 48_000));
    rig_with(files.to_vec(), lines)
}

/// The engine's rate of what `voice` hears is `main`'s.
fn on_main(r: &Rig, voice: &str, what: &str) {
    assert_eq!(hears(r, voice), r.bpm(ctx(&r.cp, "main")), "{what}");
}

#[test]
fn a_waiting_line_that_ran_is_not_told_as_dropped() {
    // the `ungroup` that ran before it takes a clock away
    for (line, made, bpm) in [
        ("voice z from \"kick\" on 80b loop=forward", "z", 80.0),
        ("group k on 80b { x }", "k.x", 80.0),
        ("x { seq q on 80b 1 }", "x", 120.0),
    ] {
        let mut r = kit(&[
            "clock main 120b",
            "voice x from \"hat\"",
            "group h on 60b { x }",
            "wait 2 by c then ungroup h",
        ]);
        r.run_to(2600);
        agreed(&r);
        let mut told = r.line(&format!("wait 1 by c then {line}"));
        r.run_to(4600);
        told.push_str(&all_told(&mut r));
        assert!(!told.contains("W103"), "{line}: {told}");
        agreed(&r);
        close(hears(&r, made), bpm, line);
        if line.contains("seq q") {
            let q = r.cp.engine_state.voices[&vid(&r.cp, "x")].procs["q"];
            close(r.bpm(r.cp.engine_state.procs[&q].tempo), 80.0, line);
        }
    }
}

#[test]
fn a_copy_keeps_its_on_and_its_follow() {
    let kick = "voice a from \"kick\"";
    let hat = "voice x from \"hat\" on 90b";
    for (leader, name) in [
        (&[hat][..], "x"),
        // printed after both of the copies
        (&["group z { voice x from \"hat\" on 90b }"], "z.x"),
    ] {
        for word in ["on ", "follow="] {
            let link = format!("a {word}{name}");
            let lines = [&[kick, "group g { a }", "group k { }"], leader].concat();
            let mut r = kit(&[&lines[..], &[&link, "group k { a }"]].concat());
            agreed(&r);
            let text = state(&r.cp);
            let said = text.matches(&format!(" {word}x")).count();
            assert_eq!(said, 2, "{link}: {text}");
            let mut again = kit(&[]);
            again.script(&text);
            reloaded(&r.cp);
            // and both go on following it
            for bpm in [90.0, 130.0] {
                for r in [&mut r, &mut again] {
                    r.line(&format!("{name} on {bpm}b"));
                    r.run(BLOCK);
                    agreed(r);
                    for copy in ["g.a", "k.a"] {
                        close(hears(r, copy), bpm, &format!("{link}: {copy}"));
                    }
                }
            }
        }
    }
}

#[test]
fn a_waiting_copy_takes_the_clock_the_group_has_then() {
    for word in ["on ", "follow="] {
        let mut r = kit(&[
            "voice a from \"kick\"",
            "voice x from \"kick\" { seq s 1 2 }",
            "voice y from \"hat\"",
            "group g { a }",
            "group h { x }",
            &format!("wait 2 by c then g {word}y"),
            "wait 4 by c then group g { x }",
            "y on 240b",
        ]);
        r.run_to(5000);
        close(hears(&r, "g.x"), 240.0, word);
        close(hears(&r, "g.a"), 240.0, word);
        agreed(&r);
    }
}

#[test]
fn a_waiting_join_is_on_the_groups_clock_in_the_block_it_runs() {
    let join = "wait 3 by c then group g { x }";
    for lines in [
        ["start x", join, "g on slow"],
        // a copy of it goes in
        ["group h { x }", "wait 2 by c then g on slow", join],
    ] {
        let before = [
            "clock slow 1500f",
            "voice a from \"kick\"",
            "voice x from \"kick\" { seq s 1 2 }",
            "group g { a }",
        ];
        let mut r = kit(&[&before[..], &lines].concat());
        r.run_to(3000 - BLOCK / 2);
        // only the engine: nothing has told the mirror, no `pump`
        render(&mut r.c, 1, BLOCK);
        let (g, slow) = (gid(&r.cp, "g"), ctx(&r.cp, "slow"));
        let mut seen = (0, 0);
        for (id, v) in r.c.voices.iter().filter(|(_, v)| v.group == Some(g)) {
            seen.0 += 1;
            assert_eq!(v.state.tempo, slow, "{lines:?}: voice {id:?}");
            for (_, p) in r.c.procs.iter() {
                if matches!(p.owner, ProcOwner::Voice(o) if o.index() == id) {
                    seen.1 += 1;
                    assert_eq!(p.tempo, slow, "{lines:?}: the seq");
                }
            }
        }
        assert_eq!(seen, (2, 1), "{lines:?}: voices and seqs in the group");
        r.run(1000);
        agreed(&r);
    }
}

#[test]
fn a_waiting_line_that_names_a_voice_that_has_gone_leaves_it_on_main() {
    let z = "voice z from \"kick\" on 33b";
    for word in ["follow=", "on "] {
        // `z` is made before `x` goes, after it, or when the line has run
        for (soon, late) in [
            (&[z, "remove x"][..], "z on 34b"),
            (&["remove x", z], "z on 34b"),
            (&["remove x"], z),
        ] {
            let wait = format!("wait 2 by c then y {word}x");
            let lines = [
                "clock main 120b",
                "voice x from \"hat\"",
                "voice y from \"kick\"",
                &wait,
            ];
            let mut r = kit(&[&lines[..], soon].concat());
            let what = format!("{wait}, {soon:?}, {late}");
            r.run_to(2600);
            on_main(&r, "y", &what);
            r.line(late);
            r.run(600);
            on_main(&r, "y", &what);
            agreed(&r);
            let text = state(&r.cp);
            let empty = |l: &str| l.ends_with("follow=") || l.contains("follow= ");
            assert!(!text.lines().any(empty), "{what}: {text}");
            reloaded(&r.cp);
        }
    }
}

#[test]
fn state_puts_what_it_says_late_in_an_order_that_loads() {
    for word in ["on ", "follow="] {
        let links = ["x <>k", "h <>x"].map(|l| l.replace("<>", word));
        let cp = made_with(&[
            "voice x from \"kick\"",
            "voice y from \"hat\"",
            "group h { x }",
            "group k on 90b { y }",
            &links[0],
            &links[1],
        ]);
        reloaded(&cp);
    }
}
