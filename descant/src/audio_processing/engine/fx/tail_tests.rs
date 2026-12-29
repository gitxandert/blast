//! SPACEa: echoes that ring out after `stop` and `pause`, `remove` and `cut`
//! with their 5 ms fade, and lines that wait. The rig is `delay_tests.rs`'s.

use super::delay_tests::{A, BEAT, Rig, echo, heard, near, only_at, peak, step};

const K: &str = "voice k from \"click\"";
const ECHOES: &str = "k { delay d time=1b fb=0.5 tone=20000 mix=1 }";
const S: &str = "voice s from \"sine\" loop=forward";
const DC: &str = "voice v from \"dc\"";
/// 5 ms at 48 kHz.
const FADE: usize = 240;

// `out` starts on the first frame after a `cut` or `remove`; the frame before
// held `from`. It ramps to 0 over `FADE` frames and stays there.
pub(super) fn faded(out: &[f32], from: f32) {
    for (i, &s) in out.iter().enumerate() {
        let want = from * (1.0 - (i as f32 + 0.5) / FADE as f32).max(0.0);
        near(
            s,
            want,
            2.0 * from / FADE as f32 + 1e-4,
            &format!("fade {i}"),
        );
    }
    assert!(out.len() > FADE + 2);
    assert_eq!(peak(&out[FADE + 2..]), 0.0, "silent after the fade");
}

// ---- tails ----

// the click is all the voice has to say: stopping it afterwards with `how`
// must change nothing
fn changes_nothing(lines: &[&str], how: &str) {
    let mut through = Rig::new(1, lines);
    let want = through.play(3 * BEAT + 100);
    let mut cut_short = Rig::new(1, lines);
    let mut got = cut_short.play(400);
    cut_short.say(how);
    got.extend(cut_short.play(3 * BEAT - 300));
    near(echo(&got, BEAT), echo(&want, BEAT), 1e-4, how);
    assert!(peak(&got[BEAT - 3..BEAT + 4]) > 0.05, "{how}: no echo");
    for (f, (g, w)) in got.iter().zip(&want).enumerate() {
        near(*g, *w, 1e-4, &format!("{how}, frame {f}"));
    }
}

#[test]
fn stop_rings_out() {
    changes_nothing(&[K, ECHOES, "start k"], "stop k");
    changes_nothing(&[K, ECHOES, "start k"], "stop all");
}

#[test]
fn pause_rings_out() {
    changes_nothing(&[K, ECHOES, "start k"], "pause k");
}

#[test]
fn stop_stops_the_dry_sound_and_keeps_what_was_written() {
    let lines = [S, "s { delay d time=125ms fb=0 mix=0.5 }", "start s"];
    let dry = heard(&[S, "start s"], 24_000);
    let mut rig = Rig::new(1, &lines);
    rig.play(12_000);
    rig.say("stop s");
    let out = rig.play(12_000);
    // 6000 more frames of echo (half, as mix says), no dry sound
    for i in 0..5990 {
        near(out[i], 0.5 * dry[6000 + i], 2e-3, &format!("echo {i}"));
    }
    assert!(peak(&out[6010..]) < 1e-4, "{}", peak(&out[6010..]));
}

#[test]
fn a_ringing_voice_runs_no_seq() {
    let mut rig = Rig::new(
        1,
        &[
            K,
            "k { delay d time=0.25b fb=0 mix=0.5; seq s 1 2 3 4 }",
            "start k",
        ],
    );
    let first = rig.play(400);
    assert!(peak(&first) > 0.1, "the seq plays: {}", peak(&first));
    rig.say("stop k");
    let out = rig.play(4 * BEAT);
    // one echo of the hit at frame 0, and no hit after it
    only_at(&out, &[6000 - 400]);
    near(echo(&out, 6000 - 400), 0.5 * A, 0.005, "the echo");
}

#[test]
fn group_stop_rings_through_the_group_chain() {
    let lines = [
        K,
        "group g { k }",
        "g { delay d time=1b fb=0.5 tone=20000 mix=1; filter lo type=lp cutoff=1000 }",
        "g gain=0.5",
        "start g",
    ];
    // the filter spreads the echo, so compare with the run that goes on
    let mut through = Rig::new(1, &lines);
    let want = through.play(3 * BEAT);
    let mut stopped = Rig::new(1, &lines);
    let mut got = stopped.play(400);
    stopped.say("stop g");
    got.extend(stopped.play(3 * BEAT - 400));
    let first = &got[BEAT - 3..BEAT + 200];
    near(first.iter().sum(), 0.5 * A, 0.01, "chain and group gain");
    assert!(peak(first) < 0.2 * A, "filtered: {}", peak(first));
    for (g, w) in got.iter().zip(&want) {
        near(*g, *w, 1e-4, "as if it went on");
    }
}

