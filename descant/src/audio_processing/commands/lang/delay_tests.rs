//! SPACEa's language side: `delay`'s settings, units, errors and warnings,
//! `state`, the reserved words and what `cut` takes. The sound is tested in
//! `engine/fx/delay_tests.rs` and `engine/fx/tail_tests.rs`.

use crate::audio_processing::commands::testing::*;
use crate::audio_processing::commands::*;

fn session() -> CmdProcessor {
    let mut cp = lang_processor();
    lok(&mut cp, "voice kick from \"kick\"");
    cp
}

fn with_delay(settings: &str) -> CmdProcessor {
    let mut cp = session();
    lok(&mut cp, &format!("kick {{ delay d {settings} }}"));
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

#[test]
fn delay_takes_every_setting_at_its_limits() {
    let mut cp = with_delay("");
    for line in [
        "kick.d time=1ms",
        "kick.d length=60s",
        "kick.d time=60s",
        "kick.d time=0.01b",
        "kick.d fb=0",
        "kick.d fb=0.98",
        "kick.d tone=200",
        "kick.d tone=20000",
        "kick.d pingpong=yes",
        "kick.d pingpong=no",
        "kick.d mix=0",
        "kick.d mix=1",
        "kick.d gain=-3db",
        "kick.d time=1s",
        "kick.d length=50",
    ] {
        let said = said(&mut cp, line);
        // the last one leaves the time longer than the length
        assert_eq!(
            said.contains("W104"),
            line.ends_with("length=50"),
            "{line}: {said}"
        );
    }
}

#[test]
fn delay_out_of_range() {
    let mut cp = with_delay("");
    for line in [
        "kick.d time=0.5ms",
        "kick.d time=61s",
        // a bare time is milliseconds, so this is under 1 ms
        "kick.d time=0.75",
        "kick.d time=0b",
        "kick.d fb=0.99",
        "kick.d fb=-0.1",
        "kick.d tone=100",
        "kick.d tone=30000",
        "kick.d length=10ms",
        "kick.d length=61s",
    ] {
        assert_eq!(code(&mut cp, line), "E403", "{line}");
    }
}

#[test]
fn delay_wrong_values() {
    let mut cp = with_delay("");
    for line in [
        "kick.d time=3hz",
        "kick.d length=1b",
        "kick.d fb=1b",
        "kick.d pingpong=maybe",
    ] {
        assert_eq!(code(&mut cp, line), "E402", "{line}");
    }
    // `over` and `rand` as on any setting that takes neither
    lok(&mut cp, "kick { filter f }");
    let over = code(&mut cp, "kick.f type=hp over 1b");
    let random = code(&mut cp, "kick.f type=(pick(hp, lp) every note)");
    for line in ["kick.d pingpong=yes over 1b", "kick.d length=8s over 1b"] {
        assert_eq!(code(&mut cp, line), over, "{line}");
    }
    for line in [
        "kick.d length=(roll(1s, 2s) every note)",
        "kick.d pingpong=(pick(yes, no) every note)",
    ] {
        assert_eq!(code(&mut cp, line), random, "{line}");
    }
}

#[test]
fn delay_settings_glide_and_take_random_values() {
    let mut cp = with_delay("");
    for line in [
        "kick.d time=1b over 2b",
        "kick.d fb=0.8 over 4b",
        "kick.d tone=1000 over 1b",
        "kick.d mix=1 over 1b",
        "kick.d gain=0.5 over 1b",
        "kick.d time=(roll(0.25b, 1b, 0.25b) every note)",
        "kick.d time=(pick(0.25b, 0.5b) every note)",
        "kick.d time=(roll(100ms, 200ms) every note)",
        "kick.d time=(pick(100ms, 0.2s) every note)",
        "kick.d fb=(roll(0.1, 0.8) every note)",
        "kick.d tone=(pick(500, 5000) every note)",
        "kick.d mix=(roll(0.1, 0.5) every 1b)",
        "kick.d gain=(roll(0.5, 1) every note) over 1b",
    ] {
        said(&mut cp, line);
    }
}

#[test]
fn delay_across_units() {
    let mut cp = with_delay("time=0.5b");
    assert_eq!(code(&mut cp, "kick.d time=500ms over 1b"), "E402");
    said(&mut cp, "kick.d time=500ms");
    assert_eq!(code(&mut cp, "kick.d time=1b over 1b"), "E402");
    said(&mut cp, "kick.d time=600ms over 1b");
    said(&mut cp, "kick.d time=1b");
    assert_eq!(
        code(&mut cp, "kick.d time=(roll(1b, 500ms) every note)"),
        "E402"
    );
    assert_eq!(
        code(&mut cp, "kick.d time=(pick(0.5b, 90ms) every note)"),
        "E402"
    );
    assert_eq!(
        code(&mut cp, "kick.d time=(pick(0.5b, 90) every note)"),
        "E402"
    );
}

#[test]
fn delay_time_longer_than_length_warns() {
    for (settings, warns) in [
        ("", false),
        ("time=5s", true),
        ("time=5s length=8s", false),
        ("time=4s", false),
        // 10 beats at 120b are 5 s
        ("time=10b", true),
        ("time=8b", false),
    ] {
        let mut cp = session();
        let said = said(&mut cp, &format!("kick {{ delay d {settings} }}"));
        assert_eq!(said.contains("W104"), warns, "{settings}: {said}");
    }
    let mut cp = with_delay("time=2s");
    assert!(said(&mut cp, "kick.d length=1s").contains("W104"));
    // a line that gives neither says nothing
    assert_eq!(said(&mut cp, "kick.d fb=0.2"), "");
    assert!(said(&mut cp, "kick.d time=3s").contains("W104"));
    assert_eq!(said(&mut cp, "kick.d length=8s"), "");
}

#[test]
fn delay_same_length_again_is_w101() {
    let mut cp = with_delay("length=8s");
    assert!(said(&mut cp, "kick.d length=8000ms").contains("W101"));
    assert_eq!(said(&mut cp, "kick.d length=2s"), "");
}

#[test]
fn delay_state_prints_only_what_differs() {
    for settings in [
        "",
        "time=0.75b fb=0.4 tone=4000 pingpong=no length=4s mix=0.35 gain=1",
    ] {
        let cp = with_delay(settings);
        let text = cp.state(None).unwrap();
        assert!(text.contains("delay d"), "{text}");
        for word in [
            "time=", "fb=", "tone=", "pingpong", "length=", "mix=", "gain=",
        ] {
            assert!(!text.contains(word), "{settings}: {word}: {text}");
        }
    }
}

#[test]
fn delay_state_round_trips() {
    for (settings, words) in [
        (
            "time=0.5b fb=0.5 tone=8000 pingpong=yes length=8s mix=0.5 gain=0.5",
            vec![
                "time=0.5b",
                "fb=0.5",
                "tone=8000",
                "pingpong=yes",
                "length=8000ms",
                "mix=0.5",
                "gain=0.5",
            ],
        ),
        ("time=90ms", vec!["time=90ms"]),
        ("time=90", vec!["time=90ms"]),
        ("time=0.2s", vec!["time=200ms"]),
        // outside what a time in ms may be, but fine in beats
        ("time=0.5b length=60s", vec!["time=0.5b", "length=60000ms"]),
        ("time=1.5b", vec!["time=1.5b"]),
        ("time=5s", vec!["time="]),
    ] {
        let cp = with_delay(settings);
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
fn delay_on_a_group_and_removed() {
    let mut cp = session();
    lok(&mut cp, "group g { kick }");
    lok(&mut cp, "g { delay d pingpong=yes }");
    let text = cp.state(None).unwrap();
    assert!(text.contains("delay d pingpong=yes"), "{text}");
    lok(&mut cp, "remove g.d");
    assert!(!cp.state(None).unwrap().contains("delay"));
    lok(&mut cp, "g { delay d }");
    assert!(!cp.state(None).unwrap().contains("pingpong"));
}

#[test]
fn delay_and_cut_are_reserved_words() {
    let mut cp = session();
    for line in [
        "voice delay from \"kick\"",
        "voice cut from \"kick\"",
        "clock cut 100b",
        "group delay { kick }",
        "kick { seq cut 1 2 }",
        "kick { filter delay }",
    ] {
        assert_eq!(code(&mut cp, line), "E303", "{line}");
    }
}

#[test]
fn delay_lfo_and_env_targets() {
    let mut cp = with_delay("");
    for (i, target) in ["time", "fb", "tone", "mix", "gain"].iter().enumerate() {
        lok(
            &mut cp,
            &format!("kick {{ lfo l{i} to=d.{target} depth=0.1 freq=1b }}"),
        );
        lok(
            &mut cp,
            &format!("kick {{ env e{i} to=d.{target} depth=0.1 }}"),
        );
    }
    for target in ["pingpong", "length"] {
        assert_eq!(
            code(
                &mut cp,
                &format!("kick {{ lfo x to=d.{target} depth=0.1 freq=1b }}")
            ),
            "E401"
        );
        assert_eq!(
            code(
                &mut cp,
                &format!("kick {{ env y to=d.{target} depth=0.1 }}")
            ),
            "E401"
        );
    }
}

#[test]
fn delay_time_depth_in_milliseconds() {
    let mut cp = with_delay("");
    for line in [
        "kick { lfo a to=d.time depth=4ms freq=3s }",
        "kick.a depth=0.004s",
        "kick.a depth=(roll(1ms, 4ms) every note)",
        "kick.a depth=(pick(1ms, 4ms) every note)",
        "kick.a depth=2",
        "kick.a depth=3ms over 1b",
        "kick { env b to=d.time depth=4ms }",
        "kick { env c to=d.time depth=(roll(1ms, 4ms) every note) }",
    ] {
        said(&mut cp, line);
    }
    let text = cp.state(None).unwrap();
    let mut fresh = lang_processor();
    lok(&mut fresh, &text);
    assert_eq!(fresh.state(None).unwrap(), text);
}

#[test]
fn a_depth_in_milliseconds_is_for_delay_time_only() {
    let mut cp = with_delay("");
    lok(&mut cp, "kick { lfo f to=d.fb depth=0.1 freq=1b }");
    for line in [
        "kick { lfo a to=d.fb depth=4ms freq=1b }",
        "kick { lfo a to=gain depth=4ms freq=1b }",
        "kick { lfo a to=pan depth=(roll(1ms, 4ms) every note) freq=1b }",
        "kick { env a to=d.mix depth=4ms }",
        "kick { env a to=pitch depth=(pick(1ms, 4ms) every note) }",
        "kick.f depth=4ms",
    ] {
        assert_eq!(code(&mut cp, line), "E402", "{line}");
    }
}

#[test]
fn help_delay() {
    let mut cp = session();
    let text = said(&mut cp, "help delay");
    for word in ["time", "fb", "tone", "pingpong", "length", "mix", "gain"] {
        assert!(text.contains(word), "{word}: {text}");
    }
}

fn things() -> CmdProcessor {
    let mut cp = session();
    lok(
        &mut cp,
        "kick { delay d; seq s 1 2; lfo w to=pan depth=0.1 freq=1b; env e }",
    );
    lok(&mut cp, "clock other 100b");
    lok(&mut cp, "buffer take from=kick length=1b on main");
    cp
}

#[test]
fn cut_takes_voices_and_groups_only() {
    let mut cp = things();
    for line in [
        "cut main",
        "cut other",
        "cut kick.s",
        "cut kick.w",
        "cut kick.e",
        "cut kick.d",
        "cut take",
        "cut \"kick\"",
        "cut kick main",
    ] {
        let before = cp.state(None).unwrap();
        let errs = lerr(&mut cp, line);
        assert_eq!(errs[0].code.as_str(), "E402", "{line}: {}", errs[0].message);
        assert!(
            errs[0].message.contains("cut takes voices and groups"),
            "{line}: {}",
            errs[0].message
        );
        assert_eq!(cp.state(None).unwrap(), before, "{line}");
    }
}

#[test]
fn state_after_cut_is_what_stop_gives() {
    for (cut, stop) in [
        ("cut", "stop all"),
        ("cut all", "stop all"),
        ("cut kick", "stop kick"),
        ("cut g", "stop g"),
        ("cut kick hat", "stop kick hat"),
    ] {
        let after = |line: &str| {
            let mut cp = things();
            lok(&mut cp, "voice hat from \"hat\"");
            lok(&mut cp, "voice sn from \"snare\"");
            lok(&mut cp, "group g { sn }");
            lok(&mut cp, "start kick hat g");
            said(&mut cp, line);
            cp.state(None).unwrap()
        };
        assert_eq!(after(cut), after(stop), "{cut}");
    }
}

#[test]
fn cut_can_wait() {
    for line in [
        "cut at 16",
        "cut kick at 4 by main",
        "cut after 2",
        "kick gain=0 over 1b then cut",
        "kick gain=0 over 1b thenif cut kick",
        "wait 4 then cut",
        "cut kick and start kick",
    ] {
        // a fresh session each: a waiting `cut` leaves `main` off
        let mut cp = things();
        said(&mut cp, line);
    }
}

#[test]
fn help_knows_cut_as_it_knows_stop() {
    let mut cp = session();
    assert!(said(&mut cp, "help stop").contains("stop"));
    assert!(said(&mut cp, "help cut").contains("cut"));
}
