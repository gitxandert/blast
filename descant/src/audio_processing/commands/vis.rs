//! Pictures as objects of a session (VIS): a `vis` is made from an image or a
//! folder of them, on a clock, and is started and stopped as a voice is.
//!
//! Only the mirror knows them; the engine gets no command. What a statement
//! does to them is a list of `VisOp`s: one typed now applies at once, a waiting
//! line keeps its own among its `Edit`s, and they apply when it has run.

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use descant_vis::morph::{Curve, Morph, Pattern};
use descant_vis::preset::Preset;
use descant_vis::show::{Dur, Timing};

use super::reprs::EngineState;
use super::track::resolve_track_path;
use super::{AnyId, ProcOwner, TempoId};

/// A vis; never used twice in a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct VisId(pub u32);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VisPlay {
    #[default]
    Stopped,
    /// Still on the screen, but it doesn't move.
    Paused,
    Playing,
}

/// How the picture becomes characters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VisMode {
    /// Two pixels per character, as half blocks.
    #[default]
    Half,
    Ascii,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VisRepr {
    pub id: VisId,
    pub name: String,
    /// The image or collection, as in `from "space"`.
    pub source: String,
    /// The images folder it was found in.
    pub dir: PathBuf,
    /// Its images, in name order.
    pub files: Arc<[PathBuf]>,
    /// It is a collection, not an image.
    pub many: bool,
    pub tempo: TempoId,
    /// Beats per period (`in`).
    pub period: u32,
    pub mode: VisMode,
    pub color: bool,
    /// How its images turn into each other, if they do.
    pub morph: Option<VisMorph>,
    pub play: VisPlay,
    // the last started has the highest
    rank: u64,
    // the ones of this name it replaced (a waiting line made it anew)
    was: Vec<VisId>,
}

impl VisRepr {
    pub(crate) fn is(&self, id: VisId) -> bool {
        self.id == id || self.was.contains(&id)
    }

    /// Which `start` put it on the screen; later ones have higher numbers.
    pub(crate) fn rank(&self) -> u64 {
        self.rank
    }
}

/// What `morph` said: when the images change, and how.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VisMorph {
    pub every: Dur,
    /// At most `every`.
    pub over: Dur,
    pub look: Morph,
}

impl VisMorph {
    pub(crate) fn timing(&self, period: u32) -> Timing {
        Timing {
            period: f64::from(period),
            every: self.every,
            over: self.over,
        }
    }

    fn of(timing: Timing, look: Morph) -> VisMorph {
        let Timing { every, over, .. } = timing.capped();
        VisMorph { every, over, look }
    }
}

/// What one `morph` statement names.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct MorphSet {
    pub(crate) every: Option<Dur>,
    pub(crate) over: Option<Dur>,
    pub(crate) preset: Option<&'static Preset>,
    pub(crate) curve: Option<Curve>,
    pub(crate) pattern: Option<Pattern>,
    pub(crate) scatter: Option<f32>,
    pub(crate) stutter: Option<f32>,
    pub(crate) glitch: Option<f32>,
    pub(crate) scramble: Option<f32>,
}