#[test]
fn member_rings_in_its_group() {
    // the member alone, its group running; then the whole group stopped
    for how in ["stop g.k", "stop g"] {
        let mut rig = Rig::new(1, &[K, "group g { k }", "g gain=0.5"]);
        rig.lines(&["g.k { delay d time=1b fb=0 mix=1 }", "start g"]);
        rig.play(400);
        rig.say(how);
        let out = rig.play(2 * BEAT);
        near(echo(&out, BEAT - 400), 0.5 * A, 0.005, how);
        only_at(&out, &[BEAT - 400]);
    }
}

#[test]
fn a_ringing_voice_keys_a_comp_after_its_chain_only() {
    let dip = |tap: &str| {
        let kick = [
            "voice k from \"burst\"",
            "k { delay d time=500ms fb=0 mix=1 }",
        ];
        let comp = format!(
            "s {{ comp c thresh=-30db ratio=8 knee=0 attack=0.1ms release=50ms \
             sidechain=k tap={tap} }}"
        );
        // the burst is over (200 frames) when the voice is stopped
        let run = |pad: bool| {
            let mut rig = Rig::new(1, &kick);
            if pad {
                rig.lines(&[S, &comp, "start s"]);
            }
            rig.say("start k");
            let mut out = rig.play(400);
            rig.say("stop k");
            out.extend(rig.play(26_000));
            out
        };
        let pad: Vec<f32> = run(true)
            .iter()
            .zip(run(false))
            .map(|(a, b)| a - b)
            .collect();
        // 4800 frames are 44 periods of the pad, and by 19220 the comp is
        // long over the burst at the start
        let rms = |a: usize| (pad[a..a + 200].iter().map(|s| s * s).sum::<f32>() / 200.0).sqrt();
        rms(24_020) / rms(24_020 - 4800)
    };
    let post = dip("post");
    assert!(post < 0.7, "the echo keys the comp: {post}");
    near(dip("pre"), 1.0, 0.05, "the pre key is silent");
}

#[test]
fn a_buffer_records_a_ringing_voice() {
    let mut rig = Rig::new(
        1,
        &[
            K,
            "k { delay d time=125ms fb=0 mix=1 }",
            "buffer take from=k length=24000f",
            "start k take",
        ],
    );
    rig.play(400);
    rig.say("stop k");
    rig.play(30_000);
    rig.lines(&["remove k", "voice re from take", "start re"]);
    let out = rig.play(12_000);
    near(echo(&out, 6000), A, 0.01, "the echo is in the take");
}

#[test]
fn start_keeps_old_echoes() {
    let mut rig = Rig::new(1, &[K, ECHOES, "start k"]);
    let mut out = rig.play(400);
    rig.say("stop k");
    out.extend(rig.play(12_000 - 400));
    rig.say("start k");
    out.extend(rig.play(3 * BEAT));
    near(echo(&out, BEAT), A, 0.005, "old note");
    near(echo(&out, BEAT + 12_000), A, 0.005, "new note");
    near(echo(&out, 2 * BEAT), A / 2.0, 0.005, "old note again");
}

#[test]
fn start_and_resume_do_not_clear_what_follows_a_ringing_delay() {
    let lines = [
        S,
        "s { delay d time=125ms fb=0.5 mix=1; filter lo type=lp cutoff=200 q=4 }",
        "start s",
    ];
    for (off, on) in [("stop s", "start s"), ("pause s", "resume s")] {
        let run = |again: bool| {
            let mut rig = Rig::new(1, &lines);
            rig.play(12_000);
            rig.say(off);
            rig.play(3000);
            if again {
                rig.say(on);
            }
            rig.play(5000)
        };
        let (rung, restarted) = (run(false), run(true));
        assert!(peak(&rung) > 0.01);
        // for one delay time the new notes aren't heard yet
        for (a, b) in restarted.iter().zip(&rung) {
            near(*a, *b, 1e-4, on);
        }
    }
}

#[test]
fn stop_effect_kills_echoes() {
    let dry = heard(&[S, "start s"], 36_000);
    let mut rig = Rig::new(
        1,
        &[S, "s { delay d time=125ms fb=0.9 mix=0.5 }", "start s"],
    );
    rig.play(12_000);
    rig.say("stop s.d");
    let out = rig.play(12_000);
    for (i, s) in out.iter().enumerate() {
        near(*s, dry[12_000 + i], 1e-4, "bypassed");
    }
    rig.say("start s.d");
    let out = rig.play(5900);
    for (i, s) in out.iter().enumerate() {
        near(*s, 0.5 * dry[24_000 + i], 1e-3, "nothing old comes back");
    }
}

#[test]
fn stop_and_remove_effect_silence_a_ringing_voice_at_once() {
    for how in ["stop k.d", "remove k.d", "pause k.d"] {
        let mut rig = Rig::new(1, &[K, ECHOES, "start k"]);
        rig.play(400);
        rig.say("stop k");
        rig.play(400);
        rig.say(how);
        assert_eq!(peak(&rig.play(3 * BEAT)), 0.0, "{how}");
    }
}

