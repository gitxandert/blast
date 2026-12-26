//! VISb's tests of what shows: `Phases`, passed as the REPL does, against
//! beats made up here. The images are empty files, only counted.

use std::collections::HashMap;

use descant_vis::morph::Pattern;
use descant_vis::show::Frame;

use super::*;
use crate::audio_processing::commands::{CmdProcessor, TempoId};
use crate::audio_processing::engine::Conductor;
use crate::audio_processing::engine::feed::Beat;
use crate::audio_processing::test_util::{ctx, run, setup};

/// A temp folder of images, removed when dropped.
struct Pics(PathBuf);

impl Pics {
    fn new(name: &str) -> Pics {
        let dir = std::env::temp_dir().join(format!("dsc-phases-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for file in [
            "space/a.png",
            "space/b.png",
            "space/c.png",
            "sea/1.png",
            "sea/2.png",
            "logo.png",
        ] {
            let path = dir.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        Pics(dir)
    }
}

impl Drop for Pics {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Epoch, heard, ahead.
type Told = HashMap<TempoId, (u32, f64, f64)>;

fn told(beats: &Told, t: TempoId) -> Option<Beat> {
    beats.get(&t).map(|&(epoch, heard, ahead)| Beat {
        epoch,
        heard,
        ahead,
    })
}

struct Rig {
    cp: CmdProcessor,
    c: Conductor,
    phases: Phases,
    beats: Told,
    _pics: Pics,
}

impl Rig {
    /// `sky` (3 images) on clock `c`, `moon` (2) on `d`, both changing `every
    /// 2b over 1b`; both clocks at beat 0. Then `more`, a pass after each.
    fn new(name: &str, more: &[&str]) -> Rig {
        let pics = Pics::new(name);
        let (mut cp, mut c) = setup(1, Vec::new());
        c.apply(cp.boot());
        let images = format!("images from \"{}\"", pics.0.display());
        let mut r = Rig {
            cp,
            c,
            phases: Phases::default(),
            beats: HashMap::new(),
            _pics: pics,
        };
        for line in [
            "clock c 120b",
            "clock d 90b",
            &images,
            "vis sky from \"space\" on c",
            "vis moon from \"sea\" on d",
            "morph sky every=2b over=1b",
            "morph moon every=2b over=1b",
        ] {
            run(&mut r.cp, &mut r.c, line);
        }
        r.clock("c", 0.0);
        r.clock("d", 0.0);
        for line in more {
            r.say(line);
        }
        r
    }

    /// Clock `name` is at `beat`, what is heard too.
    fn clock(&mut self, name: &str, beat: f64) {
        self.clock_heard(name, beat, beat);
    }

    fn clock_heard(&mut self, name: &str, heard: f64, ahead: f64) {
        let id = ctx(&self.cp, name);
        let epoch = self.beats.get(&id).map_or(1, |b| b.0);
        self.beats.insert(id, (epoch, heard, ahead));
    }

    /// Clock `name` was stopped or started: beat 0, a new epoch.
    fn restart(&mut self, name: &str) {
        let id = ctx(&self.cp, name);
        let epoch = self.beats.get(&id).map_or(1, |b| b.0);
        self.beats.insert(id, (epoch + 1, 0.0, 0.0));
    }

    fn pass(&mut self) {
        let beats = &self.beats;
        (self.phases).pass(&self.cp.engine_state, &|t| told(beats, t));
    }

    /// Types `line`, and passes once.
    fn say(&mut self, line: &str) {
        run(&mut self.cp, &mut self.c, line);
        self.pass();
    }

    fn frame(&mut self) -> Option<Frame> {
        let beats = &self.beats;
        let scene = self.phases.scene(&self.cp.engine_state);
        scene.expect("a vis shows").frame(&|t| told(beats, t))
    }

    /// After a pass: `2` for image 2, `0>1 0.50` for halfway from image 0 to
    /// 1, `hold` for what was there before.
    fn look(&mut self) -> String {
        self.pass();
        match self.frame() {
            None => "hold".to_string(),
            Some(Frame::Still { picture }) => picture.to_string(),
            Some(Frame::Morph { from, to, at, .. }) => format!("{from}>{to} {:.2}", at.t),
        }
    }

    /// What shows with clock `c` at `beat`.
    fn at(&mut self, beat: f64) -> String {
        self.clock("c", beat);
        self.look()
    }

    /// What shows at each of these beats of `c`.
    #[track_caller]
    fn shows(&mut self, want: &[(f64, &str)]) {
        for (beat, look) in want {
            assert_eq!(self.at(*beat), *look, "at {beat}");
        }
    }
}

#[test]
fn phases_nothing_shows_until_a_start() {
    let mut r = Rig::new("nothing", &[]);
    r.pass();
    assert!(r.phases.scene(&r.cp.engine_state).is_none());
    r.say("start sky");
    assert!(r.phases.scene(&r.cp.engine_state).is_some());
    r.say("stop sky");
    assert!(r.phases.scene(&r.cp.engine_state).is_none());
}

#[test]
fn phases_count_from_the_start() {
    let mut r = Rig::new("start", &[]);
    r.clock("c", 4.0);
    r.say("start sky");
    // on a multiple: the first image for a whole `every`
    r.shows(&[
        (4.0, "0"),
        (5.9, "0"),
        (6.0, "0>1 0.00"),
        (6.5, "0>1 0.50"),
        (7.0, "1"),
        (8.25, "1>2 0.25"),
        (10.5, "2>0 0.50"),
        // however long there was no pass
        (100.5, "2>0 0.50"),
    ]);
    // stopped and started again: from the first image
    r.say("stop sky");
    r.clock("c", 103.5);
    r.say("start sky");
    r.shows(&[(103.9, "0"), (104.5, "0>1 0.50"), (106.5, "1>2 0.50")]);
}

#[test]
fn phases_without_a_morph_the_first_image_shows() {
    let mut r = Rig::new("plain", &["remove sky.morph", "start sky"]);
    r.shows(&[(0.5, "0"), (2.5, "0"), (99.0, "0")]);
    r.say("vis logo from \"logo\" on c");
    r.say("start logo");
    r.shows(&[(100.0, "0"), (103.0, "0")]);
}

#[test]
fn phases_started_again_from_the_first_image() {
    let mut r = Rig::new("again", &["start sky"]);
    r.shows(&[(4.5, "1>2 0.50"), (5.5, "2")]);
    r.say("start sky");
    r.shows(&[(5.5, "0"), (5.9, "0"), (6.5, "0>1 0.50")]);
    // all in one pass
    r.say("stop sky and start sky");
    r.shows(&[(6.5, "0"), (8.5, "0>1 0.50"), (9.5, "1")]);
    r.say("remove sky and vis sky from \"space\" on c and morph sky every=2b and start sky");
    r.shows(&[(9.5, "0"), (10.5, "0>1 0.50")]);
}

#[test]
fn phases_a_pause_holds_and_a_resume_goes_on() {
    let mut r = Rig::new("pause", &["start sky"]);
    r.shows(&[(4.5, "1>2 0.50")]);
    r.say("pause sky");
    r.shows(&[(4.5, "1>2 0.50"), (4.9, "1>2 0.50"), (7.25, "1>2 0.50")]);
    r.say("resume sky");
    r.shows(&[
        (7.25, "1>2 0.50"),
        (7.5, "1>2 0.75"),
        (7.75, "2"),
        (8.25, "2>0 0.25"),
        (9.5, "0"),
    ]);
    // while an image stands
    r.say("pause sky");
    r.shows(&[(12.5, "0"), (21.5, "0")]);
    r.say("resume sky");
    r.shows(&[(21.9, "0"), (22.5, "0>1 0.50"), (23.5, "1")]);
    // both in one pass
    r.shows(&[(24.25, "1>2 0.25")]);
    r.say("pause sky and resume sky");
    r.shows(&[(24.25, "1>2 0.25"), (24.5, "1>2 0.50"), (26.5, "2>0 0.50")]);
    // a start ends a pause, from the first image
    r.say("pause sky");
    r.say("start sky");
    r.shows(&[(26.5, "0"), (28.5, "0>1 0.50")]);
}

// What is typed takes the beat being made, what is drawn the beat heard.
#[test]
fn phases_draw_what_is_heard() {
    let mut r = Rig::new("heard", &[]);
    r.clock_heard("c", 3.75, 4.25);
    r.say("start sky");
    // the change on 4 was before the start
    for (heard, want) in [(3.75, "0"), (4.5, "0"), (5.75, "0"), (6.5, "0>1 0.50")] {
        r.clock_heard("c", heard, heard + 0.5);
        assert_eq!(r.look(), want, "{heard}");
    }
    // paused at 8.5
    r.clock_heard("c", 8.0, 8.5);
    r.say("pause sky");
    for heard in [8.5, 8.75, 9.25] {
        r.clock_heard("c", heard, heard + 0.5);
        assert_eq!(r.look(), "1>2 0.50", "{heard}");
    }
    // on at 11.25: until that is heard it holds
    r.clock_heard("c", 10.75, 11.25);
    r.say("resume sky");
    for (heard, want) in [
        (10.75, "1>2 0.50"),
        (11.0, "1>2 0.50"),
        (11.25, "1>2 0.50"),
        (11.5, "1>2 0.75"),
        (11.75, "2"),
        (12.5, "2>0 0.50"),
    ] {
        r.clock_heard("c", heard, heard + 0.5);
        assert_eq!(r.look(), want, "{heard}");
    }
}

#[test]
fn phases_keep_counting_under_another() {
    let mut r = Rig::new("under", &["start sky"]);
    r.shows(&[(2.5, "0>1 0.50")]);
    // `d` is somewhere else altogether
    r.clock("d", 100.5);
    r.say("start moon");
    assert_eq!(r.look(), "0");
    r.clock("d", 102.25);
    r.shows(&[(3.5, "0>1 0.25"), (7.0, "0>1 0.25")]);
    // sky counted on: 4 and 6 have passed
    r.say("stop moon");
    r.shows(&[(7.5, "0"), (8.5, "0>1 0.50")]);
    // paused under another it holds, and goes on under it
    r.say("pause sky");
    r.clock("d", 200.5);
    r.say("start moon");
    r.shows(&[(9.5, "0"), (20.25, "0")]);
    r.say("resume sky");
    r.shows(&[(23.0, "0")]);
    r.say("stop moon");
    // the rest of the change, then 22
    r.shows(&[(23.5, "2"), (24.5, "2>0 0.50")]);
}

#[test]
fn phases_hold_while_the_clock_does() {
    let mut r = Rig::new("clockpause", &["start sky"]);
    r.shows(&[(2.5, "0>1 0.50")]);
    for _ in 0..5 {
        assert_eq!(r.look(), "0>1 0.50");
    }
    r.shows(&[(2.75, "0>1 0.75"), (3.0, "1")]);
}

#[test]
fn phases_a_clock_that_starts_again_starts_them_again() {
    let mut r = Rig::new("restart", &["start sky"]);
    r.shows(&[(4.5, "1>2 0.50")]);
    // the feed alone says so
    r.restart("c");
    assert_eq!(r.look(), "0");
    r.shows(&[(1.9, "0"), (2.5, "0>1 0.50"), (5.0, "2")]);
    // as typed
    r.say("stop c");
    r.restart("c");
    r.say("start c");
    r.restart("c");
    r.shows(&[(0.5, "0"), (2.5, "0>1 0.50")]);
    // the other clock's vis goes on
    r.clock("d", 0.5);
    r.say("start moon");
    r.clock("d", 2.5);
    r.restart("c");
    assert_eq!(r.look(), "0>1 0.50");
}

#[test]
fn phases_a_clock_not_told_of_yet_holds() {
    let mut r = Rig::new("unknown", &[]);
    let id = ctx(&r.cp, "c");
    r.beats.remove(&id);
    r.say("start sky");
    // (nothing was there before: the first image, or nothing yet)
    let first = r.look();
    assert!(["hold", "0"].contains(&first.as_str()), "{first}");
    r.shows(&[(0.25, "0")]);
    // to a clock made just now: what showed stays, and goes on there
    r.shows(&[(4.5, "1>2 0.50")]);
    run(&mut r.cp, &mut r.c, "clock e 60b");
    r.say("sky on e");
    let held = r.look();
    assert!(["hold", "1>2 0.50"].contains(&held.as_str()), "{held}");
    for (beat, want) in [(0.25, "1>2 0.50"), (0.9, "2"), (2.5, "2>0 0.50")] {
        r.clock("e", beat);
        assert_eq!(r.look(), want, "{beat}");
    }
}

#[test]
fn phases_new_timings_keep_what_shows() {
    let mut r = Rig::new("retime", &["start sky"]);
    // in a change: it ends (when exactly isn't said), the next is on 8
    r.shows(&[(4.5, "1>2 0.50")]);
    r.say("morph sky every=4b over=2b");
    r.shows(&[
        (4.5, "1>2 0.50"),
        (5.75, "2"),
        (7.9, "2"),
        (9.0, "2>0 0.50"),
    ]);
    // while an image stands
    r.shows(&[(11.0, "0")]);
    r.say("morph sky every=3b over=1b");
    r.shows(&[(11.5, "0"), (12.5, "0>1 0.50"), (15.5, "1>2 0.50")]);
    // `in` too: a period of 5 beats
    r.shows(&[(17.0, "2")]);
    r.say("morph sky every=1");
    r.say("sky in 5");
    r.shows(&[
        (17.0, "2"),
        (19.5, "2"),
        (20.5, "2>0 0.50"),
        (25.5, "0>1 0.50"),
    ]);
    // a new look at once
    r.say("morph sky pattern=wipe");
    match r.frame() {
        Some(Frame::Morph { morph, at, .. }) => {
            assert_eq!((morph.pattern, at.t), (Pattern::Wipe, 0.5));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn phases_new_timings_while_paused() {
    let mut r = Rig::new("retimepaused", &["start sky"]);
    r.shows(&[(2.5, "0>1 0.50")]);
    r.say("pause sky");
    r.shows(&[(3.5, "0>1 0.50")]);
    r.say("morph sky every=4b over=1b");
    r.shows(&[(3.5, "0>1 0.50"), (5.0, "0>1 0.50")]);
    r.say("morph sky every=5b");
    r.clock("d", 50.5);
    r.say("sky on d");
    assert_eq!(r.look(), "0>1 0.50");
    r.clock("d", 53.25);
    assert_eq!(r.look(), "0>1 0.50");
    r.say("resume sky");
    for (beat, want) in [
        (53.25, "0>1 0.50"),
        (53.5, "0>1 0.75"),
        (54.0, "1"),
        (55.5, "1>2 0.50"),
        (60.5, "2>0 0.50"),
    ] {
        r.clock("d", beat);
        assert_eq!(r.look(), want, "{beat}");
    }
}

#[test]
fn phases_another_clock_goes_on_from_what_shows() {
    let mut r = Rig::new("move", &["start sky"]);
    r.shows(&[(3.5, "1")]);
    r.clock("d", 100.25);
    r.say("sky on d");
    for (beat, want) in [
        (100.25, "1"),
        (101.9, "1"),
        (102.5, "1>2 0.50"),
        (104.5, "2>0 0.50"),
    ] {
        r.clock("d", beat);
        // `c` means nothing to it any more
        r.restart("c");
        assert_eq!(r.look(), want, "{beat}");
    }
}

#[test]
fn phases_other_images_begin_with_the_first() {
    let mut r = Rig::new("swap", &["start sky"]);
    r.shows(&[(5.5, "2")]);
    r.say("sky from \"sea\"");
    r.shows(&[(5.5, "0"), (6.5, "0>1 0.50"), (8.5, "1>0 0.50")]);
    // in the middle of a change
    r.say("sky from \"space\"");
    r.shows(&[(8.5, "0"), (9.9, "0"), (10.5, "0>1 0.50")]);
}

#[test]
fn phases_a_morph_given_while_it_plays_goes_on_from_its_image() {
    let mut r = Rig::new("added", &["remove sky.morph", "start sky"]);
    r.shows(&[(7.3, "0")]);
    r.say("morph sky every=2b over=1b");
    // not what it would have counted to by now
    r.shows(&[(7.3, "0"), (8.5, "0>1 0.50"), (10.5, "1>2 0.50")]);
}

#[test]
fn phases_a_morph_taken_away_leaves_the_nearer_image() {
    for (beat, near) in [(4.25, "1"), (4.75, "2"), (5.5, "2")] {
        let mut r = Rig::new(&format!("taken-{beat}"), &["start sky"]);
        r.at(beat);
        r.say("remove sky.morph");
        r.shows(&[(beat, near), (6.5, near), (31.0, near)]);
        // paused and resumed it is still that one
        r.say("pause sky");
        r.shows(&[(33.0, near)]);
        r.say("resume sky");
        r.shows(&[(33.5, near)]);
        // a new morph goes on from it
        r.say("morph sky every=2b");
        let next = if near == "1" { "1>2 0.50" } else { "2>0 0.50" };
        r.shows(&[(33.5, near), (34.5, next)]);
        // and a start is a start
        r.say("remove sky.morph");
        r.say("start sky");
        r.shows(&[(34.5, "0"), (40.0, "0")]);
    }
}

// ---- a clock that starts just after the move to it (the review) ----

/// `sky` halfway from image 1 to 2 on `c`, then `more`, then moved to `d`.
fn moved(name: &str, more: &[&str]) -> (Rig, String) {
    let mut r = Rig::new(name, &["start sky"]);
    r.shows(&[(4.5, "1>2 0.50")]);
    for line in more {
        r.say(line);
    }
    let was = r.look();
    r.say("sky on d");
    (r, was)
}

#[test]
fn phases_moved_to_a_clock_that_then_starts_keep_what_shows() {
    for (name, more, was) in [
        ("moved", &[][..], "1>2 0.50"),
        ("moved-paused", &["pause sky"], "1>2 0.50"),
        ("moved-plain", &["remove sky.morph"], "2"),
    ] {
        let (mut r, before) = moved(name, more);
        if name != "moved-plain" {
            assert_eq!(before, was, "{name}");
        }
        // the engine has the line's `start d` by the next pass
        r.restart("d");
        assert_eq!(r.look(), before, "{name}");
        r.clock("d", 0.25);
        let on = r.look();
        r.clock("d", 2.5);
        let later = r.look();
        if name == "moved" {
            // the rest of the change, and on with the next
            assert_eq!((on.as_str(), later.as_str()), ("1>2 0.75", "2>0 0.50"));
        } else {
            assert_eq!((on, later), (before.clone(), before), "{name}");
        }
    }
}

#[test]
fn phases_a_restart_long_after_the_move_begins_anew() {
    for (name, more) in [("late", &[][..]), ("late-plain", &["remove sky.morph"])] {
        let (mut r, _) = moved(name, more);
        r.restart("d");
        for pass in 0..20 {
            r.clock("d", 0.1 * f64::from(pass));
            r.look();
        }
        assert_ne!(r.look(), "0", "{name}");
        r.restart("d");
        assert_eq!(r.look(), "0", "{name}");
        r.clock("d", 2.5);
        let then = if name == "late" { "0>1 0.50" } else { "0" };
        assert_eq!(r.look(), then, "{name}");
    }
}

// ---- the images, decoded as they are needed ----

/// PNG files of one row: 1, 2 and 3 pixels wide.
const ROWS: [&[u8]; 3] = [
    b"\x89PNG\x0d\x0a\x1a\x0a\x00\x00\x00\x0dIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x02\x00\x00\x00\x90wS\xde\x00\x00\x00\x0fIDATx\x01\x01\x04\x00\xfb\xff\x00\x0a\x14\x1e\x00h\x00=\xe8\x0c\xbb\x83\x00\x00\x00\x00IEND\xaeB`\x82",
    b"\x89PNG\x0d\x0a\x1a\x0a\x00\x00\x00\x0dIHDR\x00\x00\x00\x02\x00\x00\x00\x01\x08\x02\x00\x00\x00{@\xe8\xdd\x00\x00\x00\x12IDATx\x01\x01\x07\x00\xf8\xff\x00\x0a\x14\x1e\x0a\x14\x1e\x01\x83\x00y\xc9\x15\xd1\x83\x00\x00\x00\x00IEND\xaeB`\x82",
    b"\x89PNG\x0d\x0a\x1a\x0a\x00\x00\x00\x0dIHDR\x00\x00\x00\x03\x00\x00\x00\x01\x08\x02\x00\x00\x00\x94\x82\x83\xe3\x00\x00\x00\x15IDATx\x01\x01\x0a\x00\xf5\xff\x00\x0a\x14\x1e\x0a\x14\x1e\x0a\x14\x1e\x03R\x00\xb5\x1e(G\xc2\x00\x00\x00\x00IEND\xaeB`\x82",
];

const LONG: Duration = Duration::from_secs(20);

/// Images 0, 2 and 3 of a collection, 1, 2 and 3 wide; 1 is broken, 4 isn't
/// there.
fn five(name: &str) -> (Pics, Arc<[PathBuf]>) {
    let pics = Pics::new(name);
    let path = |i: usize| pics.0.join(format!("{i}.png"));
    for (i, row) in [0, 2, 3].into_iter().zip(ROWS) {
        std::fs::write(path(i), row).unwrap();
    }
    std::fs::write(path(1), &ROWS[0][..20]).unwrap();
    let files = (0..5).map(path).collect();
    (pics, files)
}

#[test]
fn loader_decodes_what_is_asked_for_and_nothing_else() {
    let (_pics, files) = five("asked");
    let (ask, got) = decoder(files);
    // nothing by itself
    assert!(got.recv_timeout(Duration::from_millis(50)).is_err());
    for (at, width) in [(3, 3), (0, 1), (2, 2), (0, 1)] {
        ask.send(at).unwrap();
        let (which, picture) = got.recv_timeout(LONG).expect("an answer");
        let picture = picture.expect("a picture");
        assert_eq!((which, picture.width, picture.height), (at, width, 1));
        assert_eq!(picture.get(0, 0), [10, 20, 30]);
    }
    // broken or missing: an error, and the next one still comes
    for at in [1, 4] {
        ask.send(at).unwrap();
        let (which, picture) = got.recv_timeout(LONG).expect("an answer");
        assert_eq!(which, at);
        assert!(!picture.expect_err("no picture").is_empty());
    }
    ask.send(2).unwrap();
    let (which, picture) = got.recv_timeout(LONG).expect("an answer");
    assert!(which == 2 && picture.is_ok());
    assert!(got.recv_timeout(Duration::from_millis(50)).is_err());
}

#[test]
fn loader_ends_when_nobody_asks_any_more() {
    let (_pics, files) = five("ends");
    let (ask, got) = decoder(files);
    ask.send(0).unwrap();
    drop(ask);
    // what was asked for still comes, then no more, ever
    assert!(got.recv_timeout(LONG).is_ok());
    let end = got.recv_timeout(LONG).expect_err("it has ended");
    assert_eq!(end, mpsc::RecvTimeoutError::Disconnected);
}

#[test]
fn loader_shows_the_next_image_for_a_broken_one() {
    let loader = |bad: &[bool]| Loader {
        bad: bad.to_vec(),
        ..Loader::default()
    };
    let instead = |bad: &[bool]| -> Vec<usize> {
        let l = loader(bad);
        assert!(!l.hopeless(), "{bad:?}");
        (0..bad.len()).map(|at| l.instead(at)).collect()
    };
    assert_eq!(instead(&[false, false, false]), [0, 1, 2]);
    assert_eq!(instead(&[false, true, false]), [0, 2, 2]);
    assert_eq!(instead(&[false, true, true, false]), [0, 3, 3, 3]);
    // round the end
    assert_eq!(instead(&[true, false, true, true]), [1, 1, 1, 1]);
    assert!(loader(&[true, true]).hopeless());
    assert!(loader(&[true]).hopeless());
}
