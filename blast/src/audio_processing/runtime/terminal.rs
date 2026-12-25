// The screen: prompt marker, input line, and the only path to stdout.
//
// Every line blast prints goes through `Term::print_line`, which clears the
// prompt, prints, and redraws it, all under one lock so lines from different
// threads never interleave. A later layout change (e.g. a split screen)
// touches only this file.
//
// Ctrl-V gives the window to the visuals (`visuals.rs`): the alternate screen,
// where the last row is the prompt. Lines printed meanwhile are kept for the
// way back; what the user must see shows above the prompt for a while.

use super::line_editor::{Key, LineEditor};
use crossterm::{
    cursor::MoveTo,
    event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    terminal::{Clear, ClearType, disable_raw_mode, enable_raw_mode, size},
};
use std::{
    collections::VecDeque,
    io::{self, Write},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

// the animated prompt marker
const MARKERS: [char; 7] = ['^', 'X', 'v', '>', 'X', '<', 'Z'];

struct Screen {
    editor: LineEditor,
    marker: usize,
    raw: bool,
    visuals: Option<Shown>,
    // the next `Shown::version`: the painter must see that the window is new
    version: u64,
    // for the panic hook, which can't lock the screen
    alternate: Arc<AtomicBool>,
}

// what the screen keeps while the visuals have the window
#[derive(Default)]
struct Shown {
    kept: VecDeque<String>,
    notice: Option<(Instant, String)>,
    // a `clear` was typed: the window is wiped on the way back
    wipe: bool,
    // counts what was drawn over, so the frame is written again
    version: u64,
}

// how long errors, warnings and completions show over the visuals
const NOTICE: Duration = Duration::from_secs(4);
// and how many rows they take at most
const NOTICE_ROWS: usize = 6;
// the lines kept for the way back
const KEPT: usize = 2000;

const ENTER_ALTERNATE: &str = "\x1b[?1049h\x1b[2J";
const LEAVE_ALTERNATE: &str = "\x1b[?1049l";

/// The part of `text` that is an error or a warning: from the first line that
/// says so.
fn notice_of(text: &str) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    let at = lines
        .iter()
        .position(|l| l.starts_with("Err") || l.starts_with("Warn") || starts_with_code(l))?;
    Some(lines[at..].join("\n"))
}

// `W101 …`, `1:7: E301 …` or `set.blast:12:7: W107 …`
fn starts_with_code(line: &str) -> bool {
    let is_code = |t: &str| {
        let b = t.as_bytes();
        matches!(b, [b'E' | b'W', d @ ..] if d.len() >= 3 && d[..3].iter().all(u8::is_ascii_digit))
    };
    let is_position = |t: &str| {
        let mut last = t.rsplit(':');
        let mut number = || (last.next()).is_some_and(|n| n.parse::<u32>().is_ok());
        number() && number()
    };
    is_code(line)
        || (line.split_once(": ")).is_some_and(|(at, rest)| is_position(at) && is_code(rest))
}

impl Shown {
    fn keep(&mut self, text: String) {
        if self.kept.len() == KEPT {
            self.kept.pop_front();
        }
        self.kept.push_back(text);
    }

    fn notify(&mut self, text: String) {
        self.notice = Some((Instant::now(), text));
        self.version += 1;
    }

    // the notice as rows of at most `width` characters
    fn rows(&self, width: usize) -> Vec<String> {
        let mut rows = Vec::new();
        for line in self.notice.iter().flat_map(|(_, t)| t.lines()) {
            let chars: Vec<char> = (line.chars())
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect();
            rows.extend(chars.chunks(width.max(1)).map(|c| c.iter().collect()));
        }
        rows.truncate(NOTICE_ROWS);
        rows
    }
}

impl Screen {
    fn new(raw: bool) -> Self {
        Screen {
            editor: LineEditor::new(),
            marker: 0,
            raw,
            visuals: None,
            version: 0,
            alternate: Arc::default(),
        }
    }

    fn marker_char(&self) -> char {
        MARKERS[self.marker]
    }

    fn tick(&mut self) {
        self.marker = (self.marker + 1) % MARKERS.len();
    }

