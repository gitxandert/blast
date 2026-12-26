//! `dsc vis`: a show of pictures changing on the beats of its own clock,
//! full screen, with keys to change the morph while it runs. A session shows
//! pictures on its own clocks with `vis` and `morph` instead.

use std::{
    error::Error,
    ffi::OsString,
    fmt::Write as _,
    fs,
    io::{self, Write as _},
    path::{Path, PathBuf},
    process::ExitCode,
    time::{Duration, Instant},
};

use crate::{
    clock::{Clock, Taps},
    morph::{Curve, Morph, Pattern},
    picture::Picture,
    preset::{self, PRESETS},
    render::{Look, Mode, RAMP},
    show::{Dur, Show, Timing},
    stage::{Area, Stage},
};
use crossterm::{
    event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    terminal,
};

const USAGE: &str = "\
usage: dsc vis [options] PICTURE|DIR...

Pictures (PNG or JPEG; a directory gives its pictures in name order) are
shown in order, looping. Options apply in order, so a preset can be
followed by changes to it.

when:
  --in N            the period, in beats (default 4)
  --every LEN       change on each multiple of LEN (default 1)
  --over LEN        a change takes LEN, at most `every`; 0 is instant
                    (default 1b)
                    LEN is a number of periods, or beats as 2b
how:
  --preset NAME     instant, gradual, smooth, log, exp, wipe, dissolve,
                    stutter, glitch or scramble (default smooth)
  --curve NAME      linear, ease, log or exp
  --pattern NAME    fade, wipe, iris, clock, blinds, dissolve or pixelate
  --scatter X       0 to 1: cells change at different times
  --stutter X       0 to 1: progress jumps and flickers
  --glitch X        0 to 1: torn rows, stray cells, grain
  --scramble X      0 to 1: changing cells show random glyphs or blocks
