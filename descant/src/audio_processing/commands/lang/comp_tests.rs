//! COMP's language side: lowering `comp` and its references, `state`, and
//! the warnings. The detector and the keys are tested in
//! `engine/fx/comp_tests.rs`.

use super::Code;
use crate::audio_processing::commands::testing::*;
use crate::audio_processing::commands::*;
use crate::audio_processing::engine::FxType;
use crate::audio_processing::engine::fx::{KeyRef, param_of};

fn session() -> CmdProcessor {
    let mut cp = lang_processor();
    lok(&mut cp, "voice pad from \"hat\"");
    lok(&mut cp, "voice kick from \"kick\"");
    lok(&mut cp, "voice bass from \"bass\"");
    cp
}

// every effect command in `cmd`, flattened
fn fx_ops(cmd: Command) -> Vec<FxArgs> {
    match cmd {
        Command::Fx(a) => vec![a],
        Command::Batch(b) => b.cmds.into_iter().flat_map(fx_ops).collect(),
        _ => Vec::new(),
    }
}

fn comp(cp: &CmdProcessor, owner: &str, name: &str) -> FxRepr {
    let v = cp.engine_state.voice_id(owner).unwrap();
    cp.engine_state
        .fx_list(FxOwner::Voice(v))
        .iter()
        .find(|f| f.name == name)
        .cloned()
        .unwrap()
}

fn codes(errs: &[super::LangErr]) -> Vec<Code> {
    errs.iter().map(|e| e.code).collect()
}

#[test]
fn a_comp_with_a_sidechain_inserts_then_points_at_the_voice() {
    let mut cp = session();
    let cmd = lok(
        &mut cp,
        "pad { comp c thresh=-24db ratio=6 sidechain=kick tap=pre }",
    );
    let ops = fx_ops(cmd);
    assert!(matches!(ops[0].op, FxOp::Insert { .. }));
    let kick = cp.engine_state.voice_id("kick").unwrap();
    assert!(matches!(
        ops[1].op,
        FxOp::SetRef { which: 0, target: KeyRef::Voice { index } } if index == kick.0
    ));
    assert!(matches!(
        ops[2].op,
        FxOp::SetTap {
            which: 0,
            pre: true
        }
    ));
    let Some(FxOp::Insert { params, .. }) = ops.into_iter().map(|a| a.op).next() else {
        panic!()
    };
    assert!((params[param_of(FxType::Comp, "thresh").unwrap()] - 0.0631).abs() < 1e-3);
    assert_eq!(params[param_of(FxType::Comp, "ratio").unwrap()], 6.0);
}

#[test]
fn times_are_milliseconds() {
    let mut cp = session();
    lok(&mut cp, "pad { comp c attack=5ms release=0.2s }");
    let f = comp(&cp, "pad", "c");
    let p = |n| f.params[param_of(FxType::Comp, n).unwrap()];
    assert_eq!(p("attack"), 5.0);
    assert_eq!(p("release"), 200.0);
    lok(&mut cp, "pad.c attack=20");
    assert_eq!(comp(&cp, "pad", "c").params[2], 20.0);
    assert!(!lerr(&mut cp, "pad.c attack=500ms").is_empty());
    assert!(!lerr(&mut cp, "pad.c attack=2b").is_empty());
}

#[test]
fn thresh_wants_decibels_and_knee_a_plain_number() {
    let mut cp = session();
    let e = lerr(&mut cp, "pad { comp c thresh=-18 }");
    assert_eq!(e[0].code, Code::OutOfRange);
    assert!(
        e[0].suggestion
            .as_deref()
            .is_some_and(|h| h.contains("-18db")),
        "{:?}",
        e[0]
    );
    assert_eq!(
        lerr(&mut cp, "pad { comp c knee=6db }")[0].code,
        Code::WrongType
    );
    // the default is written as a plain number
    lok(&mut cp, "pad { comp c }");
    assert!((comp(&cp, "pad", "c").params[0] - 0.1259).abs() < 1e-6);
}

