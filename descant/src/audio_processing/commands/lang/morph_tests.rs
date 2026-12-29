//! VISb's tests: the `morph` statement, `remove sky.morph`, waiting lines and
//! `state`, with the session of `vis_tests`. What a morph then shows is tested
//! in `runtime/visuals/tests.rs`.

use super::Code;
use super::vis_tests::{BLOCK, NAMES, Pics, Rig, replayed, sent};
use descant_vis::preset::PRESETS;
use descant_vis::show::Dur;

// ---- helpers ----

/// The morph of `name` in words, or `none`.
fn morph(r: &Rig, name: &str) -> String {
    let Some(m) = &r.vis(name).morph else {
        return "none".to_string();
    };
    let d = m.look.disorder;
    format!(
        "{} over {} {} {} {} {} {} {}",
        m.every,
        m.over,
        m.look.curve.name(),
        m.look.pattern.name(),
        d.scatter,
        d.stutter,
        d.glitch,
        d.scramble
    )
}

/// `every` and `over` of `name` in beats.
fn beats(r: &Rig, name: &str) -> (f64, f64) {
    let v = r.vis(name);
    let period = f64::from(v.period);
    let m = v.morph.as_ref().expect("a morph");
    (m.every.beats(period), m.over.beats(period))
}

/// Everything about the vis objects, their morphs too.
fn all(r: &Rig) -> Vec<String> {
    let mut out = r.dump();
    for name in NAMES {
        if r.has(name) {
            out.push(format!("{name} morph {}", morph(r, name)));
        }
    }
    out
}

/// The code of a line that must fail and change nothing, morphs too.
fn code(r: &mut Rig, line: &str) -> Code {
    let before = all(r);
    let code = r.code(line);
    assert_eq!(all(r), before, "{line}");
    code
}

const DEFAULT: &str = "1 over 1b ease fade 0 0 0 0";

// ---- the statement ----

#[test]
fn morph_alone_gives_the_defaults() {
    let pics = Pics::new("morph-default");
    let mut r = Rig::new(&pics, &[]);
    assert_eq!(morph(&r, "sky"), "none");
    let before = r.dump();
    r.say("morph sky");
    assert_eq!(morph(&r, "sky"), DEFAULT);
    // nothing else of it changed, nor of another
    assert_eq!(r.dump(), before);
    assert_eq!(morph(&r, "moon"), "none");
    assert!(!r.said("W1"), "{:?}", r.log);
    // a collection of one image is a collection
    r.say("vis sun from \"old photos\"");
    r.say("morph sun every=2b");
    assert_eq!(morph(&r, "sun"), "2b over 1b ease fade 0 0 0 0");
}

#[test]
fn morph_takes_lengths_and_settings() {
    let pics = Pics::new("morph-reads");
    for (line, want) in [
        ("every=2b over=1b", "2b over 1b ease fade 0 0 0 0"),
        ("every=2 over=0.5", "2 over 0.5 ease fade 0 0 0 0"),
        ("every=0.5 over=2b", "0.5 over 2b ease fade 0 0 0 0"),
        ("every=3b", "3b over 1b ease fade 0 0 0 0"),
        ("every=2b over=0b", "2b over 0b ease fade 0 0 0 0"),
        // as long as `every`, in either unit
        ("every=2b over=2b", "2b over 2b ease fade 0 0 0 0"),
        ("every=4b over=1", "4b over 1 ease fade 0 0 0 0"),
        ("every=1 over=4b", "1 over 4b ease fade 0 0 0 0"),
        ("curve=log", "1 over 1b log fade 0 0 0 0"),
        ("curve=linear", "1 over 1b linear fade 0 0 0 0"),
        ("curve=exp", "1 over 1b exp fade 0 0 0 0"),
        ("pattern=wipe", "1 over 1b ease wipe 0 0 0 0"),
        ("pattern=iris", "1 over 1b ease iris 0 0 0 0"),
        ("pattern=blinds", "1 over 1b ease blinds 0 0 0 0"),
        ("pattern=dissolve", "1 over 1b ease dissolve 0 0 0 0"),
        ("pattern=pixelate", "1 over 1b ease pixelate 0 0 0 0"),
        (
            "scatter=0.1 stutter=0.2 glitch=0.3 scramble=1",
            "1 over 1b ease fade 0.1 0.2 0.3 1",
        ),
        (
            "every=2b over=1b glitch=0.3 pattern=wipe",
            "2b over 1b ease wipe 0 0 0.3 0",
        ),
    ] {
        let mut r = Rig::new(&pics, &[]);
        r.say(&format!("morph sky {line}"));
        assert_eq!(morph(&r, "sky"), want, "{line}");
        assert!(!r.said("W1"), "{line}: {:?}", r.log);
    }
}

// `clock` is a word of the language too
#[test]
fn morph_pattern_can_be_clock() {
    let pics = Pics::new("morph-clock");
    let mut r = Rig::new(&pics, &[]);
    r.say("morph sky pattern=clock");
    assert_eq!(morph(&r, "sky"), "1 over 1b ease clock 0 0 0 0");
    let text = r.state();
    let line = "morph sky every=1 over=1b pattern=clock";
    assert!(text.lines().any(|l| l == line), "{text}");
    assert_eq!(all(&replayed(&text)), all(&r));
}

