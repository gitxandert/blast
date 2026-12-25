//! TUNa's tests: the `tuning` statement, `tuning=` on voices and groups,
//! `state`, and removal (the engine side is in `engine/tuning_tests.rs` and
//! `processes/recv_tests.rs`).

use super::Code;
use crate::audio_processing::commands::testing::*;
use crate::audio_processing::commands::tuning::TuningSrc;
use crate::audio_processing::commands::*;
use crate::audio_processing::engine::{Conductor, EngineRx, Event};
use crate::audio_processing::test_util::{render_i16, run, setup, track};

fn session() -> CmdProcessor {
    let mut cp = lang_processor();
    lok(&mut cp, "voice bass from \"bass\"");
    cp
}

fn tun<'a>(cp: &'a CmdProcessor, name: &str) -> &'a TuningRepr {
    cp.engine_state
        .tunings
        .values()
        .find(|t| t.name == name)
        .unwrap_or_else(|| panic!("no tuning {name}"))
}

fn has_tuning(cp: &CmdProcessor, name: &str) -> bool {
    cp.engine_state.tunings.values().any(|t| t.name == name)
}

fn table(cp: &CmdProcessor, name: &str) -> crate::audio_processing::engine::Table {
    tun(cp, name).to_table().unwrap()
}

fn near(a: f32, b: f32, tol: f32) {
    assert!((a - b).abs() <= tol, "{a} is not within {tol} of {b}");
}

fn insert_table(cmd: Command) -> crate::audio_processing::engine::Table {
    let Command::Tuning(TuningArgs {
        op: TuningOp::Insert { table, .. },
        ..
    }) = cmd
    else {
        panic!("not an Insert");
    };
    *table
}

#[test]
fn edo_source() {
    let mut cp = session();
    let t = insert_table(lok(&mut cp, "tuning t19 edo=19"));
    assert_eq!(t.n, 19);
    near(t.cents(19.0), 1200.0, 1e-3);
    let t = insert_table(lok(&mut cp, "tuning bp edo=13 period=3"));
    near(t.cents(13.0), 1901.955, 0.001);
}

#[test]
fn ratio_lists_drop_the_root_and_the_period() {
    let mut cp = session();
    // the leading 1 is the root, the trailing 2 is the period
    let t = insert_table(lok(&mut cp, "tuning ji ratios=\"1 9/8 5/4 2\""));
    assert_eq!(t.n, 3);
    near(t.cents[0], 203.910, 0.001);
    near(t.cents[1], 386.314, 0.001);
    near(t.cents(3.0), 1200.0, 1e-3);
    // written as 1.5x, 7st, 700c: all pitches
    let t = insert_table(lok(&mut cp, "tuning mix ratios=\"1.5x 7st\""));
    assert_eq!(t.n, 3);
}

#[test]
fn cents_lists_are_bare_cents() {
    let mut cp = session();
    let t = insert_table(lok(&mut cp, "tuning c cents=\"100 200 1200\""));
    assert_eq!(t.n, 3);
    near(t.cents[0], 100.0, 1e-3);
    near(t.cents[1], 200.0, 1e-3);
    // a ratio in a cents list wears its x
    let t = insert_table(lok(&mut cp, "tuning d cents=\"1.5x 900\""));
    near(t.cents[0], 701.955, 0.001);
}

#[test]
fn hz_is_a_ratio_to_the_root() {
    let mut cp = session();
    let t = insert_table(lok(&mut cp, "tuning h ratios=\"330hz\" root=220hz"));
    near(t.cents[0], 701.955, 0.001);
    // the root is a pitch offset from C4: 220 Hz is 9 semitones below
    near(t.root, -300.0, 0.01);
    let t = insert_table(lok(&mut cp, "tuning n ratios=\"3/2\" root=a3"));
    near(t.root, -300.0, 1e-3);
    // and with a root of 1 there is no frequency to measure from
    let e = lerr(&mut cp, "tuning bad ratios=\"330hz\"");
    assert_eq!(e[0].code, Code::WrongType);
    assert!(e[0].message.contains("root's frequency"), "{}", e[0]);
    assert!(
        e[0].suggestion
            .as_deref()
            .unwrap_or("")
            .contains("root=220hz"),
        "{:?}",
        e[0].suggestion
    );
    assert!(!has_tuning(&cp, "bad"));
}