#[test]
fn a_sidechain_is_a_name_and_nothing_else() {
    let mut cp = session();
    lok(&mut cp, "pad { comp c }");
    for line in [
        "pad.c sidechain=(pick(kick, hat) every note)",
        "pad.c sidechain=3",
        "pad.c sidechain=kick over 2b",
        "pad.c sidechain=kick+hat",
        "pad.c tap=sideways",
        "pad.c tap=pre over 2b",
    ] {
        assert!(!lerr(&mut cp, line).is_empty(), "{line}");
    }
    // a clock is not a voice
    let e = lerr(&mut cp, "pad.c sidechain=main");
    assert_eq!(e[0].code, Code::WrongType);
    assert!(
        e[0].message.contains("voice or a group"),
        "{}",
        e[0].message
    );
    assert_eq!(
        lerr(&mut cp, "pad.c sidechain=nothere")[0].code,
        Code::UnknownName
    );
}

#[test]
fn a_path_names_a_grouped_voice_and_a_group_works_too() {
    let mut cp = session();
    lok(&mut cp, "group drums { kick }");
    lok(&mut cp, "pad { comp c sidechain=drums.kick }");
    let kick = cp.engine_state.voice_id("drums.kick").unwrap();
    assert_eq!(
        comp(&cp, "pad", "c").sidechain,
        Some(KeyTarget::Voice(kick))
    );
    lok(&mut cp, "pad.c sidechain=drums");
    let drums = cp.engine_state.group_id("drums").unwrap();
    assert_eq!(
        comp(&cp, "pad", "c").sidechain,
        Some(KeyTarget::Group(drums))
    );
    // saying it again changes nothing
    // it says so (W101), and the command still goes out
    let ops = fx_ops(lok(&mut cp, "pad.c sidechain=drums"));
    assert!(matches!(ops[0].op, FxOp::SetRef { .. }));
    assert!(said(&mut cp).contains("W101"));
}

#[test]
fn naming_its_own_owner_is_none() {
    let mut cp = session();
    lok(&mut cp, "pad { comp c sidechain=pad }");
    assert_eq!(comp(&cp, "pad", "c").sidechain, None);
    let text = cp.state(None).unwrap();
    assert!(!text.contains("sidechain"), "{text}");
    lok(&mut cp, "group g { bass }");
    lok(&mut cp, "g { comp c sidechain=g }");
    assert!(!cp.state(None).unwrap().contains("sidechain"));
}

#[test]
fn a_tap_is_kept_for_a_sidechain_set_later() {
    let mut cp = session();
    let cmd = lok(&mut cp, "pad { comp c tap=pre }");
    assert!(
        fx_ops(cmd)
            .iter()
            .all(|a| !matches!(a.op, FxOp::SetRef { .. }))
    );
    let text = cp.state(None).unwrap();
    assert!(text.contains("pad.c tap=pre"), "{text}");
    let ops = fx_ops(lok(&mut cp, "pad.c sidechain=kick"));
    // the tap was sent when it was written, and isn't again
    assert_eq!(ops.len(), 1);
    assert!(matches!(
        ops[0].op,
        FxOp::SetRef {
            target: KeyRef::Voice { .. },
            ..
        }
    ));
}

#[test]
fn state_round_trips_the_sidechain_and_the_tap() {
    let mut cp = session();
    for line in [
        "group drums { kick }",
        "pad { comp c thresh=-24db ratio=6 attack=5ms release=200ms knee=3 schp=120 mix=0.5 gain=3db sidechain=drums.kick tap=pre }",
        "group g { bass }",
        "g { comp k sidechain=pad }",
        "g { comp t tap=pre }",
    ] {
        lok(&mut cp, line);
    }
    let text = cp.state(None).unwrap();
    assert!(
        text.contains("pad.c sidechain=drums.kick tap=pre"),
        "{text}"
    );
    assert!(text.contains("g.k sidechain=pad"), "{text}");
    assert!(text.contains("g.t tap=pre"), "{text}");
    assert!(
        text.contains("attack=5ms") && text.contains("release=200ms"),
        "{text}"
    );
    let mut fresh = lang_processor();
    lok(&mut fresh, &text);
    assert_eq!(fresh.state(None).unwrap(), text);
    // by itself
    let one = cp.state(Some("pad.c")).unwrap();
    assert!(one.contains("sidechain=drums.kick tap=pre"), "{one}");
}

