//! Draws the vis that shows (VIS), only while Ctrl-V has the visuals on.
//!
//! The REPL keeps count of the images each vis has gone through (`Phases`) and
//! tells what shows (`Scene`); a thread of its own decodes and draws it, on the
//! beat that is heard. Both read the clocks from `ClockFeed`; the audio thread
//! waits for neither.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use descant_vis::picture::Picture;
use descant_vis::render::{Look, Mode};
use descant_vis::show::{Count, Frame, Show};
use descant_vis::stage::{Area, Stage};

use super::audio::StreamStatus;
use super::terminal::Term;
use crate::audio_processing::commands::reprs::EngineState;
use crate::audio_processing::commands::{TempoId, VisId, VisMode, VisPlay, VisRepr};
use crate::audio_processing::engine::feed::{Beat, ClockFeed};

// 30 frames a second
const FRAME: Duration = Duration::from_millis(33);

// images are kept no larger than a terminal can show: a folder of photos
// would take gigabytes
const LARGEST: usize = 640;

// how many of a collection are kept, how many are decoded before they are
// needed, and how many are asked for at once
const KEPT: usize = 64;
const EARLY: usize = 16;
const ASKED: usize = 2;

// the engine has run a line by so many passes of the REPL
const SETTLE: u32 = 10;

/// Where a clock is; `None` while the audio thread hasn't told.
type Clocks<'a> = &'a dyn Fn(TempoId) -> Option<Beat>;

// ---- what shows ----

/// A vis on the screen or under another, and how far it has come.
#[derive(Clone, Debug, PartialEq)]
struct Phase {
    id: VisId,
    rank: u64,
    files: Arc<[PathBuf]>,
    tempo: TempoId,
    // of `tempo`, when last seen
    epoch: Option<u32>,
    // the morph's timing and look; none: a still picture
    show: Option<Show>,
    count: Count,
    paused: bool,
    // the engine's beat at the last pass, should the clock be gone by the next
    last: f64,
    // passes in which its clock may still be on its way
    settling: u32,
}

/// The show a vis is; `None` without a morph.
fn show_of(v: &VisRepr) -> Option<Show> {
    let m = v.morph?;
    Show::new(v.files.len(), m.timing(v.period), m.look).ok()
}

impl Phase {
    fn start(v: &VisRepr, beat: Option<Beat>) -> Phase {
        Phase {
            id: v.id,
            rank: v.rank(),
            files: Arc::clone(&v.files),
            tempo: v.tempo,
            epoch: beat.map(|b| b.epoch),
            show: show_of(v),
            count: Count::start(beat.map_or(0.0, |b| b.ahead)),
            paused: v.play == VisPlay::Paused,
            last: beat.map_or(0.0, |b| b.ahead),
            settling: 0,
        }
    }

    // follows what became of `v` since the last pass
    fn pass(&mut self, v: &VisRepr, clocks: Clocks) {
        let beat = clocks(self.tempo);
        // its clock was stopped or started: from the top. Just after a move
        // it is the line that moved it that started the clock (or made it
        // anew), and what shows stays
        self.settling = self.settling.saturating_sub(1);
        if let (Some(b), Some(epoch)) = (beat, self.epoch)
            && b.epoch != epoch
        {
            self.count = match &self.show {
                _ if self.settling == 0 => Count::start(0.0),
                Some(show) if !self.paused => show.recount(&self.count, self.last, b.ahead),
                _ => self.count.moved(b.ahead),
            };
        }
        // the first word of its clock
        if let (Some(b), None) = (beat, self.epoch) {
            self.count = self.count.moved(b.ahead);
        }
        self.epoch = beat.map(|b| b.epoch).or(self.epoch);
        self.last = beat.map_or(self.last, |b| b.ahead);

        let paused = v.play == VisPlay::Paused;
        let show = show_of(v);
        if v.tempo == self.tempo && show == self.show && paused == self.paused {
            return;
        }
        // what shows now goes on under the new terms
        let now = self.last;
        let at = if self.paused { self.count.from() } else { now };
        if let Some(old) = &self.show {
            self.count = old.recount(&self.count, at, now);
        }
        if show.is_none() {
            self.count = self.count.settled();
        }
        let mut from = now;
        if v.tempo != self.tempo {
            let there = clocks(v.tempo);
            self.tempo = v.tempo;
            self.epoch = there.map(|b| b.epoch);
            from = there.map_or(0.0, |b| b.ahead);
            self.last = from;
            self.settling = SETTLE;
        }
        self.count = self.count.moved(from);
        self.show = show;
        self.paused = paused;
    }
}