drawing:
  --bpm N           tempo (default 120)
  --mode MODE       half or ascii (default half)
  --mono            ASCII without color
  --ramp CHARS      ASCII characters, darkest first (default \" .:-=+*#%@\")
  --fps N           frames per second (default 30)
  -h, --help        this text

keys:
  , .  pick a setting   =  type a value for it (Enter sets, Esc gives up)
  - +  step it   1-9 0  presets
  space play/pause   s stop   up/down bpm +-1 (shift: +-0.1)   t tap tempo
  left/right nudge the beat by a 16th   m mode   c color   h status   q quit";

struct Options {
    paths: Vec<PathBuf>,
    bpm: f64,
    timing: Timing,
    morph: Morph,
    preset: &'static str,
    look: Look,
    fps: f64,
}

// None: the help was asked for and printed
fn parse_args(args: impl Iterator<Item = OsString>) -> Result<Option<Options>, Box<dyn Error>> {
    use lexopt::prelude::*;
    let smooth = preset::find("smooth")?;
    let mut o = Options {
        paths: Vec::new(),
        bpm: 120.0,
        timing: Timing::default(),
        morph: smooth.morph,
        preset: smooth.name,
        look: Look::default(),
        fps: 30.0,
    };
    let mut parser = lexopt::Parser::from_args(args);
    while let Some(arg) = parser.next()? {
        match arg {
            Long("in") => o.timing.period = parser.value()?.parse()?,
            Long("every") => o.timing.every = parser.value()?.parse()?,
            Long("over") => o.timing.over = parser.value()?.parse()?,
            Long("preset") => {
                let p = preset::find(&parser.value()?.string()?)?;
                p.apply(&mut o.morph, &mut o.timing);
                o.preset = p.name;
            }
            Long("curve") => o.morph.curve = parser.value()?.parse()?,
            Long("pattern") => o.morph.pattern = parser.value()?.parse()?,
            Long("scatter") => o.morph.disorder.scatter = amount(parser.value()?.parse()?)?,
            Long("stutter") => o.morph.disorder.stutter = amount(parser.value()?.parse()?)?,
            Long("glitch") => o.morph.disorder.glitch = amount(parser.value()?.parse()?)?,
            Long("scramble") => o.morph.disorder.scramble = amount(parser.value()?.parse()?)?,
            Long("bpm") => o.bpm = parser.value()?.parse()?,
            Long("mode") => o.look.mode = parser.value()?.parse()?,
            Long("mono") => o.look.color = false,
            Long("ramp") => o.look.ramp = parser.value()?.string()?.chars().collect(),
            Long("fps") => o.fps = parser.value()?.parse()?,
            Short('h') | Long("help") => {
                println!("{USAGE}");
                return Ok(None);
            }
            Value(path) => o.paths.push(path.into()),
            _ => return Err(arg.unexpected().into()),
        }
    }
    Ok(Some(o))
}

fn amount(x: f32) -> Result<f32, String> {
    if (0.0..=1.0).contains(&x) {
        Ok(x)
    } else {
        Err(format!("{x} is outside 0 to 1"))
    }
}

/// Runs the viewer with the words after `dsc vis`.
pub fn main(args: impl Iterator<Item = OsString>) -> ExitCode {
    match run(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("dsc vis: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: impl Iterator<Item = OsString>) -> Result<(), Box<dyn Error>> {
    let Some(mut o) = parse_args(args)? else {
        return Ok(());
    };
    if o.paths.is_empty() {
        return Err(format!("no pictures given\n\n{USAGE}").into());
    }
    if !(o.fps > 0.0 && o.fps <= 240.0) {
        return Err("--fps must be more than 0 and at most 240".into());
    }
    if o.look.ramp.is_empty() {
        o.look.ramp = RAMP.chars().collect();
    }
    let pictures = load_pictures(&o.paths)?;
    let show = Show::new(pictures.len(), o.timing, o.morph)?;
    let stage = Stage::new(pictures, o.look);
    let frame = Duration::from_secs_f64(1.0 / o.fps);
    let mut clock = Clock::new(o.bpm);
    clock.start(Instant::now());

    let _screen = Screen::enter()?;
    Player {
        show,
        stage,
        clock,
        taps: Taps::default(),
        selected: 0,
        preset: o.preset,
        edited: false,
        status: true,
        entry: None,
        message: None,
    }
    .run(frame)
}

// every picture in `paths`, directories expanded; unreadable ones are
// reported and skipped
fn load_pictures(paths: &[PathBuf]) -> Result<Vec<Picture>, Box<dyn Error>> {
    let mut files = Vec::new();
    for path in paths {
        if path.is_dir() {
            let mut entries: Vec<PathBuf> = fs::read_dir(path)?
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| has_picture_extension(p))
                .collect();
            entries.sort();
            files.extend(entries);
        } else {
            files.push(path.clone());
        }
    }
    let mut pictures = Vec::new();
    for file in &files {
        match Picture::load(file) {
            Ok(p) => pictures.push(p),
            Err(e) => eprintln!("dsc vis: skipping {}: {e}", file.display()),
        }
    }
    if pictures.is_empty() {
        return Err("none of the pictures could be loaded".into());
    }
    Ok(pictures)
}

fn has_picture_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| ["png", "jpg", "jpeg"].contains(&e.to_ascii_lowercase().as_str()))
}

/// The terminal in raw mode on the alternate screen, cursor hidden, until
/// dropped (also on a panic).
struct Screen;

impl Screen {
    fn enter() -> io::Result<Self> {
        terminal::enable_raw_mode()?;
        let mut out = io::stdout();
        out.write_all(b"\x1b[?1049h\x1b[?25l\x1b[2J")?;
        out.flush()?;
        Ok(Self)
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let mut out = io::stdout();
        // nothing useful to do if the terminal is gone
        let _ = out.write_all(b"\x1b[0m\x1b[?25h\x1b[?1049l");
        let _ = out.flush();
        let _ = terminal::disable_raw_mode();
    }
}