#[test]
fn morph_settings_have_short_forms() {
    let pics = Pics::new("morph-short");
    let mut r = Rig::new(&pics, &[]);
    r.say("morph sky c=log t=iris s=0.1 u=0.2 g=0.3 r=0.4");
    assert_eq!(morph(&r, "sky"), "1 over 1b log iris 0.1 0.2 0.3 0.4");
    r.say("morph sky p=wipe g=0.5");
    assert_eq!(morph(&r, "sky"), "1 over 1b linear wipe 0 0 0.5 0");
}

#[test]
fn morph_errors_have_their_codes_and_change_nothing() {
    let pics = Pics::new("morph-errors");
    let mut r = Rig::new(
        &pics,
        &["group g on c { hat }", "start sky", "morph sky every=2b"],
    );
    for (line, want) in [
        ("morph nosuch", Code::UnknownName),
        ("morph kick", Code::WrongType),
        ("morph c", Code::WrongType),
        ("morph g", Code::WrongType),
        // an image by itself
        ("morph logo", Code::WrongType),
        ("morph logo every=2b over=1b", Code::WrongType),
        ("morph sky every=500ms", Code::WrongType),
        ("morph sky every=2s", Code::WrongType),
        ("morph sky every=3hz", Code::WrongType),
        ("morph sky every=100f", Code::WrongType),
        ("morph sky every=wipe", Code::WrongType),
        ("morph sky over=100ms", Code::WrongType),
        ("morph sky over=2hz", Code::WrongType),
        ("morph sky over=ease", Code::WrongType),
        ("morph sky every=3b over=100ms", Code::WrongType),
        ("morph sky every=3b over=1s", Code::WrongType),
        ("morph sky every=0", Code::OutOfRange),
        ("morph sky every=0b", Code::OutOfRange),
        ("morph sky every=0b over=0b", Code::OutOfRange),
        ("morph sky every=1b over=2b", Code::OutOfRange),
        ("morph sky every=1 over=5b", Code::OutOfRange),
        ("morph sky every=3b over=1", Code::OutOfRange),
        ("morph sky over=2b every=1b", Code::OutOfRange),
        // longer than the `every` it has, 2b
        ("morph sky over=2.5b", Code::OutOfRange),
        ("morph sky over=1", Code::OutOfRange),
        ("morph sky glitch=0.5 over=3b", Code::OutOfRange),
        ("morph sky over=3b preset=instant", Code::OutOfRange),
        // than the default one, of 4 beats
        ("morph moon over=4.5b", Code::OutOfRange),
        ("morph moon over=2", Code::OutOfRange),
        ("morph sky glitch=1.5", Code::OutOfRange),
        ("morph sky scatter=-0.1", Code::OutOfRange),
        ("morph sky stutter=2", Code::OutOfRange),
        ("morph sky scramble=1.01", Code::OutOfRange),
        ("morph sky nosuch=1", Code::UnknownSetting),
        // one bad thing, and none of the line counts
        (
            "morph sky every=3b over=1b pattern=wipe glitch=3",
            Code::OutOfRange,
        ),
        ("morph moon and morph logo", Code::WrongType),
    ] {
        assert_eq!(code(&mut r, line), want, "{line}");
    }
    // words outside the lists: as for `mode=`
    let word = code(&mut r, "sky mode=nosuch");
    for key in ["preset", "curve", "pattern"] {
        let line = format!("morph sky {key}=nosuch");
        assert_eq!(code(&mut r, &line), word, "{line}");
    }
    // settings of a vis are no settings of its morph, and it has no block
    for line in [
        "morph",
        "morph sky mode=ascii",
        "morph sky in 3",
        "morph sky on d",
        "morph sky from \"space\"",
        "morph sky { seq a 1 }",
        "morph \"space\"",
        "sky every=2b",
        "sky glitch=1",
    ] {
        code(&mut r, line);
    }
}

// The form of before, without `=`, wherever it could stand.
#[test]
fn morph_lengths_without_an_equals_sign_are_e201() {
    let pics = Pics::new("morph-old");
    for made in [
        &["start sky"][..],
        &["start sky", "morph sky every=3b over=2b"],
    ] {
        let mut r = Rig::new(&pics, made);
        for (line, hint) in [
            ("every 2b", "every=2b over=1b"),
            ("every 2b over 1b", "every=2b over=1b"),
            ("over 1b", "every=2b over=1b"),
            ("over 1b every 2b", "every=2b over=1b"),
            ("every 2b over=1b", "every=2b over=1b"),
            ("every 2b glitch=1", "every=2b over=1b"),
            ("glitch=1 every 2b", "every=2b over=1b"),
            ("glitch=1 every 2b over 1b", "every=2b over=1b"),
            // right after a setting: a glide, some day
            ("every=2b over 1b", "over="),
            ("glitch=1 over 4b", "over="),
            ("preset=wipe over 1b", "over="),
            ("every=2b over=1b over 1b", "over="),
            ("every=2b glitch=1 over 1b pattern=wipe", "over="),
        ] {
            let line = format!("morph sky {line}");
            assert_eq!(code(&mut r, &line), Code::Unexpected, "{line}");
            let errs = r.refused(&line);
            let said = errs[0].suggestion.clone().unwrap_or_default();
            assert!(said.contains(hint), "{line}: {errs:?}");
        }
    }
}