/// Every vis that plays or is paused; those under another go on too.
#[derive(Default)]
struct Phases {
    list: Vec<Phase>,
}

impl Phases {
    /// Follows what the statements since the last pass did.
    fn pass(&mut self, es: &EngineState, clocks: Clocks) {
        let on = |v: &&VisRepr| v.play != VisPlay::Stopped;
        self.list
            .retain(|p| es.vis_list().iter().filter(on).any(|v| v.is(p.id)));
        for v in es.vis_list().iter().filter(on) {
            match self.list.iter_mut().find(|p| v.is(p.id)) {
                Some(p) if p.rank == v.rank() && p.files == v.files => {
                    p.id = v.id;
                    p.pass(v, clocks);
                }
                // started again, or other images
                Some(p) => *p = Phase::start(v, clocks(v.tempo)),
                None => self.list.push(Phase::start(v, clocks(v.tempo))),
            }
        }
    }

    /// The vis that shows.
    fn scene(&self, es: &EngineState) -> Option<Scene> {
        let v = es.vis_shown()?;
        let phase = self.list.iter().find(|p| p.id == v.id)?;
        Some(Scene {
            phase: phase.clone(),
            mode: v.mode,
            color: v.color,
        })
    }
}

/// What of a vis is seen.
#[derive(Clone, Debug, PartialEq)]
struct Scene {
    phase: Phase,
    mode: VisMode,
    color: bool,
}

impl Scene {
    fn look(&self) -> Look {
        Look {
            mode: match self.mode {
                VisMode::Half => Mode::Half,
                VisMode::Ascii => Mode::Ascii,
            },
            color: self.color,
            ..Look::default()
        }
    }

    /// Which picture is seen now, or which two. `None`: the last one stays.
    fn frame(&self, clocks: Clocks) -> Option<Frame> {
        let Phase {
            show, count, files, ..
        } = &self.phase;
        let Some(show) = show else {
            return Some(Frame::Still {
                picture: count.picture(files.len()),
            });
        };
        if self.phase.paused {
            return Some(show.frame(count, count.from()));
        }
        let Some(epoch) = self.phase.epoch else {
            return Some(show.frame(count, count.from()));
        };
        // (a clock just restarted: the REPL says in a moment what that means)
        let beat = clocks(self.phase.tempo).filter(|b| b.epoch == epoch)?;
        Some(show.frame(count, beat.heard))
    }
}

// ---- the REPL's end ----

#[derive(Default)]
struct Want {
    scene: Option<Scene>,
    on: bool,
}

#[derive(Default)]
struct Shared {
    want: Mutex<Want>,
    turned_on: Condvar,
}

impl Shared {
    // a panic elsewhere must not stop the REPL
    fn lock(&self) -> MutexGuard<'_, Want> {
        self.want.lock().unwrap_or_else(|e| e.into_inner())
    }
}

// where the clocks are, and how late the output is heard
#[derive(Clone)]
struct Now {
    feed: Arc<ClockFeed>,
    status: Arc<StreamStatus>,
}

impl Now {
    fn read(&self, t: TempoId) -> Option<Beat> {
        let latency = Duration::from_micros(u64::from(self.status.latency_us()));
        self.feed.read(t, Instant::now(), latency)
    }
}

/// The REPL's end.
pub struct Visuals {
    shared: Arc<Shared>,
    term: Term,
    now: Now,
    phases: Phases,
}

impl Visuals {
    /// Starts the thread that draws on `term`.
    pub fn new(term: Term, feed: Arc<ClockFeed>, status: Arc<StreamStatus>) -> Visuals {
        let shared = Arc::new(Shared::default());
        let now = Now { feed, status };
        let painter = Painter {
            shared: Arc::clone(&shared),
            term: term.clone(),
            now: now.clone(),
            heard: None,
            last: None,
            files: None,
            stage: Stage::empty(0, Look::default()),
            loader: Loader::default(),
            warned: HashSet::new(),
        };
        std::thread::spawn(move || painter.run());
        Visuals {
            shared,
            term,
            now,
            phases: Phases::default(),
        }
    }

    /// Ctrl-V: the visuals take the window, or give it back.
    pub fn toggle(&self) {
        let mut want = self.shared.lock();
        want.on = !want.on;
        self.term.show_visuals(want.on);
        self.shared.turned_on.notify_all();
    }

