//! REROLLc's tests: many names from one line (`v1..v8`). Numbers in the
//! section comments are the plan's.
//!
//! Most tests run the line written out with `and` first and then the one with
//! a range, and want the same: if only the second fails, it is the range.

use super::reroll_tests::*;
use super::script_tests::TempDir;
use super::{Code, LangErr};
use crate::audio_processing::commands::testing::*;
use crate::audio_processing::dsc_rand::set_session_seed;
use crate::audio_processing::engine::VoiceParam;

// ---- helpers ----

/// Three clocks, three tunings, `v1` to `v3` with two waves, a filter and a
/// seq each, and the voices `u` and `w`.
const SESSION: &[&str] = &[
    "clock c1 100b and clock c2 110b and clock c3 120b",
    "tuning t1 edo=12 and tuning t2 edo=19 and tuning t3 edo=24",
    "voice v1 { wave s1 freq=110; wave s2 freq=111; filter lo cutoff=1000; seq h 1 3 | trig }",
    "voice v2 { wave s1 freq=220; wave s2 freq=221; filter lo cutoff=2000; seq h 1 3 | trig }",
    "voice v3 { wave s1 freq=330; wave s2 freq=331; filter lo cutoff=3000; seq h 1 3 | trig }",
    "voice u from \"kick\" and voice w from \"hat\"",
];

/// What `line` says in `SESSION`, without the positions, and the state it
/// leaves.
fn effect(line: &str) -> (Vec<String>, String) {
    let mut cp = made_with(SESSION);
    let text = said(&mut cp, line);
    let unplaced = |l: &str| match l.split_once(": ") {
        Some((at, rest)) if at.chars().all(|c| c.is_ascii_digit() || c == ':') => rest.to_string(),
        _ => l.to_string(),
    };
    (text.lines().map(unplaced).collect(), state(&cp))
}

/// `short` says and leaves what `long`, the same written out, does.
fn same(short: &str, long: &str) {
    let want = effect(long);
    assert_ne!(want.1, state(&made_with(SESSION)), "'{long}' does nothing");
    assert_eq!(effect(short), want, "'{short}' is not '{long}'");
}

/// `line` with each of `names` for `<>`, joined with `and`.
fn each(names: &[&str], line: &str) -> String {
    let all: Vec<String> = names.iter().map(|n| line.replace("<>", n)).collect();
    all.join(" and ")
}

/// `line` with `range` for `<>` is `line` once for each of `names`.
fn same_each(range: &str, names: &[&str], line: &str) {
    same(&line.replace("<>", range), &each(names, line));
}

fn fails(line: &str, code: Code) -> LangErr {
    refused(&mut made_with(SESSION), line, code)
}

fn all_differ(values: &[f32], what: &str) {
    for (i, a) in values.iter().enumerate() {
        assert!(!values[..i].contains(a), "{what}: {values:?}");
    }
}

/// `v1` to `v3` and `u` playing on `c` (1000 frames a beat).
fn playing() -> Rig {
    rig(&[
        "voice v1 from \"dc\" on c gain=0.1",
        "voice v2 from \"dc\" on c gain=0.2",
        "voice v3 from \"dc\" on c gain=0.4",
        "voice u from \"dc2\" on c gain=0.1",
        "start v1 v2 v3 u",
    ])
}

const V: [&str; 3] = ["v1", "v2", "v3"];

fn gains(r: &Rig) -> [f32; 3] {
    V.map(|v| r.gain(v))
}

// ---- 1. the names ----

#[test]
fn a_range_counts_up_or_down_and_keeps_its_zeros() {
    for (range, names) in [
        ("n1..n3", &["n1", "n2", "n3"][..]),
        ("n3..n1", &["n3", "n2", "n1"]),
        ("n9..n11", &["n9", "n10", "n11"]),
        ("n08..n11", &["n08", "n09", "n10", "n11"]),
        ("n10..n08", &["n10", "n09", "n08"]),
        // only the last number counts
        ("a1b2..a1b3", &["a1b2", "a1b3"]),
    ] {
        same_each(range, names, "voice <> from \"kick\" gain=0.5");
    }
}

#[test]
fn two_words_or_a_missing_number_are_e201() {
    for range in ["v1..w3", "v..w", "v1..v", "v..v3", "v1..3"] {
        fails(&format!("{range} gain=0.5"), Code::Unexpected);
        fails(
            &format!("voice {range} from \"kick\" gain=0.5"),
            Code::Unexpected,
        );
        fails(&format!("start {range}"), Code::Unexpected);
    }
}

