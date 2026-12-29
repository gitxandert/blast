//! SPACEc's language side: `send`'s settings, errors and warnings, `state`,
//! what happens to a send when its group goes, waiting lines, and what `mute`
//! and `unmute` take. The sound is tested in `engine/fx/send_tests.rs`.

use super::vis_tests::Pics;
use crate::audio_processing::commands::testing::*;
use crate::audio_processing::commands::*;

/// `kick`, `snare` and `hat`, the last in the group `drums`, and two groups
/// with no members, `dub` and `room`.
fn session() -> CmdProcessor {
    let mut cp = lang_processor();
    for line in [
        "voice kick from \"kick\"",
        "voice snare from \"snare\"",
        "voice hat from \"hat\"",
        "group drums { hat }",
        "group dub { }",
        "group room { }",
    ] {
        lok(&mut cp, line);
    }
    cp
}

fn with_send(settings: &str) -> CmdProcessor {
    let mut cp = session();
    lok(&mut cp, &format!("kick {{ send s {settings} }}"));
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

// the first error of a line that must fail, and that changes nothing
fn refused(cp: &mut CmdProcessor, line: &str) -> super::LangErr {
    let before = cp.state(None).unwrap();
    let err = lerr(cp, line).swap_remove(0);
    assert_eq!(
        cp.state(None).unwrap(),
        before,
        "'{line}' changed something"
    );
    err
}

fn code(cp: &mut CmdProcessor, line: &str) -> &'static str {
    refused(cp, line).code.as_str()
}

// everything an error tells: its message and its suggestion
fn told(e: &super::LangErr) -> String {
    format!("{} {}", e.message, e.suggestion.as_deref().unwrap_or(""))
}

fn state(cp: &CmdProcessor) -> String {
    cp.state(None).unwrap()
}

// the line of `state` that holds `word`, or nothing
fn line_with(text: &str, word: &str) -> String {
    text.lines()
        .find(|l| l.contains(word))
        .unwrap_or("")
        .trim()
        .to_string()
}

// loading what `state` prints gives the same `state`
fn round_trips(cp: &CmdProcessor) {
    let text = state(cp);
    let mut fresh = lang_processor();
    lok(&mut fresh, &text);
    assert_eq!(state(&fresh), text);
}

// ---- settings ----

#[test]
fn send_takes_every_setting_at_its_limits() {
    let mut cp = with_send("to=dub");
    for line in [
        "kick.s to=room",
        "kick.s to=none",
        "kick.s to=drums",
        "kick.s pre=yes",
        "kick.s pre=no",
        "kick.s level=0",
        "kick.s level=8",
        "kick.s level=-9db",
        "kick.s level=18db",
        // the short forms
        "kick.s t=dub",
        "kick.s p=yes",
        "kick.s l=0.25",
        "kick.s to=room pre=no level=1",
    ] {
        assert_eq!(said(&mut cp, line), "", "{line}");
    }
}

#[test]
fn send_is_made_in_a_block_with_a_target_or_none() {
    for settings in [
        "to=dub",
        "to=none",
        "t=dub",
        "to=drums",
        "to=dub pre=yes level=0",
    ] {
        let mut cp = session();
        let line = format!("kick {{ send s {settings} }}");
        assert_eq!(said(&mut cp, &line), "", "{line}");
        assert!(state(&cp).contains("send s to="), "{line}");
    }
    // by its path, and on a grouped voice, as an effect
    let mut cp = session();
    assert_eq!(said(&mut cp, "send kick.s to=dub"), "");
    assert_eq!(said(&mut cp, "hat { send s to=dub }"), "");
    assert_eq!(said(&mut cp, "drums.hat.s to=room"), "");
}

#[test]
fn send_without_a_target_is_e405() {
    let mut cp = session();
    for line in [
        "kick { send s }",
        "kick { send s level=0 }",
        "kick { send s pre=yes level=1 }",
        "send kick.s",
    ] {
        let e = refused(&mut cp, line);
        assert_eq!(e.code.as_str(), "E405", "{line}");
        assert!(told(&e).contains("to"), "{line}: {}", told(&e));
    }
}