impl MorphSet {
    /// `now` (the defaults, if there is none) with it.
    pub(crate) fn on(&self, now: Option<VisMorph>, period: u32) -> VisMorph {
        let mut timing = now.map_or_else(Timing::default, |m| m.timing(period));
        timing.period = f64::from(period);
        let mut look = now.map_or_else(Morph::default, |m| m.look);
        if let Some(every) = self.every {
            timing.every = every;
        }
        if let Some(preset) = self.preset {
            preset.apply(&mut look, &mut timing);
        }
        if let Some(over) = self.over {
            timing.over = over;
        }
        look.curve = self.curve.unwrap_or(look.curve);
        look.pattern = self.pattern.unwrap_or(look.pattern);
        let d = &mut look.disorder;
        d.scatter = self.scatter.unwrap_or(d.scatter);
        d.stutter = self.stutter.unwrap_or(d.stutter);
        d.glitch = self.glitch.unwrap_or(d.glitch);
        d.scramble = self.scramble.unwrap_or(d.scramble);
        VisMorph::of(timing, look)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum MorphEdit {
    Set(MorphSet),
    Remove,
}

/// An image or a collection, as found in a folder.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct VisSource {
    pub(crate) name: String,
    pub(crate) dir: PathBuf,
    pub(crate) files: Arc<[PathBuf]>,
    pub(crate) many: bool,
}

/// The settings a statement gives a vis.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct VisSet {
    pub(crate) source: Option<VisSource>,
    /// With its name: by the time a waiting line runs, the ID may be another
    /// clock's.
    pub(crate) clock: Option<(TempoId, String)>,
    pub(crate) period: Option<u32>,
    pub(crate) mode: Option<VisMode>,
    pub(crate) color: Option<bool>,
    pub(crate) morph: Option<MorphEdit>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VisAct {
    Start,
    Stop,
    Pause,
    Resume,
}

/// One thing a statement does to a vis. One that is gone by then ignores it.
#[derive(Clone, Debug)]
pub(crate) enum VisOp {
    Make(VisId, String, VisSet),
    Set(VisId, VisSet),
    Act(VisId, VisAct),
    Remove(VisId),
}

/// The vis objects of a session.
#[derive(Clone, Debug, Default)]
pub(crate) struct VisWorld {
    list: Vec<VisRepr>,
    rank: u64,
    next: u32,
    /// What the statement being staged did.
    log: Vec<VisOp>,
    /// Nothing is drawn here, and it hasn't been said yet (W111).
    pub(crate) undrawn: bool,
}

/// The default `in`, as a voice's.
const PERIOD: u32 = super::reprs::DEFAULT_PERIOD;

impl EngineState {
    /// The vis called `name`.
    pub fn vis_named(&self, name: &str) -> Option<&VisRepr> {
        self.vis.list.iter().find(|v| v.name == name)
    }

    /// The vis on the screen: of those that play or are paused, the one
    /// started last.
    pub fn vis_shown(&self) -> Option<&VisRepr> {
        let on = |v: &&VisRepr| v.play != VisPlay::Stopped;
        self.vis.list.iter().filter(on).max_by_key(|v| v.rank)
    }

    /// Where `vis … from "X"` looks; absolute.
    pub fn images_dir(&self) -> Option<&Path> {
        self.images_dir.as_deref()
    }

    /// `--images`: the folder, if it can be read.
    pub fn name_images(&mut self, dir: &Path) -> io::Result<()> {
        let dir = std::path::absolute(dir)?;
        fs::read_dir(&dir)?;
        self.images_dir = Some(dir);
        Ok(())
    }

    /// Every vis, in the order they were made.
    pub(crate) fn vis_list(&self) -> &[VisRepr] {
        &self.vis.list
    }

    pub(crate) fn vis_by_id(&self, id: VisId) -> Option<&VisRepr> {
        self.vis.list.iter().find(|v| v.is(id))
    }

    /// The vis on clock `t`.
    pub(crate) fn vis_on(&self, t: TempoId) -> impl Iterator<Item = &VisRepr> {
        self.vis.list.iter().filter(move |v| v.tempo == t)
    }

    /// Whether a waiting line will make a vis called `name`.
    pub(crate) fn vis_waits(&self, name: &str) -> bool {
        self.plans()
            .flat_map(|r| r.edits.vis_ops())
            .any(|op| matches!(op, VisOp::Make(_, n, _) if n == name))
    }

    pub(crate) fn next_vis(&mut self) -> VisId {
        self.vis.next += 1;
        VisId(self.vis.next)
    }

    /// Does `op`, and keeps it if the statement waits.
    pub(crate) fn vis_do(&mut self, op: VisOp) {
        self.vis_apply(&op);
        if self.staging {
            self.vis.log.push(op);
        }
    }

    pub(crate) fn take_vis_log(&mut self) -> Vec<VisOp> {
        std::mem::take(&mut self.vis.log)
    }

    /// Takes the plans off again.
    pub(crate) fn lift_vis(&mut self, now: &EngineState) {
        self.vis.list.clone_from(&now.vis.list);
        self.vis.rank = now.vis.rank;
    }

