//! SCHED: `at`, `after` and `by`, against a real `Conductor`. One channel,
//! so a clock ticks once per frame; each voice's track starts with a -1
//! sample, so a frame holds -1 only when a voice is (re)triggered.

use super::*;
use crate::audio_processing::commands::AnyId;
use crate::audio_processing::commands::lang::Code;
use crate::audio_processing::dsc_time::sample_rate;
use crate::audio_processing::engine::arena::Limits;
use crate::audio_processing::test_util::{pcm, render, render_i16, run, rx, setup_with};
use crate::file_parsing::decode_helpers::AudioFile;

fn spike(name: &str) -> AudioFile {
    let mut samples = vec![1i16; 100_000];
    samples[0] = -1;
    AudioFile::new(name, "wav", 48000, 1, 16, pcm(&samples))
}

fn session_with(limits: Limits) -> (CmdProcessor, Conductor) {
    sample_rate::set(48000);
    let (mut cp, mut c) = setup_with(limits, 1, vec![spike("kick"), spike("hat")]);
    c.apply(cp.boot());
    (cp, c)
}

fn session() -> (CmdProcessor, Conductor) {
    session_with(Limits::default())
}

// a slow clock `c` (1000 frames a tick), running, with `kick` and `hat` on it
// (not started)
fn on_c() -> (CmdProcessor, Conductor) {
    let (mut cp, mut c) = session();
    for line in [
        "clock c 1000f",
        "start c",
        "voice kick from \"kick\" on c",
        "voice hat from \"hat\" on c",
    ] {
        run(&mut cp, &mut c, line);
    }
    (cp, c)
}

fn triggers(out: &[i16]) -> Vec<usize> {
    out.iter()
        .enumerate()
        .filter(|(_, s)| **s == -1)
        .map(|(f, _)| f)
        .collect()
}

fn near(got: &[usize], want: &[usize]) {
    assert_eq!(got.len(), want.len(), "got {got:?}, want {want:?}");
    for (g, w) in got.iter().zip(want) {
        assert!(g.abs_diff(*w) <= 1, "got {got:?}, want {want:?}");
    }
}

fn code(cp: &mut CmdProcessor, line: &str) -> Code {
    match cp.parse(line) {
        Err(CmdErr::Lang(errs)) => errs[0].code,
        Err(e) => panic!("'{line}': {e}"),
        Ok(_) => panic!("'{line}' should have failed"),
    }
}

fn interval(cp: &CmdProcessor, c: &Conductor, name: &str) -> f32 {
    let id = cp.engine_state.context_names[name];
    c.tempos.get(id.index()).unwrap().state.interval
}

#[test]
fn at_waits_for_next_multiple() {
    let (mut cp, mut c) = on_c();
    render(&mut c, 1, 2300);
    run(&mut cp, &mut c, "start kick at 4");
    assert_eq!(c.schedule.waiting(), 1);
    let out = render_i16(&mut c, 1, 3000);
    // 2.3 ticks in; the clock reaches 4.0 at frame 4000 of its own count
    near(&triggers(&out), &[1700]);
    assert_eq!(c.schedule.waiting(), 0);
}

#[test]
fn at_on_exact_boundary_waits_a_full_period() {
    let (mut cp, mut c) = on_c();
    render(&mut c, 1, 4000);
    run(&mut cp, &mut c, "start kick at 4");
    let out = render_i16(&mut c, 1, 5000);
    // "at" is never "now": the next multiple is 8
    near(&triggers(&out), &[4000]);
}

#[test]
fn after_counts_from_now() {
    let (mut cp, mut c) = on_c();
    render(&mut c, 1, 2300);
    run(&mut cp, &mut c, "start kick after 4");
    let out = render_i16(&mut c, 1, 5000);
    near(&triggers(&out), &[4000]);
}

#[test]
fn by_other_clock() {
    let (mut cp, mut c) = on_c();
    run(&mut cp, &mut c, "clock d 500f");
    run(&mut cp, &mut c, "start d");
    // kick is on c (1000f), but d (500f) counts: 4 ticks of d = 2000 frames
    run(&mut cp, &mut c, "start kick at 4 by d");
    let out = render_i16(&mut c, 1, 5000);
    near(&triggers(&out), &[2000]);
}

#[test]
fn counts_on_the_first_targets_clock() {
    let (mut cp, mut c) = on_c();
    run(&mut cp, &mut c, "clock d 500f");
    run(&mut cp, &mut c, "start d");
    // hat is first, and on c
    run(&mut cp, &mut c, "start hat kick after 2");
    let out = render_i16(&mut c, 1, 5000);
    // both spikes sum to -2
    let at = out.iter().position(|s| *s < -1).expect("both trigger");
    assert!(at.abs_diff(2000) <= 1, "{at}");
}

#[test]
fn scheduled_batch_applies_together() {
    let (mut cp, mut c) = on_c();
    run(&mut cp, &mut c, "start kick and start hat after 2");
    // both are one entry, and both sound on the due frame
    assert_eq!(c.schedule.waiting(), 1);
    let out = render_i16(&mut c, 1, 3000);
    // kick and hat have the same spike, so a mix of two is -2 there
    let at = out.iter().position(|s| *s < -1).expect("both trigger");
    assert!(at.abs_diff(2000) <= 1, "{at}");
}

#[test]
fn paused_clock_holds_schedule() {
    let (mut cp, mut c) = on_c();
    run(&mut cp, &mut c, "start kick after 1");
    run(&mut cp, &mut c, "pause c");
    let out = render_i16(&mut c, 1, 5000);
    assert!(triggers(&out).is_empty());
    assert_eq!(c.schedule.waiting(), 1);
    run(&mut cp, &mut c, "resume c");
    let out = render_i16(&mut c, 1, 2000);
    near(&triggers(&out), &[1000]);
}

#[test]
fn cannot_schedule_creation() {
    let (mut cp, _c) = on_c();
    let before = (
        cp.engine_state.voices.len(),
        cp.engine_state.tempos.len(),
        cp.engine_state.scheduled_pending(),
    );
    for line in [
        "voice z from \"kick\" at 4 by c",
        "voice z from \"kick\" on 90b after 4",
        "clock q 90b at 4 by main",
        "seq top 1 2 | trig kick after 4",
        "group g { kick } at 4",
        "kick on 100b at 4",
    ] {
        assert_eq!(code(&mut cp, line), Code::CannotWait, "{line}");
    }
    assert_eq!(Code::CannotWait.as_str(), "E410");
    // nothing changed, and nothing waits
    let after = (
        cp.engine_state.voices.len(),
        cp.engine_state.tempos.len(),
        cp.engine_state.scheduled_pending(),
    );
    assert_eq!(before, after);
}

#[test]
fn cannot_schedule_remove() {
    let (mut cp, mut c) = on_c();
    run(&mut cp, &mut c, "clock spare 90b");
    run(&mut cp, &mut c, "voice snare from \"hat\" on c");
    run(&mut cp, &mut c, "group g { snare }");
    for line in [
        "remove kick after 4",
        "remove spare at 4 by main",
        "ungroup g after 4",
        "remove all after 4 by main",
    ] {
        assert_eq!(code(&mut cp, line), Code::CannotWait, "{line}");
    }
    assert!(cp.engine_state.voice_id("kick").is_ok());
    assert!(cp.engine_state.group_id("g").is_ok());
}

#[test]
fn only_statements_about_objects_wait() {
    let (mut cp, _c) = on_c();
    assert_eq!(code(&mut cp, "let n = 3 at 4 by c"), Code::Unexpected);
    assert_eq!(code(&mut cp, "state at 4 by c"), Code::Unexpected);
    assert_eq!(code(&mut cp, "start kick at 0"), Code::OutOfRange);
}

#[test]
fn schedule_full_errors() {
    let limits = Limits {
        scheduled: 2,
        ..Limits::default()
    };
    let (mut cp, mut c) = session_with(limits);
    let mut rx = rx(&mut c);
    for line in [
        "clock c 1000f",
        "start c",
        "voice kick from \"kick\" on c",
        "start kick after 1",
        "kick r=1.5 after 2",
    ] {
        run(&mut cp, &mut c, line);
    }
    assert_eq!(c.schedule.waiting(), 2);
    let full = code(&mut cp, "kick r=2 after 3");
    assert_eq!(full, Code::LimitReached);
    // nothing changed for the refused line
    assert_eq!(cp.engine_state.scheduled_pending(), 2);
    // after one fires and the REPL hears of it, there is room again
    render(&mut c, 1, 1500);
    for e in rx.events() {
        if let Event::ScheduleFired {
            seq_no,
            total,
            applied,
        } = e
        {
            cp.engine_state.note_schedule_fired(seq_no, total, applied);
        }
    }
    assert_eq!(cp.engine_state.scheduled_pending(), 1);
    run(&mut cp, &mut c, "kick r=2 after 3");
    assert_eq!(c.schedule.waiting(), 2);
}

#[test]
fn a_lost_event_is_made_good_by_the_next() {
    let (mut cp, mut c) = on_c();
    let mut rx = rx(&mut c);
    run(&mut cp, &mut c, "kick r=2 after 1");
    render(&mut c, 1, 1500);
    run(&mut cp, &mut c, "kick r=1 after 1");
    render(&mut c, 1, 1500);
    // the first event never arrives
    let fired: Vec<(u64, u64)> = rx
        .events()
        .filter_map(|e| match e {
            Event::ScheduleFired { seq_no, total, .. } => Some((seq_no, total)),
            _ => None,
        })
        .collect();
    assert_eq!(fired, vec![(0, 1), (1, 2)]);
    cp.engine_state.note_schedule_fired(1, 2, true);
    assert_eq!(cp.engine_state.scheduled_pending(), 0);
}

#[test]
fn fired_box_retired_through_garbage() {
    let (mut cp, mut c) = on_c();
    let mut rx = rx(&mut c);
    // the batch's own Vec and the box both leave as garbage
    run(&mut cp, &mut c, "start kick and start hat after 1");
    render(&mut c, 1, 1500);
    let mut boxes = 0;
    while let Ok(g) = rx.garbage.pop() {
        if let Garbage::Scheduled(b) = g {
            // its contents were moved out and applied
            assert!(matches!(*b, Command::Batch(ref a) if a.cmds.is_empty()));
            boxes += 1;
        }
    }
    assert_eq!(boxes, 1);
}

#[test]
fn scheduled_retime_and_glide() {
    let (mut cp, mut c) = on_c();
    run(&mut cp, &mut c, "clock x 120b");
    run(&mut cp, &mut c, "start x");
    run(&mut cp, &mut c, "clock x 240b after 1");
    // a tick of x is 24000 frames
    render(&mut c, 1, 20000);
    assert_eq!(interval(&cp, &c, "x"), 24000.0);
    render(&mut c, 1, 5000);
    assert_eq!(interval(&cp, &c, "x"), 12000.0);

    run(&mut cp, &mut c, "clock x 120b over 1000f after 1");
    // x is 1.08 ticks in, so the line fires 12000 frames on and the glide
    // takes 1000 more
    render(&mut c, 1, 11000);
    assert_eq!(interval(&cp, &c, "x"), 12000.0);
    render(&mut c, 1, 1500);
    let mid = interval(&cp, &c, "x");
    assert!(mid > 12000.0 && mid < 24000.0, "{mid}");
    render(&mut c, 1, 1000);
    assert_eq!(interval(&cp, &c, "x"), 24000.0);
}

#[test]
fn scheduled_start_counts_as_running_for_later_glides() {
    // the mirror records a scheduled line at once, so the clock counts as
    // running for the glide after it; the engine holds the glide's effect
    // until the scheduled start has run
    let (mut cp, mut c) = session();
    run(&mut cp, &mut c, "clock a 120b");
    assert_eq!(code(&mut cp, "clock a 140b over 4"), Code::ClockOff);
    run(&mut cp, &mut c, "start a at 1 by main");
    run(&mut cp, &mut c, "clock a 240b over 1000f");
    // not running yet: the rate still stands
    render(&mut c, 1, 2000);
    assert_eq!(interval(&cp, &c, "a"), 24000.0);
    // main's first tick is 24000 frames; the start fires there, and the
    // glide then plays
    render(&mut c, 1, 24000);
    render(&mut c, 1, 1500);
    assert_eq!(interval(&cp, &c, "a"), 12000.0);
}

#[test]
fn removed_clock_drops_the_waiting_line() {
    let (mut cp, mut c) = session();
    let mut rx = rx(&mut c);
    run(&mut cp, &mut c, "clock a 120b");
    run(&mut cp, &mut c, "start a");
    run(&mut cp, &mut c, "clock a 90b after 1");
    run(&mut cp, &mut c, "remove a");
    render(&mut c, 1, 10);
    // it went without being applied, and its slot is free
    assert_eq!(c.schedule.waiting(), 0);
    assert!(rx.events().any(|e| e
        == Event::ScheduleFired {
            seq_no: 0,
            total: 1,
            applied: false
        }));
}

// like `run`, but returns what the line printed (warnings)
fn say(cp: &mut CmdProcessor, c: &mut Conductor, line: &str) -> String {
    let (mut tx, mut rx) = cmd_queue(4);
    let text = cp
        .submit(line, &mut tx)
        .unwrap_or_else(|e| panic!("{line}: {e}"));
    while let Some(cmd) = rx.try_pop() {
        c.apply(cmd);
    }
    text.unwrap_or_default()
}

#[test]
fn remove_drops_waiting_line_w103() {
    let (mut cp, mut c) = on_c();
    let mut rx = rx(&mut c);
    run(&mut cp, &mut c, "start kick and start hat at 4");
    run(&mut cp, &mut c, "hat gain=0.5 after 3");
    assert_eq!(c.schedule.waiting(), 2);
    let text = say(&mut cp, &mut c, "remove kick");
    assert!(
        text.contains(
            "W103 the waiting line 'start kick and start hat at 4' is dropped (it names kick)"
        ),
        "{text}"
    );
    // the engine dropped it at once, unapplied, and the other line stays
    assert_eq!(c.schedule.waiting(), 1);
    assert_eq!(cp.engine_state.waiting.len(), 1);
    // a new voice takes the freed ID; no line reaches it
    run(&mut cp, &mut c, "voice snare from \"hat\" on c");
    assert_eq!(
        cp.engine_state.voice_id("snare").unwrap(),
        VoiceId(0),
        "the ID is reused"
    );
    render(&mut c, 1, 4500);
    let out = render_i16(&mut c, 1, 4000);
    assert!(triggers(&out).is_empty());
    assert!(!c.voices.get(0).unwrap().state.active);
    // the dropped line's box left as garbage, and the mirror was told
    let mut boxes = 0;
    while let Ok(g) = rx.garbage.pop() {
        boxes += usize::from(matches!(g, Garbage::Scheduled(_)));
    }
    assert!(boxes >= 1);
    let fired: Vec<Event> = rx.events().collect();
    assert!(
        fired.contains(&Event::ScheduleFired {
            seq_no: 0,
            total: 1,
            applied: false
        }),
        "{fired:?}"
    );
}

#[test]
fn removed_effect_drops_waiting_line_w103() {
    let (mut cp, mut c) = on_c();
    run(&mut cp, &mut c, "kick { filter lo }");
    run(&mut cp, &mut c, "kick.lo cutoff=2000 at 16");
    assert_eq!(c.schedule.waiting(), 1);
    let text = say(&mut cp, &mut c, "remove kick.lo");
    assert!(text.contains("W103") && text.contains("names lo"), "{text}");
    assert_eq!(c.schedule.waiting(), 0);
    assert!(cp.engine_state.waiting.is_empty());
    // a new filter takes the id; the line is gone, so it isn't touched
    run(&mut cp, &mut c, "kick { filter hi }");
    let v = cp.engine_state.voice_id("kick").unwrap();
    assert_eq!(cp.engine_state.fx_list(FxOwner::Voice(v))[0].id, 0);
    assert_eq!(c.schedule.waiting(), 0);
}

#[test]
fn remove_other_kinds_drops_waiting_lines() {
    let (mut cp, mut c) = on_c();
    run(&mut cp, &mut c, "clock x 120b");
    run(&mut cp, &mut c, "kick { seq beat 1 }");
    run(&mut cp, &mut c, "group g { hat }");
    run(&mut cp, &mut c, "start x");
    run(&mut cp, &mut c, "clock x 90b after 2");
    run(&mut cp, &mut c, "pause kick.beat after 2 by c");
    run(&mut cp, &mut c, "g gain=0.5 after 2 by c");
    assert_eq!(c.schedule.waiting(), 3);
    let text = say(&mut cp, &mut c, "remove x");
    assert!(text.contains("W103") && text.contains("names x"), "{text}");
    assert_eq!(c.schedule.waiting(), 2);
    let text = say(&mut cp, &mut c, "remove kick.beat");
    assert!(text.contains("names kick.beat"), "{text}");
    assert_eq!(c.schedule.waiting(), 1);
    let text = say(&mut cp, &mut c, "remove g");
    assert!(text.contains("names g"), "{text}");
    assert_eq!(c.schedule.waiting(), 0);
    assert!(cp.engine_state.waiting.is_empty());
}

#[test]
fn waiting_line_names_ids_walk_is_exhaustive() {
    // `visit_ids` and `creates_or_removes` match every variant of `Command`
    // with no wildcard arm, so a new command fails to compile until it says
    // what it names. This checks that the walk looks inside a scheduled line.
    use crate::audio_processing::commands::{AnyId, names_id};
    let (mut cp, _c) = on_c();
    let kick = cp.engine_state.voice_id("kick").unwrap();
    let hat = cp.engine_state.voice_id("hat").unwrap();
    let c_clock = cp.engine_state.context_id("c").unwrap();
    let Ok(Parsed::Engine(Command::Schedule(s))) = cp.parse("start kick and start hat after 2")
    else {
        panic!("a scheduled line");
    };
    assert!(names_id(&s.cmd, AnyId::Voice(kick)));
    assert!(names_id(&s.cmd, AnyId::Voice(hat)));
    assert!(!names_id(&s.cmd, AnyId::Tempo(c_clock)));
    let whole = Command::Schedule(s);
    assert!(names_id(&whole, AnyId::Tempo(c_clock)));
    assert!(!names_id(&whole, AnyId::Group(GroupId(0))));
}

#[test]
fn lost_fired_event_keeps_list_until_pending_zero() {
    let (mut cp, mut c) = on_c();
    let mut rx = rx(&mut c);
    run(&mut cp, &mut c, "start kick after 1");
    run(&mut cp, &mut c, "start hat after 2");
    assert_eq!(cp.engine_state.waiting.len(), 2);
    render(&mut c, 1, 1500);
    let first: Vec<Event> = rx.events().collect();
    assert_eq!(first.len(), 1);
    // that event is lost; the mirror still lists both, and pending shows 2
    assert_eq!(cp.engine_state.waiting.len(), 2);
    assert_eq!(cp.engine_state.scheduled_pending(), 2);
    render(&mut c, 1, 1000);
    let Some(Event::ScheduleFired { seq_no, total, .. }) = rx.events().next() else {
        panic!("the second event");
    };
    assert_eq!((seq_no, total), (1, 2));
    cp.engine_state.note_schedule_fired(seq_no, total, true);
    // total says nothing is pending, so the stale first entry goes too
    assert_eq!(cp.engine_state.scheduled_pending(), 0);
    assert!(cp.engine_state.waiting.is_empty());
}

#[test]
fn counting_on_stopped_clock_e409() {
    let (mut cp, mut c) = on_c();
    run(&mut cp, &mut c, "voice lead from \"kick\" on 120b");
    let Err(CmdErr::Lang(errs)) = cp.parse("start lead at 16") else {
        panic!("should fail");
    };
    assert_eq!(errs[0].code, Code::ClockOff);
    assert_eq!(
        errs[0].message,
        "clock 'lead' is off, so it can't count; add by main"
    );
    assert_eq!(cp.engine_state.scheduled_pending(), 0);
    // by a running clock it is fine
    run(&mut cp, &mut c, "start lead at 16 by main");
    // and a stopped `by` clock is no better
    run(&mut cp, &mut c, "clock idle 100f");
    assert_eq!(code(&mut cp, "start kick at 4 by idle"), Code::ClockOff);
}

#[test]
fn counting_on_paused_clock_waits() {
    let (mut cp, mut c) = on_c();
    run(&mut cp, &mut c, "pause c");
    run(&mut cp, &mut c, "start kick after 1");
    assert_eq!(c.schedule.waiting(), 1);
    let out = render_i16(&mut c, 1, 3000);
    assert!(triggers(&out).is_empty());
    run(&mut cp, &mut c, "resume c");
    let out = render_i16(&mut c, 1, 3000);
    assert_eq!(triggers(&out).len(), 1);
}

#[test]
fn schedule_full_e601() {
    let limits = Limits {
        scheduled: 1,
        ..Limits::default()
    };
    let (mut cp, mut c) = session_with(limits);
    for line in [
        "clock c 1000f",
        "start c",
        "voice kick from \"kick\" on c",
        "start kick after 1",
    ] {
        run(&mut cp, &mut c, line);
    }
    assert_eq!(code(&mut cp, "kick r=2 after 3"), Code::LimitReached);
    assert_eq!(Code::LimitReached.as_str(), "E601");
}

// ---- then, thenif, wait (PKa) ----

use crate::audio_processing::engine::events::describe;
use crate::audio_processing::engine::{EngineRx, VoiceParam};
use crate::audio_processing::test_util::{ctx, gid, vid};

// `c` at 1000 frames a tick, four voices on it, all playing
fn chain_session() -> (CmdProcessor, Conductor) {
    let (mut cp, mut c) = on_c();
    for line in [
        "voice snare from \"kick\" on c",
        "voice tom from \"hat\" on c",
        "start kick",
        "start hat",
        "start snare",
        "start tom",
    ] {
        run(&mut cp, &mut c, line);
    }
    (cp, c)
}

fn gain_at(c: &Conductor, v: VoiceId) -> f32 {
    c.voices
        .get(v.index())
        .unwrap()
        .state
        .get_param(VoiceParam::Gain)
}

fn gain_of(cp: &CmdProcessor, c: &Conductor, name: &str) -> f32 {
    gain_at(c, vid(cp, name))
}

// renders one frame at a time until `done`; the number of frames rendered
fn frames_until(c: &mut Conductor, max: usize, mut done: impl FnMut(&Conductor) -> bool) -> usize {
    for n in 1..=max {
        render(c, 1, 1);
        if done(c) {
            return n;
        }
    }
    panic!("not done after {max} frames");
}

// what the REPL does with the engine's events: feed the mirror, collect the
// texts it would print
fn pump(cp: &mut CmdProcessor, rx: &mut EngineRx) -> Vec<String> {
    let mut printed = Vec::new();
    for e in rx.events() {
        match e {
            Event::ScheduleFired {
                seq_no,
                total,
                applied,
            } => cp.engine_state.note_schedule_fired(seq_no, total, applied),
            // as the REPL: an event without text prints nothing
            other => {
                printed.extend(Some(describe(&other, &cp.engine_state)).filter(|t| !t.is_empty()))
            }
        }
    }
    printed
}

fn settled(cp: &mut CmdProcessor, c: &Conductor, rx: &mut EngineRx) {
    pump(cp, rx);
    assert_eq!(cp.engine_state.scheduled_pending(), 0);
    assert_eq!(c.schedule.waiting(), 0);
    assert!(cp.engine_state.waiting.is_empty());
}

#[test]
fn then_waits_for_longest_glide() {
    let (mut cp, mut c) = chain_session();
    let snare = vid(&cp, "snare");
    run(
        &mut cp,
        &mut c,
        "kick gain=0 over 2b and hat gain=0 over 3b then snare gain=0.5",
    );
    // the right side applies on exactly the frame the 3-tick glide is over
    let n = frames_until(&mut c, 5000, |c| gain_at(c, snare) == 0.5);
    assert_eq!(n, 3001);
    assert_eq!(gain_of(&cp, &c, "hat"), 0.0);
}

#[test]
fn then_after_action_is_immediate() {
    let (mut cp, mut c) = chain_session();
    run(
        &mut cp,
        &mut c,
        "snare gain=0.5 then snare gain=0.25 and tom gain=0.5",
    );
    // nothing glides, so all of it runs in the first frame, in order
    render(&mut c, 1, 1);
    assert_eq!(gain_of(&cp, &c, "snare"), 0.25);
    assert_eq!(gain_of(&cp, &c, "tom"), 0.5);
}

#[test]
fn then_chain_three() {
    let (mut cp, mut c) = chain_session();
    let snare = vid(&cp, "snare");
    let mut rx = rx(&mut c);
    run(
        &mut cp,
        &mut c,
        "kick gain=0 over 1b then hat gain=0 over 2b then snare gain=0.5",
    );
    let n = frames_until(&mut c, 5000, |c| gain_at(c, snare) == 0.5);
    assert_eq!(n, 3001);
    settled(&mut cp, &c, &mut rx);
}

#[test]
fn then_runs_after_retarget() {
    let (mut cp, mut c) = chain_session();
    let snare = vid(&cp, "snare");
    run(&mut cp, &mut c, "kick gain=0 over 2b then snare gain=0.5");
    render(&mut c, 1, 500);
    run(&mut cp, &mut c, "kick gain=1 over 4b");
    // `then` runs whatever happened to the left side, at the original due
    let n = frames_until(&mut c, 5000, |c| gain_at(c, snare) == 0.5);
    assert_eq!(n, 1501);
}

#[test]
fn then_removed_object_drops_statement_w103() {
    let (mut cp, mut c) = chain_session();
    let mut rx = rx(&mut c);
    run(
        &mut cp,
        &mut c,
        "kick gain=0 over 4b then hat gain=0.5 and snare gain=0.5 then tom gain=0.5",
    );
    let text = say(&mut cp, &mut c, "remove hat");
    assert_eq!(text.matches("W103").count(), 1, "{text}");
    assert!(text.contains("names hat"), "{text}");
    // snare and tom (the part after the next `then`) still run
    let tom = vid(&cp, "tom");
    render(&mut c, 1, 4000);
    assert_eq!(gain_of(&cp, &c, "snare"), 1.0);
    render(&mut c, 1, 2);
    assert_eq!(gain_of(&cp, &c, "snare"), 0.5);
    assert_eq!(gain_at(&c, tom), 0.5);
    settled(&mut cp, &c, &mut rx);
}

#[test]
fn then_removed_object_in_a_later_part_keeps_the_rest() {
    let (mut cp, mut c) = chain_session();
    let mut rx = rx(&mut c);
    let tom = vid(&cp, "tom");
    run(
        &mut cp,
        &mut c,
        "kick gain=0 over 4b then hat gain=0.5 then snare gain=0.5 then tom gain=0.5",
    );
    let text = say(&mut cp, &mut c, "remove snare");
    assert_eq!(text.matches("W103").count(), 1, "{text}");
    assert!(text.contains("names snare"), "{text}");
    render(&mut c, 1, 4000);
    assert_eq!(gain_at(&c, tom), 1.0);
    // the part after the removed statement still runs on its due frame
    render(&mut c, 1, 1);
    assert_eq!(gain_at(&c, tom), 0.5);
    assert_eq!(gain_of(&cp, &c, "hat"), 0.5);
    settled(&mut cp, &c, &mut rx);
}

#[test]
fn thenif_retarget_drops_rest_w105() {
    let (mut cp, mut c) = chain_session();
    let mut rx = rx(&mut c);
    run(
        &mut cp,
        &mut c,
        "kick gain=0 over 2b thenif snare gain=0.5 and tom gain=0.5",
    );
    render(&mut c, 1, 500);
    run(&mut cp, &mut c, "kick gain=1 over 4b");
    render(&mut c, 1, 4000);
    assert_eq!(gain_of(&cp, &c, "snare"), 1.0);
    assert_eq!(gain_of(&cp, &c, "tom"), 1.0);
    let printed = pump(&mut cp, &mut rx);
    assert_eq!(
        printed,
        ["W105 thenif: the glide on kick.gain was cut short; the rest of the line was dropped"]
    );
    settled(&mut cp, &c, &mut rx);
}

#[test]
fn thenif_set_without_over_drops_rest() {
    let (mut cp, mut c) = chain_session();
    let mut rx = rx(&mut c);
    run(&mut cp, &mut c, "kick gain=0 over 2b thenif snare gain=0.5");
    render(&mut c, 1, 500);
    run(&mut cp, &mut c, "kick gain=1");
    render(&mut c, 1, 3000);
    assert_eq!(gain_of(&cp, &c, "snare"), 1.0);
    assert_eq!(pump(&mut cp, &mut rx).len(), 1);
}

#[test]
fn thenif_success_runs() {
    let (mut cp, mut c) = chain_session();
    let snare = vid(&cp, "snare");
    let mut rx = rx(&mut c);
    run(&mut cp, &mut c, "kick gain=0 over 2b thenif snare gain=0.5");
    let n = frames_until(&mut c, 5000, |c| gain_at(c, snare) == 0.5);
    assert_eq!(n, 2001);
    assert!(pump(&mut cp, &mut rx).is_empty());
    settled(&mut cp, &c, &mut rx);
}

#[test]
fn thenif_after_jump_succeeds() {
    let (mut cp, mut c) = chain_session();
    run(&mut cp, &mut c, "stop kick");
    // a voice that isn't playing jumps: nothing to cut short
    run(&mut cp, &mut c, "kick gain=0 over 2b thenif snare gain=0.5");
    render(&mut c, 1, 2);
    assert_eq!(gain_of(&cp, &c, "snare"), 0.5);
}

#[test]
fn then_thenif_chain() {
    let (mut cp, mut c) = chain_session();
    let mut rx = rx(&mut c);
    let line =
        "kick gain=0 over 1b then hat gain=0 over 1b thenif snare gain=0.5 then tom gain=0.5";
    run(&mut cp, &mut c, line);
    // untouched: snare at 2 ticks, tom with it (the snare doesn't glide)
    let tom = vid(&cp, "tom");
    let n = frames_until(&mut c, 5000, |c| gain_at(c, tom) == 0.5);
    assert_eq!(n, 2001);
    assert_eq!(gain_of(&cp, &c, "snare"), 0.5);
    settled(&mut cp, &c, &mut rx);

    // the hat's glide (the thenif's left side) is cut short: the snare and
    // everything after the thenif are dropped
    run(
        &mut cp,
        &mut c,
        "snare gain=1 and tom gain=1 and kick gain=1 and hat gain=1",
    );
    render(&mut c, 1, 10);
    run(&mut cp, &mut c, line);
    render(&mut c, 1, 1500);
    // the mirror hears that the hat's glide began, as the REPL would
    let mut printed = pump(&mut cp, &mut rx);
    run(&mut cp, &mut c, "hat gain=1 over 3b");
    render(&mut c, 1, 4000);
    assert_eq!(gain_of(&cp, &c, "snare"), 1.0);
    assert_eq!(gain_of(&cp, &c, "tom"), 1.0);
    printed.extend(pump(&mut cp, &mut rx));
    assert_eq!(printed.len(), 1);
    settled(&mut cp, &c, &mut rx);
}

#[test]
fn pending_returns_to_zero() {
    let abc = "kick gain=0 over 1b then hat gain=0 over 1b then snare gain=0.5";
    let thenif = "kick gain=0 over 1b thenif hat gain=0 over 1b then snare gain=0.5";
    for (line, after) in [
        (
            "kick gain=0 over 1b then snare gain=0.5 and tom gain=0.5",
            "",
        ),
        ("kick gain=0 over 1b thenif snare gain=0.5", "kick gain=1"),
        (abc, "remove tom"),
        (abc, "remove hat"),
        (abc, "remove snare"),
        (
            "kick gain=0 over 1b then hat gain=0.5 then snare gain=0.5 then tom gain=0.5",
            "remove snare",
        ),
        (
            "kick gain=0 over 1b then hat gain=0.5 then snare gain=0.5 then tom gain=0.5",
            "remove hat",
        ),
        (
            "wait 2 by c then hat gain=0.5 then snare gain=0.5 then tom gain=0.5",
            "remove hat",
        ),
        (thenif, "remove snare"),
        (thenif, "remove kick"),
        (thenif, "hat gain=1"),
        ("kick gain=0 over 1b then snare gain=0.5 at 4", ""),
        (
            "wait 2 by c then snare gain=0.5 and tom gain=0.5 then hat gain=0.5",
            "remove hat",
        ),
    ] {
        let (mut cp, mut c) = chain_session();
        let mut rx = rx(&mut c);
        run(&mut cp, &mut c, line);
        render(&mut c, 1, 300);
        if !after.is_empty() {
            run(&mut cp, &mut c, after);
        }
        render(&mut c, 1, 12000);
        pump(&mut cp, &mut rx);
        assert_eq!(c.schedule.waiting(), 0, "{line} / {after}");
        assert_eq!(cp.engine_state.scheduled_pending(), 0, "{line} / {after}");
        assert!(cp.engine_state.waiting.is_empty(), "{line} / {after}");
    }
}

#[test]
fn then_cannot_stage_buffers_e410() {
    let (mut cp, _c) = chain_session();
    let before = cp.engine_state.scheduled_pending();
    for line in [
        "kick gain=0 over 1b thenif buffer b length=4f",
        "kick gain=0 over 1b then snare gain=1 and kick on 100b",
        "wait 1 then buffer b length=4f",
    ] {
        assert_eq!(code(&mut cp, line), Code::CannotWait, "{line}");
    }
    assert_eq!(cp.engine_state.scheduled_pending(), before);
}