#[test]
fn a_paused_effect_keeps_its_memory() {
    let mut rig = Rig::new(1, &[K, ECHOES, "start k"]);
    rig.play(400);
    rig.lines(&["stop k", "pause k.d"]);
    assert_eq!(peak(&rig.play(BEAT)), 0.0);
    rig.say("resume k.d");
    assert!(peak(&rig.play(2 * BEAT)) > 0.1);
}

#[test]
fn a_bypassed_delay_on_a_playing_voice_passes_dry() {
    let dry = heard(&[S, "start s"], 24_000);
    for how in ["pause s.d", "remove s.d"] {
        let mut rig = Rig::new(1, &[S, "s { delay d time=125ms fb=0.9 }", "start s"]);
        rig.play(12_000);
        rig.say(how);
        for (i, s) in rig.play(12_000).iter().enumerate() {
            near(*s, dry[12_000 + i], 1e-4, how);
        }
    }
}

#[test]
fn ringing_goes_quiet_and_sleeps() {
    let mut rig = Rig::new(1, &[K, "k { delay d time=0.25b fb=0.5 tone=20000 mix=1 }"]);
    rig.say("start k");
    rig.play(400);
    rig.say("stop k");
    let out = rig.play(8 * BEAT);
    // echo n (every 6000) is 0.5ⁿ: -90 dB is passed at n = 14
    assert!(peak(&out[13 * 6000 - 410..13 * 6000 - 390]) > 3e-5);
    // by n = 25 it has long been asleep: exact silence, not 0.5ⁿ going on
    assert_eq!(peak(&out[150_000..]), 0.0);
}

#[test]
fn quiet_is_judged_over_a_whole_delay_time() {
    // two silent seconds lie between the click and its echo
    let mut rig = Rig::new(1, &[K, "k { delay d time=2s fb=0 mix=1 }", "start k"]);
    rig.play(400);
    rig.say("stop k");
    let out = rig.play(100_000);
    near(echo(&out, 96_000 - 400), A, 0.005, "not put to sleep early");
}

#[test]
fn longer_time_after_quiet_has_no_ghost() {
    let mut rig = Rig::new(1, &[K, "k { delay d time=0.25b fb=0 mix=1 }", "start k"]);
    rig.play(400);
    rig.say("stop k");
    rig.play(2 * BEAT);
    rig.say("k.d time=2b");
    rig.play(1000);
    rig.say("start k");
    let out = rig.play(3 * BEAT);
    near(echo(&out, 2 * BEAT), A, 0.005, "the new note");
    only_at(&out, &[2 * BEAT]);
}

// a looped sine through a delay of 6000 frames with `extra` modulating it,
// stopped at 12000: what rings must be what would have gone on
fn held(extra: &str) -> Vec<f32> {
    let fx = format!("s {{ delay d time=125ms fb=0 mix=1; {extra} }}");
    let mut rig = Rig::new(1, &[S, &fx, "start s"]);
    let mut out = rig.play(12_000);
    rig.say("stop s");
    out.extend(rig.play(5900));
    out
}

#[test]
fn held_lfo_on_stop_has_no_click() {
    // at 12000 a 1 Hz sine is at its top: gain 1 + 0.5
    let out = held("lfo w to=d.gain depth=0.5 freq=1hz");
    let amp = 0.25;
    near(peak(&out[11_000..11_999]), 1.5 * amp, 0.01, "before");
    near(peak(&out[12_000..12_500]), 1.5 * amp, 0.01, "just after");
    near(peak(&out[17_000..]), 1.5 * amp, 0.01, "held, not run on");
    assert!(step(&out[11_000..]) <= 1.1 * step(&out[9000..12_000]));
}

#[test]
fn held_env_and_env_on_time_on_stop_have_no_click() {
    let out = held("env e to=d.gain depth=0.5");
    let before = peak(&out[10_000..11_999]);
    near(peak(&out[12_000..]), before, 0.01, "env on gain");
    let out = held("env e to=d.time depth=3ms");
    assert!(
        step(&out[11_000..]) <= 1.1 * step(&out[9000..12_000]),
        "env on time: {}",
        step(&out[11_000..])
    );
}

#[test]
fn a_chorus_stopped_has_no_click() {
    let fx = "s { delay ch time=15ms fb=0 mix=1; lfo w to=ch.time depth=4ms freq=3s }";
    let mut rig = Rig::new(1, &[S, fx, "start s"]);
    let before = rig.play(36_000);
    rig.say("stop s");
    let mut out = before[35_000..].to_vec();
    // about 15 to 19 ms of echo are left
    out.extend(rig.play(700));
    assert!(peak(&out[1000..]) > 0.2);
    assert!(step(&out) <= 1.1 * step(&before[2000..]), "{}", step(&out));
}

#[test]
fn fb_glide_while_ringing() {
    let mut rig = Rig::new(1, &[K, "k { delay d time=0.25b fb=0.9 tone=20000 mix=1 }"]);
    rig.say("start k");
    rig.play(400);
    rig.say("stop k");
    rig.play(100);
    rig.say("k.d fb=0 over 0.1b");
    let out = rig.play(2 * BEAT);
    // written with the fb of the moment: after the glide one more echo is left
    near(echo(&out, 6000 - 500), A, 0.01, "first");
    assert!(peak(&out[20_000..]) < 1e-4, "{}", peak(&out[20_000..]));
}