// ---- 2. one statement for each name ----

#[test]
fn each_name_draws_its_own_rolls() {
    let line = "voice <> on roll(35b, 130b) gain=roll(0.1, 0.9) \
                { wave s freq=roll(100, 900); seq h 1 roll(2, 900) in 1000 | trig }";
    for made in [
        each(&["n1", "n2", "n3"], line),
        line.replace("<>", "n1..n3"),
    ] {
        let cp = made_with(&[&made]);
        for (key, lo, hi) in [
            (" on ", 35.0, 130.0),
            ("gain=", 0.1, 0.9),
            ("freq=", 100.0, 900.0),
            ("seq h 1 ", 2.0, 900.0),
        ] {
            let drawn = ["n1", "n2", "n3"].map(|n| at_key(&state_of(&cp, n), key));
            drawn.iter().for_each(|x| within(*x, lo, hi));
            all_differ(&drawn, key);
        }
        assert_eq!(state(&cp).matches("= roll(0.1, 0.9)").count(), 3);
        loads_back(&cp);
    }
}

#[test]
fn clocks_and_what_exists_draw_their_own_too() {
    let ks = ["k1", "k2", "k3"];
    for (clock, gain) in [
        (
            each(&ks, "clock <> roll(35b, 130b)"),
            each(&V, "<> gain=roll(0.1, 0.9)"),
        ),
        (
            "clock k1..k3 roll(35b, 130b)".to_string(),
            "v1..v3 gain=roll(0.1, 0.9)".to_string(),
        ),
    ] {
        let mut cp = made_with(SESSION);
        said(&mut cp, &clock);
        all_differ(&ks.map(|k| value(&cp, &format!("clock {k} "))), &clock);
        said(&mut cp, &gain);
        all_differ(&V.map(|v| mirror_gain(&cp, v)), &gain);
    }
}

#[test]
fn a_variable_is_the_same_for_all() {
    for line in [each(&V, "<> gain=$x"), "v1..v3 gain=$x".to_string()] {
        let mut cp = made_with(SESSION);
        said(&mut cp, "let x = roll(0.1, 0.9)");
        said(&mut cp, &line);
        let x = value(&cp, "let x = ");
        assert_eq!(V.map(|v| mirror_gain(&cp, v)), [x; 3], "{line}");
    }
}

#[test]
fn a_seeded_session_repeats() {
    let build = |seed| {
        let mut cp = made_with(SESSION);
        set_session_seed(seed);
        said(&mut cp, "v1..v3 gain=roll(0.1, 0.9)");
        said(
            &mut cp,
            "voice n1..n3 { wave s shape=pick(saw, tri) freq=roll(100, 900) }",
        );
        state(&cp)
    };
    assert_eq!(build(3), build(3));
    assert_ne!(build(3), build(4));
}

#[test]
fn one_wrong_name_refuses_them_all() {
    // `v4` isn't there, `c2` is a clock's name
    for (line, code, name) in [
        ("v2..v4 gain=0.5", Code::UnknownName, "v4"),
        ("u v4..v2 w gain=0.5", Code::UnknownName, "v4"),
        ("u pan=0.5 and v2..v4 gain=0.5", Code::UnknownName, "v4"),
        ("start v2..v4", Code::UnknownName, "v4"),
        ("remove v2..v4", Code::UnknownName, "v4"),
        ("v2..v4.lo cutoff=500", Code::UnknownName, "v4"),
        ("voice c0..c2 from \"kick\"", Code::KindClash, "c1"),
        ("group g { v2..v4 }", Code::UnknownName, "v4"),
        ("u.nope | trig v2..v4", Code::UnknownName, "nope"),
        ("v1.h | trig v2..v4", Code::UnknownName, "v4"),
    ] {
        let e = fails(line, code);
        assert!(e.message.contains(&format!("'{name}'")), "{line}: {e}");
    }
}

// ---- 3. where it goes ----

#[test]
fn a_range_after_a_kind_word() {
    for line in [
        "voice <> from \"kick\"",
        "voice <> from \"kick\" on c2 in 8 gain=0.5 pan=-0.2",
        "voice <> gain=0.05 = roll(0.1, 0.9) { wave s shape=saw freq=a3 }",
        "voice <> { wave s shape=saw\n seq h 1 3 | trig\n filter lo cutoff=500 }",
        "clock <> 90b",
        "tuning <> edo=17",
        "group <> gain=0.5",
        "seq <> 1 3 in 4 | trig u",
    ] {
        same_each("n1..n3", &["n1", "n2", "n3"], line);
    }
}