#[test]
fn only_statements_about_objects_follow_then() {
    let (mut cp, _c) = chain_session();
    for line in [
        "kick gain=0 over 1b then let x = 1",
        "kick gain=0 over 1b then state",
    ] {
        assert_eq!(code(&mut cp, line), Code::Unexpected, "{line}");
    }
}

#[test]
fn at_line_with_then() {
    let (mut cp, mut c) = chain_session();
    let snare = vid(&cp, "snare");
    run(
        &mut cp,
        &mut c,
        "kick gain=0 over 2b then snare gain=0.5 at 4",
    );
    // nothing happens before the beat: the left side starts at tick 4
    render(&mut c, 1, 3990);
    assert_eq!(gain_of(&cp, &c, "kick"), 1.0);
    let n = frames_until(&mut c, 8000, |c| gain_at(c, snare) == 0.5);
    // the beat, then 2 ticks
    assert!((2009..=2013).contains(&n), "{n}");
}

#[test]
fn wait_then_runs_after() {
    let (mut cp, mut c) = chain_session();
    run(&mut cp, &mut c, "clock main 1000f");
    let snare = vid(&cp, "snare");
    run(&mut cp, &mut c, "wait 4 then snare gain=0.5");
    let n = frames_until(&mut c, 8000, |c| gain_at(c, snare) == 0.5);
    assert!((4000..=4002).contains(&n), "{n}");

    // time units are clock time, turned into ticks at the clock's rate
    let parsed = cp.parse("wait 2s by c then tom gain=0.5");
    let Ok(Parsed::Engine(Command::Schedule(s))) = parsed else {
        panic!("a scheduled line: {:?}", parsed.err());
    };
    let WhenSpec::After { ticks, .. } = s.when else {
        panic!("a wait is an After");
    };
    assert!((ticks - 96.0).abs() < 1e-6, "{ticks}");
    let Ok(Parsed::Engine(Command::Schedule(s))) = cp.parse("wait 3b by c then tom gain=0.4")
    else {
        panic!("a scheduled line");
    };
    assert!(matches!(s.when, WhenSpec::After { ticks, .. } if ticks == 3.0));
}

#[test]
fn wait_after_glide_then_more() {
    let (mut cp, mut c) = chain_session();
    let tom = vid(&cp, "tom");
    let mut rx = rx(&mut c);
    run(
        &mut cp,
        &mut c,
        "kick gain=0 over 1b then wait 2 by c then tom gain=0.5",
    );
    let n = frames_until(&mut c, 8000, |c| gain_at(c, tom) == 0.5);
    assert!((3000..=3003).contains(&n), "{n}");
    settled(&mut cp, &c, &mut rx);
}

#[test]
fn wait_and_warns_w106() {
    let (mut cp, mut c) = chain_session();
    let text = say(&mut cp, &mut c, "wait 1 by c and snare gain=0.5");
    assert!(text.contains("W106"), "{text}");
    render(&mut c, 1, 1100);
    assert_eq!(gain_of(&cp, &c, "snare"), 0.5);
}

#[test]
fn lone_wait_is_e201() {
    let (mut cp, _c) = chain_session();
    assert_eq!(code(&mut cp, "wait 4"), Code::Unexpected);
    assert_eq!(
        code(&mut cp, "snare gain=0.5 then wait 4"),
        Code::Unexpected
    );
    assert_eq!(cp.engine_state.scheduled_pending(), 0);
}

#[test]
fn chain_counts_every_schedule_against_the_table() {
    let limits = Limits {
        scheduled: 3,
        ..Limits::default()
    };
    let (mut cp, mut c) = session_with(limits);
    for line in [
        "clock c 1000f",
        "start c",
        "voice kick from \"kick\" on c",
        "voice hat from \"hat\" on c",
    ] {
        run(&mut cp, &mut c, line);
    }
    // head, two statements and the tail for the next part: more than 3
    assert_eq!(
        code(
            &mut cp,
            "kick gain=0 over 1b then hat gain=0.5 and kick gain=1 then kick gain=0"
        ),
        Code::LimitReached
    );
    assert_eq!(cp.engine_state.scheduled_pending(), 0);
    run(&mut cp, &mut c, "kick gain=0 over 1b then hat gain=0.5");
    assert_eq!(cp.engine_state.scheduled_pending(), 1);
}

// ---- glide marks and generations ----

fn mark(c: &mut Conductor) -> u32 {
    let m = c.glide_mark;
    c.apply(Command::MarkGlides(MarkGlidesArgs {}));
    assert_eq!(c.glide_mark, 0);
    m
}

#[test]
fn voice_glide_sets_the_mark() {
    let (mut cp, mut c) = chain_session();
    mark(&mut c);
    run(&mut cp, &mut c, "kick gain=0 over 2b");
    run(&mut cp, &mut c, "hat gain=0 over 1b");
    assert_eq!(mark(&mut c), 2000);
    // a voice that isn't playing jumps: it adds nothing
    run(&mut cp, &mut c, "stop snare");
    run(&mut cp, &mut c, "snare gain=0 over 2b");
    assert_eq!(mark(&mut c), 0);
    // so does a plain set
    run(&mut cp, &mut c, "kick gain=0.5");
    assert_eq!(mark(&mut c), 0);
}

#[test]
fn voice_generation_changes_on_retarget() {
    let (mut cp, mut c) = chain_session();
    let k = vid(&cp, "kick");
    let gen_of = |c: &Conductor| {
        c.voices
            .get(k.index())
            .unwrap()
            .state
            .glide_generation(VoiceParam::Gain)
    };
    let g0 = gen_of(&c);
    run(&mut cp, &mut c, "kick gain=0 over 2b");
    let g1 = gen_of(&c);
    run(&mut cp, &mut c, "kick gain=1 over 2b");
    let g2 = gen_of(&c);
    run(&mut cp, &mut c, "kick gain=0.7");
    let g3 = gen_of(&c);
    assert!(g0 != g1 && g1 != g2 && g2 != g3);
    // another parameter doesn't touch it
    run(&mut cp, &mut c, "kick pan=0.5 over 1b");
    assert_eq!(gen_of(&c), g3);
}

#[test]
fn group_glide_mark_and_generation() {
    let (mut cp, mut c) = chain_session();
    run(&mut cp, &mut c, "group g { tom }");
    run(&mut cp, &mut c, "start g");
    mark(&mut c);
    let g = gid(&cp, "g");
    let gen0 = c.groups.get(g.index()).unwrap().state.generation;
    run(&mut cp, &mut c, "g gain=0.5 over 3000f");
    assert_eq!(mark(&mut c), 3000);
    let gen1 = c.groups.get(g.index()).unwrap().state.generation;
    run(&mut cp, &mut c, "g gain=1 over 1000f");
    assert_ne!(gen0, gen1);
    assert_ne!(gen1, c.groups.get(g.index()).unwrap().state.generation);
    run(&mut cp, &mut c, "stop g");
    mark(&mut c);
    run(&mut cp, &mut c, "g gain=0.5 over 3000f");
    assert_eq!(mark(&mut c), 0);
}

#[test]
fn tempo_glide_mark_and_generation() {
    let (mut cp, mut c) = chain_session();
    run(&mut cp, &mut c, "clock x 120b");
    run(&mut cp, &mut c, "start x");
    mark(&mut c);
    let x = ctx(&cp, "x");
    let gen0 = c.tempos.get(x.index()).unwrap().glide_gen;
    run(&mut cp, &mut c, "clock x 140b over 2b");
    // 2 ticks of 120b is a second
    assert_eq!(mark(&mut c), 48000);
    let gen1 = c.tempos.get(x.index()).unwrap().glide_gen;
    run(&mut cp, &mut c, "clock x 100b");
    assert_ne!(gen0, gen1);
    assert_ne!(gen1, c.tempos.get(x.index()).unwrap().glide_gen);
    assert_eq!(mark(&mut c), 0);
}

#[test]
fn fx_glide_mark_and_generation() {
    let (mut cp, mut c) = chain_session();
    run(&mut cp, &mut c, "kick { filter lo }");
    mark(&mut c);
    let k = vid(&cp, "kick");
    let gen_of = |c: &Conductor| {
        c.voices
            .get(k.index())
            .unwrap()
            .fx
            .generation(0, 0)
            .unwrap()
    };
    let g0 = gen_of(&c);
    run(&mut cp, &mut c, "kick.lo cutoff=500 over 1b");
    assert_eq!(mark(&mut c), 1000);
    let g1 = gen_of(&c);
    run(&mut cp, &mut c, "kick.lo cutoff=800");
    assert!(g0 != g1 && g1 != gen_of(&c));
}

#[test]
fn lfo_glide_mark_and_generation() {
    let (mut cp, mut c) = chain_session();
    run(&mut cp, &mut c, "kick { lfo wob depth=1 to=pan }");
    mark(&mut c);
    let id = *cp.engine_state.voices[&vid(&cp, "kick")]
        .procs
        .values()
        .next()
        .expect("an lfo");
    let g0 = c.procs.get(id.index()).unwrap().generations[ProcSetting::Depth.slot()];
    run(&mut cp, &mut c, "kick.wob depth=0 over 1b");
    assert_eq!(mark(&mut c), 1000);
    assert_ne!(
        g0,
        c.procs.get(id.index()).unwrap().generations[ProcSetting::Depth.slot()]
    );
}

// ---- timed scripts (PKb1) ----

fn mark_entry(slot: u8, seq: u32, tempo: TempoId, ticks: f64, cmd: Command) -> Command {
    Command::Schedule(ScheduleArgs {
        when: WhenSpec::AfterMark {
            slot,
            seq,
            tempo,
            ticks,
        },
        cmd: Box::new(cmd),
        seq_no: 0,
        script: Some(slot),
    })
}

fn set_mark(slot: u8, seq: u32, tempo: TempoId) -> Command {
    Command::SetMark(SetMarkArgs { slot, seq, tempo })
}

fn start_cmd(v: VoiceId) -> Command {
    Command::Start(StartArgs {
        target: Target::Voice(v),
    })
}

#[test]
fn mark_entry_waits_for_its_mark_then_counts_from_it() {
    let (cp, mut c) = on_c();
    let tempo = ctx(&cp, "c");
    let kick = vid(&cp, "kick");
    c.apply(set_mark(0, 0, tempo));
    // due 2 ticks after mark 1, which is not set yet
    c.apply(mark_entry(0, 1, tempo, 2.0, start_cmd(kick)));
    let out = render_i16(&mut c, 1, 5000);
    assert!(triggers(&out).is_empty());
    assert_eq!(c.schedule.waiting(), 1);
    // mark 1 is set when the clock is 5 ticks on
    c.apply(set_mark(0, 1, tempo));
    let out = render_i16(&mut c, 1, 3000);
    near(&triggers(&out), &[2000]);
    assert_eq!(c.schedule.waiting(), 0);
}

#[test]
fn cancel_script_drops_its_entries_and_refuses_late_ones() {
    let (cp, mut c) = on_c();
    let tempo = ctx(&cp, "c");
    let kick = vid(&cp, "kick");
    c.apply(set_mark(0, 0, tempo));
    c.apply(mark_entry(0, 0, tempo, 4.0, start_cmd(kick)));
    // another script's entry is not touched
    c.apply(set_mark(1, 0, tempo));
    c.apply(mark_entry(1, 0, tempo, 4.0, start_cmd(kick)));
    assert_eq!(c.schedule.waiting(), 2);
    c.apply(Command::CancelScript(CancelScriptArgs {
        slot: 0,
        stops: Vec::new(),
    }));
    assert_eq!(c.schedule.waiting(), 1);
    // a segment that was already on its way is refused
    c.apply(mark_entry(0, 0, tempo, 4.0, start_cmd(kick)));
    assert_eq!(c.schedule.waiting(), 1);
    let out = render_i16(&mut c, 1, 5000);
    near(&triggers(&out), &[4000]);
}

#[test]
fn cancel_script_stops_only_what_still_exists() {
    let (mut cp, mut c) = on_c();
    let tempo = ctx(&cp, "c");
    run(&mut cp, &mut c, "start kick hat");
    let (kick, hat) = (vid(&cp, "kick"), vid(&cp, "hat"));
    c.apply(set_mark(0, 0, tempo));
    let stop = |v| {
        Command::Stop(StopArgs {
            target: Target::Voice(v),
        })
    };
    run(&mut cp, &mut c, "remove hat");
    assert!(c.voices.get(kick.index()).unwrap().state.active);
    c.apply(Command::CancelScript(CancelScriptArgs {
        slot: 0,
        stops: vec![stop(kick), stop(hat)],
    }));
    assert!(!c.voices.get(kick.index()).unwrap().state.active);
}

// ---- staged creation (PKb2) ----

fn live_voice(c: &Conductor, v: VoiceId) -> bool {
    c.voices.get(v.index()).is_some()
}

#[test]
fn then_creates_voice_on_due_frame() {
    let (mut cp, mut c) = chain_session();
    let mut rx = rx(&mut c);
    run(
        &mut cp,
        &mut c,
        "kick gain=0 over 2b then voice z from \"kick\" on c",
    );
    // the mirror has it at once, the engine only when the glide is over
    let z = vid(&cp, "z");
    assert!(!live_voice(&c, z));
    render(&mut c, 1, 1999);
    assert!(!live_voice(&c, z));
    render(&mut c, 1, 3);
    assert!(live_voice(&c, z));
    assert!(pump(&mut cp, &mut rx).is_empty());
    settled(&mut cp, &c, &mut rx);
    assert_eq!(vid(&cp, "z"), z);
}

#[test]
fn then_remove_after_fade() {
    let (mut cp, mut c) = chain_session();
    let mut rx = rx(&mut c);
    let kick = vid(&cp, "kick");
    run(&mut cp, &mut c, "hat gain=0 over 2b thenif remove kick");
    // a line that waits sees it gone; a line typed now still names it
    assert!(cp.engine_state.voice_id("kick").is_err());
    run(&mut cp, &mut c, "kick pan=0.2");
    assert!(live_voice(&c, kick));
    render(&mut c, 1, 1900);
    assert!(live_voice(&c, kick));
    render(&mut c, 1, 200);
    assert!(!live_voice(&c, kick));
    assert!(pump(&mut cp, &mut rx).is_empty());
    settled(&mut cp, &c, &mut rx);
    // its ID is free again
    run(&mut cp, &mut c, "voice n from \"hat\" on c");
    assert_eq!(vid(&cp, "n"), kick);
}

#[test]
fn thenif_retarget_keeps_the_removed_object() {
    let (mut cp, mut c) = chain_session();
    let mut rx = rx(&mut c);
    let kick = vid(&cp, "kick");
    run(&mut cp, &mut c, "hat gain=0 over 2b thenif remove kick");
    assert!(cp.engine_state.voice_id("kick").is_err());
    render(&mut c, 1, 500);
    // the glide is cut short: the rest of the line is dropped
    run(&mut cp, &mut c, "hat gain=1 over 4b");
    render(&mut c, 1, 4000);
    assert!(live_voice(&c, kick));
    let mut printed = pump(&mut cp, &mut rx);
    printed.extend(cp.engine_state.take_notes());
    assert!(printed.iter().any(|t| t.starts_with("W105")), "{printed:?}");
    assert!(
        printed.iter().any(|t| t.contains("kick stays")),
        "{printed:?}"
    );
    // the mirror has it again, under its name and ID
    assert_eq!(vid(&cp, "kick"), kick);
    run(&mut cp, &mut c, "kick gain=0.5");
    render(&mut c, 1, 2);
    assert_eq!(gain_of(&cp, &c, "kick"), 0.5);
    settled(&mut cp, &c, &mut rx);
}

#[test]
fn dropped_line_frees_what_it_would_have_made() {
    let (mut cp, mut c) = chain_session();
    let mut rx = rx(&mut c);
    let live = cp.engine_state.ids.voices.live();
    run(
        &mut cp,
        &mut c,
        "hat gain=0 over 2b thenif voice z from \"kick\" on c",
    );
    let z = vid(&cp, "z");
    assert_eq!(cp.engine_state.ids.voices.live(), live + 1);
    render(&mut c, 1, 500);
    run(&mut cp, &mut c, "hat gain=1");
    render(&mut c, 1, 3000);
    assert!(!live_voice(&c, z));
    let mut printed = pump(&mut cp, &mut rx);
    printed.extend(cp.engine_state.take_notes());
    assert!(
        printed.iter().any(|t| t.contains("z was not created")),
        "{printed:?}"
    );
    assert!(cp.engine_state.voice_id("z").is_err());
    assert_eq!(cp.engine_state.ids.voices.live(), live);
    settled(&mut cp, &c, &mut rx);
    // the ID can be had again
    run(&mut cp, &mut c, "voice y from \"kick\" on c");
    assert_eq!(vid(&cp, "y"), z);
}

#[test]
fn held_id_not_reused() {
    let (mut cp, mut c) = chain_session();
    let mut rx = rx(&mut c);
    let kick = vid(&cp, "kick");
    run(&mut cp, &mut c, "hat gain=0 over 2b thenif remove kick");
    run(&mut cp, &mut c, "voice n from \"hat\" on c");
    assert_ne!(vid(&cp, "n"), kick);
    render(&mut c, 1, 2100);
    pump(&mut cp, &mut rx);
    // the removal ran: the ID is free for the next
    run(&mut cp, &mut c, "voice m from \"hat\" on c");
    assert_eq!(vid(&cp, "m"), kick);
    settled(&mut cp, &c, &mut rx);
}

#[test]
fn pending_object_e411() {
    let (mut cp, mut c) = chain_session();
    let mut rx = rx(&mut c);
    run(
        &mut cp,
        &mut c,
        "wait 2 by c then voice z from \"kick\" on c",
    );
    for line in ["start z", "z gain=0.5", "remove z"] {
        assert_eq!(code(&mut cp, line), Code::NotCreatedYet, "{line}");
    }
    assert_eq!(Code::NotCreatedYet.as_str(), "E411");
    // `all` doesn't reach it either
    run(&mut cp, &mut c, "start all");
    // a line that waits may name it
    run(&mut cp, &mut c, "start z after 3");
    render(&mut c, 1, 5100);
    assert!(pump(&mut cp, &mut rx).is_empty());
    let z = vid(&cp, "z");
    assert!(c.voices.get(z.index()).unwrap().state.active);
    // once it exists a line typed now can name it
    run(&mut cp, &mut c, "z gain=0.5");
    settled(&mut cp, &c, &mut rx);
}

#[test]
fn line_due_before_its_object_exists_is_dropped() {
    let (mut cp, mut c) = chain_session();
    let mut rx = rx(&mut c);
    run(
        &mut cp,
        &mut c,
        "wait 3 by c then voice z from \"kick\" on c",
    );
    run(&mut cp, &mut c, "start z after 1");
    render(&mut c, 1, 1200);
    let z = vid(&cp, "z");
    assert!(!live_voice(&c, z));
    render(&mut c, 1, 2000);
    assert!(live_voice(&c, z));
    assert!(!c.voices.get(z.index()).unwrap().state.active);
    pump(&mut cp, &mut rx);
    let notes = cp.engine_state.take_notes();
    assert!(
        notes.iter().any(|t| t.contains("didn't exist yet")),
        "{notes:?}"
    );
    settled(&mut cp, &c, &mut rx);
}

#[test]
fn at_line_still_e410() {
    let (mut cp, mut c) = chain_session();
    for line in [
        "voice z from \"kick\" on c at 4",
        "remove kick after 4",
        "group g { snare } at 4",
    ] {
        assert_eq!(code(&mut cp, line), Code::CannotWait, "{line}");
    }
    // the right side of a then after an at line may create
    run(
        &mut cp,
        &mut c,
        "start hat then voice z from \"kick\" on c at 4",
    );
    assert!(cp.engine_state.voice_id("z").is_ok());
}

#[test]
fn a_waiting_line_fires_before_the_removal_that_follows_it() {
    let (mut cp, mut c) = chain_session();
    let mut rx = rx(&mut c);
    let kick = vid(&cp, "kick");
    run(&mut cp, &mut c, "kick gain=0.5 after 2");
    run(&mut cp, &mut c, "wait 3 by c then remove kick");
    render(&mut c, 1, 2100);
    assert_eq!(gain_at(&c, kick), 0.5);
    render(&mut c, 1, 1100);
    assert!(!live_voice(&c, kick));
    pump(&mut cp, &mut rx);
    settled(&mut cp, &c, &mut rx);
}

#[test]
fn creating_in_a_chain_names_in_order() {
    let (mut cp, mut c) = chain_session();
    let mut rx = rx(&mut c);
    // each statement is its own entry: the voice exists when the next fires
    run(
        &mut cp,
        &mut c,
        "wait 1 by c then voice z from \"kick\" on c and z gain=0.25 then start z",
    );
    render(&mut c, 1, 1100);
    let z = vid(&cp, "z");
    assert!(live_voice(&c, z));
    assert_eq!(gain_at(&c, z), 0.25);
    assert!(c.voices.get(z.index()).unwrap().state.active);
    assert!(pump(&mut cp, &mut rx).is_empty());
    settled(&mut cp, &c, &mut rx);
}

fn state_of(cp: &mut CmdProcessor) -> String {
    match cp.parse("state") {
        Ok(Parsed::Local(text)) => text,
        _ => panic!("state"),
    }
}

#[test]
fn restore_brings_back_a_voice_with_its_seq_and_clock() {
    let (mut cp, mut c) = chain_session();
    let mut rx = rx(&mut c);
    run(&mut cp, &mut c, "voice w from \"kick\" on 90b");
    run(&mut cp, &mut c, "w { seq beat 1 3 }");
    let before = state_of(&mut cp);
    let (procs, tempos) = (cp.engine_state.procs.len(), cp.engine_state.tempos.len());
    run(&mut cp, &mut c, "hat gain=0 over 2b thenif remove w");
    // the voice with its seq and clock stays in the mirror, nameable now,
    // but a line that waits sees the name free
    let now = state_of(&mut cp);
    assert!(now.contains("voice w from") && now.contains("w { seq beat 1 3 }"));
    assert!(cp.engine_state.voice_id("w").is_err());
    assert_eq!(cp.engine_state.procs.len(), procs);
    assert_eq!(cp.engine_state.tempos.len(), tempos);
    render(&mut c, 1, 500);
    run(&mut cp, &mut c, "hat gain=1");
    render(&mut c, 1, 3000);
    pump(&mut cp, &mut rx);
    assert_eq!(state_of(&mut cp), before);
    assert_eq!(cp.engine_state.procs.len(), procs);
    assert_eq!(cp.engine_state.tempos.len(), tempos);
    // nothing is held any more, and the engine still has all of it
    let w = vid(&cp, "w");
    assert!(live_voice(&c, w));
    settled(&mut cp, &c, &mut rx);
}

#[test]
fn removal_that_runs_takes_the_voice_with_its_seq_and_clock() {
    let (mut cp, mut c) = chain_session();
    let mut rx = rx(&mut c);
    run(&mut cp, &mut c, "voice w from \"kick\" on 90b");
    run(&mut cp, &mut c, "w { seq beat 1 3 }");
    let (voices, procs, tempos) = (
        cp.engine_state.ids.voices.live(),
        cp.engine_state.ids.procs.live(),
        cp.engine_state.ids.tempos.live(),
    );
    run(&mut cp, &mut c, "wait 2 by c then remove w");
    // held: still counted live, so nothing can take the IDs
    assert_eq!(cp.engine_state.ids.voices.live(), voices);
    render(&mut c, 1, 2100);
    pump(&mut cp, &mut rx);
    assert_eq!(cp.engine_state.ids.voices.live(), voices - 1);
    assert_eq!(cp.engine_state.ids.procs.live(), procs - 1);
    assert_eq!(cp.engine_state.ids.tempos.live(), tempos - 1);
    settled(&mut cp, &c, &mut rx);
}

#[test]
fn staged_effect_is_pending_then_there() {
    let (mut cp, mut c) = chain_session();
    let mut rx = rx(&mut c);
    run(&mut cp, &mut c, "wait 1 by c then kick { filter lo }");
    let kick = vid(&cp, "kick");
    assert_eq!(cp.engine_state.fx_list(FxOwner::Voice(kick)).len(), 1);
    assert_eq!(code(&mut cp, "kick.lo cutoff=2000"), Code::NotCreatedYet);
    assert!(!c.voices.get(kick.index()).unwrap().fx.has(0));
    // a line that waits may name it
    run(&mut cp, &mut c, "kick.lo cutoff=2000 after 2 by c");
    render(&mut c, 1, 1100);
    assert!(c.voices.get(kick.index()).unwrap().fx.has(0));
    render(&mut c, 1, 1100);
    assert!(pump(&mut cp, &mut rx).is_empty());
    run(&mut cp, &mut c, "kick.lo cutoff=3000");
    settled(&mut cp, &c, &mut rx);
}

#[test]
fn dropped_effect_line_forgets_the_effect() {
    let (mut cp, mut c) = chain_session();
    let mut rx = rx(&mut c);
    run(
        &mut cp,
        &mut c,
        "hat gain=0 over 2b thenif kick { filter lo }",
    );
    let kick = vid(&cp, "kick");
    assert_eq!(cp.engine_state.fx_list(FxOwner::Voice(kick)).len(), 1);
    render(&mut c, 1, 500);
    run(&mut cp, &mut c, "hat gain=1");
    render(&mut c, 1, 3000);
    pump(&mut cp, &mut rx);
    assert!(cp.engine_state.fx_list(FxOwner::Voice(kick)).is_empty());
    assert!(!c.voices.get(kick.index()).unwrap().fx.has(0));
    settled(&mut cp, &c, &mut rx);
    // the first free id again
    run(&mut cp, &mut c, "kick { filter hi }");
    assert_eq!(cp.engine_state.fx_list(FxOwner::Voice(kick))[0].id, 0);
}

#[test]
fn staged_clock_made_and_removed() {
    let (mut cp, mut c) = chain_session();
    let mut rx = rx(&mut c);
    run(&mut cp, &mut c, "wait 1 by c then clock q 90b");
    let q = cp.engine_state.context_id("q").unwrap();
    assert_eq!(code(&mut cp, "start q"), Code::NotCreatedYet);
    assert!(c.tempos.get(q.index()).is_none());
    render(&mut c, 1, 1100);
    assert!(c.tempos.get(q.index()).is_some());
    pump(&mut cp, &mut rx);
    run(&mut cp, &mut c, "wait 1 by c then remove q");
    // a line typed now still names it until the removal runs
    assert!(cp.engine_state.context_id("q").is_ok());
    assert!(c.tempos.get(q.index()).is_some());
    render(&mut c, 1, 1100);
    assert!(c.tempos.get(q.index()).is_none());
    pump(&mut cp, &mut rx);
    settled(&mut cp, &c, &mut rx);
    run(&mut cp, &mut c, "clock r 100b");
    assert_eq!(cp.engine_state.context_id("r").unwrap(), q);
}

#[test]
fn a_name_made_while_a_removal_waits_is_kept_on_restore_by_renaming() {
    let (mut cp, mut c) = chain_session();
    let mut rx = rx(&mut c);
    let kick = vid(&cp, "kick");
    run(&mut cp, &mut c, "hat gain=0 over 2b thenif remove kick");
    // the name is free for a line that waits, and taken for one typed now
    assert_eq!(
        code(&mut cp, "voice kick from \"hat\" on c"),
        Code::KindClash
    );
    run(
        &mut cp,
        &mut c,
        "wait 1 by c then voice kick from \"hat\" on c",
    );
    let fresh = vid(&cp, "kick");
    assert_ne!(fresh, kick);
    render(&mut c, 1, 500);
    run(&mut cp, &mut c, "hat gain=1");
    render(&mut c, 1, 3000);
    pump(&mut cp, &mut rx);
    // the removed one is back, under a name that is free
    assert_eq!(vid(&cp, "kick"), fresh);
    assert_eq!(vid(&cp, "kick_"), kick);
    settled(&mut cp, &c, &mut rx);
}

// the mirror and the engine hold the same voices, clocks and processes
fn assert_agree(cp: &CmdProcessor, c: &Conductor, what: &str) {
    let es = &cp.engine_state;
    for i in 0..es.limits.voices as usize {
        let id = VoiceId(i as u32);
        assert_eq!(
            es.voices.contains_key(&id),
            c.voices.get(i).is_some(),
            "{what}: voice {i}"
        );
    }
    for i in 0..es.limits.tempos as usize {
        let id = TempoId(i as u32);
        assert_eq!(
            es.tempos.contains_key(&id),
            c.tempos.get(i).is_some(),
            "{what}: tempo {i}"
        );
    }
    for i in 0..es.limits.procs as usize {
        let id = ProcId(i as u32);
        assert_eq!(
            es.procs.contains_key(&id),
            c.procs.get(i).is_some(),
            "{what}: proc {i}"
        );
    }
    for i in 0..es.limits.groups as usize {
        let id = GroupId(i as u32);
        assert_eq!(
            es.groups.contains_key(&id),
            c.groups.get(i).is_some(),
            "{what}: group {i}"
        );
    }
    // every waiting removal has run or been dropped
    assert!(es.limbo.is_empty(), "{what}: {:?}", es.limbo);
}

#[test]
fn mirror_and_engine_agree_after_staged_lines_in_every_outcome() {
    for (i, lines) in [
        // ran
        vec![
            "wait 1 by c then voice z from \"kick\" on 90b",
            "wait 2 by c then z { seq s 1 3 } and start z",
        ],
        vec!["wait 1 by c then voice z from \"kick\" on c and remove snare"],
        // dropped by a retarget
        vec![
            "hat gain=0 over 2b thenif voice z from \"kick\" on 90b and z { seq s 1 }",
            "hat gain=1",
        ],
        vec!["hat gain=0 over 2b thenif remove tom", "hat gain=1"],
        // a prompt removal strands the line
        vec![
            "wait 2 by c then voice z from \"kick\" on c and start hat",
            "remove hat",
        ],
        vec![
            "wait 2 by c then tom gain=1 and remove tom",
            "snare gain=0.5",
        ],
        // created and removed by lines that wait
        vec![
            "wait 1 by c then voice z from \"kick\" on 90b and z { seq s 1 }",
            "wait 3 by c then remove z",
        ],
        // the removed one is named by an earlier waiting line
        vec!["tom gain=0.1 after 1 by c", "wait 2 by c then remove tom"],
        // groups: made, removed, dropped
        vec!["wait 1 by c then group g on c { snare and tom }"],
        vec![
            "group g on c { snare and tom }",
            "start g",
            "g gain=0 over 2b thenif remove g",
        ],
        vec![
            "group g on c { snare and tom }",
            "start g",
            "g gain=0 over 2b thenif remove g",
            "g gain=1",
        ],
        vec![
            "hat gain=0 over 2b thenif group g on c { snare and tom }",
            "hat gain=1",
        ],
        vec![
            "wait 1 by c then group g on c { snare and tom }",
            "wait 3 by c then remove g",
        ],
        vec![
            "group g on c { snare and tom }",
            "wait 2 by c then ungroup snare and remove tom",
        ],
        // seqs, clocks and lfos
        vec![
            "kick { seq beat 1 3 }",
            "hat gain=0 over 2b thenif remove kick.beat",
        ],
        vec![
            "kick { seq beat 1 3 }",
            "hat gain=0 over 2b thenif remove kick.beat",
            "hat gain=1",
        ],
        vec![
            "kick { seq beat 1 3 }",
            "hat gain=0 over 2b thenif remove kick.beat",
            "wait 3 by c then kick { seq beat 1 4 }",
        ],
        vec!["clock q 90b", "wait 1 by c then remove q"],
        vec![
            "clock q 90b",
            "hat gain=0 over 2b thenif remove q",
            "hat gain=1",
        ],
        vec![
            "clock q 90b",
            "hat gain=0 over 2b thenif remove q",
            "remove q",
        ],
        vec![
            "kick { lfo wob to=pan depth=0.3 freq=2hz }",
            "hat gain=0 over 2b thenif remove kick.wob",
        ],
        vec![
            "kick { lfo wob to=pan depth=0.3 freq=2hz }",
            "hat gain=0 over 2b thenif remove kick.wob",
            "hat gain=1",
        ],
        // the name views
        vec!["kick gain=0 over 2b thenif remove kick", "kick gain=1"],
        vec!["kick gain=0 over 2b thenif remove kick", "remove kick"],
        vec![
            "remove kick",
            "wait 2 by c then voice kick from \"hat\" on c",
        ],
        vec![
            "hat gain=0 over 2b thenif remove kick",
            "wait 1 by c then voice kick from \"hat\" on c",
            "hat gain=1",
        ],
    ]
    .into_iter()
    .enumerate()
    {
        let (mut cp, mut c) = chain_session();
        let mut rx = rx(&mut c);
        for line in &lines {
            run(&mut cp, &mut c, line);
            render(&mut c, 1, 200);
            pump(&mut cp, &mut rx);
        }
        render(&mut c, 1, 10_000);
        pump(&mut cp, &mut rx);
        let what = format!("case {i}: {lines:?}");
        assert_agree(&cp, &c, &what);
        assert_eq!(cp.engine_state.scheduled_pending(), 0, "{what}");
        assert_eq!(c.schedule.waiting(), 0, "{what}");
        assert!(cp.engine_state.waiting.is_empty(), "{what}");
        // nothing is left held or pending: every live ID is a live object
        let es = &cp.engine_state;
        assert_eq!(es.ids.voices.live() as usize, es.voices.len(), "{what}");
        assert_eq!(es.ids.tempos.live() as usize, es.tempos.len(), "{what}");
        assert_eq!(es.ids.procs.live() as usize, es.procs.len(), "{what}");
    }
}