/// The settings the keys edit, in status line order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Setting {
    Every,
    Over,
    In,
    Curve,
    Pattern,
    Scatter,
    Stutter,
    Glitch,
    Scramble,
}

const SETTINGS: [Setting; 9] = [
    Setting::Every,
    Setting::Over,
    Setting::In,
    Setting::Curve,
    Setting::Pattern,
    Setting::Scatter,
    Setting::Stutter,
    Setting::Glitch,
    Setting::Scramble,
];

impl Setting {
    fn name(self) -> &'static str {
        match self {
            Setting::Every => "every",
            Setting::Over => "over",
            Setting::In => "in",
            Setting::Curve => "curve",
            Setting::Pattern => "pattern",
            Setting::Scatter => "scatter",
            Setting::Stutter => "stutter",
            Setting::Glitch => "glitch",
            Setting::Scramble => "scramble",
        }
    }

    // what can be typed, shown while the entry is empty
    fn hint(self) -> String {
        let names = |all: &[&str]| all.join(", ");
        match self {
            Setting::Every => "periods (1, 0.5) or beats (2b)".into(),
            Setting::Over => "periods or beats, 0 for instant, at most every".into(),
            Setting::In => "beats per period (4)".into(),
            Setting::Curve => names(&Curve::ALL.iter().map(|c| c.name()).collect::<Vec<_>>()),
            Setting::Pattern => names(&Pattern::ALL.iter().map(|p| p.name()).collect::<Vec<_>>()),
            Setting::Scatter | Setting::Stutter | Setting::Glitch | Setting::Scramble => {
                "0 to 1".into()
            }
        }
    }

    // `text` set on `timing` and `morph`; on an error neither changes. A
    // note says what was adjusted on the way (an `over` capped at `every`).
    fn set(
        self,
        text: &str,
        timing: &mut Timing,
        morph: &mut Morph,
    ) -> Result<Option<&'static str>, String> {
        let text = text.trim();
        let mut new_timing = *timing;
        let mut new_morph = *morph;
        let d = &mut new_morph.disorder;
        let amount = |text: &str| -> Result<f32, String> {
            let x: f32 = text
                .parse()
                .map_err(|_| format!("'{text}' isn't a number"))?;
            self::amount(x)
        };
        match self {
            Setting::Every => new_timing.every = text.parse()?,
            Setting::Over => new_timing.over = text.parse()?,
            Setting::In => {
                new_timing.period = text
                    .parse()
                    .map_err(|_| format!("'{text}' isn't a number of beats"))?
            }
            Setting::Curve => new_morph.curve = text.parse()?,
            Setting::Pattern => new_morph.pattern = text.parse()?,
            Setting::Scatter => d.scatter = amount(text)?,
            Setting::Stutter => d.stutter = amount(text)?,
            Setting::Glitch => d.glitch = amount(text)?,
            Setting::Scramble => d.scramble = amount(text)?,
        }
        // the same checks a show makes, so a refused value changes nothing
        Show::new(1, new_timing, new_morph).map_err(|e| e.to_string())?;
        let capped = new_timing.capped();
        let note = (capped.over != new_timing.over).then_some("over capped at every");
        *timing = capped;
        *morph = new_morph;
        Ok(note)
    }
}

// the values `-` and `+` step through
const BEAT_STEPS: [f64; 12] = [
    0.25, 0.5, 1.0, 2.0, 3.0, 4.0, 6.0, 8.0, 12.0, 16.0, 24.0, 32.0,
];
const PERIOD_STEPS: [f64; 8] = [0.25, 0.5, 1.0, 2.0, 3.0, 4.0, 6.0, 8.0];
const PERIOD_BEATS: [f64; 9] = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 16.0];

