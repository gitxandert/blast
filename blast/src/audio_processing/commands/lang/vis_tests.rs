//! VISa's tests: the images folder, `vis` objects, transport, waiting lines
//! and `state`, against a real `Conductor` driven the way the runtime drives
//! it. The images are empty files: they are decoded for drawing only.

use super::{Code, LangErr};
use crate::audio_processing::blast_time::sample_rate;
use crate::audio_processing::commands::testing::{lang_processor, lerr, local, ok};
use crate::audio_processing::commands::*;
use crate::audio_processing::engine::events::describe;
use crate::audio_processing::engine::{Conductor, EngineRx, Event};
use crate::audio_processing::test_util::{pcm, render_i16, setup};
use crate::export::render::{ExportOpts, render_script};
use crate::file_parsing::decode_helpers::AudioFile;
use std::mem::{Discriminant, discriminant};
use std::path::{Path, PathBuf};

pub(super) const BLOCK: usize = 64;

// ---- helpers ----

/// A temp folder of images, removed when dropped.
pub(super) struct Pics(pub(super) PathBuf);

/// What `Pics::new` puts in the folder.
const FILES: &[&str] = &[
    "logo.png",
    "photo.JPG",
    "scan.jpeg",
    "my.cat.png",
    "notes.txt",
    "space/c.jpg",
    "space/a.png",
    "space/b.PNG",
    "space/readme.md",
    "space/nebulae/two.png",
    "space/nebulae/one.png",
    "paintings/y.png",
    "paintings/z.png",
    "old photos/p.png",
    "outer/inner/x.png",
    "bare/readme.md",
];