#[test]
fn sidechain_and_tap_are_not_parameters() {
    let mut cp = session();
    lok(&mut cp, "pad { comp c }");
    for target in ["c.sidechain", "c.tap"] {
        let e = lerr(
            &mut cp,
            &format!("pad {{ lfo w to={target} depth=0.1 freq=1b }}"),
        );
        assert_eq!(e[0].code, Code::UnknownSetting, "{target}");
    }
    assert!(codes(&lerr(&mut cp, "pad { env e to=c.sidechain }")).contains(&Code::UnknownSetting));
    // the parameters are still there
    lok(&mut cp, "pad { lfo w to=c.thresh depth=0.05 freq=1b }");
}

#[test]
fn removing_the_key_says_w110_and_the_comp_listens_to_itself() {
    let mut cp = session();
    lok(&mut cp, "pad { comp c sidechain=kick }");
    lok(&mut cp, "remove kick");
    let out = std::mem::take(&mut cp.outbox);
    assert!(
        out.contains("W110 pad.c: kick is gone; it listens to its own input"),
        "{out}"
    );
    assert_eq!(Code::KeyGone.as_str(), "W110");
    assert!(Code::KeyGone.is_warning());
    assert_eq!(comp(&cp, "pad", "c").sidechain, None);
    // removing a group says it too
    lok(&mut cp, "voice k2 from \"kick\"");
    lok(&mut cp, "group drums { k2 }");
    lok(&mut cp, "pad.c sidechain=drums");
    lok(&mut cp, "remove drums");
    let out = std::mem::take(&mut cp.outbox);
    assert!(out.contains("W110 pad.c: drums is gone"), "{out}");
}

#[test]
fn a_waiting_sidechain_is_dropped_if_its_key_goes_first() {
    let mut cp = session();
    lok(&mut cp, "pad { comp c }");
    lok(&mut cp, "wait 1 by main then pad.c sidechain=kick");
    lok(&mut cp, "remove kick");
    let out = std::mem::take(&mut cp.outbox);
    assert!(out.contains("W103"), "{out}");
    // the comp never had that key: no W110 on top
    assert!(!out.contains("W110"), "{out}");
    assert_eq!(comp(&cp, "pad", "c").sidechain, None);
}

#[test]
fn a_line_typed_now_may_not_name_what_a_waiting_line_removes() {
    let mut cp = session();
    lok(&mut cp, "pad { comp c }");
    lok(&mut cp, "wait 4 by main then remove kick");
    let e = lerr(&mut cp, "pad.c sidechain=kick");
    assert_eq!(e[0].code, Code::KindClash, "{}", e[0].message);
}

#[test]
fn comp_is_in_help_and_the_cards() {
    let mut cp = session();
    let help = cp.parse("help comp").map(|p| match p {
        Parsed::Local(t) => t,
        _ => String::new(),
    });
    let text = help.unwrap();
    for word in [
        "sidechain",
        "tap",
        "thresh",
        "ratio",
        "attack",
        "release",
        "knee",
        "schp",
    ] {
        assert!(text.contains(word), "{word}: {text}");
    }
}

// the text a line left for the user
fn said(cp: &mut CmdProcessor) -> String {
    std::mem::take(&mut cp.outbox)
}

