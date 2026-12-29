//! RCV's engine tests: receivers (`trig`, `melo`), fan-out and fan-in,
//! packets and session seqs. Each drives the language into a `CmdProcessor`
//! and a `Conductor`, as the REPL does.

use crate::audio_processing::{
    commands::{CmdProcessor, VoiceId},
    dsc_time::sample_rate,
    engine::{Conductor, Garbage, VoiceParam},
    processes::Process,
    test_util::{pcm, render_i16, run, rx, setup, vid},
};
use crate::file_parsing::decode_helpers::AudioFile;

// mono track whose first sample is -1 and every other is 1, so a frame
// renders -1 only when a voice is (re)triggered
fn kick() -> AudioFile {
    let mut samples = vec![1i16; 400_000];
    samples[0] = -1;
    AudioFile::new("kick", "wav", 48000, 1, 16, pcm(&samples))
}

// a session with `main` running (120b: a step every 24000 frames); each line
// runs on both sides
fn session(lines: &[&str]) -> (CmdProcessor, Conductor) {
    sample_rate::set(48000);
    let (mut cp, mut c) = setup(1, vec![kick()]);
    let boot = cp.boot();
    c.apply(boot);
    for l in lines {
        run(&mut cp, &mut c, l);
    }
    (cp, c)
}

const STEP: usize = 24_000;

fn hits_of(c: &Conductor, v: VoiceId) -> u32 {
    c.voices
        .get(v.index())
        .expect("no such voice")
        .state
        .trigger_count()
}

fn pitch_of(c: &Conductor, v: VoiceId) -> f32 {
    c.voices
        .get(v.index())
        .expect("no such voice")
        .state
        .get_param(VoiceParam::Pitch)
}

// frames that rendered the trigger of one voice (-1)
fn triggers(out: &[i16]) -> Vec<usize> {
    out.iter()
        .enumerate()
        .filter(|(_, s)| **s == -1)
        .map(|(f, _)| f)
        .collect()
}

#[test]
fn trig_other_voice() {
    let (cp, mut c) = session(&[
        "voice a from \"kick\"",
        "voice b from \"kick\"",
        "a { seq s 1 2 | trig b }",
        "start a b",
    ]);
    let out = render_i16(&mut c, 1, STEP + 100);
    // a is sequenced and never hit, so only b is heard
    assert_eq!(triggers(&out), vec![0, STEP]);
    assert_eq!(hits_of(&c, vid(&cp, "a")), 0);
    assert_eq!(hits_of(&c, vid(&cp, "b")), 2);
}

#[test]
fn trig_group_members() {
    let (cp, mut c) = session(&[
        "voice a from \"kick\"",
        "voice b from \"kick\"",
        "voice d from \"kick\"",
        "group g { b; d }",
        "a { seq s 1 2 | trig g }",
        "start a g",
    ]);
    render_i16(&mut c, 1, STEP + 100);
    assert_eq!(hits_of(&c, vid(&cp, "g.b")), 2);
    assert_eq!(hits_of(&c, vid(&cp, "g.d")), 2);
    assert_eq!(hits_of(&c, vid(&cp, "a")), 0);
}

#[test]
fn fan_out_trig_and_melo() {
    let (cp, mut c) = session(&[
        "voice kick from \"kick\"",
        "voice bass from \"kick\"",
        "kick { seq beat 1 2 | trig, melo bass 36 43 }",
        "start kick bass",
    ]);
    let (k, b) = (vid(&cp, "kick"), vid(&cp, "bass"));
    render_i16(&mut c, 1, 100);
    assert_eq!((hits_of(&c, k), hits_of(&c, b)), (1, 1));
    assert_eq!(pitch_of(&c, b), 36.0 - 60.0);
    render_i16(&mut c, 1, STEP);
    assert_eq!((hits_of(&c, k), hits_of(&c, b)), (2, 2));
    assert_eq!(pitch_of(&c, b), 43.0 - 60.0);
}