#[test]
fn thenif_remove_group_after_fade() {
    let (mut cp, mut c) = chain_session();
    let mut rx = rx(&mut c);
    run(&mut cp, &mut c, "group drums on c { snare and tom }");
    run(&mut cp, &mut c, "start drums");
    let (drums, snare, tom) = (
        gid(&cp, "drums"),
        vid(&cp, "drums.snare"),
        vid(&cp, "drums.tom"),
    );
    run(&mut cp, &mut c, "drums gain=0 over 2b thenif remove drums");
    // a line that waits sees it gone; the mirror and the engine still have it
    assert!(cp.engine_state.group_id("drums").is_err());
    assert!(cp.engine_state.groups.contains_key(&drums));
    assert!(c.groups.get(drums.index()).is_some());
    render(&mut c, 1, 1900);
    assert!(live_voice(&c, snare) && live_voice(&c, tom));
    render(&mut c, 1, 200);
    assert!(c.groups.get(drums.index()).is_none());
    assert!(!live_voice(&c, snare) && !live_voice(&c, tom));
    assert!(pump(&mut cp, &mut rx).is_empty());
    settled(&mut cp, &c, &mut rx);
    assert!(cp.engine_state.groups.is_empty());
    assert!(!cp.engine_state.voices.contains_key(&snare));
    assert!(!cp.engine_state.voices.contains_key(&tom));
    assert_agree(&cp, &c, "group removed");
    assert_eq!(cp.engine_state.ids.groups.live(), 0);
}

#[test]
fn dropped_group_removal_keeps_members_grouped() {
    let (mut cp, mut c) = chain_session();
    let mut rx = rx(&mut c);
    run(&mut cp, &mut c, "group drums on c { snare and tom }");
    run(&mut cp, &mut c, "start drums");
    let (drums, snare) = (gid(&cp, "drums"), vid(&cp, "drums.snare"));
    run(&mut cp, &mut c, "drums gain=0 over 2b thenif remove drums");
    render(&mut c, 1, 500);
    // the name works now, and cuts the removal
    run(&mut cp, &mut c, "drums gain=1");
    render(&mut c, 1, 3000);
    let mut printed = pump(&mut cp, &mut rx);
    printed.extend(cp.engine_state.take_notes());
    assert!(printed.iter().any(|t| t.starts_with("W105")), "{printed:?}");
    assert_eq!(gid(&cp, "drums"), drums);
    let es = &cp.engine_state;
    assert_eq!(es.voices[&snare].group, Some(drums));
    assert!(es.groups[&drums].member_names.contains_key("snare"));
    assert_eq!(vid(&cp, "drums.snare"), snare);
    assert!(c.groups.get(drums.index()).is_some());
    assert!(live_voice(&c, snare));
    settled(&mut cp, &c, &mut rx);
    assert_agree(&cp, &c, "group removal dropped");
}

#[test]
fn staged_group_creation_dropped_puts_members_back() {
    let (mut cp, mut c) = chain_session();
    let mut rx = rx(&mut c);
    let before = state_of(&mut cp);
    run(
        &mut cp,
        &mut c,
        "hat gain=0 over 2b thenif group g on c { snare and tom }",
    );
    // the group is made already; its members stay out until the line runs
    let g = gid(&cp, "g");
    assert_eq!(cp.engine_state.voices[&vid(&cp, "tom")].group, None);
    assert!(c.groups.get(g.index()).is_none());
    render(&mut c, 1, 500);
    run(&mut cp, &mut c, "hat gain=1");
    render(&mut c, 1, 3000);
    let printed = pump(&mut cp, &mut rx);
    assert!(printed.iter().any(|t| t.starts_with("W105")), "{printed:?}");
    assert!(cp.engine_state.group_id("g").is_err());
    assert!(cp.engine_state.groups.is_empty());
    assert!(cp.engine_state.voices[&vid(&cp, "tom")].group.is_none());
    let after = state_of(&mut cp);
    assert_eq!(after.replace("gain=0", ""), before.replace("gain=0", ""));
    settled(&mut cp, &c, &mut rx);
    assert_agree(&cp, &c, "group creation dropped");
}

#[test]
fn retarget_by_name_cuts_the_removal() {
    let (mut cp, mut c) = chain_session();
    let mut rx = rx(&mut c);
    let kick = vid(&cp, "kick");
    run(&mut cp, &mut c, "kick gain=0 over 2b thenif remove kick");
    // a line that waits sees it gone; a line typed now names it
    assert!(cp.engine_state.voice_id("kick").is_err());
    render(&mut c, 1, 500);
    run(&mut cp, &mut c, "kick gain=1");
    render(&mut c, 1, 3000);
    let mut printed = pump(&mut cp, &mut rx);
    printed.extend(cp.engine_state.take_notes());
    assert!(printed.iter().any(|t| t.starts_with("W105")), "{printed:?}");
    assert!(live_voice(&c, kick));
    assert_eq!(vid(&cp, "kick"), kick);
    assert_eq!(gain_of(&cp, &c, "kick"), 1.0);
    settled(&mut cp, &c, &mut rx);
    assert_agree(&cp, &c, "retargeted by name");
}

#[test]
fn prompt_remove_while_removal_waits() {
    let (mut cp, mut c) = chain_session();
    let mut rx = rx(&mut c);
    let kick = vid(&cp, "kick");
    run(&mut cp, &mut c, "kick gain=0 over 2b thenif remove kick");
    let text = say(&mut cp, &mut c, "remove kick");
    assert_eq!(text.matches("W103").count(), 1, "{text}");
    assert!(text.contains("names kick"), "{text}");
    // gone now
    assert!(cp.engine_state.voice_id("kick").is_err());
    assert!(!cp.engine_state.voices.contains_key(&kick));
    render(&mut c, 1, 10);
    assert!(!live_voice(&c, kick));
    render(&mut c, 1, 3000);
    pump(&mut cp, &mut rx);
    settled(&mut cp, &c, &mut rx);
    assert_agree(&cp, &c, "prompt removal");
}

#[test]
fn prompt_create_same_name_e302() {
    let (mut cp, mut c) = chain_session();
    run(&mut cp, &mut c, "kick gain=0 over 2b thenif remove kick");
    assert_eq!(
        code(&mut cp, "voice kick from \"hat\" on c"),
        Code::KindClash
    );
    // state shows it: it still sounds
    assert!(state_of(&mut cp).contains("voice kick from"));
}

#[test]
fn script_recreates_name_after_wait() {
    let (mut cp, mut c) = chain_session();
    let mut rx = rx(&mut c);
    let first = vid(&cp, "kick");
    run(&mut cp, &mut c, "wait 1 by c then remove kick");
    // staged: the old kick is still there; a later line may use the name
    run(
        &mut cp,
        &mut c,
        "wait 2 by c then voice kick from \"kick\" on c",
    );
    let count = |cp: &mut CmdProcessor| {
        state_of(cp)
            .lines()
            .filter(|l| l.starts_with("voice kick "))
            .count()
    };
    assert_eq!(count(&mut cp), 1);
    // the old kick goes at its due frame
    render(&mut c, 1, 900);
    assert!(live_voice(&c, first));
    render(&mut c, 1, 200);
    pump(&mut cp, &mut rx);
    assert!(!live_voice(&c, first));
    assert_eq!(count(&mut cp), 0);
    // the new one appears at its own
    render(&mut c, 1, 1000);
    pump(&mut cp, &mut rx);
    assert_eq!(count(&mut cp), 1);
    let new = vid(&cp, "kick");
    assert!(live_voice(&c, new));
    settled(&mut cp, &c, &mut rx);
    assert_agree(&cp, &c, "recreated name");
}

#[test]
fn dropped_member_edits_put_voices_back() {
    for edit in [
        "hat gain=0 over 2b thenif ungroup snare",
        "hat gain=0 over 2b thenif ungroup g",
        "hat gain=0 over 2b thenif g { kick }",
    ] {
        let (mut cp, mut c) = chain_session();
        let mut rx = rx(&mut c);
        run(&mut cp, &mut c, "group g on c { snare and tom }");
        let before = state_of(&mut cp);
        run(&mut cp, &mut c, edit);
        assert_ne!(state_of(&mut cp), before, "{edit}");
        render(&mut c, 1, 500);
        run(&mut cp, &mut c, "hat gain=1");
        render(&mut c, 1, 3000);
        let printed = pump(&mut cp, &mut rx);
        assert!(printed.iter().any(|t| t.starts_with("W105")), "{edit}");
        let g = gid(&cp, "g");
        let es = &cp.engine_state;
        assert_eq!(es.voices[&vid(&cp, "g.snare")].group, Some(g), "{edit}");
        assert_eq!(es.voices[&vid(&cp, "g.tom")].group, Some(g), "{edit}");
        assert!(es.voices[&vid(&cp, "kick")].group.is_none(), "{edit}");
        assert_eq!(state_of(&mut cp), before, "{edit}");
        settled(&mut cp, &c, &mut rx);
        assert_agree(&cp, &c, edit);
    }
}

#[test]
fn group_whose_removal_waits_and_its_members_stay_nameable() {
    let (mut cp, mut c) = chain_session();
    let mut rx = rx(&mut c);
    run(&mut cp, &mut c, "group drums on c { snare and tom }");
    run(&mut cp, &mut c, "start drums");
    run(&mut cp, &mut c, "drums gain=0 over 2b thenif remove drums");
    // a line typed now names the group and its members
    run(&mut cp, &mut c, "drums.snare gain=0.5");
    run(&mut cp, &mut c, "snare pan=0.1");
    // the name is free for a line that waits, and the members are gone
    run(
        &mut cp,
        &mut c,
        "wait 1 by c then group drums on c { kick }",
    );
    let text = say(&mut cp, &mut c, "remove drums");
    assert!(text.contains("W103"), "{text}");
    render(&mut c, 1, 3000);
    pump(&mut cp, &mut rx);
    settled(&mut cp, &c, &mut rx);
    assert_agree(&cp, &c, "group removed by hand");
}

#[test]
fn removing_an_effect_still_cannot_wait() {
    let (mut cp, mut c) = chain_session();
    run(&mut cp, &mut c, "kick { filter lo }");
    assert_eq!(
        code(&mut cp, "hat gain=0 over 2b then remove kick.lo"),
        Code::CannotWait
    );
}

#[test]
fn seq_whose_removal_waits_stays_nameable() {
    let (mut cp, mut c) = chain_session();
    let mut rx = rx(&mut c);
    run(&mut cp, &mut c, "kick { seq beat 1 3 }");
    let beat = cp.engine_state.voices[&vid(&cp, "kick")].procs["beat"];
    run(
        &mut cp,
        &mut c,
        "hat gain=0 over 2b thenif remove kick.beat",
    );
    // a line typed now still names it; a line that waits does not
    let state = state_of(&mut cp);
    assert!(state.contains("seq beat 1 3"), "{state}");
    run(&mut cp, &mut c, "kick.beat 1 4");
    assert_eq!(code(&mut cp, "kick { seq beat 1 2 }"), Code::KindClash);
    assert_eq!(
        code(&mut cp, "wait 1 by c then kick.beat 1 2"),
        Code::UnknownName
    );
    // a later part may make a new one of the same name
    run(&mut cp, &mut c, "wait 3 by c then kick { seq beat 1 4 }");
    // and a seq a waiting line will make is not in `state` yet
    run(&mut cp, &mut c, "wait 4 by c then kick { seq later 1 2 }");
    assert!(!state_of(&mut cp).contains("seq later"));
    run(&mut cp, &mut c, "wait 4 by c then clock zz 70b");
    assert!(!state_of(&mut cp).contains("clock zz"));
    // cutting the glide drops the removal
    render(&mut c, 1, 500);
    run(&mut cp, &mut c, "hat gain=1");
    render(&mut c, 1, 4000);
    let mut printed = pump(&mut cp, &mut rx);
    printed.extend(cp.engine_state.take_notes());
    assert!(printed.iter().any(|t| t.starts_with("W105")), "{printed:?}");
    assert!(c.procs.get(beat.index()).is_some());
    settled(&mut cp, &c, &mut rx);
    assert_agree(&cp, &c, "seq removal dropped");
}

#[test]
fn seq_removed_by_hand_while_its_removal_waits() {
    let (mut cp, mut c) = chain_session();
    let mut rx = rx(&mut c);
    run(&mut cp, &mut c, "kick { seq beat 1 3 }");
    let beat = cp.engine_state.voices[&vid(&cp, "kick")].procs["beat"];
    run(
        &mut cp,
        &mut c,
        "hat gain=0 over 2b thenif remove kick.beat",
    );
    let text = say(&mut cp, &mut c, "remove kick.beat");
    assert!(text.contains("W103"), "{text}");
    assert!(!cp.engine_state.procs.contains_key(&beat));
    render(&mut c, 1, 3000);
    pump(&mut cp, &mut rx);
    settled(&mut cp, &c, &mut rx);
    assert_agree(&cp, &c, "seq removed by hand");
}

#[test]
fn clock_whose_removal_waits_stays_nameable() {
    let (mut cp, mut c) = chain_session();
    let mut rx = rx(&mut c);
    run(&mut cp, &mut c, "clock q 90b");
    let q = cp.engine_state.context_id("q").unwrap();
    run(&mut cp, &mut c, "hat gain=0 over 2b thenif remove q");
    // typed now: it is there
    assert!(state_of(&mut cp).contains("clock q"));
    run(&mut cp, &mut c, "start q");
    assert_eq!(code(&mut cp, "clock q 100b"), Code::KindClash);
    // a line that waits sees the name free
    assert_eq!(code(&mut cp, "wait 1 by c then start q"), Code::UnknownName);
    run(&mut cp, &mut c, "wait 1 by c then clock q 80b");
    // cut: q stays, the new q takes the name over and the old one is q_
    render(&mut c, 1, 500);
    run(&mut cp, &mut c, "hat gain=1");
    render(&mut c, 1, 3000);
    let printed = pump(&mut cp, &mut rx);
    assert!(printed.iter().any(|t| t.starts_with("W105")), "{printed:?}");
    assert_eq!(cp.engine_state.context_id("q_").unwrap(), q);
    settled(&mut cp, &c, &mut rx);
    assert_agree(&cp, &c, "clock removal dropped");
}

#[test]
fn lfo_whose_removal_waits_stays_nameable() {
    let (mut cp, mut c) = chain_session();
    let mut rx = rx(&mut c);
    run(
        &mut cp,
        &mut c,
        "kick { lfo wob to=pan depth=0.3 freq=2hz }",
    );
    run(&mut cp, &mut c, "hat gain=0 over 2b thenif remove kick.wob");
    run(&mut cp, &mut c, "kick.wob depth=0.5");
    render(&mut c, 1, 3000);
    pump(&mut cp, &mut rx);
    settled(&mut cp, &c, &mut rx);
    assert_agree(&cp, &c, "lfo removed");
}

// ---- waves in waiting lines (WAVa) ----

// the base `freq` of wave `id` of voice `name`, as the engine has it
fn wave_freq(cp: &CmdProcessor, c: &Conductor, name: &str, id: u8) -> Option<f32> {
    c.voices.get(vid(cp, name).index())?.waves.base(id, 0)
}

fn wave_ids(cp: &CmdProcessor, name: &str) -> Vec<u8> {
    cp.engine_state
        .wave_list(vid(cp, name))
        .iter()
        .map(|w| w.id)
        .collect()
}

#[test]
fn removed_wave_drops_waiting_line_and_a_reused_slot_is_untouched() {
    let (mut cp, mut c) = on_c();
    run(&mut cp, &mut c, "voice organ on c { wave s0; wave s1 }");
    run(&mut cp, &mut c, "start organ");
    run(&mut cp, &mut c, "organ.s1 freq=330 at 4");
    assert_eq!(c.schedule.waiting(), 1);
    let text = say(&mut cp, &mut c, "remove organ.s1");
    assert!(text.contains("W103") && text.contains("names s1"), "{text}");
    assert_eq!(c.schedule.waiting(), 0);
    assert!(cp.engine_state.waiting.is_empty());
    // a new wave takes the slot; the dropped line must not reach it
    run(&mut cp, &mut c, "organ { wave s2 }");
    assert_eq!(wave_ids(&cp, "organ"), [0, 1]);
    assert_eq!(wave_freq(&cp, &c, "organ", 1), Some(220.0));
    render(&mut c, 1, 6000);
    assert_eq!(wave_freq(&cp, &c, "organ", 1), Some(220.0));
    // mirror and engine agree on which slots are taken
    let v = &c.voices.get(vid(&cp, "organ").index()).unwrap().waves;
    assert!(v.has(0) && v.has(1) && !v.has(2));
}

#[test]
fn a_waiting_wave_set_runs_when_the_wave_stays() {
    let (mut cp, mut c) = on_c();
    run(&mut cp, &mut c, "voice organ on c { wave s0 }");
    run(&mut cp, &mut c, "start organ");
    run(&mut cp, &mut c, "organ.s0 freq=330 at 2");
    render(&mut c, 1, 2500);
    assert_eq!(wave_freq(&cp, &c, "organ", 0), Some(330.0));
}

#[test]
fn a_wave_made_in_a_staged_part_exists_when_its_line_runs() {
    let (mut cp, mut c) = on_c();
    let mut rx = rx(&mut c);
    run(&mut cp, &mut c, "voice organ on c { wave s0 }");
    run(&mut cp, &mut c, "start organ");
    run(
        &mut cp,
        &mut c,
        "organ.s0 gain=0.5 over 1b then organ { wave late freq=500 }",
    );
    // the mirror has it now (the line is staged), the engine when it runs
    assert_eq!(wave_ids(&cp, "organ"), [0, 1]);
    let v = vid(&cp, "organ");
    assert!(!c.voices.get(v.index()).unwrap().waves.has(1));
    render(&mut c, 1, 1500);
    assert_eq!(wave_freq(&cp, &c, "organ", 1), Some(500.0));
    settled(&mut cp, &c, &mut rx);
}

#[test]
fn a_staged_wave_goes_when_its_line_is_dropped() {
    let (mut cp, mut c) = on_c();
    let mut rx = rx(&mut c);
    run(&mut cp, &mut c, "voice organ on c { wave s0 }");
    run(&mut cp, &mut c, "start organ");
    run(
        &mut cp,
        &mut c,
        "organ.s0 gain=0.5 over 4b thenif organ { wave late }",
    );
    assert_eq!(wave_ids(&cp, "organ"), [0, 1]);
    // the voice stays: a set cuts the glide short, so the thenif is dropped
    run(&mut cp, &mut c, "organ.s0 gain=1 over 1b");
    render(&mut c, 1, 6000);
    let printed = pump(&mut cp, &mut rx);
    assert_eq!(printed.len(), 1, "{printed:?}");
    assert!(printed[0].starts_with("W105"), "{printed:?}");
    // the mirror forgot the staged wave, and the engine never had it
    assert_eq!(wave_ids(&cp, "organ"), [0]);
    let v = vid(&cp, "organ");
    assert!(!c.voices.get(v.index()).unwrap().waves.has(1));
    settled(&mut cp, &c, &mut rx);
    // and the slot is free again
    run(&mut cp, &mut c, "organ { wave again }");
    assert_eq!(wave_ids(&cp, "organ"), [0, 1]);
    assert!(c.voices.get(v.index()).unwrap().waves.has(1));
}

#[test]
fn a_staged_wave_goes_with_a_removed_voice() {
    let (mut cp, mut c) = on_c();
    let mut rx = rx(&mut c);
    run(&mut cp, &mut c, "voice organ on c { wave s0 }");
    run(&mut cp, &mut c, "start organ");
    run(
        &mut cp,
        &mut c,
        "organ.s0 gain=0.5 over 4b then organ { wave late }",
    );
    assert_eq!(wave_ids(&cp, "organ"), [0, 1]);
    // removing the voice drops the waiting line
    run(&mut cp, &mut c, "remove organ");
    pump(&mut cp, &mut rx);
    assert_eq!(c.schedule.waiting(), 0);
}

#[test]
fn a_pending_wave_does_not_keep_the_last_real_one() {
    // a waves-only voice must keep a wave: the one a waiting line will make
    // doesn't count, since that line may be dropped
    let (mut cp, mut c) = on_c();
    run(&mut cp, &mut c, "voice organ on c { wave s0 }");
    run(&mut cp, &mut c, "start organ");
    run(
        &mut cp,
        &mut c,
        "organ.s0 gain=0.5 over 4b thenif organ { wave late }",
    );
    assert_eq!(code(&mut cp, "remove organ.s0"), Code::InUse);
    assert_eq!(wave_ids(&cp, "organ"), [0, 1]);
}

#[test]
fn thenif_is_cut_by_a_set_on_a_gliding_wave_w105() {
    let (mut cp, mut c) = on_c();
    let mut rx = rx(&mut c);
    run(&mut cp, &mut c, "voice organ on c { wave s0; wave s1 }");
    run(&mut cp, &mut c, "start organ");
    run(
        &mut cp,
        &mut c,
        "organ.s0 freq=300 over 2b thenif organ.s1 gain=0.5",
    );
    render(&mut c, 1, 500);
    run(&mut cp, &mut c, "organ.s0 freq=100 over 4b");
    render(&mut c, 1, 5000);
    let printed = pump(&mut cp, &mut rx);
    assert_eq!(
        printed,
        ["W105 thenif: the glide on organ.s0.freq was cut short; the rest of the line was dropped"]
    );
    let gain = c
        .voices
        .get(vid(&cp, "organ").index())
        .unwrap()
        .waves
        .base(1, 1);
    assert_eq!(gain, Some(1.0));
    settled(&mut cp, &c, &mut rx);
}

#[test]
fn thenif_runs_when_a_wave_glide_finishes() {
    let (mut cp, mut c) = on_c();
    let mut rx = rx(&mut c);
    run(&mut cp, &mut c, "voice organ on c { wave s0; wave s1 }");
    run(&mut cp, &mut c, "start organ");
    run(
        &mut cp,
        &mut c,
        "organ.s0 freq=300 over 1b thenif organ.s1 gain=0.5",
    );
    render(&mut c, 1, 1500);
    let gain = c
        .voices
        .get(vid(&cp, "organ").index())
        .unwrap()
        .waves
        .base(1, 1);
    assert_eq!(gain, Some(0.5));
    settled(&mut cp, &c, &mut rx);
}

#[test]
fn a_pending_wave_can_be_removed_without_touching_the_real_count() {
    let (mut cp, mut c) = on_c();
    run(&mut cp, &mut c, "voice organ on c { wave s0 }");
    run(&mut cp, &mut c, "start organ");
    run(&mut cp, &mut c, "wait 1 by c then organ { wave late }");
    assert_eq!(wave_ids(&cp, "organ"), [0, 1]);
    // the real wave still can't go; the pending one is not what keeps it
    assert_eq!(code(&mut cp, "remove organ.s0"), Code::InUse);
    // removing the pending one gets past the last-wave check (a removal
    // can't wait, so a waiting line is refused for that, not for the count)
    assert_eq!(
        code(&mut cp, "wait 2 by c then remove organ.late"),
        Code::CannotWait
    );
    assert_eq!(wave_ids(&cp, "organ"), [0, 1]);
}

// ---- a `thenif` whose left side was dropped (REQ-154) ----

#[test]
fn thenif_without_glides_drops_when_its_left_was_dropped() {
    for (join, lead_starts) in [("thenif", false), ("then", true)] {
        let (mut cp, mut c) = chain_session();
        let mut rx = rx(&mut c);
        run(&mut cp, &mut c, "voice lead from \"kick\" on c");
        let lead = vid(&cp, "lead");
        let line = format!("kick gain=0 over 4b then start hat {join} start lead");
        run(&mut cp, &mut c, &line);
        render(&mut c, 1, 500);
        let text = say(&mut cp, &mut c, "remove hat");
        render(&mut c, 1, 5000);
        assert_eq!(
            c.voices.get(lead.index()).unwrap().state.active,
            lead_starts,
            "{join}"
        );
        // one warning for each dropped entry, naming what is gone
        let want = if lead_starts { 1 } else { 2 };
        assert_eq!(text.matches("W103").count(), want, "{text}");
        assert_eq!(text.matches("(it names hat)").count(), want, "{text}");
        assert!(pump(&mut cp, &mut rx).is_empty());
        settled(&mut cp, &c, &mut rx);
    }
}

// `setup`, then `line` (which ends in `start lead`), then `during` half a beat
// into it; whether `lead` started, and everything that was printed
fn after_line(setup: &[&str], line: &str, during: &[&str]) -> (bool, Vec<String>) {
    let (mut cp, mut c) = chain_session();
    let mut rx = rx(&mut c);
    run(&mut cp, &mut c, "voice lead from \"kick\" on c");
    for l in setup {
        run(&mut cp, &mut c, l);
        render(&mut c, 1, 2);
    }
    let lead = vid(&cp, "lead");
    let mut printed = vec![say(&mut cp, &mut c, line)];
    render(&mut c, 1, 500);
    for l in during {
        printed.push(say(&mut cp, &mut c, l));
        render(&mut c, 1, 2);
    }
    render(&mut c, 1, 20_000);
    printed.extend(pump(&mut cp, &mut rx));
    printed.extend(cp.engine_state.take_notes());
    printed.retain(|t| !t.is_empty());
    settled(&mut cp, &c, &mut rx);
    (c.voices.get(lead.index()).unwrap().state.active, printed)
}

// `left thenif start lead` behind a fade of `snare`, with `during` in the fade
fn behind_a_fade(setup: &[&str], left: &str, during: &[&str]) -> (bool, Vec<String>) {
    let line = format!("snare gain=0 over 4b then {left} thenif start lead");
    after_line(setup, &line, during)
}

#[test]
fn thenif_drops_when_one_of_its_statements_was_dropped() {
    for left in [
        "start hat and start kick",
        "kick gain=0 over 4b and start hat",
    ] {
        let (ran, printed) = behind_a_fade(&[], left, &["remove hat"]);
        assert!(!ran, "{left}: {printed:?}");
        let (ran, printed) = behind_a_fade(&[], left, &[]);
        assert!(ran && printed.is_empty(), "{left}: {printed:?}");
    }
}

#[test]
fn thenif_runs_after_a_left_side_that_removes_or_creates() {
    let drums = "group drums on c { snare2 and tom2 }";
    let voices = [
        "voice snare2 from \"kick\" on c",
        "voice tom2 from \"hat\" on c",
    ];
    let grouped = [voices[0], voices[1], drums];
    let beat = "kick { seq beat 1 3 }";
    let clocked = ["voice solo from \"kick\" on 90b"];
    let fx = "kick { filter lo }";
    let waves = "voice organ on c { wave s0; wave s1 }";
    let cases: &[(&[&str], &str)] = &[
        (&[], "remove hat"),
        (&[], "stop hat and remove hat"),
        (&grouped, "remove drums"),
        (&grouped, "start drums.snare2 and remove drums"),
        (&grouped, "ungroup drums"),
        (&grouped, "ungroup drums.snare2"),
        (&[beat], "remove kick.beat"),
        (&[beat], "stop kick.beat and remove kick"),
        (&clocked, "start solo and remove solo"),
        (&["clock q 90b"], "remove q"),
        (&[], "voice z from \"kick\" on c"),
        (&[], "voice z from \"kick\" on 90b"),
        (&voices, "group drums on c { snare2 and tom2 }"),
        (&[], beat),
        (&[], fx),
        (&[], waves),
        (&[], "clock q 90b"),
    ];
    for (setup, left) in cases {
        let (ran, printed) = behind_a_fade(setup, left, &[]);
        assert!(ran, "{left}: {printed:?}");
        assert!(!printed.iter().any(|t| t.contains("W10")), "{printed:?}");
        // and as the first part, which runs at once
        let line = format!("{left} thenif start lead");
        let (ran, printed) = after_line(setup, &line, &[]);
        assert!(ran, "{line}: {printed:?}");
        assert!(!printed.iter().any(|t| t.contains("W10")), "{printed:?}");
    }
    // effects and waves can't be removed by a line that waits
    for (setup, left) in [(fx, "remove kick.lo"), (waves, "remove organ.s1")] {
        let line = format!("{left} thenif start lead");
        let (ran, printed) = after_line(&[setup], &line, &[]);
        assert!(ran, "{line}: {printed:?}");
    }
}

#[test]
fn thenif_runs_after_removing_what_was_removed_by_hand() {
    let (ran, printed) = behind_a_fade(&[], "remove hat", &["remove hat"]);
    assert!(ran, "{printed:?}");
}

#[test]
fn thenif_runs_after_a_random_value_is_set_again() {
    let (ran, printed) = after_line(
        &[],
        "hat gain=(roll(0.1, 0.2) every note) and kick gain=0 over 4b thenif start lead",
        &["hat gain=0.5"],
    );
    assert!(ran, "{printed:?}");
}

#[test]
fn thenif_drops_when_any_kind_of_object_it_names_is_removed() {
    let voices = [
        "voice snare2 from \"kick\" on c",
        "voice tom2 from \"hat\" on c",
    ];
    let grouped = [voices[0], voices[1], "group drums on c { snare2 and tom2 }"];
    let cases: &[(&[&str], &str, &str, &str)] = &[
        (&grouped, "start drums", "remove drums", "drums"),
        (
            &["kick { filter lo }"],
            "kick.lo cutoff=500",
            "remove kick.lo",
            "lo",
        ),
        (
            &["voice organ on c { wave s0; wave s1 }"],
            "organ.s1 gain=0.5",
            "remove organ.s1",
            "s1",
        ),
        (
            &["kick { lfo wob to=pan depth=0.3 freq=2hz }"],
            "kick.wob depth=0.1",
            "remove kick.wob",
            "kick.wob",
        ),
        (
            &["kick { env duck to=gain attack=2ms }"],
            "kick.duck attack=1ms",
            "remove kick.duck",
            "kick.duck",
        ),
        (
            &["kick { seq beat 1 3 }"],
            "stop kick.beat",
            "remove kick.beat",
            "kick.beat",
        ),
        (&["clock q 90b"], "start q", "remove q", "q"),
    ];
    for (setup, left, removal, gone) in cases {
        let (ran, printed) = behind_a_fade(setup, left, &[removal]);
        assert!(!ran, "{left}: {printed:?}");
        let warned: Vec<_> = printed.iter().flat_map(|t| t.lines()).collect();
        // the statement and the `thenif`, each once
        assert_eq!(warned.len(), 2, "{left}: {warned:?}");
        for w in warned {
            assert!(w.contains("W103"), "{left}: {w}");
            assert!(w.contains(&format!("(it names {gone})")), "{left}: {w}");
        }
    }
}

#[test]
fn a_new_object_with_the_removed_id_does_not_revive_a_thenif() {
    let (ran, printed) = behind_a_fade(
        &[],
        "start hat",
        &["remove hat", "voice n from \"hat\" on c"],
    );
    assert!(!ran, "{printed:?}");
}

#[test]
fn a_dropped_middle_of_a_chain_drops_all_after_the_thenif() {
    let (mut cp, mut c) = chain_session();
    let mut rx = rx(&mut c);
    let (tom, kick) = (vid(&cp, "tom"), vid(&cp, "kick"));
    run(
        &mut cp,
        &mut c,
        "snare gain=0 over 4b then start hat thenif tom gain=0.5 then kick gain=0.5",
    );
    say(&mut cp, &mut c, "remove hat");
    render(&mut c, 1, 5000);
    assert_eq!(gain_at(&c, tom), 1.0);
    assert_eq!(gain_at(&c, kick), 1.0);
    settled(&mut cp, &c, &mut rx);
}

#[test]
fn thenif_keeps_a_waiting_removal_after_a_fade() {
    let (ran, printed) = after_line(
        &["voice v from \"kick\" on 90b", "start v"],
        "v gain=0 over 200f thenif remove v and start lead",
        &[],
    );
    assert!(ran && printed.is_empty(), "{printed:?}");
}

#[test]
fn thenif_due_before_its_object_exists_says_so_once() {
    for left in ["start z", "start z and hat gain=0 over 1b"] {
        let (mut cp, mut c) = chain_session();
        let mut rx = rx(&mut c);
        run(
            &mut cp,
            &mut c,
            "wait 9 by c then voice z from \"kick\" on c",
        );
        // the left side is a later part: it runs, and is dropped, on its own
        run(
            &mut cp,
            &mut c,
            &format!("wait 1 by c then {left} thenif snare gain=0.5"),
        );
        render(&mut c, 1, 2000);
        let mut printed = pump(&mut cp, &mut rx);
        printed.extend(cp.engine_state.take_notes());
        // one for the statement, one for the `thenif`
        assert_eq!(printed.len(), 2, "{left}: {printed:?}");
        assert!(
            printed[0].starts_with("W105 thenif: z didn't"),
            "{printed:?}"
        );
        assert!(printed[1].starts_with("W103"), "{printed:?}");
        assert_eq!(gain_of(&cp, &c, "snare"), 1.0);
    }
}

#[test]
fn thenif_runs_after_an_object_is_moved_off_its_own_clock() {
    let beat = "kick { seq beat 1 3 on 90b }";
    let cases: &[(&[&str], &str, &str)] = &[
        (&[], "voice solo from \"kick\" on 90b", "solo on c"),
        (&[], "kick on 90b", "kick on c"),
        (&[], beat, "kick { seq beat on c }"),
        (&[], "group g2 on 90b { snare and tom }", "g2 on c"),
        // a clock made before the line, which lowering names on its own
        (&["kick on 90b"], "kick { seq beat 1 3 }", "kick on c"),
        (&["kick on 90b"], "kick on 100b", "kick on c"),
    ];
    for (setup, left, moved) in cases {
        let line = format!("{left} and hat gain=0 over 4b thenif start lead");
        let (ran, printed) = after_line(setup, &line, &[moved]);
        assert!(ran, "{left}, {moved}: {printed:?}");
        assert!(!printed.iter().any(|t| t.contains("W10")), "{printed:?}");
    }
}