#[test]
fn a_range_in_a_block() {
    same(
        "voice n { wave s1..s3 shape=saw freq=220; seq a1..a2 1..4 | trig }",
        "voice n { wave s1 shape=saw freq=220; wave s2 shape=saw freq=220; \
         wave s3 shape=saw freq=220; seq a1 1 2 3 4 | trig; seq a2 1 2 3 4 | trig }",
    );
    // a range in the block of a range
    same(
        "voice n1..n2 { wave s1..s2 shape=saw }",
        &each(
            &["n1", "n2"],
            "voice <> { wave s1 shape=saw; wave s2 shape=saw }",
        ),
    );
}

#[test]
fn a_range_of_what_exists() {
    for line in [
        "<> gain=0.1",
        "<> gain=0.1 over 4b",
        "<> on c2 in 8",
        "<> { env amp decay=100ms; wave s1 shape=saw }",
        "<>.lo cutoff=500",
        "<>.h 1 2 4",
        "<>.h | trig u",
    ] {
        same_each("v1..v3", &V, line);
    }
    same_each("c1..c3", &["c1", "c2", "c3"], "<> 95b");
    same_each("s1..s2", &["s1", "s2"], "v1.<> gain=0.2");
    same_each(
        "v1..v2.s1..s2",
        &["v1.s1", "v1.s2", "v2.s1", "v2.s2"],
        "<> gain=0.2",
    );
}

#[test]
fn a_range_in_a_groups_block() {
    same("group g { v1..v3 }", "group g { v1; v2; v3 }");
    same("group g { u; v3..v2 }", "group g { u; v3; v2 }");
    same(
        "group g { v1..v3 } and g.v1..v2 gain=0.3",
        "group g { v1; v2; v3 } and g.v1 gain=0.3 and g.v2 gain=0.3",
    );
}

#[test]
fn a_range_among_several_names() {
    let all = ["u", "v1", "v2", "v3", "w"];
    same_each("u v1..v3 w", &all, "<> gain=0");
    same_each("u v1..v3 w", &all, "<> gain=0 over 4b");
    same_each("v1..v2 v3", &V, "<> on c3");
    same_each(
        "v1..v2.lo v3.lo",
        &["v1.lo", "v2.lo", "v3.lo"],
        "<> cutoff=400",
    );
}

#[test]
fn a_block_belongs_to_one_name_or_one_range() {
    said(&mut made_with(SESSION), "v1..v3 { filter hi cutoff=500 }");
    for line in [
        "u v1..v3 { filter hi cutoff=500 }",
        "u v1..v3 gain=1 { filter hi cutoff=500 }",
        "v1..v2 v3 gain=1 { filter hi cutoff=500 }",
        "v1..v2.h v3.h rot=1 | trig",
    ] {
        fails(line, Code::Unexpected);
    }
}

#[test]
fn a_range_after_an_action() {
    for (short, long) in [
        ("remove v1..v3", "remove v1 v2 v3"),
        ("remove v1..v3.lo", "remove v1.lo v2.lo v3.lo"),
        ("remove u v1..v2.s1 w", "remove u v1.s1 v2.s1 w"),
        (
            "group g { v1; v2; v3 } and ungroup g.v1..v2",
            "group g { v1; v2; v3 } and ungroup g.v1 g.v2",
        ),
    ] {
        same(short, long);
    }
}

// `state` doesn't say what plays, so the engine does
#[test]
fn start_and_stop_take_ranges_of_voices_and_clocks() {
    for (voices, two, clocks) in [
        ("v1 v2 v3", "v1 v2", "d1 d2"),
        ("v1..v3", "v1..v2", "d1..d2"),
    ] {
        let mut r = playing();
        // half of each gain
        let sounds = |r: &mut Rig, line: &str, want: f32| {
            r.line(line);
            let last = r.run(2000)[1999];
            assert!((last - want).abs() < 1e-4, "{line}: {last}, not {want}");
        };
        sounds(&mut r, &format!("stop {two}"), 0.25);
        sounds(&mut r, &format!("start {voices}"), 0.4);
        sounds(&mut r, &format!("stop u {voices}"), 0.0);
        r.line("clock d1 1000f and clock d2 1000f");
        r.line(&format!("start u {clocks} v3"));
        // counts on `d2`, which must run for it
        r.line("u gain=0.5 after 1 by d2");
        sounds(&mut r, "v1 pan=0", 0.45);
    }
}