#[test]
fn morph_lengths_in_any_order_and_short() {
    let pics = Pics::new("morph-order");
    for line in [
        "every=2b over=0.5b glitch=0.3 pattern=wipe",
        "over=0.5b every=2b pattern=wipe glitch=0.3",
        "glitch=0.3 every=2b pattern=wipe over=0.5b",
        "pattern=wipe glitch=0.3 over=0.5b every=2b",
        "e=2b o=0.5b g=0.3 t=wipe",
        "o=0.5b g=0.3 t=wipe e=2b",
    ] {
        let mut r = Rig::new(&pics, &[]);
        r.say(&format!("morph sky {line}"));
        assert_eq!(
            morph(&r, "sky"),
            "2b over 0.5b ease wipe 0 0 0.3 0",
            "{line}"
        );
        assert!(!r.said("W1"), "{line}: {:?}", r.log);
    }
}

#[test]
fn morph_over_can_be_named_alone() {
    let pics = Pics::new("morph-over");
    // with the default `every`, 4 beats, and as long as it too
    for (line, over) in [
        ("over=3b", 3.0),
        ("over=1", 4.0),
        ("over=4b", 4.0),
        ("over=0", 0.0),
    ] {
        let mut r = Rig::new(&pics, &[]);
        r.say(&format!("morph sky {line}"));
        assert_eq!(beats(&r, "sky"), (4.0, over), "{line}");
    }
    let mut r = Rig::new(&pics, &["morph sky every=2b over=1b glitch=0.3"]);
    for (line, want) in [
        ("over=2b", "2b over 2b ease fade 0 0 0.3 0"),
        ("over=0.25", "2b over 0.25 ease fade 0 0 0.3 0"),
        ("over=0b", "2b over 0b ease fade 0 0 0.3 0"),
        // too long for what it has, not for what the line gives
        ("over=5b every=6b", "6b over 5b ease fade 0 0 0.3 0"),
    ] {
        r.say(&format!("morph sky {line}"));
        assert_eq!(morph(&r, "sky"), want, "{line}");
    }
    assert!(r.say("morph sky over=5b").contains("W101"));
}

#[test]
fn morph_a_setting_given_twice_is_as_for_others() {
    let pics = Pics::new("morph-twice");
    let mut r = Rig::new(&pics, &["morph sky"]);
    let other = r.refused("sky mode=half mode=ascii")[0].code;
    for line in [
        "every=2b every=3b",
        "over=1b over=2b",
        "every=2b e=3b",
        "o=1b glitch=1 over=2b",
        "glitch=1 glitch=0.5",
    ] {
        assert_eq!(code(&mut r, &format!("morph sky {line}")), other, "{line}");
    }
}

#[test]
fn morph_lengths_are_no_settings_of_a_vis_or_a_voice() {
    let pics = Pics::new("morph-only");
    let mut r = Rig::new(&pics, &["morph sky"]);
    for line in [
        "sky every=2b",
        "sky over=1b",
        "sky e=2b",
        "vis sun from \"space\" every=2b",
        "kick every=2b",
    ] {
        code(&mut r, line);
    }
}

#[test]
fn morph_leaves_the_every_and_over_of_rand_alone() {
    let pics = Pics::new("morph-rand");
    let mut r = Rig::new(&pics, &[]);
    r.say("kick pitch=(roll(1, 4) every 4b over 1b)");
    let text = r.state();
    assert!(text.contains("(roll(1, 4) every 4b over 1b)"), "{text}");
    assert_eq!(replayed(&text).state(), text);
    code(
        &mut r,
        "kick pitch=((roll(1, 4) every note) every=4b over=1b)",
    );
}

#[test]
fn morph_is_a_reserved_word() {
    let pics = Pics::new("morph-word");
    let mut r = Rig::new(&pics, &[]);
    for line in [
        "voice morph from \"kick\"",
        "vis morph from \"space\"",
        "clock morph 1000f",
        "group morph kick",
    ] {
        assert_eq!(code(&mut r, line), Code::ReservedWord, "{line}");
    }
}

#[test]
fn morph_of_a_vis_a_waiting_line_makes_is_e411() {
    let pics = Pics::new("morph-e411");
    let mut r = Rig::new(&pics, &[]);
    r.say("wait 2 by c then vis sun from \"space\"");
    r.say("wait 4 by c then morph sun glitch=0.5");
    assert_eq!(r.code("morph sun"), Code::NotCreatedYet);
    r.run(6000);
    assert_eq!(morph(&r, "sun"), "1 over 1b ease fade 0 0 0.5 0");
    r.nothing_waits();
}

// ---- edits ----

#[test]
fn morph_edits_change_only_what_they_name() {
    let pics = Pics::new("morph-edits");
    let mut r = Rig::new(
        &pics,
        &["morph sky every=2b over=1b pattern=wipe glitch=0.3"],
    );
    for (line, want) in [
        ("glitch=0.8", "2b over 1b ease wipe 0 0 0.8 0"),
        ("curve=log scatter=0.5", "2b over 1b log wipe 0.5 0 0.8 0"),
        ("every=4b", "4b over 1b log wipe 0.5 0 0.8 0"),
        ("every=4b over=3b", "4b over 3b log wipe 0.5 0 0.8 0"),
        ("glitch=0", "4b over 3b log wipe 0.5 0 0 0"),
        (
            "every=1 over=0.5 curve=ease",
            "1 over 0.5 ease wipe 0.5 0 0 0",
        ),
    ] {
        r.say(&format!("morph sky {line}"));
        assert_eq!(morph(&r, "sky"), want, "{line}");
    }
    assert!(!r.said("W1"), "{:?}", r.log);
}

