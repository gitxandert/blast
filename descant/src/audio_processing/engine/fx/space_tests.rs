//! SPACEd: `reverb r from "plate"`, a reverb out of a recording, written as
//! lines of the language. The rig is `delay_tests.rs`'s (48 kHz, one beat is
//! 24000 frames, the click is one frame of 0.5), the measures are
//! `reverb_tests.rs`'s.
//!
//! The recordings are made here. What a reverb should give is worked out by
//! `direct`, a plain convolution of what the voice plays without it. A
//! recording is scaled for loudness, so the two are compared up to one factor
//! (`fits`); the factor has a test of its own.

use super::delay_tests::{A, BEAT, Rig, near, peak, step};
use super::reverb_tests::{
    Dice, SMOOTH, channel, decay_of, energy, highs, jump, lows, rms, same, within,
};
use super::tail_tests::faded;
use crate::audio_processing::dsc_rand::set_session_seed;
use crate::file_parsing::decode_helpers::AudioFile;

const K: &str = "voice k from \"click\"";
const S: &str = "voice s from \"sine\" loop=forward";
const DC: &str = "voice v from \"dc\"";
const HISS: &str = "voice h from \"hiss\" loop=forward";
const SEC: usize = 48_000;
/// 50 ms, how long the change to another recording takes.
const FADE: usize = 2400;
/// 1 ms.
const MS: usize = 48;

// ---- recordings, and what they should give ----

fn rec(name: &str, samples: Vec<f32>) -> AudioFile {
    wide(name, 1, samples)
}

/// `samples` are interleaved.
fn wide(name: &str, ch: u32, samples: Vec<f32>) -> AudioFile {
    AudioFile::new(name, "wav", 48_000, ch, 16, samples)
}

fn spikes(frames: usize, at: &[(usize, f32)]) -> Vec<f32> {
    let mut out = vec![0.0; frames];
    for &(f, level) in at {
        out[f] = level;
    }
    out
}

fn noise(frames: usize, seed: u64) -> Vec<f32> {
    let mut dice = Dice(seed);
    (0..frames).map(|_| dice.noise()).collect()
}

/// Noise that falls by 60 dB in `t60` seconds.
fn tail(t60: f32, frames: usize, seed: u64) -> Vec<f32> {
    noise(frames, seed)
        .iter()
        .enumerate()
        .map(|(i, s)| s * 10f32.powf(-3.0 * i as f32 / SEC as f32 / t60))
        .collect()
}

/// A second of a voice: 200 frames of noise, then a click now and then.
fn talk(seed: u64) -> Vec<f32> {
    let mut dice = Dice(seed);
    (0..SEC)
        .map(|i| dice.noise() * f32::from(i < 200 || dice.roll() < 0.001))
        .collect()
}

fn interleave(channels: &[Vec<f32>]) -> Vec<f32> {
    (0..channels[0].len())
        .flat_map(|i| channels.iter().map(move |c| c[i]))
        .collect()
}

/// `x` through the recording `h`, as long as `x`.
fn direct(x: &[f32], h: &[f32]) -> Vec<f32> {
    let mut out = vec![0.0f64; x.len()];
    for (i, &s) in x.iter().enumerate().filter(|(_, s)| **s != 0.0) {
        for (o, &h) in out[i..].iter_mut().zip(h) {
            *o += f64::from(s) * f64::from(h);
        }
    }
    out.iter().map(|&s| s as f32).collect()
}

/// `out` is `want` times one factor, sample by sample; answers the factor.
fn fits(out: &[f32], want: &[f32], what: &str) -> f64 {
    assert_eq!(out.len(), want.len(), "{what}");
    let both: f64 = out
        .iter()
        .zip(want)
        .map(|(&a, &b)| f64::from(a) * f64::from(b))
        .sum();
    let by = both / energy(want);
    assert!(by > 1e-6, "{what}: factor {by}");
    let close = 1e-4 * by * f64::from(peak(want));
    for (i, (&o, &w)) in out.iter().zip(want).enumerate() {
        let w = by * f64::from(w);
        assert!(
            (f64::from(o) - w).abs() <= close,
            "{what}: frame {i}: {o}, wanted {w} ± {close}"
        );
    }
    by
}

fn with(ch: usize, recs: &[AudioFile], lines: &[&str]) -> Rig {
    set_session_seed(1);
    Rig::with(ch, recs.to_vec(), lines)
}

// a click through a reverb with `settings`, and nothing else
fn click_through(recs: &[AudioFile], settings: &str) -> Rig {
    let fx = format!("k {{ reverb r {settings} }}");
    with(1, recs, &[K, &fx, "start k"])
}

fn wet(recs: &[AudioFile], settings: &str, frames: usize) -> Vec<f32> {
    click_through(recs, &format!("{settings} mix=1")).play(frames)
}

// `frames` of the looped noise through a reverb
fn hissing(recs: &[AudioFile], settings: &str) -> Rig {
    let mut recs = recs.to_vec();
    recs.push(rec("hiss", noise(SEC, 77)));
    let fx = format!("h {{ reverb r {settings} mix=1 }}");
    with(1, &recs, &[HISS, &fx, "start h"])
}

#[test]
fn the_reference_knows_its_answers() {
    let h = [1.0, 0.5, 0.25];
    assert_eq!(
        direct(&[2.0, 0.0, 0.0, 1.0, 0.0], &h),
        [2.0, 1.0, 0.5, 1.0, 0.5]
    );
    // one factor passes, a sample that is off by a thousandth doesn't
    let mut out: Vec<f32> = h.iter().map(|s| 3.0 * s).collect();
    near(fits(&out, &h, "three times") as f32, 3.0, 1e-6, "factor");
    out[2] += 0.003;
    assert!(std::panic::catch_unwind(|| fits(&out, &h, "off")).is_err());
    // a fade over 50 ms is one, a jump isn't, nor is one of 10 ms
    let fade = |secs: f32| -> Vec<f32> {
        (0..60)
            .map(|n| ((n as f32 / 10.0 - 1.0) / (100.0 * secs)).clamp(0.0, 1.0))
            .collect()
    };
    moves(&fade(0.05 / 2.083_333), 1000, 0.0, 1.0, "even");
    for bad in [1e-6, 0.01 / 2.083_333] {
        let bad = fade(bad);
        assert!(std::panic::catch_unwind(|| moves(&bad, 1000, 0.0, 1.0, "")).is_err());
    }
    for want in [0.3f32, 1.0] {
        let got = decay_of(&tail(want, SEC * 3 / 10, 5));
        within(got, f64::from(want), 0.05, "a made up tail");
    }
}

