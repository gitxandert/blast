//! SPACEd's language side: `reverb r from "NAME"`: names, settings, errors,
//! `state`. The sound is tested in `engine/fx/space_tests.rs`.

use crate::audio_processing::commands::testing::*;
use crate::audio_processing::commands::*;
use crate::audio_processing::dsc_time::sample_rate;
use crate::file_parsing::AudioFile;

const SEC: usize = 48_000;

/// Noise that falls by 60 dB in `t60` seconds, for as long.
fn tail(name: &str, t60: f32) -> AudioFile {
    let mut x: u32 = 12_345;
    let samples = (0..(t60 * SEC as f32) as usize)
        .map(|i| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = (x >> 16) as f32 / 32_768.0 - 1.0;
            0.5 * noise * 10f32.powf(-3.0 * i as f32 / SEC as f32 / t60)
        })
        .collect();
    AudioFile::new(name, "wav", 48_000, 1, 16, samples)
}

/// The voice `kick`, and the recordings `plate` (its own decay is 1 s),
/// `tunnel` (0.8 s) and `rooms/stairs` (0.3 s).
fn session() -> CmdProcessor {
    sample_rate::set(48_000);
    let files = vec![
        tail("kick", 0.1),
        tail("plate", 1.0),
        tail("tunnel", 0.8),
        tail("rooms/stairs", 0.3),
    ];
    let mut cp = CmdProcessor::new(EngineState::new(files, 2));
    cp.boot();
    lok(&mut cp, "voice kick from \"kick\"");
    cp
}

fn with_reverb(settings: &str) -> CmdProcessor {
    let mut cp = session();
    lok(&mut cp, &format!("kick {{ reverb r {settings} }}"));
    cp.outbox.clear();
    cp
}

fn plate() -> CmdProcessor {
    with_reverb("from \"plate\"")
}

// what a line that must work answers: its warnings
fn said(cp: &mut CmdProcessor, line: &str) -> String {
    let local = match cp.parse(line) {
        Ok(Parsed::Local(text)) => text,
        Ok(Parsed::Engine(_)) => String::new(),
        Err(e) => panic!("'{line}' failed: {e}"),
    };
    local + &std::mem::take(&mut cp.outbox)
}

// the first error of a line that must fail, and that changes nothing: its
// code, and its message with the suggestion
fn refused(cp: &mut CmdProcessor, line: &str) -> (&'static str, String) {
    let before = state(cp);
    let e = lerr(cp, line).swap_remove(0);
    assert_eq!(state(cp), before, "'{line}' changed something");
    let hint = e.suggestion.as_deref().unwrap_or("");
    (e.code.as_str(), format!("{} {hint}", e.message))
}

fn code(cp: &mut CmdProcessor, line: &str) -> &'static str {
    refused(cp, line).0
}

fn state(cp: &CmdProcessor) -> String {
    cp.state(None).unwrap()
}

fn round_trips(cp: &CmdProcessor) {
    let text = state(cp);
    let mut fresh = session();
    lok(&mut fresh, "remove kick");
    lok(&mut fresh, &text);
    assert_eq!(state(&fresh), text);
}

// ---- names ----

#[test]
fn from_takes_a_sound_or_a_packaged_recording() {
    let mut cp = session();
    lok(&mut cp, "group g { }");
    for line in [
        "kick { reverb a from \"plate\" }",
        "kick { reverb b from \"rooms/stairs\" mix=0.3 }",
        "kick { reverb c from \"hall\" }",
        "g { reverb d from \"hall\" mix=1 }",
        "kick.a from \"tunnel\"",
        "kick.a from \"hall\"",
        "kick.a from \"plate\" mix=0.5",
    ] {
        assert_eq!(said(&mut cp, line), "", "{line}");
    }
    round_trips(&cp);
}

#[test]
fn an_unknown_name_is_e301_with_the_nearest_of_both_kinds() {
    let mut cp = plate();
    for (name, near) in [("plte", "plate"), ("tunel", "tunnel"), ("hal", "hall")] {
        for line in [
            format!("kick {{ reverb x from \"{name}\" }}"),
            format!("kick.r from \"{name}\""),
            // read now, not on the beat
            format!("kick.r from \"{name}\" at 4"),
        ] {
            let (code, text) = refused(&mut cp, &line);
            assert_eq!(code, "E301", "{line}");
            assert!(text.contains(&format!("'{near}'")), "{line}: {text}");
        }
    }
}