#[test]
fn send_out_of_range() {
    let mut cp = with_send("to=dub");
    for line in [
        "kick.s level=8.1",
        "kick.s level=-0.1",
        "kick.s level=19db",
        "kick.s level=9 over 1b",
        "kick.s level=(roll(0, 9) every note)",
        "kick.s level=(pick(0.5, 20) every note)",
        "kick { send x to=dub level=9 }",
    ] {
        assert_eq!(code(&mut cp, line), "E403", "{line}");
    }
}

#[test]
fn send_wrong_values() {
    let mut cp = with_send("to=dub");
    for line in [
        "kick.s level=2b",
        "kick.s level=2s",
        "kick.s level=high",
        "kick.s pre=maybe",
    ] {
        assert_eq!(code(&mut cp, line), "E402", "{line}");
    }
}

// `to` and `pre` are no numbers: they answer what a comp's `sidechain` and
// `tap`, and a delay's `pingpong`, do
#[test]
fn send_to_and_pre_do_not_glide_or_draw() {
    let mut cp = with_send("to=dub");
    lok(&mut cp, "kick { comp c; delay d }");
    for (like, line) in [
        ("kick.c sidechain=3", "kick.s to=3"),
        ("kick.c sidechain=snare over 2b", "kick.s to=room over 2b"),
        (
            "kick.c sidechain=(pick(snare, hat) every note)",
            "kick.s to=(pick(room, dub) every note)",
        ),
        (
            "kick.c sidechain=(roll(snare, hat) every note)",
            "kick.s to=(roll(room, dub) every note)",
        ),
        ("kick.d pingpong=yes over 1b", "kick.s pre=yes over 1b"),
        (
            "kick.d pingpong=(pick(yes, no) every note)",
            "kick.s pre=(pick(yes, no) every note)",
        ),
    ] {
        let want = code(&mut cp, like);
        assert_eq!(code(&mut cp, line), want, "{line}");
    }
}

#[test]
fn send_has_no_other_settings() {
    let mut cp = with_send("to=dub");
    for setting in ["mix=0.5", "gain=0.5", "type=lp", "sidechain=snare", "fb=0"] {
        for line in [
            format!("kick.s {setting}"),
            format!("kick {{ send x to=dub {setting} }}"),
        ] {
            assert_eq!(code(&mut cp, &line), "E401", "{line}");
        }
    }
}

#[test]
fn send_level_glides_and_takes_random_values() {
    let mut cp = with_send("to=dub");
    for value in [
        "1 over 2b",
        "0 over 1b exp",
        "-6db over 1b",
        "(roll(0, 1) every note)",
        "(roll(0, 1, 0.25) every note)",
        "(pick(0, 1) every note)",
        "(roll(0, 1) every 1b)",
        "(pick(0, 1) every 1b over 0.5b)",
        "(roll(0.2, 0.4) every note) over 1b",
        "1",
    ] {
        let line = format!("kick.s level={value}");
        assert_eq!(said(&mut cp, &line), "", "{line}");
    }
}

#[test]
fn send_lfo_and_env_targets() {
    let mut cp = with_send("to=dub");
    for line in [
        "kick { lfo l to=s.level depth=0.2 freq=1b }",
        "kick { env e to=s.level depth=1 decay=1b sustain=0 }",
    ] {
        assert_eq!(said(&mut cp, line), "", "{line}");
    }
    round_trips(&cp);
    for target in ["to", "pre", "gain", "mix"] {
        for line in [
            format!("kick {{ lfo x to=s.{target} depth=0.1 freq=1b }}"),
            format!("kick {{ env y to=s.{target} depth=0.1 }}"),
        ] {
            assert_eq!(code(&mut cp, &line), "E401", "{line}");
        }
    }
}

#[test]
fn send_same_value_again_is_w101() {
    let mut cp = with_send("to=dub level=0.25");
    for line in [
        "kick.s level=0.25",
        "kick.s to=dub",
        "kick.s pre=no",
        "kick.s to=dub pre=no level=0.25",
    ] {
        assert!(said(&mut cp, line).contains("W101"), "{line}");
    }
    assert_eq!(said(&mut cp, "kick.s level=0.5"), "");
}

