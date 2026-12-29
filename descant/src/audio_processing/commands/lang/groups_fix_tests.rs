//! What the review of the groups work found (GROUPSfix): lines that wait and
//! the groups they dissolve, and what a copy of a voice or a group leaves out.
//!
//! Where it can, a test types the lines one after the other first, and then
//! wants the same of the lines that wait, or of the groups written out by hand.

use super::Code;
use super::groups_c_tests::{
    BOTH, KIT, gain_of, group, made, made_by_hand, same_shape, voice, voice_at,
};
use super::groups_tests::{click, close, reloaded};
use super::nested_tests::{agreed, alike, all_told, notes};
use super::reroll_tests::*;
use crate::audio_processing::test_util::track;

// ---- helpers ----

/// Where each voice is.
fn voices(r: &Rig) -> Vec<String> {
    let es = &r.cp.engine_state;
    let mut all: Vec<String> = es.voices.keys().map(|v| voice_at(es, *v)).collect();
    all.sort();
    all
}

/// Types `lines` after `setup`, one on each beat of `c`. Then the same as lines
/// that wait: one for each, all in one, and in a script. Each time the voices
/// are at `left` in the end and sound at `level`, all is as when typed, `state`
/// loads back, and nothing is dropped or said to be silent.
fn as_typed(setup: &[&str], lines: &[&str], left: &[&str], level: f32) {
    let end = (lines.len() + 2) * 1000;
    let mut typed = rig(setup);
    for (i, line) in lines.iter().enumerate() {
        typed.run_to((i + 1) * 1000);
        typed.line(line);
        agreed(&typed);
    }
    let out = typed.run_to(end);
    close(*out.last().unwrap(), level, &format!("{lines:?} typed"));
    assert_eq!(voices(&typed), left, "{lines:?} typed");

    let each: Vec<String> = (lines.iter().enumerate())
        .map(|(i, line)| format!("wait {} by c then {line}", i + 1))
        .collect();
    let one = format!("wait 1 by c then {}", lines.join(" then "));
    let script: Vec<String> = lines
        .iter()
        .map(|l| format!("wait 1 by c\n{l}\n"))
        .collect();
    for how in ["a line each", "one line", "a script"] {
        let what = format!("{lines:?}, {how}");
        let mut r = rig(setup);
        let mut told = String::new();
        match how {
            "a line each" => each.iter().for_each(|l| told.push_str(&r.line(l))),
            "one line" => told.push_str(&r.line(&one)),
            _ => r.script(&script.concat()),
        }
        let out = r.run_to(end);
        told.push_str(&all_told(&mut r));
        for code in ["W103", "W113"] {
            assert!(!told.contains(code), "{what}: {told}");
        }
        assert_eq!(voices(&r), left, "{what}");
        close(out[end - 1], level, &what);
        agreed(&r);
        same_shape(&r.cp, &typed.cp, &what);
        let text = state(&r.cp);
        let mut again = rig(&[]);
        again.script(&text);
        assert_eq!(state(&again.cp), text, "{what}, loaded");
    }
}

/// Sounds at 0.2.
const KICK: &str = "voice kick from \"dc\" gain=0.4";

// ---- 1. a group that has been dissolved holds nothing ----

#[test]
fn what_was_in_a_dissolved_group_goes_into_the_next_one() {
    let setup = [KICK, "group a on c { kick }", "start a"];
    for (put, left, level) in [
        ("group b on c { kick } and start b", "b/kick", 0.2),
        (
            "group b on c { voice kick gain=0.9 } and start b",
            "b/kick",
            0.45,
        ),
        ("group a on c { kick } and start a", "a/kick", 0.2),
    ] {
        for out in ["ungroup a", "ungroup all", "ungroup a.kick"] {
            as_typed(&setup, &[out, put], &[left], level);
        }
    }
    // into one that is there
    let there = [&setup[..], &["group b on c gain=0.5", "start b"]].concat();
    as_typed(&there, &["ungroup a", "b { kick }"], &["b/kick"], 0.1);
    // all of it on one beat, and when a fade ends
    for line in [
        "wait 2 by c then ungroup a and group b on c { kick } and start b",
        "a gain=0.5 over 1b then ungroup a then group b on c { kick } then start b",
    ] {
        let mut r = rig(&setup);
        let mut told = r.line(line);
        close(*r.run_to(4000).last().unwrap(), 0.2, line);
        assert_eq!(voices(&r), ["b/kick"], "{line}");
        told.push_str(&all_told(&mut r));
        assert!(!told.contains("W103"), "{line}: {told}");
        agreed(&r);
    }
}