#[test]
fn reroll_and_reroll_stop_take_a_range() {
    let voices = each(&V, "voice <> from \"dc\" on c gain=0.05 = roll(0.1, 0.9)");
    for (names, stop) in [("v1 v2", "v1 v2"), ("v1..v2", "v1..v2")] {
        let mut r = rig(&[&voices, "start v1 v2 v3"]);
        r.line(&format!("reroll {names}"));
        r.run(10);
        let [a, b, c] = gains(&r);
        within(a, 0.1, 0.9);
        within(b, 0.1, 0.9);
        assert_eq!(c, 0.05, "{names}");
        all_differ(&[a, b], names);

        r.line(&format!("reroll {names} over 1000f"));
        r.run(10);
        assert!((r.gain("v1") - a).abs() < 0.05, "{names} jumped");
        r.run(1200);
        assert_ne!(r.gain("v1"), a, "{names}");
        assert_eq!(r.gain("v1"), mirror_gain(&r.cp, "v1"), "{names}");

        r.line(&format!("reroll {names} every 10s"));
        assert!(state(&r.cp).contains("# reroll"), "{names}");
        r.line(&format!("reroll stop {stop}"));
        assert!(!state(&r.cp).contains("# reroll"), "{names}");
    }
}

#[test]
fn trig_and_melo_make_one_receiver_for_each_name() {
    for (short, long) in [
        ("trig v1..v3", "trig v1, trig v2, trig v3"),
        ("melo v2..v3 60 62", "melo v2 60 62, melo v3 60 62"),
        (
            "trig u, melo v3..v2 60, trig w",
            "trig u, melo v3 60, melo v2 60, trig w",
        ),
    ] {
        same(&format!("v1.h | {short}"), &format!("v1.h | {long}"));
        same(
            &format!("seq q 1 3 | {short}"),
            &format!("seq q 1 3 | {long}"),
        );
    }
    // each of the seqs plays all of the voices
    same(
        "seq q1..q2 1 3 | trig v1..v2",
        "seq q1 1 3 | trig v1, trig v2 and seq q2 1 3 | trig v1, trig v2",
    );
}

// ---- 4. a block for each name ----

#[test]
fn trig_and_melo_without_a_name_are_the_voices_own() {
    let names = ["n1", "n2", "n3"];
    let block = "voice <> { wave s; seq h 1 3 | trig; seq m 1 2 | melo 60 67 }";
    same_each("n1..n3", &names, block);
    let mut cp = made_with(&[&block.replace("<>", "n1..n3")]);
    // what one of them has is its own
    said(&mut cp, "n2.s shape=saw and remove n3.h");
    for n in names {
        let text = state_of(&cp, n);
        assert!(text.contains(&format!("melo {n} 60 67")), "{text}");
        assert_eq!(text.contains("shape=saw"), n == "n2", "{text}");
        assert_eq!(text.contains("seq h"), n != "n3", "{text}");
    }
}

// ---- 5. pairs ----

#[test]
fn clocks_and_tunings_pair_up_in_order() {
    for (short, long) in [
        ("v1..v3 on c1..c3", "v1 on c1 and v2 on c2 and v3 on c3"),
        ("v1..v3 on c3..c1", "v1 on c3 and v2 on c2 and v3 on c1"),
        (
            "v1..v3 tuning=t1..t3 gain=0.5",
            "v1 tuning=t1 gain=0.5 and v2 tuning=t2 gain=0.5 and v3 tuning=t3 gain=0.5",
        ),
        (
            "voice n1..n2 on c2..c3 tuning=t3..t2 { wave s }",
            "voice n1 on c2 tuning=t3 { wave s } and voice n2 on c3 tuning=t2 { wave s }",
        ),
        // all names of the statement count
        ("u w on c1..c2", "u on c1 and w on c2"),
        (
            "u v1..v2 tuning=t1..t3",
            "u tuning=t1 and v1 tuning=t2 and v2 tuning=t3",
        ),
        // one is for all
        ("v1..v3 on c3 tuning=t2", &each(&V, "<> on c3 tuning=t2")),
        // the clocks may be made in the same line
        (
            "clock k1..k2 90b and v1..v2 on k1..k2",
            "clock k1 90b and clock k2 90b and v1 on k1 and v2 on k2",
        ),
    ] {
        same(short, long);
    }
}