    pub(crate) fn vis_apply(&mut self, op: &VisOp) {
        match op {
            VisOp::Make(id, name, set) => {
                let mut made = VisRepr {
                    id: *id,
                    name: name.clone(),
                    source: String::new(),
                    dir: PathBuf::new(),
                    files: Arc::from([]),
                    many: false,
                    tempo: self.main_id().unwrap_or(TempoId(0)),
                    period: PERIOD,
                    mode: VisMode::default(),
                    color: true,
                    morph: None,
                    play: VisPlay::Stopped,
                    rank: 0,
                    was: Vec::new(),
                };
                self.vis_set(&mut made, set);
                let list = &mut self.vis.list;
                match list.iter_mut().find(|v| v.name == *name) {
                    // typed while this line waited: it goes on, as this one
                    Some(there) => {
                        made.play = there.play;
                        made.rank = there.rank;
                        made.was = std::mem::take(&mut there.was);
                        made.was.push(there.id);
                        *there = made;
                    }
                    None => list.push(made),
                }
            }
            VisOp::Set(id, set) => {
                if let Some(at) = self.vis.list.iter().position(|v| v.is(*id)) {
                    let mut v = self.vis.list[at].clone();
                    self.vis_set(&mut v, set);
                    self.vis.list[at] = v;
                }
            }
            VisOp::Act(id, act) => {
                let world = &mut self.vis;
                let Some(v) = world.list.iter_mut().find(|v| v.is(*id)) else {
                    return;
                };
                match (act, v.play) {
                    (VisAct::Start, _) => {
                        world.rank += 1;
                        v.rank = world.rank;
                        v.play = VisPlay::Playing;
                    }
                    (VisAct::Stop, _) => v.play = VisPlay::Stopped,
                    (VisAct::Pause, VisPlay::Playing) => v.play = VisPlay::Paused,
                    (VisAct::Resume, VisPlay::Paused) => v.play = VisPlay::Playing,
                    _ => {}
                }
            }
            VisOp::Remove(id) => self.vis.list.retain(|v| !v.is(*id)),
        }
    }

    fn vis_set(&self, v: &mut VisRepr, set: &VisSet) {
        let VisSet {
            source,
            clock,
            period,
            mode,
            color,
            morph,
        } = set;
        if let Some(s) = source {
            v.source.clone_from(&s.name);
            v.dir.clone_from(&s.dir);
            v.files = Arc::clone(&s.files);
            v.many = s.many;
        }
        if let Some((id, name)) = clock {
            let there = self.tempos.contains_key(id) && self.name_of(AnyId::Tempo(*id)) == *name;
            v.tempo = match self.main_id() {
                Some(main) if !there => main,
                _ => *id,
            };
        }
        v.period = period.unwrap_or(v.period);
        v.mode = mode.unwrap_or(v.mode);
        v.color = color.unwrap_or(v.color);
        match morph {
            Some(MorphEdit::Set(m)) => v.morph = Some(m.on(v.morph, v.period)),
            Some(MorphEdit::Remove) => v.morph = None,
            // (`over` must still fit after a shorter `in`)
            None => v.morph = v.morph.map(|m| MorphSet::default().on(Some(m), v.period)),
        }
        // an image alone has nothing to turn into; a waiting line may find
        // that its vis has become one
        if !v.many {
            v.morph = None;
        }
    }

    /// After a waiting line ran: a vis whose clock is gone goes to `main`, and
    /// one whose name something else took meanwhile gets another.
    pub(crate) fn settle_vis(&mut self) {
        for i in 0..self.vis.list.len() {
            if !self.tempos.contains_key(&self.vis.list[i].tempo)
                && let Some(main) = self.main_id()
            {
                self.vis.list[i].tempo = main;
            }
            let mut name = self.vis.list[i].name.clone();
            while self.name_is_anothers(&name)
                || (self.vis.list.iter().enumerate()).any(|(k, v)| k != i && v.name == name)
            {
                name.push('_');
            }
            self.vis.list[i].name = name;
        }
    }