impl Pics {
    pub(super) fn empty(name: &str) -> Pics {
        let dir = std::env::temp_dir().join(format!("blast-vis-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Pics(dir)
    }

    pub(super) fn new(name: &str) -> Pics {
        let pics = Pics::empty(name);
        for f in FILES {
            pics.add(f);
        }
        pics
    }

    pub(super) fn add(&self, rel: &str) {
        self.write(rel, "");
    }

    pub(super) fn write(&self, rel: &str, text: &str) -> PathBuf {
        let path = self.0.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    }

    /// `images from "…"` for this folder.
    pub(super) fn line(&self) -> String {
        format!("images from \"{}\"", self.0.display())
    }
}

impl Drop for Pics {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn same_dir(got: Option<&Path>, want: &Path) {
    let got = got.expect("a folder is set");
    assert!(got.is_absolute(), "{}", got.display());
    assert_eq!(got.canonicalize().unwrap(), want.canonicalize().unwrap());
}

pub(super) struct Rig {
    pub(super) cp: CmdProcessor,
    pub(super) c: Conductor,
    pub(super) tx: CmdSender,
    pub(super) rx: CmdReceiver,
    pub(super) erx: EngineRx,
    /// Everything printed: by lines, by events, by `pump`.
    pub(super) log: Vec<String>,
    /// The warnings of the last script's check.
    pub(super) checked: Vec<String>,
}

impl Rig {
    /// A session with the tracks `kick`, `snare` and `hat`, and `main` only.
    pub(super) fn fresh() -> Rig {
        sample_rate::set(48000);
        let tone = |name: &str, val: i16| {
            AudioFile::new(name, "wav", 48000, 1, 16, pcm(&vec![val; 100_000]))
        };
        let tracks = vec![tone("kick", 1000), tone("snare", 300), tone("hat", 50)];
        let (mut cp, mut c) = setup(1, tracks);
        c.apply(cp.boot());
        let erx = c.take_rx().unwrap();
        let (tx, rx) = cmd_queue(256);
        Rig {
            cp,
            c,
            tx,
            rx,
            erx,
            log: Vec::new(),
            checked: Vec::new(),
        }
    }

    /// `kick`, `snare` and `hat` on a running clock `c` of 1000 frames a
    /// beat (`snare` plays), and a running clock `d` of 500.
    pub(super) fn bare() -> Rig {
        let mut r = Rig::fresh();
        for line in [
            "clock c 1000f",
            "start c",
            "clock d 500f",
            "start d",
            "voice kick from \"kick\" on c",
            "voice snare from \"snare\" on c",
            "voice hat from \"hat\" on c",
            "start snare",
        ] {
            r.say(line);
        }
        r
    }

    /// `bare` with the images folder, `sky` (a collection, on `c`), `logo`
    /// (an image, on `main`) and `moon` (a collection, on `d`), then `more`.
    pub(super) fn new(pics: &Pics, more: &[&str]) -> Rig {
        let mut r = Rig::bare();
        r.say(&pics.line());
        for line in [
            "vis sky from \"space\" on c mode=half color=yes",
            "vis logo from \"logo\" mode=half color=yes",
            "vis moon from \"space/nebulae\" on d mode=half color=yes",
        ] {
            r.say(line);
        }
        for line in more {
            r.say(line);
        }
        r.log.clear();
        r
    }

    pub(super) fn apply_queue(&mut self) {
        while let Some(cmd) = self.rx.try_pop() {
            self.c.apply(cmd);
        }
    }

    /// Types a line that must work; what it printed.
    pub(super) fn say(&mut self, line: &str) -> String {
        let text = self
            .cp
            .submit(line, &mut self.tx)
            .unwrap_or_else(|e| panic!("'{line}' failed: {e}"))
            .unwrap_or_default();
        self.apply_queue();
        self.log.push(text.clone());
        text
    }

    /// The errors of a line that must fail, and change nothing.
    pub(super) fn refused(&mut self, line: &str) -> Vec<LangErr> {
        let before = (self.dump(), self.state());
        let errs = match self.cp.submit(line, &mut self.tx) {
            Err(CmdErr::Lang(errs)) => errs,
            Err(e) => panic!("'{line}': {e}"),
            Ok(text) => panic!("'{line}' should have failed: {text:?}"),
        };
        assert!(self.rx.try_pop().is_none(), "'{line}' sent something");
        assert_eq!((self.dump(), self.state()), before, "'{line}'");
        errs
    }

    pub(super) fn code(&mut self, line: &str) -> Code {
        self.refused(line)[0].code
    }

    /// Runs a script text as `--script` would.
    pub(super) fn script(&mut self, text: &str) -> Result<(), Vec<LangErr>> {
        let done = self.cp.run_text("t", text, &mut self.tx);
        self.apply_queue();
        match done {
            Ok((text, warns)) => {
                self.log.push(text);
                self.checked = warns.iter().map(ToString::to_string).collect();
                Ok(())
            }
            Err(CmdErr::Lang(errs)) => Err(errs),
            Err(e) => panic!("{e}"),
        }
    }

    /// Renders `frames`, a block at a time, as the runtime does.
    pub(super) fn run(&mut self, frames: usize) -> Vec<i16> {
        let mut out = Vec::new();
        while out.len() < frames {
            let n = (frames - out.len()).min(BLOCK);
            self.apply_queue();
            out.extend(render_i16(&mut self.c, 1, n));
            for event in self.erx.events() {
                match event {
                    Event::ScheduleFired {
                        seq_no,
                        total,
                        applied,
                    } => self
                        .cp
                        .engine_state
                        .note_schedule_fired(seq_no, total, applied),
                    other => self.log.push(describe(&other, &self.cp.engine_state)),
                }
            }
            self.log.extend(self.cp.engine_state.take_notes());
            let texts = self.cp.pump(&mut self.tx);
            self.log.extend(texts);
        }
        out
    }

    pub(super) fn state(&mut self) -> String {
        let text = self.cp.submit("state", &mut self.tx).unwrap();
        let text = text.unwrap_or_default();
        // without what it says about running scripts
        let kept: Vec<&str> = text.lines().filter(|l| !l.starts_with('#')).collect();
        kept.join("\n")
    }

    pub(super) fn vis(&self, name: &str) -> &VisRepr {
        self.cp
            .engine_state
            .vis_named(name)
            .unwrap_or_else(|| panic!("no vis '{name}'"))
    }

    pub(super) fn has(&self, name: &str) -> bool {
        self.cp.engine_state.vis_named(name).is_some()
    }

    pub(super) fn play(&self, name: &str) -> &'static str {
        play_word(self.vis(name))
    }

    pub(super) fn shown(&self) -> Option<&str> {
        self.cp.engine_state.vis_shown().map(|v| v.name.as_str())
    }

    pub(super) fn clock_of(&self, name: &str) -> String {
        let tempo = self.vis(name).tempo;
        let mut names = self.cp.engine_state.context_names.iter();
        let found = names.find(|(_, t)| **t == tempo);
        found.map_or_else(|| format!("no clock {tempo:?}"), |(n, _)| n.to_string())
    }

    pub(super) fn file_names(&self, name: &str) -> Vec<String> {
        let files = self.vis(name).files.iter();
        files
            .map(|f| f.file_name().unwrap().to_str().unwrap().to_string())
            .collect()
    }

    /// Every vis of these tests, all there is to know about it, what shows,
    /// and the images folder.
    pub(super) fn dump(&self) -> Vec<String> {
        let mut out = self.dump_still();
        for name in NAMES {
            if self.has(name) {
                out.push(format!("{name}: {}", self.play(name)));
            }
        }
        out.push(format!("shown: {:?}", self.shown()));
        out
    }

    /// `dump` without what plays.
    pub(super) fn dump_still(&self) -> Vec<String> {
        let dir = self.cp.engine_state.images_dir();
        let mut out = vec![format!("folder: {dir:?}")];
        for name in NAMES {
            if !self.has(name) {
                continue;
            }
            let v = self.vis(name);
            assert_eq!(v.name, *name);
            out.push(format!(
                "{name} from {:?} {:?} on {} in {} {} {}",
                v.source,
                v.files,
                self.clock_of(name),
                v.period,
                if matches!(v.mode, VisMode::Ascii) {
                    "ascii"
                } else {
                    "half"
                },
                v.color
            ));
        }
        out
    }

    pub(super) fn voice_runs(&self, name: &str) -> bool {
        let id = self.cp.engine_state.voice_id(name).unwrap();
        let engine = self.c.voices.get(id.index()).unwrap().state.active;
        assert_eq!(self.cp.engine_state.voices[&id].active, engine, "{name}");
        engine
    }

    pub(super) fn said(&self, code: &str) -> bool {
        self.log.iter().any(|l| l.contains(code))
    }

    pub(super) fn nothing_waits(&self) {
        assert_eq!(self.cp.engine_state.scheduled_pending(), 0);
        assert_eq!(self.c.schedule.waiting(), 0);
    }
}

/// Every name a vis has in these tests.
pub(super) const NAMES: &[&str] = &["sky", "sky_", "logo", "moon", "sun"];

fn play_word(v: &VisRepr) -> &'static str {
    match v.play {
        VisPlay::Stopped => "stopped",
        VisPlay::Paused => "paused",
        VisPlay::Playing => "playing",
    }
}

/// The kinds of the commands in `cmd`, batches and waiting lines unpacked.
fn shape(cmd: &Command, out: &mut Vec<Discriminant<Command>>) {
    match cmd {
        Command::Batch(b) => b.cmds.iter().for_each(|c| shape(c, out)),
        Command::Schedule(s) => {
            out.push(discriminant(cmd));
            shape(&s.cmd, out);
        }
        _ => out.push(discriminant(cmd)),
    }
}

/// What a line sends to the engine.
pub(super) fn sent(cp: &mut CmdProcessor, line: &str) -> Vec<Discriminant<Command>> {
    let mut out = Vec::new();
    match cp.parse(line) {
        Ok(Parsed::Engine(cmd)) => shape(&cmd, &mut out),
        Ok(Parsed::Local(_)) => (),
        Err(e) => panic!("'{line}' failed: {e}"),
    }
    out
}

// ---- 1: the images folder ----

#[test]
fn vis_images_from_sets_the_folder() {
    let pics = Pics::new("folder");
    let mut r = Rig::bare();
    assert_eq!(r.cp.engine_state.images_dir(), None);
    r.say(&pics.line());
    same_dir(r.cp.engine_state.images_dir(), &pics.0);
}

#[test]
fn vis_images_from_a_relative_path_starts_in_the_working_directory() {
    let pics = Pics::new("relative");
    let cwd = std::env::current_dir().unwrap();
    // up to the root, then down to the temp folder
    let up = "../".repeat(cwd.canonicalize().unwrap().components().count() - 1);
    let down = pics.0.canonicalize().unwrap();
    let rel = format!("{up}{}", down.strip_prefix("/").unwrap().display());
    let mut r = Rig::bare();
    // not in the audio folder, as a track's path would
    let elsewhere = Pics::empty("relative-audio");
    r.cp.engine_state.set_assets_dir(Some(elsewhere.0.clone()));
    r.say(&format!("images from \"{rel}\""));
    same_dir(r.cp.engine_state.images_dir(), &pics.0);
    r.say("vis sky from \"space\"");
    assert_eq!(r.file_names("sky"), ["a.png", "b.PNG", "c.jpg"]);
}

#[test]
fn vis_a_missing_images_folder_is_e408_and_changes_nothing() {
    let pics = Pics::new("missing");
    let bad = format!("images from \"{}\"", pics.0.join("nope").display());
    // a file is no folder either
    let file = format!("images from \"{}\"", pics.0.join("logo.png").display());
    let mut r = Rig::bare();
    for line in [&bad, &file] {
        assert_eq!(r.code(line), Code::ImportFailed, "{line}");
        assert_eq!(r.cp.engine_state.images_dir(), None);
    }
    let mut r = Rig::new(&pics, &["start sky"]);
    for line in [&bad, &file] {
        assert_eq!(r.code(line), Code::ImportFailed, "{line}");
        same_dir(r.cp.engine_state.images_dir(), &pics.0);
    }
}

#[test]
fn vis_without_an_images_folder_is_e408() {
    let mut r = Rig::bare();
    assert_eq!(r.code("vis sky from \"space\""), Code::ImportFailed);
    assert_eq!(r.code("images"), Code::ImportFailed);
}

#[test]
fn vis_another_images_folder_leaves_the_objects_alone() {
    let pics = Pics::new("first");
    let other = Pics::empty("second");
    other.add("space/new.png");
    other.add("sea.png");
    let mut r = Rig::new(&pics, &["start sky", "pause sky", "start logo"]);
    let before = r.dump();
    r.say(&other.line());
    same_dir(r.cp.engine_state.images_dir(), &other.0);
    // (the first line of a dump is the folder)
    assert_eq!(r.dump()[1..], before[1..]);
    // an edit of something else keeps the old images too
    r.say("sky in 3");
    assert_eq!(r.file_names("sky"), ["a.png", "b.PNG", "c.jpg"]);
    // what is loaded from now on comes from the new one
    r.say("vis sun from \"sea\"");
    assert_eq!(r.vis("sun").files[..], [other.0.join("sea.png")]);
    r.say("logo from \"space\"");
    assert_eq!(r.file_names("logo"), ["new.png"]);
    assert_eq!(r.code("moon from \"paintings\""), Code::UnknownName);
}

// ---- 2: what is in it ----

#[test]
fn vis_images_and_collections_are_found_by_name() {
    let pics = Pics::new("names");
    let mut r = Rig::bare();
    r.say(&pics.line());
    for (from, files) in [
        ("logo", &["logo.png"][..]),
        ("photo", &["photo.JPG"]),
        ("scan", &["scan.jpeg"]),
        ("my.cat", &["my.cat.png"]),
        // in name order, without what is in its own subfolder or no image
        ("space", &["a.png", "b.PNG", "c.jpg"]),
        ("space/nebulae", &["one.png", "two.png"]),
        ("old photos", &["p.png"]),
        ("outer/inner", &["x.png"]),
    ] {
        r.say(&format!("vis sky from \"{from}\""));
        assert_eq!(r.file_names("sky"), files, "{from}");
        assert_eq!(r.vis("sky").source, from);
        assert!(r.vis("sky").files.iter().all(|f| f.is_absolute()), "{from}");
        r.say("remove sky");
    }
    // no image, a folder without any, one with only a subfolder of them, a
    // name with its extension, and an image inside a collection by itself
    for from in ["notes", "bare", "outer", "logo.png", "a", "nebulae"] {
        let line = format!("vis sky from \"{from}\"");
        assert_eq!(r.code(&line), Code::UnknownName, "{from}");
        assert!(!r.has("sky"));
    }
}

#[test]
fn vis_a_collection_wins_over_an_image_of_its_name() {
    let pics = Pics::new("both");
    pics.add("twin.png");
    pics.add("twin/inside.png");
    let mut r = Rig::bare();
    // said where the names are looked at: by `images from` and by `images`
    for line in [pics.line().as_str(), "images"] {
        let text = r.say(line);
        let warned = |l: &&str| l.contains("W112") && l.contains("twin");
        assert_eq!(text.lines().filter(warned).count(), 1, "{line}: {text}");
        assert_eq!(text.matches("W112").count(), 1, "{line}: {text}");
    }
    r.say("vis sky from \"twin\"");
    assert_eq!(r.file_names("sky"), ["inside.png"]);
    // no clash, no warning
    let plain = Pics::new("noclash");
    for line in [plain.line().as_str(), "images"] {
        let text = r.say(line);
        assert!(!text.contains("W1"), "{line}: {text}");
    }
}

#[test]
fn vis_images_alone_lists_both_kinds() {
    let pics = Pics::new("list");
    let mut r = Rig::new(&pics, &[]);
    let before = r.dump();
    let text = r.say("images");
    for name in [
        "logo",
        "photo",
        "scan",
        "my.cat",
        "space",
        "space/nebulae",
        "paintings",
        "old photos",
        "outer/inner",
    ] {
        assert!(text.contains(name), "{name}: {text}");
    }
    for name in ["notes", "bare", "readme"] {
        assert!(!text.contains(name), "{name}: {text}");
    }
    assert_eq!(r.dump(), before);
}

// ---- 3: vis objects ----

#[test]
fn vis_a_new_object_is_stopped_and_takes_its_settings() {
    let pics = Pics::new("make");
    let mut r = Rig::bare();
    r.say(&pics.line());
    r.say("vis logo from \"logo\"");
    assert_eq!(r.clock_of("logo"), "main");
    assert_eq!(r.vis("logo").period, 4);
    assert_eq!(r.play("logo"), "stopped");
    assert_eq!(r.shown(), None);
    r.say("vis sky from \"space\" on c in 8 mode=ascii color=no");
    let v = r.vis("sky");
    assert!(matches!(v.mode, VisMode::Ascii) && !v.color);
    assert_eq!((v.name.as_str(), v.source.as_str()), ("sky", "space"));
    assert_eq!(v.period, 8);
    assert_eq!(r.clock_of("sky"), "c");
    r.say("vis moon from \"space\" on main mode=half color=yes");
    let v = r.vis("moon");
    assert!(matches!(v.mode, VisMode::Half) && v.color);
    // names come from the user: two objects may show the same images
    assert_eq!(r.vis("sky").files, r.vis("moon").files);
}

#[test]
fn vis_edits_change_only_what_they_name() {
    let pics = Pics::new("edit");
    let mut r = Rig::new(&pics, &["start sky"]);
    r.say("sky mode=ascii");
    assert!(matches!(r.vis("sky").mode, VisMode::Ascii) && r.vis("sky").color);
    r.say("sky color=no in 8");
    r.say("sky on d");
    r.say("sky from \"paintings\"");
    let v = r.vis("sky");
    assert!(matches!(v.mode, VisMode::Ascii) && !v.color);
    assert_eq!((v.source.as_str(), v.period), ("paintings", 8));
    assert_eq!(r.file_names("sky"), ["y.png", "z.png"]);
    assert_eq!(r.clock_of("sky"), "d");
    // it still plays, and the others are as they were
    assert_eq!((r.play("sky"), r.shown()), ("playing", Some("sky")));
    assert_eq!(r.vis("logo").source, "logo");
    assert!(matches!(r.vis("logo").mode, VisMode::Half));
    assert_eq!(r.play("logo"), "stopped");
}

#[test]
fn vis_an_edit_that_changes_nothing_is_w101() {
    let pics = Pics::new("same");
    let mut r = Rig::new(&pics, &["sky mode=ascii in 8"]);
    let before = r.dump();
    for line in [
        "sky mode=ascii",
        "sky in 8",
        "sky on c",
        "sky from \"space\"",
        "vis sky from \"space\" on c in 8 mode=ascii color=yes",
    ] {
        let text = r.say(line);
        assert!(text.contains("W101"), "{line}: {text}");
        assert_eq!(r.dump(), before, "{line}");
    }
}

#[test]
fn vis_unknown_images_suggest_the_nearest_name() {
    let pics = Pics::new("nearest");
    let mut r = Rig::new(&pics, &[]);
    for (line, near) in [
        ("vis sun from \"lgoo\"", "logo"),
        ("vis sun from \"spcae\"", "space"),
        ("sky from \"paintngs\"", "paintings"),
    ] {
        let errs = r.refused(line);
        assert_eq!(errs[0].code, Code::UnknownName, "{line}");
        let hint = errs[0].suggestion.clone().unwrap_or_default();
        assert!(hint.contains(near), "{line}: {}", errs[0]);
    }
}

#[test]
fn vis_errors_have_their_codes_and_change_nothing() {
    let pics = Pics::new("codes");
    let mut r = Rig::new(&pics, &["group g on c { hat }", "start sky"]);
    for (line, code) in [
        ("vis sun", Code::MissingItem),
        ("vis sun mode=ascii", Code::MissingItem),
        ("vis sun from \"logo\" on 120b", Code::WrongType),
        ("vis sun from \"logo\" on kick", Code::WrongType),
        ("vis sun from \"logo\" on g", Code::WrongType),
        ("sky on 120b", Code::WrongType),
        ("sky on kick", Code::WrongType),
        ("sky on g", Code::WrongType),
        ("vis sun from \"logo\" gain=1", Code::UnknownSetting),
        ("sky gain=1", Code::UnknownSetting),
        ("start nosuch sky", Code::UnknownName),
        ("start logo nosuch", Code::UnknownName),
        ("remove nosuch", Code::UnknownName),
        ("group g { sky }", Code::WrongType),
        ("group h { kick; sky }", Code::WrongType),
        ("ungroup sky", Code::WrongType),
    ] {
        assert_eq!(r.code(line), code, "{line}");
    }
    assert!(!r.has("sun"));
    // `kick` didn't join on the way
    assert!(r.cp.engine_state.group_id("h").is_err());
    let word = |c| matches!(c, Code::WrongType | Code::OutOfRange);
    for line in [
        "sky mode=round",
        "vis sun from \"logo\" mode=3",
        "sky color=maybe",
    ] {
        let code = r.code(line);
        assert!(word(code), "{line}: {code}");
    }
}

#[test]
fn vis_clocks_and_periods_are_judged_as_for_a_voice() {
    let pics = Pics::new("asvoice");
    let mut r = Rig::new(&pics, &[]);
    for rest in ["on nosuch", "in 0"] {
        let voice = r.code(&format!("voice v from \"kick\" {rest}"));
        assert_eq!(r.code(&format!("vis sun from \"logo\" {rest}")), voice);
        assert_eq!(r.code(&format!("sky {rest}")), voice, "{rest}");
    }
}

#[test]
fn vis_names_are_shared_with_every_other_kind() {
    let pics = Pics::new("clash");
    let mut r = Rig::new(
        &pics,
        &[
            "group g on c { hat }",
            "tuning t19 edo=19",
            "buffer take",
            "seq beat 1 3 | trig kick",
        ],
    );
    for name in ["kick", "g", "c", "main", "t19", "take", "beat"] {
        let line = format!("vis {name} from \"logo\"");
        assert_eq!(r.code(&line), Code::KindClash, "{line}");
        assert!(!r.has(name), "{name}");
    }
    for line in [
        "voice sky from \"kick\"",
        "group sky { kick }",
        "clock sky 90b",
        "tuning sky edo=19",
        "buffer sky",
        "seq sky 1 | trig kick",
    ] {
        assert_eq!(r.code(line), Code::KindClash, "{line}");
    }
    // a track or an image isn't in that name space
    r.say("vis hats from \"logo\"");
    // once it is gone the name is free, both ways
    r.say("remove sky");
    r.say("voice sky from \"kick\" on c");
    assert!(!r.has("sky"));
    r.say("remove sky");
    r.say("vis sky from \"logo\"");
    assert!(r.has("sky"));
}

#[test]
fn vis_names_can_be_those_of_tracks() {
    let pics = Pics::new("tracks");
    let mut r = Rig::new(&pics, &["remove hat", "vis hat from \"logo\""]);
    assert!(r.has("hat"));
    r.say("voice h from \"hat\" on c");
}

// ---- 4 and 5: transport, and which one is seen ----

#[test]
fn vis_transport_goes_through_its_states() {
    let pics = Pics::new("states");
    let mut r = Rig::new(&pics, &[]);
    // (the line, how `sky` is after it, whether it is seen)
    for (line, play, seen) in [
        // one that is stopped can't be paused or resumed
        ("pause sky", "stopped", false),
        ("resume sky", "stopped", false),
        ("stop sky", "stopped", false),
        ("start sky", "playing", true),
        ("resume sky", "playing", true),
        ("start sky", "playing", true),
        // a paused one still shows
        ("pause sky", "paused", true),
        ("pause sky", "paused", true),
        ("resume sky", "playing", true),
        ("pause sky", "paused", true),
        ("start sky", "playing", true),
        ("pause sky", "paused", true),
        ("stop sky", "stopped", false),
        ("resume sky", "stopped", false),
    ] {
        r.say(line);
        assert_eq!(r.play("sky"), play, "{line}");
        assert_eq!(r.shown(), seen.then_some("sky"), "{line}");
        assert_eq!(r.play("logo"), "stopped", "{line}");
    }
}

#[test]
fn vis_the_one_started_last_is_seen() {
    let pics = Pics::new("top");
    let mut r = Rig::new(&pics, &[]);
    for (line, seen) in [
        ("start sky", Some("sky")),
        ("start logo", Some("logo")),
        // on top again, though it plays already
        ("start sky", Some("sky")),
        ("start moon", Some("moon")),
        ("stop moon", Some("sky")),
        ("stop sky", Some("logo")),
        ("stop logo", None),
        // the other order
        ("start logo", Some("logo")),
        ("start sky", Some("sky")),
        // one below stops: nothing to see of it
        ("stop logo", Some("sky")),
        ("stop sky", None),
        // `pause` and `resume` don't move anything
        ("start sky", Some("sky")),
        ("pause sky", Some("sky")),
        ("start logo", Some("logo")),
        ("resume sky", Some("logo")),
        ("pause logo", Some("logo")),
        ("resume logo", Some("logo")),
        // a paused one below is seen once the top one goes
        ("pause sky", Some("logo")),
        ("remove logo", Some("sky")),
        ("remove sky", None),
    ] {
        r.say(line);
        assert_eq!(r.shown(), seen, "{line}");
    }
}

#[test]
fn vis_edits_do_not_change_which_one_is_seen() {
    let pics = Pics::new("topedit");
    let mut r = Rig::new(&pics, &["start sky", "start logo"]);
    for line in ["sky mode=ascii", "sky from \"paintings\"", "sky on d in 2"] {
        r.say(line);
        assert_eq!(r.shown(), Some("logo"), "{line}");
        assert_eq!(r.play("sky"), "playing", "{line}");
    }
    r.say("stop logo");
    assert_eq!(r.shown(), Some("sky"));
}

#[test]
fn vis_actions_take_several_names_mixed_with_voices() {
    let pics = Pics::new("mixed");
    let mut r = Rig::new(&pics, &[]);
    r.say("start kick sky logo");
    assert!(r.voice_runs("kick"));
    assert_eq!((r.play("sky"), r.play("logo")), ("playing", "playing"));
    assert_eq!(r.shown(), Some("logo"));
    r.say("pause sky kick");
    assert_eq!((r.play("sky"), r.play("logo")), ("paused", "playing"));
    r.say("resume kick sky");
    assert_eq!(r.play("sky"), "playing");
    r.say("stop sky kick");
    assert!(!r.voice_runs("kick"));
    assert_eq!((r.play("sky"), r.play("logo")), ("stopped", "playing"));
    r.say("remove kick sky");
    assert!(!r.has("sky") && r.has("logo"));
    assert!(r.cp.engine_state.voice_id("kick").is_err());
    // several statements in one line, in order
    r.say("start moon and start logo and start hat");
    assert_eq!(r.shown(), Some("logo"));
    assert!(r.voice_runs("hat"));
}

#[test]
fn vis_a_name_made_again_starts_from_nothing() {
    let pics = Pics::new("again");
    let mut r = Rig::new(&pics, &["sky mode=ascii in 8", "start sky"]);
    r.say("remove sky");
    assert_eq!(r.shown(), None);
    r.say("vis sky from \"logo\" mode=half");
    assert_eq!((r.play("sky"), r.shown()), ("stopped", None));
    assert_eq!((r.vis("sky").period, r.clock_of("sky")), (4, "main".into()));
}

#[test]
fn vis_starting_a_clock_starts_what_is_on_it() {
    let pics = Pics::new("clock");
    let mut r = Rig::new(&pics, &["vis sun from \"logo\" on c"]);
    r.say("start c");
    assert!(r.voice_runs("kick") && r.voice_runs("hat"));
    assert_eq!((r.play("sky"), r.play("sun")), ("playing", "playing"));
    assert_eq!((r.play("logo"), r.play("moon")), ("stopped", "stopped"));
    // the other actions are the clock's alone, for a voice and for a vis
    for line in ["pause c", "resume c", "stop c"] {
        r.say(line);
        assert!(r.voice_runs("kick"), "{line}");
        assert_eq!(r.play("sky"), "playing", "{line}");
    }
    // one that left the clock isn't started with it
    r.say("stop sky sun and sky on d");
    r.say("start c");
    assert_eq!((r.play("sky"), r.play("sun")), ("stopped", "playing"));
    r.say("start d");
    assert_eq!((r.play("sky"), r.play("moon")), ("playing", "playing"));
}

#[test]
fn vis_all_includes_them() {
    let pics = Pics::new("all");
    let mut r = Rig::new(&pics, &[]);
    let plays = |r: &Rig| ["sky", "logo", "moon"].map(|n| r.play(n));
    r.say("start all");
    assert_eq!(plays(&r), ["playing"; 3]);
    assert!(r.voice_runs("kick"));
    assert!(r.shown().is_some());
    r.say("pause all");
    assert_eq!(plays(&r), ["paused"; 3]);
    assert!(r.shown().is_some());
    r.say("resume all");
    assert_eq!(plays(&r), ["playing"; 3]);
    r.say("stop all");
    assert_eq!(plays(&r), ["stopped"; 3]);
    assert!(!r.voice_runs("kick"));
    assert_eq!(r.shown(), None);
    // `resume` and `pause` of stopped ones still do nothing
    r.say("pause all");
    r.say("resume all");
    assert_eq!(plays(&r), ["stopped"; 3]);
    // removed with what they are on; the images folder stays
    r.say("start sky");
    r.say("remove all");
    for name in ["sky", "logo", "moon"] {
        assert!(!r.has(name), "{name}");
    }
    assert_eq!(r.shown(), None);
    assert!(r.cp.engine_state.context_id("c").is_err());
    assert!(r.cp.engine_state.voices.is_empty());
    same_dir(r.cp.engine_state.images_dir(), &pics.0);
    r.say("vis sky from \"space\"");
    assert_eq!(r.play("sky"), "stopped");
}

#[test]
fn vis_all_works_in_a_session_of_vis_objects_only() {
    let pics = Pics::new("only");
    let mut r = Rig::fresh();
    r.say(&pics.line());
    r.say("vis sky from \"space\"");
    r.say("start all");
    assert_eq!(r.shown(), Some("sky"));
    r.say("stop all");
    assert_eq!(r.shown(), None);
    r.say("remove all");
    assert!(!r.has("sky"));
}

// ---- 8: clocks that are used ----

#[test]
fn vis_a_clock_it_is_on_cannot_be_removed() {
    let pics = Pics::new("inuse");
    let mut r = Rig::new(&pics, &[]);
    // `moon` alone is on `d`
    for line in ["remove d", "wait 4 by main then remove d"] {
        let errs = r.refused(line);
        assert_eq!(errs[0].code, Code::InUse, "{line}");
        assert!(errs[0].message.contains("moon"), "{}", errs[0]);
    }
    // with voices on it too, all are named
    let message = r.refused("remove c")[0].message.clone();
    assert!(
        message.contains("sky") && message.contains("kick"),
        "{message}"
    );
    // moved away, it can go
    r.say("moon on main");
    r.say("remove d");
    assert!(r.cp.engine_state.context_id("d").is_err());
    // or in the same line, or with the vis
    r.say("clock e 100b");
    r.say("moon on e");
    r.say("moon on main and remove e");
    r.say("clock e 100b");
    r.say("moon on e");
    r.say("remove moon and remove e");
    assert!(r.cp.engine_state.context_id("e").is_err());
    assert_eq!(r.clock_of("sky"), "c");
}

#[test]
fn vis_on_a_clock_that_is_gone_when_a_line_ran_is_on_main() {
    let pics = Pics::new("gone");
    // a waiting line moves one, or makes one, on a clock removed meanwhile
    for (line, name) in [
        ("wait 4 by c then logo on e", "logo"),
        ("wait 4 by c then vis sun from \"logo\" on e", "sun"),
    ] {
        let mut r = Rig::new(&pics, &["clock e 100b"]);
        r.say(line);
        r.run(500);
        r.say("remove e");
        r.run(6000);
        r.nothing_waits();
        assert_eq!(r.clock_of(name), "main", "{line}");
    }
    // a waiting line removes the clock one was put on meanwhile
    let mut r = Rig::new(&pics, &["clock e 100b"]);
    r.say("wait 4 by c then remove e");
    r.run(500);
    r.say("sky on e");
    r.run(6000);
    r.nothing_waits();
    if r.cp.engine_state.context_id("e").is_err() {
        assert_eq!(r.clock_of("sky"), "main");
    } else {
        assert_eq!(r.clock_of("sky"), "e");
    }
}

// ---- 7: lines that wait ----

/// (setup, edit): everything a line can do to a vis.
const EDITS: &[(&[&str], &str)] = &[
    (&[], "start sky"),
    (&["start sky"], "start sky"),
    (&["start sky", "start logo"], "start sky"),
    (&["start sky"], "stop sky"),
    (&["start logo", "start sky"], "stop sky"),
    (&["start sky"], "pause sky"),
    (&["start sky", "pause sky"], "resume sky"),
    (&["start logo", "start sky"], "remove sky"),
    (&[], "sky from \"paintings\""),
    (&[], "sky mode=ascii"),
    (&[], "sky color=no"),
    (&[], "sky in 8"),
    (&[], "sky on d"),
    (&[], "vis sun from \"space\" on c in 3 mode=ascii"),
    (&[], "vis sun from \"space\" and start sun"),
    (&[], "start kick sky"),
    (&[], "start c"),
    (&["start logo"], "stop all"),
    (&[], "remove sky and vis sky from \"logo\""),
    (&["start sky"], "remove all"),
];

#[test]
fn vis_edits_take_effect_when_their_line_runs() {
    let pics = Pics::new("runs");
    for (more, edit) in EDITS {
        let mut typed = Rig::new(&pics, more);
        typed.say(edit);

        let mut r = Rig::new(&pics, more);
        let before = (r.dump(), r.state());
        r.say(&format!("wait 4 by c then {edit}"));
        assert_eq!((r.dump(), r.state()), before, "{edit}: typed");
        r.run(3500);
        assert_eq!((r.dump(), r.state()), before, "{edit}: waiting");
        // (at most 20 ms late)
        r.run(500 + 960 + BLOCK);
        assert_eq!(r.dump(), typed.dump(), "{edit}: ran");
        assert_eq!(r.state(), typed.state(), "{edit}: ran");
        r.nothing_waits();
        let warned = r.log.iter().any(|l| l.contains("W10"));
        assert!(!warned, "{edit}: {:?}", r.log);
    }
}

#[test]
fn vis_edits_of_a_dropped_line_never_show() {
    let pics = Pics::new("dropped");
    for (more, edit) in EDITS {
        let mut typed = Rig::new(&pics, more);
        typed.say(edit);

        let mut r = Rig::new(&pics, more);
        let before = (r.dump(), r.state());
        r.say(&format!("snare gain=0 over 4b thenif {edit}"));
        r.run(500);
        // cuts the fade short: the right side is dropped
        r.say("snare gain=1");
        r.run(8000);
        r.nothing_waits();
        assert!(r.said("W105"), "{edit}: {:?}", r.log);
        assert_eq!((r.dump(), r.state()), before, "{edit}: dropped");
        // and typed again it works
        r.say(edit);
        assert_eq!(r.dump(), typed.dump(), "{edit}: typed again");
    }
}

#[test]
fn vis_edits_of_a_cancelled_script_never_show() {
    let pics = Pics::new("cancelled");
    let sources = Pics::empty("cancelled-src");
    for (i, (more, edit)) in EDITS.iter().enumerate() {
        sources.write(&format!("s{i}.blast"), &format!("wait 4 by c\n{edit}\n"));
        let mut r = Rig::new(&pics, more);
        r.cp.set_sources_dir(sources.0.clone());
        let before = r.dump();
        r.say(&format!("source s{i}"));
        r.run(1000);
        assert_eq!(r.dump(), before, "{edit}: waiting");
        r.say(&format!("source s{i} stop"));
        r.run(8000);
        r.nothing_waits();
        assert_eq!(r.dump(), before, "{edit}: cancelled");
    }
}

#[test]
fn vis_at_and_after_wait_too() {
    let pics = Pics::new("at");
    for (line, done) in [
        ("start sky at 4 by c", "playing"),
        ("start sky after 4 by c", "playing"),
        // counted on the clock of the first target
        ("start sky after 4", "playing"),
        ("start kick and start sky after 4", "playing"),
    ] {
        let mut r = Rig::new(&pics, &[]);
        r.run(100);
        r.say(line);
        r.run(3000);
        assert_eq!((r.play("sky"), r.shown()), ("stopped", None), "{line}");
        r.run(2000);
        assert_eq!((r.play("sky"), r.shown()), (done, Some("sky")), "{line}");
        r.nothing_waits();
    }
    let mut r = Rig::new(&pics, &["start sky"]);
    r.say("sky mode=ascii after 2 by c");
    r.say("stop sky after 4 by c");
    r.run(1000);
    assert!(matches!(r.vis("sky").mode, VisMode::Half));
    r.run(2000);
    assert!(matches!(r.vis("sky").mode, VisMode::Ascii));
    assert_eq!(r.play("sky"), "playing");
    r.run(2000);
    assert_eq!(r.play("sky"), "stopped");
}

#[test]
fn vis_then_and_thenif_wait_for_the_glide() {
    let pics = Pics::new("then");
    for word in ["then", "thenif"] {
        let mut r = Rig::new(&pics, &[]);
        r.say(&format!("snare gain=0 over 2b {word} start sky"));
        r.run(1500);
        assert_eq!(r.play("sky"), "stopped", "{word}");
        r.run(1500);
        assert_eq!(r.play("sky"), "playing", "{word}");
        // nothing glides: at once, in order
        r.say(&format!("start logo {word} start moon"));
        r.run(200);
        assert_eq!(r.play("logo"), "playing", "{word}");
        assert_eq!(r.shown(), Some("moon"), "{word}");
        r.nothing_waits();
        assert!(!r.said("W1"), "{word}: {:?}", r.log);
    }
    // `then` runs whatever happened to the glide
    let mut r = Rig::new(&pics, &[]);
    r.say("snare gain=0 over 2b then start sky");
    r.run(500);
    r.say("snare gain=1");
    r.run(3000);
    assert_eq!(r.play("sky"), "playing");
}

#[test]
fn vis_a_chain_runs_part_by_part() {
    let pics = Pics::new("chain");
    let mut r = Rig::new(&pics, &[]);
    r.say(
        "wait 2 by c then vis sun from \"logo\" on c and start sun then wait 2 by c \
         then sun mode=ascii and pause sun then wait 2 by c then remove sun",
    );
    r.run(1500);
    assert!(!r.has("sun"));
    r.run(1500);
    assert_eq!((r.play("sun"), r.shown()), ("playing", Some("sun")));
    r.run(2000);
    assert_eq!((r.play("sun"), r.shown()), ("paused", Some("sun")));
    assert!(matches!(r.vis("sun").mode, VisMode::Ascii));
    r.run(2000);
    assert!(!r.has("sun"));
    assert_eq!(r.shown(), None);
    r.nothing_waits();
}

#[test]
fn vis_waiting_starts_go_on_top_in_the_order_they_run() {
    let pics = Pics::new("order");
    let names = ["sky", "logo", "moon"];
    // when each of the three, typed in this order, runs
    for beats in [
        [2, 4, 6],
        [2, 6, 4],
        [4, 2, 6],
        [4, 6, 2],
        [6, 2, 4],
        [6, 4, 2],
    ] {
        let mut r = Rig::new(&pics, &[]);
        for (name, b) in names.iter().zip(beats) {
            r.say(&format!("wait {b} by c then start {name}"));
        }
        let at = |b: i32| names[beats.iter().position(|x| *x == b).unwrap()];
        r.run(1000);
        assert_eq!(r.shown(), None, "{beats:?}");
        for b in [2, 4, 6] {
            r.run(2000);
            assert_eq!(r.shown(), Some(at(b)), "{beats:?} at {b}");
        }
        for (gone, next) in [(6, Some(at(4))), (4, Some(at(2))), (2, None)] {
            r.say(&format!("stop {}", at(gone)));
            assert_eq!(r.shown(), next, "{beats:?} after {gone}");
        }
    }
}

#[test]
fn vis_typed_starts_and_waiting_ones_go_on_top_in_the_order_they_run() {
    let pics = Pics::new("typedorder");
    let mut r = Rig::new(&pics, &[]);
    r.say("wait 4 by c then start sky");
    r.run(1000);
    r.say("start logo");
    r.run(1000);
    r.say("start moon");
    assert_eq!(r.shown(), Some("moon"));
    r.run(4000);
    assert_eq!(r.shown(), Some("sky"));
    r.say("stop sky");
    assert_eq!(r.shown(), Some("moon"));
    r.say("stop moon");
    assert_eq!(r.shown(), Some("logo"));

    // typed after a waiting line, a start that ran before the typed one stays
    // under it; one that plays already comes to the top when its line runs
    let mut r = Rig::new(&pics, &["start sky", "start logo"]);
    r.say("wait 2 by c then start sky");
    r.say("wait 4 by c then stop sky");
    assert_eq!(r.shown(), Some("logo"));
    r.run(3000);
    assert_eq!(r.shown(), Some("sky"));
    r.run(2000);
    assert_eq!(r.shown(), Some("logo"));
    assert_eq!(r.play("sky"), "stopped");
}

#[test]
fn vis_a_waiting_action_goes_by_what_plays_when_it_runs() {
    let pics = Pics::new("bythen");
    // (setup, waiting, typed after it, how `sky` is at the end)
    for (more, wait, typed, end) in [
        (&["start sky"][..], "pause sky", "stop sky", "stopped"),
        (&[], "pause sky", "start sky", "paused"),
        (&["start sky"], "resume sky", "pause sky", "playing"),
        (
            &["start sky", "pause sky"],
            "resume sky",
            "stop sky",
            "stopped",
        ),
        (&[], "stop sky", "start sky", "stopped"),
        (&["start sky"], "start sky", "stop sky", "playing"),
    ] {
        let at = format!("{more:?} {wait} {typed}");
        let mut r = Rig::new(&pics, more);
        r.say(&format!("wait 4 by c then {wait}"));
        r.run(1000);
        r.say(typed);
        r.run(5000);
        assert_eq!(r.play("sky"), end, "{at}");

        // the same with both waiting, the later one typed first
        let mut r = Rig::new(&pics, more);
        r.say(&format!("wait 4 by c then {wait}"));
        r.say(&format!("wait 2 by c then {typed}"));
        r.run(6000);
        assert_eq!(r.play("sky"), end, "{at}: both wait");
        r.nothing_waits();
    }
}

#[test]
fn vis_the_line_that_ran_last_sets_the_value() {
    let pics = Pics::new("last");
    let mut r = Rig::new(&pics, &[]);
    r.say("wait 4 by c then sky in 8");
    r.say("wait 2 by c then sky in 6 mode=ascii");
    r.say("sky in 5 color=no");
    assert_eq!(r.vis("sky").period, 5);
    r.run(3000);
    assert_eq!(r.vis("sky").period, 6);
    r.run(2000);
    let v = r.vis("sky");
    assert_eq!(v.period, 8);
    // what the later line doesn't name stays
    assert!(matches!(v.mode, VisMode::Ascii) && !v.color);
}

#[test]
fn vis_one_that_is_gone_is_left_out_without_a_warning() {
    let pics = Pics::new("left");
    for line in [
        "wait 4 by c then start sky",
        "wait 4 by c then start sky and start kick",
        "wait 4 by c then sky mode=ascii and start kick",
        "wait 4 by c then stop sky then start kick",
        "wait 4 by c then remove sky and start kick",
        "start kick sky after 4 by c",
    ] {
        let mut r = Rig::new(&pics, &["start sky"]);
        r.say(line);
        r.run(1000);
        r.say("remove sky");
        r.run(5000);
        r.nothing_waits();
        assert!(!r.has("sky"), "{line}");
        assert_eq!(r.shown(), None, "{line}");
        assert_eq!(r.voice_runs("kick"), line.contains("kick"), "{line}");
        assert!(!r.said("W1"), "{line}: {:?}", r.log);
    }
}

#[test]
fn vis_goes_with_its_line_when_a_voice_in_it_is_removed() {
    let pics = Pics::new("withvoice");
    // (the line, how `sky` is at the end)
    for (line, end) in [
        // statements joined by `and` wait one by one: only the one that
        // names the voice goes, as with `then`
        ("wait 4 by c then start kick and start sky", "playing"),
        ("wait 4 by c then start kick then start sky", "playing"),
        ("wait 4 by c then start kick thenif start sky", "stopped"),
    ] {
        // a voice in its place does the same
        let mut r = Rig::new(&pics, &[]);
        r.say(&line.replace("sky", "hat"));
        r.run(1000);
        r.say("remove kick");
        r.run(6000);
        assert_eq!(r.voice_runs("hat"), end == "playing", "{line}: hat");

        let mut r = Rig::new(&pics, &[]);
        r.say(line);
        r.run(1000);
        r.say("remove kick");
        assert!(r.said("W103"), "{line}: {:?}", r.log);
        r.run(6000);
        r.nothing_waits();
        assert_eq!(r.play("sky"), end, "{line}");
    }
    // the clock a line waits on
    let mut r = Rig::new(&pics, &["clock e 1000f", "start e"]);
    r.say("wait 4 by e then start sky");
    r.run(1000);
    r.say("remove e");
    r.run(6000);
    r.nothing_waits();
    assert!(r.said("W103"), "{:?}", r.log);
    assert_eq!(r.play("sky"), "stopped");
}

#[test]
fn vis_a_line_that_waits_can_use_what_an_earlier_one_makes() {
    let pics = Pics::new("later");
    let mut r = Rig::new(&pics, &[]);
    r.say("wait 2 by c then vis sun from \"logo\"");
    r.say("wait 4 by c then start sun and sun in 7");
    // a line typed now can't
    assert_eq!(r.code("start sun"), Code::NotCreatedYet);
    r.run(3000);
    assert_eq!((r.play("sun"), r.vis("sun").period), ("stopped", 4));
    r.run(2000);
    assert_eq!((r.play("sun"), r.vis("sun").period), ("playing", 7));
}

#[test]
fn vis_typed_under_a_name_a_waiting_line_makes() {
    let pics = Pics::new("twice");
    let mut r = Rig::new(&pics, &["remove sky"]);
    r.say("wait 4 by c then vis sky from \"space\" on c in 8 mode=ascii color=no");
    r.run(1000);
    r.say("vis sky from \"logo\" on d in 3 mode=half color=yes");
    assert_eq!(
        (r.vis("sky").source.as_str(), r.vis("sky").period),
        ("logo", 3)
    );
    r.run(5000);
    r.nothing_waits();
    // the waiting line's settings win, on the one object there is
    let v = r.vis("sky");
    assert_eq!((v.source.as_str(), v.period), ("space", 8));
    assert!(matches!(v.mode, VisMode::Ascii) && !v.color);
    assert_eq!(r.clock_of("sky"), "c");
    assert!(!r.has("sky_"));
}

#[test]
fn vis_is_renamed_when_its_name_was_taken_meanwhile() {
    let pics = Pics::new("taken");
    for taker in [
        "voice sky from \"hat\" on c",
        "group sky on c { hat }",
        "clock sky 90b",
    ] {
        let mut r = Rig::new(&pics, &["remove sky"]);
        r.say("wait 4 by c then vis sky from \"space\" in 8 and start sky");
        r.run(1000);
        r.say(taker);
        r.run(5000);
        r.nothing_waits();
        assert!(!r.has("sky"), "{taker}");
        assert_eq!(r.vis("sky_").period, 8, "{taker}");
        assert_eq!((r.play("sky_"), r.shown()), ("playing", Some("sky_")));
        let es = &r.cp.engine_state;
        let there = es.voice_id("sky").is_ok()
            || es.group_id("sky").is_ok()
            || es.context_id("sky").is_ok();
        assert!(there, "{taker}");
    }
}

#[test]
fn vis_images_from_cannot_wait() {
    let pics = Pics::new("nowait");
    let mut r = Rig::new(&pics, &[]);
    let from = pics.line();
    for line in [
        format!("wait 4 by c then {from}"),
        format!("kick gain=0.5 then {from}"),
        format!("kick gain=0.5 thenif {from}"),
        format!("{from} at 4 by c"),
        format!("{from} after 4 by c"),
    ] {
        assert_eq!(r.code(&line), Code::CannotWait, "{line}");
    }
    let errs = r.script(&format!("wait 4 by c\n{from}\n")).unwrap_err();
    assert_eq!((errs[0].code, errs[0].span.line), (Code::CannotWait, 2));
}

// ---- scripts ----

#[test]
fn vis_a_script_names_the_folder_and_plays() {
    let pics = Pics::new("script");
    let mut r = Rig::bare();
    r.script(&format!(
        "{}\nvis sky from \"space\" on c in 8\nvis logo from \"logo\"\nstart sky\n\
         wait 2 by c\nstart logo\nwait 2 by c\nstop logo and sky mode=ascii\n\
         wait 2 by c\nremove sky\n",
        pics.line()
    ))
    .unwrap();
    same_dir(r.cp.engine_state.images_dir(), &pics.0);
    assert_eq!((r.vis("sky").period, r.shown()), (8, Some("sky")));
    r.run(3000);
    assert_eq!(r.shown(), Some("logo"));
    r.run(2000);
    assert_eq!(r.shown(), Some("sky"));
    assert!(matches!(r.vis("sky").mode, VisMode::Ascii));
    r.run(2000);
    assert!(!r.has("sky"));
    assert_eq!(r.play("logo"), "stopped");
}

#[test]
fn vis_a_script_is_checked_whole_first() {
    let pics = Pics::new("checked");
    let from = pics.line();
    for (rest, code, line) in [
        ("vis sky from \"nope\"", Code::UnknownName, 5),
        ("wait 2 by c\nvis sun from \"nope\"", Code::UnknownName, 6),
        ("wait 2 by c\nstart nope", Code::UnknownName, 6),
        ("voice moon from \"kick\"", Code::KindClash, 5),
    ] {
        let mut r = Rig::bare();
        let text = format!("{from}\nvis moon from \"space\"\nstart moon\nstart kick\n{rest}\n");
        let errs = r.script(&text).unwrap_err();
        assert_eq!((errs[0].code, errs[0].span.line), (code, line), "{rest}");
        assert_eq!(errs.len(), 1, "{errs:?}");
        // nothing of it: no folder, no object, no sound
        assert_eq!(r.cp.engine_state.images_dir(), None, "{rest}");
        assert!(!r.has("moon"), "{rest}");
        assert!(!r.voice_runs("kick"), "{rest}");
        r.run(4000);
        assert!(!r.has("moon"), "{rest}");
    }
    // `check` of a good one says so and changes nothing either
    let r = Rig::bare();
    let good = format!("{from}\nvis moon from \"space\"\nstart moon\n");
    assert!(r.cp.check_text("t", &good).unwrap().is_empty());
    assert_eq!(r.cp.engine_state.images_dir(), None);
    assert!(!r.has("moon"));
}

#[test]
fn vis_a_typed_text_applies_whole_or_not_at_all() {
    let pics = Pics::new("whole");
    let mut r = Rig::bare();
    let bad = format!("{}\nvis sky from \"space\"\nstart sky nosuch", pics.line());
    assert_eq!(r.code(&bad), Code::UnknownName);
    assert_eq!(r.cp.engine_state.images_dir(), None);
    let good = format!("{}\nvis sky from \"space\"\nstart sky", pics.line());
    r.say(&good);
    assert_eq!(r.shown(), Some("sky"));
}

// COMMANDS.md §21: `end` stops everything the script started with `start`
#[test]
fn vis_a_scripts_end_stops_what_it_started() {
    let pics = Pics::new("end");
    let mut r = Rig::new(&pics, &["start logo"]);
    r.script("start sky\nstart kick\nwait 2 by c\nend\n")
        .unwrap();
    r.run(1000);
    assert_eq!((r.play("sky"), r.shown()), ("playing", Some("sky")));
    r.run(4000);
    assert!(!r.voice_runs("kick"));
    assert_eq!(r.play("sky"), "stopped");
    // what it didn't start goes on
    assert_eq!((r.play("logo"), r.shown()), ("playing", Some("logo")));
}

// ---- 8: `state` ----

/// A fresh session that is given `text` line by line.
pub(super) fn replayed(text: &str) -> Rig {
    let mut r = Rig::fresh();
    for line in text.lines() {
        r.say(line);
    }
    r
}

#[test]
fn vis_state_replays_to_the_same_objects() {
    let pics = Pics::new("replay");
    let mut r = Rig::new(
        &pics,
        &[
            "sky in 8 mode=ascii color=no",
            "logo in 3 color=no",
            "vis sun from \"old photos\" on c mode=ascii",
            "moon from \"space/nebulae\"",
        ],
    );
    let text = r.state();
    let folder = text.lines().filter(|l| l.starts_with("images from \""));
    assert_eq!(folder.count(), 1, "{text}");
    for name in ["sky", "logo", "moon", "sun"] {
        let head = format!("vis {name} from ");
        let lines = text.lines().filter(|l| l.starts_with(&head));
        assert_eq!(lines.count(), 1, "{name}: {text}");
    }
    let mut again = replayed(&text);
    assert_eq!(again.dump(), r.dump());
    assert_eq!(again.state(), text);
    // fed back to the session itself it changes nothing
    let before = r.dump();
    for line in text.lines() {
        r.say(line);
    }
    assert_eq!(r.dump(), before);
    assert_eq!(r.state(), text);
}

// What plays isn't printed for a voice (nor that it is paused); the plan's
// behaviour 4 says a paused vis shows in `state`. Either way the objects come
// back the same, and `state` of the copy reads the same.
#[test]
fn vis_state_replays_while_they_play() {
    let pics = Pics::new("replayplay");
    let mut r = Rig::new(&pics, &["start sky", "start logo", "pause logo"]);
    let text = r.state();
    let mut again = replayed(&text);
    assert_eq!(again.dump_still(), r.dump_still());
    assert_eq!(again.state(), text);
}

#[test]
fn vis_state_shows_only_what_has_run() {
    let pics = Pics::new("onlyrun");
    let mut r = Rig::new(&pics, &[]);
    let before = r.state();
    r.say("wait 4 by c then vis sun from \"logo\" and sky mode=ascii and remove moon");
    r.run(1000);
    assert_eq!(r.state(), before);
    r.run(4000);
    let after = r.state();
    assert!(after.contains("vis sun from \"logo\""), "{after}");
    assert!(!after.contains("vis moon"), "{after}");
    assert_eq!(replayed(&after).dump_still(), r.dump_still());
}

#[test]
fn vis_state_keeps_the_images_folder_without_objects() {
    let pics = Pics::new("statefolder");
    let mut r = Rig::new(&pics, &[]);
    r.say("remove all");
    let text = r.state();
    assert!(text.contains("images from \""), "{text}");
    assert!(!text.contains("vis "), "{text}");
    same_dir(replayed(&text).cp.engine_state.images_dir(), &pics.0);
}

// ---- 10: the sound, and `--export` ----

const SONG: &[&str] = &[
    "kick { seq s 1 2.5 4 in 4 }",
    "start kick",
    "wait 2 by c then start hat and snare gain=0.2",
    "snare gain=0 over 3b then snare gain=1",
    "hat pan=0.5 at 4 by c",
    "wait 6 by c then stop kick",
    "start c",
];

#[test]
fn vis_objects_do_not_change_the_sound() {
    let pics = Pics::new("sound");
    let mut plain = Rig::bare();
    let mut r = Rig::new(&pics, &[]);
    let (mut a, mut b) = (Vec::new(), Vec::new());
    for (i, line) in SONG.iter().enumerate() {
        plain.say(line);
        r.say(line);
        r.say(["start sky", "stop sky", "sky mode=ascii", "start all"][i % 3]);
        r.say("wait 1 by c then start logo then wait 1 by c then stop logo");
        a.extend(plain.run(700));
        b.extend(r.run(700));
    }
    a.extend(plain.run(8000));
    b.extend(r.run(8000));
    assert!(a.iter().any(|s| *s != 0));
    assert!(a == b, "the samples differ");
}

#[test]
fn vis_mixed_into_a_line_leaves_its_sound_alone() {
    let pics = Pics::new("soundmix");
    for (with, without) in [
        ("start kick sky", "start kick"),
        ("start sky and start kick", "start kick"),
        ("start kick sky at 4 by c", "start kick at 4 by c"),
        (
            "wait 2 by c then start sky then start kick",
            "wait 2 by c then start kick",
        ),
        (
            "snare gain=0 over 2b thenif stop snare sky",
            "snare gain=0 over 2b thenif stop snare",
        ),
    ] {
        let (mut r, mut plain) = (Rig::new(&pics, &[]), Rig::new(&pics, &[]));
        r.run(300);
        plain.run(300);
        r.say(with);
        plain.say(without);
        assert!(r.run(6000) == plain.run(6000), "'{with}'");
    }
}

#[test]
fn vis_lines_send_the_engine_nothing_of_their_own() {
    let pics = Pics::new("nothing");
    let mut with = Rig::new(&pics, &[]);
    let mut without = Rig::bare();
    // lines that name no vis are what they were, `all` and clocks included
    for line in [
        "start c",
        "pause all",
        "resume all",
        "kick gain=0.5",
        "stop all",
        "start all",
        "stop c",
        "wait 4 by main then start kick",
        "kick on d",
        "remove hat",
    ] {
        let (a, b) = (sent(&mut with.cp, line), sent(&mut without.cp, line));
        assert!(a == b, "'{line}' sends something else");
    }
    for line in [
        "start sky",
        "pause sky",
        "resume sky",
        "sky mode=ascii in 8",
        "sky from \"logo\"",
        "stop sky",
        "remove sky",
        "vis sun from \"logo\"",
        "images",
    ] {
        assert_eq!(sent(&mut with.cp, line).len(), 0, "'{line}'");
    }
}

#[test]
fn vis_export_accepts_the_lines_and_sounds_the_same() {
    let pics = Pics::new("export");
    let work = Pics::empty("export-work");
    std::fs::create_dir_all(work.0.join("assets")).unwrap();
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(work.0.join("assets/kick.wav"), spec).unwrap();
    for i in 0..4000 {
        w.write_sample((i * 7 % 2000) as i16).unwrap();
    }
    w.finalize().unwrap();
    let render = |name: &str, script: &str| {
        let out = work.0.join(format!("{name}.wav"));
        render_script(&ExportOpts {
            assets_dir: work.0.join("assets"),
            sources_dir: work.0.join("sources"),
            script: work.write(&format!("{name}.blast"), script),
            out: Some(out.clone()),
            length: None,
            bits: 32,
            rate: Some(48_000),
            seed: 0,
            progress: false,
        })
        .unwrap_or_else(|e| panic!("{name}: {e}"));
        std::fs::read(out).unwrap()
    };
    let song = "voice kick from \"kick\"\nkick { seq s 1 3 in 4 }\nstart kick\nwait 2\n";
    let plain = render("plain", &format!("{song}stop kick\nwait 1\n"));
    let seen = render(
        "seen",
        &format!(
            "{}\nvis sky from \"space\"\nstart sky\n{song}stop kick sky\nwait 1\n",
            pics.line()
        ),
    );
    assert!(plain.len() > 48_000);
    assert!(plain == seen, "the files differ");
}

// ---- 12, and what must stay as it was ----

#[test]
fn vis_audio_and_images_are_reserved_words() {
    let pics = Pics::new("reserved");
    let mut r = Rig::new(&pics, &[]);
    for word in ["audio", "images", "vis"] {
        for line in [
            format!("voice {word} from \"kick\""),
            format!("clock {word} 90b"),
            format!("vis {word} from \"logo\""),
            format!("let {word} = 1"),
        ] {
            assert_eq!(r.code(&line), Code::ReservedWord, "{line}");
        }
    }
}

// The commands of ordinary lines, as they were before there was a `vis`.
#[test]
fn vis_free_lines_keep_their_commands() {
    let mut cp = lang_processor();
    ok(&mut cp, "clock c 1000f");
    ok(&mut cp, "voice kick from \"kick\" on c");
    ok(&mut cp, "voice hat from \"hat\"");
    let count = |cmd: Command, is: fn(&Command) -> bool| match cmd {
        Command::Batch(b) => {
            assert!(b.cmds.iter().all(is));
            b.cmds.len()
        }
        one => {
            assert!(is(&one));
            1
        }
    };
    let start: fn(&Command) -> bool = |c| matches!(c, Command::Start(_));
    let stop: fn(&Command) -> bool = |c| matches!(c, Command::Stop(_));
    let pause: fn(&Command) -> bool = |c| matches!(c, Command::Pause(_));
    let resume: fn(&Command) -> bool = |c| matches!(c, Command::Resume(_));
    let remove: fn(&Command) -> bool = |c| matches!(c, Command::Unload(_) | Command::TempoFree(_));
    for (line, is, n) in [
        // the clock and the voice on it
        ("start c", start, 2),
        // two clocks, two voices
        ("start all", start, 4),
        ("pause all", pause, 4),
        ("resume all", resume, 4),
        ("stop all", stop, 4),
        ("stop c", stop, 1),
        ("start kick hat", start, 2),
        // `main` stays
        ("remove all", remove, 3),
    ] {
        assert_eq!(count(ok(&mut cp, line), is), n, "{line}");
    }
    assert_eq!(local(&mut cp, "state"), "# nothing here yet");
}

#[test]
fn vis_free_errors_stay_as_they_were() {
    let mut cp = lang_processor();
    ok(&mut cp, "clock c 1000f");
    ok(&mut cp, "voice kick from \"kick\" on c");
    let errs = lerr(&mut cp, "remove c");
    assert_eq!(errs[0].code, Code::InUse);
    assert!(
        errs[0].message.ends_with("used by voice kick"),
        "{}",
        errs[0]
    );
    assert_eq!(
        lerr(&mut cp, "kick mode=ascii")[0].code,
        Code::UnknownSetting
    );
    assert_eq!(lerr(&mut cp, "start nosuch")[0].code, Code::UnknownName);
}

// ---- settled during the build ----

#[test]
fn vis_state_names_every_images_folder_it_needs() {
    let (a, b) = (Pics::new("two-a"), Pics::empty("two-b"));
    // the same name in both, with other images
    b.add("space/other.png");
    b.add("sea.png");
    let mut r = Rig::new(&a, &["start sky"]);
    r.say(&b.line());
    r.say("vis sun from \"sea\"");
    // an edit keeps the images of the first folder, `from` takes the second's
    r.say("sky mode=ascii");
    r.say("moon from \"space\"");
    assert_eq!(r.file_names("sky"), ["a.png", "b.PNG", "c.jpg"]);
    assert_eq!(r.file_names("moon"), ["other.png"]);
    let text = r.state();
    let mut again = replayed(&text);
    // the same files, and the folder that is set is the second
    assert_eq!(again.dump_still(), r.dump_still(), "{text}");
    same_dir(again.cp.engine_state.images_dir(), &b.0);
    assert_eq!(again.state(), text);
    // back to the first: now the others are from an older folder
    r.say(&a.line());
    let text = r.state();
    assert_eq!(replayed(&text).dump_still(), r.dump_still(), "{text}");
    // a folder nothing uses any more isn't needed
    r.say("remove sun moon");
    let text = r.state();
    assert_eq!(text.matches("images from").count(), 1, "{text}");
    assert_eq!(replayed(&text).dump_still(), r.dump_still(), "{text}");
}

#[test]
fn vis_state_does_not_say_what_plays() {
    let pics = Pics::new("noplay");
    let mut r = Rig::new(&pics, &[]);
    let before = r.state();
    for line in ["start sky", "pause sky", "resume sky", "stop sky"] {
        r.say(line);
        assert_eq!(r.state(), before, "{line}");
    }
}

#[test]
fn vis_state_of_one_object() {
    let pics = Pics::new("stateone");
    let mut r = Rig::new(&pics, &["sky in 8 mode=ascii"]);
    let text = r.say("state sky");
    let line = text
        .lines()
        .find(|l| l.starts_with("vis sky from \"space\""));
    let line = line.unwrap_or_else(|| panic!("{text}"));
    // the line is the one the whole `state` has
    assert!(r.state().lines().any(|l| l == line), "{text}");
    for other in ["logo", "moon", "kick"] {
        assert!(!text.contains(other), "{text}");
    }
}

#[test]
fn vis_said_once_that_nothing_is_drawn() {
    let pics = Pics::new("w111");
    let vis = "vis sky from \"space\" on c";
    let count = |r: &Rig| r.log.concat().matches("W111").count();
    // never where there is a terminal
    let mut r = Rig::new(&pics, &["start sky"]);
    r.say("vis sun from \"logo\"");
    assert_eq!(count(&r), 0);

    let session = || {
        let mut r = Rig::bare();
        r.cp.no_screen();
        r.say(&pics.line());
        r.say("images");
        r.say("start kick");
        // a line that fails doesn't use it up
        r.code("vis sky from \"nope\"");
        assert_eq!(count(&r), 0, "{:?}", r.log);
        r
    };
    // typed
    let mut r = session();
    assert!(r.say(vis).contains("only drawn in the terminal"));
    assert_eq!(count(&r), 1, "{:?}", r.log);
    for line in ["vis sun from \"logo\"", "start sky", "remove all"] {
        r.say(line);
    }
    r.say("vis sky from \"space\"");
    assert_eq!(count(&r), 1, "{:?}", r.log);
    // in a waiting line, and in a script before and after its `wait`
    let mut r = session();
    r.say(&format!("wait 2 by c then {vis} and start sky"));
    r.run(4000);
    r.say("vis sun from \"logo\"");
    assert!(r.has("sky"));
    assert_eq!(count(&r), 1, "waiting: {:?}", r.log);
    for text in [
        format!("{vis}\nstart sky\n"),
        format!("{vis}\nwait 2 by c\nstart sky\n"),
        format!("start hat\nwait 2 by c\n{vis}\nstart sky\n"),
    ] {
        let mut r = session();
        r.script(&text).unwrap();
        r.run(4000);
        assert_eq!(r.play("sky"), "playing");
        // a script's warnings come from its check, and those of a timed one
        // when it is applied too (as W101 does)
        let checked = r.checked.concat().matches("W111").count();
        let applied = count(&r);
        assert_eq!(checked, 1, "{text}: {:?}", r.checked);
        assert!(applied <= 1, "{text}: {:?}", r.log);
        r.say("vis sun from \"logo\"");
        assert_eq!(count(&r), applied, "{text}: {:?}", r.log);
    }
}

#[test]
fn vis_can_be_made_at_a_beat() {
    let pics = Pics::new("makeat");
    for when in ["at 4 by c", "after 4 by c"] {
        let mut r = Rig::new(&pics, &[]);
        r.run(100);
        r.say(&format!("vis sun from \"logo\" on c in 3 {when}"));
        r.run(3000);
        assert!(!r.has("sun"), "{when}");
        r.run(2000);
        assert_eq!((r.vis("sun").period, r.clock_of("sun")), (3, "c".into()));
        assert_eq!(r.play("sun"), "stopped", "{when}");
        r.nothing_waits();
    }
}

// Names stay unique whichever way round: the typed vis is refused as any
// typed line on such a name (E411), or it is `sky_` once the voice is there.
#[test]
fn vis_typed_under_the_name_a_waiting_line_gives_a_voice() {
    let pics = Pics::new("voicelater");
    let mut r = Rig::new(&pics, &["remove sky"]);
    r.say("wait 4 by c then voice sky from \"kick\" on c and start sky");
    r.run(1000);
    let typed = r.cp.submit("vis sky from \"logo\"", &mut r.tx);
    match typed {
        Ok(_) => assert!(r.has("sky")),
        Err(CmdErr::Lang(errs)) => assert_eq!(errs[0].code, Code::NotCreatedYet),
        Err(e) => panic!("{e}"),
    }
    let made = r.has("sky");
    r.run(5000);
    r.nothing_waits();
    assert!(r.voice_runs("sky"));
    assert!(!r.has("sky"));
    assert_eq!(r.has("sky_"), made);
}

#[test]
fn vis_hidden_files_and_folders_are_left_out() {
    let pics = Pics::new("hidden");
    pics.add(".secret.png");
    pics.add(".cache/x.png");
    pics.add("space/.thumb.png");
    pics.add("space/.old/y.png");
    let mut r = Rig::new(&pics, &[]);
    assert_eq!(r.file_names("sky"), ["a.png", "b.PNG", "c.jpg"]);
    let text = r.say("images");
    for name in ["secret", "cache", "thumb", ".old"] {
        assert!(!text.contains(name), "{text}");
    }
    for name in [".secret", ".cache", "space/.old"] {
        let line = format!("vis sun from \"{name}\"");
        assert_eq!(r.code(&line), Code::UnknownName, "{line}");
    }
}

#[test]
fn vis_finds_what_changed_in_the_folder() {
    let pics = Pics::new("changed");
    let mut r = Rig::new(&pics, &[]);
    pics.add("late.png");
    pics.add("space/d.png");
    pics.add("fresh/one.png");
    let text = r.say("images");
    assert!(text.contains("late") && text.contains("fresh"), "{text}");
    r.say("vis sun from \"late\"");
    r.say("sun from \"fresh\"");
    r.say("sun from \"space\"");
    assert_eq!(r.file_names("sun").len(), 4);
    // one that was made before keeps what it has
    assert_eq!(r.file_names("sky").len(), 3);
    // deleted: unknown from now on
    std::fs::remove_file(pics.0.join("photo.JPG")).unwrap();
    std::fs::remove_dir_all(pics.0.join("paintings")).unwrap();
    for name in ["photo", "paintings"] {
        let line = format!("sun from \"{name}\"");
        assert_eq!(r.code(&line), Code::UnknownName, "{line}");
    }
    // and the folder itself
    std::fs::remove_dir_all(&pics.0).unwrap();
    assert_eq!(r.code("sun from \"logo\""), Code::ImportFailed);
    assert_eq!(r.file_names("sky").len(), 3);
}

#[test]
fn vis_folders_are_read_as_a_user_writes_them() {
    let home = Pics::new("home");
    let os = || Some(home.0.clone().into_os_string());
    let read = |written: &str| vis::user_dir(written, os()).unwrap();
    assert_eq!(read("~"), home.0);
    assert_eq!(read("~/space"), home.0.join("space"));
    let absolute = home.0.join("space");
    assert_eq!(read(absolute.to_str().unwrap()), absolute);
    // the tests run in the crate's folder
    let cwd = std::env::current_dir().unwrap();
    assert_eq!(read("src"), cwd.join("src"));
    // only a leading `~` is the home folder
    assert_eq!(read("src/~"), cwd.join("src/~"));
}

#[test]
fn audio_named_by_the_script_is_exported() {
    let work = Pics::empty("export-empty");
    std::fs::create_dir_all(work.0.join("none")).unwrap();
    std::fs::create_dir_all(work.0.join("sounds")).unwrap();
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(work.0.join("sounds/kick.wav"), spec).unwrap();
    for _ in 0..4000 {
        w.write_sample(8000i16).unwrap();
    }
    w.finalize().unwrap();
    let script = format!(
        "audio from \"{}\"\nvoice kick from \"kick\"\nstart kick\nwait 1\n",
        work.0.join("sounds").display()
    );
    // an empty folder, and one that isn't there
    for dir in ["none", "nowhere"] {
        let out = work.0.join(format!("{dir}.wav"));
        render_script(&ExportOpts {
            assets_dir: work.0.join(dir),
            sources_dir: work.0.join("sources"),
            script: work.write("s.blast", &script),
            out: Some(out.clone()),
            length: None,
            bits: 32,
            rate: None,
            seed: 0,
            progress: false,
        })
        .unwrap_or_else(|e| panic!("{dir}: {e}"));
        let mut wav = hound::WavReader::open(out).unwrap();
        assert_eq!((wav.spec().sample_rate, wav.spec().channels), (48_000, 2));
        let loud = wav
            .samples::<f32>()
            .filter(|s| s.as_ref().unwrap().abs() > 0.1);
        assert!(loud.count() > 4000, "{dir}");
    }
}

// ---- found by the review: names a waiting line gives to something else ----

#[test]
fn vis_keeps_its_name_until_a_waiting_line_gives_it_away() {
    let pics = Pics::new("giveaway");
    for made in [
        "voice sky from \"kick\"",
        "clock sky 100b",
        "group sky on c { hat }",
        "tuning sky edo=19",
    ] {
        let line = format!("wait 8 by c then remove sky then {made}");
        // it ran: `sky` is the new object, and no vis is left of that name
        // (`state` leaves out what a waiting line has still to make)
        let head = made.split_inclusive(" sky").next().unwrap();
        let given = |r: &mut Rig| {
            let there = r.state().lines().any(|l| l.starts_with(head));
            there && !r.has("sky") && !r.has("sky_")
        };
        let mut r = Rig::new(&pics, &["start sky"]);
        r.say(&line);
        r.run(1000);
        r.say("stop sky");
        assert_eq!((r.play("sky"), r.shown()), ("stopped", None), "{made}");
        r.say("start sky");
        assert_eq!((r.play("sky"), r.shown()), ("playing", Some("sky")));
        r.say("sky mode=ascii");
        assert!(matches!(r.vis("sky").mode, VisMode::Ascii), "{made}");
        let text = r.say("state sky");
        assert!(text.contains("vis sky from \"space\""), "{made}: {text}");
        assert_eq!(r.code("voice sky from \"hat\""), Code::KindClash, "{made}");
        assert!(r.has("sky") && !given(&mut r), "{made}");
        r.run(8000);
        r.nothing_waits();
        assert!(given(&mut r), "{made}");
        assert_eq!(r.shown(), None, "{made}");
        let text = r.say("state sky");
        assert!(!text.contains("vis sky"), "{made}: {text}");

        // removed by hand first: the line runs all the same
        let mut r = Rig::new(&pics, &["start sky"]);
        r.say(&line);
        r.run(1000);
        r.say("remove sky");
        assert!(!r.has("sky") && !given(&mut r), "{made}");
        assert_eq!(r.shown(), None, "{made}");
        r.run(8000);
        r.nothing_waits();
        assert!(given(&mut r), "{made}: removed by hand");
    }
    // the voice is one that plays
    let mut r = Rig::new(&pics, &[]);
    r.say("wait 2 by c then remove sky then voice sky from \"kick\"");
    r.run(3000);
    r.say("start sky");
    assert!(r.voice_runs("sky"));
}

#[test]
fn vis_and_a_voice_waiting_under_one_name() {
    let pics = Pics::new("vianame");
    let mut r = Rig::new(&pics, &["remove sky"]);
    r.say(
        "wait 4 by c then vis sky from \"logo\" then remove sky \
         then voice sky from \"kick\" on c",
    );
    // as when only the voice waits
    assert_eq!(r.code("voice sky from \"hat\" on c"), Code::NotCreatedYet);
    r.run(6000);
    r.nothing_waits();
    r.say("start sky");
    assert!(r.voice_runs("sky"));
    assert!(!r.has("sky") && !r.has("sky_"));

    // with only a vis waiting the name can be taken, and the vis makes way
    let mut r = Rig::new(&pics, &["remove sky"]);
    r.say("wait 4 by c then vis sky from \"logo\"");
    r.say("voice sky from \"hat\" on c");
    r.run(6000);
    r.nothing_waits();
    r.say("start sky");
    assert!(r.voice_runs("sky"));
    assert!(!r.has("sky"));
    assert_eq!(r.vis("sky_").source, "logo");
}

#[test]
fn vis_a_dropped_line_says_what_it_did_not_make() {
    let pics = Pics::new("notmade");
    for (typed, said) in [
        (None, true),
        (Some("vis sky from \"space\""), false),
        (Some("voice sky from \"hat\" on c"), false),
    ] {
        let mut r = Rig::new(&pics, &["remove sky"]);
        r.say("snare gain=0 over 4b thenif vis sky from \"logo\"");
        r.run(500);
        if let Some(line) = typed {
            r.say(line);
        }
        r.say("snare gain=1");
        r.run(6000);
        r.nothing_waits();
        assert!(r.said("W105"), "{typed:?}: {:?}", r.log);
        let told = r.said("sky was not created");
        assert_eq!(told, said, "{typed:?}: {:?}", r.log);
        if typed.is_some_and(|l| l.starts_with("vis")) {
            assert_eq!(r.vis("sky").source, "space");
        } else {
            assert!(!r.has("sky"));
        }
        assert!(!r.has("sky_"), "{typed:?}");
    }
}