#[test]
fn a_comp_that_goes_in_the_same_removal_says_nothing() {
    // its group goes with its members
    let mut cp = session();
    lok(&mut cp, "group drums { kick }");
    lok(&mut cp, "drums { comp c sidechain=drums.kick }");
    lok(&mut cp, "remove drums");
    let out = said(&mut cp);
    assert!(!out.contains("W110"), "{out}");

    // the key and the comp's voice together, in either order
    let mut cp = session();
    lok(&mut cp, "pad { comp c sidechain=kick }");
    lok(&mut cp, "remove kick pad");
    let out = said(&mut cp);
    assert!(!out.contains("W110"), "{out}");
    let mut cp = session();
    lok(&mut cp, "pad { comp c sidechain=kick }");
    lok(&mut cp, "remove pad kick");
    assert!(!said(&mut cp).contains("W110"));

    // everything
    let mut cp = session();
    lok(&mut cp, "pad { comp c sidechain=kick }");
    lok(&mut cp, "group drums { bass }");
    lok(&mut cp, "drums { comp d sidechain=kick }");
    lok(&mut cp, "remove all");
    let out = said(&mut cp);
    assert!(!out.contains("W110"), "{out}");

    // a comp that stays still says it, even when another goes
    let mut cp = session();
    lok(&mut cp, "pad { comp c sidechain=kick }");
    lok(&mut cp, "bass { comp d sidechain=kick }");
    lok(&mut cp, "remove kick bass");
    let out = said(&mut cp);
    assert!(out.contains("W110 pad.c: kick is gone"), "{out}");
    assert!(!out.contains("bass.d"), "{out}");
}

#[test]
fn a_comp_and_an_attack_take_random_values() {
    let mut cp = session();
    lok(&mut cp, "pad { comp c ratio=(roll(2, 4) every note) }");
    lok(&mut cp, "pad.c attack=(roll(1ms, 5ms) every note)");
    lok(&mut cp, "pad.c release=(pick(100ms, 0.2s) every note)");
    // a plain number of ms, and a wave's ratio is still a mode
    lok(&mut cp, "pad.c attack=(pick(1, 5) every note)");
    lok(&mut cp, "voice w { wave a freq=220 }");
    assert!(!lerr(&mut cp, "w.a ratio=(roll(1, 2) every note)").is_empty());
    // the arguments are checked as the setting would be
    assert!(!lerr(&mut cp, "pad.c attack=(roll(1ms, 500ms) every note)").is_empty());
}

#[test]
fn a_dropped_line_that_made_the_key_leaves_no_sidechain_behind() {
    let mut cp = session();
    lok(&mut cp, "pad { comp k }");
    lok(
        &mut cp,
        "wait 4 by main then voice x from \"kick\" and pad.k sidechain=x",
    );
    let x = cp.engine_state.voice_id("x").unwrap();
    // the mirror takes the key when the line runs
    assert_eq!(comp(&cp, "pad", "k").sidechain, None);
    assert_eq!(cp.engine_state.voice_id("x").unwrap(), x);
    // the line never runs: x is forgotten, and so is what pointed at it
    let es = &mut cp.engine_state;
    let seq = es.waiting.first().unwrap().seq_no;
    es.note_schedule_fired(seq, 1, false);
    assert!(es.voice_id("x").is_err());
    assert_eq!(comp(&cp, "pad", "k").sidechain, None);
    let out = said(&mut cp);
    assert!(!out.contains("W110"), "{out}");
    // a voice that takes x's id is not the key, and can be named
    lok(&mut cp, "voice y from \"kick\"");
    assert!(!cp.state(None).unwrap().contains("sidechain"));
    let ops = fx_ops(lok(&mut cp, "pad.k sidechain=y"));
    assert!(matches!(ops[0].op, FxOp::SetRef { .. }));
}

#[test]
fn a_waiting_tap_does_not_hide_the_w110_of_a_key_held_now() {
    let mut cp = session();
    lok(&mut cp, "pad { comp c sidechain=kick }");
    lok(&mut cp, "wait 1 by main then pad.c tap=pre");
    lok(&mut cp, "remove kick");
    let out = said(&mut cp);
    // the waiting tap names no object, so it isn't dropped with the key
    assert!(!out.contains("W103"), "{out}");
    assert!(out.contains("W110 pad.c: kick is gone"), "{out}");
}