#[test]
fn errors() {
    let mut cp = session();
    for line in [
        "tuning a",
        "tuning a edo=12 ratios=\"3/2\"",
        "tuning a edo=12 cents=\"700\"",
        "tuning a edo=0",
        "tuning a ratios=\"\"",
        "tuning a ratios=\"3/2 banana\"",
        "tuning a cents=\"100 0c 200\"",
        "tuning a edo=12 period=0c",
        "tuning a edo=12 period=1",
        "tuning a edo=12 over 2b",
    ] {
        assert!(!lerr(&mut cp, line).is_empty(), "{line}");
        assert!(cp.engine_state.tunings.is_empty(), "{line}");
    }
    // the bad item is shown
    let e = lerr(&mut cp, "tuning a ratios=\"3/2 banana\"");
    assert!(e[0].message.contains("banana"), "{}", e[0]);
    // too many values
    let many = vec!["1.01"; 312].join(" ");
    let e = lerr(&mut cp, &format!("tuning a ratios=\"{many}\""));
    assert!(e[0].message.contains("312"), "{}", e[0]);
    let ok311 = (1..=311)
        .map(|i| format!("{}c", i))
        .collect::<Vec<_>>()
        .join(" ");
    lok(&mut cp, &format!("tuning a cents=\"{ok311}\""));
}

#[test]
fn unknown_tuning_suggests_and_a_clock_is_not_one() {
    let mut cp = session();
    lok(&mut cp, "tuning t19 edo=19");
    let e = lerr(&mut cp, "bass tuning=t91");
    assert_eq!(e[0].code, Code::UnknownName);
    assert_eq!(e[0].suggestion.as_deref(), Some("did you mean 't19'?"));
    let e = lerr(&mut cp, "bass tuning=main");
    assert!(e[0].message.contains("not a tuning"), "{}", e[0]);
    // a tuning name is taken for every kind
    assert_eq!(lerr(&mut cp, "clock t19 90b")[0].code, Code::KindClash);
}

#[test]
fn groups_pass_a_tuning_to_members_without_one() {
    let mut cp = session();
    lok(&mut cp, "tuning a edo=19");
    lok(&mut cp, "tuning b edo=24");
    lok(&mut cp, "voice lead from \"hat\" tuning=b");
    lok(&mut cp, "group g tuning=a { bass; lead }");
    let es = &cp.engine_state;
    let (a, b) = (tun(&cp, "a").id, tun(&cp, "b").id);
    assert_eq!(es.effective_tuning(vid(&cp, "g.bass")), Some(a));
    // its own wins
    assert_eq!(es.effective_tuning(vid(&cp, "g.lead")), Some(b));
    // the group's goes away, its member's own stays
    lok(&mut cp, "g tuning=none");
    assert_eq!(cp.engine_state.effective_tuning(vid(&cp, "g.bass")), None);
    assert_eq!(
        cp.engine_state.effective_tuning(vid(&cp, "g.lead")),
        Some(b)
    );
    // and a voice that clears its own follows the group again
    lok(&mut cp, "g tuning=a");
    lok(&mut cp, "g.lead tuning=none");
    assert_eq!(
        cp.engine_state.effective_tuning(vid(&cp, "g.lead")),
        Some(a)
    );
}

fn tuning_ops(cmd: Command) -> Vec<TuningOp> {
    match cmd {
        Command::Tuning(a) => vec![a.op],
        Command::Batch(b) => b.cmds.into_iter().flat_map(tuning_ops).collect(),
        _ => Vec::new(),
    }
}