    // the exact bytes `print_line` writes: clear the prompt line, `text` with
    // each '\n' as "\r\n" (raw mode doesn't translate), a final "\r\n", then
    // the prompt
    fn layout(text: &str, editor: &LineEditor, marker: char, width: usize) -> String {
        let mut out = String::from("\r\x1b[K");
        for line in text.split('\n') {
            out.push_str(line);
            out.push_str("\r\n");
        }
        out.push_str(&editor.render(marker, width));
        out
    }

    fn echo_text(marker: char, line: &str, continuation: bool) -> String {
        let dots = if continuation { ".." } else { "" };
        format!("{marker}{dots} {line}")
    }

    fn write(bytes: &str) {
        let mut out = io::stdout().lock();
        let _ = out.write_all(bytes.as_bytes());
        let _ = out.flush();
    }

    // the terminal's size, read on each redraw (80x24 if unknown)
    fn size() -> (u16, u16) {
        match size() {
            Ok((w, h)) if w > 0 && h > 0 => (w, h),
            _ => (80, 24),
        }
    }

    fn width() -> usize {
        Self::size().0.into()
    }

    // the prompt where it belongs: on the last row under the visuals
    fn prompt(&self, (cols, rows): (u16, u16)) -> String {
        let line = self.editor.render(self.marker_char(), cols.into());
        match self.visuals {
            Some(_) => format!("\x1b[{rows};1H{line}"),
            None => line,
        }
    }

    fn redraw(&self) {
        Self::write(&self.prompt(Self::size()));
    }

    // `text` above the prompt, or kept for later under the visuals
    fn put(&mut self, text: &str) {
        match &mut self.visuals {
            Some(shown) => {
                shown.keep(text.to_string());
                if let Some(notice) = notice_of(text) {
                    shown.notify(notice);
                }
            }
            None => {
                let out = Self::layout(text, &self.editor, self.marker_char(), Self::width());
                Self::write(&out);
            }
        }
    }

    // a frame of the visuals with what lies over it, for one write: the
    // terminal shows it whole, if it can
    fn frame(&self, frame: &str, size: (u16, u16)) -> String {
        let (cols, rows) = size;
        let mut out = String::with_capacity(frame.len() + 256);
        out.push_str("\x1b[?2026h\x1b[?25l");
        out.push_str(frame);
        let notice = (self.visuals.as_ref()).map_or_else(Vec::new, |s| s.rows(cols.into()));
        // the first rows are cut off if the window is that low
        let room = usize::from(rows.saturating_sub(1));
        let skip = notice.len().saturating_sub(room);
        let top = room - (notice.len() - skip);
        for (i, row) in notice[skip..].iter().enumerate() {
            out.push_str(&format!("\x1b[{};1H\x1b[0m\x1b[K{row}", top + i + 1));
        }
        out.push_str(&self.prompt(size));
        out.push_str("\x1b[?25h\x1b[?2026l");
        out
    }

    // takes the alternate screen or leaves it; the lines kept follow
    fn show_visuals(&mut self, on: bool) {
        if on == self.visuals.is_some() {
            return;
        }
        self.alternate.store(on, Ordering::Relaxed);
        if on {
            self.visuals = Some(Shown {
                version: self.version,
                ..Shown::default()
            });
            Self::write(ENTER_ALTERNATE);
            self.redraw();
            return;
        }
        let shown = self.visuals.take().unwrap_or_default();
        self.version = shown.version + 1;
        Self::write(LEAVE_ALTERNATE);
        if shown.wipe {
            self.wipe();
        }
        let kept: Vec<String> = shown.kept.into();
        if kept.is_empty() {
            self.redraw();
        } else {
            self.put(&kept.join("\n"));
        }
    }

    fn wipe(&self) {
        let mut out = io::stdout().lock();
        let _ = crossterm::queue!(
            out,
            Clear(ClearType::All),
            Clear(ClearType::Purge),
            MoveTo(0, 0)
        );
        let _ = out.write_all(self.prompt(Self::size()).as_bytes());
        let _ = out.flush();
    }

    fn restore(&mut self) {
        self.show_visuals(false);
        if self.raw {
            self.raw = false;
            Self::write("\r\x1b[K");
            let _ = disable_raw_mode();
        }
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.restore();
    }
}

/// The screen: prompt marker, input line, and the only path to stdout.
#[derive(Clone)]
pub struct Term {
    screen: Arc<Mutex<Screen>>,
}