// ---- where it may go ----

#[test]
fn send_goes_to_groups_only() {
    let mut cp = with_send("to=dub");
    for line in [
        "clock other 100b",
        "buffer take from=kick length=1b on main",
        "tuning t19 edo=19",
        "seq top 1 2 | trig snare",
        "packet pk { seq a 4; seq b 3 } | trig snare",
        "kick { seq beat 1 2; lfo w to=pan depth=0.1 freq=1b; env e; filter f }",
        "voice organ { wave a freq=220 }",
    ] {
        lok(&mut cp, line);
    }
    for target in [
        // voices, itself too
        "snare",
        "kick",
        "drums.hat",
        "hat",
        "main",
        "other",
        "take",
        "t19",
        "top",
        "pk",
        "kick.beat",
        "kick.w",
        "kick.e",
        "kick.f",
        "organ.a",
    ] {
        for line in [
            format!("kick.s to={target}"),
            format!("kick {{ send x to={target} }}"),
        ] {
            assert_eq!(code(&mut cp, &line), "E402", "{line}");
        }
    }
}

#[test]
fn send_to_an_unknown_name_is_e301() {
    let mut cp = with_send("to=dub");
    for line in [
        "kick.s to=nothere",
        "kick { send x to=nothere }",
        "kick.x to=dub",
    ] {
        assert_eq!(code(&mut cp, line), "E301", "{line}");
    }
}

#[test]
fn a_send_may_go_to_the_group_its_voice_is_in() {
    for line in [
        "hat.s to=drums",
        "drums.hat.s to=drums",
        "hat { send x to=drums }",
        "send hat.x to=drums",
    ] {
        let mut cp = session();
        lok(&mut cp, "hat { send s to=dub }");
        assert_eq!(said(&mut cp, line), "", "{line}");
        assert!(state(&cp).contains("to=drums"), "{line}: {}", state(&cp));
        round_trips(&cp);
    }
}

#[test]
fn groups_cannot_send_yet() {
    let mut cp = session();
    for line in [
        "drums { send s to=dub }",
        "dub { send s to=room }",
        "drums { send s to=none }",
        "group fresh { send s to=dub }",
        "send drums.s to=dub",
    ] {
        let e = refused(&mut cp, line);
        assert_eq!(e.code.as_str(), "E402", "{line}");
        let text = told(&e).to_lowercase();
        assert!(
            text.contains("group") && text.contains("send") && text.contains("yet"),
            "{line}: {text}"
        );
    }
}

#[test]
fn a_voice_has_four_sends_at_most() {
    let mut cp = session();
    // several may go to the same group
    for name in ["a", "b", "c"] {
        lok(&mut cp, &format!("kick {{ send {name} to=dub }}"));
    }
    lok(&mut cp, "kick { send d to=none }");
    assert_eq!(code(&mut cp, "kick { send e to=room }"), "E601");
    assert_eq!(code(&mut cp, "send kick.e to=room"), "E601");
    // it is per voice, and only sends count
    assert_eq!(said(&mut cp, "snare { send e to=room }"), "");
    assert_eq!(said(&mut cp, "kick { filter f; delay g }"), "");
    round_trips(&cp);
    // one gone makes room for one
    lok(&mut cp, "remove kick.b");
    assert_eq!(said(&mut cp, "kick { send e to=room }"), "");
    assert_eq!(code(&mut cp, "kick { send b to=room }"), "E601");
    // five at once: none of them is made
    assert_eq!(
        code(
            &mut session(),
            "kick { send a to=dub; send b to=dub; send c to=dub; send d to=dub; send e to=dub }"
        ),
        "E601"
    );
}

// ---- edited, stopped, removed ----

