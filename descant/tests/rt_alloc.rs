//! Real-time safety as a test (README §1.2): nothing reachable from
//! `Conductor::apply`, `Conductor::render` or `Conductor::publish` allocates
//! or frees.
//!
//! A counting global allocator is armed only on this test's thread, and only
//! around the calls the audio callback makes (`apply` for each queued
//! command, then `render`, then `publish`). Parsing, garbage draining and track building run
//! unarmed, as they do on the REPL thread. This file is its own crate, so the
//! `unsafe impl GlobalAlloc` doesn't touch `#![forbid(unsafe_code)]` in Descant.
//!
//! When a feature adds commands, add lines that exercise them to `SCENARIO`.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use descant::audio_processing::commands::queue::cmd_queue;
use descant::audio_processing::commands::{CmdProcessor, EngineState, TempoId};
use descant::audio_processing::engine::Conductor;
use descant::file_parsing::AudioFile;

struct Counting;

thread_local! {
    static ARMED: Cell<bool> = const { Cell::new(false) };
    static ALLOCS: Cell<usize> = const { Cell::new(0) };
    static FREES: Cell<usize> = const { Cell::new(0) };
}

fn count(which: &'static std::thread::LocalKey<Cell<usize>>) {
    // try_with: the allocator also runs during thread teardown
    if ARMED.try_with(Cell::get).unwrap_or(false) {
        let _ = which.try_with(|c| c.set(c.get() + 1));
    }
}

// SAFETY: forwards every call unchanged to the system allocator; the
// bookkeeping only touches const-initialised thread-locals, which don't
// allocate.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(&ALLOCS);
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count(&ALLOCS);
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        count(&FREES);
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        count(&ALLOCS);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

/// Runs `f` armed; returns (allocations, frees) it made on this thread.
fn armed<R>(f: impl FnOnce() -> R) -> (R, usize, usize) {
    ALLOCS.with(|c| c.set(0));
    FREES.with(|c| c.set(0));
    ARMED.with(|a| a.set(true));
    let r = f();
    ARMED.with(|a| a.set(false));
    (r, ALLOCS.with(Cell::get), FREES.with(Cell::get))
}

const RATE: u32 = 48_000;
const CHANNELS: usize = 2;
/// One callback's worth of frames, as with a 128-frame device buffer.
const BLOCK: usize = 128;
/// Callbacks rendered after each line: about 0.34 s, so steps, lfos and
/// envelopes on a 120b clock get to fire.
const BLOCKS_PER_LINE: usize = 128;

/// Mono test tracks: a decaying sine, long enough to loop and shift.
fn tracks() -> Vec<AudioFile> {
    ["kick", "rim1", "shaker", "snare"]
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let freq = 60.0 * (i + 1) as f32;
            let samples = (0..RATE as usize / 2)
                .map(|n| {
                    let t = n as f32 / RATE as f32;
                    (std::f32::consts::TAU * freq * t).sin() * (-4.0 * t).exp() * 0.5
                })
                .collect();
            AudioFile::new(name, "wav", RATE, 1, 16, samples)
        })
        .collect()
}