#[test]
fn another_length_is_e402_with_both_numbers() {
    for (line, names, others) in [
        ("v1..v3 on c1..c2", "3", "2"),
        ("v1..v2 on c1..c3", "2", "3"),
        ("voice n1..n5 on c1..c3 { wave s }", "5", "3"),
        ("v1..v3 tuning=t1..t2", "3", "2"),
        ("u v1..v3 on c1..c3", "4", "3"),
        ("u on c1..c2", "1", "2"),
    ] {
        let e = fails(line, Code::WrongType);
        let said = e.to_string();
        // past the position; `v3` is a word of its own, so not a 3
        let (_, said) = said.split_once("E402").unwrap();
        let words: Vec<&str> = said.split(|c: char| !c.is_alphanumeric()).collect();
        assert!(
            words.contains(&names) && words.contains(&others),
            "{line}: {e}"
        );
    }
}

// ---- 6. limits ----

#[test]
fn sixty_four_names_and_no_more() {
    let mut cp = made_with(SESSION);
    said(&mut cp, "clock k1..k64 90b");
    assert_eq!(state(&cp).matches("clock k").count(), 64);
    for line in [
        "clock n1..n65 90b",
        "clock n65..n1 90b",
        "remove k0..k64",
        "clock n1..n4000000000 90b",
        "clock n1..n99999999999999999999999 90b",
    ] {
        refused(&mut cp, line, Code::LimitReached);
    }
}

#[test]
fn two_ranges_in_a_path_multiply() {
    let waves: Vec<String> = (1..=9).map(|i| format!("wave s{i}")).collect();
    let voices: Vec<String> = (1..=8)
        .map(|i| format!("voice n{i} {{ {} }}", waves[..8].join("; ")))
        .collect();
    let mut cp = made_with(&[&voices.join(" and ")]);
    said(&mut cp, "n1..n8.s1..s8 gain=0.25");
    assert_eq!(state(&cp).matches("gain=0.25").count(), 64);
    refused(&mut cp, "n1..n8.s1..s9 gain=0.5", Code::LimitReached);
}

// ---- 7. where it doesn't go ----

#[test]
fn elsewhere_a_range_is_e201() {
    for line in [
        "let x1..x3 = 1",
        "state v1..v3",
        "end v1..v3",
        "source v1..v3",
        "voice n from b1..b3",
        "voice n1..n3 from b1..b3",
        "w { comp k sidechain=v1..v3 }",
        "v1..v3 { comp k sidechain=v1..v3 }",
        "v1..v3 gain=v1..v3",
        "v1..v3 gain=0.5 at 4 by c1..c3",
    ] {
        fails(line, Code::Unexpected);
    }
}

// ---- 8. single objects ----

#[test]
fn state_and_warnings_name_single_objects() {
    let mut cp = made_with(SESSION);
    said(&mut cp, "v1..v3 gain=0.5");
    let text = state(&cp);
    assert!(!text.contains(".."), "{text}");
    loads_back(&cp);
    let text = said(&mut cp, "v1..v3 gain=0.5");
    for v in V {
        let one = format!("W101 '{v}'");
        assert_eq!(text.matches(&one).count(), 1, "{one}: {text}");
    }
    said(&mut cp, "v1..v3 gain=0.7 after 2 by main");
    let text = said(&mut cp, "remove v2");
    assert!(
        text.contains("W103") && text.contains("names v2)"),
        "{text}"
    );
}

#[test]
fn the_history_keeps_the_range() {
    let dir = TempDir::new("names_history");
    let line = "voice v1..v3 from \"kick\" on c1..c3";
    let path = dir.write("a.dsc", &format!("{line}\n"));
    let mut cp = lang_processor();
    local(&mut cp, &format!("source \"{}\" history", path.display()));
    assert_eq!(cp.history_out, [line]);
}

// ---- 9. engine, waiting lines, scripts, chains ----

#[test]
fn the_engine_makes_them_all_and_sets_them_in_one_frame() {
    let make = "voice <> from \"dc\" on c gain=0.2";
    for (make, start, set) in [
        (each(&V, make), "start v1 v2 v3", each(&V, "<> gain=0.3")),
        (
            make.replace("<>", "v1..v3"),
            "start v1..v3",
            "v1..v3 gain=0.3".to_string(),
        ),
    ] {
        let mut r = rig(&[&make, start]);
        let last = r.run(100)[99];
        assert_eq!(gains(&r), [0.2; 3]);
        assert!((last - 0.3).abs() < 1e-4, "three times half of 0.2: {last}");
        r.cp.submit(&set, &mut r.tx).unwrap();
        let out = r.run(500);
        assert!((out[0] - 0.45).abs() < 1e-4, "{set}: {}", out[0]);
        assert!(out.iter().all(|x| *x == out[0]), "{set}: moved twice");
        assert_eq!(gains(&r), [0.3; 3]);
    }
}