#[test]
fn melo_wraps_notes() {
    let (cp, mut c) = session(&[
        "voice kick from \"kick\"",
        "voice bass from \"kick\"",
        "kick { seq beat 1 2 3 | melo bass 36 48 }",
        "start kick bass",
    ]);
    let b = vid(&cp, "bass");
    let mut seen = Vec::new();
    for n in 0..3 {
        render_i16(&mut c, 1, if n == 0 { 100 } else { STEP });
        seen.push(pitch_of(&c, b));
    }
    assert_eq!(seen, vec![-24.0, -12.0, -24.0]);
    // melo alone does not hit the owner
    assert_eq!(hits_of(&c, vid(&cp, "kick")), 0);
}

#[test]
fn melo_note_60_is_unshifted() {
    let (cp, mut c) = session(&[
        "voice kick from \"kick\"",
        "voice bass from \"kick\" pitch=5st",
        "kick { seq beat 1 | melo bass 60 }",
        "start kick bass",
    ]);
    let b = vid(&cp, "bass");
    render_i16(&mut c, 1, 100);
    assert_eq!(pitch_of(&c, b), 0.0);
    assert_eq!(hits_of(&c, b), 1);
}

#[test]
fn fan_in_two_seqs_one_target() {
    let (cp, mut c) = session(&[
        "voice a from \"kick\"",
        "voice b from \"kick\"",
        "voice snare from \"kick\"",
        "a { seq s 1 | trig snare }",
        "b { seq s 2 | trig snare }",
        "start a b snare",
    ]);
    render_i16(&mut c, 1, STEP + 100);
    assert_eq!(hits_of(&c, vid(&cp, "snare")), 2);
}

#[test]
fn packet_fills_trig_snare() {
    let (cp, mut c) = session(&[
        "voice snare from \"kick\"",
        "packet fills {\n  seq a 1 in 4\n  seq b 2 in 4\n} | trig snare",
        "start snare",
    ]);
    // the seqs run on `main`, which the session started
    let out = render_i16(&mut c, 1, STEP + 100);
    assert_eq!(triggers(&out), vec![0, STEP]);
    assert_eq!(hits_of(&c, vid(&cp, "snare")), 2);
}

#[test]
fn packet_actions_and_remove() {
    let (mut cp, mut c) = session(&[
        "voice snare from \"kick\"",
        "packet fills {\n  seq a 1 2 3 4 on 24000f\n  seq b 1 2 3 4 on 24000f\n} | trig snare",
        "start snare",
        "pause fills",
    ]);
    let snare = vid(&cp, "snare");
    render_i16(&mut c, 1, 10 * STEP);
    assert_eq!(hits_of(&c, snare), 0);
    // resume: both seqs fire again, two hits per step
    run(&mut cp, &mut c, "resume fills");
    render_i16(&mut c, 1, STEP / 2);
    let after_resume = hits_of(&c, snare);
    render_i16(&mut c, 1, 3 * STEP);
    assert!(hits_of(&c, snare) >= after_resume + 4);
    // stop sends no bangs
    run(&mut cp, &mut c, "stop fills");
    let stopped = hits_of(&c, snare);
    render_i16(&mut c, 1, 3 * STEP);
    assert_eq!(hits_of(&c, snare), stopped);
    // remove takes the seqs with it
    assert_eq!(c.procs.len(), 2);
    run(&mut cp, &mut c, "remove fills");
    assert_eq!(c.procs.len(), 0);
    assert!(cp.engine_state.packets.is_empty());
    assert!(cp.engine_state.procs.is_empty());
    assert!(cp.engine_state.session_procs.is_empty());
}

#[test]
fn session_seq_with_pipe() {
    let (cp, mut c) = session(&[
        "voice kick from \"kick\"",
        "seq x 1 3 | trig kick",
        "start kick",
    ]);
    // nothing started the seq: the session runs it with main
    let out = render_i16(&mut c, 1, 2 * STEP + 100);
    assert_eq!(triggers(&out), vec![0, 2 * STEP]);
    assert_eq!(hits_of(&c, vid(&cp, "kick")), 2);
}