    /// Follows the session; called on every pass of the REPL.
    pub fn show(&mut self, es: &EngineState) {
        let now = &self.now;
        self.phases.pass(es, &|t| now.read(t));
        let scene = self.phases.scene(es);
        let mut want = self.shared.lock();
        if want.scene != scene {
            want.scene = scene;
        }
    }
}

// ---- the drawing thread ----

struct Painter {
    shared: Arc<Shared>,
    term: Term,
    now: Now,
    // the last beat drawn, and its clock: no picture goes back, however the
    // callbacks fall
    heard: Option<(TempoId, Beat)>,
    // the last frame of `files`
    last: Option<Frame>,
    // what `stage` is for
    files: Option<Arc<[PathBuf]>>,
    stage: Stage,
    loader: Loader,
    // the files that couldn't be decoded: said once
    warned: HashSet<PathBuf>,
}

// has the images of a collection decoded, on a thread of its own that ends
// with it
#[derive(Default)]
struct Loader {
    ends: Option<Decoder>,
    asked: Vec<usize>,
    bad: Vec<bool>,
    // in the stage, oldest first
    kept: Vec<usize>,
    // the last to come that was wanted when it was asked for
    late: Option<usize>,
}

// what a frame is made of: the same again needn't be written
#[derive(Clone, PartialEq)]
struct Drawn {
    // as `Scene::look`
    look: Option<(VisMode, bool)>,
    files: Option<Arc<[PathBuf]>>,
    frame: Option<Frame>,
    size: (u16, u16),
    overlay: Option<u64>,
}

impl Painter {
    fn run(mut self) {
        let mut drawn: Option<Drawn> = None;
        loop {
            let scene = {
                let mut want = self.shared.lock();
                while !want.on {
                    want = (self.shared.turned_on.wait(want)).unwrap_or_else(|e| e.into_inner());
                }
                want.scene.clone()
            };
            let mut took = Duration::ZERO;
            self.load(scene.as_ref());
            // one that can't be told now: the last one stays
            self.last = scene.as_ref().and_then(|s| self.frame(s)).or(self.last);
            // (nor does the picture of the vis before go until there is one)
            if scene.is_none() || self.last.is_some() || self.loader.hopeless() {
                let frame = self.last;
                let next = Drawn {
                    look: scene.as_ref().map(|s| (s.mode, s.color)),
                    files: self.files.clone(),
                    frame,
                    size: Term::size(),
                    overlay: self.term.overlay(),
                };
                if drawn.as_ref() != Some(&next) {
                    self.stage.look = scene.as_ref().map_or_else(Look::default, Scene::look);
                    let text = self.draw(frame.as_ref(), next.size);
                    let started = Instant::now();
                    if self.term.draw_frame(&text) {
                        drawn = Some(next);
                    }
                    took = started.elapsed();
                }
            }
            // a slow terminal gets as long to itself as the frame took
            std::thread::sleep(took.max(FRAME));
        }
    }

    // the beat to draw, never one before the last
    fn beat(&mut self, t: TempoId) -> Option<Beat> {
        let mut beat = self.now.read(t)?;
        if let Some((of, last)) = self.heard
            && of == t
            && last.epoch == beat.epoch
        {
            beat.heard = beat.heard.max(last.heard);
        }
        self.heard = Some((t, beat));
        Some(beat)
    }

    // the frame, of the images there are; asks for those it lacks
    fn frame(&mut self, scene: &Scene) -> Option<Frame> {
        let beat = self.beat(scene.phase.tempo);
        let frame = scene.frame(&|_| beat)?;
        let (from, to) = match frame {
            Frame::Still { picture } => (picture, picture),
            Frame::Morph { from, to, .. } => (from, to),
        };
        let (from, to) = (self.loader.instead(from), self.loader.instead(to));
        let moves = scene.phase.show.is_some() && !scene.phase.paused;
        self.ask(from, to, if moves { EARLY } else { 0 });
        let there = match (self.stage.has(from), self.stage.has(to), frame) {
            (true, true, Frame::Morph { morph, at, .. }) => Some(Frame::Morph {
                from,
                to,
                morph,
                at,
            }),
            (_, true, _) => Some(Frame::Still { picture: to }),
            (true, false, _) => Some(Frame::Still { picture: from }),
            (false, false, _) => None,
        };
        if there.is_some() {
            self.loader.late = None;
            return there;
        }
        // decoding is behind: the last that came
        let late = self.loader.late.filter(|&l| self.stage.has(l));
        late.map(|picture| Frame::Still { picture })
    }