#[test]
fn a_group_that_was_in_a_dissolved_one_goes_into_the_next() {
    let setup = [
        KICK,
        "group a gain=0.5 { kick }",
        "group v on c { a }",
        "start v",
    ];
    for out in ["ungroup v", "ungroup v.a"] {
        let put = "group w on c { a } and start w";
        as_typed(&setup, &[out, put], &["w/a/kick"], 0.1);
    }
}

#[test]
fn a_copy_doesnt_send_to_a_group_that_was_dissolved() {
    let setup = [
        "voice rim from \"dc\" gain=0.2",
        "group a on c { }",
        "rim { send s to=a level=1 }",
        "group x on c { rim }",
        "group b on c",
        "start x a b",
    ];
    // 0.1 of each, and nothing sent
    let lines = ["ungroup a", "b { rim } and start b"];
    as_typed(&setup, &lines, &["b/rim", "x/rim"], 0.2);
    let mut r = rig(&setup);
    r.line(&format!("wait 1 by c then {}", lines[0]));
    r.line(&format!("wait 2 by c then {}", lines[1]));
    r.run_to(3000);
    let text = state(&r.cp);
    assert!(text.contains("to=none") && !text.contains("to=a"), "{text}");
}

// ---- 2. what is left can be named ----

/// `a`, which holds `k` (0.2), in `b` and in `d`.
const TWICE: &[&str] = &[
    "voice k from \"dc\" gain=0.4",
    "group a on c { k }",
    "group b on c { a }",
    "group d on c { a }",
];

#[test]
fn what_is_left_of_a_group_in_two_can_be_named() {
    let playing = [TWICE, &["start b d"]].concat();
    let both = ["b/k", "d/k"];
    as_typed(&playing, &["ungroup a", "k gain=0.2"], &both, 0.2);
    as_typed(&playing, &["ungroup a", "d.k gain=0.2"], &both, 0.3);
    let last = ["ungroup b", "ungroup d", "a gain=0.5"];
    as_typed(&playing, &last, &["a/k"], 0.1);
    let last = ["remove b", "ungroup d", "start a"];
    as_typed(&playing, &last, &["a/k"], 0.2);
    as_typed(TWICE, &last, &["a/k"], 0.2);
    let mut r = rig(&playing);
    r.line("wait 0.5b by c then ungroup a then k gain=0.2");
    close(*r.run_to(2000).last().unwrap(), 0.2, "on one line");
    agreed(&r);
}

// ---- 3. `all`, and a clock ----

#[test]
fn all_and_a_clock_reach_what_was_in_a_dissolved_group() {
    let k = "voice k from \"dc\" gain=0.4";
    let setup = [k, "group b on c { k }"];
    let playing = [&setup[..], &["start b"]].concat();
    as_typed(&setup, &["ungroup b", "start all"], &["k"], 0.2);
    as_typed(&playing, &["ungroup b", "stop all"], &["k"], 0.0);
    as_typed(&playing, &["ungroup b", "mute all"], &["k"], 0.0);
    // a group that was in it
    let setup = [k, "group a on c { k }", "group b on c { a }"];
    let playing = [&setup[..], &["start b"]].concat();
    as_typed(&setup, &["ungroup b", "start all"], &["a/k"], 0.2);
    as_typed(&playing, &["ungroup b", "stop all"], &["a/k"], 0.0);
    as_typed(&playing, &["ungroup b", "mute all"], &["a/k"], 0.0);
    // what follows the clock
    let setup = [
        "clock s 700f",
        "voice k from \"dc\" on s gain=0.4",
        "group b on c { k }",
    ];
    as_typed(&setup, &["ungroup b", "start s"], &["k"], 0.2);
}

// ---- 4. one name at two depths ----

#[test]
fn state_loads_back_a_name_inside_another_of_it() {
    let cp = made_with(&[
        "voice k from \"kick\"",
        "voice h from \"hat\"",
        "group b { k }",
        "group d { b }",
        "group c { group b { h; d } }",
    ]);
    group(&cp, "c/b/d/b");
    let again = reloaded(&cp);
    same_shape(&again, &cp, "loaded");
    voice(&again, "c/b/d/b/k");
    voice(&again, "c/b/h");
}