#[test]
fn a_glide_started_before_stop_goes_on() {
    let mut rig = Rig::new(1, &[K, "k { delay d time=1b fb=0.5 tone=20000 mix=1 }"]);
    rig.lines(&["start k", "k.d gain=0 over 4b"]);
    rig.play(400);
    rig.say("stop k");
    let out = rig.play(4 * BEAT);
    // at 1b the gain has fallen a quarter of the way, at 2b half
    near(echo(&out, BEAT - 400), 0.75 * A, 0.01, "1b");
    near(echo(&out, 2 * BEAT - 400), 0.5 * A / 2.0, 0.01, "2b");
}

// ---- remove ----

#[test]
fn remove_fades_in_5ms() {
    let delay = "delay d mix=0";
    for (lines, how, from) in [
        (vec![DC, "v { delay d mix=0 }", "start v"], "remove v", A),
        // the delay is on the group, and on a member
        (
            vec![DC, "group g { v }", "g { delay d mix=0 }", "start g"],
            "remove g",
            A,
        ),
        (
            vec![DC, "group g { v }", "g.v { delay d mix=0 }", "start g"],
            "remove g",
            A,
        ),
        // a member goes: it fades inside its group's bus, under its gain
        (
            vec![
                DC,
                "group g { v }",
                "g.v { delay d mix=0 }",
                "g gain=0.5",
                "start g",
            ],
            "remove g.v",
            A / 2.0,
        ),
    ] {
        let mut rig = Rig::new(1, &lines);
        near(rig.play(1000)[999], from, 1e-3, &format!("{delay}: {how}"));
        rig.say(how);
        faded(&rig.play(600), from);
    }
}

#[test]
fn remove_while_ringing_is_gone_and_the_name_is_free() {
    let mut rig = Rig::new(1, &[K, ECHOES, "start k"]);
    rig.play(400);
    rig.say("stop k");
    rig.play(400);
    rig.lines(&["remove k", K, ECHOES]);
    assert_eq!(peak(&rig.play(3 * BEAT)), 0.0);
    rig.say("start k");
    near(
        echo(&rig.play(2 * BEAT), BEAT),
        A,
        0.005,
        "the new one works",
    );
}

// guard: passes before and after
#[test]
fn remove_without_a_delay_is_a_hard_cut() {
    for lines in [
        vec![DC, "start v"],
        vec![DC, "v { filter lo cutoff=20000 }", "start v"],
    ] {
        let mut rig = Rig::new(1, &lines);
        assert!(rig.play(1000)[999] > 0.45);
        rig.say("remove v");
        assert_eq!(peak(&rig.play(600)), 0.0);
    }
}

// guard: passes before and after
#[test]
fn stop_without_a_delay_is_silent_at_once() {
    for lines in [
        vec![DC, "v { filter lo cutoff=200 }", "start v"],
        vec![DC, "v { comp c }", "start v"],
        vec![DC, "group g { v }", "g { filter lo cutoff=200 }", "start g"],
    ] {
        let mut rig = Rig::new(1, &lines);
        assert!(peak(&rig.play(1000)) > 0.1);
        rig.say("stop all");
        assert_eq!(peak(&rig.play(600)), 0.0);
    }
}

// ---- cut ----

#[test]
fn cut_fades_everything_in_5ms() {
    for how in ["cut", "cut all", "cut v"] {
        let mut rig = Rig::new(1, &[DC, "start v"]);
        rig.play(1000);
        assert_eq!(rig.say(how), "", "{how}");
        faded(&rig.play(600), A);
    }
}

#[test]
fn cut_takes_the_echoes() {
    for how in ["cut", "cut s"] {
        let fx = "s { delay d time=125ms fb=0.9 mix=1 }";
        let mut rig = Rig::new(1, &[S, fx, "start s"]);
        let before = rig.play(12_000);
        rig.say(how);
        let out = rig.play(30_000);
        assert!(step(&out) <= step(&before) + before[11_999].abs() / 200.0);
        assert_eq!(peak(&out[FADE + 2..]), 0.0, "{how}");
        rig.say("start s");
        assert_eq!(peak(&rig.play(5900)), 0.0, "{how}: old echoes came back");
    }
}

#[test]
fn cut_of_a_ringing_or_paused_voice_takes_its_echoes() {
    for off in ["stop k", "pause k"] {
        let mut rig = Rig::new(1, &[K, ECHOES, "start k"]);
        rig.play(400);
        rig.say(off);
        rig.play(400);
        assert_eq!(rig.say("cut k"), "");
        assert_eq!(peak(&rig.play(3 * BEAT)), 0.0, "{off}");
        // as after `stop`, `resume` plays the click from the top, and no old
        // echo comes with it
        rig.say("resume k");
        let out = rig.play(2 * BEAT + 100);
        near(echo(&out, BEAT), A, 0.005, off);
        near(echo(&out, 2 * BEAT), A / 2.0, 0.005, off);
        only_at(&out, &[BEAT, 2 * BEAT]);
    }
}