#[test]
fn thenif_runs_when_what_it_removed_has_its_id_taken_again() {
    let voices = [
        "voice snare2 from \"kick\" on c",
        "voice tom2 from \"hat\" on c",
    ];
    let grouped = [voices[0], voices[1], "group drums on c { snare2 and tom2 }"];
    let beat = "kick { seq beat 1 3 }";
    let waves = "voice organ on c { wave s0; wave s1 }";
    let cases: &[(&[&str], &str, &str)] = &[
        (&[], "remove hat", "voice z from \"kick\" on c"),
        (&[], "remove hat", "voice hat from \"kick\" on c"),
        (&[beat], "remove kick.beat", "kick { seq other 1 4 }"),
        (
            &[beat],
            "stop kick.beat and remove kick",
            "voice z from \"hat\" on c { seq s 1 }",
        ),
        (&["clock q 90b"], "remove q", "clock r 100b"),
        (&grouped, "remove drums", "group g3 on c { kick and hat }"),
        (
            &["kick { filter lo }"],
            "remove kick.lo",
            "hat { filter hi }",
        ),
        (
            &["kick { filter lo }"],
            "remove kick.lo",
            "kick { filter hi }",
        ),
        (&[waves], "remove organ.s1", "organ { wave s2 }"),
    ];
    for (setup, removal, create) in cases {
        let line = format!("{removal} thenif {create} and start lead");
        let (ran, printed) = after_line(setup, &line, &[]);
        assert!(ran, "{line}: {printed:?}");
    }
}

// every warning of a run, one to an entry
fn warnings(printed: &[String]) -> Vec<&str> {
    printed.iter().flat_map(|t| t.lines()).collect()
}

#[test]
fn a_waiting_removal_that_drops_a_thenif_says_so_once() {
    let voices = [
        "voice snare2 from \"kick\" on c",
        "voice tom2 from \"hat\" on c",
    ];
    let grouped = [voices[0], voices[1], "group drums on c { snare2 and tom2 }"];
    let beat = "kick { seq beat 1 3 }";
    // setup, left side, what the waiting line removes, the name in the warning
    let cases: &[(&[&str], &str, &str, &str)] = &[
        (&[], "start hat", "remove hat", "hat"),
        (
            &[],
            "kick gain=0 over 4b and start hat",
            "remove hat",
            "hat",
        ),
        (&[], "hat gain=0 over 4b", "remove hat", "hat"),
        (&grouped, "drums gain=0 over 4b", "remove drums", "drums"),
        (
            &grouped,
            "start drums.snare2",
            "remove drums",
            "drums.snare2",
        ),
        (&[beat], "stop kick.beat", "remove kick.beat", "kick.beat"),
        (&["clock q 90b"], "start q", "remove q", "q"),
    ];
    for (setup, left, removal, gone) in cases {
        // the left side is the first part, so it may follow the removal
        let line = format!("kick gain=0 over 4b and {left} thenif start lead");
        let waiting = format!("wait 1 by c then {removal}");
        // either may be typed first
        for (first, second) in [(&line, &waiting), (&waiting, &line)] {
            let (ran, printed) = after_line(setup, first, &[second]);
            assert!(!ran, "{left}: {printed:?}");
            let warned = warnings(&printed);
            let about_thenif: Vec<_> = warned.iter().filter(|w| w.contains("thenif:")).collect();
            assert_eq!(about_thenif.len(), 1, "{left}: {warned:?}");
            assert_eq!(
                about_thenif[0],
                &&format!("W105 thenif: {gone} is gone; the rest of the line was dropped"),
                "{left}: {warned:?}"
            );
        }
    }
}

#[test]
fn a_typed_removal_says_it_once_for_each_entry() {
    for left in ["hat gain=0 over 4b", "start hat"] {
        let (ran, printed) = behind_a_fade(&[], left, &["remove hat"]);
        assert!(!ran, "{left}: {printed:?}");
        let warned = warnings(&printed);
        // the statement, if it still waits, and the `thenif`
        assert!(
            !warned.is_empty() && warned.len() <= 2,
            "{left}: {warned:?}"
        );
        assert!(warned.iter().all(|w| w.contains("W103")), "{warned:?}");
    }
}

// ten voices of seven waves each: more than the 64 things `Made` holds
fn many_voices() -> String {
    (0..10)
        .map(|i| format!("voice m{i} on c {{ wave s0; wave s1; wave s2; wave s3; wave s4; wave s5; wave s6 }}"))
        .collect::<Vec<_>>()
        .join(" and ")
}

#[test]
fn an_entry_making_many_things_still_drops_lines_naming_what_it_removes() {
    let (mut cp, mut c) = chain_session();
    let mut rx = rx(&mut c);
    let hat = vid(&cp, "hat");
    run(&mut cp, &mut c, "stop hat");
    run(&mut cp, &mut c, "start hat at 16");
    let line = format!(
        "kick gain=0 over 1b thenif {} and remove hat",
        many_voices()
    );
    run(&mut cp, &mut c, &line);
    render(&mut c, 1, 2000);
    pump(&mut cp, &mut rx);
    run(&mut cp, &mut c, "voice newv from \"kick\" on c");
    assert_eq!(vid(&cp, "newv"), hat);
    render(&mut c, 1, 20_000);
    assert!(!c.voices.get(hat.index()).unwrap().state.active);
    settled(&mut cp, &c, &mut rx);
}

#[test]
fn an_entry_making_many_things_keeps_its_own_thenif() {
    let many = many_voices();
    for left in [many.clone(), format!("remove hat and {many}")] {
        // the thenif watches all of it, waves included
        let (ran, printed) = behind_a_fade(&[], &left, &[]);
        assert!(ran, "{printed:?}");
    }
}

// ---- `a thenif wait D then b` checks `a` ----

#[test]
fn thenif_wait_drops_when_its_left_was_cut_or_dropped() {
    let w105 = |printed: &[String]| {
        warnings(printed)
            .iter()
            .filter(|w| w.contains("W105"))
            .count()
    };
    for line in [
        "kick gain=0 over 4b thenif wait 1 by c then start lead",
        "kick gain=0 over 4b thenif wait 1 by c thenif start lead",
        "kick gain=0 over 4b thenif wait 1 by c then wait 1 by c then start lead",
        "snare gain=0 over 1b then kick gain=0 over 4b thenif wait 1 by c then start lead",
    ] {
        let (mut cp, mut c) = chain_session();
        let mut rx = rx(&mut c);
        run(&mut cp, &mut c, "voice lead from \"kick\" on c");
        let lead = vid(&cp, "lead");
        run(&mut cp, &mut c, line);
        render(&mut c, 1, 2000);
        run(&mut cp, &mut c, "kick gain=0.5");
        render(&mut c, 1, 10_000);
        assert!(!c.voices.get(lead.index()).unwrap().state.active, "{line}");
        let printed = pump(&mut cp, &mut rx);
        assert_eq!(w105(&printed), 1, "{line}: {printed:?}");
        assert_eq!(printed.len(), 1, "{line}: {printed:?}");
        settled(&mut cp, &c, &mut rx);
    }
    let line = "kick gain=0 over 4b then start hat thenif wait 1 by c then start lead";
    let (ran, printed) = after_line(&[], line, &["remove hat"]);
    assert!(!ran, "{printed:?}");
    assert_eq!(warnings(&printed).len(), 2, "{printed:?}");
    let (ran, printed) = after_line(&[], line, &["wait 1 by c then remove hat"]);
    assert!(!ran, "{printed:?}");
    assert_eq!(w105(&printed), 1, "{printed:?}");
}

#[test]
fn thenif_wait_runs_on_the_same_frame_when_nothing_was_cut() {
    for (line, frames) in [
        (
            "kick gain=0 over 4b thenif wait 1 by c then snare gain=0.5",
            5001,
        ),
        (
            "kick gain=0 over 4b then wait 1 by c then snare gain=0.5",
            5001,
        ),
        ("wait 1 by c thenif snare gain=0.5", 1001),
    ] {
        let (mut cp, mut c) = chain_session();
        let mut rx = rx(&mut c);
        let snare = vid(&cp, "snare");
        run(&mut cp, &mut c, line);
        let n = frames_until(&mut c, 10_000, |c| gain_at(c, snare) == 0.5);
        assert!(n.abs_diff(frames) <= 1, "{line}: {n}");
        settled(&mut cp, &c, &mut rx);
    }
}

#[test]
fn a_statement_dropped_after_a_thenif_wait_takes_only_itself() {
    let (mut cp, mut c) = chain_session();
    let mut rx = rx(&mut c);
    let (tom, snare) = (vid(&cp, "tom"), vid(&cp, "snare"));
    run(
        &mut cp,
        &mut c,
        "kick gain=0 over 4b thenif wait 1 by c then hat gain=0.5 and snare gain=0.5 then tom gain=0.5",
    );
    render(&mut c, 1, 500);
    let text = say(&mut cp, &mut c, "remove hat");
    assert_eq!(text.matches("W103").count(), 1, "{text}");
    render(&mut c, 1, 10_000);
    assert_eq!(gain_at(&c, snare), 0.5);
    assert_eq!(gain_at(&c, tom), 0.5);
    settled(&mut cp, &c, &mut rx);
}

#[test]
fn a_dropped_thenif_making_many_things_goes_from_the_engine_too() {
    for removal in ["remove hat", "wait 1 by c then remove hat"] {
        let (mut cp, mut c) = chain_session();
        let mut rx = rx(&mut c);
        run(&mut cp, &mut c, "voice lead from \"kick\" on c");
        let (lead, hat) = (vid(&cp, "lead"), vid(&cp, "hat"));
        let line = format!(
            "snare gain=0 over 4b then start hat thenif start lead and {}",
            many_voices()
        );
        run(&mut cp, &mut c, &line);
        render(&mut c, 1, 500);
        let mut printed = vec![say(&mut cp, &mut c, removal)];
        render(&mut c, 1, 1500);
        printed.extend(pump(&mut cp, &mut rx));
        // enough new voices to take `hat`'s ID among them
        for i in 0..12 {
            run(&mut cp, &mut c, &format!("voice n{i} from \"kick\" on c"));
        }
        assert!(
            (0..12).any(|i| vid(&cp, &format!("n{i}")) == hat),
            "{removal}"
        );
        render(&mut c, 1, 10_000);
        printed.extend(pump(&mut cp, &mut rx));
        assert!(
            !c.voices.get(lead.index()).unwrap().state.active,
            "{removal}"
        );
        assert!(
            !c.voices.get(hat.index()).unwrap().state.active,
            "{removal}"
        );
        assert!(
            !printed.iter().any(|t| t.contains("a glide was cut short")),
            "{removal}: {printed:?}"
        );
        settled(&mut cp, &c, &mut rx);
    }
}

#[test]
fn thenif_does_not_watch_a_clock_its_left_side_only_reads() {
    let on_d = ["clock d 500f", "start d", "kick on d"];
    for left in ["kick { seq beat 1 3 }", "kick { lfo w to=pan depth=0.3 }"] {
        let line = format!("{left} and tom gain=0 over 4b thenif start lead");
        let (ran, printed) = after_line(&on_d, &line, &["kick on c", "remove d"]);
        assert!(ran, "{line}: {printed:?}");
    }
    // a clock the left side makes or acts on is watched
    for left in ["clock q 90b", "start d"] {
        let line = format!("{left} and tom gain=0 over 4b thenif start lead");
        let removal = if left == "start d" { "d" } else { "q" };
        let (ran, printed) = after_line(&["clock d 500f"], &line, &[&format!("remove {removal}")]);
        assert!(!ran, "{line}: {printed:?}");
    }
    // a clock a voice is on goes only with the voice, which drops the line
    let (ran, printed) = after_line(
        &["clock d 500f", "start d"],
        "voice z from \"kick\" on d and tom gain=0 over 4b thenif start lead",
        &["remove z d"],
    );
    assert!(!ran, "{printed:?}");
    // and while the voice is still to be made, nothing can take the clock
    let (mut cp, mut c) = chain_session();
    for l in [
        "clock d 500f",
        "start d",
        "voice lead from \"kick\" on c",
        "tom gain=0 over 4b then voice z from \"kick\" on d thenif start lead",
    ] {
        run(&mut cp, &mut c, l);
    }
    assert_eq!(code(&mut cp, "remove d"), Code::InUse);
}

#[test]
fn a_glide_on_what_goes_with_a_removal_names_the_object() {
    let group = [
        "voice snare2 from \"kick\" on c",
        "voice tom2 from \"hat\" on c",
        "group g on c { snare2 and tom2 }",
        "start g",
    ];
    let lfo = ["kick { lfo wob to=pan depth=0.3 freq=2hz }"];
    let cases: &[(&[&str], &str, &str, &str)] = &[
        (&group, "g.snare2 gain=0 over 4b", "remove g", "g.snare2"),
        (&group, "g gain=0 over 4b", "remove g", "g"),
        (
            &group,
            "g.snare2 gain=0 over 4b",
            "remove g.snare2",
            "g.snare2",
        ),
        (
            &lfo,
            "kick.wob depth=0.1 over 4b",
            "remove kick",
            "kick.wob",
        ),
    ];
    for (setup, left, removal, gone) in cases {
        let line = format!("{left} thenif start lead");
        let waiting = format!("wait 1 by c then {removal}");
        let (ran, printed) = after_line(setup, &line, &[&waiting]);
        assert!(!ran, "{left}: {printed:?}");
        let want = format!("W105 thenif: {gone} is gone; the rest of the line was dropped");
        assert!(warnings(&printed).contains(&want.as_str()), "{printed:?}");
    }
}

// the sweep that drops the maker of `z` has already passed, leniently, a line
// naming `z` in an earlier slot: it must not wait for another sweep
#[test]
fn a_line_on_what_a_dropped_line_would_have_made_goes_in_the_same_sweep() {
    let (mut cp, mut c) = chain_session();
    let mut rx = rx(&mut c);
    for line in [
        "wait 1 by c then tom gain=0.5",
        "wait 9 by c then group z on c { snare }",
    ] {
        run(&mut cp, &mut c, line);
    }
    render(&mut c, 1, 1500);
    pump(&mut cp, &mut rx);
    let z = gid(&cp, "z");
    run(&mut cp, &mut c, "start z after 30 by c");
    run(&mut cp, &mut c, "remove snare");
    pump(&mut cp, &mut rx);
    assert_eq!(c.schedule.waiting(), 0);
    run(&mut cp, &mut c, "group y on c { tom }");
    assert_eq!(gid(&cp, "y"), z);
    render(&mut c, 1, 40_000);
    assert!(!c.groups.get(z.index()).unwrap().state.active);
}

#[test]
fn a_line_that_reuses_a_freed_id_warns_of_nothing() {
    for left in [
        "remove hat and voice z from \"kick\" on c and kick gain=0 over 4b",
        "remove hat and voice hat from \"kick\" on c",
    ] {
        let line = format!("{left} thenif start lead");
        let (ran, printed) = after_line(&[], &line, &[]);
        assert!(ran && printed.is_empty(), "{line}: {printed:?}");
    }
}

#[test]
fn a_right_side_creation_keeps_its_id_after_a_reused_one() {
    let (mut cp, mut c) = chain_session();
    let mut rx = rx(&mut c);
    run(&mut cp, &mut c, "voice lead from \"kick\" on c");
    let line = "remove hat and voice z from \"kick\" on c and kick gain=0 over 4b \
                thenif voice y from \"kick\" on c and start lead";
    run(&mut cp, &mut c, line);
    render(&mut c, 1, 500);
    pump(&mut cp, &mut rx);
    run(&mut cp, &mut c, "voice n from \"kick\" on c");
    render(&mut c, 1, 20_000);
    pump(&mut cp, &mut rx);
    assert_ne!(vid(&cp, "n"), vid(&cp, "y"));
    assert_agree(&cp, &c, line);
    settled(&mut cp, &c, &mut rx);
}

#[test]
fn thenif_runs_after_a_left_side_that_removes_what_it_made() {
    let line = "voice z from \"kick\" on c and remove z \
                thenif voice y from \"kick\" on c and start lead";
    let (ran, printed) = after_line(&[], line, &[]);
    assert!(ran, "{printed:?}");
    assert!(!printed.iter().any(|t| t.contains("W105")), "{printed:?}");
}

#[test]
fn thenif_watches_a_clock_its_left_side_moves_something_onto() {
    let group = ["voice snare2 from \"kick\" on c", "group g on c { snare2 }"];
    let beat = ["kick { seq beat 1 3 }"];
    let cases: &[(&[&str], &str, &str)] = &[
        (&[], "hat on d", "hat on c"),
        (&beat, "kick.beat on d", "kick.beat on c"),
        (&group, "g on d", "g on c"),
    ];
    for (setup, left, back) in cases {
        let setup = [&["clock d 500f", "start d"], *setup].concat();
        for tail in ["thenif start lead", "thenif wait 1 by c then start lead"] {
            let line = format!("snare gain=0 over 4b then {left} {tail}");
            let (ran, printed) = after_line(&setup, &line, &[back, "remove d"]);
            assert!(!ran, "{line}, remove d: {printed:?}");
            // a removal that waits sees what the waiting line will leave
            let (mut cp, mut c) = chain_session();
            run(&mut cp, &mut c, "voice lead from \"kick\" on c");
            for l in &setup {
                run(&mut cp, &mut c, l);
                render(&mut c, 1, 2);
            }
            say(&mut cp, &mut c, &line);
            render(&mut c, 1, 500);
            say(&mut cp, &mut c, back);
            let (mut tx, _rx) = cmd_queue(16);
            let refused = cp.submit("wait 1 by c then remove d", &mut tx);
            let said = refused.expect_err(&line).to_string();
            assert!(said.contains("E407"), "{line}: {said}");
            let both = format!("{back} and remove d");
            let (ran, printed) = after_line(&setup, &line, &[&both]);
            assert!(!ran, "{line}, {both}: {printed:?}");
        }
    }
    // the cost: a first part has moved already, and the line still names `d`
    let (ran, printed) = after_line(
        &["clock d 500f", "start d"],
        "hat on d and tom gain=0 over 4b thenif start lead",
        &["hat on c", "remove d"],
    );
    assert!(!ran, "{printed:?}");
}

#[test]
fn an_entry_the_mirror_already_reported_says_nothing_more() {
    let cases: &[&[&str]] = &[
        &[
            "kick gain=0 over 2b thenif voice z from \"kick\" on c",
            "wait 6 by c then start z thenif start lead",
            "kick gain=0.5",
        ],
        &[
            "wait 9 by c then group z on c { snare }",
            "wait 10 by c then start z thenif start lead",
            "wait 1 by c then remove snare",
        ],
        &[
            "snare gain=0 over 4b then group z on c { tom and hat } \
             then start z thenif start lead",
            "wait 1 by c then remove hat",
        ],
    ];
    for lines in cases {
        let (mut cp, mut c) = chain_session();
        let mut rx = rx(&mut c);
        run(&mut cp, &mut c, "voice lead from \"kick\" on c");
        let mut printed = Vec::new();
        for line in *lines {
            printed.push(say(&mut cp, &mut c, line));
            render(&mut c, 1, 2);
        }
        for _ in 0..30 {
            render(&mut c, 1, 1000);
            printed.extend(pump(&mut cp, &mut rx));
            printed.extend(cp.engine_state.take_notes());
        }
        printed.retain(|t| !t.is_empty());
        let all = printed.join("\n");
        assert!(!all.contains("a glide was cut short"), "{all}");
        assert!(all.contains("W103"), "{lines:?}: {all}");
        // and nothing empty either: the callers skip the event's text
        assert!(
            !warnings(&printed).iter().any(|w| w.trim().is_empty()),
            "{printed:?}"
        );
        settled(&mut cp, &c, &mut rx);
    }
}

// ---- a voice that leaves a group: the group isn't watched ----

#[test]
fn thenif_does_not_watch_the_group_a_voice_leaves() {
    let fade = "kick gain=0 over 4b then group g1 on c { snare and tom }";
    let waits = "wait 2 by c then group g1 on c { snare and tom }";
    let g1 = "group g1 on c { snare and tom }";
    let behind = |left: &str| format!("{left} and hat gain=0 over 4b thenif start lead");
    let cases: &[(&str, String, &[&str])] = &[
        (
            fade,
            "group g2 on c { snare and hat } thenif start lead".into(),
            &[],
        ),
        (
            waits,
            "group g2 on c { snare } thenif start lead".into(),
            &[],
        ),
        (g1, behind("group g2 on c { snare }"), &["remove g1"]),
        (g1, behind("group g2 on c { g1.snare }"), &["remove g1"]),
        (g1, behind("ungroup g1.snare"), &["remove g1"]),
    ];
    for (setup, line, during) in cases {
        let (ran, printed) = after_line(&[setup], line, during);
        let all = printed.join("\n");
        assert!(ran, "{line}: {all}");
        assert!(
            !all.contains("W105") && !all.contains("W103"),
            "{line}: {all}"
        );
    }
}

#[test]
fn thenif_still_watches_a_group_its_left_side_names() {
    let g1 = "group g1 on c { snare and tom }";
    for (left, removal) in [
        ("g1 gain=0.5", "remove g1"),
        ("group g2 on c { snare }", "remove g2"),
        ("ungroup g1.snare and g1 gain=0.5", "remove g1"),
        ("group g2 on c { snare } and g1 gain=0.5", "remove g1"),
    ] {
        let line = format!("{left} and hat gain=0 over 4b thenif start lead");
        let (ran, printed) = after_line(&[g1], &line, &[removal]);
        assert!(!ran, "{line}, {removal}: {printed:?}");
    }
}

#[test]
fn thenif_watches_the_group_of_a_leave_that_waits() {
    let g1 = "group g1 on c { snare and tom }";
    let g2 = "group g2 on c { hat }";
    let fade = "kick gain=0 over 4b then";
    let cases = [
        (
            format!("{fade} ungroup g1.snare thenif start lead"),
            "remove g1",
        ),
        (
            format!("{fade} ungroup g1.snare thenif wait 1 by c then start lead"),
            "remove g1",
        ),
        (
            "wait 4 by c then ungroup g1.snare thenif start lead".into(),
            "remove g1",
        ),
        (
            format!("{fade} ungroup g1.snare thenif start lead"),
            "wait 1 by c then remove g1",
        ),
    ];
    for (line, removal) in &cases {
        let (ran, printed) = after_line(&[g1, g2], line, &[removal]);
        assert!(!ran, "{line}, {removal}: {printed:?}");
    }
}

#[test]
fn a_waiting_line_that_begins_with_a_leave_drops_when_the_group_goes() {
    for (during, runs) in [(&["remove g1"][..], false), (&[], true)] {
        let (ran, printed) = after_line(
            &["group g1 on c { snare and tom }"],
            "ungroup g1.snare thenif start lead at 6 by c",
            during,
        );
        assert_eq!(ran, runs, "{during:?}: {printed:?}");
    }
}

// ---- what a line's first part frees is settled before the rest (REQ-155) ----

const GHOST_Z: &str = "voice z from \"kick\" on c";
const GHOST_Y: &str = "voice y from \"kick\" on c";
const GHOST_DRUMS: &str = "group drums on c { snare and tom }";
const GHOST_ORGAN: &str = "voice organ on c { wave s0; wave s1 }";

// the mirror and the engine list the same objects
fn ghost_agree(cp: &CmdProcessor, c: &Conductor, at: &str) {
    let s = &cp.engine_state;
    // (what a waiting line will make is in the mirror only)
    let there = |id: AnyId| !s.is_pending(id);
    let mine = s.voices.keys().filter(|v| there(AnyId::Voice(**v)));
    let mine: Vec<usize> = mine.map(|v| v.index()).collect();
    let its: Vec<usize> = c.voices.iter().map(|(i, _)| i).collect();
    assert_eq!(mine, its, "voices: {at}");
    let mine = s.groups.keys().filter(|g| there(AnyId::Group(**g)));
    let mine: Vec<usize> = mine.map(|g| g.index()).collect();
    let its: Vec<usize> = c.groups.iter().map(|(i, _)| i).collect();
    assert_eq!(mine, its, "groups: {at}");
    let mine = s.tempos.keys().filter(|t| there(AnyId::Tempo(**t)));
    let mine: Vec<usize> = mine.map(|t| t.index()).collect();
    let its: Vec<usize> = c.tempos.iter().map(|(i, _)| i).collect();
    assert_eq!(mine, its, "clocks: {at}");
    let procs = s.procs.keys().chain(s.rnds.keys());
    let procs = procs.filter(|p| there(AnyId::Proc(**p)));
    let mut mine: Vec<usize> = procs.map(|p| p.index()).collect();
    mine.sort_unstable();
    let its: Vec<usize> = c.procs.iter().map(|(i, _)| i).collect();
    assert_eq!(mine, its, "seqs, lfos, envs: {at}");
    for (id, voice) in s.voices.iter().filter(|v| there(AnyId::Voice(*v.0))) {
        let engine = c.voices.get(id.index()).unwrap();
        for w in &voice.waves {
            assert!(engine.waves.has(w.id), "wave {}: {at}", w.id);
        }
        assert_eq!(engine.fx.len(), voice.fx.len(), "effects: {at}");
        for f in &voice.fx {
            assert!(engine.fx.has(f.id), "effect {}: {at}", f.name);
        }
    }
}

struct Ghost {
    cp: CmdProcessor,
    c: Conductor,
    rx: EngineRx,
    printed: Vec<String>,
    lead: VoiceId,
}

impl Ghost {
    // `chain_session` with `lead`, and `setup`
    fn new(setup: &[&str]) -> Ghost {
        let (mut cp, mut c) = chain_session();
        let rx = rx(&mut c);
        run(&mut cp, &mut c, "voice lead from \"kick\" on c");
        for l in setup {
            run(&mut cp, &mut c, l);
            render(&mut c, 1, 2);
        }
        let lead = vid(&cp, "lead");
        Ghost {
            cp,
            c,
            rx,
            printed: Vec::new(),
            lead,
        }
    }

    fn say(&mut self, line: &str) {
        let text = say(&mut self.cp, &mut self.c, line);
        self.printed.push(text);
    }

    // renders until nothing waits; every warning since the setup
    fn finish(&mut self) -> Vec<String> {
        render(&mut self.c, 1, 20_000);
        self.printed.extend(pump(&mut self.cp, &mut self.rx));
        self.printed.extend(self.cp.engine_state.take_notes());
        settled(&mut self.cp, &self.c, &mut self.rx);
        warnings(&self.printed)
            .into_iter()
            .filter(|l| !l.is_empty())
            .map(String::from)
            .collect()
    }

    fn lead_runs(&self) -> bool {
        self.c.voices.get(self.lead.index()).unwrap().state.active
    }
}

// with or without the position a typed line's warnings start with
fn is_w103(warning: &str) -> bool {
    warning.trim_start_matches("1:1: ").starts_with("W103 ")
}

#[test]
fn ghost_a_later_part_makes_an_object_under_a_freed_id() {
    // setup, removal, what a later part makes, a line that uses it, its removal
    #[rustfmt::skip]
    let cases: &[(&[&str], &str, &str, &str, &str)] = &[
        (&[], "remove hat", GHOST_Z, "start z", "remove z"),
        (&[], "remove hat", "voice hat from \"kick\" on c", "start hat", "remove hat"),
        (&["clock s 100b"], "remove hat", "voice z from \"kick\" on s", "z gain=0.5", "remove z"),
        (&["kick { seq beat 1 3 }"], "remove kick.beat", "kick { seq b2 1 2 }", "stop kick.b2", "remove kick.b2"),
        (&["kick { lfo wob to=pan depth=0.3 freq=2hz }"], "remove kick.wob", "kick { lfo v to=pan depth=0.2 }", "kick.v depth=0.1", "remove kick.v"),
        (&["kick { env duck to=gain attack=2ms }"], "remove kick.duck", "kick { env d2 to=gain attack=3ms }", "kick.d2 attack=1ms", "remove kick.d2"),
        (&["clock q 90b"], "remove q", "clock r 100b", "start r", "remove r"),
        (&[GHOST_DRUMS], "remove drums", "group g3 on c { kick and hat }", "start g3", "remove g3"),
        (&["kick { filter lo }"], "remove kick.lo", "kick { filter hi }", "kick.hi cutoff=500", "remove kick.hi"),
        (&[GHOST_ORGAN], "remove organ.s1", "organ { wave s2 }", "organ.s2 gain=0.5", "remove organ.s2"),
    ];
    for (setup, removal, make, used, gone) in cases {
        for join in ["then", "thenif", "then wait 1 by c then"] {
            let line = format!("{removal} {join} {make} and start lead");
            let mut g = Ghost::new(setup);
            g.say(&line);
            let warned = g.finish();
            assert!(warned.is_empty(), "{line}: {warned:?}");
            assert!(g.lead_runs(), "{line}");
            ghost_agree(&g.cp, &g.c, &line);
            // `say` panics if the new object is unknown
            g.say(used);
            g.say(gone);
            let warned = g.finish();
            assert!(warned.is_empty(), "{line}; {used}; {gone}: {warned:?}");
            ghost_agree(&g.cp, &g.c, &line);
        }
    }
}

#[test]
fn ghost_an_older_line_naming_the_removed_object_is_dropped_once() {
    // setup, an older waiting statement, the removal, what takes the ID, and
    // the name the W103 gives
    #[rustfmt::skip]
    let cases: &[(&[&str], &str, &str, &str, &str)] = &[
        (&[], "start hat", "remove hat", GHOST_Z, "hat"),
        (&[], "hat gain=0.25", "remove hat", "voice hat from \"kick\" on c", "hat"),
        (&[], "group g9 on c { hat and tom }", "remove hat", GHOST_Z, "hat"),
        (&["kick { seq beat 1 3 }"], "stop kick.beat", "remove kick.beat", "kick { seq b2 1 2 }", "kick.beat"),
        (&["kick { lfo wob to=pan depth=0.3 }"], "kick.wob depth=0.1", "remove kick.wob", "kick { lfo v to=pan depth=0.2 }", "kick.wob"),
        (&["clock q 90b"], "start q", "remove q", "clock r 100b", "q"),
        (&[GHOST_DRUMS], "start drums", "remove drums", "group g3 on c { kick and hat }", "drums"),
        (&["kick { filter lo }"], "kick.lo cutoff=500", "remove kick.lo", "kick { filter hi }", "lo"),
        (&[GHOST_ORGAN], "organ.s1 gain=0.25", "remove organ.s1", "organ { wave s2 }", "s1"),
    ];
    for (setup, older, removal, make, named) in cases {
        let line = format!("{removal} then {make} and start lead");
        let mut g = Ghost::new(setup);
        g.say(&format!("snare gain=0 over 4b then {older}"));
        render(&mut g.c, 1, 500);
        g.say(&line);
        render(&mut g.c, 1, 2);
        // the new effect's or wave's value as made: the old line must not set it
        let set = |g: &Ghost| {
            let v = g.c.voices.get(vid(&g.cp, "kick").index());
            let fx = v.and_then(|v| v.fx.base(0, 0));
            let organ = g.cp.engine_state.voice_id("organ").ok();
            let wave = organ.and_then(|o| g.c.voices.get(o.index())?.waves.base(1, 1));
            (fx, wave)
        };
        let before = if *named == "drums" {
            (None, None)
        } else {
            set(&g)
        };
        let warned = g.finish();
        assert_eq!(warned.len(), 1, "{older}; {line}: {warned:?}");
        assert!(is_w103(&warned[0]), "{older}: {warned:?}");
        assert!(
            warned[0].contains(&format!("(it names {named})")),
            "{older}: {warned:?}"
        );
        assert!(g.lead_runs(), "{line}");
        ghost_agree(&g.cp, &g.c, older);
        if *named != "drums" {
            assert_eq!(set(&g), before, "{older}; {line}");
        }
        assert!(g.cp.engine_state.group_id("g9").is_err(), "{older}");
        if older.ends_with("hat") || older.starts_with("hat") {
            let new = if make.contains("voice hat") {
                "hat"
            } else {
                "z"
            };
            let v = g.c.voices.get(vid(&g.cp, new).index()).unwrap();
            assert!(!v.state.active, "{older}; {line}");
            assert_eq!(v.state.get_param(VoiceParam::Gain), 1.0, "{older}; {line}");
        }
    }
}

#[test]
fn ghost_a_thenif_watches_what_its_left_made_under_a_freed_id() {
    // setup, left side (up to the fade), a removal typed during the fade
    #[rustfmt::skip]
    let cases: &[(&[&str], &str, &str)] = &[
        (&[], "remove hat and voice z from \"kick\" on c", "remove z"),
        (&[], "remove hat and voice hat from \"kick\" on c", "remove hat"),
        (&["kick { seq beat 1 3 }"], "remove kick.beat and kick { seq b2 1 2 }", "remove kick.b2"),
        (&["kick { lfo wob to=pan depth=0.3 }"], "remove kick.wob and kick { lfo v to=pan depth=0.2 }", "remove kick.v"),
        (&["kick { env duck to=gain attack=2ms }"], "remove kick.duck and kick { env d2 to=gain attack=3ms }", "remove kick.d2"),
        (&["clock q 90b"], "remove q and clock r 100b", "remove r"),
        (&[GHOST_DRUMS], "remove drums and group g3 on c { hat }", "remove g3"),
        (&["kick { filter lo }"], "remove kick.lo and kick { filter hi }", "remove kick.hi"),
        (&[GHOST_ORGAN], "remove organ.s1 and organ { wave s2 }", "remove organ.s2"),
        (&["hat gain=(roll(0.1, 0.2) every note)"], "hat gain=0.5 and kick { lfo w to=pan depth=0.3 }", "remove kick.w"),
    ];
    for (setup, left, removal) in cases {
        let line = format!("{left} and kick gain=0 over 4b thenif start lead");
        for cut in [false, true] {
            let mut g = Ghost::new(setup);
            g.say(&line);
            render(&mut g.c, 1, 500);
            if cut {
                g.say(removal);
            }
            let warned = g.finish();
            assert_eq!(g.lead_runs(), !cut, "{line}, cut={cut}: {warned:?}");
            assert_eq!(warned.len(), usize::from(cut), "{line}: {warned:?}");
            if cut {
                assert!(is_w103(&warned[0]), "{line}: {warned:?}");
            }
            ghost_agree(&g.cp, &g.c, &line);
        }
    }
}

