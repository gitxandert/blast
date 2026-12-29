//! SPACEa: `--export` with a delay renders until the echoes are gone. A beat
//! of `main` at 120b is 24000 frames.

use std::path::PathBuf;

use super::render::{BLOCK_FRAMES, ExportErr, ExportOpts, render_script};
use crate::cli::Length;

const RATE: u32 = 48_000;
const BEAT: usize = 24_000;
/// The one sample of `assets/click.wav`.
const A: f32 = 0.5;

// a folder of its own per test, with a one-frame click and a second of DC
pub(super) struct Fixture {
    dir: PathBuf,
}

impl Fixture {
    pub fn new(name: &str) -> Fixture {
        let dir = std::env::temp_dir().join(format!("dsc-spacea-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("assets")).unwrap();
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: RATE,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        for (name, samples) in [
            ("click", vec![16384i16]),
            ("dc", vec![16384i16; 4 * RATE as usize]),
        ] {
            let path = dir.join(format!("assets/{name}.wav"));
            let mut w = hound::WavWriter::create(path, spec).unwrap();
            for s in samples {
                w.write_sample(s).unwrap();
            }
            w.finalize().unwrap();
        }
        Fixture { dir }
    }

    /// Another mono sound in the assets folder.
    pub fn add(&self, name: &str, samples: &[f32]) {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: RATE,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let path = self.dir.join(format!("assets/{name}.wav"));
        let mut w = hound::WavWriter::create(path, spec).unwrap();
        for s in samples {
            w.write_sample(*s).unwrap();
        }
        w.finalize().unwrap();
    }

    fn opts(&self, script: &str, length: Option<Length>) -> ExportOpts {
        let path = self.dir.join("t.dsc");
        std::fs::write(&path, script).unwrap();
        ExportOpts {
            assets_dir: self.dir.join("assets"),
            sources_dir: self.dir.join("sources"),
            script: path,
            out: Some(self.dir.join("out.wav")),
            length,
            bits: 32,
            rate: Some(RATE),
            seed: 0,
            progress: false,
        }
    }

    pub fn render(&self, script: &str, length: Option<Length>) -> Vec<f32> {
        let summary = render_script(&self.opts(script, length)).unwrap();
        let mut r = hound::WavReader::open(self.dir.join("out.wav")).unwrap();
        let x: Vec<f32> = r.samples::<f32>().map(Result::unwrap).collect();
        assert_eq!(summary.frames as usize, x.len(), "mono");
        x
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn echo(out: &[f32], f: usize) -> f32 {
    out[f.saturating_sub(3)..(f + 4).min(out.len())]
        .iter()
        .sum()
}

fn near(got: f32, want: f32, what: &str) {
    assert!((got - want).abs() <= 0.005, "{what}: {got}, wanted {want}");
}

const K: &str = "voice k from \"click\"\n";

fn echoes(fb: &str, rest: &str) -> String {
    format!("{K}k {{ delay d time=1b fb={fb} tone=20000 mix=1 }}\nstart k\n{rest}")
}

#[test]
fn export_renders_the_tail() {
    let fx = Fixture::new("tail");
    let out = fx.render(&echoes("0.5", "wait 2\n"), None);
    for (k, want) in [(1, A), (2, A / 2.0), (3, A / 4.0), (6, A / 32.0)] {
        near(echo(&out, k * BEAT), want, &format!("echo {k}"));
    }
    // echo 14 is the last over -90 dBFS (0.5 · 0.5¹³); quiet follows within
    // a few delay times
    assert!(out.len() > 14 * BEAT, "{}", out.len());
    assert!(out.len() <= 18 * BEAT, "{}", out.len());
}

#[test]
fn export_tail_is_30_seconds_at_most() {
    let fx = Fixture::new("limit");
    // 0.98 a beat would take minutes to fall under -90 dBFS
    let out = fx.render(&echoes("0.98", "wait 2\n"), None);
    let want = 2 * BEAT + 30 * RATE as usize;
    assert!(out.len().abs_diff(want) <= BLOCK_FRAMES, "{}", out.len());
}

#[test]
fn export_length_cuts_the_tail_off() {
    let fx = Fixture::new("length");
    let script = echoes("0.98", "wait 2\n");
    let out = fx.render(&script, Some(Length::Secs(2.0)));
    assert_eq!(out.len(), 2 * RATE as usize);
    // and nothing is stopped where the script ended: a longer one
    let out = fx.render(&script, Some(Length::Beats(8.0)));
    assert_eq!(out.len(), 8 * BEAT);
}

// guard: passes before and after
#[test]
fn export_without_a_delay_is_as_long_as_before() {
    let fx = Fixture::new("plain");
    let script = "voice v from \"dc\"\nv { filter lo cutoff=20000; comp c }\nstart v\nwait 2\n";
    let out = fx.render(script, None);
    assert_eq!(out.len(), 2 * BEAT);
    assert!(out[2 * BEAT - 1].abs() > 0.1, "no fade at the end");
}

#[test]
fn export_with_a_delay_that_holds_nothing_does_not_grow() {
    let fx = Fixture::new("empty");
    let script = format!("{K}voice v from \"dc\"\nk {{ delay d }}\nstart v\nwait 2\n");
    let out = fx.render(&script, None);
    // everything stops at the end frame; nothing rings
    assert!(
        out.len().abs_diff(2 * BEAT) <= BLOCK_FRAMES,
        "{}",
        out.len()
    );
}

#[test]
fn export_does_not_play_the_note_due_on_the_end_frame() {
    let fx = Fixture::new("endnote");
    // a hit on every beat; the script ends on the third one
    let script = format!(
        "{K}k {{ delay d time=0.25b fb=0 mix=0.5 }}\nk {{ seq s 1 2 3 4 }}\nstart k\nwait 2\n"
    );
    let out = fx.render(&script, None);
    near(out[BEAT..BEAT + 2].iter().sum(), 0.5 * A, "the second hit");
    near(echo(&out, BEAT + 6000), 0.5 * A, "its echo");
    assert!(out.len() > BEAT + 6000);
    let rest = &out[2 * BEAT - 2..];
    assert!(rest.iter().all(|s| s.abs() < 1e-4), "the third hit sounds");
}

#[test]
fn export_tails_of_a_group_and_of_a_stopped_voice() {
    let fx = Fixture::new("group");
    for script in [
        format!("{K}group g {{ k }}\ng {{ delay d time=1b fb=0 mix=1 }}\nstart g\nwait 0.5\n"),
        echoes("0", "wait 0.25\nstop k\nwait 0.25\n"),
    ] {
        let out = fx.render(&script, None);
        near(echo(&out, BEAT), A, "the echo after the end");
        assert!(out.len() <= 4 * BEAT, "{}", out.len());
    }
}

#[test]
fn export_quit_ends_at_once() {
    let fx = Fixture::new("quit");
    let out = fx.render(&echoes("0.9", "wait 0.5\nquit\n"), None);
    assert!(out.len() < BEAT, "{}", out.len());
}

#[test]
fn a_script_makes_a_delay_and_cuts() {
    let fx = Fixture::new("script");
    let script = format!(
        "{K}start k\nwait 1\nk {{ delay d time=0.25b fb=0.9 tone=20000 mix=1 }}\n\
         start k\nwait 0.6\ncut\n"
    );
    let out = fx.render(&script, Some(Length::Beats(6.0)));
    near(echo(&out, BEAT + 6000), A, "made by a waiting line");
    near(echo(&out, BEAT + 12_000), 0.9 * A, "and again");
    let after = BEAT + 14_400 + 250;
    assert!(out[after..].iter().all(|s| *s == 0.0), "cut");
}

#[test]
fn export_end_with_a_line_still_waiting() {
    let fx = Fixture::new("pending");
    let script = format!(
        "{K}voice j from \"dc\"\nk {{ delay d time=1b fb=0.5 tone=20000 mix=1 }}\n\
         start k\nstart j at 4\nwait 2\nend\n"
    );
    let out = fx.render(&script, None);
    for (n, want) in [(1, A), (2, A / 2.0), (3, A / 4.0), (6, A / 32.0)] {
        near(echo(&out, n * BEAT), want, &format!("echo {n}"));
    }
    // nothing but the echoes: `j`, due after the end, is never heard
    for (f, s) in out.iter().enumerate() {
        let off = (f + 3) % BEAT;
        assert!(off <= 6 || s.abs() < 1e-4, "sound ({s}) at frame {f}");
    }
    assert!(
        out.len() > 14 * BEAT && out.len() <= 20 * BEAT,
        "{}",
        out.len()
    );
}

#[test]
fn export_that_ends_at_once_is_e207_with_a_delay_too() {
    let fx = Fixture::new("atonce");
    let opts = fx.opts(&echoes("0.5", ""), None);
    let Err(ExportErr::Script(text)) = render_script(&opts) else {
        panic!("should be refused");
    };
    assert!(text.starts_with("E207"), "{text}");
}