#[test]
fn restate_pipe_replaces_receivers() {
    let (cp, mut c) = session(&[
        "voice kick from \"kick\"",
        "voice bass from \"kick\"",
        "voice hat from \"kick\"",
        "kick { seq s 1 2 | melo bass 36 }",
        "start kick bass hat",
    ]);
    let mut garbage = rx(&mut c);
    let (b, h) = (vid(&cp, "bass"), vid(&cp, "hat"));
    // hat has no seq, so its start played it once
    let h0 = hits_of(&c, h);
    render_i16(&mut c, 1, 100);
    assert_eq!((hits_of(&c, b), hits_of(&c, h)), (1, h0));
    garbage.drain_garbage();

    let mut cp = cp;
    run(&mut cp, &mut c, "kick.s | trig hat");
    // the old Vec (it owns the melo notes) left through the garbage queue
    let Ok(Garbage::SeqData(old)) = garbage.garbage.pop() else {
        panic!("no SeqData in the garbage queue");
    };
    assert_eq!(old.recv.len(), 1);
    assert!(garbage.garbage.pop().is_err());

    render_i16(&mut c, 1, STEP);
    assert_eq!((hits_of(&c, b), hits_of(&c, h)), (1, h0 + 1));
}

#[test]
fn receiver_target_parks_on_start() {
    let (cp, mut c) = session(&[
        "voice kick from \"kick\"",
        "voice hat from \"kick\"",
        "kick { seq s 2 | trig hat }",
        "start hat",
    ]);
    // hat is a target, so it waits, silent, for its seq's step
    let out = render_i16(&mut c, 1, STEP / 2);
    assert!(out.iter().all(|&s| s == 0 || s == 1), "{:?}", &out[..4]);
    assert_eq!(hits_of(&c, vid(&cp, "hat")), 0);
    // the seq isn't running (kick is stopped), so a start of kick gets there
    let mut cp = cp;
    run(&mut cp, &mut c, "start kick");
    render_i16(&mut c, 1, STEP + 100);
    assert_eq!(hits_of(&c, vid(&cp, "hat")), 1);
}

#[test]
fn removing_a_target_drops_its_receiver() {
    let (mut cp, mut c) = session(&[
        "voice kick from \"kick\"",
        "voice bass from \"kick\"",
        "kick { seq s 1 | trig, melo bass 36 }",
        "start kick bass",
    ]);
    run(&mut cp, &mut c, "remove bass");
    // a new voice takes the freed ID; the seq must not hit it
    run(&mut cp, &mut c, "voice other from \"kick\"");
    run(&mut cp, &mut c, "start other");
    render_i16(&mut c, 1, 100);
    assert_eq!(hits_of(&c, vid(&cp, "other")), 1, "only its own start");
    assert_eq!(hits_of(&c, vid(&cp, "kick")), 1);
}

// ---- melo order and rand (RNDa) ----

// the notes (pitch + 60) a `kick.beat` pipe plays on its first `bangs`
// bangs, one per beat; `extra` follows the notes, `seed` the seq's seed
fn melody(notes: &str, extra: &str, seed: u64, bangs: usize) -> Vec<f32> {
    let (cp, mut c) = session(&[
        "voice kick from \"kick\"",
        "voice bass from \"kick\"",
        &format!("kick {{ seq beat 1 in 1 seed={seed} | melo bass {notes} {extra} }}"),
        "start kick bass",
    ]);
    let b = vid(&cp, "bass");
    (0..bangs)
        .map(|n| {
            render_i16(&mut c, 1, if n == 0 { 100 } else { STEP });
            pitch_of(&c, b) + 60.0
        })
        .collect()
}

// the next value of the seq's rng (the seq is the first process)
fn next_rng(c: &mut Conductor) -> u64 {
    match &mut c.procs.get_mut(0).expect("no process").process {
        Process::Seq(s) => s.state.rng.next_u64(),
        _ => panic!("not a seq"),
    }
}

const FIVE: &str = "36 38 40 43 45";
const FIVE_NOTES: [f32; 5] = [36.0, 38.0, 40.0, 43.0, 45.0];

