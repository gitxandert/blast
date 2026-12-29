//! WAITFIX: a clock that a waiting line moves, a seq whose target one removes,
//! and two that would follow each other once one runs (REQ-173, REQ-174).
//!
//! A test first plays the lines typed at their beats, or without the part that
//! must do nothing, and then wants the same sound of the lines that wait.

use super::groups_tests::click;
use super::nested_tests::{agreed, alike, all_told, notes};
use super::reroll_tests::*;

// ---- helpers ----

/// What sounds up to `until` if each of `steps` is typed at its frame.
fn play(setup: &[&str], steps: &[(usize, &str)], until: usize) -> (Vec<f32>, Rig) {
    let mut r = rig_with(vec![click()], setup);
    let mut out = Vec::new();
    for (at, line) in steps {
        out.extend(r.run_to(*at));
        r.line(line);
    }
    out.extend(r.run_to(until));
    (out, r)
}

/// `state` loads back to the same.
fn loads(r: &Rig, what: &str) {
    let text = state(&r.cp);
    let mut again = rig_with(vec![click()], &[]);
    if let Err(e) = again.cp.run_text("t", &text, &mut again.tx) {
        panic!("{what}: the state doesn't load: {e}\n{text}");
    }
    assert_eq!(state(&again.cp), text, "{what}, loaded");
}

/// The control side and the engine have the same seqs.
fn same_seqs(r: &Rig, what: &str) {
    let mut known: Vec<usize> = (r.cp.engine_state.procs.keys())
        .map(|id| id.index())
        .collect();
    known.sort_unstable();
    let last = known.last().map_or(0, |i| i + 1).max(64);
    let there = |i: &usize| r.c.procs.get(*i).is_some();
    let held: Vec<usize> = (0..last).filter(there).collect();
    assert_eq!(held, known, "{what}: seqs of the engine, and those known");
}

// ---- 1. a clock move counts from its beat on ----

/// Lines typed at 1 and at 3 (frames 1000 and 3000), and waiting for these
/// beats, the later one typed first.
fn from_its_beat(setup: &[&str], first: &str, later: &str) {
    let what = format!("{setup:?}: {first}, {later}");
    let (want, typed) = play(setup, &[(1000, first), (3000, later)], 9000);
    let waits = [
        format!("wait 3 by c then {later}"),
        format!("wait 1 by c then {first}"),
    ];
    let (got, mut r) = play(setup, &[(0, &waits[0]), (0, &waits[1])], 9000);
    alike(&got, &want, &what);
    agreed(&r);
    assert_eq!(state(&r.cp), state(&typed.cp), "{what}");
    assert!(!all_told(&mut r).contains("W103"), "{what}");
}

#[test]
fn a_voice_that_came_in_moves_with_its_group_on_the_beat() {
    // the first note on `mid` is at 3500; or at 3030, soon after the move
    for (mid, first) in [("clock mid 700f", 3500), ("clock mid 1010f", 3030)] {
        for own in ["seq q 1 2 3 4", "seq q 1 2 3 4; seq p on c 1%50"] {
            let voice = format!("voice s1 from \"click\" gain=0.4 {{ {own} }}");
            let setup = [mid, "start mid", &voice, "group song on c", "start song s1"];
            let steps = [(1000, "song { s1 }"), (3000, "song on mid")];
            let (want, _) = play(&setup, &steps, 9000);
            let heard = notes(&want, 0.2);
            let next = heard.iter().find(|at| **at >= 3000);
            assert_eq!(next, Some(&first), "{heard:?}");
            // `p` stays on `c`: a note at 4000, 6000, ...
            assert_eq!(heard.contains(&4000), own.contains("on c"), "{heard:?}");
            for later in ["song on mid", "song follow=mid"] {
                from_its_beat(&setup, "song { s1 }", later);
            }
        }
    }
}