/// Left and right of a click through the made-up reverb at 72861b1, 50, 100,
/// 150 and 200 ms on.
const MADE_UP: [(&str, [f32; 8]); 3] = [
    (
        "",
        [
            -3.6141722e-5,
            -5.322287e-6,
            -0.001012083,
            0.0023217807,
            -0.002210834,
            -0.005907757,
            0.00018762916,
            0.0007736558,
        ],
    ),
    (
        "size=0.2 decay=500ms tone=20000 wobble=0 pre=0",
        [
            0.007811834,
            0.0062950347,
            0.0016039052,
            0.0031084274,
            -0.0021159898,
            -0.00038130977,
            0.0010899218,
            0.00064475875,
        ],
    ),
    (
        "size=1 decay=20s wobble=1 tone=2000 pre=30ms",
        [
            -1.4003966e-6,
            1.4003966e-6,
            -2.7881339e-5,
            1.1716672e-5,
            0.0015697164,
            -0.0016831296,
            0.00053141435,
            0.0018428263,
        ],
    ),
];

// guard: passes before and after
#[test]
fn the_made_up_reverb_sounds_as_before() {
    for (settings, was) in MADE_UP {
        let fx = format!("k {{ reverb r mix=1 {settings} }}");
        let out = with(2, &[], &[K, &fx, "start k"]).play(9601);
        let is: Vec<f32> = [2400, 4800, 7200, 9600]
            .iter()
            .flat_map(|f| [out[2 * f], out[2 * f + 1]])
            .collect();
        for (is, was) in is.iter().zip(was) {
            near(*is, was, 1e-6, &format!("{settings}: {is:?}"));
        }
    }
}

// ---- the sound is the recording's ----

#[test]
fn a_click_gives_the_recording() {
    let h = tail(0.3, 9000, 2);
    let recs = [rec("room", h.clone()), rec("one", vec![1.0])];
    let mut want = h;
    want.resize(12_000, 0.0);
    let out = wet(&recs, "from \"room\"", 12_000);
    fits(&out, &want, "room");
    // of a single 1 it is the click, on its first frame
    let out = wet(&recs, "from \"one\"", 12_000);
    fits(&out, &spikes(12_000, &[(0, 1.0)]), "one");
}

// `talk` through a recording of each length, against `direct`
fn is_the_direct_one(lengths: &[usize]) {
    for &len in lengths {
        // still loud at its end, so that a missing one is seen
        let h = tail(3.0, len, 3);
        let recs = [rec("talk", talk(4)), rec("room", h.clone())];
        // not on any block's edge
        let run = |fx: &str| {
            let mut rig = with(1, &recs, &["voice t from \"talk\"", fx]);
            rig.play(37);
            rig.say("start t");
            rig.play(len + 3000)
        };
        let dry = run("t gain=0.9");
        let out = run("t gain=0.9 { reverb r from \"room\" mix=1 }");
        fits(&out, &direct(&dry, &h), &format!("{len} frames"));
    }
}

#[test]
fn it_is_a_convolution_around_every_block_size() {
    let lengths: Vec<usize> = (6..=13)
        .flat_map(|p| [(1 << p) - 1, 1 << p, (1 << p) + 1])
        .collect();
    is_the_direct_one(&[1, 2]);
    is_the_direct_one(&lengths);
}

#[test]
fn it_is_a_convolution_with_long_recordings() {
    is_the_direct_one(&[20_000, 2 * SEC + 1234]);
}

#[test]
fn the_buffer_size_changes_nothing() {
    let recs = [
        rec("talk", talk(6)),
        rec("a", tail(0.3, 7000, 7)),
        rec("b", tail(0.5, 6000, 8)),
    ];
    let fx = "t { reverb r from \"a\" mix=0.6 tone=5000 pre=3ms }";
    // a crossfade in the middle of it
    let run = |blocks: &[usize]| {
        let mut rig = with(1, &recs, &["voice t from \"talk\"", fx, "start t"]);
        let mut sizes = blocks.iter().copied().cycle();
        let mut out = Vec::new();
        for part in [3001, 9000] {
            while out.len() < part {
                let n = sizes.next().unwrap().min(part - out.len());
                out.extend(rig.play(n));
            }
            rig.say("t.r from \"b\"");
        }
        out
    };
    let whole = run(&[20_000]);
    assert!(peak(&whole[7000..]) > 1e-3);
    for blocks in [&[1][..], &[64], &[100], &[480], &[1, 7, 333, 2048, 129]] {
        assert_eq!(run(blocks), whole, "{blocks:?}");
    }
}

#[test]
fn broken_samples_of_a_recording_are_0() {
    let mut h = tail(0.3, 9000, 55);
    let broken = [
        (700, f32::NAN),
        (3000, f32::INFINITY),
        (5000, f32::NEG_INFINITY),
    ];
    for (f, _) in broken {
        h[f] = 0.0;
    }
    let whole = rec("whole", h.clone());
    for (f, s) in broken {
        h[f] = s;
    }
    let recs = [whole, rec("broken", h)];
    let want = wet(&recs, "from \"whole\"", 12_000);
    let out = wet(&recs, "from \"broken\"", 12_000);
    assert!(out.iter().all(|s| s.is_finite()));
    same(&out, &want, "as with 0");
}

#[test]
fn two_recordings_in_a_row_multiply() {
    let (a, b) = (tail(0.2, 3000, 9), tail(0.3, 5000, 10));
    let recs = [rec("a", a.clone()), rec("b", b.clone())];
    let fx = "k { reverb r from \"a\" mix=1; reverb q from \"b\" mix=1 }";
    let out = with(1, &recs, &[K, fx, "start k"]).play(9000);
    let mut first = a;
    first.resize(9000, 0.0);
    fits(&out, &direct(&first, &b), "a, then b");
}

#[test]
fn hall_is_there_without_a_file() {
    let mut rig = with(
        2,
        &[],
        &[K, "k { reverb r from \"hall\" mix=1 }", "start k"],
    );
    let out = rig.play(SEC / 2);
    assert!(out.iter().all(|s| s.is_finite()));
    for ch in 0..2 {
        assert!(peak(&channel(&out, ch, 2)[SEC / 5..]) > 1e-5, "{ch}");
    }
}

#[test]
fn your_own_file_wins_over_a_packaged_one() {
    let own = [rec("hall", vec![1.0])];
    let out = wet(&own, "from \"hall\"", 12_000);
    fits(&out, &spikes(12_000, &[(0, 1.0)]), "your hall");
}

// ---- loudness ----