    // whether something other than a vis is called `name`
    pub(crate) fn name_is_anothers(&self, name: &str) -> bool {
        let there = |id: AnyId| !self.is_pending(id);
        (self.context_names.get(name)).is_some_and(|t| there(AnyId::Tempo(*t)))
            || (self.voices.values()).any(|v| v.name == name && there(AnyId::Voice(v.id)))
            || (self.groups.values()).any(|g| g.name == name && there(AnyId::Group(g.id)))
            || (self.tunings.values()).any(|t| t.name == name && there(AnyId::Tuning(t.id)))
            || (self.session_procs.get(name)).is_some_and(|p| there(AnyId::Proc(*p)))
            || self.buffers.contains_key(name)
            || (self.packets.values()).any(|p| {
                p.owner == ProcOwner::Session && p.name == name && !self.packet_pending(p.id)
            })
    }
}

// ---- the images folder ----

/// What an images folder holds.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Images {
    dir: PathBuf,
    /// The images directly in it, by name.
    pub(crate) single: BTreeMap<String, PathBuf>,
    /// The folders in it that hold images, by path.
    pub(crate) sets: BTreeMap<String, Vec<PathBuf>>,
}

// folders nested deeper than this are skipped, as for tracks
const MAX_DEPTH: usize = 32;

fn is_image(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| ["png", "jpg", "jpeg"].contains(&e.to_ascii_lowercase().as_str()))
}

impl Images {
    pub(crate) fn scan(dir: &Path) -> io::Result<Images> {
        let mut found = Images {
            dir: dir.to_path_buf(),
            ..Images::default()
        };
        let mut seen: HashSet<PathBuf> = fs::canonicalize(dir).into_iter().collect();
        found.folder(dir, "", 0, &mut seen)?;
        Ok(found)
    }

    fn folder(
        &mut self,
        dir: &Path,
        path: &str,
        depth: usize,
        seen: &mut HashSet<PathBuf>,
    ) -> io::Result<()> {
        let mut entries: Vec<PathBuf> = fs::read_dir(dir)?.flatten().map(|e| e.path()).collect();
        entries.sort();
        let mut files = Vec::new();
        for entry in entries {
            let Some(name) = entry.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            if entry.is_dir() {
                let new = fs::canonicalize(&entry).is_ok_and(|real| seen.insert(real));
                if new && depth < MAX_DEPTH {
                    let path = match path {
                        "" => name.to_string(),
                        path => format!("{path}/{name}"),
                    };
                    // one that can't be read is left out
                    let _ = self.folder(&entry, &path, depth + 1, seen);
                }
            } else if is_image(&entry) && entry.is_file() {
                files.push(entry);
            }
        }
        if path.is_empty() {
            for file in files {
                if let Some(name) = file.file_stem().and_then(|n| n.to_str()) {
                    let name = name.to_string();
                    self.single.entry(name).or_insert(file);
                }
            }
        } else if !files.is_empty() {
            self.sets.insert(path.to_string(), files);
        }
        Ok(())
    }

    /// The image or collection called `name`; a collection wins.
    pub(crate) fn find(&self, name: &str) -> Option<VisSource> {
        let files = match (self.sets.get(name), self.single.get(name)) {
            (Some(files), _) => Arc::from(files.as_slice()),
            (None, Some(file)) => Arc::from([file.clone()]),
            (None, None) => return None,
        };
        Some(VisSource {
            name: name.to_string(),
            dir: self.dir.clone(),
            files,
            many: self.sets.contains_key(name),
        })
    }

    pub(crate) fn names(&self) -> impl Iterator<Item = &str> {
        let singles = self.single.keys().filter(|n| !self.sets.contains_key(*n));
        self.sets.keys().chain(singles).map(String::as_str)
    }

    /// The images that a collection of the same name hides.
    pub(crate) fn hidden(&self) -> Vec<&str> {
        (self.single.keys())
            .filter(|n| self.sets.contains_key(*n))
            .map(String::as_str)
            .collect()
    }

    /// `2 collections, 1 image`.
    pub(crate) fn count(&self) -> String {
        let of = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
        let singles = self.names().count() - self.sets.len();
        format!(
            "{}, {}",
            of(self.sets.len(), "collection"),
            of(singles, "image")
        )
    }
}

/// A folder as the user wrote it, absolute: from the working directory, `~`
/// is the home folder.
pub(crate) fn user_dir(written: &str, home: Option<OsString>) -> io::Result<PathBuf> {
    let path = match (written, home) {
        ("~", Some(home)) => PathBuf::from(home),
        (_, home) => resolve_track_path(None, written, home),
    };
    std::path::absolute(path)
}