#[test]
fn what_a_waiting_line_made_in_a_group_moves_with_it_on_the_beat() {
    let s1 = "voice s1 from \"click\" gain=0.4";
    let setup = [
        "clock mid 700f",
        "start mid",
        s1,
        "group song on c",
        "start song s1",
    ];
    let made = "voice s2 from \"click\" gain=0.2 { seq q 1 2 3 4 }";
    let made = format!("song {{ {made} }} and start song.s2");
    from_its_beat(&setup, &made, "song on mid");
    // (the group's own seq was there: this always worked)
    let seq = "song { seq g 1 2 3 4 | trig s1 }";
    from_its_beat(&[&setup[..], &[seq]].concat(), "song { s1 }", "song on mid");
    for first in [
        "song { s1; seq g 1 2 3 4 | trig s1 }",
        "song { s1; seq g 1 2 3 4 | trig s1; seq p on c 1 | trig s1 }",
    ] {
        from_its_beat(&setup, first, "song on mid");
    }
}

#[test]
fn guard_a_voice_that_left_doesnt_move_with_the_group() {
    let setup = [
        "clock mid 700f and clock far 900f",
        "start mid far",
        "voice s1 from \"click\" gain=0.4 { seq q 1 2 3 4 }",
        "voice s2 from \"click\" gain=0.2 { seq q 1 2 3 4 }",
        "group song on c { s1; s2 }",
        "group other on far",
        "start song other",
    ];
    from_its_beat(&setup, "ungroup song.s1", "song on mid");
    from_its_beat(&setup, "ungroup song.s1 and other { s1 }", "song on mid");
}

#[test]
fn an_ungroup_with_nothing_to_take_out_leaves_the_clock() {
    // on `mid` a note is at 6060, soon after the ungroup
    for g1 in ["group g1 on c", "group g1 on mid"] {
        let setup = [
            "clock mid 1010f",
            "start mid",
            "voice sn from \"click\" gain=0.4 { seq q 1 2 3 4 }",
            "group g0 on c { sn }",
            g1,
            "start g0 g1",
        ];
        let by_hand = [(4000, "ungroup g0.sn and g1 { sn }")];
        let (want, typed) = play(&setup, &by_hand, 12_000);
        if g1.ends_with('c') {
            let each: Vec<usize> = (0..12).map(|i| i * 1000).collect();
            assert_eq!(notes(&want, 0.2), each);
        }
        let waits = [
            (0, "wait 6 by c then ungroup g0.sn"),
            (0, "wait 4 by c then g1 { sn }"),
        ];
        let (got, r) = play(&setup, &waits, 12_000);
        alike(&got, &want, g1);
        agreed(&r);
        assert_eq!(state(&r.cp), state(&typed.cp), "{g1}");
    }
}

// ---- 2. a seq whose only target is removed ----