#[test]
fn guard_a_group_in_one_of_its_own_name_is_an_error() {
    let mut cp = made_with(&["voice x from \"kick\""]);
    refused(
        &mut cp,
        "group drums { group drums { x } }",
        Code::WrongType,
    );
    said(&mut cp, "group drums { x }");
    refused(&mut cp, "drums { drums }", Code::WrongType);
    refused(&mut cp, "drums { group drums { x } }", Code::WrongType);
}

// ---- 5. seqs that are off ----

#[test]
fn a_copy_keeps_a_seq_off_that_was_stopped_or_paused() {
    // `p` on 1 and 3, `q` on 2, and `g` of the group on 4
    let kit = |name: &str| {
        [
            format!("group {name} on c {{ voice kick from \"click\" gain=0.4 }}"),
            format!("{name}.kick {{ seq p 1 3; seq q 2 }}"),
            format!("{name} {{ seq g 4 }}"),
            format!("stop {name}.kick.p and pause {name}.kick.q"),
            format!("stop {name}.g"),
        ]
    };
    let play = |lines: &[String], steps: &[(usize, String)]| {
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        let mut r = rig_with(vec![click()], &lines);
        let mut out = Vec::new();
        for (at, line) in steps {
            out.extend(r.run_to(*at));
            r.line(line);
        }
        out.extend(r.run_to(24_000));
        agreed(&r);
        (out, r)
    };
    let steps = |put: &str, group: &str, one: &str| {
        [
            (0, put.to_string()),
            (3500, format!("start {group}")),
            (7500, format!("start {one}.kick.p")),
            (11_500, format!("resume {one}.kick.q")),
            (15_500, format!("start {one}.g")),
        ]
    };
    // a group in a second one
    let around = |name: &str| format!("group w on c {{ {name} }}");
    let v = "group v on c { a }".to_string();
    let first = [&kit("a")[..], &[v]].concat();
    let by = steps(&around("b"), "w", "b");
    let (want, _) = play(&[&first[..], &kit("b")].concat(), &by);
    // nothing but the start itself until they are started
    assert!(notes(&want[3501..7500], 0.2).is_empty());
    near(&notes(&want[8000..11_500], 0.2), &[0, 2000]);
    assert!(notes(&want[16_000..24_000], 0.2).len() == 8);
    for put in [around("a"), format!("wait 2 by c then {}", around("a"))] {
        let (got, r) = play(&first, &steps(&put, "w", "w.a"));
        alike(&got, &want, &put);
        off(&r, "v/a/kick", "v/a");
    }
    // a voice in a second one (`g` stays behind)
    let by = [&kit("b")[..4], &["b { seq g 4 } and stop b.g".to_string()]].concat();
    let (want, _) = play(
        &[&kit("a")[..], &by].concat(),
        &steps("group nothing on c", "b", "b"),
    );
    // silent until `b` is started
    assert!(want[..3500].iter().all(|x| *x == 0.0));
    let voice = "group b on c { a.kick; seq g 4 } then stop b.g";
    for put in [voice.to_string(), format!("wait 2 by c then {voice}")] {
        let (got, r) = play(&kit("a"), &steps(&put, "b", "b"));
        alike(&got, &want, &put);
        off(&r, "a/kick", "a");
    }
}

/// The seqs of the first one are off as they were.
fn off(r: &Rig, kick: &str, a: &str) {
    let es = &r.cp.engine_state;
    let kick = &es.voices[&voice(&r.cp, kick)].procs;
    let a = &es.groups[&group(&r.cp, a)].procs;
    for id in [kick["p"], kick["q"], a["g"]] {
        assert!(!es.procs[&id].enabled, "{} plays", es.procs[&id].name);
    }
}

// ---- 6. what can't be made again ----

