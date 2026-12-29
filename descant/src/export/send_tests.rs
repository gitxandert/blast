//! SPACEc: `--export` with sends. When a script ends the voices stop and the
//! returns go on until they are quiet. The fixture is `delay_tests.rs`'s:
//! mono, 48 kHz, a beat is 24000 frames.

use super::delay_tests::Fixture;
use super::render::BLOCK_FRAMES;
use crate::cli::Length;

const BEAT: usize = 24_000;
const SEC: usize = 48_000;
/// The one sample of `assets/click.wav`.
const A: f32 = 0.5;

const K: &str = "voice k from \"click\"\n";

/// A click sent whole into a return that holds `r`, then `rest`.
fn thrown(r: &str, rest: &str) -> String {
    format!("{K}group r {{ {r} }}\nk {{ send s to=r level=1 }}\nstart k\n{rest}")
}

fn echo(out: &[f32], f: usize) -> f32 {
    out[f.saturating_sub(3)..(f + 4).min(out.len())]
        .iter()
        .sum()
}

fn near(got: f32, want: f32, what: &str) {
    assert!((got - want).abs() <= 0.005, "{what}: {got}, wanted {want}");
}

fn peak(x: &[f32]) -> f32 {
    x.iter().fold(0.0, |m, s| m.max(s.abs()))
}

#[test]
fn export_renders_a_returns_tail() {
    let fx = Fixture::new("send-tail");
    let r = "delay d time=1b fb=0.5 tone=20000 mix=1";
    let out = fx.render(&thrown(r, "wait 0.5\n"), None);
    near(out[0], A, "the click itself");
    for (n, want) in [(1, A), (2, A / 2.0), (3, A / 4.0), (6, A / 32.0)] {
        near(echo(&out, n * BEAT), want, &format!("echo {n}"));
    }
    // as a delay's own tail: echo 14 is the last over -90 dBFS
    assert!(
        out.len() > 14 * BEAT && out.len() <= 18 * BEAT,
        "{}",
        out.len()
    );
    // and it is what would have been heard had the script gone on
    let long = fx.render(&thrown(r, "wait 3\n"), None);
    for (f, (a, b)) in out.iter().zip(&long).enumerate() {
        assert!((a - b).abs() < 1e-5, "frame {f}: {a} against {b}");
    }
}

#[test]
fn export_hears_what_the_voices_last_echoes_send() {
    let fx = Fixture::new("send-last");
    // the voice's own echo comes 2 beats in, long after the end; the return's
    // answer to it half a beat later
    let script = format!(
        "{K}group r {{ delay d time=0.5b fb=0 mix=1 }}\n\
         k {{ delay e time=2b fb=0 mix=1; send s to=r level=1 }}\nstart k\nwait 0.5\n"
    );
    let out = fx.render(&script, None);
    near(echo(&out, 2 * BEAT), A, "the voice's echo");
    near(echo(&out, 2 * BEAT + BEAT / 2), A, "the return's answer");
    assert!(out.len() <= 8 * BEAT, "{}", out.len());
}

#[test]
fn export_does_not_send_the_note_due_on_the_end_frame() {
    let fx = Fixture::new("send-endnote");
    let script = format!(
        "{K}group r {{ delay d time=0.25b fb=0 mix=1 }}\n\
         k {{ seq b 1 2 3 4; send s to=r level=1 }}\nstart k\nwait 2\n"
    );
    let out = fx.render(&script, None);
    near(echo(&out, BEAT + BEAT / 4), A, "the second note's echo");
    let rest = &out[2 * BEAT - 2..];
    assert!(peak(rest) < 1e-4, "the third note sounds: {}", peak(rest));
}

#[test]
fn export_length_cuts_a_return_off() {
    let fx = Fixture::new("send-length");
    let r = "delay d time=1b fb=0.98 tone=20000 mix=1";
    let script = thrown(r, "wait 0.5\n");
    let out = fx.render(&script, Some(Length::Beats(3.5)));
    assert_eq!(out.len(), 3 * BEAT + BEAT / 2);
    near(echo(&out, 3 * BEAT), 0.98 * 0.98 * A, "the third echo");
    let out = fx.render(&script, Some(Length::Secs(0.25)));
    assert_eq!(out.len(), SEC / 4);
}

#[test]
fn export_with_a_return_that_holds_nothing_does_not_grow() {
    let fx = Fixture::new("send-empty");
    let render = |sends: &str| {
        let script = format!("voice v from \"dc\"\n{sends}start v\nwait 2\n");
        fx.render(&script, None)
    };
    let dry = render("");
    let out = render(
        "group r { }\ngroup q { reverb r }\n\
         v { send s to=r level=1; send t to=q level=0 }\n",
    );
    assert!(
        out.len().abs_diff(2 * BEAT) <= BLOCK_FRAMES,
        "{}",
        out.len()
    );
    for (o, d) in out.iter().zip(&dry) {
        assert!((o - 2.0 * d).abs() < 1e-5, "voice and return: {o}, {d}");
    }
    assert!(dry[BEAT] > 0.9 * A, "{}", dry[BEAT]);
}

// renders 30 s: about 3 s in debug
#[test]
#[ignore]
fn export_of_a_returns_tail_is_30_seconds_at_most() {
    let fx = Fixture::new("send-limit");
    let out = fx.render(
        &thrown("delay d time=1b fb=0.98 mix=1 tone=20000", "wait 1\n"),
        None,
    );
    let want = BEAT + 30 * SEC;
    assert!(out.len().abs_diff(want) <= BLOCK_FRAMES, "{}", out.len());
}

#[test]
fn export_of_a_script_that_mutes() {
    let fx = Fixture::new("send-mute");
    let script = "voice v from \"dc\"\nstart v\nwait 1\nmute v\nwait 1\nunmute v\nwait 1\n";
    let out = fx.render(script, Some(Length::Beats(3.0)));
    near(out[BEAT - 10], A, "before");
    assert_eq!(peak(&out[BEAT + 250..2 * BEAT - 10]), 0.0, "muted");
    near(out[2 * BEAT + 250], A, "after");
}