struct Player {
    show: Show,
    stage: Stage,
    clock: Clock,
    taps: Taps,
    // an index into SETTINGS
    selected: usize,
    // the last preset picked, and whether a setting changed since
    preset: &'static str,
    edited: bool,
    status: bool,
    // what's typed after `=` for the selected setting, while typing
    entry: Option<String>,
    // why an entry was refused, or what was adjusted when it went through;
    // cleared by the next key
    message: Option<String>,
}

const STATUS_ROWS: u16 = 2;

impl Player {
    fn run(mut self, frame: Duration) -> Result<(), Box<dyn Error>> {
        let mut out = String::new();
        let mut stdout = io::stdout();
        let mut last_size = (0, 0);
        let mut next = Instant::now();
        loop {
            let now = Instant::now();
            let (cols, rows) = terminal::size()?;
            out.clear();
            // synchronized output: the terminal shows the frame whole
            out.push_str("\x1b[?2026h");
            if (cols, rows) != last_size {
                out.push_str("\x1b[2J");
                last_size = (cols, rows);
            }
            let status_rows = if self.status { STATUS_ROWS } else { 0 };
            let area = Area {
                row: 0,
                col: 0,
                cols,
                rows: rows.saturating_sub(status_rows),
            };
            let beat = self.clock.beats_at(now);
            self.stage.draw(&self.show, beat, area, &mut out);
            if self.status && rows >= STATUS_ROWS {
                self.status_lines(beat, cols, rows - STATUS_ROWS, &mut out);
            }
            out.push_str("\x1b[?2026l");
            stdout.write_all(out.as_bytes())?;
            stdout.flush()?;

            // keys until the next frame is due; a late frame doesn't try to
            // catch up
            next = (next + frame).max(now);
            loop {
                let wait = next.saturating_duration_since(Instant::now());
                if wait.is_zero() || !event::poll(wait)? {
                    break;
                }
                if let Event::Key(key) = event::read()?
                    && key.kind == KeyEventKind::Press
                    && !self.key(key)
                {
                    return Ok(());
                }
            }
        }
    }