#[test]
fn a_seq_goes_with_the_only_one_it_plays() {
    let setup = [
        "voice sn from \"click\" gain=0.4",
        "voice kk from \"click\" gain=0.6",
        "voice in_g from \"click\" gain=0.4",
        "group g on c { in_g }",
        "group g2 on c",
        "start sn kk g g2",
    ];
    // what goes, what is typed after the line that waits, seqs left
    for (gone, seq, left) in [
        ("remove sn", "g2 { seq u 1 2 | trig sn }", 0),
        ("remove sn", "seq u on c 1 2 | trig sn", 0),
        ("remove sn", "g2 { seq u 1 2 | melo sn 60 62 }", 0),
        (
            "remove sn",
            "g2 { packet f { seq a 1 2; seq b 3 } | trig sn }",
            0,
        ),
        (
            "remove sn",
            "packet f on c { seq a 1 2; seq b 3 } | melo sn 60 62",
            0,
        ),
        ("remove g", "g2 { seq u 1 2 | trig g }", 0),
        ("ungroup g", "g2 { seq u 1 2 | trig g }", 0),
        (
            "remove sn and remove kk",
            "g2 { seq u 1 2 | trig sn, trig kk }",
            0,
        ),
        // these go on with the other one
        ("remove sn", "g2 { seq u 1 2 | trig sn, trig kk }", 1),
        (
            "remove sn",
            "g2 { seq u 1 2 | melo sn 60 62, melo kk 60 }",
            1,
        ),
        ("remove g", "g2 { seq u 1 2 | trig g, trig kk }", 1),
        (
            "ungroup g",
            "g2 { packet f { seq a 1; seq b 3 } | trig g, trig kk }",
            2,
        ),
    ] {
        let what = format!("{gone}: {seq}");
        // made afterwards: a voice, a group, and then a seq
        let after = [
            (6000, "voice x from \"click\" gain=0.2 and start x"),
            (9500, "group h on c { x } and start h"),
            (13_500, "x { seq s 2 4 }"),
        ];
        let typed = [&[(0, seq), (4000, gone)][..], &after].concat();
        let (want, t) = play(&setup, &typed, 20_000);
        assert_eq!(t.cp.engine_state.procs.len(), left + 1, "{what}, typed");
        same_seqs(&t, &format!("{what}, typed"));
        let x = notes(&want[13_500..], 0.1);
        if left == 0 {
            assert_eq!(x, [1500, 3500, 5500], "{what}, typed");
        }

        let wait = format!("wait 4 by c then {gone}");
        let (mut got, mut r) = play(&setup, &[(0, &wait), (0, seq)], 6000);
        assert_eq!(r.cp.engine_state.procs.len(), left, "{what}");
        same_seqs(&r, &what);
        agreed(&r);
        loads(&r, &what);
        for (at, line) in after {
            got.extend(r.run_to(at));
            r.line(line);
        }
        got.extend(r.run_to(20_000));
        alike(&got, &want, &what);
        same_seqs(&r, &what);
        assert_eq!(state(&r.cp), state(&t.cp), "{what}");
    }
}

#[test]
fn a_seq_goes_when_the_last_of_two_it_plays_does() {
    let setup = [
        "voice sn from \"click\" gain=0.4",
        "voice kk from \"click\" gain=0.6",
        "group g2 on c",
        "start sn kk g2",
    ];
    let steps = [
        (0, "wait 2 by c then remove sn"),
        (0, "wait 5 by c then remove kk"),
        (0, "g2 { seq u 1 2 3 4 | trig sn, trig kk }"),
    ];
    let (out, r) = play(&setup, &steps, 3000);
    assert_eq!(r.cp.engine_state.procs.len(), 1);
    same_seqs(&r, "one left");
    assert_eq!(notes(&out[1500..], 0.3), [500]);
    let (out, r) = play(&setup, &steps, 9000);
    assert!(r.cp.engine_state.procs.is_empty());
    same_seqs(&r, "none left");
    assert!(notes(&out[4500..], 0.3).is_empty());
}

// ---- 3. two that would follow each other ----

/// `e`, `f` and `k` run at different tempos.
const CLOCKS: [&str; 2] = [
    "clock e 700f and clock f 900f and clock k 500f",
    "start e f k",
];

/// The waiting line in `lines` has `{}` for what would make a loop: `ring`,
/// "A follow=B" or "A on B". All is as if it weren't there, and W103 says so.
fn no_ring(setup: &[&str], lines: &[&str], ring: &str) {
    let what = format!("{lines:?} with {ring}");
    let setup = [&CLOCKS[..], setup].concat();
    let with = |part: &str| -> Vec<String> {
        let part = if part.is_empty() {
            part.to_string()
        } else {
            format!("{part} and ")
        };
        lines.iter().map(|l| l.replace("{}", &part)).collect()
    };
    let run = |lines: &[String]| {
        let mut r = rig_with(vec![click()], &setup);
        lines.iter().for_each(|l| drop(r.line(l)));
        let mut out = r.run_to(2000);
        // (between two lines that wait, too)
        let then = state(&r.cp);
        loads(&r, &what);
        out.extend(r.run_to(9000));
        agreed(&r);
        loads(&r, &what);
        (out, then, r)
    };
    let (want, then, hand) = run(&with(""));
    let (got, now, mut r) = run(&with(ring));
    assert_eq!(now, then, "{what}, after a beat");
    assert_eq!(state(&r.cp), state(&hand.cp), "{what}");
    alike(&got, &want, &what);
    let told = all_told(&mut r);
    let said: Vec<&str> = told.lines().filter(|l| l.contains("W103")).collect();
    assert_eq!(said.len(), 1, "{what}: {told}");
    let who = ring.replace("follow=", " ").replace(" on ", " ");
    for name in who.split_whitespace() {
        let named = said[0]
            .split(|c: char| !c.is_alphanumeric())
            .any(|w| w == name);
        assert!(named, "{what}: no {name} in {}", said[0]);
    }
}