#[test]
fn from_on_another_effect_is_e402() {
    let mut cp = session();
    for kind in ["filter", "drive", "crush", "loud", "comp", "delay"] {
        lok(&mut cp, &format!("kick {{ {kind} x{kind} }}"));
        for line in [
            format!("kick {{ {kind} y from \"plate\" }}"),
            format!("kick {{ {kind} y from \"hall\" }}"),
            format!("kick.x{kind} from \"plate\""),
        ] {
            assert_eq!(code(&mut cp, &line), "E402", "{line}");
        }
    }
    lok(&mut cp, "group g { }");
    let line = "kick { send s to=g from \"plate\" }";
    assert_eq!(code(&mut cp, line), "E402", "{line}");
}

// ---- settings ----

#[test]
fn it_takes_its_settings_at_their_limits() {
    let mut cp = plate();
    for line in [
        "kick.r decay=100ms",
        "kick.r decay=0.5s",
        // a bare time is milliseconds
        "kick.r decay=300",
        "kick.r tone=200",
        "kick.r tone=20000",
        "kick.r pre=250ms",
        "kick.r pre=0",
        "kick.r mix=1",
        "kick.r gain=-3db",
        "kick.r tone=900 over 2b",
        "kick.r pre=20ms over 1b",
        "kick.r mix=0 over 1b",
        "kick.r gain=1 over 1b",
        "kick.r tone=(roll(500, 4000) every note)",
        "kick.r from \"tunnel\" decay=600ms tone=3000 pre=5ms mix=0.5 gain=0.5",
        "kick { reverb x from \"tunnel\" decay=600ms }",
        "kick { lfo l to=r.tone depth=100 freq=1b; env e to=r.pre depth=4 decay=1b sustain=0 }",
    ] {
        assert_eq!(said(&mut cp, line), "", "{line}");
    }
}

#[test]
fn out_of_range_is_e403() {
    let mut cp = plate();
    for line in [
        "kick.r decay=99ms",
        "kick.r decay=61s",
        "kick.r tone=100",
        "kick.r tone=20001",
        "kick.r pre=251ms",
        "kick.r mix=1.5",
        "kick { reverb x from \"plate\" decay=50ms }",
    ] {
        assert_eq!(code(&mut cp, line), "E403", "{line}");
    }
}

// every time with a unit in `text`, in seconds
fn times_in(text: &str) -> Vec<f64> {
    let time = |w: &str| {
        let w = w.trim_end_matches('.');
        match w.strip_suffix("ms") {
            Some(ms) => ms.parse().ok().map(|t: f64| t / 1000.0),
            None => w.strip_suffix('s')?.parse().ok(),
        }
    };
    text.split(|c: char| c.is_whitespace() || "(),;:'\"=".contains(c))
        .filter_map(time)
        .collect()
}

#[test]
fn a_decay_longer_than_its_own_is_e403_and_names_it() {
    assert_eq!(
        times_in("not 2s: its own (980ms), or 1.5s."),
        [2.0, 0.98, 1.5]
    );
    let mut cp = plate();
    for (line, own) in [
        ("kick.r decay=1.3s", 1.0),
        ("kick { reverb x from \"plate\" decay=1.3s }", 1.0),
        ("kick { reverb x from \"rooms/stairs\" decay=500ms }", 0.3),
        ("kick.r decay=30s at 4", 1.0),
    ] {
        let (code, text) = refused(&mut cp, line);
        assert_eq!(code, "E403", "{line}: {text}");
        // what was asked for may be named, too
        let told = times_in(&text);
        let near = told.iter().any(|t| (t / own - 1.0).abs() < 0.1);
        assert!(near, "{line}: {text}");
    }
    // hall has its own, far under a minute
    assert_eq!(
        code(&mut cp, "kick { reverb x from \"hall\" decay=60s }"),
        "E403"
    );
}

#[test]
fn size_and_wobble_are_e402() {
    let mut cp = plate();
    for line in [
        "kick.r size=0.5",
        "kick.r wobble=0",
        "kick.r size=1 over 1b",
        "kick.r from \"tunnel\" wobble=0.3",
        "kick { reverb x from \"plate\" size=0.7 }",
        "kick { reverb x from \"hall\" wobble=0.1 }",
    ] {
        let (code, text) = refused(&mut cp, line);
        assert_eq!(code, "E402", "{line}");
        assert!(text.contains("a recording has a fixed size"), "{text}");
    }
}

#[test]
fn decay_does_not_move() {
    let mut cp = with_reverb("from \"plate\" decay=500ms");
    for line in [
        "kick.r decay=300ms over 1b",
        "kick.r decay=(roll(200ms, 400ms) every note)",
        "kick.r decay=(pick(200ms, 400ms) every note)",
        "kick.r decay=(roll(200ms, 400ms) every 1b)",
        "kick { reverb x from \"plate\" decay=(roll(200ms, 400ms) every note) }",
        "kick { lfo l to=r.decay depth=100 freq=1b }",
        "kick { env e to=r.decay depth=100 }",
    ] {
        assert_eq!(code(&mut cp, line), "E402", "{line}");
    }
}