    // false to quit
    fn key(&mut self, key: KeyEvent) -> bool {
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            return false;
        }
        if self.entry.is_some() {
            self.entry_key(key);
            return true;
        }
        self.message = None;
        let now = Instant::now();
        let fine = key.modifiers.contains(KeyModifiers::SHIFT);
        let bpm_step = if fine { 0.1 } else { 1.0 };
        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => return false,
            KeyCode::Char(' ') if self.clock.running() => self.clock.pause(now),
            KeyCode::Char(' ') => self.clock.resume(now),
            KeyCode::Char('s') => self.clock.stop(),
            KeyCode::Up => self
                .clock
                .set_bpm(round_to(self.clock.bpm() + bpm_step, bpm_step), now),
            KeyCode::Down => self
                .clock
                .set_bpm(round_to(self.clock.bpm() - bpm_step, bpm_step), now),
            KeyCode::Right => self.clock.nudge(0.25, now),
            KeyCode::Left => self.clock.nudge(-0.25, now),
            KeyCode::Char('t') => {
                if let Some(bpm) = self.taps.tap(now) {
                    self.clock.set_bpm(round_to(bpm, 0.1), now);
                }
            }
            KeyCode::Char('m') => self.stage.look.mode = self.stage.look.mode.step(1),
            KeyCode::Char('c') => self.stage.look.color = !self.stage.look.color,
            KeyCode::Char('h') => self.status = !self.status,
            KeyCode::Char(',') => {
                self.selected = (self.selected + SETTINGS.len() - 1) % SETTINGS.len()
            }
            KeyCode::Char('.') => self.selected = (self.selected + 1) % SETTINGS.len(),
            KeyCode::Char('-') => self.change(-1),
            KeyCode::Char('+') => self.change(1),
            KeyCode::Char('=') => {
                // the status line shows the entry
                self.status = true;
                self.entry = Some(String::new());
            }
            KeyCode::Char(d @ '0'..='9') => {
                // 1-9 are the first nine, 0 the tenth
                let i = (d as usize - '0' as usize + 9) % 10;
                if let Some(p) = PRESETS.get(i) {
                    let mut timing = self.show.timing();
                    p.apply(&mut self.show.morph, &mut timing);
                    self.retime(timing);
                    self.preset = p.name;
                    self.edited = false;
                }
            }
            _ => {}
        }
        true
    }

    // a key while typing a value: Enter sets it if the setting takes it
    // (else says why and keeps the entry), Esc gives up
    fn entry_key(&mut self, key: KeyEvent) {
        let Some(entry) = self.entry.as_mut() else {
            return;
        };
        match key.code {
            KeyCode::Esc => {
                self.entry = None;
                self.message = None;
            }
            KeyCode::Enter => {
                let setting = SETTINGS[self.selected];
                let mut timing = self.show.timing();
                match setting.set(entry, &mut timing, &mut self.show.morph) {
                    Ok(note) => {
                        self.retime(timing);
                        self.edited = true;
                        self.entry = None;
                        self.message = note.map(str::to_string);
                    }
                    Err(e) => self.message = Some(e),
                }
            }
            KeyCode::Backspace => {
                entry.pop();
                self.message = None;
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                entry.push(c);
                self.message = None;
            }
            _ => {}
        }
    }

    // steps the selected setting by `by` (-1 or 1)
    fn change(&mut self, by: isize) {
        let mut timing = self.show.timing();
        let morph = &mut self.show.morph;
        let d = &mut morph.disorder;
        match SETTINGS[self.selected] {
            Setting::Every => timing.every = step_dur(timing.every, by, false),
            Setting::Over => timing.over = step_dur(timing.over, by, true),
            Setting::In => timing.period = step_in(timing.period, &PERIOD_BEATS, by),
            Setting::Curve => morph.curve = morph.curve.step(by),
            Setting::Pattern => morph.pattern = morph.pattern.step(by),
            Setting::Scatter => d.scatter = step_amount(d.scatter, by),
            Setting::Stutter => d.stutter = step_amount(d.stutter, by),
            Setting::Glitch => d.glitch = step_amount(d.glitch, by),
            Setting::Scramble => d.scramble = step_amount(d.scramble, by),
        }
        self.retime(timing);
        self.edited = true;
    }

    fn retime(&mut self, timing: Timing) {
        // every step list holds only valid values, so this can't fail; if it
        // somehow did, the old timing stays
        let _ = self.show.set_timing(timing);
    }

    // two reversed lines: the clock and the look, then the settings with
    // the selected one standing out
    fn status_lines(&self, beat: f64, cols: u16, row: u16, out: &mut String) {
        let state = if self.clock.running() { '▶' } else { '■' };
        let counted = beat.max(0.0);
        let (bar, in_bar) = ((counted / 4.0).floor() as u64 + 1, (counted % 4.0) as usize);
        let dots: String = (0..4)
            .map(|i| if i == in_bar { '●' } else { '○' })
            .collect();
        let look = &self.stage.look;
        let mode = match (look.mode, look.color) {
            (Mode::Ascii, false) => "ascii mono",
            (mode, _) => mode.name(),
        };
        let edited = if self.edited { "*" } else { "" };
        let clock = [
            format!("{state} {:6.1} bpm  bar {bar:<4} {dots}", self.clock.bpm()),
            format!("│ {mode}"),
            format!("│ preset {}{edited}", self.preset),
            "│ , . pick  = set  - + step  1-9 0 presets  space play  s stop  ↑↓ bpm  t tap  \
             ←→ nudge  m mode  c color  h hide  q quit"
                .to_string(),
        ];
        let line: Vec<(String, bool)> = clock.into_iter().map(|s| (s, false)).collect();
        status_line(&line, cols, row, out);

        let timing = self.show.timing();
        let m = &self.show.morph;
        let d = &m.disorder;
        let settings: Vec<(String, bool)> = SETTINGS
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let text = match s {
                    Setting::Every => format!("every {}", timing.every),
                    Setting::Over => format!("over {}", timing.over),
                    Setting::In => format!("in {}", timing.period),
                    Setting::Curve => format!("curve {}", m.curve),
                    Setting::Pattern => format!("pattern {}", m.pattern),
                    Setting::Scatter => format!("scatter {}", d.scatter),
                    Setting::Stutter => format!("stutter {}", d.stutter),
                    Setting::Glitch => format!("glitch {}", d.glitch),
                    Setting::Scramble => format!("scramble {}", d.scramble),
                };
                (text, i == self.selected)
            })
            .collect();
        let second = match &self.entry {
            // the entry, then why it was refused or what it takes
            Some(entry) => {
                let setting = SETTINGS[self.selected];
                let after = match &self.message {
                    Some(why) => format!("✗ {why}"),
                    None if entry.is_empty() => setting.hint(),
                    None => "Enter sets it, Esc gives up".to_string(),
                };
                vec![
                    (format!("{} = {entry}█", setting.name()), true),
                    (after, false),
                ]
            }
            None => {
                let mut settings = settings;
                if let Some(note) = &self.message {
                    settings.push((format!("│ {note}"), false));
                }
                settings
            }
        };
        status_line(&second, cols, row + 1, out);
    }
}