#[test]
fn a_command_goes_out_for_what_was_typed_and_for_nothing_else() {
    let mut cp = session();
    lok(&mut cp, "tuning a edo=19");
    lok(&mut cp, "group g { bass }");
    let ops = tuning_ops(lok(&mut cp, "g tuning=a"));
    assert!(matches!(ops[..], [TuningOp::AssignGroup { .. }]));
    let ops = tuning_ops(lok(&mut cp, "g.bass tuning=a"));
    assert!(matches!(ops[..], [TuningOp::AssignVoice { .. }]));
    // a voice made with tuning= sends it with its Load
    let ops = tuning_ops(lok(&mut cp, "voice solo from \"hat\" tuning=a"));
    assert!(matches!(ops[..], [TuningOp::AssignVoice { .. }]));
    // membership changes need no tuning command: the engine resolves it
    assert!(tuning_ops(lok(&mut cp, "group h { solo }")).is_empty());
    assert!(tuning_ops(lok(&mut cp, "ungroup g")).is_empty());
    // saying it again changes nothing
    assert!(!local(&mut cp, "solo tuning=a").is_empty());
}

#[test]
fn remove_tuning_untunes_voices() {
    let mut cp = session();
    lok(&mut cp, "tuning t19 edo=19");
    lok(&mut cp, "group g tuning=t19 { bass }");
    lok(&mut cp, "voice solo from \"hat\" tuning=t19");
    let cmd = lok(&mut cp, "remove t19");
    assert!(cmd_has_remove(&cmd));
    let es = &cp.engine_state;
    assert!(es.tunings.is_empty());
    assert_eq!(es.groups[&gid(&cp, "g")].tuning, None);
    assert_eq!(es.voices[&vid(&cp, "solo")].tuning, None);
    assert_eq!(es.effective_tuning(vid(&cp, "g.bass")), None);
    assert!(!cp.state(None).unwrap().contains("tuning"));
    // the id is free for the next one
    lok(&mut cp, "tuning t20 edo=20");
    assert_eq!(tun(&cp, "t20").id, TuningId(0));
}

fn cmd_has_remove(cmd: &Command) -> bool {
    match cmd {
        Command::Tuning(a) => matches!(a.op, TuningOp::Remove),
        Command::Batch(b) => b.cmds.iter().any(cmd_has_remove),
        _ => false,
    }
}

#[test]
fn restating_replaces_or_glides_or_warns() {
    let mut cp = session();
    lok(&mut cp, "tuning t edo=12");
    // an unchanged restatement says so
    assert!(local(&mut cp, "t edo=12").contains("already"));
    // a changed one, with and without over
    let Command::Tuning(a) = lok(&mut cp, "t edo=24") else {
        panic!()
    };
    assert!(matches!(a.op, TuningOp::Set { frames: 0, .. }));
    let Command::Tuning(a) = lok(&mut cp, "t edo=19 over 8b") else {
        panic!()
    };
    // 8 beats of main at 120b: 4 s
    assert!(matches!(a.op, TuningOp::Set { frames, .. } if frames == 4 * 48_000));
    // settings alone change the root and keep the pitches
    let before = table(&cp, "t");
    let Command::Tuning(a) = lok(&mut cp, "t root=a2 over 1b") else {
        panic!()
    };
    assert!(matches!(a.op, TuningOp::Set { .. }));
    let after = table(&cp, "t");
    assert_eq!(before.cents[..18], after.cents[..18]);
    assert_ne!(before.root, after.root);
    // a time unit is time
    let Command::Tuning(a) = lok(&mut cp, "t edo=12 over 500ms") else {
        panic!()
    };
    assert!(matches!(a.op, TuningOp::Set { frames: 24_000, .. }));
}

// the mirror after `lines`, and its `state` text
fn mirror(lines: &[&str]) -> (CmdProcessor, String) {
    let mut cp = session();
    for l in lines {
        lok(&mut cp, l);
    }
    let text = cp.state(None).unwrap();
    (cp, text)
}