#[test]
fn a_send_is_stopped_and_removed_like_an_effect() {
    let mut cp = with_send("to=dub level=1");
    for (line, word) in [
        ("stop kick.s", "stop kick.s"),
        ("start kick.s", ""),
        ("pause kick.s", "pause kick.s"),
        ("resume kick.s", ""),
    ] {
        assert_eq!(said(&mut cp, line), "", "{line}");
        let text = state(&cp);
        assert!(text.contains(word), "{line}: {text}");
        assert_eq!(
            word.is_empty(),
            !text.contains("stop kick.s") && !text.contains("pause kick.s"),
            "{line}: {text}"
        );
        round_trips(&cp);
    }
    lok(&mut cp, "remove kick.s");
    assert!(!state(&cp).contains("send"), "{}", state(&cp));
    // a new one of the same name starts from the defaults
    lok(&mut cp, "kick { send s to=dub }");
    assert!(!state(&cp).contains("level="), "{}", state(&cp));
}

#[test]
fn removing_a_send_takes_its_lfo_along() {
    let mut cp = with_send("to=dub");
    lok(&mut cp, "kick { lfo w to=s.level depth=0.2 freq=1b }");
    assert!(said(&mut cp, "remove kick.s").contains("W102"));
    assert!(!state(&cp).contains("lfo"), "{}", state(&cp));
}

#[test]
fn cut_does_not_take_a_send() {
    assert_eq!(code(&mut with_send("to=dub"), "cut kick.s"), "E402");
}

// ---- the group goes ----

#[test]
fn a_send_whose_group_goes_stays_and_says_w110() {
    for how in ["remove dub", "ungroup dub"] {
        let mut cp = with_send("to=dub level=0.25 pre=yes");
        lok(&mut cp, "snare { send q to=room }");
        let text = said(&mut cp, how);
        assert_eq!(text.matches("W110").count(), 1, "{how}: {text}");
        assert!(
            text.contains("kick.s") && text.contains("dub"),
            "{how}: {text}"
        );
        // whole, but for where it goes; the other one isn't touched
        let kick = line_with(&state(&cp), "send s");
        for word in ["to=none", "level=0.25", "pre=yes"] {
            assert!(kick.contains(word), "{how}: {kick}");
        }
        assert!(line_with(&state(&cp), "send q").contains("to=room"));
        round_trips(&cp);
        // a new group of that name isn't the old one
        lok(&mut cp, "group dub { }");
        assert!(line_with(&state(&cp), "send s").contains("to=none"));
        assert_eq!(said(&mut cp, "kick.s to=dub"), "", "{how}");
    }
}

#[test]
fn w110_names_every_send_that_lost_its_group() {
    let mut cp = with_send("to=dub");
    lok(&mut cp, "kick { send s2 to=dub }");
    lok(&mut cp, "snare { send q to=dub }");
    let text = said(&mut cp, "remove dub");
    assert_eq!(text.matches("W110").count(), 3, "{text}");
    for name in ["kick.s", "kick.s2", "snare.q"] {
        assert!(text.contains(name), "{name}: {text}");
    }
}

#[test]
fn a_send_that_goes_with_its_group_says_nothing() {
    for how in ["remove dub kick", "remove kick dub", "remove all"] {
        let mut cp = with_send("to=dub");
        let text = said(&mut cp, how);
        assert!(!text.contains("W110"), "{how}: {text}");
    }
}

#[test]
fn a_send_to_a_group_that_took_a_member_goes_too() {
    // `ungroup dub.snare` leaves the group: nothing is said
    let mut cp = with_send("to=dub");
    lok(&mut cp, "group dub { snare }");
    assert_eq!(said(&mut cp, "ungroup dub.snare"), "");
    assert!(line_with(&state(&cp), "send s").contains("to=dub"));
    lok(&mut cp, "group dub { snare }");
    assert!(said(&mut cp, "remove dub").contains("W110"));
    assert!(!state(&cp).contains("voice snare"));
}

// ---- state ----

#[test]
fn send_state_prints_only_what_differs_and_to_always() {
    for (settings, want) in [
        ("to=dub", "send s to=dub"),
        ("to=dub pre=no level=-6db", "send s to=dub"),
        ("to=dub level=0", "send s to=dub level=0"),
        ("to=none", "send s to=none"),
        ("to=dub level=1", "send s to=dub level=1"),
    ] {
        let cp = with_send(settings);
        let text = state(&cp);
        let line = line_with(&text, "send s");
        assert!(line.contains(want), "{settings}: {text}");
        assert_eq!(line.contains("level="), want.contains("level="), "{line}");
        assert!(!line.contains("pre="), "{line}");
        round_trips(&cp);
    }
    let cp = with_send("to=dub pre=yes");
    assert!(line_with(&state(&cp), "send s").contains("pre=yes"));
    round_trips(&cp);
}