#[test]
fn a_copy_that_leaves_something_out_says_what() {
    let table = "wave t shape=table from \"rim1\" slices=8 freq=110";
    let sine = "wave s1 freq=220";
    for (waves, lost) in [
        // all it has, and one of two
        (table.to_string(), &["pad"][..]),
        (format!("{sine}; {table}"), &["pad", "'t'"]),
    ] {
        let pad = format!("voice pad {{ {waves} }}");
        let setup = [
            &*pad,
            KICK,
            "group a on c { pad; kick }",
            "group b on c { a }",
        ];
        for put in [
            "group d on c { b.a }",
            "group d on c { pad }",
            "wait 1 by c then group d on c { b.a }",
        ] {
            let mut r = rig_with(vec![track("rim1", 8192, 48_000)], &setup);
            r.line("remove \"rim1\"");
            let before = voices(&r);
            all_told(&mut r);
            let mut text = match r.cp.submit(put, &mut r.tx) {
                Ok(text) => text.unwrap_or_default(),
                // (refused is as good, if it says why)
                Err(e) => {
                    assert_eq!(voices(&r), before, "{put}");
                    e.to_string()
                }
            };
            r.run(1500);
            text.push_str(&all_told(&mut r));
            let named = lost.iter().any(|l| text.contains(l));
            assert!(named, "{waves}: {put}: not one of {lost:?} in '{text}'");
            agreed(&r);
        }
    }
}

// ---- 7. names that are taken ----

#[test]
fn a_group_cant_go_where_something_has_its_name() {
    for thing in [
        "delay a time=0.1b",
        "seq a 1 2",
        "lfo a to=gain depth=0.1 freq=1hz",
        "env a to=pitch depth=2st decay=0.1s",
    ] {
        let has = format!("group b {{ {thing} }}");
        let mut cp = made_with(&["voice kick from \"kick\"", "group a { kick }", &has]);
        for line in [
            "b { a }",
            "group b { a }",
            "kick gain=0.5 and b { a }",
            "wait 1 then b { a }",
        ] {
            refused(&mut cp, line, Code::KindClash);
        }
        // a second one, and a new one
        said(&mut cp, "group other { a }");
        refused(&mut cp, "b { a }", Code::KindClash);
        refused(
            &mut cp,
            "b { group a { voice hat from \"hat\" } }",
            Code::KindClash,
        );
        assert_eq!(gain_of(&cp, "other/a/kick"), 1.0);
        said(&mut cp, "remove b.a and b { a }");
        group(&cp, "b/a");
    }
}

// ---- 8. W113 ----

#[test]
fn what_a_dissolved_group_held_isnt_called_silent() {
    for start in ["start b", "start d", "start b d", "stop b"] {
        let mut r = rig(TWICE);
        r.script(&format!(
            "{start}\nwait 1 by c\nungroup all\nwait 1 by c\nstart k\n"
        ));
        close(*r.run_to(3000).last().unwrap(), 0.2, start);
        let told = all_told(&mut r);
        assert!(!told.contains("W113"), "{start}: {told}");
        agreed(&r);
    }
    as_typed(TWICE, &["ungroup all", "start k"], &["k"], 0.2);
}

// ---- 9. its own name ----

#[test]
fn in_the_block_of_a_group_in_two_its_name_is_itself() {
    for (line, by) in [
        (
            "drums { seq u 1 | trig drums }",
            "one { seq u 1 | trig one } and two { seq u 1 | trig two }",
        ),
        (
            "chorus.drums { seq u 1 | trig drums }",
            "two { seq u 1 | trig two }",
        ),
        (
            "drums { comp k sidechain=drums }",
            "one { comp k sidechain=one } and two { comp k sidechain=two }",
        ),
    ] {
        let want = made_by_hand(KIT, &[BOTH, &[by]].concat());
        let cp = made(KIT, &[BOTH, &[line]].concat());
        same_shape(&cp, &want, line);
        same_shape(&reloaded(&cp), &want, &format!("{line}, loaded"));
    }
}

// ---- 10. a removal, and then its group dissolved ----

#[test]
fn a_group_dissolves_after_one_in_it_was_removed() {
    let setup = [
        "voice sn from \"dc\" gain=0.2",
        KICK,
        "group a on c { sn; kick }",
        "start a",
    ];
    as_typed(&setup, &["remove sn", "ungroup a"], &["kick"], 0.2);
    as_typed(&setup, &["remove a.kick", "ungroup a"], &["sn"], 0.1);
    as_typed(&setup, &["remove sn", "ungroup all"], &["kick"], 0.2);
}