#[test]
fn steady_noise_is_as_loud_as_from_the_made_up_reverb() {
    let apart = |a: &[f32], b: &[f32]| 20.0 * (rms(a) / rms(b)).log10();
    let mut made_up = hissing(&[], "");
    // its 4 s are within 0.1 dB of full after 1.2
    made_up.play(SEC * 6 / 5);
    let want = made_up.play(SEC * 3 / 10);
    let quiet: Vec<f32> = tail(0.3, SEC * 3 / 10, 11)
        .iter()
        .map(|s| s * 0.01)
        .collect();
    let recs = [
        rec("one", vec![0.3]),
        rec("short", tail(0.1, 4800, 12)),
        rec("quiet", quiet),
        rec(
            "echoes",
            spikes(9000, &[(0, 1.0), (4000, -0.8), (8999, 0.5)]),
        ),
    ];
    for name in ["one", "short", "quiet", "echoes"] {
        let mut rig = hissing(&recs, &format!("from \"{name}\""));
        rig.play(SEC * 3 / 10);
        let db = apart(&rig.play(SEC * 3 / 10), &want);
        assert!(db.abs() <= 1.0, "{name}: {db} dB");
    }
}

// ---- channels ----

// what a voice of `track` plays in a session of `ch` channels, dry and
// through the recording `room`, channel by channel
fn both(ch: usize, track: AudioFile, room: AudioFile) -> Vec<(Vec<f32>, Vec<f32>)> {
    let voice = format!("voice t from \"{}\"", track.file_name);
    let recs = [track, room];
    let run = |fx: &str| with(ch, &recs, &[&voice, fx, "start t"]).play(9000);
    let dry = run("t gain=0.9");
    let out = run("t gain=0.9 { reverb r from \"room\" mix=1 }");
    (0..ch)
        .map(|c| (channel(&dry, c, ch), channel(&out, c, ch)))
        .collect()
}

#[test]
fn a_mono_recording_takes_each_channel_by_itself() {
    let h = tail(0.3, 5000, 13);
    for ch in [2, 6] {
        let voice: Vec<Vec<f32>> = (0..ch).map(|c| talk(20 + c as u64)).collect();
        let voice = wide("talk", ch as u32, interleave(&voice));
        let heard = both(ch, voice, rec("room", h.clone()));
        let by: Vec<f64> = heard
            .iter()
            .enumerate()
            .map(|(c, (dry, out))| fits(out, &direct(dry, &h), &format!("{c} of {ch}")))
            .collect();
        for g in &by {
            within(*g, by[0], 1e-3, "one factor for all");
        }
    }
}

#[test]
fn a_stereo_recording_takes_left_to_left_and_right_to_right() {
    let (l, r) = (tail(0.3, 5000, 14), tail(0.3, 5000, 15));
    let room = wide("room", 2, interleave(&[l.clone(), r.clone()]));
    let voice = wide("talk", 2, interleave(&[talk(30), talk(31)]));
    let heard = both(2, voice, room.clone());
    fits(&heard[0].1, &direct(&heard[0].0, &l), "left");
    fits(&heard[1].1, &direct(&heard[1].0, &r), "right");
    // nothing crosses over
    let left = wide("left", 2, interleave(&[talk(30), vec![0.0; SEC]]));
    let heard = both(2, left, room);
    assert!(peak(&heard[0].1) > 1e-3);
    assert_eq!(peak(&heard[1].0), 0.0, "the voice is on the left only");
    assert!(peak(&heard[1].1) < 1e-6, "{}", peak(&heard[1].1));
}

#[test]
fn of_more_channels_the_first_two_are_used() {
    let four: Vec<Vec<f32>> = (0..4).map(|c| tail(0.3, 5000, 40 + c)).collect();
    let voice = wide("talk", 2, interleave(&[talk(32), talk(33)]));
    let heard = both(2, voice, wide("room", 4, interleave(&four)));
    for c in 0..2 {
        let (dry, out) = &heard[c];
        fits(out, &direct(dry, &four[c]), &format!("channel {c}"));
    }
}

#[test]
fn a_mono_session_gets_the_mean_of_a_stereo_recording() {
    let (l, r) = (tail(0.3, 5000, 16), tail(0.2, 5000, 17));
    let mean: Vec<f32> = l.iter().zip(&r).map(|(l, r)| 0.5 * (l + r)).collect();
    let room = wide("room", 2, interleave(&[l, r]));
    let heard = both(1, rec("talk", talk(34)), room);
    fits(&heard[0].1, &direct(&heard[0].0, &mean), "the mean");
}

// ---- what is taken of the file ----

#[test]
fn leading_silence_is_left_out_up_to_1_ms() {
    // the sound starts at 20000, with another click 3000 frames on. Before it
    // a hum under -40 dB of the peak: the last 1 ms of that is kept
    let mut h = spikes(30_000, &[(20_000, 1.0), (23_000, 0.5)]);
    h[19_970] = 0.005;
    h[19_000] = 0.005;
    let want = &h[20_000 - MS..];
    let out = wet(&[rec("late", h.clone())], "from \"late\"", want.len());
    fits(&out, want, "late");
}

#[test]
fn a_gap_of_less_than_1_ms_stays() {
    let mut h = spikes(12_000, &[(30, 1.0), (4000, 0.5)]);
    let out = wet(&[rec("soon", h.clone())], "from \"soon\"", 12_000);
    fits(&out, &h, "soon");
    // -34 dB is the sound's start already, -46 dB isn't
    h[30] = 0.0;
    h[2000] = 1.0;
    for (level, first) in [(0.02, 500 - MS), (0.005, 2000 - MS)] {
        h[500] = level;
        let out = wet(&[rec("soft", h.clone())], "from \"soft\"", 10_000);
        fits(&out, &h[first..first + 10_000], &format!("{level}"));
    }
}

#[test]
fn both_sides_of_a_stereo_recording_lose_the_same_silence() {
    let l = spikes(9000, &[(5000, 1.0)]);
    let r = spikes(9000, &[(5030, 1.0)]);
    let room = wide("room", 2, interleave(&[l, r]));
    let fx = "k { reverb r from \"room\" mix=1 }";
    let out = with(2, &[room], &[K, fx, "start k"]).play(3000);
    for (c, at) in [(0, MS), (1, MS + 30)] {
        let want = spikes(3000, &[(at, 1.0)]);
        fits(&channel(&out, c, 2), &want, &format!("side {c}"));
    }
}