// one reversed line of segments, two spaces apart, cut to `cols`; a marked
// segment is drawn unreversed and bold
fn status_line(segments: &[(String, bool)], cols: u16, row: u16, out: &mut String) {
    let width = usize::from(cols);
    let _ = write!(out, "\x1b[{};1H\x1b[0;7m", usize::from(row) + 1);
    let mut used = 0;
    for (text, marked) in segments {
        let gap = if used == 0 { 1 } else { 2 };
        if used + gap >= width {
            break;
        }
        // a marked segment has a space either side
        let room = width - used - gap;
        let room = if *marked {
            room.saturating_sub(2)
        } else {
            room
        };
        if room == 0 {
            break;
        }
        let _ = write!(out, "{:gap$}", "");
        used += gap;
        let shown: String = text.chars().take(room).collect();
        used += shown.chars().count();
        if *marked {
            let _ = write!(out, "\x1b[27;1m {shown} \x1b[22;7m");
            used += 2;
        } else {
            out.push_str(&shown);
        }
    }
    let _ = write!(out, "{:pad$}\x1b[0m", "", pad = width.saturating_sub(used));
}

fn round_to(x: f64, step: f64) -> f64 {
    (x / step).round() * step
}

// a disorder moved by a tenth, kept in 0..=1 on tenths
fn step_amount(x: f32, by: isize) -> f32 {
    ((x + by as f32 * 0.1).clamp(0.0, 1.0) * 10.0).round() / 10.0
}

// the next value in `steps` above (by > 0) or below `x`, else the end
fn step_in(x: f64, steps: &[f64], by: isize) -> f64 {
    let eps = 1e-9;
    let found = if by > 0 {
        steps.iter().copied().find(|&v| v > x + eps)
    } else {
        steps.iter().rev().copied().find(|&v| v < x - eps)
    };
    found.unwrap_or(if by > 0 {
        steps[steps.len() - 1]
    } else {
        steps[0]
    })
}

