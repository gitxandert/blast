// `comp` (COMP): the detector and gain computer through a chain on its own,
// then the keys through the engine (the conductor's key tables, removal,
// render order, the tap choice). The language side is in
// `commands/lang/comp_tests.rs`.
//
// Level tests use a 4 kHz square: the reduction follows the instantaneous
// level, so a sine settles short of its peak's reduction, a square doesn't.

use super::kinds::own_count;
use super::*;
use crate::audio_processing::commands::CmdProcessor;
use crate::audio_processing::dsc_time::sample_rate;
use crate::audio_processing::engine::Conductor;
use crate::audio_processing::test_util::{pcm, render, run, setup};
use crate::file_parsing::decode_helpers::AudioFile;

const SR: f32 = 48_000.0;
const COMP: FxKind = FxKind::new(FxType::Comp);

fn db(x: f32) -> f32 {
    20.0 * x.log10()
}

fn lin(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

fn near(got: f32, want: f32, tol: f32) {
    assert!(
        (got - want).abs() <= tol,
        "{got} is not within {tol} of {want}"
    );
}

// ---- the effect on its own ----

fn comp_chain(over: &[(&str, f32)]) -> FxChain {
    sample_rate::set(48_000);
    let mut chain = FxChain::new();
    let mut p = defaults(COMP.ty);
    for &(name, v) in over {
        p[param_of(COMP.ty, name).unwrap()] = v;
    }
    chain.insert(0, COMP, p, Some(Vec::with_capacity(1)));
    chain
}

// a 4 kHz square (12 frames a cycle) of peak `amp`
fn square(i: usize, amp: f32) -> f32 {
    if (i / 6).is_multiple_of(2) { amp } else { -amp }
}

// runs `frames` of `signal` through the chain; the gain reduction in dB at
// each frame (input over output)
fn reductions(chain: &mut FxChain, frames: usize, signal: impl Fn(usize) -> f32) -> Vec<f32> {
    (0..frames)
        .map(|i| {
            let x = signal(i);
            let mut f = [x];
            chain.process(&mut f, &FxCtx::alone());
            if x.abs() < 1e-9 {
                0.0
            } else {
                db(x.abs() / f[0].abs().max(1e-12))
            }
        })
        .collect()
}

fn peak_db(chain: &mut FxChain, frames: usize, signal: impl Fn(usize) -> f32) -> f32 {
    let mut peak = 0.0f32;
    for i in 0..frames {
        let mut f = [signal(i)];
        chain.process(&mut f, &FxCtx::alone());
        if i >= frames - 240 {
            peak = peak.max(f[0].abs());
        }
    }
    db(peak)
}

#[test]
fn static_curve_reads_the_peak_of_a_square() {
    // -6 dBFS over a -18 dB threshold at 4:1 with no knee: -18 + 12/4
    let mut c = comp_chain(&[("thresh", lin(-18.0)), ("ratio", 4.0), ("knee", 0.0)]);
    let peak = peak_db(&mut c, 24_000, |i| square(i, lin(-6.0)));
    near(peak, -15.0, 0.1);
}

#[test]
fn knee_reduces_by_w_over_8_at_the_threshold() {
    // (1 - 1/r) * W / 8 = 0.5625 dB
    let mut c = comp_chain(&[("thresh", lin(-18.0)), ("ratio", 4.0), ("knee", 6.0)]);
    let gr = reductions(&mut c, 24_000, |i| square(i, lin(-18.0)));
    near(gr[gr.len() - 1], 0.5625, 0.1);
}

#[test]
fn a_sine_reads_about_a_decibel_under_its_peak() {
    let mut c = comp_chain(&[("thresh", lin(-18.0)), ("ratio", 4.0), ("knee", 0.0)]);
    let sine = |i: usize| lin(-6.0) * (std::f32::consts::TAU * 1000.0 * i as f32 / SR).sin();
    let peak = peak_db(&mut c, 48_000, sine);
    assert!(peak > -14.3 && peak < -13.7, "{peak}");
}

#[test]
fn attack_and_release_are_63_percent_time_constants() {
    let (attack, release) = (20.0f32, 100.0f32);
    let over = [
        ("thresh", lin(-18.0)),
        ("ratio", 4.0),
        ("knee", 0.0),
        ("attack", attack),
        ("release", release),
    ];
    let ms = |t: f32| (t * 0.001 * SR) as usize;
    let at = 24_000;
    let loud = lin(-6.0);
    let quiet = lin(-40.0);
    let final_gr = 9.0;

    // a step up: 63 % of the final reduction lies between 0.9 and 1.1 times
    // the attack time
    let mut c = comp_chain(&over);
    let gr = reductions(&mut c, at + ms(300.0), |i| {
        square(i, if i < at { quiet } else { loud })
    });
    assert!(gr[at - 1] < 0.01, "{}", gr[at - 1]);
    let (lo, hi) = (gr[at + ms(attack * 0.9)], gr[at + ms(attack * 1.1)]);
    assert!(
        lo <= 0.632 * final_gr + 0.1 && hi >= 0.632 * final_gr - 0.1,
        "{lo} {hi}"
    );
    assert!(gr[at + ms(300.0) - 1] > 0.99 * final_gr);

    // a step down
    let mut c = comp_chain(&over);
    let gr = reductions(&mut c, at + ms(600.0), |i| {
        square(i, if i < at { loud } else { quiet })
    });
    near(gr[at - 1], final_gr, 0.1);
    let fell = |i: usize| final_gr - gr[at + i];
    let (lo, hi) = (fell(ms(release * 0.9)), fell(ms(release * 1.1)));
    assert!(
        lo <= 0.632 * final_gr + 0.1 && hi >= 0.632 * final_gr - 0.1,
        "{lo} {hi}"
    );
}

#[test]
fn schp_lowers_the_reduction_on_a_low_input() {
    let sine50 = |i: usize| lin(-6.0) * (std::f32::consts::TAU * 50.0 * i as f32 / SR).sin();
    let rms = |schp: f32| {
        let mut c = comp_chain(&[
            ("thresh", lin(-24.0)),
            ("ratio", 8.0),
            ("knee", 0.0),
            ("schp", schp),
        ]);
        let mut sum = 0.0f64;
        for i in 0..48_000 {
            let mut f = [sine50(i)];
            c.process(&mut f, &FxCtx::alone());
            if i >= 24_000 {
                sum += f64::from(f[0] * f[0]);
            }
        }
        db((sum / 24_000.0).sqrt() as f32)
    };
    assert!(rms(200.0) > rms(20.0) + 3.0, "{} {}", rms(200.0), rms(20.0));
}

#[test]
fn a_stopped_key_is_silence_and_the_comp_opens() {
    // a ref that names the keys table: a loud key, then silence
    let mut chain = comp_chain(&[("thresh", lin(-30.0)), ("ratio", 8.0), ("release", 50.0)]);
    chain.set_ref(0, 0, KeyRef::Voice { index: 1 });
    let mut keys = vec![0.0f32; 8];
    let mut last = 1.0;
    for i in 0..48_000 {
        keys[1] = if i < 1000 { square(i, 0.8) } else { 0.0 };
        let mut f = [0.1];
        chain.process(&mut f, &FxCtx::new(SR, &keys, 2));
        last = f[0];
    }
    near(last, 0.1, 1e-3);
}

#[test]
fn refs_are_not_parameters() {
    let ty = FxType::Comp;
    assert_eq!(spec(ty).refs, 2);
    assert_eq!(ref_settings(ty).len(), 2);
    assert_eq!(param_of(ty, "sidechain"), None);
    assert_eq!(param_of(ty, "tap"), None);
    assert_eq!(own_settings(ty).len(), FX_PARAMS);
    assert_eq!(own_count(ty), 6);
    assert_eq!(param_of(ty, "thresh"), Some(0));
    // the other effects' parameters didn't move
    assert_eq!(param_of(FxType::Filter, "cutoff"), Some(0));
    assert_eq!(param_of(FxType::Drive, "amount"), Some(0));
    assert_eq!(param_of(FxType::Crush, "bits"), Some(0));
    assert_eq!(param_of(FxType::Loud, "phon"), Some(0));
    // a comp's `sidechain` and `tap`, a send's `to` and `pre`, and no others
    for &t in FxType::ALL {
        let refs = match spec(t).word {
            "comp" | "send" => 2,
            _ => 0,
        };
        assert_eq!(spec(t).refs, refs, "{}", spec(t).word);
    }
}

#[test]
fn key_index_lays_out_voices_groups_then_the_pre_keys() {
    // 3 voice slots and 2 group slots: 5 post keys, 5 pre keys
    let (voices, total) = (3, 10);
    let v = |index| KeyRef::Voice { index };
    let g = |index| KeyRef::Group { index };
    assert_eq!(key_index(KeyRef::None, false, voices, total), None);
    assert_eq!(key_index(v(2), false, voices, total), Some(2));
    assert_eq!(key_index(g(1), false, voices, total), Some(4));
    assert_eq!(key_index(v(2), true, voices, total), Some(7));
    assert_eq!(key_index(g(1), true, voices, total), Some(9));
    assert_eq!(key_index(g(2), false, voices, total), None);
}

// ---- through the engine ----

fn square_track(name: &str, channels: u32) -> AudioFile {
    let mut s = Vec::new();
    for i in 0..4800usize {
        for _ in 0..channels {
            s.push(if (i / 6).is_multiple_of(2) {
                16384
            } else {
                -16384
            });
        }
    }
    AudioFile::new(name, "wav", 48000, channels, 16, pcm(&s))
}

// a constant 1 kHz sine, a whole number of cycles long
fn sine_track(name: &str) -> AudioFile {
    let s: Vec<i16> = (0..4800)
        .map(|i| (8000.0 * (std::f32::consts::TAU * 1000.0 * i as f32 / SR).sin()) as i16)
        .collect();
    AudioFile::new(name, "wav", 48000, 1, 16, pcm(&s))
}

// a 2 ms click once a second
fn click_track(name: &str) -> AudioFile {
    let s: Vec<i16> = (0..48_000)
        .map(|i| if i < 96 { 29_000 } else { 0 })
        .collect();
    AudioFile::new(name, "wav", 48000, 1, 16, pcm(&s))
}

fn tracks() -> Vec<AudioFile> {
    vec![
        square_track("sq", 1),
        square_track("sqs", 2),
        sine_track("sine"),
        click_track("click"),
    ]
}

fn session(lines: &[&str]) -> (CmdProcessor, Conductor) {
    sample_rate::set(48_000);
    let (mut cp, mut c) = setup(2, tracks());
    c.apply(cp.boot());
    for l in lines {
        run(&mut cp, &mut c, l);
    }
    (cp, c)
}

fn left(out: &[f32]) -> Vec<f32> {
    out.chunks(2).map(|f| f[0]).collect()
}

fn rms_db(x: &[f32]) -> f32 {
    db((x.iter().map(|s| f64::from(s * s)).sum::<f64>() / x.len() as f64).sqrt() as f32)
}

// what `lines` play, `frames` long, both channels
fn play(lines: &[&str], frames: usize) -> Vec<f32> {
    let (_cp, mut c) = session(lines);
    render(&mut c, 2, frames)
}

const PAD: &str = "voice pad from \"sine\" loop=forward gain=0.5";
const KICK: &str = "voice kick from \"click\" loop=forward";
const COMP_ON_KICK: &str =
    "pad { comp c thresh=-12db ratio=8 knee=0 attack=1ms release=200ms sidechain=kick }";
// the pad keyed by the kick
const DIP: [&str; 5] = [PAD, KICK, COMP_ON_KICK, "start pad", "start kick"];

#[test]
fn a_keyed_pad_dips_on_each_click_and_recovers() {
    let out = left(&play(&DIP, 110_000));
    for onset in [48_000usize, 96_000] {
        let before = rms_db(&out[onset - 2400..onset]);
        let after = rms_db(&out[onset + 240..onset + 240 + 1200]);
        assert!(after < before - 3.0, "{onset}: {after} vs {before}");
        // a release later it is most of the way back
        let back = rms_db(&out[onset + 9600..onset + 9600 + 1200]);
        assert!(back > before - 2.6, "{onset}: {back} vs {before}");
    }
    // the stretch before the next click: fully open
    let calm = rms_db(&out[96_000 - 2400..96_000]);
    let open = rms_db(&left(&play(&[PAD, "start pad"], 4800))[2400..]);
    near(calm, open, 0.5);
}

#[test]
fn without_a_sidechain_it_does_not_dip() {
    let out = left(&play(
        &[
            PAD,
            KICK,
            COMP_ON_KICK,
            "pad.c sidechain=none",
            "start pad",
            "start kick",
        ],
        100_000,
    ));
    let before = rms_db(&out[48_000 - 2400..48_000]);
    let after = rms_db(&out[48_000 + 240..48_000 + 240 + 1200]);
    near(after, before, 0.5);
}

#[test]
fn a_stopped_key_voice_or_group_does_not_dip() {
    let tail = |lines: &[&str]| {
        let out = left(&play(lines, 100_000));
        rms_db(&out[90_000..96_000])
    };
    let open = tail(&[PAD, "start pad"]);
    // stopped before the first frame: the key is silence throughout
    let stopped = tail(&[
        PAD,
        KICK,
        COMP_ON_KICK,
        "start pad",
        "start kick",
        "stop kick",
    ]);
    near(stopped, open, 0.3);
    let grouped = tail(&[
        PAD,
        KICK,
        "group drums { kick }",
        "pad { comp c thresh=-12db ratio=8 knee=0 attack=1ms release=200ms sidechain=drums.kick }",
        "start pad",
        "start drums",
        "stop drums",
    ]);
    near(grouped, open, 0.3);
}

#[test]
fn a_key_that_stops_lets_go_within_the_release() {
    // the kick stops 10 ms in: the reduction it left falls by about 63 % in
    // one release (200 ms), and is gone after a few
    let open = rms_db(&left(&play(&[PAD, "start pad"], 4800))[2400..]);
    let (mut cp, mut c) = session(&DIP);
    render(&mut c, 2, 480);
    run(&mut cp, &mut c, "stop kick");
    let out = left(&render(&mut c, 2, 48_000));
    let reduction = |from: usize| open - rms_db(&out[from..from + 1200]);
    let (now, after_one) = (reduction(0), reduction(9_600));
    assert!(now > 1.5, "{now}");
    assert!(
        after_one < 0.5 * now && after_one > 0.2 * now,
        "{now} then {after_one}"
    );
    near(reduction(40_000), 0.0, 0.3);
}

#[test]
fn render_order_does_not_matter() {
    // the key is the previous frame's, so which voice renders first can't
    // change a sample
    let kick_first = play(
        &[KICK, PAD, COMP_ON_KICK, "start pad", "start kick"],
        60_000,
    );
    let pad_first = play(
        &[PAD, KICK, COMP_ON_KICK, "start pad", "start kick"],
        60_000,
    );
    assert_eq!(kick_first, pad_first);
}

// ---- key tables and removal ----

fn voice_index(cp: &CmdProcessor, name: &str) -> usize {
    cp.engine_state.voice_id(name).unwrap().index()
}

#[test]
fn counting_keys_follows_references_comps_and_owners() {
    let (mut cp, mut c) = session(&[PAD, KICK, COMP_ON_KICK]);
    let kick = voice_index(&cp, "kick");
    assert!(c.any_key && c.is_key[kick]);
    // the pre key isn't read
    assert!(!c.is_key[c.is_key.len() / 2 + kick]);

    // removing the comp takes the key voice off the slow path
    run(&mut cp, &mut c, "remove pad.c");
    assert!(!c.any_key && c.is_key.iter().all(|k| !k));
    run(&mut cp, &mut c, COMP_ON_KICK);
    assert!(c.any_key && c.is_key[kick]);
    // taking the sidechain away
    run(&mut cp, &mut c, "pad.c sidechain=none");
    assert!(!c.any_key);
    run(&mut cp, &mut c, "pad.c sidechain=kick tap=pre");
    assert!(c.any_key && !c.is_key[kick] && c.is_key[c.is_key.len() / 2 + kick]);
    // removing its owner does too
    run(&mut cp, &mut c, "remove pad");
    assert!(!c.any_key && c.is_key.iter().all(|k| !k));

    // a group's comp, and its owner going
    run(&mut cp, &mut c, "voice v from \"sine\"");
    run(&mut cp, &mut c, "group pads { v }");
    run(&mut cp, &mut c, "pads { comp c sidechain=kick }");
    assert!(c.any_key && c.is_key[kick]);
    run(&mut cp, &mut c, "remove pads");
    assert!(!c.any_key && c.is_key.iter().all(|k| !k));
}

#[test]
fn removing_the_key_voice_clears_the_reference() {
    let (mut cp, mut c) = session(&[PAD, KICK, COMP_ON_KICK]);
    run(&mut cp, &mut c, "remove kick");
    assert!(!c.any_key);
    assert_eq!(
        c.voices
            .iter()
            .map(|(_, v)| v.fx.refs().count())
            .sum::<usize>(),
        0
    );
    // the mirror says so too
    assert!(
        cp.state(None)
            .unwrap()
            .lines()
            .all(|l| !l.contains("sidechain"))
    );
}

#[test]
fn after_the_key_is_removed_the_comp_compresses_its_own_input() {
    let pad = "voice pad from \"sq\" loop=forward gain=0.5";
    let own = "pad { comp c thresh=-30db ratio=4 knee=0 attack=2ms }";
    // a silent key: nothing to compress yet
    let (mut cp, mut c) = session(&[
        pad,
        "voice kick from \"click\" loop=forward gain=0",
        "pad { comp c thresh=-30db ratio=4 knee=0 attack=2ms sidechain=kick }",
        "start pad",
        "start kick",
    ]);
    let before = left(&render(&mut c, 2, 12_000));
    run(&mut cp, &mut c, "remove kick");
    render(&mut c, 2, 12_000);
    let after = left(&render(&mut c, 2, 12_000));
    // what the same comp makes of its own input from the start
    let own_out = left(&play(&[pad, own, "start pad"], 36_000));
    let (open, once) = (rms_db(&before[6_000..]), rms_db(&after));
    assert!(open - once > 3.0, "{open} {once}");
    near(once, rms_db(&own_out[24_000..]), 0.2);
}

#[test]
fn a_waiting_removal_unkeys_the_comp_only_when_it_applies() {
    let (mut cp, mut c) = session(&[PAD, KICK, COMP_ON_KICK]);
    let kick = voice_index(&cp, "kick");
    let mut events = crate::audio_processing::test_util::rx(&mut c);
    run(&mut cp, &mut c, "wait 1 by main then remove kick");
    for l in ["start pad", "start kick", "start main"] {
        run(&mut cp, &mut c, l);
    }
    render(&mut c, 2, 20_000);
    // not yet: the key is still there
    assert!(c.any_key);
    render(&mut c, 2, 8_000);
    assert!(!c.any_key);
    for e in events.events() {
        if let crate::audio_processing::engine::Event::ScheduleFired {
            seq_no,
            total,
            applied,
        } = e
        {
            cp.engine_state.note_schedule_fired(seq_no, total, applied);
        }
    }
    let notes = cp.engine_state.take_notes();
    assert!(
        notes
            .iter()
            .any(|n| n.contains("W110") && n.contains("pad.c: kick is gone")),
        "{notes:?}"
    );

    // a new voice that takes kick's arena index isn't read as the key
    run(&mut cp, &mut c, "voice newbie from \"click\" loop=forward");
    run(&mut cp, &mut c, "start newbie");
    assert!(!c.any_key);
    assert_eq!(voice_index(&cp, "newbie"), kick);
    let out = left(&render(&mut c, 2, 50_000));
    // the pad never dips on newbie's clicks: the same level before and after
    let before = rms_db(&out[48_000 - 2400..48_000]);
    let after = rms_db(&out[48_000 + 240..48_000 + 240 + 1200]);
    near(after, before, 1.0);
}

#[test]
fn a_waiting_sidechain_applies_when_it_is_due() {
    let (mut cp, mut c) = session(&[PAD, KICK, "pad { comp c }"]);
    run(
        &mut cp,
        &mut c,
        "wait 1 by main then pad.c sidechain=kick tap=pre",
    );
    run(&mut cp, &mut c, "start main");
    render(&mut c, 2, 20_000);
    assert!(!c.any_key);
    render(&mut c, 2, 8_000);
    let kick = voice_index(&cp, "kick");
    assert!(c.any_key && c.is_key[c.is_key.len() / 2 + kick]);
}

#[test]
fn a_render_without_keys_is_unchanged_by_a_removed_sidechain() {
    let plain = play(&[PAD, KICK, "start pad", "start kick"], 20_000);
    let (_cp, mut c) = session(&[
        PAD,
        KICK,
        "pad { comp c sidechain=kick mix=0 }",
        "pad.c sidechain=none",
        "remove pad.c",
        "start pad",
        "start kick",
    ]);
    assert!(!c.any_key);
    assert_eq!(render(&mut c, 2, 20_000), plain);
    // and a comp that never had a sidechain (mix 0 passes the dry frame)
    let (_cp, mut c) = session(&[PAD, KICK, "pad { comp c mix=0 }", "start pad", "start kick"]);
    assert_eq!(render(&mut c, 2, 20_000), plain);
}

// ---- one detector ----

// the gain reduction in dB a comp makes of the 4 kHz square: on the voice
// itself (own input), or on a pad keyed by a copy of the square on another
// voice; both panned `pan`
fn detector_reduction(sidechain: bool, pan: &str) -> f32 {
    let frames = 24_000;
    let tail = |x: &[f32]| rms_db(&x[12_000..]);
    let comp = "thresh=-18db ratio=4 knee=0";
    if !sidechain {
        let s = format!("voice s from \"sq\" loop=forward pan={pan}");
        let dry = left(&play(&[&s, "start s"], frames));
        let wet = left(&play(
            &[&s, &format!("s {{ comp c {comp} }}"), "start s"],
            frames,
        ));
        return tail(&dry) - tail(&wet);
    }
    let pad = format!("voice p from \"sq\" loop=forward gain=0.5 pan={pan}");
    let key = format!("voice k from \"sq\" loop=forward pan={pan}");
    let dry = left(&play(&[&pad, "start p"], frames));
    let both = left(&play(
        &[
            &pad,
            &key,
            &format!("p {{ comp c {comp} sidechain=k }}"),
            "start p",
            "start k",
        ],
        frames,
    ));
    let key_only = left(&play(&[&key, "start k"], frames));
    let wet: Vec<f32> = both.iter().zip(&key_only).map(|(a, b)| a - b).collect();
    tail(&dry) - tail(&wet)
}

#[test]
fn own_input_and_a_copy_as_sidechain_give_the_same_reduction() {
    for pan in ["0", "-1"] {
        let (own, side) = (
            detector_reduction(false, pan),
            detector_reduction(true, pan),
        );
        assert!(own > 3.0, "pan {pan}: {own}");
        near(side, own, 0.1);
    }
}

// ---- the tap choice ----

// the pad's own gain reduction in dB (its dry rms over its wet), with the
// pad keyed by `source`: the wet pad is what the whole mix has beyond the
// key's own sound, rendered alone (the key voice makes the same sound with
// or without a comp listening to it)
fn pad_reduction(key_setup: &[&str], comp_line: &str, key_alone: &[&str]) -> f32 {
    let frames = 24_000;
    let dry = left(&play(
        &["voice pad from \"sqs\" loop=forward gain=0.5", "start pad"],
        frames,
    ));
    let mut lines = vec!["voice pad from \"sqs\" loop=forward gain=0.5"];
    lines.extend(key_setup);
    lines.push(comp_line);
    lines.push("start pad");
    lines.push("start k");
    let both = left(&play(&lines, frames));
    let mut only = key_alone.to_vec();
    only.push("start k");
    let key = left(&play(&only, frames));
    let wet: Vec<f32> = both.iter().zip(&key).map(|(a, b)| a - b).collect();
    rms_db(&dry[12_000..]) - rms_db(&wet[12_000..])
}

const COMP_SIDE: &str = "pad { comp c thresh=-18db ratio=4 knee=0 sidechain=k }";
const COMP_PRE: &str = "pad { comp c thresh=-18db ratio=4 knee=0 sidechain=k tap=pre }";
const KEY1: [&str; 1] = ["voice k from \"sqs\" loop=forward"];
const KEY0: [&str; 1] = ["voice k from \"sqs\" loop=forward gain=0"];

#[test]
fn a_silent_voice_keys_nothing_post_and_the_same_as_a_loud_one_pre() {
    let loud = pad_reduction(&KEY1, COMP_SIDE, &KEY1);
    assert!(loud > 3.0, "{loud}");
    let ghost_post = pad_reduction(&KEY0, COMP_SIDE, &KEY0);
    assert!(ghost_post.abs() < 0.05, "{ghost_post}");
    let ghost_pre = pad_reduction(&KEY0, COMP_PRE, &KEY0);
    near(ghost_pre, loud, 0.1);
}

#[test]
fn a_groups_pre_key_ignores_its_gain_and_effects() {
    let group_plain = ["voice k from \"sqs\" loop=forward", "group g { k }"];
    // the group's key is the bus: name the group, and start it
    let comp_g =
        |tap: &str| format!("pad {{ comp c thresh=-18db ratio=4 knee=0 sidechain=g {tap} }}");
    let loud = {
        let c = comp_g("tap=post");
        grouped_reduction(&group_plain, &c, &[])
    };
    let shaped = {
        let c = comp_g("tap=pre");
        grouped_reduction(
            &group_plain,
            &c,
            &["g gain=0", "g { filter lo type=lp cutoff=100 }"],
        )
    };
    assert!(loud > 3.0, "{loud}");
    near(shaped, loud, 0.1);
    // post does follow them
    let quiet = {
        let c = comp_g("tap=post");
        grouped_reduction(&group_plain, &c, &["g gain=0"])
    };
    assert!(quiet.abs() < 0.05, "{quiet}");
}

fn grouped_reduction(setup_lines: &[&str], comp: &str, after: &[&str]) -> f32 {
    let frames = 24_000;
    let pad = "voice pad from \"sqs\" loop=forward gain=0.5";
    let dry = left(&play(&[pad, "start pad"], frames));
    let run_with = |with_comp: bool| {
        let mut lines = vec![pad];
        lines.extend(setup_lines);
        if with_comp {
            lines.push(comp);
        }
        lines.extend(after);
        lines.push("start pad");
        lines.push("start g");
        left(&play(&lines, frames))
    };
    // the group's own sound is the same in both, so it cancels
    let wet: Vec<f32> = run_with(true)
        .iter()
        .zip(run_with(false))
        .map(|(a, b)| a - b + 0.0)
        .collect();
    // `run_with(false)` has pad dry plus the group; the difference is the
    // wet pad minus the dry pad
    let diff_rms = rms_db(&wet[12_000..]);
    let dry_rms = rms_db(&dry[12_000..]);
    // wet = dry * g  =>  diff = dry * (g - 1)
    let g = 1.0 - lin(diff_rms - dry_rms);
    -db(g)
}

#[test]
fn tap_pre_without_a_sidechain_changes_nothing() {
    let lines = |tap: &str| {
        play(
            &[
                "voice pad from \"sqs\" loop=forward gain=0.5",
                &format!("pad {{ comp c thresh=-30db ratio=4 knee=0 {tap} }}"),
                "start pad",
            ],
            12_000,
        )
    };
    assert_eq!(lines("tap=pre"), lines("tap=post"));
}

#[test]
fn a_waiting_removal_of_a_comp_and_its_key_together_says_nothing() {
    let (mut cp, mut c) = session(&[
        PAD,
        KICK,
        "group drums { kick }",
        "drums { comp c sidechain=drums.kick }",
        "pad { comp d sidechain=drums.kick }",
    ]);
    let mut events = crate::audio_processing::test_util::rx(&mut c);
    run(&mut cp, &mut c, "wait 1 by main then remove drums");
    for l in ["start pad", "start drums", "start main"] {
        run(&mut cp, &mut c, l);
    }
    render(&mut c, 2, 28_000);
    for e in events.events() {
        if let crate::audio_processing::engine::Event::ScheduleFired {
            seq_no,
            total,
            applied,
        } = e
        {
            cp.engine_state.note_schedule_fired(seq_no, total, applied);
        }
    }
    let notes = cp.engine_state.take_notes();
    // pad.d survives and says so; drums.c went with its group
    assert!(
        notes
            .iter()
            .any(|n| n.contains("pad.d: drums.kick is gone")),
        "{notes:?}"
    );
    assert!(notes.iter().all(|n| !n.contains("drums.c")), "{notes:?}");
}

// renders `frames`, then tells the mirror which waiting lines ran, and gives
// the notes it has for the user
fn settle(
    cp: &mut CmdProcessor,
    c: &mut Conductor,
    events: &mut crate::audio_processing::engine::EngineRx,
    frames: usize,
) -> Vec<String> {
    render(c, 2, frames);
    for e in events.events() {
        if let crate::audio_processing::engine::Event::ScheduleFired {
            seq_no,
            total,
            applied,
        } = e
        {
            cp.engine_state.note_schedule_fired(seq_no, total, applied);
        }
    }
    cp.engine_state.take_notes()
}

#[test]
fn a_ref_only_a_waiting_line_set_is_not_lost_by_a_waiting_removal() {
    // the sidechain line (4 beats) never runs: the key goes at 1 beat
    let (mut cp, mut c) = session(&[PAD, KICK, "pad { comp c }"]);
    let mut events = crate::audio_processing::test_util::rx(&mut c);
    run(&mut cp, &mut c, "wait 4 by main then pad.c sidechain=kick");
    run(&mut cp, &mut c, "wait 1 by main then remove kick");
    run(&mut cp, &mut c, "start main");
    let notes = settle(&mut cp, &mut c, &mut events, 28_000);
    assert!(!c.any_key);
    assert!(notes.iter().all(|n| !n.contains("W110")), "{notes:?}");

    // the sidechain line runs first (1 beat), then the key goes (2 beats)
    let (mut cp, mut c) = session(&[PAD, KICK, "pad { comp c }"]);
    let mut events = crate::audio_processing::test_util::rx(&mut c);
    run(&mut cp, &mut c, "wait 1 by main then pad.c sidechain=kick");
    run(&mut cp, &mut c, "wait 2 by main then remove kick");
    run(&mut cp, &mut c, "start main");
    let notes = settle(&mut cp, &mut c, &mut events, 28_000);
    assert!(c.any_key);
    let notes2 = settle(&mut cp, &mut c, &mut events, 28_000);
    assert!(!c.any_key);
    let all: Vec<&String> = notes.iter().chain(&notes2).collect();
    assert!(
        all.iter().any(|n| n.contains("W110 pad.c: kick is gone")),
        "{all:?}"
    );
}

#[test]
fn a_tap_alone_leaves_no_engine_reference_to_a_pending_voice() {
    // the waiting line that makes the voice and points at it never runs; a
    // tap typed meanwhile must not have sent that voice's id to the engine
    let (mut cp, mut c) = session(&[PAD, KICK, "pad { comp c }"]);
    run(
        &mut cp,
        &mut c,
        "wait 4 by main then voice x from \"click\" loop=forward and pad.c sidechain=x",
    );
    run(&mut cp, &mut c, "pad.c tap=pre");
    assert!(!c.any_key);
    assert_eq!(
        c.voices
            .iter()
            .map(|(_, v)| v.fx.refs().count())
            .sum::<usize>(),
        0
    );
    // a typed sidechain after the tap reads the pre key
    run(&mut cp, &mut c, "pad.c sidechain=kick");
    let kick = voice_index(&cp, "kick");
    assert!(c.any_key && !c.is_key[kick] && c.is_key[c.is_key.len() / 2 + kick]);
    // and taking the tap away moves it back
    run(&mut cp, &mut c, "pad.c tap=post");
    assert!(c.is_key[kick] && !c.is_key[c.is_key.len() / 2 + kick]);
}