#[test]
fn morph_that_changes_nothing_is_w101() {
    let pics = Pics::new("morph-w101");
    let first = "morph sky every=2b over=1b pattern=wipe glitch=0.3";
    for (made, line) in [
        ("morph sky", "morph sky"),
        ("morph sky", "morph sky every=1 over=1b"),
        ("morph sky", "morph sky glitch=0"),
        ("morph sky", "morph sky curve=ease pattern=fade"),
        (first, first),
        // alone it doesn't go back to the defaults
        (first, "morph sky"),
        (first, "morph sky every=2b"),
        (first, "morph sky glitch=0.3"),
        ("morph sky preset=glitch", "morph sky preset=glitch"),
        ("morph sky preset=instant", "morph sky preset=instant"),
    ] {
        let mut r = Rig::new(&pics, &[made]);
        let before = all(&r);
        assert!(r.say(line).contains("W101"), "{made}, {line}");
        assert_eq!(all(&r), before, "{made}, {line}");
    }
}

#[test]
fn morph_a_shorter_every_brings_over_down() {
    let pics = Pics::new("morph-shrink");
    let mut r = Rig::new(&pics, &["morph sky every=4b over=3b"]);
    r.say("morph sky every=3b");
    assert_eq!(beats(&r, "sky"), (3.0, 3.0));
    r.say("morph sky every=0.5b");
    assert_eq!(beats(&r, "sky"), (0.5, 0.5));
    // and it stays down
    r.say("morph sky every=2b");
    assert_eq!(beats(&r, "sky"), (2.0, 0.5));
    // the default `over` too
    r.say("morph moon every=0.25b");
    assert_eq!(beats(&r, "moon"), (0.25, 0.25));
    // in periods
    r.say("morph moon every=2 over=1.5");
    r.say("morph moon every=1");
    assert_eq!(beats(&r, "moon"), (4.0, 4.0));
}

#[test]
fn morph_a_shorter_in_brings_over_down() {
    let pics = Pics::new("morph-in");
    let mut r = Rig::new(&pics, &["morph sky every=1 over=3b"]);
    r.say("sky in 8");
    assert_eq!(beats(&r, "sky"), (8.0, 3.0));
    r.say("sky in 2");
    assert_eq!(beats(&r, "sky"), (2.0, 2.0));
    r.say("sky in 8");
    assert_eq!(beats(&r, "sky").0, 8.0);
    let text = r.state();
    assert_eq!(all(&replayed(&text))[1..], all(&r)[1..]);
    // beats don't follow the period
    let mut r = Rig::new(&pics, &["morph sky every=3b over=2b"]);
    r.say("sky in 1");
    assert_eq!(morph(&r, "sky"), "3b over 2b ease fade 0 0 0 0");
}

// ---- presets ----

#[test]
fn morph_presets_are_those_of_descant_vis() {
    let pics = Pics::new("morph-presets");
    assert_eq!(PRESETS.len(), 10);
    for p in &PRESETS {
        // (settings of before don't stay)
        let made = "morph sky every=2b over=1.5b pattern=iris stutter=0.9 curve=exp";
        let mut r = Rig::new(&pics, &[made]);
        r.say(&format!("morph sky preset={}", p.name));
        let m = r.vis("sky").morph.as_ref().unwrap();
        assert_eq!(m.look, p.morph, "{}", p.name);
        assert_eq!(m.every, Dur::Beats(2.0), "{}", p.name);
        let over = if p.instant { 0.0 } else { 1.5 };
        assert_eq!(beats(&r, "sky").1, over, "{}", p.name);
        // as the first thing, from the defaults
        let mut r = Rig::new(&pics, &[]);
        r.say(&format!("morph sky preset={}", p.name));
        assert_eq!(r.vis("sky").morph.as_ref().unwrap().look, p.morph);
        let over = if p.instant { 0.0 } else { 1.0 };
        assert_eq!(beats(&r, "sky"), (4.0, over), "{}", p.name);
    }
}

#[test]
fn morph_a_preset_makes_an_over_of_0_into_a_beat() {
    let pics = Pics::new("morph-back");
    let mut r = Rig::new(&pics, &["morph sky preset=instant"]);
    r.say("morph sky preset=wipe");
    assert_eq!(beats(&r, "sky"), (4.0, 1.0));
    // at most `every`
    let mut r = Rig::new(&pics, &["morph sky every=0.5b over=0b"]);
    r.say("morph sky preset=wipe");
    assert_eq!(beats(&r, "sky"), (0.5, 0.5));
}

#[test]
fn morph_what_a_line_names_wins_over_its_preset() {
    let pics = Pics::new("morph-wins");
    for (line, want) in [
        (
            "preset=glitch glitch=0.1",
            "1 over 1b ease fade 0.3 0 0.1 0",
        ),
        // whichever is written first
        (
            "glitch=0.1 preset=glitch",
            "1 over 1b ease fade 0.3 0 0.1 0",
        ),
        ("preset=wipe curve=log", "1 over 1b log wipe 0 0 0 0"),
        ("preset=instant over=1b", "1 over 1b linear fade 0 0 0 0"),
        ("over=1b preset=instant", "1 over 1b linear fade 0 0 0 0"),
        ("preset=instant every=2b", "2b over 0b linear fade 0 0 0 0"),
        ("every=2b p=wipe o=2b", "2b over 2b linear wipe 0 0 0 0"),
        (
            "every=2b over=0.5b preset=instant",
            "2b over 0.5b linear fade 0 0 0 0",
        ),
        (
            "every=2b over=0b preset=wipe",
            "2b over 0b linear wipe 0 0 0 0",
        ),
    ] {
        let mut r = Rig::new(&pics, &[]);
        r.say(&format!("morph sky {line}"));
        assert_eq!(morph(&r, "sky"), want, "{line}");
    }
}