#[test]
fn ten_seconds_are_used_with_a_fade_of_50_ms() {
    // half a second of silence, then a click at 0 and one every 5 ms from
    // 9.9 s of the sound on, all as loud
    const START: usize = SEC / 2;
    let late: Vec<usize> = (0..50).map(|n| 99 * SEC / 10 + n * 5 * MS).collect();
    let mut at = vec![(START, 1.0)];
    at.extend(late.iter().map(|f| (START + f, 1.0)));
    let recs = [rec("long", spikes(11 * SEC, &at))];
    let out = wet(&recs, "from \"long\"", 102 * SEC / 10);
    let level = out[MS];
    assert!(level > 0.0);
    let left: Vec<f32> = late.iter().map(|f| out[MS + f] / level).collect();
    near(left[0], 1.0, 1e-3, "9.9 s");
    for (n, pair) in left.windows(2).enumerate() {
        let fall = pair[0] - pair[1];
        assert!((-1e-3..0.25).contains(&fall), "click {n}: {left:?}");
    }
    let between = left.iter().filter(|l| (0.01..0.99).contains(*l)).count();
    assert!((7..=11).contains(&between), "a fade of 50 ms: {left:?}");
    // whichever side of 10 s the fade is on
    let past = MS + 10 * SEC + FADE + MS;
    assert!(peak(&out[past..]) < 1e-4 * level, "the rest is left out");
}

// a folder of its own, with one mono file
fn folder(name: &str, file: &str, rate: u32, samples: &[f32]) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("dsc-spaced-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    write(&dir, file, rate, samples);
    dir
}

fn write(dir: &std::path::Path, file: &str, rate: u32, samples: &[f32]) {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: rate,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut w = hound::WavWriter::create(dir.join(file), spec).unwrap();
    for s in samples {
        w.write_sample(*s).unwrap();
    }
    w.finalize().unwrap();
}

#[test]
fn a_file_of_another_rate_is_converted() {
    // at 24 kHz: 0.3 s to fall by 60 dB, and a loud click 100 ms in
    let mut h: Vec<f32> = tail(0.15, 8400, 18);
    h[2400] = 3.0;
    let dir = folder("rate", "slow.wav", 24_000, &h);
    let mut rig = with(1, &[], &[K]);
    rig.cp.engine_state.set_assets_dir(Some(dir.clone()));
    rig.lines(&["track \"slow\" from \"slow.wav\""]);
    rig.lines(&["k { reverb r from \"slow\" mix=1 }", "start k"]);
    let out = rig.play(SEC * 7 / 20);
    let _ = std::fs::remove_dir_all(dir);
    let loudest = (0..out.len())
        .max_by(|&a, &b| out[a].abs().total_cmp(&out[b].abs()))
        .unwrap();
    assert!(loudest.abs_diff(4800) <= 1, "{loudest}");
    within(decay_of(&out[5300..]), 0.3, 0.1, "its decay");
}

// ---- decay ----

#[test]
fn decay_is_the_recordings_own_or_shorter() {
    let recs = [rec("room", tail(1.0, SEC * 6 / 5, 19))];
    for (settings, want, secs) in [
        ("", 1.0, 0.8),
        ("decay=600ms", 0.6, 0.5),
        ("decay=250ms", 0.25, 0.25),
        ("decay=100", 0.1, 0.1),
    ] {
        let frames = (secs * SEC as f64) as usize;
        let out = wet(&recs, &format!("from \"room\" {settings}"), frames);
        within(decay_of(&out), want, 0.1, settings);
    }
}

// ---- tone, pre, mix, gain ----

#[test]
fn mix_is_03_and_gain_1_by_default() {
    let recs = [rec("room", tail(0.3, 6000, 21))];
    let wet = wet(&recs, "from \"room\"", 6000);
    for (settings, mix, gain) in [("", 0.3, 1.0), ("mix=0.5 gain=0.5", 0.5, 0.5)] {
        let out = click_through(&recs, &format!("from \"room\" {settings}")).play(6000);
        let mut want: Vec<f32> = wet.iter().map(|s| gain * mix * s).collect();
        want[0] += gain * (1.0 - mix) * A;
        same(&out, &want, settings);
    }
    let dry = with(1, &recs, &[S, "start s"]).play(3000);
    let fx = "s { reverb r from \"room\" mix=0 }";
    assert_eq!(with(1, &recs, &[S, fx, "start s"]).play(3000), dry);
}

#[test]
fn pre_is_a_gap_before_it_and_0_by_default() {
    let recs = [rec("room", tail(0.3, 6000, 22))];
    let now = wet(&recs, "from \"room\"", 9000);
    assert!(now[0].abs() > 1e-6, "at once by default");
    same(&wet(&recs, "from \"room\" pre=0", 9000), &now, "pre=0");
    for (pre, gap) in [("10ms", 480), ("250ms", 12_000)] {
        let out = wet(&recs, &format!("from \"room\" pre={pre}"), 9000 + gap);
        // a read between frames may reach a frame or two ahead
        assert!(peak(&out[..gap - 2]) < 1e-5 * peak(&now), "{pre}: early");
        same(&out[gap..], &now, pre);
    }
}

#[test]
fn tone_softens_the_highs_and_is_off_by_default() {
    // of a single 1 the reverb is the noise itself
    let recs = [rec("one", vec![1.0])];
    let run = |tone: &str| hissing(&recs, &format!("from \"one\" {tone}")).play(SEC / 5);
    let open = run("");
    same(&run("tone=20000"), &open, "20000 is off");
    let mut last = energy(&highs(&open));
    for tone in [8000, 4000, 1000] {
        let out = run(&format!("tone={tone}"));
        let high = energy(&highs(&out));
        assert!(high < 0.8 * last, "{tone}: {high} after {last}");
        last = high;
        if tone == 8000 {
            let low = energy(&lows(&out)) / energy(&lows(&open));
            assert!((0.8..1.1).contains(&low), "the lows stay: {low}");
        }
    }
    assert!(last < 0.1 * energy(&highs(&open)), "{last}");
}

#[test]
fn settings_glide_without_a_click_and_arrive() {
    let recs = [rec("room", tail(0.2, 4800, 23))];
    let run = |settings: &str| {
        let fx = format!("s {{ reverb r from \"room\" {settings} }}");
        with(1, &recs, &[S, &fx, "start s"])
    };
    for (start, end) in [
        ("tone=20000", "tone=1000"),
        ("tone=300", "tone=20000"),
        ("pre=0", "pre=100ms"),
        ("pre=100ms", "pre=0"),
        ("mix=0", "mix=1"),
        ("gain=1", "gain=0.1"),
    ] {
        let mut rig = run(start);
        let mut out = rig.play(6000);
        rig.say(&format!("s.r {end} over 0.25b"));
        out.extend(rig.play(15_000));
        assert!(jump(&out[4800..]) < SMOOTH, "{end}: {}", jump(&out[4800..]));
        let want = run(end).play(21_000);
        // half way it is on its way, not there
        let half = 6000 + BEAT / 8;
        let apart: Vec<f32> = out.iter().zip(&want).map(|(a, b)| a - b).collect();
        assert!(peak(&apart[half..half + 480]) > 1e-3, "{end}: at once");
        // the glide ends at 12000; `pre` crossfades in 30 ms, and one may just
        // have begun; then the recording must have run through
        same(&out[20_000..], &want[20_000..], end);
    }
}