#[test]
fn ghost_a_thenif_does_not_watch_what_its_left_removed() {
    let beat: &[&str] = &["kick { seq beat 1 3 }"];
    let fade = "and kick gain=0 over 4b thenif";
    #[rustfmt::skip]
    let cases: Vec<(&[&str], String)> = vec![
        (&[], format!("remove hat thenif {GHOST_Z} and start lead")),
        (&[], format!("remove hat {fade} {GHOST_Z} and start lead")),
        (&[], format!("{GHOST_Z} and remove z thenif {GHOST_Y} and start lead")),
        (&[], format!("{GHOST_Z} and remove z {fade} {GHOST_Y} and start lead")),
        (beat, format!("remove kick.beat {fade} kick {{ seq b2 1 2 }} and start lead")),
        (&[GHOST_DRUMS], format!("remove drums {fade} group g3 on c {{ hat }} and start lead")),
    ];
    for (setup, line) in &cases {
        // and something typed during the fade gets and loses a free ID
        for typed in [false, true] {
            let mut g = Ghost::new(setup);
            g.say(line);
            render(&mut g.c, 1, 2);
            if typed {
                g.say("voice n from \"hat\" on c");
                g.say("remove n");
            }
            let warned = g.finish();
            assert!(warned.is_empty(), "{line}: {warned:?}");
            assert!(g.lead_runs(), "{line}");
            ghost_agree(&g.cp, &g.c, line);
        }
    }
}

#[test]
fn ghost_a_later_part_removes_what_the_first_made() {
    // setup, the line, and whether `name` is a voice, group or clock
    #[rustfmt::skip]
    let cases: &[(&[&str], &str)] = &[
        (&[], "remove hat and voice z from \"kick\" on c then remove z"),
        (&[], "remove hat and voice z from \"kick\" on c thenif remove z"),
        (&[], "remove hat and voice z from \"kick\" on c then wait 1 by c then remove z"),
        (&[], "remove hat and voice hat from \"kick\" on c then remove hat"),
        (&["kick { seq beat 1 3 }"], "remove kick.beat and kick { seq b2 1 2 } then remove kick.b2"),
        (&["clock q 90b"], "remove q and clock r 100b then remove r"),
        (&[GHOST_DRUMS], "remove drums and group g3 on c { hat } then remove g3"),
    ];
    for (setup, line) in cases {
        let line = format!("{line} and start lead");
        let mut g = Ghost::new(setup);
        g.say(&line);
        let warned = g.finish();
        assert!(warned.is_empty(), "{line}: {warned:?}");
        assert!(g.lead_runs(), "{line}");
        ghost_agree(&g.cp, &g.c, &line);
        let s = &g.cp.engine_state;
        assert!(s.voice_id("z").is_err(), "{line}");
        assert!(s.group_id("g3").is_err(), "{line}");
        assert!(s.context_id("r").is_err(), "{line}");
        if line.contains("voice hat") {
            assert!(s.voice_id("hat").is_err(), "{line}");
        }
    }
}

#[test]
fn ghost_voices_typed_afterwards_get_ids_of_their_own() {
    let fade = "and kick gain=0 over 4b thenif";
    for line in [
        format!("remove hat and {GHOST_Z} {fade} {GHOST_Y} and start lead"),
        format!("remove hat {fade} {GHOST_Y} and start lead"),
        format!("remove hat thenif kick gain=0 over 4b thenif {GHOST_Y} and start lead"),
        format!("{GHOST_Z} and remove z {fade} {GHOST_Y} and start lead"),
        format!("remove hat {fade} {GHOST_Z} then {GHOST_Y} and start lead"),
    ] {
        let mut g = Ghost::new(&[]);
        g.say(&line);
        render(&mut g.c, 1, 500);
        let names = ["n", "m", "o"];
        for name in names {
            g.say(&format!("voice {name} from \"hat\" on c"));
        }
        let warned = g.finish();
        assert!(warned.is_empty(), "{line}: {warned:?}");
        assert!(g.lead_runs(), "{line}");
        ghost_agree(&g.cp, &g.c, &line);
        let s = &g.cp.engine_state;
        let mut ids: Vec<_> = ["kick", "snare", "tom", "lead", "y", "n", "m", "o"]
            .iter()
            .map(|n| vid(&g.cp, n))
            .collect();
        // left by the lines that don't remove them
        ids.extend(["z", "hat"].iter().filter_map(|n| s.voice_id(n).ok()));
        let count = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), count, "{line}");
        assert_eq!(s.voices.len(), count, "{line}");
    }
}

#[test]
fn ghost_a_later_part_cannot_name_what_a_dropped_line_would_have_made() {
    let mut g = Ghost::new(&[]);
    g.say("wait 9 by c then group g9 on c { hat and tom }");
    // the same refusal as for the removed object itself
    let today = code(&mut g.cp, "remove hat then start hat");
    assert_eq!(code(&mut g.cp, "remove hat then start g9"), today);
}

#[test]
fn ghost_a_refused_line_leaves_older_lines_waiting() {
    for refused in ["remove hat then start hat", "remove hat then start nothing"] {
        let mut g = Ghost::new(&[]);
        g.say("wait 9 by c then start hat");
        code(&mut g.cp, refused);
        assert_eq!(g.c.schedule.waiting(), 1, "{refused}");
        assert_eq!(g.cp.engine_state.waiting.len(), 1, "{refused}");
        let hat = vid(&g.cp, "hat");
        g.say("stop hat");
        let warned = g.finish();
        assert!(warned.is_empty(), "{refused}: {warned:?}");
        assert!(g.c.voices.get(hat.index()).unwrap().state.active);
        ghost_agree(&g.cp, &g.c, refused);
    }
}

#[test]
fn ghost_lines_without_an_immediate_removal_are_unchanged() {
    #[rustfmt::skip]
    let lines = [
        format!("snare gain=0 over 1b then {GHOST_Z} and start lead"),
        format!("snare gain=0 over 1b thenif {GHOST_Z} and start lead"),
        format!("wait 1 by c then {GHOST_Z} and start lead"),
        format!("{GHOST_Z} and snare gain=0 over 1b thenif start z and start lead"),
        // removals that wait
        "snare gain=0 over 1b then remove hat then voice hat from \"kick\" on c and start lead".into(),
        "snare gain=0 over 1b thenif remove snare and start lead".into(),
        format!("wait 1 by c then remove hat then {GHOST_Z} and start lead"),
        // a removal with nothing made after it
        "remove hat then start tom and start lead".into(),
        "remove hat thenif start lead".into(),
    ];
    for line in &lines {
        let mut g = Ghost::new(&[]);
        g.say(line);
        let warned = g.finish();
        assert!(warned.is_empty(), "{line}: {warned:?}");
        assert!(g.lead_runs(), "{line}");
        ghost_agree(&g.cp, &g.c, line);
    }
}

// ---- a maker dropped when it comes due takes its waiters (REQ-156) ----

// runs every row of a table, then fails once with all that failed
fn sweep_rows<T: std::fmt::Debug>(rows: &[T], mut row: impl FnMut(&T)) {
    let failed: Vec<String> = rows
        .iter()
        .filter_map(|r| {
            let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| row(r)));
            let e = ran.err()?;
            let why = e.downcast_ref::<String>().map(String::as_str);
            Some(format!("{r:?}: {}", why.unwrap_or("panicked")))
        })
        .collect();
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

impl Ghost {
    // renders, and lets the mirror hear of it, as the REPL does
    fn sweep_heard(&mut self, frames: usize) {
        render(&mut self.c, 1, frames);
        self.printed.extend(pump(&mut self.cp, &mut self.rx));
        self.printed.extend(self.cp.engine_state.take_notes());
    }

    fn sweep_warnings(&self) -> Vec<String> {
        warnings(&self.printed)
            .into_iter()
            .filter(|l| !l.is_empty())
            .map(String::from)
            .collect()
    }

    // the engine and the mirror both hold `n` waiting entries
    fn sweep_waiting(&self, n: usize) {
        let engine = self.c.schedule.waiting();
        let mirror = self.cp.engine_state.waiting.len();
        assert_eq!(
            (engine, mirror),
            (n, n),
            "waiting (engine, mirror); {:?}",
            self.sweep_warnings()
        );
    }

    // the two the cut `thenif` prints today, then one for each waiter
    fn sweep_said(&self, waiters: usize) {
        let said = self.sweep_warnings();
        assert_eq!(said.len(), 2 + waiters, "{said:?}");
        assert!(said[0].starts_with("W105 "), "{said:?}");
        assert!(said[1].contains("W103 "), "{said:?}");
        assert!(said[1].contains("did not run"), "{said:?}");
        for w in &said[2..] {
            assert!(w.contains("W103 "), "{said:?}");
        }
    }

    // `maker` behind a `thenif` that is cut short, `waiter` on what it
    // makes; returns once the drop is heard of
    fn sweep_cut(&mut self, maker: &str, waiters: &[&str]) {
        self.say(&format!("snare gain=0 over 2b thenif {maker}"));
        for w in waiters {
            self.say(&format!("wait 9 by c then {w}"));
        }
        render(&mut self.c, 1, 500);
        self.say("snare gain=0.5");
        self.sweep_heard(2500);
    }

    // what a stray line could change
    fn sweep_state(&self) -> Vec<String> {
        let mut state: Vec<String> = self
            .c
            .voices
            .iter()
            .map(|(i, v)| {
                format!(
                    "{i}: {} {} fx {:?} wave {:?}",
                    v.state.active,
                    v.state.get_param(VoiceParam::Gain),
                    v.fx.base(0, 0),
                    v.waves.base(2, 1)
                )
            })
            .collect();
        state.extend(self.c.groups.iter().map(|(i, _)| format!("group {i}")));
        state
    }
}

// setup, a maker, and a line about what it makes
type SweepKind = (&'static [&'static str], &'static str, &'static str);

#[test]
fn sweep_a_cut_thenif_takes_the_lines_on_every_kind_it_would_have_made() {
    #[rustfmt::skip]
    let kinds: &[SweepKind] = &[
        (&[], GHOST_Z, "start z"),
        (&[], "kick { seq s9 1 2 }", "stop kick.s9"),
        (&[], "kick { lfo w to=pan depth=0.3 }", "kick.w depth=0.1"),
        (&[], "kick { env e to=gain attack=2ms }", "kick.e attack=1ms"),
        (&[], "clock q 100b", "start q"),
        (&[], "group g9 on c { lead }", "start g9"),
        (&[], "kick { filter lo }", "kick.lo cutoff=500"),
        (&[GHOST_ORGAN], "organ { wave late }", "organ.late gain=0.25"),
    ];
    sweep_rows(kinds, |(setup, maker, waiter)| {
        let mut g = Ghost::new(setup);
        g.sweep_cut(maker, &[waiter]);
        g.sweep_waiting(0);
        g.sweep_said(1);
        ghost_agree(&g.cp, &g.c, maker);
        // nothing again when the line would have been due
        g.finish();
        g.sweep_said(1);
    });
}

#[test]
fn sweep_what_gets_the_freed_id_is_left_alone() {
    // setup, maker, waiter, and what is typed after the drop
    #[rustfmt::skip]
    let cases: &[(&[&str], &str, &str, &str)] = &[
        (&[], GHOST_Z, "start z", "voice n from \"kick\" on c"),
        (&[], GHOST_Z, "z gain=0.25", "voice n from \"kick\" on c"),
        (&[], "group g9 on c { lead }", "start g9", "group h on c { lead }"),
        (&[], "kick { filter lo }", "kick.lo cutoff=500", "kick { filter hi }"),
        (&[GHOST_ORGAN], "organ { wave late }", "organ.late gain=0.25", "organ { wave other }"),
    ];
    sweep_rows(cases, |(setup, maker, waiter, new)| {
        let mut g = Ghost::new(setup);
        g.say(&format!("kick gain=0 over 2b thenif {maker}"));
        g.say(&format!("wait 9 by c then {waiter}"));
        let z = g.cp.engine_state.voice_id("z").ok();
        render(&mut g.c, 1, 500);
        g.say("kick gain=0.5");
        g.sweep_heard(2500);
        g.say(new);
        render(&mut g.c, 1, 2);
        if let Some(z) = z {
            assert_eq!(vid(&g.cp, "n"), z, "n takes z's ID");
        }
        let before = g.sweep_state();
        g.finish();
        assert_eq!(g.sweep_state(), before);
        g.sweep_said(1);
        ghost_agree(&g.cp, &g.c, new);
    });
}

#[test]
fn sweep_a_maker_of_something_not_made_yet_takes_its_waiters() {
    // `a` and the clock `k` are only made at tick 9
    #[rustfmt::skip]
    let kinds: &[SweepKind] = &[
        (&[], "group g9 on c { a and lead }", "start g9"),
        (&[], "a { seq s9 1 2 }", "stop a.s9"),
        (&[], "a { lfo w to=pan depth=0.3 }", "a.w depth=0.1"),
        (&[], "a { env e to=gain attack=2ms }", "a.e attack=1ms"),
        (&[], "a { filter lo }", "a.lo cutoff=500"),
        (&[], "voice z from \"kick\" on k", "start z"),
    ];
    sweep_rows(kinds, |(setup, maker, waiter)| {
        for after in ["", " then tom gain=0.5", " thenif start lead"] {
            let mut g = Ghost::new(setup);
            g.say("wait 9 by c then voice a from \"kick\" on c and clock k 100b");
            let makers = g.c.schedule.waiting();
            g.say(&format!("wait 2 by c then {maker}{after}"));
            g.say(&format!("wait 12 by c then {waiter}"));
            g.sweep_heard(3000);
            // only the line that makes `a` and `k`
            g.sweep_waiting(makers);
            let said = g.sweep_warnings();
            let dropped = said.iter().filter(|w| w.contains("W103")).count();
            assert!(dropped >= 1, "{after}: {said:?}");
            g.finish();
            assert_eq!(g.sweep_warnings(), said, "{after}: said again");
            let tom = vid(&g.cp, "tom");
            let tom = gain_at(&g.c, tom);
            assert_eq!(tom == 0.5, after.contains("then tom"), "{after}");
            assert!(!g.lead_runs(), "{after}");
            ghost_agree(&g.cp, &g.c, maker);
        }
    });
}

#[test]
fn sweep_a_nested_maker_takes_its_waiters() {
    let thenif = format!("snare gain=0 over 2b thenif {GHOST_Z}");
    let lines = [
        format!("hat gain=0 over 1b then {thenif}"),
        format!("wait 1 by c then {thenif}"),
        format!("hat gain=0 over 1b then wait 1 by c then {thenif}"),
        format!("{thenif} thenif start lead"),
        format!("{thenif} then start lead"),
    ];
    sweep_rows(&lines, |line| {
        let mut g = Ghost::new(&[]);
        g.say(line);
        g.say("wait 9 by c then start z");
        // into the fade of `snare`, whenever it began
        for _ in 0..5000 {
            if gain_of(&g.cp, &g.c, "snare") < 1.0 {
                break;
            }
            render(&mut g.c, 1, 1);
        }
        g.say("snare gain=0.5");
        g.sweep_heard(3000);
        g.sweep_waiting(0);
        let said = g.sweep_warnings();
        assert!(said.iter().any(|w| w.contains("W105")), "{said:?}");
        g.say("voice n from \"kick\" on c");
        g.finish();
        assert_eq!(g.sweep_warnings(), said, "said again");
        assert!(
            !g.c.voices
                .get(vid(&g.cp, "n").index())
                .unwrap()
                .state
                .active
        );
        assert!(!g.lead_runs());
        ghost_agree(&g.cp, &g.c, line);
    });
}

#[test]
fn sweep_a_chain_of_waiters_goes_at_once() {
    #[rustfmt::skip]
    let chains: &[[&str; 2]] = &[
        ["group y on c { z }", "start y"],
        ["z { seq s9 1 2 }", "stop z.s9"],
        ["group y on c { z and lead }", "y gain=0.5"],
    ];
    sweep_rows(chains, |[make, then]| {
        let mut g = Ghost::new(&[]);
        g.say(&format!("snare gain=0 over 2b thenif {GHOST_Z}"));
        // the line furthest down the chain is due first
        g.say(&format!("wait 12 by c then {make}"));
        g.say(&format!("wait 14 by c then {then}"));
        render(&mut g.c, 1, 500);
        g.say("snare gain=0.5");
        g.sweep_heard(2500);
        g.sweep_waiting(0);
        g.sweep_said(2);
        g.say("voice n from \"kick\" on c");
        g.say("group h on c { n }");
        g.finish();
        g.sweep_said(2);
        // grouped by now
        assert!(
            !g.c.voices
                .get(vid(&g.cp, "h.n").index())
                .unwrap()
                .state
                .active
        );
        ghost_agree(&g.cp, &g.c, make);
    });
}

#[test]
fn sweep_lines_that_do_not_need_it_run_on_the_same_frame() {
    // the frame each of `lines`' effects shows, with and without the cut
    let frames = |cut: bool| {
        let mut g = Ghost::new(&[]);
        g.say(&format!("snare gain=0 over 2b thenif {GHOST_Z}"));
        for line in [
            // due about when the maker is
            "wait 2 by c then tom gain=0.5",
            // beside a statement that goes, and behind one
            "wait 9 by c then start z and hat gain=0.5",
            "wait 10 by c then start z then kick gain=0.5",
            // makers that still wait
            "wait 11 by c then voice w from \"kick\" on c",
            "wait 13 by c then start w",
            "wait 11 by c then voice v from \"kick\" on c then start v",
        ] {
            g.say(line);
        }
        render(&mut g.c, 1, 500);
        if cut {
            g.say("snare gain=0.5");
        }
        let mut at = [None; 5];
        for frame in 0..16_000 {
            g.sweep_heard(1);
            let gain = |n: &str| gain_of(&g.cp, &g.c, n) == 0.5;
            let runs = |n: &str| {
                let v = g.cp.engine_state.voice_id(n).ok();
                v.and_then(|v| g.c.voices.get(v.index()))
                    .is_some_and(|v| v.state.active)
            };
            let now = [gain("tom"), gain("hat"), gain("kick"), runs("w"), runs("v")];
            for (at, now) in at.iter_mut().zip(now) {
                if now && at.is_none() {
                    *at = Some(frame);
                }
            }
        }
        g.sweep_waiting(0);
        ghost_agree(&g.cp, &g.c, "end");
        (at, g.sweep_warnings())
    };
    let (kept, said) = frames(false);
    assert!(said.is_empty(), "{said:?}");
    assert!(kept.iter().all(Option::is_some), "{kept:?}");
    let (cut, said) = frames(true);
    assert_eq!(cut, kept);
    // two for the maker, one for each of the statements that named `z`
    assert_eq!(said.len(), 4, "{said:?}");
}

// ---- no clock change while a line has yet to make what moves (REQ-157) ----

const MOVE_D: [&str; 2] = ["clock d 500f", "start d"];

// a maker, and the name the refusal gives
type MoveMaker = (&'static str, &'static str);

const MOVE_PROCS: [MoveMaker; 3] = [
    ("kick { seq beat 1 3 }", "kick.beat"),
    ("kick { lfo w to=pan depth=0.3 }", "kick.w"),
    ("kick { env e to=gain attack=2ms }", "kick.e"),
];

const MOVE_MAKERS: [MoveMaker; 6] = [
    MOVE_PROCS[0],
    MOVE_PROCS[1],
    MOVE_PROCS[2],
    ("voice z from \"kick\" on kick", "z"),
    ("voice z from \"kick\" on kick then z { seq q 1 2 }", "z"),
    ("group h on kick { tom }", "h"),
];

// both ways a maker waits
fn move_waiting(maker: &str) -> [String; 2] {
    [
        format!("snare gain=0 over 4b then {maker} thenif start lead"),
        format!("wait 1 by c then snare gain=0 over 4b then {maker} thenif start lead"),
    ]
}

fn move_setup<'a>(more: &[&'a str]) -> Vec<&'a str> {
    MOVE_D.iter().chain(more).copied().collect()
}

// every voice, group, seq, lfo and env is on the same clock in both
fn move_clocks(g: &Ghost, at: &str) {
    ghost_agree(&g.cp, &g.c, at);
    let s = &g.cp.engine_state;
    for (id, v) in &s.voices {
        if s.is_pending(AnyId::Voice(*id)) {
            continue;
        }
        let engine = g.c.voices.get(id.index()).unwrap();
        assert_eq!(engine.state.tempo, v.tempo, "clock of {}: {at}", v.name);
    }
    for (id, group) in &s.groups {
        if s.is_pending(AnyId::Group(*id)) {
            continue;
        }
        let engine = g.c.groups.get(id.index()).unwrap();
        assert_eq!(engine.state.tempo, group.tempo, "{}: {at}", group.name);
    }
    for (id, p) in &s.procs {
        if s.is_pending(AnyId::Proc(*id)) {
            continue;
        }
        let engine = g.c.procs.get(id.index()).unwrap();
        assert_eq!(engine.tempo, p.tempo, "clock of {}: {at}", p.name);
    }
}

// what the mirror says of objects, clocks and waiting lines
fn move_mirror(cp: &CmdProcessor) -> Vec<String> {
    let s = &cp.engine_state;
    let mut all: Vec<String> = s
        .voices
        .values()
        .map(|v| format!("voice {} {:?} {:?} {:?}", v.name, v.tempo, v.link, v.group))
        .collect();
    all.extend(s.groups.values().map(|g| {
        format!(
            "group {} {:?} {:?} {:?}",
            g.name, g.tempo, g.link, g.members
        )
    }));
    all.extend(
        s.procs
            .values()
            .map(|p| format!("proc {} {:?} {:?}", p.name, p.tempo, p.link)),
    );
    all.extend(s.tempos.iter().map(|(id, t)| {
        format!(
            "clock {id:?} {} {:?}",
            t.interval,
            t.owner == TempoOwner::Context
        )
    }));
    all.push(format!("waiting {}", s.waiting.len()));
    all
}

// `line` is refused with E411 naming `name`, and changes nothing
fn move_refused(g: &mut Ghost, line: &str, name: &str) {
    let before = move_mirror(&g.cp);
    let (mut tx, mut rx) = cmd_queue(16);
    let errs = match g.cp.submit(line, &mut tx) {
        Err(CmdErr::Lang(errs)) => errs,
        Err(e) => panic!("{line}: {e}"),
        Ok(_) => panic!("{line}: not refused"),
    };
    assert!(rx.try_pop().is_none(), "{line}: the engine got something");
    assert_eq!(errs.len(), 1, "{line}");
    assert_eq!(errs[0].code, Code::NotCreatedYet, "{line}");
    let message = &errs[0].message;
    // a voice's own seq may be the one named
    assert!(
        message.contains(&format!("'{name}'")) || message.contains(&format!("'{name}.q'")),
        "{line}: {message}"
    );
    assert!(message.contains("a waiting line creates it"), "{message}");
    assert_eq!(move_mirror(&g.cp), before, "{line}");
}

#[test]
fn move_typed_moves_are_refused_while_a_follower_waits_to_be_made() {
    // kick's setup, and the move
    let moves: [(&[&str], &str); 4] = [
        (&["kick on d"], "kick on c"),
        (&["kick on d"], "kick on 90b"),
        (&[], "kick on 90b"),
        (&["kick on 90b"], "kick on c"),
    ];
    let mut rows = Vec::new();
    for (setup, moved) in moves {
        for (maker, name) in MOVE_MAKERS {
            for line in move_waiting(maker) {
                rows.push((setup, moved, line, name));
            }
        }
    }
    sweep_rows(&rows, |(setup, moved, line, name)| {
        let session = || {
            let mut g = Ghost::new(&move_setup(setup));
            g.say(line);
            render(&mut g.c, 1, 500);
            g
        };
        let mut g = session();
        move_refused(&mut g, moved, name);
        // no clock was taken either
        let mut plain = session();
        for s in [&mut g, &mut plain] {
            s.say("clock probe 100b");
        }
        assert_eq!(ctx(&g.cp, "probe"), ctx(&plain.cp, "probe"));
        let warned = g.finish();
        assert!(warned.is_empty(), "{warned:?}");
        assert!(g.lead_runs(), "the waiting line ran");
        move_clocks(&g, line);
    });
}

// `fk` is made without `on`, so it follows its parent: `main`, or a group
const MOVE_FK: [&str; 2] = ["voice fk from \"kick\"", "start fk"];

const MOVE_FK_PROCS: [MoveMaker; 3] = [
    ("fk { seq beat 1 3 }", "fk.beat"),
    ("fk { lfo w to=pan depth=0.3 }", "fk.w"),
    ("fk { env e to=gain attack=2ms }", "fk.e"),
];

// `moved` does change the clock of the seq `seq` (made at once here), so
// that refusing it isn't for nothing
fn move_would_change(setup: &[&str], maker: &str, moved: &str, seq: &str) {
    let mut g = Ghost::new(setup);
    g.say(maker);
    let clock = |g: &Ghost| {
        let procs = &g.cp.engine_state.procs;
        let found = procs.values().find(|p| p.name == seq);
        found.unwrap_or_else(|| panic!("no seq {seq}")).tempo
    };
    let before = clock(&g);
    g.say(moved);
    assert_ne!(clock(&g), before, "{maker}; {moved}");
    move_clocks(&g, moved);
}

#[test]
fn move_grouping_onto_another_clock_is_refused_too() {
    // g is on d, fk on main
    let joins = ["group g { fk }", "group g { snare; fk }"];
    let news = ["group n on d { fk }", "group n on d { snare; fk }"];
    let setup = move_setup(&["group g on d { hat }", MOVE_FK[0], MOVE_FK[1]]);
    for moved in joins.into_iter().chain(news) {
        move_would_change(&setup, "fk { seq beat 1 3 }", moved, "beat");
    }
    let mut rows = Vec::new();
    for moved in joins {
        #[rustfmt::skip]
        let makers = MOVE_FK_PROCS.into_iter().chain([
            ("voice z from \"kick\" on fk", "z"),
            ("voice z from \"kick\" on fk then z { seq q 1 2 }", "z"),
            ("group h on fk { tom }", "h"),
        ]);
        for (maker, name) in makers {
            for line in move_waiting(maker) {
                rows.push((moved, line, name));
            }
        }
    }
    for moved in news {
        for (maker, name) in MOVE_FK_PROCS {
            for line in move_waiting(maker) {
                rows.push((moved, line, name));
            }
        }
    }
    sweep_rows(&rows, |(moved, line, name)| {
        let mut g = Ghost::new(&setup);
        g.say(line);
        render(&mut g.c, 1, 500);
        move_refused(&mut g, moved, name);
        let warned = g.finish();
        assert!(warned.is_empty(), "{warned:?}");
        assert!(g.lead_runs(), "the waiting line ran");
        move_clocks(&g, line);
    });
}

#[test]
fn move_a_refused_statement_takes_the_whole_line_with_it() {
    let lines = [
        "hat gain=0.5 and kick on c",
        "kick on c and hat gain=0.5",
        "hat on d and kick on c",
        "kick on c then hat gain=0.5",
    ];
    sweep_rows(&lines, |line| {
        let mut g = Ghost::new(&move_setup(&["kick on d"]));
        g.say(&move_waiting("kick { seq beat 1 3 }")[0]);
        render(&mut g.c, 1, 500);
        move_refused(&mut g, line, "kick.beat");
        let hat = vid(&g.cp, "hat");
        g.finish();
        assert_eq!(gain_at(&g.c, hat), 1.0);
        assert_eq!(
            g.c.voices.get(hat.index()).unwrap().state.tempo,
            ctx(&g.cp, "c")
        );
        move_clocks(&g, line);
    });
}

#[test]
fn move_a_groups_move_is_refused_while_its_follower_waits_to_be_made() {
    let rows: [MoveMaker; 2] = [
        ("g { seq s 1 3 }", "g.s"),
        ("g.fk { seq beat 1 3 }", "g.fk.beat"),
    ];
    // `fk` follows its group, so it moves with it
    let setup = move_setup(&[MOVE_FK[0], MOVE_FK[1], "group g on d { hat; fk }"]);
    sweep_rows(&rows, |(maker, name)| {
        for moved in ["g on c", "g on 90b"] {
            let seq = name.rsplit('.').next().unwrap();
            move_would_change(&setup, maker, moved, seq);
            let mut g = Ghost::new(&setup);
            g.say(&move_waiting(maker)[0]);
            render(&mut g.c, 1, 500);
            move_refused(&mut g, moved, name);
            let warned = g.finish();
            assert!(warned.is_empty(), "{moved}: {warned:?}");
            move_clocks(&g, moved);
        }
    });
}

#[test]
fn move_works_once_the_waiting_line_ran_or_was_dropped() {
    // what happens to the waiting line before the move
    let fates = ["ran", "cut", "removed"];
    let mut rows = Vec::new();
    for fate in fates {
        for (maker, name) in MOVE_MAKERS {
            rows.push((fate, maker, name));
        }
    }
    sweep_rows(&rows, |(fate, maker, name)| {
        let mut g = Ghost::new(&move_setup(&["kick on d"]));
        g.say(&move_waiting(maker)[0]);
        render(&mut g.c, 1, 500);
        match *fate {
            "cut" => g.say("snare gain=0.5"),
            "removed" => g.say("remove snare"),
            _ => (),
        }
        g.sweep_heard(20_000);
        g.sweep_waiting(0);
        let said = g.sweep_warnings().len();
        g.say("kick on c");
        g.finish();
        assert_eq!(g.sweep_warnings().len(), said, "the move says nothing");
        let c = ctx(&g.cp, "c");
        assert_eq!(g.cp.engine_state.voices[&vid(&g.cp, "kick")].tempo, c);
        // what was made follows
        if *fate == "ran" {
            let s = &g.cp.engine_state;
            let made: Vec<TempoId> = match *name {
                "z" => vec![s.voices[&vid(&g.cp, "z")].tempo],
                "h" => vec![s.groups[&gid(&g.cp, "h")].tempo],
                _ => s.procs.values().map(|p| p.tempo).collect(),
            };
            assert_eq!(made, [c], "{maker}");
        }
        move_clocks(&g, maker);
    });
}

#[test]
fn move_what_would_not_move_is_not_refused() {
    let on_d: &[&str] = &["kick on d"];
    let own: &[&str] = &["kick on 90b"];
    let grouped: &[&str] = &["kick on d", "group g on d { kick }"];
    #[rustfmt::skip]
    let rows: &[(&[&str], &str, &str)] = &[
        // nothing that would follow
        (on_d, "kick { seq beat on c 1 3 }", "kick on c"),
        (on_d, "voice z from \"kick\" on d", "kick on c"),
        (on_d, "group h on d { tom }", "kick on c"),
        (on_d, "hat { seq beat 1 3 }", "kick on c"),
        // a new rate for its own clock
        (own, "kick { seq beat 1 3 }", "kick on 80b"),
        (own, "voice z from \"kick\" on kick", "kick on 80b"),
        // a move that waits, due after the maker has run
        (on_d, "kick { seq beat 1 3 }", "wait 12 by c then kick on c"),
        (on_d, "voice z from \"kick\" on kick", "wait 12 by c then kick on c"),
        // ungroup
        (grouped, "g.kick { seq beat 1 3 }", "ungroup g.kick"),
        (grouped, "g.kick { lfo w to=pan depth=0.3 }", "ungroup g"),
        // grouping that keeps the clock
        (on_d, "kick { seq beat 1 3 }", "group n on d { kick }"),
        (&["kick on d", "group g on d { hat }"], "kick { env e to=gain attack=2ms }", "group g { kick }"),
        // made `on c`, so grouping leaves it there
        (&["group g on d { hat }"], "kick { seq beat 1 3 }", "group g { kick }"),
        (&["group g on d { hat }"], "kick { seq beat 1 3 }", "group g { snare; kick }"),
        (&[], "kick { seq beat 1 3 }", "group n on d { kick }"),
        // what exists moves; a waiting edit of it is no maker
        (&["kick on d", "kick { seq beat 1 3 }"], "kick.beat 1 4", "kick on c"),
        (&["kick on d", "voice z from \"kick\" on kick"], "z gain=0.5", "kick on c"),
    ];
    sweep_rows(rows, |(setup, maker, moved)| {
        let mut g = Ghost::new(&move_setup(setup));
        g.say(&move_waiting(maker)[0]);
        render(&mut g.c, 1, 500);
        g.say(moved);
        let warned = g.finish();
        assert!(warned.is_empty(), "{warned:?}");
        assert!(g.lead_runs());
        move_clocks(&g, moved);
    });
}

// ---- an effect chain never moves into a smaller Vec (REQ-159) ----

// an owner of effects: a voice or a group
type RoomOwner = &'static str;