#[test]
fn a_waiting_line_changes_them_all_in_its_frame() {
    for line in [each(&V, "<> gain=0.3"), "v1..v3 gain=0.3".to_string()] {
        for when in ["at 2 by c", "after 2 by c"] {
            let mut r = playing();
            r.line(&format!("{line} {when}"));
            near(&moves_to(&mut r, 5000), &[2000]);
            assert_eq!(gains(&r), [0.3; 3], "{line} {when}");
        }
    }
}

#[test]
fn a_glide_moves_them_all() {
    for line in [
        each(&V, "<> gain=0 over 1000f"),
        "v1..v3 gain=0 over 1000f".to_string(),
    ] {
        let mut r = playing();
        r.line(&line);
        r.run(500);
        for (gain, half) in gains(&r).into_iter().zip([0.05, 0.1, 0.2]) {
            within(gain, half * 0.95, half * 1.05);
        }
        r.run(600);
        assert_eq!(gains(&r), [0.0; 3], "{line}");
    }
}

#[test]
fn then_waits_for_them_all_and_thenif_sees_a_cut_of_any() {
    for glide in [
        each(&V, "<> gain=0 over 1000f"),
        "v1..v3 gain=0 over 1000f".to_string(),
    ] {
        for (join, cut, runs) in [
            ("then", false, true),
            ("then", true, true),
            ("thenif", false, true),
            ("thenif", true, false),
        ] {
            let what = format!("{glide} {join}, cut: {cut}");
            let mut r = playing();
            r.line(&format!("{glide} {join} u pan=0.5"));
            r.run(500);
            if cut {
                r.line("v2 gain=0.5");
            }
            assert_eq!(r.pan("u"), 0.0, "{what}");
            r.run(1000);
            assert_eq!(r.pan("u") == 0.5, runs, "{what}");
            let warned = r
                .log
                .iter()
                .any(|l| l.contains("W105") && l.contains("v2.gain"));
            assert_eq!(warned, !runs, "{what}: {:?}", r.log);
        }
    }
}

#[test]
fn a_script_makes_them_before_and_after_a_wait() {
    let all = ["n1", "n2", "n3"];
    let make = "voice <> from \"dc\" on c gain=0.2";
    let set = "<> gain=0.4";
    for (make, start, set) in [
        (each(&all, make), "start n1 n2 n3", each(&all, set)),
        (
            make.replace("<>", "n1..n3"),
            "start n1..n3",
            set.replace("<>", "n1..n3"),
        ),
    ] {
        let mut r = rig(&[]);
        r.script(&format!(
            "wait 2 by c\n{make}\n{start}\nwait 2 by c\n{set}\n"
        ));
        let out = r.run(1500);
        assert!(out.iter().all(|x| *x == 0.0), "{make}");
        near(&moves_to(&mut r, 6000), &[2000, 4000]);
        assert_eq!(all.map(|n| r.gain(n)), [0.4; 3], "{set}");

        let mut r = rig(&[]);
        r.script(&format!("{make}\n{start}\n{set}\n"));
        r.run(100);
        assert_eq!(all.map(|n| r.gain(n)), [0.4; 3], "{set}");
    }
}

// ---- 10. lines without a range ----

#[test]
fn number_ranges_and_paths_are_what_they_were() {
    for (line, long) in [
        ("v1 { seq a 1..4 | trig }", "v1 { seq a 1 2 3 4 | trig }"),
        // a name that ends in a number, and then a range of steps
        ("v1 { seq a1 2..4 | trig }", "v1 { seq a1 2 3 4 | trig }"),
        ("v1.h 1..3%50", "v1.h 1%50 2%50 3%50"),
        ("v1.s1 v2.s2 gain=0.2", "v1.s1 gain=0.2 and v2.s2 gain=0.2"),
    ] {
        same(line, long);
    }
    let mut cp = made_with(SESSION);
    let e = refused(&mut cp, "v1.s3 gain=0.2", Code::UnknownName);
    assert!(e.message.contains("s3"), "{e}");
    assert_eq!(
        cp.engine_state.voices[&vid(&cp, "v1")].params[VoiceParam::Gain.index()],
        1.0
    );
}