// ---- tails ----

// falls by 60 dB in half a second and is over after one
fn room() -> [AudioFile; 1] {
    [rec("room", tail(0.5, SEC, 24))]
}

const ROOM: &str = "k { reverb r from \"room\" mix=1 }";

#[test]
fn it_rings_out_after_stop_and_pause() {
    let want = with(1, &room(), &[K, ROOM, "start k"]).play(SEC / 2);
    assert!(rms(&want[SEC / 3..]) > 1e-5);
    for how in ["stop k", "stop all", "pause k"] {
        let mut rig = with(1, &room(), &[K, ROOM, "start k"]);
        let mut got = rig.play(400);
        rig.say(how);
        got.extend(rig.play(SEC / 2 - 400));
        same(&got, &want, how);
    }
}

#[test]
fn of_a_group_and_of_a_member_it_rings_out() {
    for (on, how) in [("g", "stop g"), ("g.k", "stop g"), ("g.k", "stop g.k")] {
        let fx = format!("{on} {{ reverb r from \"room\" mix=1 }}");
        let lines = [K, "group g { k }", &fx, "g gain=0.5", "start g"];
        let want = with(1, &room(), &lines).play(SEC / 4);
        assert!(peak(&want[SEC / 5..]) > 1e-4);
        let mut rig = with(1, &room(), &lines);
        let mut got = rig.play(400);
        rig.say(how);
        got.extend(rig.play(SEC / 4 - 400));
        same(&got, &want, &format!("{on}, {how}"));
    }
}

#[test]
fn a_silent_stretch_in_it_is_waited_out() {
    // nothing for a second between its two clicks; `pre` waits, too
    let recs = [rec("canyon", spikes(50_000, &[(0, 1.0), (49_000, 0.5)]))];
    for (pre, gap) in [("0", 0), ("250ms", 12_000)] {
        let mut rig = click_through(&recs, &format!("from \"canyon\" mix=1 pre={pre}"));
        let mut out = rig.play(100);
        rig.say("stop k");
        out.extend(rig.play(gap + 50_000));
        let want = spikes(gap + 50_100, &[(gap, 1.0), (gap + 49_000, 0.5)]);
        fits(&out, &want, pre);
    }
}

#[test]
fn it_goes_quiet_and_sleeps() {
    let mut rig = with(1, &room(), &[K, ROOM, "start k"]);
    rig.play(400);
    rig.say("stop k");
    let out = rig.play(3 * SEC);
    assert!(peak(&out[..SEC / 10]) > 1e-3);
    assert_eq!(peak(&out[5 * SEC / 2..]), 0.0, "exact silence");
}

#[test]
fn a_new_start_keeps_the_old_tail() {
    let one = with(1, &room(), &[K, ROOM, "start k"]).play(SEC / 2);
    let mut rig = with(1, &room(), &[K, ROOM, "start k"]);
    let mut got = rig.play(400);
    rig.say("stop k");
    got.extend(rig.play(5600));
    rig.say("start k");
    got.extend(rig.play(SEC / 2 - 6000));
    let mut want = one.clone();
    for (w, s) in want[6000..].iter_mut().zip(&one) {
        *w += s;
    }
    same(&got, &want, "both notes");
}

#[test]
fn cut_silences_it() {
    let fresh = with(1, &room(), &[K, ROOM, "start k"]).play(SEC / 4);
    for (first, how) in [
        ("stop k", "cut"),
        ("stop k", "cut k"),
        ("k gain=1", "cut k"),
    ] {
        let mut rig = with(1, &room(), &[K, ROOM, "start k"]);
        rig.play(400);
        rig.say(first);
        assert!(peak(&rig.play(3000)) > 1e-3);
        rig.say(how);
        // the voice's own 5 ms
        assert_eq!(peak(&rig.play(BEAT / 4)[242..]), 0.0, "{first}, {how}");
        rig.say("start k");
        same(&rig.play(SEC / 4), &fresh, "nothing old under a new note");
    }
}

#[test]
fn removed_it_is_silent() {
    for how in ["stop k.r", "remove k.r"] {
        let mut rig = with(1, &room(), &[K, ROOM, "start k"]);
        rig.play(400);
        rig.say("stop k");
        assert!(peak(&rig.play(3000)) > 1e-3);
        rig.say(how);
        assert_eq!(peak(&rig.play(BEAT / 4)), 0.0, "{how}");
    }
    // the voice goes: 5 ms, from where it was
    let fx = "v { reverb r from \"room\" mix=0 }";
    let mut rig = with(1, &room(), &[DC, fx, "start v"]);
    rig.play(1000);
    rig.say("remove v");
    faded(&rig.play(600), A);
    // a new one of the same name holds nothing
    let mut rig = with(1, &room(), &[K, ROOM, "start k"]);
    rig.play(3000);
    rig.say("remove k");
    rig.play(300);
    rig.lines(&[K, ROOM]);
    assert_eq!(peak(&rig.play(BEAT / 4)), 0.0);
    rig.say("start k");
    assert!(peak(&rig.play(BEAT / 4)) > 1e-3);
}

#[test]
fn under_a_mute_it_goes_on_unheard() {
    let want = with(1, &room(), &[K, ROOM, "start k"]).play(SEC / 2);
    let mut rig = with(1, &room(), &[K, ROOM, "start k"]);
    rig.play(400);
    rig.say("mute k");
    assert_eq!(peak(&rig.play(7600)[300..]), 0.0, "muted");
    rig.say("unmute k");
    let out = rig.play(SEC / 2 - 8000);
    same(&out[300..], &want[8300..], "after unmute");
}

#[test]
fn a_send_shares_it() {
    let lines = [
        K,
        "group hall { reverb r from \"room\" mix=1 }",
        "k { send s to=hall level=1 }",
        "start k",
    ];
    let mut want = with(1, &room(), &[K, ROOM, "start k"]).play(SEC / 3);
    want[0] += A;
    let mut rig = with(1, &room(), &lines);
    let mut out = rig.play(400);
    // what was sent rings on when its voice goes
    rig.say("remove k");
    out.extend(rig.play(SEC / 3 - 400));
    same(&out, &want, "the click and the space");
}

// ---- changing the recording ----

/// 40000 frames of clicks 100 frames apart, the first at `offset` (under
/// 1 ms). Through several of these with offsets of their own, one click tells
/// how much of each is heard at any time.
fn comb(name: &str, offset: usize) -> AudioFile {
    let at: Vec<(usize, f32)> = (0..400).map(|n| (n * 100 + offset, 1.0)).collect();
    rec(name, spikes(40_000, &at))
}