#[test]
fn send_state_comes_after_every_voice_and_group() {
    let mut cp = session();
    // the names sort the other way round
    lok(&mut cp, "group zoo { }");
    lok(&mut cp, "kick { send s to=zoo; filter f cutoff=800 }");
    lok(&mut cp, "hat { send s to=dub level=0 }");
    lok(&mut cp, "voice zed from \"bass\" { send s to=dub }");
    lok(&mut cp, "snare { send s to=none level=2 }");
    let text = state(&cp);
    let last_made = text
        .match_indices("voice ")
        .chain(text.match_indices("group "))
        .map(|(i, _)| i)
        .max()
        .unwrap();
    let first_send = text.find("send ").expect("a send");
    assert!(last_made < first_send, "{text}");
    assert_eq!(text.matches("send s").count(), 4, "{text}");
    round_trips(&cp);
}

#[test]
fn send_state_round_trips_with_everything_on_it() {
    let mut cp = session();
    for line in [
        "kick { filter a; send s to=dub level=-9db; delay b time=90ms }",
        "kick { send s2 to=room pre=yes level=(roll(0.2, 0.8) every note); reverb r }",
        "kick { lfo w to=s.level depth=0.2 freq=1b; env e to=s.level depth=1 decay=1b sustain=0 }",
        "kick { comp c sidechain=dub }",
        "dub { delay d time=0.75b fb=0.6 mix=1; reverb r decay=3s mix=0.4 }",
        "hat { send s to=room level=(pick(0, 1) every 1b) }",
        "stop kick.s2",
        "pause hat.s",
        "mute snare drums",
    ] {
        lok(&mut cp, line);
    }
    let text = state(&cp);
    assert!(text.contains("level=(roll("), "{text}");
    round_trips(&cp);
}

#[test]
fn state_of_one_voice_or_send() {
    let cp = with_send("to=dub level=0");
    for path in ["kick", "kick.s"] {
        let text = cp.state(Some(path)).unwrap();
        assert!(text.contains("to=dub"), "{path}: {text}");
        assert!(text.contains("level=0"), "{path}: {text}");
    }
}

// ---- waiting lines ----

#[test]
fn a_target_that_a_waiting_line_makes_is_e411_now() {
    let mut cp = with_send("to=dub");
    lok(&mut cp, "wait 4 by main then group late { }");
    for line in ["kick.s to=late", "kick { send x to=late }"] {
        assert_eq!(code(&mut cp, line), "E411", "{line}");
    }
    // a line that waits too may
    said(&mut cp, "wait 5 by main then kick.s to=late");
    said(&mut cp, "wait 5 by main then kick { send x to=late }");
}

#[test]
fn a_waiting_send_is_not_in_state() {
    let mut cp = session();
    let before = state(&cp);
    said(&mut cp, "wait 4 by main then kick { send s to=dub }");
    assert_eq!(state(&cp), before);
    let mut cp = with_send("to=dub");
    let before = state(&cp);
    for line in [
        "kick.s to=room at 4",
        "kick.s level=0 at 4",
        "kick.s pre=yes at 4",
        "kick.s level=0 over 1b then kick.s to=none",
    ] {
        said(&mut cp, line);
    }
    let text = state(&cp);
    // the glide of the last line runs now; its `to=none` doesn't
    assert_eq!(
        line_with(&text, "send s").replace(" level=0", ""),
        line_with(&before, "send s")
    );
}

#[test]
fn a_waiting_line_that_names_the_group_goes_with_it() {
    for how in ["remove room", "ungroup room"] {
        let mut cp = with_send("to=dub");
        said(&mut cp, "wait 4 by main then kick.s to=room");
        let text = said(&mut cp, how);
        assert!(text.contains("W103"), "{how}: {text}");
        // the send never went there: no W110 on top
        assert!(!text.contains("W110"), "{how}: {text}");
        assert!(line_with(&state(&cp), "send s").contains("to=dub"));
    }
    // one that would have made a send
    let mut cp = session();
    said(&mut cp, "wait 4 by main then kick { send s to=room }");
    assert!(said(&mut cp, "remove room").contains("W103"));
    assert_eq!(said(&mut cp, "kick { send s to=dub }"), "");
}