const ROOM_GROUP: &str = "group g on c { kick and hat }";

fn room_setup(owner: RoomOwner) -> Ghost {
    match owner {
        "g" => Ghost::new(&[ROOM_GROUP]),
        _ => Ghost::new(&[]),
    }
}

// the cutoff the effect `name` (`f1`, `f2`, ...) is made with
fn room_cutoff(name: &str) -> f32 {
    200.0 + 100.0 * name[1..].parse::<f32>().unwrap()
}

fn room_make(owner: RoomOwner, name: &str) -> String {
    format!("{owner} {{ filter {name} cutoff={} }}", room_cutoff(name))
}

// the engine's chain holds what the mirror lists of `made`, with the room the
// mirror counts on and never less than before, and each has its own cutoff
fn room_check(g: &Ghost, owner: RoomOwner, made: &[String], had: &mut usize, at: &str) {
    let s = &g.cp.engine_state;
    let (list, cap, chain) = if owner == "g" {
        let id = gid(&g.cp, owner);
        let group = &s.groups[&id];
        let engine = g.c.groups.get(id.index()).unwrap();
        (&group.fx, group.fx_cap, &engine.fx)
    } else {
        let id = vid(&g.cp, owner);
        let voice = &s.voices[&id];
        let engine = g.c.voices.get(id.index()).unwrap();
        (&voice.fx, voice.fx_cap, &engine.fx)
    };
    for name in made {
        let fx = list.iter().find(|f| f.name == *name);
        let fx = fx.unwrap_or_else(|| panic!("{at}: the mirror lacks {name}"));
        assert!(chain.has(fx.id), "{at}: the engine lacks {name}");
        assert_eq!(
            chain.base(fx.id, 0),
            Some(room_cutoff(name)),
            "{at}: {name}"
        );
    }
    assert_eq!(chain.len(), made.len(), "{at}");
    assert!(
        chain.capacity() >= cap,
        "{at}: {} < {cap}",
        chain.capacity()
    );
    assert!(
        chain.capacity() >= *had,
        "{at}: the room fell from {had} to {}",
        chain.capacity()
    );
    *had = chain.capacity();
}

// every order of `0..n`
fn room_orders(n: usize) -> Vec<Vec<usize>> {
    if n == 0 {
        return vec![Vec::new()];
    }
    let mut all = Vec::new();
    for shorter in room_orders(n - 1) {
        for at in 0..n {
            let mut order = shorter.clone();
            order.insert(at, n - 1);
            all.push(order);
        }
    }
    all
}

// sets each of `made` anew, and reads it back
fn room_reset(g: &mut Ghost, owner: RoomOwner, made: &[String]) {
    for (i, name) in made.iter().enumerate() {
        let to = 1000.0 + 10.0 * i as f32;
        g.say(&format!("{owner}.{name} cutoff={to}"));
        render(&mut g.c, 1, 2);
        let s = &g.cp.engine_state;
        let (list, chain) = if owner == "g" {
            let id = gid(&g.cp, owner);
            (&s.groups[&id].fx, &g.c.groups.get(id.index()).unwrap().fx)
        } else {
            let id = vid(&g.cp, owner);
            (&s.voices[&id].fx, &g.c.voices.get(id.index()).unwrap().fx)
        };
        let id = list.iter().find(|f| f.name == *name).unwrap().id;
        assert_eq!(chain.base(id, 0), Some(to), "{name} set again");
    }
}

#[test]
fn room_waiting_effects_all_arrive_in_every_firing_order() {
    let mut rows: Vec<(RoomOwner, Vec<usize>)> = Vec::new();
    for owner in ["kick", "g"] {
        for n in [2, 3, 4] {
            rows.extend(room_orders(n).into_iter().map(|o| (owner, o)));
        }
    }
    // `order[i]` is when the line typed i-th fires
    sweep_rows(&rows, |(owner, order)| {
        let mut g = room_setup(owner);
        for (i, place) in order.iter().enumerate() {
            let make = room_make(owner, &format!("f{i}"));
            g.say(&format!("wait {} by c then {make}", 2 * place + 2));
        }
        let (mut made, mut had) = (Vec::new(), 0);
        g.sweep_heard(1000);
        for step in 0..order.len() {
            g.sweep_heard(2000);
            let typed = order.iter().position(|p| *p == step).unwrap();
            made.push(format!("f{typed}"));
            room_check(&g, owner, &made, &mut had, &format!("step {step}"));
        }
        g.sweep_waiting(0);
        room_reset(&mut g, owner, &made);
        let said = g.sweep_warnings();
        assert!(said.is_empty(), "{said:?}");
    });
}

// What is typed, in order: `(Some(w), names)` is a line that makes `names`
// after `w` ticks, `(None, names)` one that makes them at once.
type RoomTyped = &'static [(Option<usize>, &'static [&'static str])];

#[test]
fn room_waiting_effects_arrive_among_ones_typed_at_once() {
    #[rustfmt::skip]
    let cases: &[RoomTyped] = &[
        // typed before the waiting lines, between them, after them
        &[(None, &["f0"]), (Some(4), &["f1"]), (Some(2), &["f2"])],
        &[(Some(4), &["f1"]), (None, &["f0"]), (Some(2), &["f2"])],
        &[(Some(4), &["f1"]), (Some(2), &["f2"]), (None, &["f0"])],
        &[(Some(2), &["f1"]), (None, &["f0"])],
        &[(Some(2), &["f1"]), (None, &["f0"]), (None, &["f3"]), (None, &["f4"])],
        &[(Some(2), &["f1"]), (None, &["f0", "f3"])],
        // two from one waiting line, around another line
        &[(Some(4), &["f1", "f2"]), (Some(2), &["f3"])],
        &[(Some(2), &["f1"]), (Some(4), &["f2", "f3"]), (None, &["f4"])],
    ];
    let mut rows = Vec::new();
    for owner in ["kick", "g"] {
        rows.extend(cases.iter().map(|c| (owner, *c)));
    }
    sweep_rows(&rows, |(owner, lines)| {
        let mut g = room_setup(owner);
        let (mut made, mut had) = (Vec::new(), 0);
        for (wait, names) in *lines {
            let makes: Vec<String> = names.iter().map(|n| room_make(owner, n)).collect();
            let makes = makes.join(" and ");
            match wait {
                Some(w) => g.say(&format!("wait {w} by c then {makes}")),
                None => {
                    g.say(&makes);
                    made.extend(names.iter().map(|n| n.to_string()));
                }
            }
            render(&mut g.c, 1, 2);
            room_check(&g, owner, &made, &mut had, "typing");
        }
        g.sweep_heard(1000);
        for tick in [2, 4] {
            g.sweep_heard(2000);
            for (wait, names) in *lines {
                if *wait == Some(tick) {
                    made.extend(names.iter().map(|n| n.to_string()));
                }
            }
            room_check(&g, owner, &made, &mut had, &format!("tick {tick}"));
        }
        g.sweep_waiting(0);
        room_reset(&mut g, owner, &made);
        let said = g.sweep_warnings();
        assert!(said.is_empty(), "{said:?}");
    });
}

#[test]
fn room_waiting_effects_arrive_around_dropped_lines_and_removals() {
    sweep_rows(&["kick", "g"], |owner| {
        let owner: RoomOwner = owner;
        let mut g = room_setup(owner);
        let (mut made, mut had) = (vec!["f0".to_string()], 0);
        g.say(&room_make(owner, "f0"));
        // fires last, then two that are cut, then two more that fire first
        g.say(&format!("wait 8 by c then {}", room_make(owner, "f1")));
        for (faded, name) in [("snare", "f2"), ("tom", "f3")] {
            let make = room_make(owner, name);
            g.say(&format!("{faded} gain=0 over 4b thenif {make}"));
        }
        g.say(&format!("wait 6 by c then {}", room_make(owner, "f4")));
        g.say(&format!("wait 2 by c then {}", room_make(owner, "f5")));
        g.sweep_heard(1000);
        g.say("snare gain=0.5 and tom gain=0.5");
        // f5
        g.sweep_heard(2000);
        made.push("f5".into());
        room_check(&g, owner, &made, &mut had, "f5");
        // the cut lines are due by now
        g.sweep_heard(2000);
        room_check(&g, owner, &made, &mut had, "cut");
        g.say(&format!("remove {owner}.f0 {owner}.f5"));
        render(&mut g.c, 1, 2);
        made.clear();
        room_check(&g, owner, &made, &mut had, "removed");
        // one typed at once while f1 and f4 still wait
        g.say(&room_make(owner, "f6"));
        render(&mut g.c, 1, 2);
        made.push("f6".into());
        room_check(&g, owner, &made, &mut had, "f6");
        // f4
        g.sweep_heard(2000);
        made.push("f4".into());
        room_check(&g, owner, &made, &mut had, "f4");
        g.say(&format!("remove {owner}.f6"));
        render(&mut g.c, 1, 2);
        made.retain(|n| n != "f6");
        // f1
        g.sweep_heard(2000);
        made.push("f1".into());
        room_check(&g, owner, &made, &mut had, "f1");
        g.sweep_waiting(0);
        room_reset(&mut g, owner, &made);
        // only the cut `thenif`s have something to say
        let said = g.sweep_warnings();
        let cut = |w: &&String| w.starts_with("W105 ") || w.contains("did not run");
        assert!(said.iter().all(|w| cut(&w)), "{said:?}");
        let dropped = said.iter().filter(|w| w.starts_with("W105 ")).count();
        assert_eq!(dropped, 2, "{said:?}");
    });
}

// ---- the mirror lists effects in the order they arrived (REQ-162) ----

// the names of `owner`'s effects in the order the engine runs them, and in
// the order the mirror lists them (those the engine has)
fn order_of(g: &Ghost, owner: RoomOwner) -> (Vec<String>, Vec<String>) {
    let s = &g.cp.engine_state;
    let (list, chain) = if owner == "g" {
        let id = gid(&g.cp, owner);
        (&s.groups[&id].fx, &g.c.groups.get(id.index()).unwrap().fx)
    } else {
        let id = vid(&g.cp, owner);
        (&s.voices[&id].fx, &g.c.voices.get(id.index()).unwrap().fx)
    };
    let ids = chain.ids();
    let name = |id: &u16| {
        let fx = list.iter().find(|f| f.id == *id);
        fx.map_or_else(|| format!("?{id}"), |f| f.name.clone())
    };
    let engine = ids.iter().map(name).collect();
    let mirror = list
        .iter()
        .filter(|f| ids.contains(&f.id))
        .map(|f| f.name.clone())
        .collect();
    (engine, mirror)
}

fn order_check(g: &Ghost, owner: RoomOwner, want: &[&str], at: &str) {
    let (engine, mirror) = order_of(g, owner);
    assert_eq!(engine, want, "{at}: the engine");
    assert_eq!(mirror, want, "{at}: the mirror");
}

// each effect named in `names` still has the cutoff it was made with
fn order_cutoffs(g: &Ghost, owner: RoomOwner, names: &[&str]) {
    let s = &g.cp.engine_state;
    let (list, chain) = if owner == "g" {
        let id = gid(&g.cp, owner);
        (&s.groups[&id].fx, &g.c.groups.get(id.index()).unwrap().fx)
    } else {
        let id = vid(&g.cp, owner);
        (&s.voices[&id].fx, &g.c.voices.get(id.index()).unwrap().fx)
    };
    for name in names {
        let fx = list.iter().find(|f| f.name == *name).unwrap();
        assert_eq!(chain.base(fx.id, 0), Some(room_cutoff(name)), "{name}");
    }
}

#[test]
fn order_mirror_follows_every_firing_order() {
    let mut rows: Vec<(RoomOwner, Vec<usize>)> = Vec::new();
    for owner in ["kick", "g"] {
        for n in [2, 3, 4] {
            rows.extend(room_orders(n).into_iter().map(|o| (owner, o)));
        }
    }
    // `order[i]` is when the line typed i-th fires
    sweep_rows(&rows, |(owner, order)| {
        let mut g = room_setup(owner);
        for (i, place) in order.iter().enumerate() {
            let make = room_make(owner, &format!("f{i}"));
            g.say(&format!("wait {} by c then {make}", 2 * place + 2));
        }
        let mut arrived = Vec::new();
        g.sweep_heard(1000);
        for step in 0..order.len() {
            g.sweep_heard(2000);
            let typed = order.iter().position(|p| *p == step).unwrap();
            arrived.push(format!("f{typed}"));
            let want: Vec<&str> = arrived.iter().map(String::as_str).collect();
            order_check(&g, owner, &want, &format!("step {step}"));
        }
        g.sweep_waiting(0);
        let want: Vec<&str> = arrived.iter().map(String::as_str).collect();
        order_cutoffs(&g, owner, &want);
        let said = g.sweep_warnings();
        assert!(said.is_empty(), "{said:?}");
    });
}

// lines as typed (`{o}` is the owner, `{f1}` makes `f1` on it), and the
// order the effects end up in
type OrderCase = (&'static [&'static str], &'static [&'static str]);

#[rustfmt::skip]
const ORDER_CASES: &[OrderCase] = &[
    // typed at once before, between and after
    (&["{f0}", "wait 4 by c then {f1}", "wait 2 by c then {f2}"], &["f0", "f2", "f1"]),
    (&["wait 4 by c then {f1}", "{f0}", "wait 2 by c then {f2}"], &["f0", "f2", "f1"]),
    (&["wait 4 by c then {f1}", "wait 2 by c then {f2}", "{f0}"], &["f0", "f2", "f1"]),
    (&["wait 2 by c then {f1}", "{f0}", "{f3}"], &["f0", "f3", "f1"]),
    (&["wait 2 by c then {f1}", "{f0} and {f3}"], &["f0", "f3", "f1"]),
    // several from one line keep the order written
    (&["wait 4 by c then {f1} and {f2}", "wait 2 by c then {f3} and {f4}"], &["f3", "f4", "f1", "f2"]),
    (&["wait 4 by c then {f2} and {f1}", "{f0}", "wait 2 by c then {f3}"], &["f0", "f3", "f2", "f1"]),
    (&["wait 2 by c then {o} { filter f2 cutoff=400; filter f1 cutoff=300 }", "{f0}"], &["f0", "f2", "f1"]),
    // one line with parts that fire apart, around another line
    (&["wait 2 by c then {f1} then wait 4 by c then {f2}", "wait 4 by c then {f3}"], &["f1", "f3", "f2"]),
];

fn order_line(owner: RoomOwner, line: &str) -> String {
    let mut line = line.to_string();
    for i in 0..5 {
        let name = format!("f{i}");
        line = line.replace(&format!("{{{name}}}"), &room_make(owner, &name));
    }
    line.replace("{o}", owner)
}

#[test]
fn order_lines_typed_at_once_come_first_and_one_lines_effects_keep_their_order() {
    let mut rows = Vec::new();
    for owner in ["kick", "g"] {
        rows.extend(ORDER_CASES.iter().map(|c| (owner, *c)));
    }
    sweep_rows(&rows, |(owner, (lines, want))| {
        let mut g = room_setup(owner);
        for line in *lines {
            g.say(&order_line(owner, line));
            render(&mut g.c, 1, 2);
        }
        g.sweep_heard(1000);
        for tick in 0..6 {
            g.sweep_heard(2000);
            let (engine, mirror) = order_of(&g, owner);
            assert_eq!(mirror, engine, "tick {tick}");
        }
        g.sweep_waiting(0);
        order_check(&g, owner, want, "end");
        order_cutoffs(&g, owner, want);
        let said = g.sweep_warnings();
        assert!(said.is_empty(), "{said:?}");
    });
}

// `state`'s text fed to a new session, a `{ }` block at a time
fn order_replay(text: &str) -> (CmdProcessor, Conductor) {
    let (mut cp, mut c) = session();
    let (mut block, mut open) = (String::new(), 0);
    for line in text.lines() {
        block.push_str(line);
        block.push('\n');
        open += line.matches('{').count() as i32 - line.matches('}').count() as i32;
        if open == 0 {
            run(&mut cp, &mut c, block.trim_end());
            render(&mut c, 1, 2);
            block.clear();
        }
    }
    (cp, c)
}

#[test]
fn order_state_prints_it_and_replays_to_the_same_chain() {
    sweep_rows(&["kick", "g"], |owner| {
        let owner: RoomOwner = owner;
        let mut g = room_setup(owner);
        g.say(&format!(
            "wait 4 by c then {owner} {{ drive dr amount=24 }}"
        ));
        g.say(&format!("wait 2 by c then {owner} {{ crush cr bits=4 }}"));
        g.say(&format!("{owner} {{ filter lo cutoff=500 }}"));
        g.sweep_heard(10_000);
        let want = ["lo", "cr", "dr"];
        order_check(&g, owner, &want, "played");
        let text = say(&mut g.cp, &mut g.c, "state");
        let at = |name: &str| {
            let found = ["filter", "drive", "crush"]
                .iter()
                .find_map(|kind| text.find(&format!("{kind} {name}")));
            found.unwrap_or_else(|| panic!("no {name} in {text}"))
        };
        assert!(at("lo") < at("cr") && at("cr") < at("dr"), "{text}");
        let (cp, mut c) = order_replay(&text);
        let g2 = Ghost {
            rx: rx(&mut c),
            lead: vid(&cp, "lead"),
            printed: Vec::new(),
            cp,
            c,
        };
        order_check(&g2, owner, &want, "replayed");
    });
}

#[test]
fn order_other_owners_and_dropped_lines_change_nothing() {
    let mut g = room_setup("kick");
    g.say(&order_line("kick", "{f0}"));
    g.say(&order_line("hat", "{f3}"));
    g.say(&order_line("kick", "snare gain=0 over 4b thenif {f4}"));
    g.say(&order_line("kick", "wait 8 by c then {f1}"));
    g.say(&order_line("hat", "wait 6 by c then {f4}"));
    g.say(&order_line("kick", "wait 6 by c then {f2}"));
    g.sweep_heard(1000);
    g.say("snare gain=0.5");
    render(&mut g.c, 1, 2);
    g.say(&order_line("hat", "{f0}"));
    g.sweep_heard(12_000);
    g.sweep_waiting(0);
    order_check(&g, "kick", &["f0", "f2", "f1"], "kick");
    order_check(&g, "hat", &["f3", "f0", "f4"], "hat");
    order_cutoffs(&g, "kick", &["f0", "f2", "f1"]);
    order_cutoffs(&g, "hat", &["f3", "f0", "f4"]);
    // a removal keeps the others in their places, and names still reach
    g.say("remove kick.f2");
    g.say("kick.f1 cutoff=900");
    render(&mut g.c, 1, 2);
    order_check(&g, "kick", &["f0", "f1"], "removed");
    let (engine, listed) = order_of(&g, "hat");
    assert_eq!(engine, listed);
}

// ---- `state` leaves out what a waiting line has yet to make (REQ-163) ----

// what stays next to what waits
const UNMADE_SETUP: [&str; 7] = [
    "group g on c { hat and tom }",
    "kick { filter f1 }",
    "g { filter f2 }",
    "g.hat { filter f3 }",
    "voice organ on c { wave s0; wave s1 }",
    "organ { filter f4 }",
    "packet fills { seq a 1 2 } | trig snare",
];

// `state`, then `state` of each of `owners`
fn unmade_states(g: &mut Ghost, owners: &[&str]) -> Vec<String> {
    let mut all = vec![say(&mut g.cp, &mut g.c, "state")];
    for owner in owners {
        all.push(say(&mut g.cp, &mut g.c, &format!("state {owner}")));
    }
    all
}

#[derive(Debug)]
struct Unmade {
    maker: &'static str,
    // whose `state` to ask for
    owners: &'static [&'static str],
    // what a line that waits can say of it, and a part of `state` once made
    probe: &'static str,
    made: &'static str,
}

const fn unmade(
    maker: &'static str,
    owners: &'static [&'static str],
    probe: &'static str,
    made: &'static str,
) -> Unmade {
    Unmade {
        maker,
        owners,
        probe,
        made,
    }
}

#[rustfmt::skip]
const UNMADE_MAKERS: [Unmade; 15] = [
    unmade("kick { filter f9 }", &["kick"], "kick.f9 cutoff=500", "filter f9"),
    unmade("g { filter f9 }", &["g"], "g.f9 cutoff=500", "filter f9"),
    unmade("g.hat { filter f9 }", &["g.hat", "g"], "g.hat.f9 cutoff=500", "filter f9"),
    unmade("kick { comp cp sidechain=tom }", &["kick"], "kick.cp ratio=2", "comp cp"),
    unmade("kick { comp cp } and kick.cp sidechain=tom", &["kick"], "kick.cp ratio=2", "sidechain"),
    unmade("kick { filter f9 } and stop kick.f9", &["kick"], "kick.f9 cutoff=500", "stop kick.f9"),
    unmade("organ { wave late }", &["organ"], "organ.late gain=0.5", "wave late"),
    unmade("kick { wave w9 }", &["kick"], "kick.w9 gain=0.5", "wave w9"),
    unmade("kick { packet pk { seq px 1 } }", &["kick"], "stop kick.pk", "packet pk"),
    unmade("packet g.pk { seq px 1 }", &["g"], "stop g.pk", "pk {"),
    unmade("packet g.hat.pk { seq px 1 }", &["g.hat", "g"], "stop g.hat.pk", "pk {"),
    unmade("packet pk { seq px 1 } | trig kick", &[], "stop pk", "packet pk"),
    // a packet that exists, and a seq that doesn't yet
    unmade("packet fills { seq px 3 }", &[], "pause fills", "seq px 3"),
    unmade("kick { filter f9 } and kick { lfo w9 to=f9.cutoff depth=2 freq=8b }",
        &["kick"], "kick.w9 depth=1", "lfo w9"),
    unmade("kick { filter f8 } and kick { filter f9 } and organ { wave late }",
        &["kick", "organ"], "kick.f8 cutoff=500", "filter f8"),
];

#[test]
fn unmade_objects_are_not_in_state_until_their_line_runs() {
    let mut rows = Vec::new();
    for row in &UNMADE_MAKERS {
        rows.extend([false, true].map(|thenif| (thenif, row)));
    }
    sweep_rows(&rows, |(thenif, row)| {
        let mut g = Ghost::new(&UNMADE_SETUP);
        // the fade a `thenif` waits behind is an edit, and shows at once
        let mut plain = Ghost::new(&UNMADE_SETUP);
        let line = if *thenif {
            plain.say("snare gain=0 over 4b");
            format!("snare gain=0 over 4b thenif {}", row.maker)
        } else {
            format!("wait 4 by c then {}", row.maker)
        };
        let before = unmade_states(&mut plain, row.owners);
        g.say(&line);
        render(&mut g.c, 1, 2);
        assert_eq!(unmade_states(&mut g, row.owners), before, "while it waits");
        // printing changed nothing: a line that waits still finds the name
        g.say(&format!("wait 8 by c then {}", row.probe));
        assert_eq!(unmade_states(&mut g, row.owners), before, "with the probe");
        let warned = g.finish();
        assert!(warned.is_empty(), "{warned:?}");
        let text = unmade_states(&mut g, &[]).remove(0);
        assert!(text.contains(row.made), "once made:\n{text}");
        for (owner, text) in row
            .owners
            .iter()
            .zip(unmade_states(&mut g, row.owners).iter().skip(1))
        {
            assert!(!text.is_empty(), "state {owner}");
        }
        let (mut cp, mut c) = order_replay(&text);
        assert_eq!(say(&mut cp, &mut c, "state"), text, "replayed");
    });
}

#[test]
fn unmade_objects_of_a_dropped_line_never_show() {
    sweep_rows(&UNMADE_MAKERS.iter().collect::<Vec<_>>(), |row| {
        let mut g = Ghost::new(&UNMADE_SETUP);
        let mut plain = Ghost::new(&UNMADE_SETUP);
        plain.say("snare gain=0 over 4b");
        g.say(&format!("snare gain=0 over 4b thenif {}", row.maker));
        for s in [&mut g, &mut plain] {
            render(&mut s.c, 1, 500);
            s.say("snare gain=0.5");
            s.sweep_heard(8000);
        }
        g.sweep_waiting(0);
        let want = unmade_states(&mut plain, row.owners);
        assert_eq!(unmade_states(&mut g, row.owners), want);
    });
}

#[test]
fn unmade_one_line_having_run_shows_only_its_own() {
    // two waiting lines, and what each adds to `state`
    let cases: [[(&str, &str); 2]; 3] = [
        [
            ("kick { filter f8 }", "filter f8"),
            ("kick { filter f9 }", "filter f9"),
        ],
        [
            ("organ { wave w8 }", "wave w8"),
            ("organ { wave w9 }", "wave w9"),
        ],
        [
            ("packet p8 { seq px 1 } | trig kick", "packet p8"),
            ("packet p9 { seq py 1 } | trig kick", "packet p9"),
        ],
    ];
    sweep_rows(&cases, |[(first, one), (second, two)]| {
        let mut g = Ghost::new(&UNMADE_SETUP);
        // the later one is typed first
        g.say(&format!("wait 6 by c then {second}"));
        g.say(&format!("wait 2 by c then {first}"));
        // what the same setup prints with only the first made
        let mut plain = Ghost::new(&UNMADE_SETUP);
        plain.say(first);
        g.sweep_heard(3000);
        let text = unmade_states(&mut g, &[]).remove(0);
        assert!(text.contains(one) && !text.contains(two), "{text}");
        assert_eq!(text, unmade_states(&mut plain, &[]).remove(0));
        // both, once the other has run too (waves stay as typed)
        g.finish();
        let text = unmade_states(&mut g, &[]).remove(0);
        assert!(text.contains(one) && text.contains(two), "{text}");
    });
}

#[test]
fn unmade_leaves_in_what_only_waits_to_be_removed() {
    let cases: [(&str, &[&str]); 5] = [
        ("remove kick", &["kick"]),
        ("remove g", &["g"]),
        ("remove organ", &["organ"]),
        ("remove fills", &[]),
        ("remove kick.s9", &["kick"]),
    ];
    sweep_rows(&cases, |(removal, owners)| {
        let mut g = Ghost::new(&UNMADE_SETUP);
        g.say("kick { seq s9 1 2 }");
        let before = unmade_states(&mut g, owners);
        // and with something waiting to be made beside it
        g.say("wait 4 by c then voice new9 from \"hat\" on c");
        g.say(&format!("wait 4 by c then {removal}"));
        assert_eq!(unmade_states(&mut g, owners), before);
    });
}

// ---- several lines that regroup a voice, in every order (REQ-160, GROUPS) ----