#[test]
fn cut_of_one_leaves_the_others() {
    let mut rig = Rig::new(1, &[K, ECHOES, "voice j from \"click\""]);
    rig.lines(&["j { delay d time=0.75b fb=0 mix=1 }", "start k j"]);
    rig.play(400);
    rig.say("cut k");
    let out = rig.play(3 * BEAT);
    only_at(&out, &[18_000 - 400]);
    near(echo(&out, 18_000 - 400), A, 0.005, "j rings on");

    // and both, named in one line
    let mut rig = Rig::new(1, &[K, ECHOES, "voice j from \"click\""]);
    rig.lines(&["j { delay d mix=1 }", "start k j"]);
    rig.play(400);
    rig.say("cut k j");
    assert_eq!(peak(&rig.play(3 * BEAT)), 0.0);
}

#[test]
fn cut_of_a_group_takes_its_echoes_and_its_members() {
    let lines = [
        K,
        "voice j from \"click\"",
        "group g { k; j }",
        "g { delay d time=1b fb=0.5 mix=1 }",
        "g.k { delay e time=0.25b fb=0.5 mix=1 }",
        "start g",
    ];
    for off in [None, Some("stop g")] {
        let mut rig = Rig::new(1, &lines);
        rig.play(400);
        if let Some(off) = off {
            rig.say(off);
        }
        rig.say("cut g");
        assert_eq!(peak(&rig.play(3 * BEAT)), 0.0, "{off:?}");
        rig.say("start g");
        assert_eq!(peak(&rig.play(5900)), 0.0, "{off:?}: the member's memory");
    }
}

#[test]
fn cut_of_something_silent_does_nothing_and_says_nothing() {
    let mut rig = Rig::new(1, &[DC, "group g { v }", "start g"]);
    rig.lines(&[K, "k { delay d }"]);
    rig.play(100);
    assert_eq!(rig.say("cut k"), "");
    assert!(rig.play(600).iter().all(|s| *s == A), "the other goes on");
    rig.say("stop g");
    // the stop is heard before the cut: there is nothing left to fade
    rig.play(600);
    assert_eq!(rig.say("cut g"), "");
    assert_eq!(peak(&rig.play(600)), 0.0);
    let mut empty = Rig::new(1, &[]);
    assert_eq!(empty.say("cut"), "");
    assert_eq!(peak(&empty.play(600)), 0.0);
}

#[test]
fn a_cut_member_fades_in_its_groups_bus() {
    let mut rig = Rig::new(1, &[DC, "group g { v }", "g gain=0.5", "start g"]);
    near(rig.play(1000)[999], A / 2.0, 1e-3, "before");
    rig.say("cut g.v");
    faded(&rig.play(600), A / 2.0);
}

#[test]
fn a_second_fade_adds_to_what_is_left() {
    let mut rig = Rig::new(1, &[DC, "voice w from \"dc\"", "start v w"]);
    rig.play(1000);
    rig.say("cut v");
    let first = rig.play(120);
    near(first[119], A + A / 2.0, 0.02, "half of v's fade left");
    rig.say("cut w");
    let out = rig.play(600);
    // v's remaining half runs out while w's whole ramp begins
    near(out[0], A / 2.0 + A, 0.02, "both");
    assert!(out.windows(2).all(|w| w[1] <= w[0] + 1e-4), "only falls");
    assert!(step(&out) <= 4.0 * A / FADE as f32);
    assert_eq!(peak(&out[FADE + 2..]), 0.0);
}

#[test]
fn cut_at_a_beat() {
    for how in ["cut at 1", "cut v at 1"] {
        let mut rig = Rig::new(1, &[DC, "start v"]);
        rig.say(how);
        let out = rig.play(BEAT + 600);
        assert!(out[..BEAT - 2].iter().all(|s| *s == A), "{how}");
        let at = out.iter().position(|s| *s < A - 1e-4).expect("it fades");
        assert!(at.abs_diff(BEAT) <= 1, "{how}: {at}");
        faded(&out[at..], A);
    }
}

#[test]
fn then_cut() {
    let mut rig = Rig::new(1, &[DC, "start v", "v gain=0.5 over 1b then cut"]);
    let out = rig.play(BEAT + 600);
    near(out[BEAT - 10], A / 2.0, 0.01, "after the glide");
    assert_eq!(peak(&out[BEAT + FADE + 3..]), 0.0);
}

#[test]
fn cut_and_start_starts_anew() {
    let mut rig = Rig::new(1, &[K, "k { delay d time=0.25b fb=0 mix=0.5 }", "start k"]);
    rig.play(1000);
    rig.say("cut k and start k");
    let out = rig.play(BEAT);
    near(out[0], 0.5 * A, 0.003, "the new note");
    near(echo(&out, 6000), 0.5 * A, 0.003, "its echo");
    only_at(&out, &[0, 6000]);
}