impl Term {
    /// Enters raw mode (restored by `restore`, the panic hook, or drop of the last handle).
    pub fn enter() -> io::Result<Term> {
        enable_raw_mode()?;
        // a panic anywhere must give the terminal back before its message
        let screen = Screen::new(true);
        let alternate = Arc::clone(&screen.alternate);
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if alternate.swap(false, Ordering::Relaxed) {
                Screen::write(LEAVE_ALTERNATE);
            }
            let _ = disable_raw_mode();
            previous(info);
        }));
        Ok(Term {
            screen: Arc::new(Mutex::new(screen)),
        })
    }

    // a panic elsewhere must not stop output
    fn lock(&self) -> MutexGuard<'_, Screen> {
        self.screen.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Prints `text` (any number of lines) above the prompt, then redraws it.
    pub fn print_line(&self, text: &str) {
        self.lock().put(text);
    }

    /// The same, for something the user asked to see now (completions): it
    /// shows over the visuals too.
    pub fn print_now(&self, text: &str) {
        let mut screen = self.lock();
        match &mut screen.visuals {
            Some(shown) => shown.notify(text.to_string()),
            None => screen.put(text),
        }
    }

    /// The window's width and height in characters.
    pub fn size() -> (u16, u16) {
        Screen::size()
    }

    /// Gives the window to the visuals, all but the prompt, or takes it back
    /// and prints what came meanwhile.
    pub fn show_visuals(&self, on: bool) {
        self.lock().show_visuals(on);
    }

    /// What lies over the visuals, as a number that changes with it. Drops a
    /// notice whose time is up.
    pub fn overlay(&self) -> Option<u64> {
        let mut screen = self.lock();
        let shown = screen.visuals.as_mut()?;
        if (shown.notice.as_ref()).is_some_and(|(since, _)| since.elapsed() >= NOTICE) {
            shown.notice = None;
            shown.version += 1;
        }
        Some(shown.version)
    }

    /// Writes a frame, with the notice and the prompt. False if the visuals
    /// don't have the window.
    pub fn draw_frame(&self, frame: &str) -> bool {
        let screen = self.lock();
        if screen.visuals.is_none() {
            return false;
        }
        Screen::write(&screen.frame(frame, Screen::size()));
        true
    }

    /// Wipes the window (and its scrollback) and redraws the prompt.
    pub fn clear(&self) {
        let mut screen = self.lock();
        match &mut screen.visuals {
            Some(shown) => {
                shown.kept.clear();
                shown.wipe = true;
            }
            None => screen.wipe(),
        }
    }

    /// Prints `"{marker} {line}"` (`"{marker}.. {line}"` for a continuation
    /// line) above the prompt, with the marker the
    /// screen shows now (a sent line keeps the character it had at Enter).
    pub fn echo(&self, line: &str, continuation: bool) {
        let mut screen = self.lock();
        let text = Screen::echo_text(screen.marker_char(), line, continuation);
        match &mut screen.visuals {
            Some(shown) => shown.keep(text),
            None => screen.put(&text),
        }
    }

    /// Runs `f` on the line editor, then redraws.
    pub fn edit<R>(&self, f: impl FnOnce(&mut LineEditor) -> R) -> R {
        let mut screen = self.lock();
        let result = f(&mut screen.editor);
        screen.redraw();
        result
    }

    /// Advances the prompt marker and redraws (the redraw thread calls it).
    pub fn tick(&self) {
        let mut screen = self.lock();
        screen.tick();
        screen.redraw();
    }

    /// Clears the prompt and leaves raw mode. Idempotent.
    pub fn restore(&self) {
        self.lock().restore();
    }
}

// Ctrl and this give the window to the visuals; some terminals paste with it
const VISUALS_KEY: char = 'v';

