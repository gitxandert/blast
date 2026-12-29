//! SPACEb's language side: `reverb`'s settings, units, errors, `state`, and
//! its reserved word. The sound is tested in `engine/fx/reverb_tests.rs`.

use crate::audio_processing::commands::testing::*;
use crate::audio_processing::commands::*;

fn session() -> CmdProcessor {
    let mut cp = lang_processor();
    lok(&mut cp, "voice kick from \"kick\"");
    cp
}

fn with_reverb(settings: &str) -> CmdProcessor {
    let mut cp = session();
    lok(&mut cp, &format!("kick {{ reverb r {settings} }}"));
    cp.outbox.clear();
    cp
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

// the code of a line that must fail, and that changes nothing
fn code(cp: &mut CmdProcessor, line: &str) -> &'static str {
    let before = cp.state(None).unwrap();
    let code = lerr(cp, line)[0].code.as_str();
    assert_eq!(
        cp.state(None).unwrap(),
        before,
        "'{line}' changed something"
    );
    code
}

const SETTINGS: [&str; 7] = ["size", "decay", "tone", "wobble", "pre", "mix", "gain"];

#[test]
fn reverb_takes_every_setting_at_its_limits() {
    let mut cp = with_reverb("");
    for line in [
        "kick.r size=0",
        "kick.r size=1",
        "kick.r decay=100ms",
        "kick.r decay=60s",
        "kick.r decay=0.1s",
        // a bare time is milliseconds
        "kick.r decay=500",
        "kick.r tone=200",
        "kick.r tone=20000",
        "kick.r wobble=0",
        "kick.r wobble=1",
        "kick.r pre=0",
        "kick.r pre=250ms",
        "kick.r pre=0ms",
        "kick.r pre=0.2s",
        "kick.r pre=20",
        "kick.r mix=0",
        "kick.r mix=1",
        "kick.r gain=-3db",
    ] {
        assert_eq!(said(&mut cp, line), "", "{line}");
    }
}

#[test]
fn reverb_out_of_range() {
    let mut cp = with_reverb("");
    for line in [
        "kick.r size=1.1",
        "kick.r size=-0.1",
        "kick.r decay=99ms",
        "kick.r decay=61s",
        // a bare time is milliseconds, so this is 6 ms and not 6 s
        "kick.r decay=6",
        "kick.r decay=0",
        "kick.r tone=100",
        "kick.r tone=20001",
        "kick.r wobble=1.5",
        "kick.r wobble=-1",
        "kick.r pre=251ms",
        "kick.r pre=1s",
        "kick.r mix=1.5",
        // both ends of a random value, and where a glide goes
        "kick.r size=(roll(0.5, 2) every note)",
        "kick.r decay=(pick(1s, 90s) every note)",
        "kick.r pre=300ms over 1b",
        // a new one, too
        "kick { reverb x size=2 }",
    ] {
        assert_eq!(code(&mut cp, line), "E403", "{line}");
    }
}

#[test]
fn reverb_wrong_values() {
    let mut cp = with_reverb("");
    for line in [
        "kick.r decay=3hz",
        "kick.r size=2s",
        "kick.r size=big",
        "kick.r wobble=1b",
        "kick.r wobble=yes",
        "kick.r pre=yes",
    ] {
        assert_eq!(code(&mut cp, line), "E402", "{line}");
    }
}

#[test]
fn reverb_times_are_not_in_beats() {
    let mut cp = with_reverb("");
    for line in [
        "kick.r decay=1b",
        "kick.r pre=0.25b",
        "kick.r decay=2b over 1b",
        "kick.r decay=(roll(1b, 2b) every note)",
        "kick.r pre=(pick(10ms, 0.1b) every note)",
        "kick { reverb x decay=4b }",
    ] {
        assert_eq!(code(&mut cp, line), "E402", "{line}");
    }
}

#[test]
fn reverb_depth_is_a_bare_number() {
    let mut cp = with_reverb("");
    for target in ["decay", "pre", "size"] {
        for depth in ["4ms", "0.004s", "(roll(1ms, 4ms) every note)"] {
            for line in [
                format!("kick {{ lfo l to=r.{target} depth={depth} freq=1b }}"),
                format!("kick {{ env e to=r.{target} depth={depth} }}"),
            ] {
                assert_eq!(code(&mut cp, &line), "E402", "{line}");
            }
        }
    }
    said(&mut cp, "kick { lfo l to=r.pre depth=4 freq=1b }");
    assert_eq!(code(&mut cp, "kick.l depth=5ms"), "E402");
    // a delay beside it still takes them
    said(&mut cp, "kick { delay d }");
    said(&mut cp, "kick { lfo m to=d.time depth=4ms freq=1b }");
}

#[test]
fn reverb_has_no_other_settings() {
    let mut cp = with_reverb("");
    lok(&mut cp, "kick { filter f }");
    let unknown = code(&mut cp, "kick.f nonsense=1");
    // `damp` became `tone`; the memory has no setting; the rest is the delay's
    for setting in ["damp=0.5", "length=4s", "time=1b", "fb=0.5", "pingpong=yes"] {
        let line = format!("kick.r {setting}");
        assert_eq!(code(&mut cp, &line), unknown, "{line}");
    }
}