#[derive(Clone, Copy, Debug, PartialEq)]
enum Regroup {
    // `group NAME on CLOCK { sn }`
    New(&'static str),
    // `NAME { sn }`
    Join(&'static str),
    // `ungroup GROUP.sn`
    Out,
}

// how a line is typed: after so many ticks of `c`, at once, or behind a
// `thenif` that is then cut
#[derive(Clone, Copy, Debug, PartialEq)]
enum When {
    Wait(usize),
    Now,
    Cut,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Sn {
    Follows,
    OnD,
    WithSeq,
}

fn regroup_clock(group: &str) -> &'static str {
    match group {
        "g1" | "n" => "d",
        _ => "c",
    }
}

// the voices and groups, `sn` starting in `g0` or in none; `x0`, `x1` and
// `x2` stay in `g0`, `g1` and `g2`
fn regroup_session(grouped: bool, sn: Sn) -> Ghost {
    let voice = match sn {
        Sn::OnD => "voice sn from \"kick\" on d",
        _ => "voice sn from \"kick\"",
    };
    let g0 = match grouped {
        true => "group g0 on c { sn and x0 }",
        false => "group g0 on c { x0 }",
    };
    let mut setup = vec![
        "clock d 500f",
        "start d",
        voice,
        "voice x0 from \"hat\"",
        "voice x1 from \"hat\"",
        "voice x2 from \"hat\"",
        g0,
        "group g1 on d { x1 }",
        "group g2 on c { x2 }",
    ];
    if sn == Sn::WithSeq {
        setup.push(match grouped {
            true => "g0.sn { seq s 1 3 }",
            false => "sn { seq s 1 3 }",
        });
    }
    Ghost::new(&setup)
}

// types `op` for `sn`, which earlier lines leave in `view`; the group an
// ungroup named
fn regroup_type(
    g: &mut Ghost,
    op: Regroup,
    when: When,
    fader: &str,
    view: Option<&'static str>,
) -> Option<&'static str> {
    // the name as the lines typed so far leave it first; a join can say `sn`
    let mut names = vec![view];
    names.extend([
        None,
        Some("g0"),
        Some("g1"),
        Some("g2"),
        Some("n"),
        Some("m"),
    ]);
    if op != Regroup::Out {
        names.insert(0, None);
    }
    let mut refused = String::new();
    for name in names {
        if op == Regroup::Out && name.is_none() {
            continue;
        }
        let path = name.map_or("sn".into(), |n| format!("{n}.sn"));
        let text = match op {
            Regroup::New(n) => format!("group {n} on {} {{ {path} }}", regroup_clock(n)),
            Regroup::Join(n) => format!("{n} {{ {path} }}"),
            Regroup::Out => format!("ungroup {path}"),
        };
        let line = match when {
            When::Wait(t) => format!("wait {t} by c then {text}"),
            When::Now => text,
            When::Cut => format!("{fader} gain=0 over 4b thenif {text}"),
        };
        let (mut tx, mut rx) = cmd_queue(16);
        match g.cp.submit(&line, &mut tx) {
            Ok(text) => {
                while let Some(cmd) = rx.try_pop() {
                    g.c.apply(cmd);
                }
                g.printed.extend(text);
                return name;
            }
            Err(e) => refused = format!("{line}: {e}"),
        }
    }
    panic!("refused: {refused}");
}

// `move_clocks`, and each voice is in the same group, or none, in both, and
// in exactly that group's members
fn regroup_agree(g: &Ghost, at: &str) {
    move_clocks(g, at);
    let s = &g.cp.engine_state;
    for (id, v) in &s.voices {
        if s.is_pending(AnyId::Voice(*id)) {
            continue;
        }
        let engine = g.c.voices.get(id.index()).unwrap();
        assert_eq!(engine.group, v.group, "group of {}: {at}", v.name);
        if let Some(group) = v.group {
            assert!(s.groups.contains_key(&group), "{}: {at}", v.name);
        }
        for (gid, group) in &s.groups {
            let engine = g.c.groups.get(gid.index()).unwrap();
            let is_in = v.group == Some(*gid);
            let count = |m: &[VoiceId]| m.iter().filter(|m| *m == id).count();
            let want = usize::from(is_in);
            let name = &group.name;
            assert_eq!(count(&engine.members), want, "{} in {name}: {at}", v.name);
            assert_eq!(count(&group.members), want, "{} in {name}: {at}", v.name);
        }
    }
}

fn regroup_path(g: &Ghost, voice: &str) -> String {
    let s = &g.cp.engine_state;
    let found = s.voices.values().find(|v| v.name == voice);
    let v = found.unwrap_or_else(|| panic!("no voice {voice}"));
    match v.group {
        Some(group) => format!("{}.{voice}", s.groups[&group].name),
        None => voice.to_string(),
    }
}

// `state` replays; `sn` can be named, edited, moved and removed
fn regroup_afterwards(g: &mut Ghost, at: &str) {
    let text = say(&mut g.cp, &mut g.c, "state");
    let (mut cp, mut c) = order_replay(&text);
    assert_eq!(say(&mut cp, &mut c, "state"), text, "replayed: {at}");
    let sn = regroup_path(g, "sn");
    g.say(&format!("{sn} gain=0.25"));
    g.say(&format!("{sn} on 90b"));
    render(&mut g.c, 1, 10);
    assert_eq!(gain_of(&g.cp, &g.c, &sn), 0.25, "{at}");
    regroup_agree(g, at);
    g.say(&format!("remove {sn}"));
    render(&mut g.c, 1, 10);
    regroup_agree(g, at);
    assert!(g.cp.engine_state.voice_id(&sn).is_err(), "{at}");
}

// What the lines should leave: every `sn` there is, by a number of its own, the
// group it is in and its clock (`own`: one it keeps when it is put in a group).
#[derive(Clone, Debug, PartialEq)]
struct Copy {
    id: usize,
    place: Option<&'static str>,
    clock: &'static str,
    own: bool,
}

// what a line does when it runs, settled when it is typed
#[derive(Clone, Debug)]
enum Does {
    Nothing,
    // the one in no group goes in
    Goes(usize, &'static str),
    Makes(Copy),
    // the last of its name leaves its group; one of several is removed
    Leaves(usize, &'static str),
    Removes(usize),
}

fn regroup_does(op: Regroup, named: Option<&str>, seen: &[Copy], id: usize) -> Does {
    let there = |g: Option<&str>| seen.iter().find(|c| c.place == g);
    match op {
        Regroup::New(n) | Regroup::Join(n) => {
            if there(Some(n)).is_some() {
                return Does::Nothing;
            }
            if let Some(c) = there(None) {
                return Does::Goes(c.id, n);
            }
            let from = there(named).unwrap_or(&seen[0]);
            Does::Makes(Copy {
                id,
                place: Some(n),
                clock: if from.own {
                    from.clock
                } else {
                    regroup_clock(n)
                },
                own: from.own,
            })
        }
        Regroup::Out => {
            let c = there(named).unwrap();
            match seen.len() {
                1 => Does::Leaves(c.id, c.place.unwrap()),
                _ => Does::Removes(c.id),
            }
        }
    }
}

fn regroup_run(does: &Does, on: &mut Vec<Copy>) {
    match does {
        Does::Nothing => (),
        Does::Goes(id, n) => {
            if let Some(c) = on.iter_mut().find(|c| c.id == *id) {
                c.place = Some(n);
                if !c.own {
                    c.clock = regroup_clock(n);
                }
            }
        }
        Does::Makes(c) => on.push(c.clone()),
        // taken out of a group, one without a clock of its own is on `main`
        Does::Leaves(id, from) => {
            let here = |c: &&mut Copy| c.id == *id && c.place == Some(from);
            if let Some(c) = on.iter_mut().find(here) {
                c.place = None;
                if !c.own {
                    c.clock = "main";
                }
            }
        }
        Does::Removes(id) => on.retain(|c| c.id != *id),
    }
}

// types the lines, runs them all, and checks that `sn` is in the groups they
// put it in, whatever order they ran in
fn regroup_play(grouped: bool, sn: Sn, lines: &[(Regroup, When)]) {
    let mut g = regroup_session(grouped, sn);
    let faders = ["snare", "tom", "lead"];
    if lines.iter().any(|l| l.1 == When::Cut) {
        g.say("start lead");
    }
    let (place, clock) = match grouped {
        true => (Some("g0"), "c"),
        false => (None, "main"),
    };
    let mut now = vec![Copy {
        id: 0,
        place,
        clock: if sn == Sn::OnD { "d" } else { clock },
        own: sn == Sn::OnD,
    }];
    // as the lines typed so far will leave it, and what runs, by tick
    let mut plan = now.clone();
    let mut runs: Vec<(usize, Does)> = Vec::new();
    let mut last = place;
    for (i, &(op, when)) in lines.iter().enumerate() {
        let seen = if when == When::Now { &now } else { &plan };
        // typed now while only a waiting line has grouped `sn`: it isn't in
        // the group yet, so there is nothing to take it out of
        if op == Regroup::Out && seen.iter().all(|c| c.place.is_none()) {
            let path = last.map_or("sn".into(), |n| format!("{n}.sn"));
            for line in ["ungroup sn".into(), format!("ungroup {path}")] {
                let (mut tx, _rx) = cmd_queue(16);
                let said = g.cp.submit(&line, &mut tx).expect_err(&line).to_string();
                let codes = ["E301", "E304", "E402"];
                assert!(codes.iter().any(|c| said.contains(c)), "{said}");
            }
            continue;
        }
        let named = regroup_type(&mut g, op, when, faders[i], last);
        let does = regroup_does(op, named, seen, i + 1);
        regroup_run(&does, &mut plan);
        match when {
            When::Wait(t) => runs.push((t, does)),
            When::Now => regroup_run(&does, &mut now),
            When::Cut => (),
        }
        last = match op {
            Regroup::New(n) | Regroup::Join(n) => Some(n),
            Regroup::Out => None,
        };
    }
    render(&mut g.c, 1, 500);
    for (i, _) in lines.iter().enumerate().filter(|(_, l)| l.1 == When::Cut) {
        g.say(&format!("{} gain=0.5", faders[i]));
    }
    let warned = g.finish();
    // (as the prompt does all the time: clocks that lines run out of order left
    // wrong are put right)
    let (mut tx, mut rx) = cmd_queue(64);
    g.cp.pump(&mut tx);
    while let Some(cmd) = rx.try_pop() {
        g.c.apply(cmd);
    }
    runs.sort_by_key(|r| r.0);
    for (_, does) in &runs {
        regroup_run(does, &mut now);
    }
    if lines.iter().all(|l| l.1 != When::Cut) {
        // an ungroup may name a group that isn't made yet when it is due;
        // no line that groups `sn` is dropped
        let dropped = |w: &&String| w.contains("W103") && !w.contains("then ungroup");
        assert!(!warned.iter().any(|w| dropped(&w)), "{warned:?}");
    }
    regroup_agree(&g, "all ran");
    let s = &g.cp.engine_state;
    let mut found = Vec::new();
    // (one in no group gives way to one in a group: `sn_`)
    for v in s
        .voices
        .values()
        .filter(|v| v.name.starts_with("sn") && v.name != "snare")
    {
        let group = v.group.map(|id| s.groups[&id].name.clone());
        found.push((group, v.tempo));
        if sn == Sn::WithSeq {
            let of = |p: &&ProcRepr| p.name == "s" && p.owner == ProcOwner::Voice(v.id);
            let seq = s.procs.values().find(of).unwrap();
            assert_eq!(seq.tempo, v.tempo, "the seq's clock");
        }
    }
    let mut want: Vec<_> = (now.iter())
        .map(|c| (c.place.map(String::from), ctx(&g.cp, c.clock)))
        .collect();
    found.sort();
    want.sort();
    assert_eq!(found, want, "where sn is, and its clock; {warned:?}");
    for (member, group) in [("x0", "g0"), ("x1", "g1"), ("x2", "g2")] {
        assert_eq!(regroup_path(&g, member), format!("{group}.{member}"));
    }
    regroup_afterwards(&mut g, "afterwards");
}

#[test]
fn regroup_two_lines_in_every_order() {
    use Regroup::{Join, New, Out};
    let ops = [(New("n"), New("m")), (Join("g1"), Join("g2")), (Out, Out)];
    let mut rows = Vec::new();
    for grouped in [true, false] {
        for first in [ops[0].0, ops[1].0, ops[2].0] {
            for second in [ops[0].1, ops[1].1, ops[2].1] {
                // nothing names a voice that is in no group to take it out
                let start = grouped || first != Out;
                if !start || (first == Out && second == Out) {
                    continue;
                }
                for (a, b) in [
                    (When::Wait(2), When::Wait(4)),
                    (When::Wait(4), When::Wait(2)),
                    (When::Now, When::Wait(2)),
                    (When::Wait(2), When::Now),
                ] {
                    rows.push((grouped, [(first, a), (second, b)]));
                }
            }
        }
    }
    sweep_rows(&rows, |(grouped, lines)| {
        regroup_play(*grouped, Sn::Follows, lines);
    });
}

#[test]
fn regroup_three_lines_in_every_order() {
    use Regroup::{Join, New, Out};
    let threes = [
        [Join("g1"), Join("g2"), Out],
        [Join("g1"), New("n"), Out],
        [New("n"), New("m"), Join("g2")],
        [Join("g1"), Out, Join("g2")],
        [Out, Join("g1"), New("n")],
    ];
    let mut rows = Vec::new();
    for ops in threes {
        for order in room_orders(3) {
            let lines: Vec<_> = (0..3)
                .map(|i| (ops[i], When::Wait(2 * order[i] + 2)))
                .collect();
            rows.push(lines);
        }
    }
    sweep_rows(&rows, |lines| regroup_play(true, Sn::Follows, lines));
}

#[test]
fn regroup_clocks_follow_the_group_unless_the_voice_has_its_own() {
    use Regroup::{Join, New, Out};
    #[rustfmt::skip]
    let pairs = [
        (Join("g1"), Join("g2")),
        (New("n"), Join("g2")),
        (Join("g2"), New("n")),
        (Join("g1"), Out),
    ];
    let mut rows = Vec::new();
    for sn in [Sn::OnD, Sn::WithSeq] {
        for (first, second) in pairs {
            for (a, b) in [(2, 4), (4, 2)] {
                rows.push((sn, [(first, When::Wait(a)), (second, When::Wait(b))]));
            }
        }
    }
    sweep_rows(&rows, |(sn, lines)| regroup_play(true, *sn, lines));
}

#[test]
fn regroup_a_dropped_line_changes_nothing() {
    use Regroup::{Join, New, Out};
    let threes = [
        [Join("g1"), Join("g2"), Out],
        [New("n"), Join("g2"), Join("g1")],
        [Out, New("n"), Join("g2")],
    ];
    let mut rows = Vec::new();
    for grouped in [true, false] {
        for ops in threes {
            if !grouped && ops[0] == Out {
                continue;
            }
            let lines = |cut: &dyn Fn(usize) -> bool, ticks: [usize; 3]| -> Vec<_> {
                (0..3)
                    .map(|i| match cut(i) {
                        true => (ops[i], When::Cut),
                        false => (ops[i], When::Wait(ticks[i])),
                    })
                    .collect()
            };
            // the cut line is due at tick 4: the others run after it, around
            // it, or before it
            for ticks in [[6, 7, 8], [2, 6, 7], [1, 2, 3], [8, 7, 6]] {
                for dropped in 0..3 {
                    rows.push((grouped, lines(&|i| i == dropped, ticks)));
                }
            }
            rows.push((grouped, lines(&|_| true, [0, 0, 0])));
        }
    }
    sweep_rows(&rows, |(grouped, lines)| {
        regroup_play(*grouped, Sn::Follows, lines);
    });
}

#[test]
fn regroup_a_removed_or_dissolved_group_against_a_waiting_line() {
    // the lines, the groups `sn` is in afterwards (none: no `sn` is left), and
    // whether a line has to be dropped with W103
    // (a voice that a line puts in a second group is copied when it is typed)
    type Row<'a> = ([&'a str; 2], &'a [Option<&'a str>], bool);
    let out = "wait 4 by c then ungroup g0.sn";
    let out2 = "wait 2 by c then ungroup g0.sn";
    let join = "wait 4 by c then g1 { sn }";
    let join2 = "wait 2 by c then g1 { sn }";
    #[rustfmt::skip]
    let rows: &[Row] = &[
        ([out, "wait 2 by c then remove g0"], &[], true),
        ([out2, "wait 4 by c then remove g0"], &[None], false),
        ([join, "wait 2 by c then remove g0"], &[Some("g1")], false),
        ([join2, "wait 4 by c then remove g0"], &[Some("g1")], false),
        ([join, "wait 2 by c then remove g1"], &[Some("g0")], true),
        ([join2, "wait 4 by c then remove g1"], &[Some("g0")], false),
        ([join, "ungroup g1"], &[Some("g0")], true),
        // it would remove the one that isn't there yet
        ([join, "wait 2 by c then ungroup g1"], &[Some("g0"), Some("g1")], true),
        ([join2, "wait 4 by c then ungroup g1"], &[Some("g0")], false),
        ([out, "ungroup g0"], &[None], false),
        ([out, "wait 2 by c then ungroup g0"], &[None], false),
        ([out2, "wait 4 by c then ungroup g0"], &[None], false),
        // a `remove` typed at once takes what the engine has in the group
        ([out, "remove g0"], &[], true),
        ([join, "remove g0"], &[Some("g1")], false),
        ([join, "remove g1"], &[Some("g0")], true),
        ([out, "remove g1"], &[None], false),
    ];
    sweep_rows(rows, |(lines, place, dropped)| {
        let mut g = regroup_session(true, Sn::Follows);
        for line in lines {
            g.say(line);
        }
        let warned = g.finish();
        regroup_agree(&g, "all ran");
        if *dropped {
            assert!(warned.iter().any(|w| w.contains("W103")), "{warned:?}");
        }
        let s = &g.cp.engine_state;
        let found = s.voices.values().filter(|v| v.name == "sn");
        let found: Vec<_> = found
            .map(|v| v.group.map(|id| s.groups[&id].name.as_str()))
            .collect();
        assert_eq!(found, *place, "{warned:?}");
        if !place.is_empty() {
            regroup_afterwards(&mut g, "afterwards");
        }
    });
}

// ---- ASRUN (REQ-161): a waiting line's edits enter the mirror when it runs ----

// `sweep_rows` on several threads, to keep these tests short
fn asrun_rows<T: std::fmt::Debug + Sync>(rows: &[T], row: impl Fn(&T) + Sync) {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let row = &row;
    let failed: Vec<String> = std::thread::scope(|s| {
        let parts: Vec<_> = rows
            .chunks(rows.len().div_ceil(threads).max(1))
            .map(|part| {
                s.spawn(move || {
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        sweep_rows(part, |r| row(r))
                    }))
                })
            })
            .collect();
        let failed = parts.into_iter().filter_map(|p| p.join().unwrap().err());
        failed
            .map(|e| e.downcast_ref::<String>().cloned().unwrap_or_default())
            .collect()
    });
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

const ASRUN_SETUP: &[&str] = &[
    "clock d 500f",
    "start d",
    "clock e 400f",
    "start e",
    "clock q 100b",
    "voice sn from \"kick\" on c",
    "group g on c { sn }",
    "voice lo from \"hat\" on c",
    "tuning t19 edo=19",
    "kick { seq s 1 3 }",
    "kick { lfo w to=pan freq=1 depth=0.1 }",
    "kick { env e to=gain attack=2ms }",
    "kick { filter f cutoff=500 }",
    "voice organ on c { wave s0 }",
];

// compare only what has no glide going: the mirror holds a glide's target
fn asrun_agree(g: &Ghost, at: &str) {
    use crate::audio_processing::commands::{ClockRun, VoiceSrc};
    use crate::audio_processing::dsc_time::dsc_time::TempoState;
    use crate::audio_processing::processes::{LfoTarget, Process};
    regroup_agree(g, at);
    let s = &g.cp.engine_state;
    for (id, m) in &s.voices {
        if s.is_pending(AnyId::Voice(*id)) {
            continue;
        }
        let e = g.c.voices.get(id.index()).unwrap();
        let n = &m.name;
        for p in VoiceParam::ALL {
            let random = s.rnds.values().any(|r| {
                let it = matches!(r.target, LfoTarget::Voice(q) if q == p);
                it && r.owner == ProcOwner::Voice(*id)
            });
            if random {
                continue;
            }
            let (want, got) = (m.params[p.index()], e.state.get_param(p));
            assert_eq!(got, want, "{n} {p:?}: {at}");
        }
        assert_eq!(e.state.tuning, m.tuning, "{n} tuning: {at}");
        assert_eq!(e.state.active, m.active, "{n} active: {at}");
        assert_eq!(e.state.loop_mode(), m.loop_mode, "{n} loop: {at}");
        if let VoiceSrc::Track(t) = m.source {
            let track = s.tracks.values().find(|r| r.id == t).unwrap();
            assert!(track.samples[..] == e.track()[..], "{n} source: {at}");
        }
        for f in &m.fx {
            for (i, want) in f.params.iter().enumerate() {
                if let Some(got) = e.fx.base(f.id, i as u8) {
                    assert_eq!(got, *want, "{n}.{} #{i}: {at}", f.name);
                }
            }
        }
        for w in &m.waves {
            for (i, want) in w.params.iter().enumerate() {
                if let Some(got) = e.waves.base(w.id, i as u8) {
                    assert_eq!(got, *want, "{n}.{} #{i}: {at}", w.name);
                }
            }
        }
    }
    for (id, m) in &s.groups {
        if s.is_pending(AnyId::Group(*id)) {
            continue;
        }
        let e = g.c.groups.get(id.index()).unwrap();
        let n = &m.name;
        assert_eq!(e.state.gain, m.gain, "{n} gain: {at}");
        assert_eq!(e.state.active, m.active, "{n} active: {at}");
    }
    for (id, m) in &s.tempos {
        if s.is_pending(AnyId::Tempo(*id)) {
            continue;
        }
        let e = &g.c.tempos.get(id.index()).unwrap().state;
        let want = TempoState::new(m.unit, m.interval).interval;
        assert_eq!(e.interval, want, "rate of clock {id:?}: {at}");
        // an own clock runs while its owner plays; only a named one is told
        if m.owner == TempoOwner::Context {
            let want = m.run == ClockRun::Running;
            assert_eq!(e.active, want, "clock {id:?} running: {at}");
        }
    }
    for (id, m) in &s.procs {
        if s.is_pending(AnyId::Proc(*id)) {
            continue;
        }
        let e = g.c.procs.get(id.index()).unwrap();
        let n = &m.name;
        if let Process::Seq(seq) = &e.process {
            let seq = &seq.state;
            assert_eq!(seq.active, m.enabled, "{n} enabled: {at}");
            assert_eq!(seq.period, m.seq.period as usize, "{n} period: {at}");
            let steps: Vec<f32> = m.seq.steps.iter().map(|s| s.at).collect();
            assert_eq!(seq.steps, steps, "{n} steps: {at}");
            let feel: Vec<f32> = seq.feel.iter().map(|r| r.value).collect();
            assert_eq!(feel, m.seq.feel, "{n} feel: {at}");
        }
    }
}

// `state`, without what it says about running scripts
fn asrun_state(g: &mut Ghost) -> String {
    let text = say(&mut g.cp, &mut g.c, "state");
    let kept: Vec<&str> = text.lines().filter(|l| !l.starts_with('#')).collect();
    kept.join("\n")
}

fn asrun_new(more: &[&str]) -> Ghost {
    let mut all = ASRUN_SETUP.to_vec();
    all.extend(more);
    Ghost::new(&all)
}

// `state` of a session where `lines` were typed with nothing waiting
fn asrun_ref(more: &[&str], lines: &[&str]) -> String {
    let mut g = asrun_new(more);
    for l in lines {
        g.asrun_type(l);
        g.sweep_heard(2000);
    }
    asrun_state(&mut g)
}

impl Ghost {
    // a typed line: what it printed, and how many commands it sent
    fn asrun_type(&mut self, line: &str) -> (String, usize) {
        let (mut tx, mut rx) = cmd_queue(64);
        let text = self.cp.submit(line, &mut tx);
        let text = text.unwrap_or_else(|e| panic!("{line}: {e}"));
        let mut sent = 0;
        while let Some(cmd) = rx.try_pop() {
            self.c.apply(cmd);
            sent += 1;
        }
        let text = text.unwrap_or_default();
        self.printed.push(text.clone());
        (text, sent)
    }

    fn asrun_refused(&mut self, line: &str) -> String {
        let (mut tx, _rx) = cmd_queue(64);
        match self.cp.submit(line, &mut tx) {
            Err(e) => e.to_string(),
            Ok(t) => panic!("'{line}' was accepted: {t:?}"),
        }
    }

    // types `line`, which must send something and not be W101
    fn asrun_heard(&mut self, line: &str) {
        let (text, sent) = self.asrun_type(line);
        // a group's period lives in the mirror only: nothing to send
        let sends = line != "g in 3";
        assert!(
            !text.contains("W101") && (sent > 0 || !sends),
            "'{line}': {text:?}"
        );
    }
}

// (more setup, the edit)
const ASRUN_EDITS: &[(&[&str], &str)] = &[
    (&[], "kick gain=0.3"),
    (&[], "kick pan=-0.5"),
    (&[], "kick pitch=7st"),
    (&[], "kick in 3"),
    (&[], "kick from \"hat\""),
    (&[], "lo on d"),
    (&[], "kick tuning=t19"),
    (&[], "kick loop=forward"),
    (&[], "kick gain=0.3 over 1b"),
    (&[], "kick gain=(roll(0.1, 0.2) every note)"),
    (&[], "g gain=0.3"),
    (&[], "g in 3"),
    (&[], "g on d"),
    (&[], "g tuning=t19"),
    (&[], "clock d 250f"),
    (&[], "start lo"),
    (&[], "stop kick"),
    (&[], "start g"),
    (&["start g"], "stop g"),
    (&[], "start q"),
    (&[], "stop d"),
    (&[], "stop kick.s"),
    (&["stop kick.s"], "start kick.s"),
    (&[], "stop kick.w"),
    (&["stop kick.w"], "start kick.w"),
    (&[], "kick.s 2 4"),
    (&[], "kick.s chance=50"),
    (&[], "kick.s early=0.02"),
    (&[], "kick.s late=0.03"),
    (&[], "kick.s on d"),
    (&[], "kick.w depth=0.4"),
    (&[], "kick.e attack=9ms"),
    (&[], "kick.f cutoff=900"),
    (&[], "organ.s0 gain=0.5"),
    (&[], "group g { lo }"),
    (&[], "ungroup g.sn"),
];

#[test]
fn asrun_an_edit_shows_when_its_line_runs() {
    asrun_rows(ASRUN_EDITS, |&(more, edit)| {
        let mut g = asrun_new(more);
        let before = asrun_state(&mut g);
        g.asrun_type(&format!("wait 4 by c then {edit}"));
        g.sweep_heard(1000);
        assert_eq!(asrun_state(&mut g), before, "while it waits");
        g.sweep_heard(10_000);
        g.sweep_waiting(0);
        assert_eq!(asrun_state(&mut g), asrun_ref(more, &[edit]), "after");
        asrun_agree(&g, edit);
    });
}

#[test]
fn asrun_a_dropped_edit_never_shows_and_can_be_typed_again() {
    asrun_rows(ASRUN_EDITS, |&(more, edit)| {
        let mut g = asrun_new(more);
        let before = asrun_state(&mut g);
        g.asrun_type(&format!("snare gain=0 over 4b thenif {edit}"));
        g.sweep_heard(100);
        g.asrun_type("snare gain=1");
        g.sweep_heard(10_000);
        g.sweep_waiting(0);
        assert_eq!(asrun_state(&mut g), before, "after the drop");
        asrun_agree(&g, "dropped");
        g.asrun_heard(edit);
        g.sweep_heard(10_000);
        assert_eq!(asrun_state(&mut g), asrun_ref(more, &[edit]), "typed again");
        asrun_agree(&g, "typed again");
    });
}