fn combs() -> [AudioFile; 4] {
    [comb("a", 0), comb("b", 10), comb("c", 20), comb("d", 30)]
}

const COMB: &str = "k { reverb r from \"a\" mix=1 }";

/// The clicks of the comb at `offset` in `out`, beside the level of comb `a`
/// before any change. All have the same energy and so the same factor.
fn heard(out: &[f32], offset: usize) -> Vec<f32> {
    channel(&out[offset..], 0, 100)
        .iter()
        .map(|s| s / out[0])
        .collect()
}

/// `share` is `from` up to `start`, `to` from 50 ms later on, and goes there
/// without a jump.
fn moves(share: &[f32], start: usize, from: f32, to: f32, what: &str) {
    let done = (start + FADE + MS).div_ceil(100);
    for (n, s) in share.iter().enumerate() {
        if n * 100 + 30 < start {
            near(*s, from, 1e-3, &format!("{what}: {n}, before"));
        } else if n >= done {
            near(*s, to, 1e-3, &format!("{what}: {n}, after"));
        }
    }
    let first = (start / 100).saturating_sub(1);
    for (n, w) in share[first..=done].windows(2).enumerate() {
        // even would be 0.042 of the way for each
        let on = (w[1] - w[0]) * (to - from);
        assert!((-1e-3..0.1).contains(&on), "{what}: {n}: {share:?}");
    }
    let half = (start + FADE / 2) / 100;
    let way = (share[half] - from) / (to - from);
    assert!((0.2..0.8).contains(&way), "{what}: half way {way}");
}

fn never(share: &[f32], what: &str) {
    let most = peak(share);
    assert!(most < 1e-3, "{what} is heard: {most}");
}

#[test]
fn another_recording_fades_in_over_50_ms() {
    // while it plays, and while it only rings
    for first in ["k gain=1", "stop k"] {
        let mut rig = with(1, &combs(), &[K, COMB, "start k"]);
        let mut out = rig.play(500);
        rig.say(first);
        out.extend(rig.play(500));
        assert_eq!(rig.say("k.r from \"b\""), "");
        out.extend(rig.play(9000));
        moves(&heard(&out, 0), 1000, 1.0, 0.0, "a");
        moves(&heard(&out, 10), 1000, 0.0, 1.0, "b");
    }
}

#[test]
fn a_change_during_a_change_waits_and_the_last_one_counts() {
    for (then, last) in [
        (["b", "c", "d"], 30),
        // back to the first
        (["b", "c", "a"], 0),
    ] {
        let mut rig = with(1, &combs(), &[K, COMB, "start k"]);
        let mut out = rig.play(1000);
        for name in then {
            rig.say(&format!("k.r from \"{name}\""));
            out.extend(rig.play(480));
        }
        out.extend(rig.play(9000));
        // `b` came whole before the last one began
        let second = (1000 + FADE) / 100;
        let b = heard(&out, 10);
        never(&b[..10], "b, before");
        assert!(b[10..second].is_sorted(), "b comes: {b:?}");
        near(b[second], 1.0, 0.03, "b is there");
        moves(&b[second..], 0, 1.0, 0.0, "b goes");
        never(&heard(&out, 20), "c");
        moves(&heard(&out, last)[second..], 0, 0.0, 1.0, "the last");
    }
}

#[test]
fn a_change_to_what_is_coming_already_is_only_that() {
    let mut rig = with(1, &combs(), &[K, COMB, "start k"]);
    let mut out = rig.play(1000);
    for name in ["b", "c", "b"] {
        rig.say(&format!("k.r from \"{name}\""));
        out.extend(rig.play(480));
    }
    out.extend(rig.play(9000));
    never(&heard(&out, 20), "c");
    moves(&heard(&out, 10), 1000, 0.0, 1.0, "b");
}

// noise through `first`, `change` at `at`: before it as if nothing came,
// 50 ms later as if it had been so from the start
fn takes_over(recs: &[AudioFile], first: &str, change: &str, then: &str, at: usize) {
    let mut rig = hissing(recs, first);
    let mut out = rig.play(at);
    rig.say(&format!("h.r {change}"));
    out.extend(rig.play(SEC / 5));
    let len = out.len();
    let (a, b) = (
        hissing(recs, first).play(len),
        hissing(recs, then).play(len),
    );
    same(&out[..at], &a[..at], "before");
    let done = at + FADE + MS;
    same(&out[done..], &b[done..], "after");
    // the first of it is still the old one: no jump
    let level = peak(&a[at - 2400..at + 2400]);
    for (o, a) in out[at..at + 24].iter().zip(&a[at..]) {
        near(*o, *a, 0.1 * level, "at the change");
    }
}

#[test]
fn the_new_one_takes_over_with_what_was_played_before() {
    let recs = [
        rec("a", tail(0.4, 14_400, 25)),
        rec("b", tail(0.35, 14_400, 26)),
    ];
    let (a, b) = ("from \"a\"", "from \"b\"");
    takes_over(&recs, a, b, b, SEC / 3);
    let short = "from \"b\" decay=200ms";
    takes_over(&recs, a, short, short, SEC / 3);
}

#[test]
fn another_decay_takes_over_the_same_way() {
    let recs = [rec("a", tail(0.6, SEC / 2, 27))];
    let short = "from \"a\" decay=200ms";
    let long = "from \"a\" decay=400ms";
    takes_over(&recs, "from \"a\"", "decay=200ms", short, SEC / 3);
    takes_over(&recs, short, "decay=400ms", long, SEC / 3);
}

#[test]
fn a_longer_one_knows_what_was_played_long_before() {
    // half a second long after one of 20 ms
    let recs = [
        rec("a", tail(0.02, 960, 28)),
        rec("b", tail(1.0, SEC / 2, 29)),
    ];
    let (a, b) = ("from \"a\"", "from \"b\"");
    takes_over(&recs, a, b, b, SEC * 3 / 5);
}

#[test]
fn changes_under_a_steady_tone_have_no_click() {
    let recs = [
        rec("a", tail(0.2, 7200, 35)),
        rec("b", tail(0.5, 20_000, 36)),
        rec("c", vec![1.0]),
    ];
    let fx = "s { reverb r from \"a\" mix=1 }";
    let mut rig = with(1, &recs, &[S, fx, "start s"]);
    let mut out = rig.play(SEC / 4);
    for (change, frames) in [
        ("from \"b\"", 480),
        ("from \"c\"", SEC / 5),
        ("from \"b\"", SEC / 10),
        ("decay=100ms", SEC / 10),
        ("decay=300ms", 1000),
        ("from \"a\" decay=150ms", SEC / 5),
    ] {
        rig.say(&format!("s.r {change}"));
        out.extend(rig.play(frames));
    }
    assert!(peak(&out) > 1e-2);
    let jump = jump(&out[SEC / 5..]);
    assert!(jump < SMOOTH, "{jump}");
}