// ---- its vis, and `remove sky.morph` ----

#[test]
fn morph_keeps_its_vis_off_a_single_image() {
    let pics = Pics::new("morph-single");
    let mut r = Rig::new(&pics, &["start sky", "morph sky every=2b"]);
    let before = all(&r);
    let errs = r.refused("sky from \"logo\"");
    assert_eq!(errs[0].code, Code::WrongType);
    let hint = errs[0].suggestion.clone().unwrap_or_default();
    assert!(hint.contains("remove sky.morph"), "{errs:?}");
    assert_eq!(all(&r), before);
    // another collection is fine, and the morph stays
    r.say("sky from \"paintings\" in 3");
    assert_eq!(morph(&r, "sky"), "2b over 1b ease fade 0 0 0 0");
    assert_eq!(r.file_names("sky"), ["y.png", "z.png"]);
    // without the morph it goes, also in one line; the other way round not
    r.say("remove sky.morph and sky from \"logo\"");
    assert_eq!(morph(&r, "sky"), "none");
    assert_eq!(r.file_names("sky"), ["logo.png"]);
    assert_eq!(code(&mut r, "morph sky"), Code::WrongType);
    r.say("sky from \"space\" and morph sky");
    assert_eq!(morph(&r, "sky"), DEFAULT);
}

#[test]
fn morph_is_removed_by_its_name() {
    let pics = Pics::new("morph-remove");
    let mut r = Rig::new(&pics, &[]);
    assert_eq!(code(&mut r, "remove sky.morph"), Code::UnknownName);
    r.say("start sky");
    let before = r.dump();
    r.say("morph sky every=2b glitch=0.5");
    r.say("remove sky.morph");
    assert_eq!(morph(&r, "sky"), "none");
    assert_eq!(r.dump(), before, "the vis stays, and plays");
    assert_eq!(code(&mut r, "remove sky.morph"), Code::UnknownName);
    // a new one knows nothing of the old one
    r.say("morph sky");
    assert_eq!(morph(&r, "sky"), DEFAULT);
    r.say("morph sky glitch=1");
    r.say("remove sky.morph and morph sky pattern=iris");
    assert_eq!(morph(&r, "sky"), "1 over 1b ease iris 0 0 0 0");
}

#[test]
fn morph_goes_with_its_vis() {
    let pics = Pics::new("morph-goes");
    for line in ["remove sky", "remove all"] {
        let mut r = Rig::new(&pics, &["morph sky glitch=1"]);
        r.say(line);
        assert!(
            !r.has("sky") && lines_of(&r.state(), "sky").is_empty(),
            "{line}"
        );
        assert_eq!(code(&mut r, "morph sky"), Code::UnknownName, "{line}");
        r.say("vis sky from \"space\"");
        assert_eq!(morph(&r, "sky"), "none", "{line}");
    }
}

#[test]
fn morph_has_no_other_use_as_a_part_of_its_vis() {
    let pics = Pics::new("morph-part");
    let mut r = Rig::new(&pics, &["start sky", "morph sky"]);
    for line in [
        "start sky.morph",
        "stop sky.morph",
        "pause sky.morph",
        "sky.morph glitch=1",
        "sky.morph every=2b",
        "morph sky.morph",
        "sky.x glitch=1",
        "start sky.x",
        "remove sky.x",
        "remove sky.morph.x",
    ] {
        code(&mut r, line);
    }
}

// Each line works with another name, so it is the word that is refused.
#[test]
fn morph_stays_reserved_after_a_dot() {
    let pics = Pics::new("morph-dot");
    for line in [
        "seq kick.NAME 1 2",
        "env kick.NAME decay=50ms sustain=0",
        "lfo kick.NAME to=pan depth=0.3 freq=2hz",
        "filter kick.NAME cutoff=800",
        "wave organ.NAME shape=saw freq=220",
        "packet kick.NAME { seq a 1 }",
        "kick { seq NAME 1 2 }",
        "kick { env NAME decay=50ms sustain=0 }",
        "kick { lfo NAME to=pan depth=0.3 freq=2hz }",
        "kick { filter NAME cutoff=800 }",
        "kick { packet NAME { seq a 1 } }",
        "organ { wave NAME shape=saw freq=220 }",
        "g { voice NAME from \"kick\" }",
        "voice new from \"kick\" { seq NAME 1 2 }",
        "wait 4 by c then seq kick.NAME 1 2",
    ] {
        let more = [
            "voice organ { wave s1 freq=a3 }",
            "group g on c { hat }",
            "start sky",
            "morph sky",
        ];
        let mut r = Rig::new(&pics, &more);
        let bad = line.replace("NAME", "morph");
        assert_eq!(code(&mut r, &bad), Code::ReservedWord, "{bad}");
        r.nothing_waits();
        r.say(&line.replace("NAME", "other"));
    }
}