#[test]
fn state_round_trips_every_form() {
    let lines = [
        "tuning e19 edo=19",
        "tuning bp edo=13 period=3",
        "tuning ji ratios=\"9/8 5/4 4/3 3/2\" root=a3",
        "tuning c cents=\"100.5 200 350\" period=1200c root=7st",
        "tuning h ratios=\"330hz 440hz\" root=220hz period=2",
        "tuning m ratios=\"1.5x 700c 7st\" period=5/2",
        "tuning g cents=\"1.25x 400\" root=3/2",
        "group g1 tuning=ji { bass }",
        "voice solo from \"hat\" tuning=e19",
    ];
    let (cp, text) = mirror(&lines);
    assert!(text.contains("tuning e19 edo=19"), "{text}");
    assert!(
        text.contains("tuning ji ratios=\"9/8 5/4 4/3 3/2\" root=a3"),
        "{text}"
    );
    assert!(text.contains("group g1 tuning=ji"), "{text}");
    assert!(text.contains("voice solo"), "{text}");
    // the text is a script: it makes the same mirror
    let mut fresh = lang_processor();
    lok(&mut fresh, &text);
    for t in cp.engine_state.tunings.values() {
        let (name, u) = (&t.name, tun(&fresh, &t.name));
        assert_eq!(
            (&t.source, &t.period, &t.root),
            (&u.source, &u.period, &u.root),
            "{name}"
        );
    }
    assert_eq!(fresh.state(None).unwrap(), text);
    // one tuning by itself
    assert_eq!(
        cp.state(Some("e19")).unwrap(),
        "tuning e19 edo=19".to_string()
    );
}

#[test]
fn a_waiting_line_makes_it_only_when_it_fires() {
    crate::audio_processing::blast_time::sample_rate::set(48_000);
    let (mut cp, mut c) = setup(1, vec![track("kick", 1, 400_000)]);
    let boot = cp.boot();
    c.apply(boot);
    run(&mut cp, &mut c, "voice a from \"kick\"");
    run(&mut cp, &mut c, "wait 1 by main then tuning t edo=19");
    // the mirror has it (a line that waits may name it)...
    assert!(has_tuning(&cp, "t"));
    // ...a line typed now may not
    assert_eq!(lerr(&mut cp, "a tuning=t")[0].code, Code::NotCreatedYet);
    assert!(c.tunings.is_empty());
    // main runs at 120b: a beat is 24000 frames
    run(&mut cp, &mut c, "start main");
    render_i16(&mut c, 1, 24_100);
    assert_eq!(c.tunings.len(), 1);
    // the mirror and the engine agree on its id
    assert_eq!(tun(&cp, "t").id, TuningId(0));
}

#[test]
fn remove_all_removes_tunings() {
    let mut cp = session();
    lok(&mut cp, "tuning t edo=12");
    lok(&mut cp, "tuning u edo=19");
    lok(&mut cp, "bass tuning=t");
    lok(&mut cp, "remove all");
    assert!(cp.engine_state.tunings.is_empty());
    assert_eq!(cp.engine_state.ids.tunings.live(), 0);
}

#[test]
fn start_and_on_do_not_apply() {
    let mut cp = session();
    lok(&mut cp, "tuning t edo=12");
    assert_eq!(lerr(&mut cp, "start t")[0].code, Code::WrongType);
    assert_eq!(lerr(&mut cp, "bass on t")[0].code, Code::WrongType);
}

#[test]
fn melo_degrees_range_depends_on_the_target() {
    let mut cp = session();
    lok(&mut cp, "voice lead from \"hat\"");
    lok(&mut cp, "tuning t edo=19");
    lok(&mut cp, "bass tuning=t");
    // any melo takes -1024..=1024, fractions too
    lok(&mut cp, "lead { seq s 1 2 | melo lead -2 3.5 }");
    lok(&mut cp, "lead { seq s 1 2 3 | melo bass 0 3.5 -2 }");
    for line in [
        "lead { seq s 1 | melo bass 2000 }",
        "lead { seq s 1 | melo lead -1025 }",
    ] {
        let e = lerr(&mut cp, line);
        assert_eq!(e[0].code, Code::OutOfRange, "{line}");
        assert!(e[0].message.contains("-1024 to 1024"), "{}", e[0]);
    }
}