#[test]
fn a_tap_never_names_an_object() {
    let mut cp = session();
    lok(&mut cp, "pad { comp c }");
    lok(&mut cp, "wait 4 by main then pad.c sidechain=kick");
    // typed now: only the tap goes out, not the waiting line's key
    let ops = fx_ops(lok(&mut cp, "pad.c tap=pre"));
    assert_eq!(ops.len(), 1);
    assert!(matches!(ops[0].op, FxOp::SetTap { pre: true, .. }));
    // the same for a voice a waiting line makes and points at
    let mut cp = session();
    lok(&mut cp, "pad { comp c }");
    lok(
        &mut cp,
        "wait 4 by main then voice x from \"kick\" and pad.c sidechain=x",
    );
    let ops = fx_ops(lok(&mut cp, "pad.c tap=pre"));
    assert!(ops.iter().all(|a| !matches!(a.op, FxOp::SetRef { .. })));
}

#[test]
fn a_lost_report_holds_the_keys_in_the_order_they_ran() {
    let mut cp = session();
    lok(&mut cp, "pad { comp c }");
    lok(&mut cp, "wait 1 by main then pad.c sidechain=kick");
    lok(&mut cp, "wait 2 by main then pad.c sidechain=bass");
    let bass = cp.engine_state.voice_id("bass").unwrap();
    let es = &mut cp.engine_state;
    // the first report was lost: only the second (seq 1) arrives, with both
    // counted
    let seq = es.waiting[1].seq_no;
    es.note_schedule_fired(seq, 2, true);
    let f = comp(&cp, "pad", "c");
    assert_eq!(f.held, Some(KeyTarget::Voice(bass)));
}

#[test]
fn a_sidechain_line_always_sends_its_ref() {
    let mut cp = session();
    lok(&mut cp, "pad { comp c }");
    lok(&mut cp, "wait 4 by main then pad.c sidechain=kick");
    // typed now, the same target the mirror has from the waiting line: the
    // engine doesn't have it, so it isn't W101, and the ref goes out
    let ops = fx_ops(lok(&mut cp, "pad.c sidechain=kick"));
    assert!(matches!(ops[0].op, FxOp::SetRef { .. }));
    assert!(!said(&mut cp).contains("W101"));
    // now the engine and the mirror both have it: W101, and still sent
    let ops = fx_ops(lok(&mut cp, "pad.c sidechain=kick"));
    assert!(matches!(ops[0].op, FxOp::SetRef { .. }));
    assert!(said(&mut cp).contains("W101"));
    // a waiting line that repeats the mirror's target carries its ref too
    lok(&mut cp, "wait 1 by main then pad.c sidechain=kick");
    let carrying = cp
        .engine_state
        .waiting
        .iter()
        .filter(|w| w.keys.len() == 1)
        .count();
    assert_eq!(carrying, 2);
}

#[test]
fn lost_reports_of_several_lines_for_one_effect_leave_it_unknown() {
    let mut cp = session();
    lok(&mut cp, "pad { comp c }");
    lok(&mut cp, "wait 2 by main then pad.c sidechain=kick");
    lok(&mut cp, "wait 1 by main then pad.c sidechain=bass");
    lok(&mut cp, "wait 3 by main then pad.c ratio=2");
    let es = &mut cp.engine_state;
    let seq = es.waiting[2].seq_no;
    es.note_schedule_fired(seq, 3, true);
    assert!(comp(&cp, "pad", "c").held_unknown);
    // so removing either says nothing
    lok(&mut cp, "remove kick");
    lok(&mut cp, "remove bass");
    assert!(!said(&mut cp).contains("W110"));
    // a typed sidechain makes it known again
    lok(&mut cp, "voice k2 from \"kick\"");
    lok(&mut cp, "pad.c sidechain=k2");
    assert!(!comp(&cp, "pad", "c").held_unknown);
    lok(&mut cp, "remove k2");
    assert!(said(&mut cp).contains("W110 pad.c: k2 is gone"));
}