#[test]
fn morph_after_a_dot_is_only_read_by_remove() {
    let pics = Pics::new("morph-dot-remove");
    let more = ["start sky", "morph sky", "morph moon", "kick { seq a 1 2 }"];
    let mut r = Rig::new(&pics, &more);
    for line in [
        "start sky.morph",
        "stop sky.morph",
        "start kick sky.morph",
        "state sky.morph",
        "sky.morph glitch=1",
        "remove kick.morph",
        "remove kick.a.morph",
        "remove logo.morph",
        // one bad target, and none of them goes
        "remove sky.morph kick.morph",
        "remove hat logo.morph",
    ] {
        code(&mut r, line);
    }
    assert!(!r.voice_runs("kick"));
    // among other targets, of either kind, in any place
    r.say("remove kick.a sky.morph hat");
    assert_eq!(morph(&r, "sky"), "none");
    assert_eq!(morph(&r, "moon"), DEFAULT);
    let text = r.state();
    assert!(
        !text.contains("seq a") && !text.contains("voice hat"),
        "{text}"
    );
    r.say("morph sky");
    r.say("remove sky.morph moon.morph");
    assert_eq!(
        (morph(&r, "sky"), morph(&r, "moon")),
        ("none".into(), "none".into())
    );
    r.say("morph sky and morph moon");
    r.say("remove moon.morph logo sky");
    assert_eq!(morph(&r, "moon"), "none");
    assert!(!r.has("logo") && !r.has("sky"));
}

// ---- `state` ----

/// The lines of `text` that say something of the vis `name`.
fn lines_of(text: &str, name: &str) -> Vec<String> {
    let (vis, morph) = (format!("vis {name} "), format!("morph {name} "));
    text.lines()
        .filter(|l| l.starts_with(&vis) || l.starts_with(&morph))
        .map(str::to_string)
        .collect()
}

#[test]
fn morph_state_is_the_line_after_its_vis() {
    let pics = Pics::new("morph-state");
    for (line, want) in [
        ("", "every=1 over=1b"),
        ("every=2b over=1b pattern=wipe glitch=0.3", ""),
        ("every=0.5 over=0b", ""),
        ("every=2 over=1 curve=log", ""),
        ("every=0.5b", "every=0.5b over=0.5b"),
        // what a preset set, not its name
        ("preset=glitch", "every=1 over=1b scatter=0.3 glitch=0.8"),
        ("preset=smooth", "every=1 over=1b"),
    ] {
        let mut r = Rig::new(&pics, &[]);
        r.say(&format!("morph sky {line}"));
        let want = format!("morph sky {}", if want.is_empty() { line } else { want });
        let text = r.state();
        let at = text.lines().position(|l| l.starts_with("vis sky from"));
        let at = at.unwrap_or_else(|| panic!("{text}"));
        assert_eq!(text.lines().nth(at + 1), Some(want.as_str()), "{text}");
        let morphs = text.lines().filter(|l| l.starts_with("morph"));
        assert_eq!(morphs.count(), 1, "{text}");
        assert!(!text.contains("preset"), "{text}");
        // and of the one object the same two lines
        let one = r.say("state sky");
        assert_eq!(lines_of(&one, "sky"), lines_of(&text, "sky"), "{one}");
        assert_eq!(lines_of(&one, "sky").len(), 2, "{one}");
        assert_eq!(lines_of(&r.say("state moon"), "moon").len(), 1);
    }
}

#[test]
fn morph_state_replays_to_the_same() {
    let pics = Pics::new("morph-replay");
    let mut r = Rig::new(
        &pics,
        &[
            "sky in 8",
            "morph sky every=0.5 over=3b preset=scramble curve=exp",
            "morph moon every=0.75b over=0.3b pattern=blinds stutter=0.35",
            "vis sun from \"paintings\" on c in 3",
            "morph sun preset=instant",
        ],
    );
    let text = r.state();
    let mut again = replayed(&text);
    assert_eq!(all(&again), all(&r));
    assert_eq!(again.state(), text);
    // fed back to the session itself it changes nothing
    let before = all(&r);
    for line in text.lines() {
        r.say(line);
    }
    assert_eq!((all(&r), r.state()), (before, text));
}

// ---- waiting lines ----

/// (setup, edit): everything a line can do to a morph.
const EDITS: &[(&[&str], &str)] = &[
    (&[], "morph sky"),
    (
        &["start sky"],
        "morph sky every=2b over=1b pattern=wipe glitch=0.3",
    ),
    (&["morph sky"], "morph sky glitch=0.8"),
    (&["morph sky"], "morph sky every=0.5b"),
    (&["morph sky every=2b"], "morph sky over=0.5b"),
    (&["morph sky every=2b"], "morph sky over=5b every=6b"),
    (&["morph sky glitch=1"], "morph sky preset=instant"),
    (&["morph sky every=1 over=3b"], "sky in 2"),
    (&["morph sky"], "sky from \"paintings\" on d"),
    (&["morph sky"], "remove sky.morph"),
    (&["morph sky", "start sky"], "remove sky"),
    (&["morph sky"], "remove sky.morph and sky from \"logo\""),
    (
        &["morph sky glitch=1"],
        "remove sky.morph and morph sky curve=log",
    ),
    (
        &["morph sky glitch=1"],
        "remove sky and vis sky from \"space\" on c and morph sky every=2b",
    ),
    (
        &[],
        "vis sun from \"space\" on c in 3 and morph sun every=2b and start sun",
    ),
    (&["morph sky", "start sky"], "remove all"),
];