#[test]
fn cut_leaves_waiting_lines() {
    let mut rig = Rig::new(1, &[DC, "start v at 1", "cut v"]);
    let out = rig.play(BEAT + 100);
    assert!(out[BEAT + 50] == A, "{}", out[BEAT + 50]);
    // `cut` alone stops `main` too, as `stop all` does: the line is held,
    // and runs once the clock does
    let run = |how: &str| {
        let mut rig = Rig::new(1, &[DC, "start v at 1", how]);
        let mut out = rig.play(2 * BEAT);
        rig.say("start main");
        out.extend(rig.play(2 * BEAT));
        out
    };
    let cut = run("cut");
    assert_eq!(cut, run("stop all"));
    assert_eq!(peak(&cut[..2 * BEAT]), 0.0, "held");
    assert!(cut[4 * BEAT - 1] == A, "{}", cut[4 * BEAT - 1]);
}

// ---- waiting lines ----

#[test]
fn a_waiting_line_makes_a_delay() {
    let mut rig = Rig::new(1, &[K]);
    rig.say("wait 1 by main then k { delay d time=0.25b fb=0 mix=1 }");
    assert!(!rig.cp.state(None).unwrap().contains("delay"));
    rig.play(BEAT + 100);
    assert!(rig.cp.state(None).unwrap().contains("delay d"));
    rig.say("start k");
    let out = rig.play(BEAT);
    only_at(&out, &[6000]);
    near(echo(&out, 6000), A, 0.005, "made and heard");
}

#[test]
fn waiting_lines_change_every_setting() {
    let mut rig = Rig::new(1, &[K, "k { delay d fb=0 mix=1 }"]);
    for line in [
        "k.d time=0.25b at 1",
        "k.d fb=0.5 at 1",
        "k.d tone=20000 at 1",
        "k.d length=8s at 1",
        "k.d gain=0.5 at 1",
        "k.d pingpong=yes at 1",
    ] {
        rig.say(line);
    }
    rig.play(BEAT + 100);
    let text = rig.cp.state(None).unwrap();
    for word in [
        "time=0.25b",
        "fb=0.5",
        "tone=20000",
        "length=8000ms",
        "gain=0.5",
        "pingpong=yes",
    ] {
        assert!(text.contains(word), "{word}: {text}");
    }
    rig.say("start k");
    let out = rig.play(BEAT);
    near(echo(&out, 6000), 0.5 * A, 0.005, "time and gain");
    near(echo(&out, 12_000), 0.25 * A, 0.005, "fb, tone off");
    // a waiting change to ms, and one of the mix
    rig.lines(&["k.d time=100ms at 1", "k.d mix=0.5 at 1"]);
    rig.play(4 * BEAT);
    rig.say("start k");
    let out = rig.play(BEAT);
    near(out[0], 0.5 * 0.5 * A, 0.005, "mix");
    near(echo(&out, 4800), 0.5 * 0.5 * A, 0.005, "ms");
}

#[test]
fn a_waiting_delay_is_dropped_with_its_owner() {
    let mut rig = Rig::new(1, &[K]);
    rig.say("wait 1 by main then k { delay d }");
    let said = rig.say("remove k");
    assert!(said.contains("W103"), "{said}");
    assert_eq!(peak(&rig.play(2 * BEAT)), 0.0);
    // the name and the slot are free
    rig.lines(&[K, ECHOES, "start k"]);
    near(echo(&rig.play(2 * BEAT), BEAT), A, 0.005, "a new one");
}

#[test]
fn a_waiting_change_is_dropped_with_its_delay() {
    for how in ["remove k.d", "remove k"] {
        let mut rig = Rig::new(1, &[K, ECHOES]);
        rig.say("k.d length=8s at 1");
        let said = rig.say(how);
        assert!(said.contains("W103"), "{how}: {said}");
        rig.play(2 * BEAT);
    }
}

#[test]
fn a_waiting_removal_of_a_ringing_voice() {
    let mut rig = Rig::new(1, &[K, ECHOES, "start k"]);
    rig.play(400);
    rig.say("stop k");
    rig.say("wait 0.5 by main then remove k");
    let out = rig.play(3 * BEAT);
    assert_eq!(peak(&out), 0.0, "gone before the first echo");
    assert!(!rig.cp.state(None).unwrap().contains("voice k"));
}

#[test]
fn a_dropped_waiting_length_leaves_the_echoes() {
    let mut rig = Rig::new(1, &[K, ECHOES, "start k"]);
    rig.play(400);
    rig.say("k gain=0.5 over 4b thenif k.d length=8s");
    rig.play(400);
    // cuts the glide short, so the rest of that line is dropped
    rig.say("k gain=1");
    let out = rig.play(5 * BEAT);
    near(echo(&out, BEAT - 800), A, 0.005, "first echo");
    near(echo(&out, 2 * BEAT - 800), A / 2.0, 0.005, "second echo");
    assert!(!rig.cp.state(None).unwrap().contains("length="));
}