/// Lines in the order a session would type them, covering voices, seqs,
/// receivers, pitch/stretch through the shifter and the grains, choirs,
/// ping-pong loops, lfos, envelopes, voice and group effects, buffers, and
/// removal of each.
const SCENARIO: &[&str] = &[
    "voice kick from \"kick\" on main",
    "kick { seq four 1 2 3 4 }",
    "start kick",
    "voice snare from \"snare\" gain=0.6",
    "snare { seq back 2 4 }",
    "start snare",
    "voice rim from \"rim1\" gain=0.5 shift=spectral",
    "rim { seq q 1 2 3 4 }",
    "start rim",
    "rim pitch=0.5",
    "rim pitch=2 over 4",
    // glide curves (GLDa): a voice parameter, a seq's feel, a tempo
    "rim gain=0.4 over 1b exp(6)",
    "rim.q chance=80 over 1b inout",
    "clock main 130b over 4b smooth",
    "rim stretch=0.5",
    "rim shift=grains",
    "rim shift=spectral window=250ms",
    "rim window=90ms",
    "rim choir=4 choirmode=sim intonation=0.8",
    "rim { seq f steps=16 grid=16 in 4 }",
    "rim choir=1 stretch=1 pitch=1",
    "rim { lfo vib to=pitch depth=50c freq=6hz }",
    "rim.vib depth=7st freq=4b shape=tri",
    "remove rim.vib",
    // random lfo settings (RNDd): drawn per cycle, edited in place
    "rim { lfo rw to=pan depth=rand(0.2, 0.8) freq=pick(1b, 2b) seed=3 }",
    "rim.rw freq=rand(0.5hz, 2hz)",
    "rim.rw offset=rand(-0.2, 0.2, 0.1)",
    "rim.rw seed=8",
    "rim.rw depth=pick(0.1, 0.5) offset=0",
    "rim.rw depth=0.4 over 1b",
    "rim.rw depth=0.2 over 1b sine",
    "rim.rw freq=3b depth=rand(0.3, 0.9)",
    "remove rim.rw",
    "rim { env drop to=pitch depth=-12st decay=200ms sustain=0 }",
    "remove rim.drop",
    "rim.q | melo rim 60 63 67 72",
    "rim.f | melo rim 60 63 67 72 order=random",
    "rim.f | melo rim 60 63 67 72 order=urn",
    "rim.f | melo rim 60 63 67 72 order=walk",
    "rim.f | melo rim 60 63 67 72 order=urn rand=0.3",
    // tunings (TUNa): degrees on a tuned voice, a glide, a restate during
    // it, an instant change, taking a tuning away, a group's tuning, removal
    "tuning t19 edo=19",
    "voice tv from \"kick\" tuning=t19",
    "tv { seq deg 1 2 3 4 | melo tv 0 7 19 -5 3.5 }",
    "start tv",
    "t19 edo=24 over 2b",
    "t19 edo=19 over 1b s(6)",
    "t19 edo=12 over 4b",
    "t19 ratios=\"9/8 5/4 4/3 3/2\" root=a3 period=2",
    "tv tuning=none",
    "tv tuning=t19",
    "tuning ji cents=\"204 386 498 702\"",
    "group tg tuning=ji",
    // a member with no tuning of its own plays degrees of the group's, and
    // follows it while it glides
    "voice tm from \"kick\"",
    "tg { tm }",
    "tm { seq deg 1 2 3 4 | melo tm 0 7 19 -5 3.5 }",
    "start tg",
    "ji ratios=\"9/8 5/4 3/2\" over 2b",
    "ji cents=\"100 200 300 400\" over 1b",
    "tg tuning=none",
    "tg tuning=ji",
    "remove tm",
    "tg tuning=none",
    "remove tg",
    "remove ji",
    "remove t19",
    // an env that draws on every hit of the fast seq (RNDb)
    "rim { env rl attack=2ms decay=rand(10ms, 80ms, 10ms) sustain=rand(0.2, 0.6) hold=pick(0.5b, 1b, 2b) release=pick(20ms, 60ms) depth=rand(0.5, 1) seed=5 }",
    "rim.rl seed=9",
    "rim.rl hold=rand(0.25b, 1b, 0.25b) decay=pick(20ms, 40ms)",
    "remove rim.rl",
    // random parameter values (RNDc): on each hit, on a clock, counted on
    // another clock, gliding, replaced, and ended by a plain value
    "rim pan=pick(-0.5, 0, 0.5)",
    "rim gain=(rand(0.3, 0.8) every 1b)",
    "rim rate=(rand(0.9, 1.1) every 1b by main)",
    "rim pan=(rand(-0.5, 0.5, 0.25) every 2b over 1b)",
    "rim pan=(pick(-0.3, 0.3) every 1b over 0.5b)",
    "rim pan=(rand(-0.5, 0.5) every 1b over 0.5b out(2))",
    "rim pan=0 gain=0.5 rate=1",
    // range glides (GLDb): from a fixed value, retargeted in place with a
    // step, an every and a curve, on a stopped voice (made with one), and a
    // `thenif` dropped when the random value is ended
    "rim gain=rand(0.2, 0.8) over 1b",
    "rim gain=rand(0.3, 0.6, 0.1) over 2b exp",
    "rim gain=(rand(0.3, 0.6, 0.05) every 1b over 0.5b) over 1b",
    "rim pan=rand(-0.5, 0.5) over 4b thenif rim stretch=1",
    "rim pan=0",
    // a `thenif` with no glide on its left: it watches what that side names,
    // and drops when the object is removed (REQ-154)
    "voice tmp from \"kick\"",
    "rim gain=0.5 over 1b then start tmp thenif start kick",
    "remove tmp",
    // the same, the removal waiting too: the engine drops the nested entry
    // itself and says so (W105)
    "clock wc 1000f",
    "start wc",
    "rim { lfo gone to=pan depth=0.3 freq=2hz }",
    "rim gain=0.4 over 4b then rim.gone depth=0.1 thenif start kick",
    // an lfo: the mirror here never hears that it went, and `all` skips it
    "wait 1 by wc then remove rim.gone",
    // `thenif wait`: one watched entry holding only the wait
    "rim gain=0.6 over 0.5b thenif wait 1 by wc then start kick",
    "voice rg from \"kick\" gain=rand(0.2, 0.4) over 1b",
    "rg gain=rand(0.5, 0.6, 0.02) over 1b",
    "remove rg",
    // a maker dropped when it comes due (`swa` is not made yet) sweeps out
    // the line waiting on what it would have made (REQ-156); an lfo, which
    // `all` skips, since the mirror here never hears that it went
    "wait 200 by wc then voice swa from \"kick\"",
    "wait 20 by wc then swa { lfo swl to=pan depth=0.3 freq=2hz }",
    "wait 40 by wc then swa.swl depth=0.1",
    // waiting lines that regroup one voice in another order than typed
    // (REQ-160): taken out of a group it has not joined yet, moved by a line
    // due before an earlier one, and a group removed with what is in it
    "group gra on wc { voice gmv from \"kick\" }",
    "group grb on wc { voice gmw from \"kick\" }",
    "wait 60 by wc then grb { gra.gmv }",
    "wait 20 by wc then ungroup grb.gmv",
    "wait 30 by wc then group grc on wc { gmv }",
    // a waiting join keeps a seq on the clock it names (the engine reads a
    // flag on each of the voice's processes)
    "voice gmq from \"kick\"",
    "gmq { seq q on main 1 2 }",
    "wait 35 by wc then group grd on wc { gmq }",
    "gra gain=0.9",
    "gra gain=1",
    "remove grb",
    // a waiting effect that fires after ones typed later: the chain is by
    // then bigger than the room the line brought (REQ-159). The wait is 40000
    // frames, two lines and a bit
    "voice roomy from \"kick\"",
    "wait 40 by wc then roomy { filter ra }",
    "roomy { filter rb }",
    "roomy { filter rc }",
    "roomy.rb cutoff=500",
    "voice pp from \"shaker\" loop=pingpong loopstart=0.1 loopend=0.2",
    "start pp",
    "pp bounce=5ms pitch=0.5",
    "snare { filter lo type=lp cutoff=800 q=4 }",
    "snare { lfo sweep to=lo.cutoff depth=2 freq=4b }",
    "snare { drive dir amount=24 mix=0.1 }",
    "snare { crush bit bits=4 down=6 }",
    "snare { loud ear phon=60 }",
    "snare.ear phon=20 over 1b",
    "snare { lfo wob to=ear.phon depth=10 freq=4b }",
    "snare.ear amount=0.5 max=12db",
    "snare { env amp decay=60ms sustain=0 }",
    "snare.lo cutoff=rand(400, 4000)",
    "snare.lo cutoff=(rand(400, 4000) every 1b over 0.5b)",
    "snare.lo q=pick(1, 2, 4)",
    "snare.lo cutoff=800 q=1",
    "snare.amp attack=40ms decay=100ms sustain=0.5 hold=80ms release=200ms",
    // range glides of an fx parameter, of env settings (random, plain, a
    // step) and of lfo settings
    "snare.lo cutoff=rand(200, 900) over 1b log",
    "snare.lo cutoff=rand(300, 1200, 100) over 1b",
    "snare.amp attack=rand(1ms, 20ms) decay=rand(50ms, 200ms) release=100ms over 1b",
    "snare.amp decay=rand(60ms, 90ms, 10ms) over 1b thenif snare.amp sustain=0.2 over 1b",
    "snare.amp hold=rand(20ms, 40ms) depth=0.5 over 1b",
    "snare.sweep depth=rand(1, 2) over 1b",
    "snare.sweep offset=rand(-1, 1, 0.5) freq=rand(3b, 5b) over 1b",
    "snare.sweep depth=rand(0.5, 1) over 1b sine",
    "pause snare.sweep",
    "resume snare.sweep",
    "remove snare.sweep snare.lo snare.dir snare.bit snare.amp snare.ear",
    "group drums { kick; snare }",
    "start drums",
    "drums gain=rand(0.5, 1)",
    "drums gain=(pick(0.5, 1) every 1b over 0.5b)",
    "drums gain=1",
    "drums gain=rand(0.5, 1) over 1b",
    "drums gain=rand(0.2, 0.4) over 1b smooth",
    "drums gain=1",
    "drums { filter dark type=lp cutoff=500 }",
    "drums.dark cutoff=6000 over 8",
    "drums { loud gear phon=40 max=12db }",
    "drums.gear phon=70 over 1b",
    "drums gain=0.2 over 1b log",
    "drums.dark cutoff=1000 over 1b smoother",
    "buffer loop from=drums length=4b on main",
    "voice re from loop rate=0.5 loop=forward",
    "start loop re",
    "re pitch=0.5",
    "buffer loop loop=yes live=yes",
    "re pitch=2",
    "remove drums.dark drums.gear",
    // a comp (COMP): a sidechain on a voice and on a group, post and pre
    // keys, glides, the key changed and taken away, a key removed, a keyed
    // comp removed, and a keyed comp whose owner goes
    "snare { comp pump thresh=-24db ratio=4 attack=5ms release=200ms sidechain=kick }",
    "snare.pump sidechain=drums tap=pre",
    "snare.pump tap=post",
    "snare.pump tap=pre",
    "snare.pump sidechain=re",
    "snare.pump tap=post thresh=-18db knee=3 schp=120 over 1b",
    "snare.pump attack=1ms release=0.3s ratio=8 mix=0.8 gain=2db",
    "drums { comp gp thresh=-20db sidechain=re }",
    "drums.gp sidechain=none",
    "drums.gp sidechain=kick tap=pre",
    "voice tk from \"kick\"",
    "start tk",
    "snare.pump sidechain=tk",
    "remove tk",
    "snare.pump sidechain=kick",
    "remove snare.pump drums.gp",
    "voice co from \"kick\"",
    "co { comp mine sidechain=kick }",
    "start co",
    "remove co",
    "stop all",
    "start main",
    "start drums",
    // a script's spectral voice gets its shifters like a typed one (SHFIX).
    // The placeholders stand for files the test writes: `source` at the
    // prompt, `run_script` (`--script`: apply_lines), and a timed script
    // whose later segment moves the pitch of an existing spectral voice
    SOURCE_LINE,
    "voice vs from \"kick\" shift=spectral",
    RUN_LINE,
    // the timed script removes this voice and then its clock (REQ-152)
    "clock rmc 500f",
    "voice rmv from \"kick\" on rmc",
    TIMED_LINE,
    // waves (WAVa): oscillators, glides, choir, lfo and env targets, melo
    // notes, stop/pause, a source added later, and removal
    "voice organ { wave s1 freq=a3; wave s2 shape=saw freq=220 pw=0.3 }",
    "start organ",
    "organ.s2 freq=330 over 2",
    "organ.s2 freq=rand(200, 400, 10) over 1b",
    "organ.s2 freq=rand(250, 500) over 1b",
    "organ.s2 gain=rand(0.2, 0.5)",
    "organ.s2 freq=(rand(200hz, 400hz) every 1b over 0.5b)",
    "organ.s2 gain=0.3 freq=330",
    "organ { wave s3 shape=square pw=0.25 }",
    "organ { wave hat shape=noise gain=-12db }",
    "organ.s3 shape=tri retrig=no",
    "organ choir=3 intonation=0.7",
    "organ { lfo wob to=s2.freq depth=0.5 freq=4hz }",
    "organ { env pluck to=s1.gain decay=100ms sustain=0 }",
    "organ { seq t 1 2 3 4 }",
    "organ.t | melo organ 60 63 67",
    "pause organ.s3",
    "resume organ.s3",
    "stop organ.s1",
    "start organ.s1",
    "voice organ from \"kick\"",
    // waiting lines that name a wave: one that runs, a wave made in a staged
    // part, and one dropped when its wave is removed
    "organ.s2 freq=300 at 1",
    "organ.s2 gain=0.5 over 1b then organ { wave late }",
    "organ.s3 gain=0.4 at 4",
    "organ.s2 freq=200 over 1b thenif organ.s2 gain=0.3",
    "remove organ.wob organ.pluck organ.s3",
    // table waves (WAVb): a table cut from a track, a glide of pos, a new
    // source and a new cut (each builds on the command thread and retires
    // the old table), lfo and env on pos, a switch away and back, removal
    "voice pad { wave t shape=table from \"kick\" slices=4 }",
    "start pad",
    "pad.t pos=1 over 2",
    "pad.t from=\"snare\"",
    "pad { lfo sweep to=t.pos depth=0.5 freq=2hz }",
    "pad { env swell to=t.pos depth=0.5 decay=100ms sustain=0 }",
    "pad.t frames=512",
    "pad.t shape=saw",
    "pad.t shape=table",
    "pad { wave u shape=table from \"shaker\" slices=2 pos=0.5 }",
    "remove pad.sweep pad.swell",
    "remove pad.u",
    "remove pad",
    // FM (WAVc): a modulator that isn't heard, a carrier that follows it, an
    // index glide, an lfo on the ratio, the link cut and made again, the
    // modulator heard, the mode switched both ways, removal
    "voice bell { wave m ratio=3.5 out=no }",
    "bell { wave c fm=m index=4 }",
    "start bell",
    "bell.c index=0.5 over 2",
    "bell { lfo wob to=m.ratio depth=0.1 freq=1hz }",
    "bell.c fm=none",
    "bell.c fm=m",
    "bell.m out=yes",
    "bell.m ratio=none",
    "bell.m ratio=2",
    "remove bell.wob",
    "remove bell.c",
    "remove bell",
    "voice ep { wave a ratio=1 out=no; wave b ratio=14 out=no gain=0.3; wave c fm=a+b index=2 fb=0.5 }",
    "start ep",
    "ep.c fb=1.5 over 2",
    "ep.c fm=b",
    "ep.c fm=a+b",
    "ep { lfo w to=c.fb depth=0.3 freq=1hz }",
    "remove ep.w",
    "remove ep.b",
    "ep.a ratio=3/2",
    "remove ep",
    // the Elliptic-BLEP resampler (HPR): a loop at speed, a glide through
    // 1x, the method switched, and a choir of them
    "voice fast from \"shaker\" resample=iir rate=2.5 loop=forward",
    "start fast",
    "fast rate=0.6 over 2",
    "fast resample=cubic",
    "fast resample=iir choir=3 intonation=0.6",
    "fast rate=-1.7 loop=pingpong",
    "start fast",
    "remove fast",
    "remove organ",
    "remove re pp rim",
    "remove drums",
    "remove sp rs vs",
];