#[test]
fn morph_edits_take_effect_when_their_line_runs() {
    let pics = Pics::new("morph-runs");
    for (more, edit) in EDITS {
        let mut typed = Rig::new(&pics, more);
        typed.say(edit);

        let mut r = Rig::new(&pics, more);
        let before = (all(&r), r.state());
        r.say(&format!("wait 4 by c then {edit}"));
        assert_eq!((all(&r), r.state()), before, "{edit}: typed");
        r.run(3500);
        assert_eq!((all(&r), r.state()), before, "{edit}: waiting");
        // (at most 20 ms late)
        r.run(500 + 960 + BLOCK);
        assert_eq!(all(&r), all(&typed), "{edit}: ran");
        assert_eq!(r.state(), typed.state(), "{edit}: ran");
        r.nothing_waits();
        assert!(!r.said("W10"), "{edit}: {:?}", r.log);
    }
}

#[test]
fn morph_edits_of_a_dropped_line_never_show() {
    let pics = Pics::new("morph-dropped");
    for (more, edit) in EDITS {
        let mut typed = Rig::new(&pics, more);
        typed.say(edit);

        let mut r = Rig::new(&pics, more);
        let before = (all(&r), r.state());
        r.say(&format!("snare gain=0 over 4b thenif {edit}"));
        r.run(500);
        // cuts the fade short: the right side is dropped
        r.say("snare gain=1");
        r.run(8000);
        r.nothing_waits();
        assert!(r.said("W105"), "{edit}: {:?}", r.log);
        assert_eq!((all(&r), r.state()), before, "{edit}: dropped");
        // and typed again it works
        r.say(edit);
        assert_eq!(all(&r), all(&typed), "{edit}: typed again");
    }
}

#[test]
fn morph_edits_of_a_cancelled_script_never_show() {
    let pics = Pics::new("morph-cancelled");
    let sources = Pics::empty("morph-cancelled-src");
    for (i, (more, edit)) in EDITS.iter().enumerate() {
        sources.write(&format!("s{i}.dsc"), &format!("wait 4 by c\n{edit}\n"));
        let mut r = Rig::new(&pics, more);
        r.cp.set_sources_dir(sources.0.clone());
        let before = all(&r);
        r.say(&format!("source s{i}"));
        r.run(1000);
        r.say(&format!("source s{i} stop"));
        r.run(8000);
        r.nothing_waits();
        assert_eq!(all(&r), before, "{edit}");
    }
}

#[test]
fn morph_at_and_after_wait_too() {
    let pics = Pics::new("morph-at");
    let want = "2b over 1b ease fade 0 0 0 0";
    for line in [
        "morph sky every=2b over=1b at 4 by c",
        "morph sky every=2b over=1b after 4 by c",
        // counted on the clock of the first target
        "morph sky every=2b over=1b after 4",
    ] {
        let mut r = Rig::new(&pics, &[]);
        r.run(100);
        r.say(line);
        r.run(3000);
        assert_eq!(morph(&r, "sky"), "none", "{line}");
        r.run(2000);
        assert_eq!(morph(&r, "sky"), want, "{line}");
        r.nothing_waits();
    }
}

#[test]
fn morph_over_is_no_glide_to_wait_for() {
    let pics = Pics::new("morph-noglide");
    for word in ["then", "thenif"] {
        // the snare's glide is one, the morph's `over` isn't
        let mut r = Rig::new(&pics, &[]);
        r.say(&format!(
            "snare gain=0 over 2b {word} morph sky every=8b over=8b {word} start sky"
        ));
        r.run(1500);
        assert_eq!(morph(&r, "sky"), "none", "{word}");
        r.run(1500);
        assert_eq!(beats(&r, "sky"), (8.0, 8.0), "{word}");
        assert_eq!(r.play("sky"), "playing", "{word}");
        r.nothing_waits();
        assert!(!r.said("W1"), "{word}: {:?}", r.log);
    }
}

#[test]
fn morph_a_waiting_line_changes_only_what_it_names() {
    let pics = Pics::new("morph-meanwhile");
    let mut r = Rig::new(&pics, &["morph sky every=4b over=4b glitch=0.1"]);
    r.say("wait 4 by c then morph sky glitch=0.8");
    r.say("wait 6 by c then morph sky every=2b");
    r.run(1000);
    r.say("morph sky every=3b over=2.5b pattern=iris");
    assert_eq!(morph(&r, "sky"), "3b over 2.5b ease iris 0 0 0.1 0");
    r.run(4000);
    assert_eq!(morph(&r, "sky"), "3b over 2.5b ease iris 0 0 0.8 0");
    r.run(2000);
    // brought down from what it is by then
    assert_eq!(beats(&r, "sky"), (2.0, 2.0));
    assert_eq!(
        r.vis("sky").morph.as_ref().unwrap().look.disorder.glitch,
        0.8
    );
}

#[test]
fn morph_waiting_lines_name_one_length_each() {
    let pics = Pics::new("morph-one-each");
    let mut r = Rig::new(&pics, &["morph sky every=4b over=1b"]);
    r.say("wait 4 by c then morph sky over=0.5b");
    r.say("wait 6 by c then morph sky every=6b");
    r.run(1000);
    r.say("morph sky every=3b over=2b");
    r.run(4000);
    assert_eq!(morph(&r, "sky"), "3b over 0.5b ease fade 0 0 0 0");
    r.run(2000);
    assert_eq!(morph(&r, "sky"), "6b over 0.5b ease fade 0 0 0 0");
    // it fitted when it was typed; it is never longer than `every`
    r.say("wait 4 by c then morph sky over=5b");
    r.say("morph sky every=2b");
    r.run(6000);
    r.nothing_waits();
    let (every, over) = beats(&r, "sky");
    assert!(every == 2.0 && over <= every, "{every} {over}");
}