#[test]
fn melo_default_draws_nothing() {
    let session_of = |pipe: &str| {
        session(&[
            "voice kick from \"kick\"",
            "voice bass from \"kick\"",
            &format!("kick {{ seq beat 1 in 1 seed=7 {pipe} }}"),
            "start kick bass",
        ])
    };
    let (cp, mut a) = session_of(&format!("| melo bass {FIVE} order=seq rand=0"));
    let (_, mut b) = session_of("");
    let bass = vid(&cp, "bass");
    let mut seen = Vec::new();
    for n in 0..12 {
        for c in [&mut a, &mut b] {
            render_i16(c, 1, if n == 0 { 100 } else { STEP });
        }
        seen.push(pitch_of(&a, bass) + 60.0);
    }
    let riff: Vec<f32> = (0..12).map(|i| FIVE_NOTES[i % 5]).collect();
    assert_eq!(seen, riff);
    assert_eq!(next_rng(&mut a), next_rng(&mut b));
}

#[test]
fn melo_random_seeded_repeats() {
    let a = melody(FIVE, "order=random", 3, 64);
    assert_eq!(a, melody(FIVE, "order=random", 3, 64));
    assert_ne!(a, melody(FIVE, "order=random", 4, 64));
    assert!(a.iter().all(|n| FIVE_NOTES.contains(n)));
    // it uses more than one note
    assert!(a.iter().any(|n| *n != a[0]));
}

#[test]
fn melo_urn_each_note_once_per_pass() {
    let a = melody(FIVE, "order=urn", 1, 15);
    for block in a.chunks(5) {
        let mut sorted = block.to_vec();
        sorted.sort_by(f32::total_cmp);
        assert_eq!(sorted, FIVE_NOTES, "{block:?}");
    }
}

fn indices(notes: &[f32]) -> Vec<usize> {
    notes
        .iter()
        .map(|n| FIVE_NOTES.iter().position(|f| f == n).unwrap())
        .collect()
}

#[test]
fn melo_walk_moves_one_place() {
    let a = indices(&melody(FIVE, "order=walk", 2, 40));
    // the first bang plays the first note
    assert_eq!(a[0], 0);
    for w in a.windows(2) {
        assert_eq!(w[0].abs_diff(w[1]), 1, "{a:?}");
    }
    // 40 bangs on 5 notes go both ways
    assert!(a.windows(2).any(|w| w[1] > w[0]) && a.windows(2).any(|w| w[1] < w[0]));
}

#[test]
fn melo_walk_turns_at_ends() {
    // the notes are looked up in the list, so none is outside it
    let a = indices(&melody(FIVE, "order=walk", 9, 60));
    assert!(a.contains(&0) && a.contains(&4), "{a:?}");
    // a single note stays
    assert_eq!(melody("50", "order=walk", 9, 6), vec![50.0; 6]);
}

#[test]
fn melo_rand_one_keeps_order_advancing() {
    let (mut cp, mut c) = session(&[
        "voice kick from \"kick\"",
        "voice bass from \"kick\"",
        &format!("kick {{ seq beat 1 in 1 seed=5 | melo bass {FIVE} rand=1 }}"),
        "start kick bass",
    ]);
    let b = vid(&cp, "bass");
    let mut seen = Vec::new();
    for n in 0..40 {
        render_i16(&mut c, 1, if n == 0 { 100 } else { STEP });
        seen.push(pitch_of(&c, b) + 60.0);
    }
    assert!(seen.iter().all(|n| FIVE_NOTES.contains(n)));
    assert_ne!(seen, (0..40).map(|i| FIVE_NOTES[i % 5]).collect::<Vec<_>>());
    // restating the pipe with rand back at 0 starts the riff over, exact
    run(
        &mut cp,
        &mut c,
        &format!("kick.beat | melo bass {FIVE} order=seq"),
    );
    let mut riff = Vec::new();
    for _ in 0..7 {
        render_i16(&mut c, 1, STEP);
        riff.push(pitch_of(&c, b) + 60.0);
    }
    let want: Vec<f32> = (0..7).map(|i| FIVE_NOTES[i % 5]).collect();
    assert_eq!(riff, want);
}