#[test]
fn asrun_a_cancelled_scripts_edit_never_shows_and_can_be_typed_again() {
    let dir = std::env::temp_dir().join(format!("dsc-asrun-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let rows: Vec<(usize, &(&[&str], &str))> = ASRUN_EDITS.iter().enumerate().collect();
    asrun_rows(&rows, |&(i, &(more, edit))| {
        let mut g = asrun_new(more);
        let before = asrun_state(&mut g);
        let text = format!("wait 4 by c\n{edit}\n");
        std::fs::write(dir.join(format!("x{i}.dsc")), text).unwrap();
        g.cp.set_sources_dir(dir.clone());
        g.asrun_type(&format!("source x{i}"));
        g.sweep_heard(1000);
        assert_eq!(asrun_state(&mut g), before, "while it waits");
        g.asrun_type(&format!("source x{i} stop"));
        g.sweep_heard(10_000);
        assert_eq!(asrun_state(&mut g), before, "cancelled");
        asrun_agree(&g, "cancelled");
        g.asrun_heard(edit);
        g.sweep_heard(10_000);
        assert_eq!(asrun_state(&mut g), asrun_ref(more, &[edit]), "typed again");
        asrun_agree(&g, "typed again");
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn asrun_an_edit_a_waiting_line_will_make_is_heard_when_typed() {
    // a waiting `every note` makes an object, so a typed one keeps E411 (open)
    let made = |e: &&(&[&str], &str)| !e.1.contains("roll");
    let rows: Vec<_> = ASRUN_EDITS.iter().filter(made).collect();
    asrun_rows(&rows, |&&(more, edit)| {
        let mut g = asrun_new(more);
        g.asrun_type(&format!("wait 8 by c then {edit}"));
        g.asrun_heard(edit);
        g.sweep_heard(2000);
        assert_eq!(asrun_state(&mut g), asrun_ref(more, &[edit]), "typed");
        asrun_agree(&g, "typed");
        g.sweep_heard(10_000);
        assert_eq!(asrun_state(&mut g), asrun_ref(more, &[edit]), "after");
        asrun_agree(&g, "after");
    });
}

// three values of one setting
const ASRUN_SAME: &[[&str; 3]] = &[
    ["kick gain=0.3", "kick gain=0.5", "kick gain=0.7"],
    ["kick pan=-0.5", "kick pan=0.5", "kick pan=1"],
    ["kick in 3", "kick in 5", "kick in 6"],
    [
        "kick from \"hat\"",
        "kick from \"kick\"",
        "kick from \"hat\"",
    ],
    ["lo on d", "lo on e", "lo on main"],
    ["g gain=0.3", "g gain=0.5", "g gain=0.7"],
    ["g on d", "g on e", "g on main"],
    ["clock d 250f", "clock d 300f", "clock d 350f"],
    ["kick.s 2", "kick.s 3", "kick.s 4"],
    ["kick.s chance=30", "kick.s chance=50", "kick.s chance=70"],
    ["kick.w depth=0.2", "kick.w depth=0.3", "kick.w depth=0.4"],
    [
        "kick.e attack=5ms",
        "kick.e attack=7ms",
        "kick.e attack=9ms",
    ],
    [
        "kick.f cutoff=700",
        "kick.f cutoff=800",
        "kick.f cutoff=900",
    ],
    [
        "organ.s0 gain=0.3",
        "organ.s0 gain=0.5",
        "organ.s0 gain=0.7",
    ],
];

// every firing order of two waiting lines, with a third typed before them,
// between them or after them, and of three waiting lines
#[test]
fn asrun_the_line_that_ran_last_shows() {
    let mut rows = Vec::new();
    for (s, lines) in ASRUN_SAME.iter().enumerate() {
        let mut all = Vec::new();
        for order in room_orders(3) {
            all.push((s, order.clone(), None));
        }
        for waits in [[0, 1], [1, 0]] {
            for typed in 0..3 {
                all.push((s, waits.to_vec(), Some(typed)));
            }
        }
        // every order for a voice, a group's clock and a seq; four for the
        // rest, so that it doesn't take long
        if !["kick gain=0.3", "g on d", "kick.s 2"].contains(&lines[0]) {
            let few = [1, 4, 7, 11];
            all = few.iter().map(|i| all[*i].clone()).collect();
        }
        // there are two tracks: typed first, lines[2] makes the waiting
        // lines[0] W101 (a known limit)
        let two_tracks = lines[0] == lines[2];
        all.retain(|r| !(two_tracks && r.1 == [1, 0] && r.2 == Some(0)));
        rows.extend(all);
    }
    asrun_rows(&rows, |(s, order, typed)| {
        let lines = ASRUN_SAME[*s];
        let mut g = asrun_new(&[]);
        // `order[i]`: when line i runs; the typed line is the third value
        for (i, n) in order.iter().enumerate() {
            if *typed == Some(i) {
                g.asrun_type(lines[2]);
            }
            g.asrun_type(&format!("wait {} by c then {}", 2 + 2 * n, lines[i]));
        }
        if *typed == Some(2) {
            g.asrun_type(lines[2]);
        }
        for step in 0..7 {
            g.sweep_heard(1000);
            asrun_agree(&g, &format!("{step}"));
        }
        g.sweep_waiting(0);
        let last = (0..order.len()).max_by_key(|i| order[*i]).unwrap();
        assert_eq!(asrun_state(&mut g), asrun_ref(&[], &[lines[last]]));
    });
}

#[test]
fn asrun_two_settings_of_one_object_both_stay() {
    let pairs: &[[&str; 2]] = &[
        ["kick gain=0.3", "kick pan=-0.5"],
        ["kick.s 2 4", "kick.s chance=50"],
        ["kick.s early=0.02", "kick.s late=0.03"],
        ["kick.w depth=0.4", "kick.w offset=0.1"],
        ["kick.e attack=9ms", "kick.e decay=50ms"],
        ["kick.f cutoff=900", "kick.f q=2"],
        ["organ.s0 gain=0.5", "organ.s0 ratio=2"],
        ["g gain=0.3", "g in 3"],
    ];
    let rows: Vec<([&str; 2], bool)> = pairs
        .iter()
        .flat_map(|p| [(*p, false), (*p, true)])
        .collect();
    asrun_rows(&rows, |&([a, b], swapped)| {
        let (a, b) = if swapped { (b, a) } else { (a, b) };
        let mut g = asrun_new(&[]);
        g.asrun_type(&format!("wait 4 by c then {b}"));
        g.asrun_type(&format!("wait 2 by c then {a}"));
        g.sweep_heard(2500);
        assert_eq!(asrun_state(&mut g), asrun_ref(&[], &[a]), "one ran");
        asrun_agree(&g, "one ran");
        g.sweep_heard(10_000);
        assert_eq!(asrun_state(&mut g), asrun_ref(&[], &[a, b]), "both ran");
        asrun_agree(&g, "both ran");
    });
}

// a waiting line is lowered against what those before it will leave; a typed
// one against what plays now
#[test]
fn asrun_later_waiting_lines_build_on_earlier_ones() {
    let rows: &[[&str; 2]] = &[
        ["kick on d", "kick { seq n 1 }"],
        ["kick { seq n 1 }", "kick.n 2 3"],
        ["voice z from \"kick\" on c", "z gain=0.3"],
        ["g on d", "group g { lo }"],
        ["kick from \"hat\"", "kick gain=0.3"],
    ];
    asrun_rows(rows, |&[first, then]| {
        let mut g = asrun_new(&[]);
        g.asrun_type(&format!("wait 2 by c then {first}"));
        g.asrun_type(&format!("wait 4 by c then {then}"));
        g.sweep_heard(10_000);
        g.sweep_waiting(0);
        assert_eq!(asrun_state(&mut g), asrun_ref(&[], &[first, then]));
        asrun_agree(&g, then);
    });
    let mut g = asrun_new(&[]);
    g.asrun_type("wait 4 by c then kick on d");
    g.asrun_type("kick { seq n 1 }");
    let c = ctx(&g.cp, "c");
    let seqs = &g.cp.engine_state.procs;
    let n = seqs.values().find(|p| p.name.ends_with('n')).unwrap();
    assert_eq!(n.tempo, c, "typed: on the clock kick has now");
}

#[test]
fn asrun_a_waiting_start_counts_for_later_glides_until_dropped() {
    let glide = "clock q 200b over 4";
    let mut g = asrun_new(&[]);
    assert!(g.asrun_refused(glide).contains("E409"));
    g.asrun_type("wait 2 by c then start q");
    g.asrun_type(&format!("wait 4 by c then {glide}"));
    g.asrun_type(glide);

    let mut g = asrun_new(&[]);
    g.asrun_type("snare gain=0 over 4b thenif start q");
    g.asrun_type("snare gain=1");
    g.sweep_heard(10_000);
    let said = g.asrun_refused(glide);
    assert!(said.contains("E409"), "{said}");
    asrun_agree(&g, "dropped");
}

#[test]
fn asrun_a_script_builds_on_its_own_segments() {
    let dir = std::env::temp_dir().join(format!("dsc-asrun-s-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let text = "wait 2 by c\nkick on d\nkick gain=0.3\nwait 2 by c\nkick { seq n 1 }\n\
                kick gain=0.7\nwait 2 by c\nkick.n 2 3\n";
    std::fs::write(dir.join("y.dsc"), text).unwrap();
    let mut g = asrun_new(&[]);
    let before = asrun_state(&mut g);
    g.cp.set_sources_dir(dir.clone());
    g.asrun_type("source y");
    assert_eq!(asrun_state(&mut g), before, "nothing has run");
    let (mut tx, mut rx) = cmd_queue(64);
    for step in 0..20 {
        g.sweep_heard(500);
        g.printed.extend(g.cp.pump(&mut tx));
        while let Some(cmd) = rx.try_pop() {
            g.c.apply(cmd);
        }
        asrun_agree(&g, &format!("{step}"));
    }
    let lines = [
        "kick on d",
        "kick { seq n 1 }",
        "kick gain=0.7",
        "kick.n 2 3",
    ];
    assert_eq!(asrun_state(&mut g), asrun_ref(&[], &lines));
    let _ = std::fs::remove_dir_all(dir);
}

// what plays now decides whether a clock can go
#[test]
fn asrun_a_clock_is_judged_by_who_is_on_it_now() {
    let mut g = asrun_new(&["lo on e", "kick on d"]);
    g.asrun_type("wait 4 by c then kick on c");
    let said = g.asrun_refused("remove d");
    assert!(said.contains("E407"), "{said}");
    assert_eq!(
        g.c.voices
            .get(vid(&g.cp, "kick").index())
            .unwrap()
            .state
            .tempo,
        ctx(&g.cp, "d")
    );
    asrun_agree(&g, "refused");
    g.sweep_heard(10_000);
    g.asrun_type("remove d");
    asrun_agree(&g, "removed afterwards");

    let mut g = asrun_new(&[]);
    g.asrun_type("wait 4 by c then kick on d");
    g.asrun_type("remove d");
    g.sweep_heard(10_000);
    let said = g.sweep_warnings();
    assert_eq!(
        said.iter().filter(|w| w.contains("W103")).count(),
        1,
        "{said:?}"
    );
    let kick = g.c.voices.get(vid(&g.cp, "kick").index()).unwrap();
    assert_eq!(kick.state.tempo, ctx(&g.cp, "c"));
    asrun_agree(&g, "dropped");
}

#[test]
fn asrun_a_track_is_judged_by_who_plays_it_now() {
    // only `organ` is left without a track; `lo` and `kick` swap
    let more = &["remove lo", "kick.s 1", "kick from \"hat\""];
    let mut g = asrun_new(more);
    g.asrun_type("remove sn");
    g.asrun_type("remove snare");
    g.asrun_type("remove lead");
    // nothing plays "kick" now
    g.asrun_type("wait 4 by c then kick from \"kick\"");
    g.asrun_type("remove \"kick\"");
    g.sweep_heard(10_000);
    let said = g.sweep_warnings();
    assert!(said.iter().any(|w| w.contains("W103")), "{said:?}");
    asrun_agree(&g, "dropped");

    let mut g = asrun_new(&["remove lo", "remove sn", "remove snare"]);
    g.asrun_type("remove lead");
    g.asrun_type("wait 4 by c then kick from \"hat\"");
    g.asrun_refused("remove \"kick\"");
    asrun_agree(&g, "refused");
}

// random lines, waiting or cut or typed, over groups, clocks and values;
// whenever a line can have run, the mirror is the engine. Differences in the
// order of a group's members are a known limit (not compared).
#[test]
fn asrun_random_lines_leave_the_mirror_as_the_engine() {
    const MOVES: &[&str] = &[
        "group g1 { sn }",
        "group g2 { sn }",
        "ungroup g1.sn",
        "ungroup g2.sn",
        "group g3 on d { sn }",
        "group g4 on c { sn and hh }",
        "group g1 { hh }",
        "ungroup g1",
        "remove g2",
        "sn on d",
        "sn on main",
        "group g2 { hh }",
        "remove g1",
        "ungroup g2",
        "sn gain=0.2",
        "sn gain=0.7",
        "sn pan=-1",
        "sn pitch=3st",
        "g1 gain=0.4",
        "g1 gain=1",
        "g2 on c",
        "clock d 150b",
        "clock d 100b",
        "stop d",
        "start d",
        "start sn",
        "stop sn",
        "hh from \"kick\"",
        "hh from \"hat\"",
        "sn.beat 2 4",
        "sn.beat chance=50",
        "sn.w depth=0.4",
        "stop sn.beat",
        "start sn.beat",
    ];
    const SETUPS: &[[&str; 2]] = &[
        ["group g1 on c { tom }", "group g2 on d { kick }"],
        ["group g1 on c { tom and sn }", "group g2 on d { kick }"],
        ["group g1 { tom and sn }", "group g2 on d { kick and hh }"],
        ["group g1 on 90b { tom and sn }", "group g2 on 70b { kick }"],
    ];
    // one case: its failure, if it has one, with its size
    let case = |case: u64| -> Option<(usize, String, String)> {
        let mut x = (case + 1).wrapping_mul(0x9E3779B97F4A7C15);
        let mut r = |n: u64| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 11) % n
        };
        let setup = SETUPS[r(4) as usize];
        let lines: Vec<(String, usize)> = (0..2 + r(3))
            .map(|_| {
                let m = MOVES[r(MOVES.len() as u64) as usize];
                let line = match r(7) {
                    0 => m.to_string(),
                    1 => format!("lead gain=0 over {}b thenif {m}", 1 + r(6)),
                    2 => "lead gain=1".into(),
                    k => format!("wait {} by c then {m}", (k - 2) + r(3)),
                };
                (line, (r(3) * 700) as usize + 2)
            })
            .collect();
        let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut all = vec![
                "clock d 100b",
                "start d",
                "voice sn from \"kick\"",
                "voice hh from \"hat\"",
                "sn { seq beat 1 3 }",
                "sn { lfo w to=pan freq=1 depth=0.1 }",
            ];
            all.extend(setup);
            let mut g = Ghost::new(&all);
            for (line, wait) in &lines {
                let (mut tx, mut rx) = cmd_queue(64);
                if let Ok(text) = g.cp.submit(line, &mut tx) {
                    g.printed.push(text.unwrap_or_default());
                }
                while let Some(cmd) = rx.try_pop() {
                    g.c.apply(cmd);
                }
                g.sweep_heard(*wait);
            }
            g.sweep_heard(10_000);
            g.sweep_waiting(0);
            asrun_agree(&g, "");
            let (mut tx, mut rx) = cmd_queue(64);
            g.printed.extend(g.cp.pump(&mut tx));
            while let Some(cmd) = rx.try_pop() {
                g.c.apply(cmd);
            }
            g.sweep_heard(2);
            asrun_agree(&g, "after pump");
        }));
        let p = run.err()?;
        let said = p.downcast_ref::<String>().cloned();
        let said = said.or(p.downcast_ref::<&str>().map(|s| s.to_string()));
        let said = said.unwrap_or_default();
        let kind = said.lines().next().unwrap_or_default().to_string();
        let size = lines.len() * 1000 + lines.iter().map(|l| l.0.len()).sum::<usize>();
        let text = format!("case {case}: {setup:?} {lines:?}\n{said}");
        Some((size, kind, text))
    };
    const CASES: u64 = 400;
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get() as u64);
    let case = &case;
    let failed: Vec<(usize, String, String)> = std::thread::scope(|s| {
        let parts: Vec<_> = (0..threads)
            .map(|t| {
                let mine = (t..CASES).step_by(threads as usize);
                s.spawn(move || mine.filter_map(case).collect::<Vec<_>>())
            })
            .collect();
        parts.into_iter().flat_map(|p| p.join().unwrap()).collect()
    });
    std::panic::set_hook(hook);
    let kinds: std::collections::BTreeSet<&str> = failed.iter().map(|f| f.1.as_str()).collect();
    let shortest = failed.iter().min_by_key(|f| (f.0, &f.2));
    assert!(
        failed.is_empty(),
        "{} of {CASES} sequences differ, {} ways; the shortest:\n{}",
        failed.len(),
        kinds.len(),
        shortest.map_or("", |f| f.2.as_str())
    );
}

impl Ghost {
    // `frames` of the REPL: the engine renders, the mirror hears of it, and
    // what it then owes is sent (a running script's next part too)
    fn asrun_pumped(&mut self, frames: usize) {
        let (mut tx, mut rx) = cmd_queue(64);
        for _ in 0..frames.div_ceil(500) {
            self.sweep_heard(500);
            self.printed.extend(self.cp.pump(&mut tx));
            while let Some(cmd) = rx.try_pop() {
                self.c.apply(cmd);
            }
        }
    }

    // the engine's shifters for `name` do for `choir` voices at `window`
    fn asrun_shifters(&self, name: &str, choir: usize, window: usize, at: &str) {
        let v = self.c.voices.get(vid(&self.cp, name).index()).unwrap();
        let built = v.shifters.as_deref();
        let built = built.unwrap_or_else(|| panic!("{at}: {name} has no shifters"));
        assert_eq!((built.channels(), built.window()), (1, window), "{at}");
        let n = built.instances();
        assert!(n >= choir, "{at}: {n} instances for a choir of {choir}");
    }
}

#[test]
fn asrun_a_scripts_end_that_waits_stops_when_it_runs() {
    let dir = std::env::temp_dir().join(format!("dsc-asrun-e-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let rows: &[(usize, &str)] = &[
        (0, "wait 2 by c\nend"),
        (1, "snare gain=0 over 2b then end"),
        (2, "snare gain=0 over 2b thenif end"),
    ];
    asrun_rows(rows, |&(i, end)| {
        let text = format!("start q\nstart lo\n{end}\n");
        std::fs::write(dir.join(format!("y{i}.dsc")), text).unwrap();
        let mut g = asrun_new(&[]);
        g.cp.set_sources_dir(dir.clone());
        g.asrun_type(&format!("source y{i}"));
        g.asrun_pumped(200_000);
        g.sweep_waiting(0);
        let lo = g.c.voices.get(vid(&g.cp, "lo").index()).unwrap();
        assert!(!lo.state.active, "lo still plays");
        let q = g.c.tempos.get(ctx(&g.cp, "q").index()).unwrap();
        assert!(!q.state.active, "q still runs");
        asrun_agree(&g, "ended");
        let said = g.asrun_refused("clock q 200b over 4");
        assert!(said.contains("E409"), "{said}");
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn asrun_removing_a_buffer_or_a_track_cannot_wait() {
    // no voice plays "kick" after these
    let unplayed = &["remove kick", "remove sn", "remove snare", "remove lead"];
    let buffer = &["buffer b1 length=1s"];
    let rows: &[(&[&str], &str)] = &[
        (buffer, "remove b1"),
        (buffer, "remove all"),
        (unplayed, "remove \"kick\""),
    ];
    asrun_rows(rows, |&(setup, line)| {
        let mut g = asrun_new(&[]);
        for l in setup {
            g.asrun_type(l);
            g.sweep_heard(10);
        }
        let said = g.asrun_refused(&format!("wait 2 by c then {line}"));
        assert!(said.contains("E410"), "{said}");
        g.sweep_waiting(0);
    });
}

#[test]
fn asrun_shifters_owed_by_a_typed_and_a_waiting_line_together() {
    const WIDE: usize = 2400; // 50ms at 48 kHz
    // (typed first, waiting, typed, choir in the end, the window changes)
    let spectral: &[&str] = &["kick shift=spectral"];
    let rows: &[(&[&str], &str, &str, usize, bool)] = &[
        (spectral, "kick pitch=2", "kick choir=3", 3, false),
        (spectral, "kick choir=3", "kick pitch=2", 3, false),
        (
            spectral,
            "kick window=50ms",
            "kick choir=3 pitch=2",
            3,
            true,
        ),
        (&[], "kick shift=spectral", "kick pitch=2", 1, false),
        (&[], "kick shift=spectral pitch=2", "kick choir=2", 2, false),
    ];
    asrun_rows(rows, |&(setup, waiting, typed, choir, widens)| {
        let mut g = asrun_new(&[]);
        for l in setup {
            g.asrun_type(l);
        }
        let now = g.cp.engine_state.voices[&vid(&g.cp, "kick")].window;
        assert_ne!(now, WIDE);
        let after = if widens { WIDE } else { now };
        g.asrun_type(&format!("wait 4 by c then {waiting}"));
        g.asrun_type(typed);
        g.sweep_heard(1000);
        g.sweep_waiting(1);
        g.asrun_shifters("kick", choir, now, "while the line waits");
        g.sweep_heard(10_000);
        g.sweep_waiting(0);
        if !widens {
            g.asrun_shifters("kick", choir, after, "ran, before pump");
        }
        g.asrun_pumped(1000);
        g.asrun_shifters("kick", choir, after, "after pump");
    });
}

#[test]
fn asrun_a_dropped_lines_shifters_are_built_again() {
    let mut g = asrun_new(&[]);
    g.asrun_type("wait 2 by c then voice z from \"kick\" on c shift=spectral");
    g.asrun_type("snare gain=0 over 8b thenif z pitch=2");
    g.asrun_pumped(3000);
    let z = vid(&g.cp, "z");
    assert!(g.c.voices.get(z.index()).is_some(), "z isn't made yet");
    g.sweep_waiting(1);
    g.asrun_type("snare gain=1");
    g.asrun_pumped(200_000);
    g.sweep_waiting(0);
    let said = g.sweep_warnings();
    assert!(said.iter().any(|w| w.contains("W105")), "{said:?}");
    g.asrun_type("z pitch=2");
    g.asrun_pumped(1000);
    let window = g.cp.engine_state.voices[&z].window;
    g.asrun_shifters("z", 1, window, "typed again");
}

// ---- settle (review): what follows a clock is on it once a waiting line ran

// clocks `c` and `d`, running, and `setup` typed
fn settle_new(setup: &[&str]) -> Ghost {
    let (cp, mut c) = session();
    let rx = rx(&mut c);
    let (printed, lead) = (Vec::new(), VoiceId(0));
    let mut g = Ghost {
        cp,
        c,
        rx,
        printed,
        lead,
    };
    let clocks = ["clock c 1000f", "start c", "clock d 100b", "start d"];
    for l in clocks.iter().chain(setup) {
        g.asrun_type(l);
        g.sweep_heard(2);
    }
    g
}

// mirror and engine agree on the clock of every voice, group and process
fn settle_agree(g: &Ghost, at: &str) {
    asrun_agree(g, at);
    for (id, r) in &g.cp.engine_state.rnds {
        let e = g.c.procs.get(id.index()).unwrap();
        assert_eq!(e.tempo, r.tempo, "clock of {}: {at}", r.param);
    }
}

// every waiting line has run and the REPL has done its part; a `pump` after
// that queues nothing
fn settle(g: &mut Ghost) {
    g.asrun_pumped(20_000);
    g.sweep_waiting(0);
    let (mut tx, mut rx) = cmd_queue(64);
    g.cp.pump(&mut tx);
    assert!(rx.try_pop().is_none(), "a second pump queued something");
    settle_agree(g, "settled");
}

// the clock the engine has the seq, lfo, env or random value `name` on
fn settle_clock_of(g: &Ghost, name: &str) -> TempoId {
    let s = &g.cp.engine_state;
    let proc = s.procs.iter().find(|p| p.1.name == name).map(|p| *p.0);
    let rnd = s.rnds.iter().find(|r| r.1.param == name).map(|r| *r.0);
    let id = proc.or(rnd).unwrap_or_else(|| panic!("no {name}"));
    g.c.procs.get(id.index()).unwrap().tempo
}

fn settle_voice_clock(g: &Ghost, voice: &str) -> TempoId {
    let id = vid(&g.cp, &regroup_path(g, voice));
    g.c.voices.get(id.index()).unwrap().state.tempo
}

#[test]
fn settle_what_is_added_goes_along_with_a_waiting_move() {
    // (what is typed while the move waits, the voice or process it adds)
    let rows: &[(&str, &str)] = &[
        ("sn { seq beat 1 3 }", "beat"),
        ("sn { lfo w to=pan freq=1 depth=0.1 }", "w"),
        ("sn { env e to=gain attack=2ms }", "e"),
        ("voice z from \"hat\" on sn", "z"),
        ("sn gain=(roll(0.2, 0.4) every 1b)", "gain"),
    ];
    asrun_rows(rows, |&(typed, added)| {
        let mut g = settle_new(&["voice sn from \"kick\" on c"]);
        g.asrun_type("wait 4 by c then sn on d");
        g.asrun_type(typed);
        settle(&mut g);
        let d = ctx(&g.cp, "d");
        assert_eq!(settle_voice_clock(&g, "sn"), d, "sn");
        match added {
            "z" => assert_eq!(settle_voice_clock(&g, "z"), d, "z"),
            _ => assert_eq!(settle_clock_of(&g, added), d, "{added}"),
        }
        g.asrun_type("remove c");
        g.sweep_heard(2);
        settle_agree(&g, "c removed");
    });
}

#[test]
fn settle_a_voice_joining_a_group_whose_move_waits_goes_along() {
    let mut g = settle_new(&[
        "voice tom from \"hat\"",
        "voice sn from \"kick\"",
        "sn { seq beat 1 3 }",
        "group g1 on c { tom }",
    ]);
    g.asrun_type("wait 4 by c then g1 on d");
    g.asrun_type("group g1 { sn }");
    settle(&mut g);
    let d = ctx(&g.cp, "d");
    assert_eq!(settle_voice_clock(&g, "sn"), d);
    assert_eq!(settle_clock_of(&g, "beat"), d);
    g.asrun_type("remove c");
    g.sweep_heard(2);
    settle_agree(&g, "c removed");
}

#[test]
fn settle_a_seq_added_on_a_voice_leaving_its_own_clock() {
    let mut g = settle_new(&["voice sn from \"kick\" on 100b"]);
    let own = settle_voice_clock(&g, "sn");
    g.asrun_type("wait 4 by c then sn on d");
    g.asrun_type("sn { seq beat 1 3 }");
    settle(&mut g);
    let d = ctx(&g.cp, "d");
    assert_eq!(settle_voice_clock(&g, "sn"), d);
    assert_eq!(settle_clock_of(&g, "beat"), d);
    assert!(g.c.tempos.get(own.index()).is_none(), "the own clock stays");
    assert!(!g.cp.engine_state.tempos.contains_key(&own));
}

#[test]
fn settle_a_seq_with_a_clock_of_its_naming_stays_when_its_voice_joins() {
    // (setup, the waiting join, what names a clock, that clock, typed later)
    type Row<'a> = (&'a [&'a str], &'a str, &'a str, &'a str, bool);
    let plain: &[&str] = &["voice tom from \"hat\"", "voice sn from \"kick\""];
    let to_d: &[&str] = &[plain[0], plain[1], "group g1 on d { tom }"];
    let join = "group g1 { sn }";
    let seq = "sn { seq q on main 1 2 }";
    let rand = "sn pan=(roll(-1, 1) every 1 by main)";
    let rows: &[Row] = &[
        (to_d, join, seq, "main", false),
        (to_d, join, seq, "main", true),
        (to_d, join, rand, "main", false),
    ];
    asrun_rows(rows, |&(setup, join, names, clock, later)| {
        let mut g = settle_new(setup);
        let path = regroup_path(&g, "sn");
        g.asrun_type(&format!("{path} {{ seq r 3 }}"));
        let what = if names.contains("roll") { "pan" } else { "q" };
        if !later {
            g.asrun_type(names);
        }
        g.asrun_type(&format!("wait 2 by c then {join}"));
        if later {
            g.asrun_type(names);
        }
        let want = ctx(&g.cp, clock);
        // tick by tick, before any `pump`: what was there when the line was
        // typed never leaves its clock. One made later is moved back by
        // `pump`
        for tick in 0..5 {
            if !later {
                assert_eq!(settle_clock_of(&g, what), want, "tick {tick}");
            }
            g.sweep_heard(1000);
        }
        settle(&mut g);
        assert_eq!(settle_clock_of(&g, what), want, "settled");
        let d = ctx(&g.cp, "d");
        assert_eq!(settle_voice_clock(&g, "sn"), d, "sn");
        assert_eq!(settle_clock_of(&g, "r"), d, "a seq that names none");
    });
}

#[test]
fn settle_removing_a_named_seq_does_not_drop_the_waiting_join() {
    let mut g = settle_new(&[
        "voice tom from \"hat\"",
        "voice sn from \"kick\"",
        "group g1 on d { tom }",
        "sn { seq q on main 1 2 }",
    ]);
    g.asrun_type("wait 2 by c then group g1 { sn }");
    g.asrun_type("remove sn.q");
    settle(&mut g);
    let said = g.sweep_warnings();
    assert!(!said.iter().any(|w| w.contains("W103")), "{said:?}");
    assert_eq!(regroup_path(&g, "sn"), "g1.sn");
    assert_eq!(settle_voice_clock(&g, "sn"), ctx(&g.cp, "d"));
}

#[test]
fn settle_a_groups_waiting_move_does_not_keep_one_that_left() {
    let setup = &[
        "voice tom from \"hat\"",
        "voice snare from \"kick\"",
        "voice hh from \"hat\"",
        "group g1 on c { tom }",
        "group g2 on d { snare and hh }",
    ];
    // what takes hh out of g2, typed or waiting, and what is typed after
    let rows: &[(&str, &str)] = &[
        ("ungroup g2.hh and group g1 { hh }", ""),
        ("wait 2 by c then ungroup g2.hh and group g1 { hh }", ""),
        ("ungroup g2.hh and group g1 { hh }", "g1.hh on c"),
        ("ungroup g2.hh", "hh on c"),
    ];
    asrun_rows(rows, |&(leave, then)| {
        let mut g = settle_new(setup);
        g.asrun_type("wait 4 by c then g2 on main");
        g.asrun_type(leave);
        if !then.is_empty() {
            g.asrun_type(then);
        }
        settle(&mut g);
        // (it left a group on `d`, with no clock of its own)
        assert_eq!(settle_voice_clock(&g, "hh"), ctx(&g.cp, "c"), "hh");
        let main = ctx(&g.cp, "main");
        assert_eq!(settle_voice_clock(&g, "snare"), main, "snare");
        let text = asrun_state(&mut g);
        let (mut cp, mut c) = order_replay(&text);
        let again = say(&mut cp, &mut c, "state");
        let again: Vec<&str> = again.lines().filter(|l| !l.starts_with('#')).collect();
        assert_eq!(again.join("\n"), text, "replayed");
    });
}

#[test]
fn settle_pump_with_nothing_to_settle_queues_nothing() {
    let mut g = settle_new(&["voice sn from \"kick\" on c", "sn { seq beat 1 3 }"]);
    let nothing = |g: &mut Ghost, at: &str| {
        let (mut tx, mut rx) = cmd_queue(64);
        g.cp.pump(&mut tx);
        assert!(rx.try_pop().is_none(), "{at}");
    };
    nothing(&mut g, "no line waited");
    g.asrun_type("wait 4 by c then sn gain=0.3");
    nothing(&mut g, "one waits");
    settle(&mut g);
    nothing(&mut g, "settled");
}

// ---- ONBEAT (REQ-166): a line due on a beat applies before that beat's steps ----
//
// Clock `c` starts at frame 0 with 1000 frames a beat, so position N (beat
// N + 1) is frame N * 1000 exactly, and frames are compared exactly.

// `kick` is -1 on its first frame and `hat` -1000, silent after, so a sample
// tells which of them were hit. `ramp` counts up after its -1, so the slope
// tells the note it plays.
fn onbeat() -> (CmdProcessor, Conductor) {
    sample_rate::set(48000);
    let track =
        |name: &str, samples: Vec<i16>| AudioFile::new(name, "wav", 48000, 1, 16, pcm(&samples));
    let click = |v: i16| {
        let mut s = vec![0; 100_000];
        s[0] = v;
        s
    };
    let ramp = (0..100_000).map(|i| if i == 0 { -1 } else { i.min(100) as i16 });
    let tracks = vec![
        track("kick", click(-1)),
        track("hat", click(-1000)),
        track("ramp", ramp.collect()),
    ];
    let (mut cp, mut c) = setup_with(Limits::default(), 1, tracks);
    c.apply(cp.boot());
    for line in ["clock c 1000f", "start c"] {
        run(&mut cp, &mut c, line);
    }
    (cp, c)
}

// Types each line on its frame and returns all that was rendered up to `end`.
fn onbeat_play(script: &[(usize, &str)], end: usize) -> Vec<i16> {
    let (mut cp, mut c) = onbeat();
    let mut out = Vec::new();
    for (frame, line) in script {
        out.extend(render_i16(&mut c, 1, frame - out.len()));
        run(&mut cp, &mut c, line);
    }
    out.extend(render_i16(&mut c, 1, end - out.len()));
    out
}

// every sounding frame with its sample: the hits, when only clicks play
fn onbeat_hits(script: &[(usize, &str)], end: usize) -> Vec<(usize, i16)> {
    let out = onbeat_play(script, end);
    out.into_iter().enumerate().filter(|s| s.1 != 0).collect()
}

// `kick` was hit on these frames, once each, and nothing else sounded
#[track_caller]
fn onbeat_kicks(script: &[(usize, &str)], end: usize, want: &[usize]) {
    let want: Vec<(usize, i16)> = want.iter().map(|f| (*f, -1)).collect();
    assert_eq!(onbeat_hits(script, end), want, "{script:?}");
}

// Every hit of a voice on "ramp": its frame, and the note's speed (60 is 1,
// 72 is 2, 84 is 4), read 5 frames in.
fn onbeat_notes(script: &[(usize, &str)], end: usize) -> Vec<(usize, i16)> {
    let out = onbeat_play(script, end);
    let hits = triggers(&out);
    hits.into_iter().map(|f| (f, out[f + 5] / 5)).collect()
}

const ONBEAT_KICK: (usize, &str) = (0, "voice kick from \"kick\" on c");
const ONBEAT_SEQ: (usize, &str) = (0, "kick { seq s 1 3 in 4 }");
const ONBEAT_MELO: [(usize, &str); 2] = [
    (0, "voice r from \"ramp\" on c"),
    (0, "r { seq s 1 3 in 4 | melo r 60 72 84 }"),
];

#[test]
fn onbeat_a_start_plays_the_step_it_lands_on() {
    // each is due on frame 4000: position 4, step 1 of the second cycle
    for (typed, line) in [
        (2300, "start kick at 4"),
        (2000, "start kick after 2"),
        (2000, "wait 2 by c then start kick"),
        (2000, "hat gain=0.5 over 2b then start kick"),
    ] {
        let hat = (0, "voice hat from \"hat\" on c");
        let script = [
            ONBEAT_KICK,
            ONBEAT_SEQ,
            hat,
            (0, "start hat"),
            (typed, line),
        ];
        let hits = onbeat_hits(&script, 9000);
        // hat has no seq: it sounds once, when it starts
        let want = [(0, -1000), (4000, -1), (6000, -1), (8000, -1)];
        assert_eq!(hits, want, "{line}");
    }
    // a step inside the cycle (3, at position 6), not only its first
    let script = [ONBEAT_KICK, ONBEAT_SEQ, (2000, "start kick after 4")];
    onbeat_kicks(&script, 9000, &[6000, 8000]);
}

#[test]
fn onbeat_a_started_group_or_own_clock_plays_the_step() {
    let group = (0, "group g on c { kick }");
    let script = [ONBEAT_KICK, ONBEAT_SEQ, group, (2300, "start g at 4")];
    onbeat_kicks(&script, 9000, &[4000, 6000, 8000]);
    // a group's own seq
    let seq = (0, "g { seq s 1 3 in 4 }");
    let script = [ONBEAT_KICK, group, seq, (2300, "start g at 4")];
    onbeat_kicks(&script, 9000, &[4000, 6000, 8000]);
    // a clock of its own starts from the top with the voice: 700 frames a beat
    let own = (0, "voice kick from \"kick\" on 700f");
    let script = [own, ONBEAT_SEQ, (2300, "start kick at 4 by c")];
    onbeat_kicks(&script, 8000, &[4000, 5400, 6800]);
}

#[test]
fn onbeat_a_resume_plays_the_step_it_lands_on() {
    let group = (0, "group g on c { kick }");
    for (setup, start, pause, resume) in [
        (
            ONBEAT_SEQ,
            "start kick",
            "pause kick",
            "resume kick at 4 by c",
        ),
        (group, "start g", "pause g", "resume g at 4 by c"),
        (
            ONBEAT_SEQ,
            "start kick",
            "pause kick.s",
            "resume kick.s at 4 by c",
        ),
        (
            ONBEAT_SEQ,
            "start kick",
            "stop kick.s",
            "start kick.s at 4 by c",
        ),
    ] {
        let mut script = vec![ONBEAT_KICK, ONBEAT_SEQ];
        if setup != ONBEAT_SEQ {
            script.push(setup);
        }
        script.extend([(0, start), (1500, pause), (2300, resume)]);
        // step 3 passes unheard while it is paused, and isn't made good
        onbeat_kicks(&script, 9000, &[0, 4000, 6000, 8000]);
    }
}

#[test]
fn onbeat_a_seq_made_by_a_waiting_line_plays_its_first_step() {
    let made = (2000, "wait 2 by c then kick { seq s 1 3 in 4 }");
    // kick has no seq until then: `start` sounds at once
    let script = [ONBEAT_KICK, (0, "start kick"), made];
    onbeat_kicks(&script, 9000, &[0, 4000, 6000, 8000]);
    // the voice, its seq and its start, all by the one line
    let line = "wait 4 by c then voice kick from \"kick\" on c \
                and kick { seq s 1 3 in 4 } and start kick";
    onbeat_kicks(&[(0, line)], 9000, &[4000, 6000, 8000]);
}

#[test]
fn onbeat_a_melo_starts_with_its_first_note() {
    let [voice, seq] = ONBEAT_MELO;
    let got = onbeat_notes(&[voice, seq, (2300, "start r at 4")], 11_000);
    assert_eq!(got, [(4000, 1), (6000, 2), (8000, 4), (10_000, 1)]);
}

#[test]
fn onbeat_a_voice_fed_by_a_top_level_seq_plays_the_step() {
    let voice = ONBEAT_MELO[0];
    let seq = (0, "seq top 1 3 in 4 on c | melo r 60 72 84");
    // the list moves while r is stopped (0: 60, 2000: 72), so 4000 has 84
    let got = onbeat_notes(&[voice, seq, (2300, "start r at 4")], 9000);
    assert_eq!(got, [(4000, 4), (6000, 1), (8000, 2)]);
    // with `trig`: the start and the step are one hit, and a voice that is
    // stopped makes no sound
    let seq = (0, "seq top 1 3 in 4 on c | trig kick");
    let script = [ONBEAT_KICK, seq, (2300, "start kick at 4")];
    onbeat_kicks(&script, 9000, &[4000, 6000, 8000]);
    // the seq itself resumed on the beat
    let script = [
        ONBEAT_KICK,
        seq,
        (0, "start kick"),
        (1500, "pause top"),
        (2300, "resume top at 4 by c"),
    ];
    onbeat_kicks(&script, 9000, &[0, 4000, 6000, 8000]);
}

#[test]
fn onbeat_a_pause_or_stop_silences_the_step_it_lands_on() {
    for line in [
        "pause kick at 4",
        "stop kick at 4",
        "pause kick.s at 4 by c",
        "stop kick.s at 4 by c",
    ] {
        let script = [ONBEAT_KICK, ONBEAT_SEQ, (0, "start kick"), (2300, line)];
        onbeat_kicks(&script, 9000, &[0, 2000]);
    }
    let seq = (0, "seq top 1 3 in 4 on c | trig kick");
    let pause = (2300, "pause top at 4 by c");
    onbeat_kicks(
        &[ONBEAT_KICK, seq, (0, "start kick"), pause],
        9000,
        &[0, 2000],
    );
}

#[test]
fn onbeat_a_pause_keeps_the_melo_on_its_note() {
    let [voice, seq] = ONBEAT_MELO;
    for (pause, resume) in [
        ("pause r at 4", "resume r at 4 by c"),
        ("pause r.s at 4 by c", "resume r.s at 4 by c"),
    ] {
        let script = [voice, seq, (0, "start r"), (2300, pause), (6300, resume)];
        // 60, 72, silent on 4000 and 6000, then the third note
        let got = onbeat_notes(&script, 11_000);
        assert_eq!(got, [(0, 1), (2000, 2), (8000, 4), (10_000, 1)], "{pause}");
    }
}

#[test]
fn onbeat_edited_steps_and_receivers_play_on_that_beat() {
    let start = (0, "start kick");
    // a step taken away on 4000 isn't heard there; the new ones follow
    let script = [
        ONBEAT_KICK,
        ONBEAT_SEQ,
        start,
        (2300, "kick.s 2 4 at 4 by c"),
    ];
    onbeat_kicks(&script, 8500, &[0, 2000, 5000, 7000]);
    // a step put there is: at the top of the cycle, and inside it
    let two = (0, "kick { seq s 2 in 4 }");
    let script = [ONBEAT_KICK, two, start, (2300, "kick.s 1 2 at 4 by c")];
    onbeat_kicks(&script, 8500, &[1000, 4000, 5000, 8000]);
    let script = [ONBEAT_KICK, two, start, (2000, "kick.s 2 3 after 4 by c")];
    onbeat_kicks(&script, 9500, &[1000, 5000, 6000, 9000]);
    // a new receiver takes over on the beat, and the old one is silent on it
    let script = [
        ONBEAT_KICK,
        ONBEAT_SEQ,
        (0, "voice hat from \"hat\" on c"),
        (0, "hat { seq q 4 in 4 }"),
        (0, "start kick and start hat"),
        (2300, "kick.s | trig hat at 4 by c"),
    ];
    let want = [
        (0, -1),
        (2000, -1),
        (3000, -1000),
        (4000, -1000),
        (6000, -1000),
        (7000, -1000),
        (8000, -1000),
    ];
    assert_eq!(onbeat_hits(&script, 9000), want);
}

#[test]
fn onbeat_a_line_between_steps_changes_nothing() {
    // due on 5000, between step 1 (4000) and step 3 (6000)
    let start = (0, "start kick");
    let script = [ONBEAT_KICK, ONBEAT_SEQ, (2000, "start kick after 3")];
    onbeat_kicks(&script, 9000, &[6000, 8000]);
    for line in [
        "kick gain=1 after 3",
        "kick.s 1 3 after 3 by c",
        "resume kick after 3",
    ] {
        let script = [ONBEAT_KICK, ONBEAT_SEQ, start, (2000, line)];
        onbeat_kicks(&script, 9000, &[0, 2000, 4000, 6000, 8000]);
    }
}

#[test]
fn onbeat_a_seq_keeps_to_its_clocks_cycle() {
    // started on beat 5 of 8: beat 1 of the next cycle is beat 9
    let seq = (0, "kick { seq s 1 in 8 }");
    let script = [ONBEAT_KICK, seq, (2300, "start kick at 4")];
    onbeat_kicks(&script, 17_000, &[8000, 16_000]);
}

#[test]
fn onbeat_a_line_one_frame_after_a_step_does_not_repeat_it() {
    // both make the seq forget its last position
    let lines = ["pause kick and resume kick", "kick.s in 5"];
    let rows: Vec<_> = [("120b", 24_000), ("1000f", 1000)]
        .into_iter()
        .flat_map(|clock| lines.map(|line| (clock, line)))
        .collect();
    asrun_rows(&rows, |&((clock, beat), line)| {
        for k in 1..12 {
            let on = k * beat;
            let clock = format!("clock d {clock}");
            let script = [
                (0, clock.as_str()),
                (0, "start d"),
                (0, "voice kick from \"kick\" on d"),
                (0, "kick { seq s 1 2 3 4 in 4 }"),
                (0, "start kick"),
                (on + 1, line),
            ];
            let want: Vec<usize> = (0..=k).map(|n| n * beat).collect();
            onbeat_kicks(&script, on + 100, &want);
        }
    });
}

#[test]
fn onbeat_no_step_is_doubled_or_lost_at_awkward_tempos() {
    // (bpm, the beat it starts on), the cycle being 32
    let mut rows = Vec::new();
    for bpm in [101.0, 103.55, 140.0, 73.17, 89.0] {
        rows.extend([(bpm, 21), (bpm, 29)]);
    }
    asrun_rows(&rows, |&(bpm, beat)| {
        let (mut cp, mut c) = onbeat();
        let from = beat - 1;
        for line in [
            &format!("clock d {bpm}b"),
            "start d",
            "voice kick from \"kick\" on d",
            "kick { seq s 1..32 in 32 }",
            &format!("start kick at {from}"),
        ] {
            run(&mut cp, &mut c, line);
        }
        // the first frame on which the clock has reached position `p`
        let beat_len = f64::from(interval(&cp, &c, "d"));
        let on = |p: usize| {
            let f = (p as f64 * beat_len) as usize;
            (f.saturating_sub(2)..).find(|f| *f as f64 / beat_len >= p as f64)
        };
        // past the wrap, into the second cycle
        let want: Vec<usize> = (from..35).filter_map(on).collect();
        let got = triggers(&render_i16(&mut c, 1, want[want.len() - 1] + 100));
        assert_eq!(got, want);
    });
}