#[test]
fn the_same_again_changes_nothing() {
    let recs = [rec("a", tail(0.4, 14_400, 37))];
    let run = |again: &str| {
        let mut rig = hissing(&recs, "from \"a\" decay=300ms");
        let mut out = rig.play(3000);
        if !again.is_empty() {
            assert!(rig.say(again).contains("W101"), "{again}");
        }
        out.extend(rig.play(6000));
        out
    };
    let want = run("");
    for again in ["h.r from \"a\"", "h.r from \"a\" decay=300ms"] {
        assert_eq!(run(again), want, "{again}");
    }
}

/// A click through `first`, over before `change` comes 2000 frames later: from
/// 50 ms after that it is `then` from the start, to its very end.
fn rings_on_as(first: &str, change: &str, then: &str) {
    // as loud at the end as at the start, so that a missing end is seen
    let recs = [
        rec("tick", vec![A]),
        rec("short", noise(2400, 50)),
        rec("long", noise(12_000, 51)),
        rec("fading", tail(0.3, 12_000, 52)),
    ];
    let want = wet(&recs, then, 18_000);
    let what = format!("{first}, then {change}");
    // the sound has ended, or is stopped
    for (voice, how) in [("tick", "k gain=1"), ("click", "stop k")] {
        let voice = format!("voice k from \"{voice}\"");
        let fx = format!("k {{ reverb r {first} mix=1 }}");
        let mut rig = with(1, &recs, &[&voice, &fx, "start k"]);
        let mut out = rig.play(1000);
        rig.say(how);
        out.extend(rig.play(1000));
        rig.say(&format!("k.r {change}"));
        out.extend(rig.play(18_000 - 2000));
        let from = 2000 + FADE + MS;
        assert!(peak(&want[from..]) > 1e-3, "{what}: nothing to hear");
        for (n, (o, w)) in out.chunks(1200).zip(want.chunks(1200)).enumerate() {
            // under -90 dB it may sleep
            let close = 0.01 * peak(w) + 3e-5;
            for (i, (o, w)) in o.iter().zip(w).enumerate() {
                let f = n * 1200 + i;
                assert!(
                    f < from || (o - w).abs() <= close,
                    "{what}, {how}: frame {f}: {o}, wanted {w}"
                );
            }
        }
        rig.play(SEC / 2);
        assert_eq!(peak(&rig.play(SEC / 8)), 0.0, "{what}, {how}: silence");
    }
}

#[test]
fn a_longer_recording_or_decay_while_it_rings_lasts_to_its_end() {
    let (short, long) = ("from \"short\"", "from \"long\"");
    rings_on_as(short, long, long);
    let slow = "from \"fading\" decay=250ms";
    rings_on_as("from \"fading\" decay=100ms", "decay=250ms", slow);
}

#[test]
fn another_pre_while_it_rings_cuts_nothing_off() {
    // a change moves what goes in from then on; what went in through the old
    // gap rings for the length of the recording
    let recs = [
        rec("short", noise(40 * MS, 56)),
        rec("long", noise(SEC / 4, 57)),
    ];
    let changed = |first: &str, at: usize, change: &str| {
        let mut rig = click_through(&recs, &format!("{first} mix=1"));
        let mut out = rig.play(400);
        rig.say("stop k");
        out.extend(rig.play(at - 400));
        rig.say(&format!("k.r {change}"));
        out.extend(rig.play(26_000 - at));
        rig.play(SEC / 2);
        assert_eq!(peak(&rig.play(SEC / 8)), 0.0, "{change}: silence");
        out
    };
    // longer: the first is heard out, then the click comes through the new gap
    let out = changed("from \"short\"", 500, "pre=250ms");
    let old = wet(&recs, "from \"short\"", 40 * MS);
    same(&out[..40 * MS], &old, "what went in rings on");
    let new = wet(&recs, "from \"short\" pre=250ms", 26_000);
    let from = 500 + 60 * MS + 40 * MS;
    same(&out[from..], &new[from..], "then as with the new gap");
    // shorter, when all has gone in
    let gap = "from \"long\" pre=250ms";
    let out = changed(gap, 14_000, "pre=0");
    same(&out, &wet(&recs, gap, 26_000), "to the end of what went in");
}

/// Changes one after the other, a bit over 4096 frames apart, so that each ends
/// `by` frames later in a round of 4096, counted from the first frame heard:
/// on each of `ends`. In between it is what it would be with that recording
/// alone. Every channel hears the same, so a mono session tells what that is.
fn changes_ending_on(ch: usize, ends: &[usize], by: usize) {
    const ROUND: usize = 4096;
    let hiss = noise(SEC, 77);
    let start = |ch: usize, name: &str| {
        let recs = [
            wide("hiss", ch as u32, interleave(&vec![hiss.clone(); ch])),
            rec("a", noise(13_000, 53)),
            rec("b", noise(13_000, 54)),
        ];
        let fx = format!("h {{ reverb r from \"{name}\" mix=1 }}");
        with(ch, &recs, &[HISS, &fx, "start h"])
    };
    let mut rig = start(ch, "a");
    let mut alone = [("b", start(1, "b")), ("a", start(1, "a"))];
    let first = ROUND + ends[0] - FADE;
    rig.play(first);
    for (_, rig) in &mut alone {
        rig.play(first);
    }
    for end in ends {
        rig.say(&format!("h.r from \"{}\"", alone[0].0));
        let out = rig.play(ROUND + by);
        let [want, _] = alone.each_mut().map(|(_, rig)| rig.play(ROUND + by));
        for c in 0..ch {
            let what = format!("channel {c} of {ch}, ends on {end}");
            same(&channel(&out, c, ch)[FADE..], &want[FADE..], &what);
        }
        alone.swap(0, 1);
    }
}

#[test]
fn a_change_may_end_on_any_frame() {
    // one of these was wrong once
    let ends: Vec<usize> = (4060..4077).collect();
    changes_ending_on(1, &ends, 1);
}

#[test]
fn a_change_may_end_on_any_frame_in_8_channels() {
    // each was wrong once, for two of the channels
    changes_ending_on(8, &[4066, 4068, 4070, 4072], 2);
}

// ---- waiting lines ----