#[test]
fn a_waiting_line_goes_with_its_send_or_voice() {
    for how in ["remove kick.s", "remove kick"] {
        let mut cp = with_send("to=dub");
        said(&mut cp, "kick.s level=1 at 4");
        assert!(said(&mut cp, how).contains("W103"), "{how}");
    }
}

// ---- words ----

#[test]
fn send_mute_and_unmute_are_reserved_words() {
    let mut cp = session();
    for word in ["send", "mute", "unmute"] {
        for line in [
            format!("voice {word} from \"kick\""),
            format!("clock {word} 100b"),
            format!("group {word} {{ kick }}"),
            format!("kick {{ seq {word} 1 2 }}"),
            format!("kick {{ filter {word} }}"),
        ] {
            assert_eq!(code(&mut cp, &line), "E303", "{line}");
        }
    }
}

// guard: passes before and after; a setting's word is no reserved word
#[test]
fn send_settings_are_still_names() {
    let mut cp = session();
    for word in ["to", "pre", "level"] {
        lok(&mut cp, &format!("voice {word} from \"kick\""));
        lok(&mut cp, &format!("{word} {{ filter {word} }}"));
        lok(&mut cp, &format!("{word} gain=0.5"));
    }
}

#[test]
fn send_can_go_to_a_group_named_like_a_setting() {
    let mut cp = session();
    lok(&mut cp, "group level { }");
    lok(&mut cp, "kick { send to to=level level=0 }");
    assert!(state(&cp).contains("send to to=level level=0"));
    round_trips(&cp);
}

#[test]
fn help_and_the_card_know_send_and_mute() {
    let mut cp = session();
    let text = said(&mut cp, "help send");
    for word in ["to", "pre", "level"] {
        assert!(text.contains(word), "{word}: {text}");
    }
    for word in ["mute", "unmute"] {
        assert!(said(&mut cp, &format!("help {word}")).contains(word));
    }
    let list = said(&mut cp, "help");
    let card = super::card();
    for word in ["send", "mute", "unmute"] {
        assert!(list.contains(word), "help: {word}");
        assert!(card.contains(word), "card: {word}");
    }
    assert!(card.len() < 8000, "{} bytes", card.len());
}

#[test]
fn completion_knows_send_and_mute() {
    let cp = with_send("to=dub");
    let offers = |line: &str, words: &[&str]| {
        let got = cp.completions(line, line.len());
        for word in words {
            assert!(got.contains(&word.to_string()), "'{line}': {word}: {got:?}");
        }
    };
    offers("mu", &["mute"]);
    offers("unm", &["unmute"]);
    offers("kick { sen", &["send"]);
    offers("mute ", &["all", "kick", "drums", "dub"]);
    offers("unmute dr", &["drums"]);
    offers("kick.", &["s"]);
    offers("kick.s ", &["to=", "pre=", "level="]);
    offers("kick.s pre=", &["yes", "no"]);
    offers("help ", &["send", "mute", "unmute"]);
}

// ---- mute ----

// the names `state` says are muted
fn muted(cp: &CmdProcessor) -> Vec<String> {
    let mut names: Vec<String> = state(cp)
        .lines()
        .filter_map(|l| l.strip_prefix("mute "))
        .flat_map(str::split_whitespace)
        // a member may be named by its path
        .map(|n| n.rsplit('.').next().unwrap().to_string())
        .collect();
    names.sort();
    names
}