/// One key, from a crossterm event (`None` for releases, repeats we ignore, and keys we don't bind).
pub fn key_from(event: &KeyEvent) -> Option<Key> {
    if event.kind != KeyEventKind::Press {
        return None;
    }
    let ctrl = event.modifiers.contains(KeyModifiers::CONTROL);
    let alt = event.modifiers.contains(KeyModifiers::ALT);
    match event.code {
        KeyCode::Char('c') if ctrl => Some(Key::Interrupt),
        KeyCode::Char(VISUALS_KEY) if ctrl => Some(Key::Visuals),
        KeyCode::Char('a') if ctrl => Some(Key::Home),
        KeyCode::Char('e') if ctrl => Some(Key::End),
        KeyCode::Char('w') if ctrl => Some(Key::KillWordBack),
        KeyCode::Char('k') if ctrl => Some(Key::KillToEnd),
        KeyCode::Char('u') if ctrl => Some(Key::KillToStart),
        KeyCode::Char('r') if ctrl => Some(Key::Search),
        KeyCode::Char('g') if ctrl => Some(Key::Cancel),
        KeyCode::Char('b') if alt && !ctrl => Some(Key::WordLeft),
        KeyCode::Char('f') if alt && !ctrl => Some(Key::WordRight),
        KeyCode::Char(c) if !ctrl && !alt => Some(Key::Char(c)),
        KeyCode::Enter => Some(Key::Enter),
        KeyCode::Backspace => Some(Key::Backspace),
        KeyCode::Delete => Some(Key::Delete),
        KeyCode::Home => Some(Key::Home),
        KeyCode::End => Some(Key::End),
        KeyCode::Left if ctrl || alt => Some(Key::WordLeft),
        KeyCode::Right if ctrl || alt => Some(Key::WordRight),
        KeyCode::Left => Some(Key::Left),
        KeyCode::Right => Some(Key::Right),
        KeyCode::Esc => Some(Key::Cancel),
        KeyCode::Tab => Some(Key::Tab),
        KeyCode::Up => Some(Key::Up),
        KeyCode::Down => Some(Key::Down),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    #[test]
    fn key_from_maps_bindings() {
        let none = KeyModifiers::NONE;
        let cases = [
            (KeyCode::Char('x'), none, Key::Char('x')),
            (KeyCode::Char('X'), KeyModifiers::SHIFT, Key::Char('X')),
            (KeyCode::Enter, none, Key::Enter),
            (KeyCode::Backspace, none, Key::Backspace),
            (KeyCode::Delete, none, Key::Delete),
            (KeyCode::Home, none, Key::Home),
            (KeyCode::End, none, Key::End),
            (KeyCode::Left, none, Key::Left),
            (KeyCode::Right, none, Key::Right),
            (KeyCode::Up, none, Key::Up),
            (KeyCode::Down, none, Key::Down),
            (KeyCode::Char('c'), KeyModifiers::CONTROL, Key::Interrupt),
            (KeyCode::Char('a'), KeyModifiers::CONTROL, Key::Home),
            (KeyCode::Char('e'), KeyModifiers::CONTROL, Key::End),
        ];
        for (code, modifiers, key) in cases {
            assert_eq!(key_from(&press(code, modifiers)), Some(key), "{code:?}");
        }
    }

    #[test]
    fn key_from_maps_word_and_search_keys() {
        let (none, ctrl, alt) = (KeyModifiers::NONE, KeyModifiers::CONTROL, KeyModifiers::ALT);
        let cases = [
            (KeyCode::Left, ctrl, Key::WordLeft),
            (KeyCode::Left, alt, Key::WordLeft),
            (KeyCode::Char('b'), alt, Key::WordLeft),
            (KeyCode::Right, ctrl, Key::WordRight),
            (KeyCode::Right, alt, Key::WordRight),
            (KeyCode::Right, ctrl | alt, Key::WordRight),
            (KeyCode::Char('f'), alt, Key::WordRight),
            (KeyCode::Char('w'), ctrl, Key::KillWordBack),
            (KeyCode::Char('k'), ctrl, Key::KillToEnd),
            (KeyCode::Char('u'), ctrl, Key::KillToStart),
            (KeyCode::Char('r'), ctrl, Key::Search),
            (KeyCode::Esc, none, Key::Cancel),
            (KeyCode::Tab, none, Key::Tab),
            (KeyCode::Char('g'), ctrl, Key::Cancel),
            (KeyCode::Left, none, Key::Left),
            (KeyCode::Right, none, Key::Right),
            (KeyCode::Char('b'), none, Key::Char('b')),
        ];
        for (code, modifiers, key) in cases {
            assert_eq!(
                key_from(&press(code, modifiers)),
                Some(key),
                "{code:?} {modifiers:?}"
            );
        }
    }

    #[test]
    fn key_from_ignores_release_and_unbound() {
        let mut release = press(KeyCode::Char('x'), KeyModifiers::NONE);
        release.kind = KeyEventKind::Release;
        assert_eq!(key_from(&release), None);
        assert_eq!(key_from(&press(KeyCode::F(5), KeyModifiers::NONE)), None);
        assert_eq!(
            key_from(&press(KeyCode::Char('x'), KeyModifiers::ALT)),
            None
        );
        assert_eq!(key_from(&press(KeyCode::BackTab, KeyModifiers::NONE)), None);
        assert_eq!(
            key_from(&press(KeyCode::Char('d'), KeyModifiers::CONTROL)),
            None
        );
    }

    #[test]
    fn print_line_layout() {
        let mut editor = LineEditor::new();
        editor.set("hi".to_string());
        assert_eq!(
            Screen::layout("a\nb", &editor, '>', 80),
            format!("\r\x1b[Ka\r\nb\r\n{}", editor.render('>', 80))
        );
    }

    #[test]
    fn echo_uses_current_marker() {
        let mut screen = Screen::new(false);
        screen.tick();
        screen.tick();
        let text = Screen::echo_text(screen.marker_char(), "start a", false);
        assert_eq!(text, format!("{} start a", screen.marker_char()));
        let out = Screen::layout(&text, &screen.editor, screen.marker_char(), 80);
        assert!(out.starts_with(&format!("\r\x1b[K{} start a\r\n", 'v')));
    }

    #[test]
    fn echo_of_a_continuation_line_has_the_dots() {
        assert_eq!(Screen::echo_text('v', "gain 1", true), "v.. gain 1");
        assert_eq!(Screen::echo_text('v', "kick {", false), "v kick {");
    }

    #[test]
    fn marker_cycles() {
        let mut screen = Screen::new(false);
        let first = screen.marker_char();
        let mut seen = Vec::new();
        for _ in 0..MARKERS.len() {
            screen.tick();
            seen.push(screen.marker_char());
        }
        assert_eq!(screen.marker_char(), first);
        assert_eq!(seen, vec!['X', 'v', '>', 'X', '<', 'Z', '^']);
    }

    // ---- the visuals (VISa) ----

    #[test]
    fn vis_key_is_ctrl_v() {
        let ctrl = press(KeyCode::Char('v'), KeyModifiers::CONTROL);
        assert_eq!(key_from(&ctrl), Some(Key::Visuals));
        let plain = press(KeyCode::Char('v'), KeyModifiers::NONE);
        assert_eq!(key_from(&plain), Some(Key::Char('v')));
    }

    /// A window that takes the bytes of a frame as a terminal does. It fails
    /// on anything that would scroll, wrap or isn't understood.
    struct Window {
        cells: Vec<Vec<char>>,
        row: usize,
        col: usize,
    }

    impl Window {
        fn new(cols: u16, rows: u16) -> Window {
            Window {
                cells: vec![vec![' '; usize::from(cols)]; usize::from(rows)],
                row: 0,
                col: 0,
            }
        }

        fn feed(&mut self, bytes: &str) {
            let (rows, cols) = (self.cells.len(), self.cells[0].len());
            let mut it = bytes.chars();
            while let Some(c) = it.next() {
                match c {
                    '\r' => self.col = 0,
                    '\n' => {
                        assert!(self.row + 1 < rows, "scrolls: {bytes:?}");
                        self.row += 1;
                    }
                    '\x1b' => {
                        assert_eq!(it.next(), Some('['), "{bytes:?}");
                        let mut args = String::new();
                        let end = loop {
                            let c = it.next().expect("a whole sequence");
                            if c.is_ascii_alphabetic() {
                                break c;
                            }
                            args.push(c);
                        };
                        let mut nums = args.split(';').map(|n| n.parse().unwrap_or(0));
                        let first: usize = nums.next().unwrap_or(0);
                        let second: usize = nums.next().unwrap_or(0);
                        match end {
                            'H' => {
                                self.row = first.max(1) - 1;
                                self.col = second.max(1) - 1;
                                assert!(self.row < rows && self.col < cols, "{bytes:?}");
                            }
                            'G' => self.col = first.max(1) - 1,
                            'C' => self.col += first.max(1),
                            'D' => self.col = self.col.saturating_sub(first.max(1)),
                            'K' => {
                                let from = if first == 2 { 0 } else { self.col.min(cols) };
                                self.cells[self.row][from..].fill(' ');
                            }
                            'J' => {
                                assert_eq!(first, 2, "{bytes:?}");
                                self.cells.iter_mut().for_each(|r| r.fill(' '));
                            }
                            // colors, and showing or hiding the cursor
                            'm' | 'h' | 'l' => {}
                            other => panic!("ESC[{args}{other} in {bytes:?}"),
                        }
                    }
                    c => {
                        assert!(!c.is_control(), "{c:?} in {bytes:?}");
                        assert!(self.col < cols, "over the width: {bytes:?}");
                        self.cells[self.row][self.col] = c;
                        self.col += 1;
                    }
                }
            }
        }

        fn lines(&self) -> Vec<String> {
            let line = |r: &Vec<char>| r.iter().collect::<String>();
            self.cells.iter().map(line).collect()
        }
    }

    /// The window after a frame of `screen` over a picture of dots.
    fn drawn(screen: &Screen, cols: u16, rows: u16) -> Vec<String> {
        let dots = vec![".".repeat(usize::from(cols)); usize::from(rows) - 1];
        let picture = format!("\x1b[H{}", dots.join("\r\n"));
        let mut window = Window::new(cols, rows);
        // the second frame goes over the first
        for _ in 0..2 {
            window.feed(&screen.frame(&picture, (cols, rows)));
        }
        window.lines()
    }

    /// A screen under the visuals. A `Screen` dropped with them up gives the
    /// window back and prints what it kept: not into the tests' output.
    struct Covered(Screen);

    impl std::ops::Deref for Covered {
        type Target = Screen;
        fn deref(&self) -> &Screen {
            &self.0
        }
    }

    impl std::ops::DerefMut for Covered {
        fn deref_mut(&mut self) -> &mut Screen {
            &mut self.0
        }
    }

    impl Drop for Covered {
        fn drop(&mut self) {
            self.0.visuals = None;
        }
    }

    /// The visuals up, and `typed` at the prompt.
    fn with_visuals(typed: &str) -> Covered {
        let mut screen = Screen::new(false);
        screen.editor.set(typed.to_string());
        screen.visuals = Some(Shown::default());
        Covered(screen)
    }

    /// The rows between the picture and the prompt, which must be right
    /// above it, the picture whole above them, the prompt whole below.
    fn notice_rows(screen: &Screen, cols: u16, rows: u16) -> Vec<String> {
        let mut lines = drawn(screen, cols, rows);
        let at = format!("{cols}x{rows}: {lines:?}");
        let prompt = lines.pop().unwrap();
        let start = format!("{} hi", screen.marker_char());
        assert!(prompt.starts_with(&start), "the prompt, {at}");
        let dots = ".".repeat(usize::from(cols));
        let picture = lines.iter().take_while(|l| **l == dots).count();
        let notice = lines.split_off(picture);
        assert!(notice.iter().all(|l| *l != dots), "a gap, {at}");
        notice
    }

    fn squeezed(text: &str) -> String {
        text.chars().filter(|c| !c.is_whitespace()).collect()
    }

    const LONG: &str = "Err: 1:7: E301 unknown name 'gnolfix' and then quite a few more words \
        that surely need several rows of a narrow window to be read by anybody";

    #[test]
    fn vis_frame_is_the_picture_and_the_prompt_on_the_last_row() {
        let screen = with_visuals("hi");
        for (cols, rows) in [(80, 24), (20, 3), (12, 2), (12, 1)] {
            assert!(notice_rows(&screen, cols, rows).is_empty());
            assert_eq!(drawn(&screen, cols, rows).len(), usize::from(rows));
            // the prompt alone goes to the same place
            let mut window = Window::new(cols, rows);
            window.feed(&screen.prompt((cols, rows)));
            let last = window.lines().pop().unwrap();
            assert_eq!(Some(last), drawn(&screen, cols, rows).pop());
        }
        // a line longer than the window stays on its row
        let long = with_visuals(&"start kick and ".repeat(20));
        for (cols, rows) in [(40, 10), (12, 2), (12, 1)] {
            let lines = drawn(&long, cols, rows);
            assert!(lines.last().unwrap().starts_with(long.marker_char()));
            let dots = ".".repeat(usize::from(cols));
            assert!(lines[..lines.len() - 1].iter().all(|l| *l == dots));
        }
    }

    // each text as the REPL prints it, and the line of it to be read
    fn assert_noticed(cases: &[(&str, &str)]) {
        for (text, said) in cases {
            assert!(notice_of(text).is_some(), "no notice of {text:?}");
            let mut screen = with_visuals("hi");
            screen.put(text);
            let shown = notice_rows(&screen, 60, 20).concat();
            assert!(
                squeezed(&shown).contains(&squeezed(said)),
                "{text}: {shown}"
            );
        }
    }

    #[test]
    fn vis_errors_show_above_the_prompt() {
        assert_noticed(&[
            (
                "Err: 1:7: E301 unknown name 'gnolfix'",
                "E301 unknown name 'gnolfix'",
            ),
            (
                "Err: set.blast:12:7: E410 that can't wait",
                "E410 that can't wait",
            ),
            ("Err: 1:1: E301 one\n1:9: E302 two", "E302 two"),
            ("Err: Command queue full", "Command queue full"),
        ]);
    }

    #[test]
    fn vis_warnings_show_above_the_prompt() {
        assert_noticed(&[
            ("Warn: 3 xruns so far", "3 xruns so far"),
            (
                "W105 thenif: the glide was cut short",
                "W105 thenif: the glide was cut short",
            ),
            ("ok\nW103 the line is dropped", "W103 the line is dropped"),
        ]);
    }

    // a typed line's warnings say where they are, and so do a script's
    #[test]
    fn vis_warnings_with_a_position_show_above_the_prompt() {
        assert_noticed(&[
            (
                "1:1: W101 'kick' is already as stated",
                "W101 'kick' is already as stated",
            ),
            ("set.blast:12:7: W107 skipped", "W107 skipped"),
            (
                "clock c 120b\nvoice kick from \"kick\" on c\n1:9: W101 'c' is as stated",
                "W101 'c' is as stated",
            ),
        ]);
    }

    #[test]
    fn vis_ordinary_output_is_kept_and_not_shown() {
        for text in [
            "",
            "ok",
            "# nothing here yet",
            "rescan: 2 new (a, b)",
            "audio: no new files",
            "clock c 120b\nvoice kick from \"kick\" on c gain=0.5",
            // names that look like codes
            "voice E301 from \"W103\"",
            "track \"W101 loop\" from \"E3/E404 take.wav\"",
            "loop=  loopend=  loopstart=",
        ] {
            assert_eq!(notice_of(text), None, "{text}");
            let mut screen = with_visuals("hi");
            screen.put(text);
            assert!(notice_rows(&screen, 60, 20).is_empty(), "{text}");
        }
    }

    #[test]
    fn vis_a_long_notice_stays_between_the_picture_and_the_prompt() {
        for text in [
            LONG.to_string(),
            // no space to break at
            format!("Err: 1:1: E301 unknown name '{}'", "x".repeat(500)),
            // many of them at once
            format!("{LONG}\n").repeat(20),
        ] {
            let mut screen = with_visuals("hi");
            screen.put(&text);
            for cols in [8, 12, 20, 40, 80, 200] {
                for rows in [1, 2, 3, 4, 10, 24] {
                    let notice = notice_rows(&screen, cols, rows);
                    assert!(notice.len() < usize::from(rows));
                    // on two rows and more there is something to read
                    assert_eq!(notice.is_empty(), rows == 1, "{cols}x{rows}");
                }
            }
            let shown = screen.visuals.as_ref().unwrap();
            for width in 1..=100 {
                for row in shown.rows(width) {
                    assert!(row.chars().count() <= width, "{width}: {row:?}");
                }
            }
        }
        // where there is room for all of it, all of it is there
        let mut screen = with_visuals("hi");
        screen.put(LONG);
        let shown = notice_rows(&screen, 60, 24).concat();
        assert!(squeezed(&shown).contains(&squeezed(LONG)), "{shown}");
    }

    #[test]
    fn vis_a_notice_cannot_control_the_terminal() {
        let mut screen = with_visuals("hi");
        // the window fails on a control character it is given
        screen.put("Err: 1:1: E301 unknown name '\x1b[2J\x1b[1;1Hboo\t\r\x07\x08\x7f\u{9b}2Jend'");
        for (cols, rows) in [(80, 24), (12, 5), (12, 2)] {
            assert!(!notice_rows(&screen, cols, rows).is_empty());
        }
        let shown = notice_rows(&screen, 80, 24).concat();
        assert!(shown.contains("boo") && shown.contains("end"), "{shown}");
    }

    // (`overlay`, asked before every frame, is what ends a notice)
    #[test]
    fn vis_a_notice_goes_after_four_seconds() {
        let term = Term {
            screen: Arc::new(Mutex::new(Screen::new(false))),
        };
        assert_eq!(term.overlay(), None);
        term.lock().editor.set("hi".to_string());
        term.lock().visuals = Some(Shown::default());
        let shown = || notice_rows(&term.lock(), 60, 20).concat();
        // the clock is turned back instead of waited for
        let older = |secs: u64| {
            let mut screen = term.lock();
            let notice = &mut screen.visuals.as_mut().unwrap().notice;
            if let Some((at, _)) = notice {
                *at -= Duration::from_secs(secs);
            }
        };
        let empty = term.overlay();
        term.lock().put(LONG);
        let first = term.overlay();
        assert_ne!(first, empty, "a new notice is drawn");
        older(3);
        assert_eq!(term.overlay(), first, "nothing new to draw");
        assert!(shown().contains("E301"));
        older(2);
        assert_ne!(term.overlay(), first, "it is taken off");
        assert_eq!(shown(), "");
        // the next one shows again; output doesn't end it, a later one does
        term.lock().put("Err: 1:1: E301 first");
        term.lock().put("ordinary output");
        term.overlay();
        assert!(shown().contains("first"));
        older(3);
        term.lock().put("Err: 1:1: E302 second");
        older(3);
        term.overlay();
        assert!(shown().contains("second"));
        term.lock().visuals = None;
    }

    #[test]
    fn vis_what_is_printed_meanwhile_is_kept_in_order() {
        let mut screen = with_visuals("hi");
        let texts = [
            "one",
            "two\nthree",
            "Err: 1:1: E301 four",
            "one",
            "W105 five",
        ];
        for text in texts {
            screen.put(text);
        }
        let kept = |s: &Screen| {
            let kept = &s.visuals.as_ref().unwrap().kept;
            kept.iter().cloned().collect::<Vec<_>>().join("\n")
        };
        assert_eq!(kept(&screen), texts.join("\n"));
        // a frame takes none of it away
        drawn(&screen, 40, 10);
        assert_eq!(kept(&screen), texts.join("\n"));
        // far too much: the newest stay, in order
        let mut screen = with_visuals("hi");
        for i in 0..KEPT + 500 {
            screen.put(&format!("{i}"));
        }
        let text = kept(&screen);
        let got: Vec<usize> = text.lines().map(|l| l.parse().unwrap()).collect();
        assert!(got.len() <= KEPT && got.len() > KEPT / 2, "{}", got.len());
        assert_eq!(got.last(), Some(&(KEPT + 499)));
        assert!(got.windows(2).all(|w| w[1] == w[0] + 1));
    }

    // the painter writes a frame only when `overlay` answers something new,
    // and the window it comes back to is empty
    #[test]
    fn vis_shown_again_is_drawn_again() {
        let term = Term {
            screen: Arc::new(Mutex::new(Screen::new(false))),
        };
        let mut seen = Vec::new();
        for notices in [0, 0, 1, 2, 0, 0] {
            assert_eq!(term.overlay(), None);
            term.show_visuals(true);
            let now = term.overlay().expect("the visuals are up");
            assert!(!seen.contains(&now), "{now} again: {seen:?}");
            seen.push(now);
            assert_eq!(term.overlay(), Some(now), "nothing new to draw");
            // showing what is shown changes nothing
            term.show_visuals(true);
            assert_eq!(term.overlay(), Some(now));
            for i in 0..notices {
                term.lock().put(&format!("Err: 1:1: E301 no {i}"));
                let now = term.overlay().unwrap();
                assert!(!seen.contains(&now), "{now} again: {seen:?}");
                seen.push(now);
            }
            term.show_visuals(false);
        }
    }
}