#[test]
fn a_waiting_line_changes_it_on_its_beat() {
    for line in [
        "k.r from \"b\" at 1",
        "wait 1 by main then k.r from \"b\"",
        "k.r from \"b\" after 1",
    ] {
        let mut rig = with(1, &combs(), &[K, COMB]);
        rig.lines(&["start k", line]);
        assert!(rig.cp.state(None).unwrap().contains("from \"a\""), "{line}");
        let out = rig.play(BEAT + 8000);
        moves(&heard(&out, 0), BEAT, 1.0, 0.0, line);
        moves(&heard(&out, 10), BEAT, 0.0, 1.0, line);
        assert!(rig.cp.state(None).unwrap().contains("from \"b\""), "{line}");
    }
}

#[test]
fn a_script_makes_one_and_changes_it() {
    let mut rig = with(1, &combs(), &[K]);
    rig.script(&format!(
        "{COMB}\nstart k\nwait 1\nk.r from \"b\"\nwait 1\n"
    ));
    let out = rig.play_script(32_000);
    let b = heard(&out, 10);
    never(&b[..BEAT / 100], "b, before its line");
    near(b[(BEAT + 4000) / 100], 1.0, 1e-3, "b");
    never(&heard(&out, 0)[(BEAT + 4000) / 100..], "a");
}

#[test]
fn a_waiting_line_makes_one() {
    let want = with(1, &room(), &[K, ROOM, "start k"]).play(9000);
    let mut rig = with(1, &room(), &[K]);
    rig.say("wait 1 by main then k { reverb r from \"room\" mix=1 }");
    assert!(!rig.cp.state(None).unwrap().contains("reverb"));
    rig.play(BEAT + 100);
    assert!(
        rig.cp
            .state(None)
            .unwrap()
            .contains("reverb r from \"room\"")
    );
    rig.say("start k");
    same(&rig.play(9000), &want, "as typed");
}

#[test]
fn the_last_of_two_waiting_changes_on_one_beat_counts() {
    let mut rig = with(1, &combs(), &[K, COMB, "start k"]);
    rig.lines(&[
        "k.r from \"c\" at 1",
        "k.r from \"b\" at 1",
        "k.r from \"d\"",
    ]);
    rig.play(BEAT - 100);
    assert!(rig.cp.state(None).unwrap().contains("from \"d\""));
    let out = rig.play(9000);
    assert!(rig.cp.state(None).unwrap().contains("from \"b\""));
    // two changes at one moment: 50 ms, and at most as much again
    let done = 100 + 2 * FADE + MS;
    let end: Vec<f32> = out[done..].iter().map(|s| s.abs()).collect();
    let loud = 0.01 * peak(&end);
    let clicks: Vec<usize> = (0..end.len()).filter(|&i| end[i] > loud).collect();
    assert!(clicks.len() > 30);
    // the first click was on frame 0, so `b` is heard 10 after each hundred
    let at = |i: &usize| (BEAT - 100 + done + i) % 100;
    assert!(clicks.iter().all(|i| at(i) == 10), "{clicks:?}");
}

#[test]
fn a_waiting_line_is_dropped_with_what_it_names() {
    // with the voice, and with the reverb
    for gone in ["remove k", "remove k.r"] {
        let mut rig = with(1, &combs(), &[K, COMB, "k.r from \"b\" at 1"]);
        let said = rig.say(gone);
        assert!(said.contains("W103"), "{gone}: {said}");
        rig.play(BEAT + 100);
        if gone == "remove k" {
            rig.say(K);
        }
        rig.lines(&[COMB, "start k"]);
        let out = rig.play(5000);
        never(&heard(&out, 10), "b");
        near(heard(&out, 0)[40], 1.0, 1e-3, "a new one works");
    }
    let mut rig = with(1, &combs(), &[K]);
    rig.say(&format!("wait 1 by main then {COMB}"));
    assert!(rig.say("remove k").contains("W103"));
    assert_eq!(peak(&rig.play(2 * BEAT)), 0.0);
}

#[test]
fn a_waiting_line_is_dropped_with_its_recording() {
    for line in ["k.r from \"b\" at 1", "wait 1 by main then k.r from \"b\""] {
        let mut rig = with(1, &combs(), &[K, COMB, "start k", line]);
        let said = rig.say("remove \"b\"");
        assert!(said.contains("W103"), "{said}");
        let out = rig.play(BEAT + 6000);
        never(&heard(&out, 10), "b");
        near(heard(&out, 0)[(BEAT + 5000) / 100], 1.0, 1e-3, "a goes on");
        let state = rig.cp.state(None).unwrap();
        assert!(state.contains("reverb r from \"a\""), "{state}");
    }
}

// ---- rescan ----

#[test]
fn rescan_leaves_a_reverb_its_recording() {
    // the packaged one, and then a file of that name turns up
    let h = tail(0.3, 6000, 38);
    let dir = folder("rescan", "room.wav", 48_000, &h);
    let run = |again: bool| {
        let mut rig = with(1, &[], &[K, "voice j from \"click\""]);
        rig.cp.engine_state.set_assets_dir(Some(dir.clone()));
        rig.say("rescan");
        rig.lines(&[
            "k { reverb r from \"room\" mix=1 }",
            "j { reverb r from \"hall\" mix=1 }",
            "start k",
            "start j",
        ]);
        let mut out = rig.play(2000);
        if again {
            write(&dir, "room.wav", 48_000, &[1.0]);
            write(&dir, "hall.wav", 48_000, &[1.0]);
            let said = rig.say("rescan");
            assert!(said.contains("hall"), "{said}");
        }
        out.extend(rig.play(4000));
        rig.say("start k and start j");
        out.extend(rig.play(6000));
        out
    };
    let want = run(false);
    let got = run(true);
    let _ = std::fs::remove_dir_all(&dir);
    same(&got, &want, "both keep what they had");
}

// ---- the plan's lines ----

#[test]
fn the_lines_from_the_plan() {
    let recs = [
        rec("plate", tail(0.6, SEC / 2, 45)),
        rec("my-stairwell", tail(2.4, 2 * SEC, 46)),
        rec("tunnel", tail(2.3, 2 * SEC, 47)),
    ];
    let mut rig = with(
        2,
        &recs,
        &[
            "voice snare from \"click\"",
            "voice keys from \"sine\" loop=forward",
        ],
    );
    for line in [
        "snare { reverb r from \"plate\" mix=0.3 }",
        "keys  { reverb r from \"my-stairwell\" decay=2s }",
        "group hall { reverb r from \"hall\" mix=1 }",
        "snare { send s to=hall }",
        "start snare and start keys",
        "keys.r from \"tunnel\"",
    ] {
        assert_eq!(rig.say(line), "", "{line}");
        assert!(rig.play(4800).iter().all(|s| s.is_finite()), "{line}");
    }
    assert!(peak(&rig.play(4800)) > 1e-3);
    assert!(step(&rig.play(4800)) < 0.1);
}