#[test]
fn mute_takes_voices_groups_and_all() {
    for (lines, want) in [
        (vec!["mute kick"], vec!["kick"]),
        (vec!["mute drums"], vec!["drums"]),
        (vec!["mute dub"], vec!["dub"]),
        (vec!["mute drums.hat"], vec!["hat"]),
        (vec!["mute hat"], vec!["hat"]),
        (vec!["mute kick drums hat"], vec!["drums", "hat", "kick"]),
        // every group, and every voice that is in none
        (
            vec!["mute all"],
            vec!["drums", "dub", "kick", "room", "snare"],
        ),
        (vec!["mute kick snare", "unmute kick"], vec!["snare"]),
        (vec!["mute hat drums", "unmute drums"], vec!["hat"]),
        // members too
        (vec!["mute hat drums kick", "unmute all"], vec![]),
        (vec!["mute hat", "unmute all"], vec![]),
        (vec!["mute kick and mute snare"], vec!["kick", "snare"]),
    ] {
        let mut cp = session();
        for line in &lines {
            assert_eq!(said(&mut cp, line), "", "{lines:?}");
        }
        assert_eq!(muted(&cp), want, "{lines:?}: {}", state(&cp));
        round_trips(&cp);
    }
}

#[test]
fn mute_alone_is_refused_as_stop_is() {
    let mut cp = session();
    assert_eq!(code(&mut cp, "stop"), "E201");
    assert_eq!(code(&mut cp, "mute"), "E201");
    assert_eq!(code(&mut cp, "unmute"), "E201");
    assert_eq!(
        code(&mut cp, "mute kick all"),
        code(&mut cp, "stop kick all")
    );
}

#[test]
fn mute_takes_nothing_else() {
    let mut cp = with_send("to=dub");
    for line in [
        "clock other 100b",
        "buffer take from=kick length=1b on main",
        "tuning t19 edo=19",
        "seq top 1 2 | trig snare",
        "packet pk { seq a 4; seq b 3 } | trig snare",
        "kick { seq beat 1 2; lfo w to=pan depth=0.1 freq=1b; env e; filter f }",
        "drums { filter g; seq roll 1 2 }",
        "voice organ { wave a freq=220 }",
    ] {
        lok(&mut cp, line);
    }
    let pics = Pics::empty("mute");
    pics.add("logo.png");
    lok(&mut cp, "voice last from \"kick\"");
    said(&mut cp, &pics.line());
    said(&mut cp, "vis sky from \"logo\"");
    for word in ["mute", "unmute"] {
        for (target, pause) in [
            ("main", false),
            ("other", false),
            ("take", false),
            ("t19", false),
            ("sky", false),
            ("\"kick\"", false),
            ("organ.a", false),
            ("kick main", false),
            // the message says what to use instead
            ("kick.f", true),
            ("kick.s", true),
            ("drums.g", true),
            ("kick.beat", true),
            ("drums.roll", true),
            ("top", true),
        ] {
            let line = format!("{word} {target}");
            let e = refused(&mut cp, &line);
            assert_eq!(e.code.as_str(), "E402", "{line}: {}", e.message);
            if pause {
                assert!(told(&e).contains("pause"), "{line}: {}", told(&e));
            }
        }
        for target in ["pk", "kick.w", "kick.e"] {
            let line = format!("{word} {target}");
            assert_eq!(code(&mut cp, &line), "E402", "{line}");
        }
        let line = format!("{word} nothere");
        assert_eq!(code(&mut cp, &line), "E301", "{line}");
    }
}

#[test]
fn mute_again_is_w101() {
    let mut cp = session();
    for name in ["kick", "drums", "hat"] {
        let mute = format!("mute {name}");
        let unmute = format!("unmute {name}");
        assert!(said(&mut cp, &unmute).contains("W101"), "{unmute}");
        assert_eq!(said(&mut cp, &mute), "");
        let before = state(&cp);
        assert!(said(&mut cp, &mute).contains("W101"), "{mute}");
        assert_eq!(state(&cp), before);
        assert_eq!(said(&mut cp, &unmute), "");
        assert!(said(&mut cp, &unmute).contains("W101"), "{unmute}");
    }
    // one of two: the other is muted all the same
    said(&mut cp, "mute kick");
    said(&mut cp, "mute kick snare");
    assert_eq!(muted(&cp), ["kick", "snare"]);
}