const SOURCE_LINE: &str = "source (the test's script)";
const RUN_LINE: &str = "run_script (the test's script)";
const TIMED_LINE: &str = "run_script (the test's timed script)";
const SOURCE_SCRIPT: &str =
    "voice sp from \"kick\" shift=spectral pitch=3st\nstart sp\nsp stretch=0.8\n";
const RUN_SCRIPT: &str =
    "voice rs from \"kick\" shift=spectral pitch=2st\nstart rs\nrs pitch=3st\n";
const TIMED_SCRIPT: &str = "wait 1\nvs pitch=1.5\nwait 1\nvs stretch=0.8\nremove rmv\nremove rmc\n";

#[test]
fn apply_and_render_never_allocate() {
    let tracks = tracks();
    let map: HashMap<String, AudioFile> = tracks
        .iter()
        .map(|af| (af.file_name.clone(), af.clone()))
        .collect();
    let mut cp = CmdProcessor::new(EngineState::new(tracks, CHANNELS));
    let mut conductor = Conductor::prepare(CHANNELS, map);
    let mut rx = conductor
        .take_rx()
        .expect("fresh conductor keeps its queue ends");
    let (mut tx, mut commands) = cmd_queue(1024);
    let mut out = vec![0.0f32; BLOCK * CHANNELS];

    let boot = cp.boot();
    tx.try_push(boot).ok().expect("empty queue has room");

    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"));
    let write = |name: &str, text: &str| {
        let path = dir.join(name);
        std::fs::write(&path, text).expect("write the script");
        path
    };
    let source = write("rt_alloc_source.dsc", SOURCE_SCRIPT);
    let run = write("rt_alloc_run.dsc", RUN_SCRIPT);
    let timed = write("rt_alloc_timed.dsc", TIMED_SCRIPT);

    let feed = conductor.feed();
    let mut failures = Vec::new();
    let mut peak = 0.0f32;
    for line in std::iter::once("(boot)").chain(SCENARIO.iter().copied()) {
        let parsed = if line == "(boot)" {
            Ok(None)
        } else if line == SOURCE_LINE {
            cp.submit(&format!("source \"{}\"", source.display()), &mut tx)
        } else if line == RUN_LINE || line == TIMED_LINE {
            let path = if line == RUN_LINE { &run } else { &timed };
            cp.run_script(path, &mut tx).map(|()| None)
        } else {
            cp.submit(line, &mut tx)
        };
        if let Err(e) = parsed {
            panic!("scenario line '{line}' doesn't parse: {e}");
        }
        // the callback: drain the command queue, then render
        let ((), a, f) = armed(|| {
            while let Some(cmd) = commands.try_pop() {
                conductor.apply(cmd);
            }
        });
        if a + f > 0 {
            failures.push(format!("apply  '{line}': {a} allocs, {f} frees"));
        }
        let (mut ra, mut rf) = (0, 0);
        let mut told = (0, 0);
        for _ in 0..BLOCKS_PER_LINE {
            let ((), a, f) = armed(|| conductor.render(&mut out, CHANNELS));
            ra += a;
            rf += f;
            // what it tells the visuals (VIS)
            let started = Instant::now();
            let ((), a, f) = armed(|| conductor.publish(started, BLOCK));
            told.0 += a;
            told.1 += f;
            peak = out.iter().fold(peak, |m, s| m.max(s.abs()));
            // the REPL thread's side, unarmed
            rx.drain_garbage();
            while rx.events.pop().is_ok() {}
        }
        if ra + rf > 0 {
            failures.push(format!("render after '{line}': {ra} allocs, {rf} frees"));
        }
        if told != (0, 0) {
            let (a, f) = told;
            failures.push(format!("publish after '{line}': {a} allocs, {f} frees"));
        }
    }

    // `main`, the first clock there is
    let told = feed.read(TempoId(0), Instant::now(), Duration::ZERO);
    assert!(told.is_some(), "nothing was told of main");

    // a scenario that renders silence would pass without testing anything
    assert!(peak > 0.01, "the scenario rendered silence (peak {peak})");
    assert!(
        failures.is_empty(),
        "the audio thread allocated or freed (README §1.2):\n  {}",
        failures.join("\n  ")
    );
}

#[test]
fn the_counter_sees_allocations_and_frees() {
    let (v, a, f) = armed(|| vec![0u8; 64]);
    assert_eq!((a, f), (1, 0));
    let ((), a, f) = armed(|| drop(v));
    assert_eq!((a, f), (0, 1));
}