#[test]
fn ungroup_keeps_the_members_and_drops_the_groups_echoes() {
    let lines = [
        K,
        DC,
        "group g { k; v }",
        "g { delay d time=1b fb=0.5 mix=0.5 }",
        "start g",
    ];
    let mut rig = Rig::new(1, &lines);
    rig.play(400);
    rig.say("ungroup g");
    let out = rig.play(3 * BEAT);
    // v sounds on, now dry; no echo of the click
    for (f, s) in out.iter().enumerate().skip(FADE + 2) {
        near(*s, A, 1e-4, &format!("frame {f}"));
    }
    assert!(!rig.cp.state(None).unwrap().contains("delay"));

    // and while the group rings
    let mut rig = Rig::new(1, &[K, "group g { k }", "g { delay d mix=1 }", "start g"]);
    rig.play(400);
    rig.say("stop g");
    rig.play(400);
    rig.say("ungroup g");
    let out = rig.play(3 * BEAT);
    assert_eq!(peak(&out[FADE + 2..]), 0.0);
}

#[test]
fn a_running_voice_whose_delay_went_quiet_has_no_ghost() {
    let mut rig = Rig::new(1, &[K, "k { delay d time=0.25b fb=0 mix=1 }", "start k"]);
    rig.play(2 * BEAT);
    rig.say("k.d time=4b");
    assert_eq!(peak(&rig.play(3 * BEAT)), 0.0);
}

#[test]
fn remove_of_a_member_without_a_delay_is_a_hard_cut() {
    let mut rig = Rig::new(1, &[DC, "group g { v }", "g { delay d mix=0 }", "start g"]);
    assert!(rig.play(1000)[999] > 0.45);
    rig.say("remove g.v");
    assert_eq!(peak(&rig.play(600)), 0.0);
}

#[test]
fn cut_of_one_member_leaves_the_groups_echoes() {
    let mut rig = Rig::new(1, &[K, "group g { k }", "g { delay d time=1b mix=1 }"]);
    rig.lines(&["g.k { delay e time=0.25b mix=0.5 }", "start g"]);
    rig.play(400);
    rig.say("cut g.k");
    let out = rig.play(2 * BEAT);
    // the dry click had reached the group's delay; the member's echo had not
    near(echo(&out, BEAT - 400), 0.5 * A, 0.005, "the group's echo");
    assert_eq!(peak(&out[..BEAT - 410]), 0.0);
    assert_eq!(peak(&out[BEAT + 5600 - 10..BEAT + 5600 + 10]), 0.0);
}

// ---- after the review (plan section 6) ----

// what `state` prints has `time`, and loads back as the same text
fn prints_time(rig: &Rig, time: &str) {
    let text = rig.cp.state(None).unwrap();
    assert!(text.contains(&format!("time={time}")), "{time}: {text}");
    let mut fresh = Rig::new(1, &[]);
    fresh.say(&text);
    assert_eq!(fresh.cp.state(None).unwrap(), text);
}

// where the echo of a click comes out now
fn echo_is_at(rig: &mut Rig, frames: usize) {
    rig.say("start k");
    let out = rig.play(frames + 4000);
    near(
        echo(&out, frames),
        A,
        0.01,
        "the engine agrees with the mirror",
    );
}

#[test]
fn review1_a_waiting_time_in_beats_wins_over_a_typed_one_in_ms() {
    let mut rig = Rig::new(1, &[K, "k { delay d fb=0 mix=1 }"]);
    rig.lines(&["k.d time=0.5b at 2", "k.d time=90ms"]);
    prints_time(&rig, "90ms");
    rig.play(2 * BEAT + 2000);
    prints_time(&rig, "0.5b");
    echo_is_at(&mut rig, 12_000);
}

#[test]
fn review1_a_waiting_time_in_ms_wins_over_a_typed_one_in_beats() {
    let mut rig = Rig::new(1, &[K, "k { delay d time=200ms fb=0 mix=1 }"]);
    rig.lines(&["k.d time=100ms at 2", "k.d time=0.5b"]);
    prints_time(&rig, "0.5b");
    rig.play(2 * BEAT + 2000);
    prints_time(&rig, "100ms");
    echo_is_at(&mut rig, 4800);
    // the unit is ms: a glide in ms is fine, one in beats is across units
    let refused = rig.cp.parse("k.d time=0.25b over 1b");
    match refused {
        Err(e) => assert!(e.to_string().contains("E402"), "{e}"),
        Ok(_) => panic!("a glide across units was accepted"),
    }
    rig.say("k.d time=120ms over 1b");
    rig.play(2 * BEAT);
    prints_time(&rig, "120ms");
    echo_is_at(&mut rig, 5760);
}