#[test]
fn mute_all_is_w101_only_if_nothing_changed() {
    let mut cp = session();
    assert!(said(&mut cp, "unmute all").contains("W101"));
    lok(&mut cp, "mute kick");
    assert_eq!(said(&mut cp, "mute all"), "", "the others changed");
    let before = state(&cp);
    // `hat` isn't muted, but it is in a group: `mute all` leaves it
    assert!(said(&mut cp, "mute all").contains("W101"));
    assert_eq!(state(&cp), before);
    lok(&mut cp, "unmute dub");
    assert_eq!(said(&mut cp, "mute all"), "", "one changed");
    lok(&mut cp, "unmute kick");
    assert_eq!(said(&mut cp, "unmute all"), "", "the others changed");
    assert!(said(&mut cp, "unmute all").contains("W101"));
    // a member alone is enough for `unmute all`
    lok(&mut cp, "mute hat");
    assert_eq!(said(&mut cp, "unmute all"), "", "a member");
    assert!(muted(&cp).is_empty(), "{}", state(&cp));
}

#[test]
fn mute_stays_through_everything_but_unmute_and_removal() {
    for line in [
        "start kick",
        "stop kick",
        "pause kick",
        "resume kick",
        "cut kick",
        "stop all",
        "start all",
        "kick gain=0.5",
        "kick from \"snare\"",
        "group drums { kick }",
    ] {
        let mut cp = session();
        lok(&mut cp, "mute kick");
        said(&mut cp, line);
        assert_eq!(muted(&cp), ["kick"], "{line}");
        round_trips(&cp);
    }
    // it belongs to the object: a member keeps its own, its group's goes
    let mut cp = session();
    lok(&mut cp, "mute hat drums");
    lok(&mut cp, "ungroup drums.hat");
    assert_eq!(muted(&cp), ["drums", "hat"]);
    lok(&mut cp, "ungroup drums");
    assert_eq!(muted(&cp), ["hat"]);
    // a new object under the name isn't muted
    lok(&mut cp, "remove hat");
    lok(&mut cp, "voice hat from \"hat\"");
    assert!(muted(&cp).is_empty(), "{}", state(&cp));
    lok(&mut cp, "group drums { hat }");
    assert!(muted(&cp).is_empty(), "{}", state(&cp));
}

#[test]
fn state_of_a_muted_thing_says_so() {
    let mut cp = session();
    lok(&mut cp, "mute kick drums");
    for path in ["kick", "drums"] {
        let text = cp.state(Some(path)).unwrap();
        assert!(text.contains(&format!("mute {path}")), "{text}");
    }
    assert!(!cp.state(Some("snare")).unwrap().contains("mute"));
}

#[test]
fn mute_can_wait() {
    for line in [
        "mute kick at 4",
        "mute kick after 2 by main",
        "wait 4 by main then mute all",
        "kick gain=0 over 1b then mute kick then kick gain=1",
        "unmute snare and start snare at 4",
        "wait 1 by main then unmute all",
    ] {
        let mut cp = session();
        lok(&mut cp, "mute snare");
        said(&mut cp, line);
        // it hasn't run: nothing changed yet
        assert_eq!(muted(&cp), ["snare"], "{line}");
    }
}

#[test]
fn a_waiting_mute_goes_with_its_object() {
    for (line, how) in [
        ("mute kick at 4", "remove kick"),
        ("mute drums at 4", "remove drums"),
        ("mute drums at 4", "ungroup drums"),
        ("wait 4 by main then unmute kick", "remove kick"),
    ] {
        let mut cp = session();
        if line.contains("unmute") {
            lok(&mut cp, "mute kick");
        }
        said(&mut cp, line);
        let text = said(&mut cp, how);
        assert!(text.contains("W103"), "{line}, {how}: {text}");
    }
}

#[test]
fn a_mute_typed_now_goes_by_what_is_muted_now() {
    let mut cp = session();
    said(&mut cp, "mute kick at 4");
    assert_eq!(said(&mut cp, "mute kick"), "", "the waiting one hasn't run");
    assert_eq!(muted(&cp), ["kick"]);
}

#[test]
fn a_waiting_line_makes_and_mutes() {
    let mut cp = session();
    said(
        &mut cp,
        "wait 4 by main then voice late from \"kick\" and mute late",
    );
    assert_eq!(code(&mut cp, "mute late"), "E411");
}