#[test]
fn melo_reset_refills_urn() {
    let (cp, mut c) = session(&[
        "voice kick from \"kick\"",
        "voice bass from \"kick\"",
        &format!("kick {{ seq beat 1 in 1 seed=8 | melo bass {FIVE} order=urn }}"),
        "start kick bass",
    ]);
    let b = vid(&cp, "bass");
    // two bangs of a pass, then a restart
    for n in 0..2 {
        render_i16(&mut c, 1, if n == 0 { 100 } else { STEP });
    }
    match &mut c.procs.get_mut(0).expect("no process").process {
        Process::Seq(s) => s.reset(),
        _ => panic!("not a seq"),
    }
    // the next five bangs are a whole pass again
    let mut pass = Vec::new();
    for _ in 0..5 {
        render_i16(&mut c, 1, STEP);
        pass.push(pitch_of(&c, b) + 60.0);
    }
    pass.sort_by(f32::total_cmp);
    assert_eq!(pass, FIVE_NOTES, "{pass:?}");
}

// the next-note index of the first melo of the seq (the first process)
fn melo_idx(c: &Conductor) -> usize {
    match &c.procs.get(0).expect("no process").process {
        Process::Seq(s) => match &s.state.recv[0] {
            crate::audio_processing::commands::RecvSpec::Melo { idx, .. } => *idx,
            _ => panic!("not a melo"),
        },
        _ => panic!("not a seq"),
    }
}

#[test]
fn melo_order_keeps_moving_under_rand() {
    for (rand, seed) in [("1", 5), ("0.5", 11)] {
        let (cp, mut c) = session(&[
            "voice kick from \"kick\"",
            "voice bass from \"kick\"",
            &format!("kick {{ seq beat 1 in 1 seed={seed} | melo bass {FIVE} rand={rand} }}"),
            "start kick bass",
        ]);
        let b = vid(&cp, "bass");
        let bangs = 60;
        let mut stays = 0;
        for n in 0..bangs {
            render_i16(&mut c, 1, if n == 0 { 100 } else { STEP });
            let note = pitch_of(&c, b) + 60.0;
            // the order advanced as if the riff note had played
            assert_eq!(melo_idx(&c), (n + 1) % 5, "rand={rand} bang {n}");
            assert!(FIVE_NOTES.contains(&note));
            stays += usize::from(note == FIVE_NOTES[n % 5]);
        }
        if rand == "0.5" {
            // a stray lands on the riff's note one time in five: about 60%
            // of the notes sit at their riff position, never all or none
            assert!((20..=55).contains(&stays), "{stays} of {bangs}");
        }
    }
}

// ---- melo on a tuned voice (TUNa) ----

fn near(a: f32, b: f32, tol: f32) {
    assert!((a - b).abs() <= tol, "{a} is not within {tol} of {b}");
}

#[test]
fn melo_tuned_plays_degrees() {
    let (cp, mut c) = session(&[
        "tuning t19 edo=19",
        "voice kick from \"kick\"",
        "voice bass from \"kick\" tuning=t19",
        "kick { seq beat 1 2 3 | melo bass 19 1 -19 }",
        "start kick bass",
    ]);
    let b = vid(&cp, "bass");
    let mut seen = Vec::new();
    for n in 0..3 {
        render_i16(&mut c, 1, if n == 0 { 100 } else { STEP });
        seen.push(pitch_of(&c, b));
    }
    near(seen[0], 12.0, 1e-3);
    near(seen[1], 1200.0 / 19.0 / 100.0, 1e-3);
    near(seen[2], -12.0, 1e-3);
}

#[test]
fn melo_untuned_unchanged() {
    // a tuning that is taken away: notes are MIDI again, bit for bit
    let (cp, mut c) = session(&[
        "tuning t19 edo=19",
        "voice kick from \"kick\"",
        "voice bass from \"kick\" tuning=t19",
        "bass tuning=none",
        "kick { seq beat 1 2 | melo bass 36 60 }",
        "start kick bass",
    ]);
    let b = vid(&cp, "bass");
    render_i16(&mut c, 1, 100);
    assert_eq!(pitch_of(&c, b), -24.0);
    render_i16(&mut c, 1, STEP);
    assert_eq!(pitch_of(&c, b), 0.0);
}

