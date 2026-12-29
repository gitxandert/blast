//! SPACEb: `--export` with a reverb renders until its tail is gone. The
//! fixture is `delay_tests.rs`'s: mono, 48 kHz, a beat is 24000 frames.

use super::delay_tests::Fixture;
use super::render::BLOCK_FRAMES;
use crate::cli::Length;

const BEAT: usize = 24_000;
const SEC: usize = 48_000;

fn click(settings: &str, rest: &str) -> String {
    format!("voice k from \"click\"\nk {{ reverb r mix=1 {settings} }}\nstart k\n{rest}")
}

fn peak(x: &[f32]) -> f32 {
    x.iter().fold(0.0, |m, s| m.max(s.abs()))
}

#[test]
fn export_renders_the_reverbs_tail() {
    let fx = Fixture::new("reverb-tail");
    // the script ends after an eighth of a second; the tail goes on for a while
    let short = fx.render(&click("decay=300ms wobble=0", "wait 0.25\n"), None);
    assert!(short.len() > BEAT / 4 + SEC / 6, "{}", short.len());
    assert!(short.len() < BEAT / 4 + 3 * SEC, "{}", short.len());
    assert!(peak(&short[BEAT / 4..BEAT / 4 + 4800]) > 1e-4, "a tail");
    // it isn't broken off: the last 50 ms are under -80 dBFS
    let end = &short[short.len() - SEC / 20..];
    assert!(peak(end) < 1e-4, "{}", peak(end));
    // and it is what would have been heard had the script gone on
    let long = fx.render(&click("decay=300ms wobble=0", "wait 0.5\n"), None);
    for (i, (a, b)) in short.iter().zip(&long).enumerate() {
        assert!((a - b).abs() < 1e-5, "frame {i}: {a} against {b}");
    }
}

#[test]
fn export_length_cuts_the_reverb_off() {
    let fx = Fixture::new("reverb-length");
    let script = click("decay=20s", "wait 0.5\n");
    let out = fx.render(&script, Some(Length::Secs(0.4)));
    assert_eq!(out.len(), SEC * 2 / 5);
    assert!(peak(&out[SEC * 2 / 5 - 2400..]) > 1e-4, "still ringing");
}

#[test]
fn export_with_a_reverb_that_holds_nothing_does_not_grow() {
    let fx = Fixture::new("reverb-empty");
    let script = "voice k from \"click\"\nvoice v from \"dc\"\nk { reverb r }\nstart v\nwait 1\n";
    let out = fx.render(script, None);
    assert!(out.len().abs_diff(BEAT) <= BLOCK_FRAMES, "{}", out.len());
}

#[test]
fn export_with_a_wobble_is_the_same_every_time() {
    // "the same script, assets and seed always give the same bytes"
    let fx = Fixture::new("reverb-again");
    let script = click("wobble=1", "wait 0.5\n");
    let one = fx.render(&script, Some(Length::Secs(0.2)));
    assert!(peak(&one) > 1e-3);
    assert_eq!(one, fx.render(&script, Some(Length::Secs(0.2))));
}

#[test]
fn a_script_makes_a_reverb_glides_it_and_cuts() {
    let fx = Fixture::new("reverb-script");
    let script = "voice k from \"click\"\nstart k\nwait 0.5\n\
         k { reverb r mix=1 decay=2s }\nstart k\nwait 0.5\n\
         k.r size=0.2 and k.r decay=1s over 0.5b\nwait 0.5\ncut\n";
    let out = fx.render(script, Some(Length::Beats(2.0)));
    assert!(peak(&out[BEAT / 2 + 500..BEAT]) > 1e-3);
    assert!(peak(&out[BEAT * 3 / 2 - 500..BEAT * 3 / 2]) > 1e-4);
    assert_eq!(peak(&out[BEAT * 3 / 2 + 250..]), 0.0, "cut");
}