#[test]
fn morph_waiting_for_what_is_no_longer_there_does_nothing() {
    let pics = Pics::new("morph-gone");
    // an image by itself by then
    let mut r = Rig::new(&pics, &[]);
    r.say("wait 4 by c then morph sky every=2b");
    r.say("sky from \"logo\"");
    let before = (all(&r), r.state());
    r.run(6000);
    r.nothing_waits();
    assert_eq!((all(&r), r.state()), before);
    // no vis by then
    let mut r = Rig::new(&pics, &[]);
    r.say("wait 4 by c then morph sky every=2b");
    r.say("remove sky");
    let before = (all(&r), r.state());
    r.run(6000);
    r.nothing_waits();
    assert_eq!((all(&r), r.state()), before);
    // no morph left to remove
    let mut r = Rig::new(&pics, &["morph sky"]);
    r.say("wait 4 by c then remove sky.morph");
    r.say("remove sky.morph");
    let before = (all(&r), r.state());
    r.run(6000);
    r.nothing_waits();
    assert_eq!((all(&r), r.state()), before);
}

// ---- scripts and variables ----

#[test]
fn morph_in_a_script() {
    let pics = Pics::new("morph-script");
    let mut r = Rig::bare();
    r.script(&format!(
        "{}\nvis sky from \"space\" on c\nmorph sky every=2b over=1b\nstart sky\n\
         wait 2 by c\nmorph sky glitch=0.5\nwait 2 by c\nremove sky.morph\nend\n",
        pics.line()
    ))
    .unwrap();
    assert_eq!(morph(&r, "sky"), "2b over 1b ease fade 0 0 0 0");
    r.run(3000);
    assert_eq!(morph(&r, "sky"), "2b over 1b ease fade 0 0 0.5 0");
    r.run(3000);
    assert_eq!(morph(&r, "sky"), "none");
    assert_eq!(r.play("sky"), "stopped");
}

// `end` stops what the script started; what it set stays, as a gain does
#[test]
fn morph_stays_after_a_scripts_end() {
    let pics = Pics::new("morph-end");
    let mut r = Rig::new(&pics, &[]);
    r.script("morph sky every=2b\nstart sky\nwait 2 by c\nend\n")
        .unwrap();
    r.run(1000);
    assert_eq!(r.play("sky"), "playing");
    r.run(4000);
    assert_eq!(r.play("sky"), "stopped");
    assert_eq!(morph(&r, "sky"), "2b over 1b ease fade 0 0 0 0");
}

#[test]
fn morph_a_script_is_checked_whole_first() {
    let pics = Pics::new("morph-checked");
    for (rest, want) in [
        ("morph sky every=1b over=2b", Code::OutOfRange),
        ("morph logo", Code::WrongType),
        ("remove moon.morph", Code::UnknownName),
        ("sky from \"logo\"", Code::WrongType),
        ("morph sky glitch=1 over 1b", Code::Unexpected),
    ] {
        for wait in ["", "wait 2 by c\n"] {
            let mut r = Rig::new(&pics, &[]);
            let before = all(&r);
            let text = format!("morph sky\nstart sky\n{wait}{rest}\n");
            let errs = r.script(&text).unwrap_err();
            let line = if wait.is_empty() { 3 } else { 4 };
            assert_eq!((errs[0].code, errs[0].span.line), (want, line), "{text}");
            assert_eq!(errs.len(), 1, "{errs:?}");
            r.run(4000);
            assert_eq!(all(&r), before, "{text}");
        }
    }
}

#[test]
fn morph_takes_variables() {
    let pics = Pics::new("morph-vars");
    let mut r = Rig::new(&pics, &[]);
    for line in ["let x = 2b", "let y = 0.5", "let g = 0.4", "let t = 100ms"] {
        r.say(line);
    }
    // a bare number is periods, whoever holds it
    r.say("morph sky every=$x over=$y glitch=$g");
    let (every, over) = beats(&r, "sky");
    assert_eq!((every, over), (2.0, 2.0));
    let stated = "morph sky every=2b over=0.5 glitch=0.4";
    assert!(r.state().lines().any(|l| l == stated), "{}", r.state());
    r.say("morph sky every=$y glitch=($g / 2)");
    assert_eq!(morph(&r, "sky"), "0.5 over 0.5 ease fade 0 0 0.2 0");
    assert_eq!(code(&mut r, "morph sky every=$t"), Code::WrongType);
    assert_eq!(code(&mut r, "morph sky every=$nope"), Code::UnknownName);
    assert_eq!(code(&mut r, "morph sky glitch=$nope"), Code::UnknownName);
    assert_eq!(code(&mut r, "morph sky over=$t"), Code::WrongType);
    r.say("morph sky over=($y / 2)");
    assert_eq!(beats(&r, "sky"), (2.0, 1.0));
    // the value when it was typed, also for a line that waits
    r.say("wait 2 by c then morph sky every=$x");
    r.say("let x = 3b");
    r.run(3000);
    assert_eq!(beats(&r, "sky").0, 2.0);
}

// ---- the engine ----

#[test]
fn morph_lines_send_the_engine_nothing() {
    let pics = Pics::new("morph-sent");
    let mut r = Rig::new(&pics, &[]);
    for line in [
        "morph sky",
        "morph sky every=2b over=1b glitch=0.3",
        "remove sky.morph",
    ] {
        assert!(sent(&mut r.cp, line).is_empty(), "{line}");
    }
}