#[test]
fn assign_none_keeps_pitch_until_next_note() {
    let (mut cp, mut c) = session(&[
        "tuning t19 edo=19",
        "voice kick from \"kick\"",
        "voice bass from \"kick\" tuning=t19",
        "kick { seq beat 1 2 | melo bass 19 60 }",
        "start kick bass",
    ]);
    let b = vid(&cp, "bass");
    render_i16(&mut c, 1, 100);
    near(pitch_of(&c, b), 12.0, 1e-3);
    run(&mut cp, &mut c, "bass tuning=none");
    render_i16(&mut c, 1, 100);
    near(pitch_of(&c, b), 12.0, 1e-3);
    render_i16(&mut c, 1, STEP);
    assert_eq!(pitch_of(&c, b), 0.0);
}

#[test]
fn remove_tuning_untunes_voices() {
    let (mut cp, mut c) = session(&[
        "tuning t19 edo=19",
        "group g tuning=t19",
        "voice kick from \"kick\"",
        "voice bass from \"kick\" tuning=t19",
        "voice lead from \"kick\"",
        "g { lead }",
        "kick { seq beat 1 2 | melo bass 19 60 }",
        "start kick bass",
    ]);
    let (b, l) = (vid(&cp, "bass"), vid(&cp, "g.lead"));
    render_i16(&mut c, 1, 100);
    near(pitch_of(&c, b), 12.0, 1e-3);
    let eff = |c: &Conductor| {
        crate::audio_processing::engine::effective_tuning(
            c.voices.get(l.index()).unwrap(),
            &c.groups,
        )
    };
    assert!(eff(&c).is_some());
    run(&mut cp, &mut c, "remove t19");
    // a sounding note keeps its pitch
    render_i16(&mut c, 1, 100);
    near(pitch_of(&c, b), 12.0, 1e-3);
    // the next note is MIDI: 60 is no shift
    render_i16(&mut c, 1, STEP);
    assert_eq!(pitch_of(&c, b), 0.0);
    assert!(eff(&c).is_none());
    assert!(c.tunings.is_empty());
    assert!(!cp.state(None).unwrap().contains("tuning"));
}

#[test]
fn note_struck_mid_glide_starts_on_the_glide() {
    let (mut cp, mut c) = session(&[
        "tuning t edo=12",
        "voice kick from \"kick\"",
        "voice bass from \"kick\" tuning=t",
        "kick { seq beat 1 2 | melo bass 6 6 }",
        "start kick bass",
    ]);
    let b = vid(&cp, "bass");
    run(&mut cp, &mut c, "t edo=24 over 4b");
    render_i16(&mut c, 1, 100);
    near(pitch_of(&c, b), 6.0, 0.01);
    // the second note comes a beat into the 4-beat glide: 600c -> 300c
    render_i16(&mut c, 1, STEP);
    near(pitch_of(&c, b), 5.25, 0.01);
    // and the glide ends on the new table
    render_i16(&mut c, 1, 3 * STEP + 1000);
    near(pitch_of(&c, b), 3.0, 0.001);
}

#[test]
fn a_second_set_mid_glide_keeps_a_held_note_continuous() {
    let (mut cp, mut c) = session(&[
        "tuning t edo=12",
        "voice kick from \"kick\"",
        "voice bass from \"kick\" tuning=t",
        "kick { seq beat 1 in 8 | melo bass 6 }",
        "start kick bass",
    ]);
    let b = vid(&cp, "bass");
    run(&mut cp, &mut c, "t edo=24 over 4b");
    render_i16(&mut c, 1, 2 * STEP);
    let cents = |c: &Conductor| f64::from(pitch_of(c, b)) * 100.0;
    let before = cents(&c);
    // half-way between 600 c and 300 c
    assert!((before - 450.0).abs() < 0.1, "{before}");
    // a second glide arrives through `apply`
    run(&mut cp, &mut c, "t edo=19 over 4b");
    assert!((cents(&c) - before).abs() < 0.01, "jumped on arrival");
    // and the note carries on from there, a frame at a time
    let mut last = before;
    for _ in 0..200 {
        render_i16(&mut c, 1, 1);
        let now = cents(&c);
        assert!((now - last).abs() < 0.01, "jumped: {last} -> {now}");
        last = now;
    }
    // it ends on 19-EDO's degree 6
    render_i16(&mut c, 1, 4 * STEP);
    assert!((cents(&c) - 6.0 * 1200.0 / 19.0).abs() < 0.01);
}