#[test]
fn help_card_and_completion_know_tunings() {
    let mut cp = session();
    lok(&mut cp, "tuning t19 edo=19");
    let help = local(&mut cp, "help tuning");
    for word in ["edo", "ratios", "cents", "period", "root"] {
        assert!(help.contains(word), "{help}");
    }
    assert!(super::card().contains("tuning"));
    assert!(local(&mut cp, "help voice").contains("tuning"));
    assert!(local(&mut cp, "help group").contains("tuning"));
    let comp = |line: &str| cp.completions(line, line.len());
    let words = comp("bass tuning=");
    assert!(words.contains(&"t19".to_string()), "{words:?}");
    assert!(words.contains(&"none".to_string()), "{words:?}");
    assert!(comp("remove ").contains(&"t19".to_string()));
    assert!(comp("tuning t edo=19 ").contains(&"period=".to_string()));
}

// the examples in docs/COMMANDS.md ("Tunings"), with tracks that exist here
#[test]
fn the_documented_examples_run() {
    let mut cp = lang_processor();
    for line in [
        "tuning t19 edo=19",
        "tuning ji ratios=\"9/8 5/4 4/3 3/2 5/3 15/8\"",
        "tuning bp edo=13 period=3",
        "tuning c cents=\"204 386 498 702 884 1088\"",
        "voice bass from \"bass\" tuning=t19 { seq s 1 2 3 4 in 4 | melo bass 0 3 6 -2 }",
        "voice lead from \"hat\" tuning=ji",
        "group keys tuning=ji { lead }",
        "t19 edo=24 over 8b",
        "bass tuning=none",
        "t19 root=a2",
        "t19 edo=12 over 500ms",
        "remove t19",
    ] {
        lok(&mut cp, line);
    }
}

#[test]
fn state_after_removing_a_tuning_lowers_back() {
    let mut cp = session();
    lok(&mut cp, "tuning t edo=19");
    lok(&mut cp, "bass tuning=t");
    lok(&mut cp, "voice lead from \"hat\"");
    lok(&mut cp, "lead { seq s 1 2 | melo bass 0 -3 }");
    lok(&mut cp, "remove t");
    let text = cp.state(None).unwrap();
    assert!(text.contains("melo bass 0 -3"), "{text}");
    assert!(!text.contains("tuning"), "{text}");
    let mut fresh = lang_processor();
    lok(&mut fresh, &text);
    assert_eq!(fresh.state(None).unwrap(), text);
}

// an engine and a mirror with `main` running, as the REPL has them
fn engine_session() -> (CmdProcessor, Conductor, EngineRx) {
    crate::audio_processing::blast_time::sample_rate::set(48_000);
    let (mut cp, mut c) = setup(1, vec![track("kick", 1, 400_000)]);
    let boot = cp.boot();
    c.apply(boot);
    let events = crate::audio_processing::test_util::rx(&mut c);
    (cp, c, events)
}

fn run_all(cp: &mut CmdProcessor, c: &mut Conductor, lines: &[&str]) {
    for l in lines {
        run(cp, c, l);
    }
}