// guard: passes before and after
#[test]
fn the_made_up_reverb_keeps_its_settings() {
    let mut cp = with_reverb("size=0.2 decay=60s wobble=1");
    for line in [
        "kick.r decay=1s over 1b",
        "kick.r decay=(roll(1s, 3s) every note)",
        "kick { lfo l to=r.decay depth=100 freq=1b }",
        "kick.r size=0.5",
        "kick.r wobble=0",
    ] {
        assert_eq!(said(&mut cp, line), "", "{line}");
    }
    let text = state(&with_reverb(""));
    assert!(!text.contains("reverb r from"), "{text}");
}

// ---- one kind and the other ----

#[test]
fn a_made_up_reverb_cannot_become_a_recorded_one() {
    let mut cp = with_reverb("");
    for line in [
        "kick.r from \"plate\"",
        "kick.r from \"hall\"",
        "kick.r from \"hall\" mix=0.5",
    ] {
        assert_eq!(code(&mut cp, line), "E407", "{line}");
    }
    // removed first, the name is free for one
    lok(&mut cp, "remove kick.r");
    assert_eq!(said(&mut cp, "kick { reverb r from \"plate\" }"), "");
    assert!(state(&cp).contains("reverb r from \"plate\""));
    // and for a made-up one again
    lok(&mut cp, "remove kick.r");
    assert_eq!(said(&mut cp, "kick { reverb r size=0.5 }"), "");
    assert!(!state(&cp).contains("plate"));
}

// ---- state, W101, help ----

#[test]
fn state_shows_from_and_what_differs() {
    // its defaults are not the made-up one's: those are printed
    for (settings, there, not) in [
        (
            "",
            &[][..],
            &["decay=", "tone=", "pre=", "mix=", "size=", "wobble="][..],
        ),
        (
            "tone=20000 pre=0 mix=0.3 gain=1",
            &[],
            &["tone=", "pre=", "mix="],
        ),
        (
            "tone=6000 pre=10ms",
            &["tone=6000", "pre=10ms"],
            &["decay="],
        ),
        ("decay=500ms", &["decay=500ms"], &["tone="]),
        ("mix=1 gain=0.5", &["mix=1", "gain=0.5"], &["decay="]),
    ] {
        let cp = with_reverb(&format!("from \"plate\" {settings}"));
        let text = state(&cp);
        assert!(text.contains("reverb r from \"plate\""), "{text}");
        for word in there {
            assert!(text.contains(word), "{settings}: {word}: {text}");
        }
        for word in not {
            assert!(!text.contains(word), "{settings}: {word}: {text}");
        }
        round_trips(&cp);
    }
}

#[test]
fn state_follows_a_change() {
    let mut cp = with_reverb("from \"plate\" decay=500ms mix=0.5");
    lok(&mut cp, "kick.r from \"tunnel\"");
    let text = state(&cp);
    assert!(text.contains("reverb r from \"tunnel\""), "{text}");
    assert!(!text.contains("reverb r from \"plate\""), "{text}");
    // what the line doesn't name stays
    assert!(text.contains("decay=500ms"), "{text}");
    assert!(text.contains("mix=0.5"), "{text}");
    round_trips(&cp);
    lok(&mut cp, "kick.r decay=200ms");
    assert!(state(&cp).contains("decay=200ms"));
    // on a group and a member, and packaged
    lok(&mut cp, "group g { kick }");
    lok(&mut cp, "g { reverb q from \"hall\" }");
    assert!(state(&cp).contains("reverb q from \"hall\""));
    round_trips(&cp);
}

#[test]
fn the_same_again_is_w101() {
    let mut cp = with_reverb("from \"plate\" decay=500ms");
    for line in [
        "kick.r from \"plate\"",
        "kick.r decay=0.5s",
        "kick.r from \"plate\" decay=500ms",
    ] {
        assert!(said(&mut cp, line).contains("W101"), "{line}");
    }
    assert_eq!(said(&mut cp, "kick.r from \"tunnel\""), "");
    assert_eq!(said(&mut cp, "kick.r from \"plate\" decay=400ms"), "");
}

#[test]
fn help_reverb_shows_from() {
    let text = said(&mut session(), "help reverb");
    // `from "NAME"`: the word alone is in the sentence about `size`
    assert!(text.contains("from \""), "{text}");
}