#[test]
fn untuned_melo_takes_any_value_and_the_pitch_range_clamps() {
    let (cp, mut c) = session(&[
        "voice kick from \"kick\"",
        "voice bass from \"kick\"",
        "kick { seq beat 1 2 3 | melo bass 1000 -2 71.5 }",
        "start kick bass",
    ]);
    let b = vid(&cp, "bass");
    let mut seen = Vec::new();
    for n in 0..3 {
        render_i16(&mut c, 1, if n == 0 { 100 } else { STEP });
        seen.push(pitch_of(&c, b));
    }
    // 1000 - 60 is far above +48 st; -2 - 60 is below -48 st; 71.5 is 11.5 st
    assert_eq!(seen, vec![48.0, -48.0, 11.5]);
}

#[test]
fn a_groups_tuning_counts_in_its_block() {
    // an existing group, the tuning and the melo in one statement; and a
    // new group with a voice declared in its block
    let (cp, mut c) = session(&[
        "tuning t edo=19",
        "voice kick from \"kick\"",
        "voice lead from \"kick\"",
        "group g { lead }",
        "g tuning=t { seq s 1 | melo g.lead 19 }",
        "group h tuning=t { voice rim from \"kick\" { seq s 1 | melo rim -19 } }",
        "start g h",
    ]);
    render_i16(&mut c, 1, 100);
    near(pitch_of(&c, vid(&cp, "g.lead")), 12.0, 1e-3);
    near(pitch_of(&c, vid(&cp, "h.rim")), -12.0, 1e-3);
}

#[test]
fn a_member_follows_its_group_at_each_note() {
    let (mut cp, mut c) = session(&[
        "tuning t edo=19",
        "voice kick from \"kick\"",
        "voice lead from \"kick\"",
        "group g { lead }",
        "kick { seq beat 1 2 3 | melo g.lead 19 }",
        "start kick g",
    ]);
    let l = vid(&cp, "g.lead");
    // untuned: 19 is MIDI 19, 41 st below
    render_i16(&mut c, 1, 100);
    assert_eq!(pitch_of(&c, l), -41.0);
    run(&mut cp, &mut c, "g tuning=t");
    // the pitch stays until the next note, which is a degree
    render_i16(&mut c, 1, 100);
    assert_eq!(pitch_of(&c, l), -41.0);
    render_i16(&mut c, 1, STEP);
    near(pitch_of(&c, l), 12.0, 1e-3);
    // the member's own tuning wins over the group's
    run(&mut cp, &mut c, "tuning u edo=12");
    run(&mut cp, &mut c, "g.lead tuning=u");
    render_i16(&mut c, 1, STEP);
    near(pitch_of(&c, l), 19.0, 1e-3);
}

#[test]
fn a_voice_that_rejoins_a_gliding_tuning_does_not_jump() {
    let (mut cp, mut c) = session(&[
        "tuning t edo=12",
        "voice kick from \"kick\"",
        "voice lead from \"kick\"",
        "voice x from \"kick\"",
        "group g tuning=t { lead }",
        "group h { x }",
        "kick { seq beat 1 in 16 | melo g.lead 6 }",
        "start kick g h",
    ]);
    let l = vid(&cp, "g.lead");
    run(&mut cp, &mut c, "t edo=24 over 8b");
    render_i16(&mut c, 1, 2 * STEP);
    // 2 of 8 beats into 600 c -> 300 c
    near(pitch_of(&c, l), 5.25, 0.01);
    // it moves to an untuned group: the pitch stays
    run(&mut cp, &mut c, "ungroup g.lead and h { lead }");
    render_i16(&mut c, 1, 2 * STEP);
    let held = pitch_of(&c, l);
    near(held, 5.25, 0.01);
    // and back to the gliding tuning: still no jump, and no movement after
    run(&mut cp, &mut c, "ungroup h.lead and g { lead }");
    assert_eq!(pitch_of(&c, l), held);
    render_i16(&mut c, 1, 4 * STEP);
    assert_eq!(pitch_of(&c, l), held);
}