#[test]
fn reverb_settings_glide_and_take_random_values() {
    let mut cp = with_reverb("");
    for (setting, a, b) in [
        ("size", "0.2", "1"),
        ("decay", "1s", "20s"),
        ("tone", "1000", "9000"),
        ("wobble", "0", "0.9"),
        ("pre", "0ms", "200ms"),
        ("mix", "0.1", "1"),
        ("gain", "0.5", "0.9"),
    ] {
        for value in [
            format!("{a} over 2b"),
            format!("{b} over 1b exp"),
            format!("(roll({a}, {b}) every note)"),
            format!("(pick({a}, {b}) every note)"),
            format!("(roll({a}, {b}) every 1b)"),
            format!("(pick({a}, {b}) every 1b over 0.5b)"),
            format!("(roll({a}, {b}) every note) over 1b"),
        ] {
            let line = format!("kick.r {setting}={value}");
            assert_eq!(said(&mut cp, &line), "", "{line}");
        }
    }
    // ms and s are one unit
    assert_eq!(
        said(&mut cp, "kick.r decay=(pick(500ms, 2s) every note)"),
        ""
    );
}

#[test]
fn reverb_lfo_and_env_targets() {
    let mut cp = with_reverb("");
    for target in SETTINGS {
        for line in [
            format!("kick {{ lfo l{target} to=r.{target} depth=0.1 freq=1b }}"),
            format!("kick {{ env e{target} to=r.{target} depth=0.1 decay=1b sustain=0 }}"),
        ] {
            assert_eq!(said(&mut cp, &line), "", "{line}");
        }
    }
    let text = cp.state(None).unwrap();
    let mut fresh = lang_processor();
    lok(&mut fresh, &text);
    assert_eq!(fresh.state(None).unwrap(), text);
    assert_eq!(
        code(&mut cp, "kick { lfo x to=r.damp depth=0.1 freq=1b }"),
        "E401"
    );
}

#[test]
fn reverb_state_prints_only_what_differs() {
    for settings in [
        "",
        "size=0.7 decay=4s tone=6000 wobble=0.3 pre=10ms mix=0.3 gain=1",
        "decay=4000 pre=0.01s",
    ] {
        let cp = with_reverb(settings);
        let text = cp.state(None).unwrap();
        assert!(text.contains("reverb r"), "{text}");
        for word in SETTINGS {
            assert!(
                !text.contains(&format!("{word}=")),
                "{settings}: {word}: {text}"
            );
        }
    }
}

#[test]
fn reverb_state_round_trips() {
    for (settings, words) in [
        (
            "size=0.2 decay=500ms tone=8000 wobble=0 pre=0 mix=1 gain=0.5",
            vec![
                "size=0.2",
                "decay=500ms",
                "tone=8000",
                "wobble=0",
                "pre=0",
                "mix=1",
                "gain=0.5",
            ],
        ),
        // times in ms, as the delay's and the comp's
        ("decay=20s pre=0.2s", vec!["decay=20000ms", "pre=200ms"]),
        ("decay=750", vec!["decay=750ms"]),
        // a gain and a mix of 0 are values like any other
        ("gain=0 mix=0", vec!["gain=0", "mix=0"]),
        ("size=0 wobble=1", vec!["size=0", "wobble=1"]),
        ("decay=(roll(1s, 3s) every note)", vec!["decay=(roll("]),
    ] {
        let cp = with_reverb(settings);
        let text = cp.state(None).unwrap();
        for word in words {
            assert!(text.contains(word), "{settings}: {word}: {text}");
        }
        let mut fresh = lang_processor();
        lok(&mut fresh, &text);
        assert_eq!(fresh.state(None).unwrap(), text, "{settings}");
    }
}

#[test]
fn reverb_same_value_again_is_w101() {
    let mut cp = with_reverb("decay=2s");
    assert!(said(&mut cp, "kick.r decay=2000ms").contains("W101"));
    assert!(said(&mut cp, "kick.r size=0.7").contains("W101"));
    assert_eq!(said(&mut cp, "kick.r size=0.6"), "");
}

#[test]
fn reverb_on_a_group_two_of_them_and_removed() {
    let mut cp = session();
    lok(&mut cp, "group g { kick }");
    lok(&mut cp, "g { reverb r size=1; reverb q decay=1s }");
    lok(&mut cp, "g.kick { reverb r }");
    let text = cp.state(None).unwrap();
    assert!(text.contains("reverb r size=1"), "{text}");
    assert!(text.contains("reverb q decay=1000ms"), "{text}");
    lok(&mut cp, "remove g.r");
    let text = cp.state(None).unwrap();
    assert!(!text.contains("size=1"), "{text}");
    assert!(text.contains("reverb q"), "{text}");
    // a new one of the same name starts from the defaults
    lok(&mut cp, "g { reverb r }");
    assert!(!cp.state(None).unwrap().contains("size="));
}

#[test]
fn reverb_is_a_reserved_word() {
    let mut cp = session();
    for line in [
        "voice reverb from \"kick\"",
        "clock reverb 100b",
        "group reverb { kick }",
        "kick { seq reverb 1 2 }",
        "kick { filter reverb }",
    ] {
        assert_eq!(code(&mut cp, line), "E303", "{line}");
    }
}

// guard: passes before and after; a setting's word is no reserved word
#[test]
fn reverb_settings_are_still_names() {
    let mut cp = session();
    for word in SETTINGS {
        lok(&mut cp, &format!("voice {word} from \"kick\""));
    }
}

#[test]
fn help_reverb() {
    let mut cp = session();
    let text = said(&mut cp, "help reverb");
    for word in SETTINGS {
        assert!(text.contains(word), "{word}: {text}");
    }
    let card = crate::audio_processing::commands::lang::card();
    assert!(card.contains("reverb"), "the card lists the effects");
}

#[test]
fn cut_does_not_take_a_reverb() {
    let mut cp = with_reverb("");
    assert_eq!(code(&mut cp, "cut kick.r"), "E402");
}