const SN: &str = "voice sn from \"click\" on e gain=0.4 { seq q 1 2 }";
const HH: &str = "voice hh from \"click\" on f gain=0.2 { seq q 1 2 }";

#[test]
fn a_waiting_line_doesnt_close_a_ring() {
    let two = [SN, HH, "start sn hh"];
    let wait = "wait 1 by c then {}hh gain=0.3 then sn gain=0.5";
    for ring in ["hh follow=sn", "hh on sn"] {
        for typed in ["sn follow=hh", "sn on hh"] {
            no_ring(&two, &[wait, typed], ring);
        }
    }
    // by way of a third
    let third = "voice d from \"click\" on k gain=0.1 { seq q 1 2 }";
    let three = [SN, HH, third, "start sn hh d"];
    no_ring(
        &three,
        &[wait, "sn follow=d", "d follow=hh"],
        "hh follow=sn",
    );
    // groups
    let g = "group g on e { voice sn from \"click\" gain=0.4 { seq q 1 2 } }";
    let h = "group h on f { voice hh from \"click\" gain=0.2 { seq q 1 2 } }";
    let wait = "wait 1 by c then {}h gain=0.5 then sn gain=0.5";
    for (ring, typed) in [("h follow=g", "g follow=h"), ("h on g", "g on h")] {
        no_ring(&[g, h, "start g h"], &[wait, typed], ring);
    }
}

#[test]
fn a_waiting_line_doesnt_close_a_ring_that_a_later_one_would_open() {
    let wait = "wait 1 by c then {}hh gain=0.3";
    for (typed, ring, open) in [
        (
            "sn follow=hh",
            "hh follow=sn",
            "wait 3 by c then sn follow=own",
        ),
        ("sn on hh", "hh on sn", "wait 3 by c then sn on e"),
    ] {
        let setup = [SN, HH, typed, "start sn hh"];
        no_ring(&setup, &[open, wait], ring);
    }
}

#[test]
fn a_group_doesnt_come_to_follow_a_voice_that_follows_it() {
    let wait = "wait 1 by c then {}g gain=0.5 then v gain=0.6";
    let v = "voice v from \"click\" gain=0.4 { seq q 1 2 }";
    for ring in ["g follow=v", "g on v"] {
        // (without a clock of its own it has the group's)
        no_ring(&[v, "group g on f", "start g v"], &[wait, "g { v }"], ring);
        let v = v.replace("gain", "on e gain");
        let setup = [&*v, "group g on f", "start g v"];
        no_ring(&setup, &[wait, "g { v }", "v follow=group"], ring);
    }
}

#[test]
fn guard_without_a_ring_a_waiting_line_makes_it_follow() {
    let setup = [&CLOCKS[..], &[SN, HH, "start sn hh"]].concat();
    for line in ["hh follow=sn", "hh on sn"] {
        let (want, typed) = play(&setup, &[(1000, line)], 9000);
        let wait = format!("wait 1 by c then {line}");
        let (got, mut r) = play(&setup, &[(0, &wait), (0, "sn on f")], 9000);
        let (on_f, _) = play(&setup, &[(0, "sn on f"), (1000, line)], 9000);
        alike(&got, &on_f, line);
        let (got, mut plain) = play(&setup, &[(0, &wait)], 9000);
        alike(&got, &want, line);
        assert_eq!(state(&plain.cp), state(&typed.cp), "{line}");
        for r in [&mut r, &mut plain] {
            agreed(r);
            loads(r, line);
            assert!(!all_told(r).contains("W103"), "{line}");
        }
    }
}
