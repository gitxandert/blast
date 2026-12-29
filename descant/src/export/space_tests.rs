//! SPACEd: `--export` with a reverb out of a recording renders until it is
//! quiet. The fixture is `delay_tests.rs`'s: mono, 48 kHz, a beat is 24000
//! frames.

use super::delay_tests::Fixture;
use super::render::BLOCK_FRAMES;
use crate::cli::Length;

const BEAT: usize = 24_000;
const SEC: usize = 48_000;
/// The one sample of `assets/click.wav`.
const A: f32 = 0.5;

/// Two clicks, 0.8 s apart, with nothing between them.
fn canyon() -> Vec<f32> {
    let mut h = vec![0.0; 40_000];
    h[0] = 1.0;
    h[38_400] = 0.5;
    h
}

fn click(settings: &str, rest: &str) -> String {
    format!("voice k from \"click\"\nk {{ reverb r mix=1 {settings} }}\nstart k\n{rest}")
}

fn peak(x: &[f32]) -> f32 {
    x.iter().fold(0.0, |m, s| m.max(s.abs()))
}

#[test]
fn export_waits_for_a_recordings_tail() {
    let fx = Fixture::new("space-tail");
    fx.add("canyon", &canyon());
    // the script ends after an eighth of a second, its last echo comes at 0.8
    let short = fx.render(&click("from \"canyon\"", "wait 0.25\n"), None);
    assert!(short.len() > 38_400, "{}", short.len());
    assert!(short.len() < 5 * SEC, "it ends: {}", short.len());
    let level = short[0];
    assert!(level > 1e-3, "{level}");
    assert!((short[38_400] / level - 0.5).abs() < 1e-3, "the last echo");
    // nothing else, and as if the script had gone on
    let long = fx.render(&click("from \"canyon\"", "wait 3\n"), None);
    for (i, (a, b)) in short.iter().zip(&long).enumerate() {
        assert!((a - b).abs() < 1e-5, "frame {i}: {a} against {b}");
        assert!(i == 0 || i == 38_400 || a.abs() < 1e-4 * level, "{i}: {a}");
    }
}

#[test]
fn export_of_a_shared_recording() {
    let fx = Fixture::new("space-send");
    fx.add("canyon", &canyon());
    let script = "voice k from \"click\"\n\
         group far { reverb r from \"canyon\" mix=1 }\n\
         k { send s to=far level=1 }\nstart k\nwait 0.25\n";
    let out = fx.render(script, None);
    let level = out[0] - A;
    assert!(level > 1e-3, "{level}");
    assert!(out.len() > 38_400, "{}", out.len());
    assert!((out[38_400] / level - 0.5).abs() < 1e-3, "the last echo");
}

#[test]
fn export_with_a_recording_that_holds_nothing_does_not_grow() {
    let fx = Fixture::new("space-empty");
    fx.add("canyon", &canyon());
    let script = "voice k from \"click\"\nvoice v from \"dc\"\n\
         k { reverb r from \"canyon\" }\nstart v\nwait 1\n";
    let out = fx.render(script, None);
    assert!(out.len().abs_diff(BEAT) <= BLOCK_FRAMES, "{}", out.len());
}

#[test]
fn export_changes_the_recording_and_repeats_itself() {
    let fx = Fixture::new("space-change");
    fx.add("canyon", &canyon());
    fx.add("one", &[1.0]);
    let script = click("from \"canyon\"", "wait 1\nk.r from \"one\"\nwait 1\n");
    let out = fx.render(&script, Some(Length::Secs(1.0)));
    // changed at half a second: the echo of 0.8 s isn't heard any more
    assert!(out[0] > 1e-3);
    assert!(peak(&out[1..]) < 1e-4 * out[0], "{}", peak(&out[1..]));
    assert_eq!(out, fx.render(&script, Some(Length::Secs(1.0))));
}