    // has `from` and `to` decoded, then the `early` ones after them
    fn ask(&mut self, from: usize, to: usize, early: usize) {
        let n = self.loader.bad.len();
        let next = [from, to].into_iter().chain((1..=early).map(|k| to + k));
        for at in next.map(|at| at % n.max(1)) {
            let l = &mut self.loader;
            let Some((ask, _)) = &l.ends else { return };
            if l.asked.len() >= ASKED {
                return;
            }
            let new = at < n && !l.bad[at] && !l.asked.contains(&at) && !self.stage.has(at);
            if new && ask.send(at).is_ok() {
                l.asked.push(at);
            }
        }
    }

    // the window but for its last row, the prompt's
    fn draw(&mut self, frame: Option<&Frame>, (cols, rows): (u16, u16)) -> String {
        let area = Area {
            row: 0,
            col: 0,
            cols,
            rows: rows.saturating_sub(1),
        };
        let mut out = String::new();
        // (a stage without the picture draws black)
        let black = Frame::Still {
            picture: usize::MAX,
        };
        self.stage
            .draw_frame(frame.unwrap_or(&black), area, &mut out);
        out
    }

    // Turns to the images of `scene`, and takes those that were decoded.
    fn load(&mut self, scene: Option<&Scene>) {
        let files = scene.map(|s| &s.phase.files);
        if self.files.as_ref() != files {
            self.files = files.cloned();
            self.last = None;
            let n = files.map_or(0, |f| f.len());
            self.stage = Stage::empty(n, Look::default());
            self.loader = Loader {
                ends: files.map(|f| decoder(Arc::clone(f))),
                bad: vec![false; n],
                ..Loader::default()
            };
        }
        while let Some((_, rx)) = &self.loader.ends
            && let Ok((at, picture)) = rx.try_recv()
        {
            self.loader.asked.retain(|&a| a != at);
            match picture {
                Ok(p) => {
                    self.make_room(at);
                    self.stage.put(at, p);
                    self.loader.kept.push(at);
                    self.loader.late = Some(at);
                }
                Err(e) => {
                    self.loader.bad[at] = true;
                    let path = self.files.as_ref().map(|f| f[at].clone());
                    if let Some(path) = path
                        && self.warned.insert(path.clone())
                    {
                        self.term
                            .print_line(&format!("Warn: could not show '{}': {e}", path.display()));
                    }
                }
            }
        }
    }

    // drops the image that comes round last after `at`, but none that shows
    fn make_room(&mut self, at: usize) {
        let n = self.loader.bad.len();
        if self.loader.kept.len() < KEPT {
            return;
        }
        let shows = |k: usize| match self.last {
            Some(Frame::Still { picture }) => picture == k,
            Some(Frame::Morph { from, to, .. }) => from == k || to == k,
            None => false,
        };
        let kept = &self.loader.kept;
        // (the images asked for early are just before `at`)
        let round = |k: usize| (k + n - at % n + EARLY) % n;
        let far = (0..kept.len())
            .filter(|&i| !shows(kept[i]))
            .max_by_key(|&i| round(kept[i]));
        if let Some(i) = far {
            self.stage.drop(self.loader.kept.remove(i));
        }
    }
}

impl Loader {
    // the image seen in the place of `at`: the next one that isn't broken
    fn instead(&self, at: usize) -> usize {
        let n = self.bad.len();
        (0..n)
            .map(|k| (at + k) % n)
            .find(|&i| !self.bad[i])
            .unwrap_or(at)
    }

    // every image is broken
    fn hopeless(&self) -> bool {
        self.bad.iter().all(|b| *b)
    }
}

type Decoder = (Sender<usize>, Receiver<(usize, Result<Picture, String>)>);

/// Decodes the images it is asked for, until nobody asks any more.
fn decoder(files: Arc<[PathBuf]>) -> Decoder {
    let (ask, asked) = mpsc::channel::<usize>();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        while let Ok(at) = asked.recv() {
            let Some(path) = files.get(at) else { return };
            let picture = Picture::load(path).map(|p| p.shrunk(LARGEST));
            if tx.send((at, picture.map_err(|e| e.to_string()))).is_err() {
                return;
            }
        }
    });
    (ask, rx)
}

#[cfg(test)]
mod tests;