// a length stepped in its own unit; `over` can reach 0
fn step_dur(d: Dur, by: isize, zero: bool) -> Dur {
    let steps: &[f64] = match d {
        Dur::Beats(_) => &BEAT_STEPS,
        Dur::Periods(_) => &PERIOD_STEPS,
    };
    let x = d.amount();
    if zero && by < 0 && x <= steps[0] {
        return d.with_amount(0.0);
    }
    d.with_amount(step_in(x, steps, by))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_step_in_their_unit_and_over_reaches_0() {
        assert_eq!(step_dur(Dur::Beats(1.0), 1, false), Dur::Beats(2.0));
        assert_eq!(step_dur(Dur::Periods(1.0), -1, false), Dur::Periods(0.5));
        assert_eq!(step_dur(Dur::Beats(0.25), -1, false), Dur::Beats(0.25));
        assert_eq!(step_dur(Dur::Beats(0.25), -1, true), Dur::Beats(0.0));
        assert_eq!(step_dur(Dur::Beats(0.0), 1, true), Dur::Beats(0.25));
        // an off-list value moves to its neighbor
        assert_eq!(step_dur(Dur::Beats(5.0), 1, false), Dur::Beats(6.0));
        assert_eq!(step_dur(Dur::Beats(5.0), -1, false), Dur::Beats(4.0));
    }

    fn set(setting: Setting, text: &str) -> (Result<Option<&'static str>, String>, Timing, Morph) {
        let mut timing = Timing::default();
        let mut morph = Morph::default();
        let result = setting.set(text, &mut timing, &mut morph);
        (result, timing, morph)
    }

    #[test]
    fn typed_values_set_any_value_the_setting_takes() {
        let (r, t, _) = set(Setting::Every, "3b");
        assert_eq!((r, t.every), (Ok(None), Dur::Beats(3.0)));
        let (_, t, _) = set(Setting::Every, " 0.75 ");
        assert_eq!(t.every, Dur::Periods(0.75));
        let (_, t, _) = set(Setting::Over, "0");
        assert_eq!(t.over_beats(), 0.0);
        let (_, t, _) = set(Setting::In, "7");
        assert_eq!(t.period, 7.0);
        let (_, _, m) = set(Setting::Pattern, "clock");
        assert_eq!(m.pattern, Pattern::Clock);
        let (_, _, m) = set(Setting::Curve, "exp");
        assert_eq!(m.curve, Curve::Exp);
        let (_, _, m) = set(Setting::Glitch, "0.35");
        assert_eq!(m.disorder.glitch, 0.35);
    }

    #[test]
    fn refused_values_say_why_and_change_nothing() {
        for (setting, text) in [
            (Setting::Every, "0"),
            (Setting::Every, "fast"),
            (Setting::Over, "-1b"),
            (Setting::In, "0"),
            (Setting::In, "four"),
            (Setting::Curve, "cubic"),
            (Setting::Pattern, ""),
            (Setting::Scatter, "1.5"),
            (Setting::Stutter, "x"),
        ] {
            let (r, t, m) = set(setting, text);
            assert!(r.is_err(), "{} = {text:?} went through", setting.name());
            assert_eq!((t, m), (Timing::default(), Morph::default()));
        }
        assert!(
            set(Setting::Curve, "cubic")
                .0
                .unwrap_err()
                .contains("linear, ease")
        );
    }

    #[test]
    fn a_long_over_is_capped_with_a_note() {
        let (r, t, _) = set(Setting::Over, "2");
        assert_eq!(r, Ok(Some("over capped at every")));
        assert_eq!(t.over, Dur::Periods(1.0));
    }

    #[test]
    fn amounts_step_by_tenths_within_0_and_1() {
        assert_eq!(step_amount(0.0, -1), 0.0);
        assert_eq!(step_amount(0.25, 1), 0.4);
        assert_eq!(step_amount(0.95, 1), 1.0);
    }

    #[test]
    fn the_status_line_fits_its_width() {
        let mut out = String::new();
        let segments = [("every 1".to_string(), true), ("x".repeat(100), false)];
        status_line(&segments, 30, 0, &mut out);
        let visible: String = out
            .split('\x1b')
            .map(|part| {
                part.trim_start_matches(|c: char| c == '[' || c.is_ascii_digit() || c == ';')
            })
            .map(|part| part.strip_prefix(['m', 'H']).unwrap_or(part))
            .collect();
        assert_eq!(visible.chars().count(), 30, "{visible:?}");
    }
}