// renders `beats` of main (120b: 24000 frames), then tells the mirror which
// waiting lines ran
fn play(cp: &mut CmdProcessor, c: &mut Conductor, events: &mut EngineRx, beats: f64) {
    render_i16(c, 1, (beats * 24_000.0) as usize);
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

fn voice_by_name(cp: &CmdProcessor, name: &str) -> VoiceId {
    cp.engine_state
        .voices
        .values()
        .find(|v| v.name == name)
        .unwrap_or_else(|| panic!("no voice {name}"))
        .id
}

// the tuning the engine plays a voice's degrees in (None if it isn't there)
fn engine_tuning(cp: &CmdProcessor, c: &Conductor, name: &str) -> Option<TuningId> {
    let v = c.voices.get(voice_by_name(cp, name).index())?;
    crate::audio_processing::engine::effective_tuning(v, &c.groups)
}

fn mirror_tuning(cp: &CmdProcessor, name: &str) -> Option<TuningId> {
    cp.engine_state.effective_tuning(voice_by_name(cp, name))
}

#[test]
fn a_waiting_ungroup_leaves_a_members_own_tuning() {
    let (mut cp, mut c, mut ev) = engine_session();
    run_all(
        &mut cp,
        &mut c,
        &[
            "tuning t edo=19",
            "tuning u edo=24",
            "voice lead from \"kick\" tuning=u",
            "group g tuning=t { lead }",
            "wait 4 by main then ungroup g",
        ],
    );
    let u = tun(&cp, "u").id;
    assert_eq!(engine_tuning(&cp, &c, "lead"), Some(u));
    play(&mut cp, &mut c, &mut ev, 4.1);
    assert_eq!(engine_tuning(&cp, &c, "lead"), Some(u));
    assert_eq!(mirror_tuning(&cp, "lead"), Some(u));
}

#[test]
fn a_waiting_ungroup_untunes_a_member_that_had_the_groups() {
    let (mut cp, mut c, mut ev) = engine_session();
    run_all(
        &mut cp,
        &mut c,
        &[
            "tuning t edo=19",
            "voice lead from \"kick\"",
            "group g tuning=t { lead }",
            "wait 4 by main then ungroup g",
        ],
    );
    let t = tun(&cp, "t").id;
    assert_eq!(engine_tuning(&cp, &c, "lead"), Some(t));
    assert_eq!(mirror_tuning(&cp, "lead"), Some(t));
    play(&mut cp, &mut c, &mut ev, 4.1);
    assert_eq!(engine_tuning(&cp, &c, "lead"), None);
    assert_eq!(mirror_tuning(&cp, "lead"), None);
}

#[test]
fn a_member_tuned_while_its_ungroup_waits_keeps_it() {
    let (mut cp, mut c, mut ev) = engine_session();
    run_all(
        &mut cp,
        &mut c,
        &[
            "tuning t edo=19",
            "tuning u edo=24",
            "voice lead from \"kick\"",
            "group g tuning=t { lead }",
            "wait 4 by main then ungroup g",
            "lead tuning=u",
        ],
    );
    let u = tun(&cp, "u").id;
    assert_eq!(engine_tuning(&cp, &c, "lead"), Some(u));
    play(&mut cp, &mut c, &mut ev, 4.1);
    assert_eq!(engine_tuning(&cp, &c, "lead"), Some(u));
    assert_eq!(mirror_tuning(&cp, "lead"), Some(u));
    // and taking its own away after the ungroup leaves it untuned
    run(&mut cp, &mut c, "lead tuning=none");
    assert_eq!(engine_tuning(&cp, &c, "lead"), None);
    assert_eq!(mirror_tuning(&cp, "lead"), None);
}

#[test]
fn an_unrelated_line_is_accepted_while_a_member_waits() {
    let (mut cp, mut c, mut ev) = engine_session();
    run_all(
        &mut cp,
        &mut c,
        &[
            "tuning t edo=19",
            "tuning u edo=24",
            "voice kick from \"kick\"",
            "group g tuning=t { voice a from \"kick\" }",
            "group h tuning=u { voice b from \"kick\" }",
            "wait 8 by main then g { voice z from \"kick\" }",
            // z doesn't exist at 2b: the line that moves it is dropped
            "wait 2 by main then h { g.z }",
            "kick gain=0.5",
        ],
    );
    play(&mut cp, &mut c, &mut ev, 2.1);
    run(&mut cp, &mut c, "kick gain=0.25");
    play(&mut cp, &mut c, &mut ev, 6.0);
    let t = tun(&cp, "t").id;
    assert_eq!(engine_tuning(&cp, &c, "z"), Some(t));
    assert_eq!(mirror_tuning(&cp, "z"), Some(t));
}

#[test]
fn a_member_made_later_follows_its_group_as_it_is_then() {
    // the group's change fires before the member exists
    let (mut cp, mut c, mut ev) = engine_session();
    run_all(
        &mut cp,
        &mut c,
        &[
            "tuning t edo=19",
            "group g tuning=t { voice a from \"kick\" }",
            "wait 2 by main then g { voice z from \"kick\" }",
            "wait 1 by main then g tuning=none",
        ],
    );
    play(&mut cp, &mut c, &mut ev, 1.1);
    assert_eq!(engine_tuning(&cp, &c, "a"), None);
    assert!(c.voices.get(voice_by_name(&cp, "z").index()).is_none());
    play(&mut cp, &mut c, &mut ev, 1.0);
    assert_eq!(engine_tuning(&cp, &c, "z"), None);
    assert_eq!(mirror_tuning(&cp, "z"), None);

    // and with no change it is tuned by the group when it is made
    let (mut cp, mut c, mut ev) = engine_session();
    run_all(
        &mut cp,
        &mut c,
        &[
            "tuning t edo=19",
            "group g tuning=t { voice a from \"kick\" }",
            "wait 1 by main then g { voice z from \"kick\" }",
        ],
    );
    play(&mut cp, &mut c, &mut ev, 1.1);
    let t = tun(&cp, "t").id;
    assert_eq!(engine_tuning(&cp, &c, "z"), Some(t));
}

#[test]
fn a_group_change_typed_while_a_member_waits_is_accepted() {
    let (mut cp, mut c, mut ev) = engine_session();
    run_all(
        &mut cp,
        &mut c,
        &[
            "tuning t edo=19",
            "group g tuning=t { voice a from \"kick\" }",
            "wait 1 by main then g { voice z from \"kick\" }",
            "g tuning=none",
        ],
    );
    assert_eq!(engine_tuning(&cp, &c, "a"), None);
    play(&mut cp, &mut c, &mut ev, 1.1);
    assert_eq!(engine_tuning(&cp, &c, "z"), None);
    assert_eq!(mirror_tuning(&cp, "z"), None);
}

#[test]
fn removing_and_remaking_a_name_in_a_waiting_line_keeps_the_old_one() {
    let mut cp = session();
    lok(&mut cp, "tuning t19 edo=19");
    lok(&mut cp, "bass tuning=t19");
    let old = tun(&cp, "t19").id;
    lok(
        &mut cp,
        "wait 4 by main then remove t19 and tuning t19 edo=12 and bass gain=0.5",
    );
    // both records are there, told apart by id; a line typed now still sees
    // the old one, which has not been removed yet
    assert_eq!(cp.engine_state.tunings.len(), 2);
    assert_eq!(cp.engine_state.tuning_named("t19"), Some(old));
    assert_eq!(cp.engine_state.voices[&vid(&cp, "bass")].tuning, Some(old));
    // the entry that removes the old one is dropped (it never runs): the
    // old tuning stays, under a free name since the new one has t19
    let bass = vid(&cp, "bass");
    let es = &mut cp.engine_state;
    let seq = es
        .waiting
        .iter()
        .find(|w| w.ids.iter().any(|(id, _)| *id == AnyId::Tuning(old)))
        .unwrap()
        .seq_no;
    es.note_schedule_fired(seq, 1, false);
    let back = &es.tunings[&old];
    assert_eq!(back.source, TuningSrc::Edo(19));
    assert_eq!(es.voices[&bass].tuning, Some(old));
    assert!(!es.limbo.iter().any(|l| l.id == AnyId::Tuning(old)));
    assert_eq!(es.tunings.len(), 2);
}