#[test]
fn review1_a_waiting_time_from_a_running_script() {
    let mut rig = Rig::new(1, &[K, "k { delay d time=200ms fb=0 mix=1 }"]);
    // the two lines come from a later segment of a script that runs on
    rig.script("wait 1\nk.d time=100ms at 2\nk.d time=0.5b\nwait 4\nk.d fb=0.1\n");
    rig.play_script(BEAT + 2000);
    prints_time(&rig, "0.5b");
    rig.play_script(BEAT);
    prints_time(&rig, "100ms");
    rig.say("k.d time=120ms over 1b");
    rig.play_script(2 * BEAT);
    prints_time(&rig, "120ms");
    echo_is_at(&mut rig, 5760);
}

#[test]
fn review2_a_glide_outlives_the_echoes() {
    for (lines, off, on) in [
        (
            vec![K, "k { delay d time=100ms fb=0.3 mix=1 }"],
            "stop k",
            "start k",
        ),
        (
            vec![K, "group g { k }", "g { delay d time=100ms fb=0.3 mix=1 }"],
            "stop g",
            "start g",
        ),
    ] {
        let mut rig = Rig::new(1, &lines);
        rig.say(on);
        rig.play(400);
        rig.say(off);
        // the echoes are quiet after about a second, the glide takes two
        let owner = if on == "start g" { "g" } else { "k" };
        rig.say(&format!("{owner}.d mix=0 over 4b"));
        rig.play(5 * 48_000);
        rig.say(on);
        let out = rig.play(BEAT);
        near(out[0], A, 0.003, "all dry");
        only_at(&out, &[0]);
    }
}

// a 100 Hz wave through a delay of a beat on `owner` with `moves` on its time:
// started, stopped, and started again `rest` frames later. The steps at the
// restart and just after it may not be above the sound's usual ones
fn restart_is_smooth(group: bool, moves: &str, rest: usize) {
    let owner = if group { "g" } else { "k" };
    let fx = format!("{owner} {{ delay d time=1b fb=0.8 mix=1 tone=20000; {moves} }}");
    let mut rig = Rig::new(1, &["voice k { wave s freq=100 }"]);
    if group {
        rig.say("group g { k }");
    }
    rig.say(&fx);
    rig.say(&format!("start {owner}"));
    let mut out = rig.play(60_000);
    rig.say(&format!("stop {owner}"));
    out.extend(rig.play(rest));
    let at = out.len();
    rig.say(&format!("start {owner}"));
    out.extend(rig.play(2400));
    // from the first echo on
    let usual = step(&out[30_000..at]);
    assert!(usual > 0.0);
    let start = step(&out[at - 1..at + 8]);
    let after = step(&out[at - 1..]);
    let what = format!("{owner}, {moves}, {rest}");
    assert!(
        start <= 1.2 * usual,
        "{what}: at start {start}, usual {usual}"
    );
    // the smoothed move bends the pitch a little
    assert!(after <= 1.5 * usual, "{what}: after {after}, usual {usual}");
}

const LFO_ON_TIME: &str = "lfo w to=d.time depth=4ms freq=3s";

#[test]
fn review3_start_while_ringing_with_an_lfo_on_time_has_no_step() {
    for rest in [13_000, 13_500, 14_000, 14_500] {
        restart_is_smooth(false, LFO_ON_TIME, rest);
    }
}

#[test]
fn review3_start_of_a_ringing_group_with_an_lfo_on_time_has_no_step() {
    for rest in [13_000, 13_500, 14_000, 14_500] {
        restart_is_smooth(true, LFO_ON_TIME, rest);
    }
}

#[test]
fn review3_start_while_ringing_with_an_env_on_time_has_no_step() {
    // the env is at 0 when the voice stops, and back at 4 ms when it starts
    for rest in [13_000, 13_500, 14_000, 14_500] {
        restart_is_smooth(
            false,
            "env e to=d.time depth=4ms decay=100ms sustain=0",
            rest,
        );
    }
}

// guard: passes before and after
#[test]
fn review3_guard_a_running_lfo_on_time_is_not_smoothed() {
    // a square lfo of 1 s goes from +0.5 ms to -0.5 ms at 0.5 s: 48 frames at
    // once, 0.44 of a cycle of the sine
    let mut rig = Rig::new(
        1,
        &[
            S,
            "s { delay d time=100ms fb=0 mix=1; lfo w to=d.time depth=0.5ms freq=1s shape=square }",
            "start s",
        ],
    );
    let out = rig.play(30_000);
    let usual = step(&out[10_000..20_000]);
    let jump = step(&out[23_990..24_010]);
    assert!(jump > 5.0 * usual, "{jump} against {usual}");
}

#[test]
fn review4_a_typed_group_remove_fades_with_a_quiet_delayed_member() {
    let mut rig = Rig::new(
        1,
        &[
            "voice a from \"dc\" loop=forward",
            K,
            "group g { a; k }",
            "g.k { delay d time=100ms fb=0 mix=1 }",
            "start g",
        ],
    );
    rig.play(400);
    rig.say("stop g.k");
    // long past its one echo
    near(rig.play(BEAT)[BEAT - 1], A, 1e-3, "only `a` sounds");
    rig.say("remove g");
    faded(&rig.play(600), A);
}
