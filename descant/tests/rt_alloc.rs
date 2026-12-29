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
use descant::audio_processing::dsc_time::sample_rate;
use descant::audio_processing::engine::{Conductor, Event};
use descant::file_parsing::AudioFile;

struct Counting;

thread_local! {
    static ARMED: Cell<bool> = const { Cell::new(false) };
    static ALLOCS: Cell<usize> = const { Cell::new(0) };
    static FREES: Cell<usize> = const { Cell::new(0) };
    /// Bytes this thread holds, armed or not.
    static HELD: Cell<isize> = const { Cell::new(0) };
}

fn count(which: &'static std::thread::LocalKey<Cell<usize>>) {
    // try_with: the allocator also runs during thread teardown
    if ARMED.try_with(Cell::get).unwrap_or(false) {
        let _ = which.try_with(|c| c.set(c.get() + 1));
    }
}

fn hold(bytes: isize) {
    let _ = HELD.try_with(|c| c.set(c.get() + bytes));
}

// SAFETY: forwards every call unchanged to the system allocator; the
// bookkeeping only touches const-initialised thread-locals, which don't
// allocate.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(&ALLOCS);
        hold(layout.size() as isize);
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count(&ALLOCS);
        hold(layout.size() as isize);
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        count(&FREES);
        hold(-(layout.size() as isize));
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        count(&ALLOCS);
        hold(new_size as isize - layout.size() as isize);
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
    "rim { lfo rw to=pan depth=(roll(0.2, 0.8) every note) freq=(pick(1b, 2b) every note) seed=3 }",
    "rim.rw freq=(roll(0.5hz, 2hz) every note)",
    "rim.rw offset=(roll(-0.2, 0.2, 0.1) every note)",
    "rim.rw seed=8",
    "rim.rw depth=(pick(0.1, 0.5) every note) offset=0",
    "rim.rw depth=0.4 over 1b",
    "rim.rw depth=0.2 over 1b sine",
    "rim.rw freq=3b depth=(roll(0.3, 0.9) every note)",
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
    "rim { env rl attack=2ms decay=(roll(10ms, 80ms, 10ms) every note) sustain=(roll(0.2, 0.6) every note) hold=(pick(0.5b, 1b, 2b) every note) release=(pick(20ms, 60ms) every note) depth=(roll(0.5, 1) every note) seed=5 }",
    "rim.rl seed=9",
    "rim.rl hold=(roll(0.25b, 1b, 0.25b) every note) decay=(pick(20ms, 40ms) every note)",
    "remove rim.rl",
    // random parameter values (RNDc): on each hit, on a clock, counted on
    // another clock, gliding, replaced, and ended by a plain value
    "rim pan=(pick(-0.5, 0, 0.5) every note)",
    "rim gain=(roll(0.3, 0.8) every 1b)",
    "rim rate=(roll(0.9, 1.1) every 1b by main)",
    "rim pan=(roll(-0.5, 0.5, 0.25) every 2b over 1b)",
    "rim pan=(pick(-0.3, 0.3) every 1b over 0.5b)",
    "rim pan=(roll(-0.5, 0.5) every 1b over 0.5b out(2))",
    "rim pan=0 gain=0.5 rate=1",
    // range glides (GLDb): from a fixed value, retargeted in place with a
    // step, an every and a curve, on a stopped voice (made with one), and a
    // `thenif` dropped when the random value is ended
    "rim gain=(roll(0.2, 0.8) every note) over 1b",
    "rim gain=(roll(0.3, 0.6, 0.1) every note) over 2b exp",
    "rim gain=(roll(0.3, 0.6, 0.05) every 1b over 0.5b) over 1b",
    "rim pan=(roll(-0.5, 0.5) every note) over 4b thenif rim stretch=1",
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
    // lines due on a beat, applied before the seq plays its step there (ONBEAT)
    "voice ob from \"kick\" on wc",
    "ob { seq s 1 2 in 2 | melo ob 60 67 }",
    "start ob at 2",
    "pause ob.s at 2 by wc",
    "resume ob.s and ob.s 1 1.5 | trig at 2 by wc",
    "remove ob",
    "voice rg from \"kick\" gain=(roll(0.2, 0.4) every note) over 1b",
    "rg gain=(roll(0.5, 0.6, 0.02) every note) over 1b",
    "remove rg",
    // a maker dropped when it comes due (`swa` is not made yet) sweeps out
    // the line waiting on what it would have made (REQ-156); an lfo, which
    // `all` skips, since the mirror here never hears that it went
    "wait 200 by wc then voice swa from \"kick\"",
    "wait 20 by wc then swa { lfo swl to=pan depth=0.3 freq=2hz }",
    "wait 40 by wc then swa.swl depth=0.1",
    // waiting lines that regroup one voice in another order than typed
    // (REQ-160): taken out of a group it has not joined yet, put in one by a
    // line due before an earlier one, and a group removed with what is in it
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
    "snare.lo cutoff=(roll(400, 4000) every note)",
    "snare.lo cutoff=(roll(400, 4000) every 1b over 0.5b)",
    "snare.lo q=(pick(1, 2, 4) every note)",
    "snare.lo cutoff=800 q=1",
    "snare.amp attack=40ms decay=100ms sustain=0.5 hold=80ms release=200ms",
    // range glides of an fx parameter, of env settings (random, plain, a
    // step) and of lfo settings
    "snare.lo cutoff=(roll(200, 900) every note) over 1b log",
    "snare.lo cutoff=(roll(300, 1200, 100) every note) over 1b",
    "snare.amp attack=(roll(1ms, 20ms) every note) decay=(roll(50ms, 200ms) every note) release=100ms over 1b",
    "snare.amp decay=(roll(60ms, 90ms, 10ms) every note) over 1b thenif snare.amp sustain=0.2 over 1b",
    "snare.amp hold=(roll(20ms, 40ms) every note) depth=0.5 over 1b",
    "snare.sweep depth=(roll(1, 2) every note) over 1b",
    "snare.sweep offset=(roll(-1, 1, 0.5) every note) freq=(roll(3b, 5b) every note) over 1b",
    "snare.sweep depth=(roll(0.5, 1) every note) over 1b sine",
    "pause snare.sweep",
    "resume snare.sweep",
    "remove snare.sweep snare.lo snare.dir snare.bit snare.amp snare.ear",
    "group drums { kick; snare }",
    "start drums",
    "drums gain=(roll(0.5, 1) every note)",
    "drums gain=(pick(0.5, 1) every 1b over 0.5b)",
    "drums gain=1",
    "drums gain=(roll(0.5, 1) every note) over 1b",
    "drums gain=(roll(0.2, 0.4) every note) over 1b smooth",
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
    // delay and cut (SPACEa): made, each setting edited, a new length, glides,
    // random values, modulation, made and changed by waiting lines, stop and
    // ring, `cut`, `cut NAME`, removal while ringing, a waiting line dropped.
    // Here, ahead of the timed script: its `remove rmv` is never told to the
    // mirror, so a later `cut` of everything would name a voice that is gone
    "voice dl from \"kick\" loop=forward",
    "dl { delay d }",
    "start dl",
    "dl.d time=90ms",
    "dl.d time=0.5b",
    "dl.d fb=0.8",
    "dl.d tone=2000",
    "dl.d tone=20000",
    "dl.d pingpong=yes",
    "dl.d mix=0.5 gain=0.8",
    "dl.d length=8s",
    "dl.d time=1b fb=0.5 over 1b",
    "dl.d time=(roll(100ms, 200ms) every note)",
    "dl.d time=(pick(0.25b, 0.5b) every 1b)",
    "dl { lfo dw to=d.time depth=4ms freq=3s }",
    "dl { env de to=d.time depth=2ms decay=100ms sustain=0 }",
    "dl { delay e time=15ms fb=0 mix=0.5 }",
    "stop dl",
    "dl.d fb=0 over 1b",
    "start dl",
    "pause dl",
    "resume dl",
    "stop dl.d",
    "start dl.d",
    "pause dl.d",
    "resume dl.d",
    "remove dl.e",
    "group dg { voice dm from \"kick\" loop=forward }",
    "dg { delay g }",
    "dg.dm { delay h }",
    "start dg",
    "stop dg.dm",
    "stop dg",
    "start dg",
    "cut dg.dm",
    "cut dg",
    "start dg",
    "cut dg at 1",
    "start dg dl",
    "cut",
    "start dg dl",
    "cut all",
    "start dg dl",
    "cut dl and start dl",
    "stop dl",
    "remove dl",
    "start dg",
    "remove dg.dm",
    "remove dg",
    // reverb (SPACEb): made with fresh memory, each setting edited, glides,
    // random values, modulation, beside a delay and another reverb, stop and
    // ring, `cut`, taken off, on a group and a member, removed while it rings
    "voice rv from \"kick\" loop=forward",
    "rv { reverb r }",
    "start rv",
    "rv.r size=1 decay=20s tone=20000 wobble=1 pre=250ms mix=0.6 gain=0.8",
    "rv.r size=0 and rv.r decay=1s over 1b",
    "rv.r size=(roll(0.2, 0.8) every note) decay=(roll(500ms, 5s) every 1b over 0.5b)",
    "rv { lfo rl to=r.size depth=0.3 freq=2hz; env re to=r.pre depth=20 decay=100ms sustain=0 }",
    "rv { delay d time=100ms; reverb q size=0.2 decay=300ms wobble=0 }",
    "stop rv",
    "rv.r wobble=0 pre=0 over 0.5b",
    "start rv",
    "pause rv.r",
    "resume rv.r",
    "stop rv.r",
    "start rv.r",
    "remove rv.q",
    "cut rv and start rv",
    "stop rv",
    "remove rv",
    "group rgr { voice rm from \"kick\" loop=forward }",
    "rgr { reverb g }",
    "rgr.rm { reverb h }",
    "start rgr",
    "stop rgr",
    "cut rgr",
    "start rgr",
    "remove rgr.rm",
    "remove rgr",
    // a reverb out of a recording (SPACEd): made, a packaged one, another
    // recording and another `decay`, both during a crossfade, while it only
    // rings and under a new start, each setting edited and gliding,
    // modulation, off and on, `cut` and removal during a crossfade, on a
    // return and a member
    "voice fr from \"kick\" loop=forward",
    "fr { reverb r from \"kick\" }",
    "start fr",
    "fr.r from \"snare\"",
    "fr.r decay=200ms",
    "fr.r from \"hall\" decay=300ms",
    "fr.r from \"kick\" and fr.r decay=150ms and fr.r from \"shaker\"",
    "fr.r tone=2000 pre=100ms mix=0.6 gain=0.8",
    "fr.r tone=9000 pre=0 mix=1 over 1b",
    "fr.r tone=(roll(500, 5000) every note)",
    "fr { lfo fl to=r.pre depth=4 freq=2hz; env fe to=r.tone depth=100 decay=100ms sustain=0 }",
    "fr { reverb q from \"rim1\" decay=100ms }",
    "stop fr",
    "fr.r from \"rim1\"",
    "start fr",
    "pause fr.r",
    "resume fr.r",
    "stop fr.r",
    "start fr.r",
    "fr.r from \"kick\" and cut fr",
    "start fr",
    "fr.r from \"snare\" and remove fr.r",
    "fr.q from \"kick\" and remove fr",
    "group fg { voice fm from \"kick\" loop=forward }",
    "group fh { reverb g from \"hall\" mix=1 }",
    "fg.fm { reverb h from \"snare\"; send s to=fh }",
    "start fg",
    "fh.g from \"kick\"",
    "stop fg",
    "cut fg",
    "remove fg",
    "remove fh",
    // a voice in several groups (GROUPSa): copied with all it holds while its
    // first group plays, lines that reach both or one, one of its own by the
    // same name, taken out, and groups that end while their echoes ring
    "group gsr { reverb r }",
    "voice gsv from \"kick\" loop=forward { wave s1 freq=a3; seq s 1..4%50 | melo gsv 60 67 }",
    "gsv { filter lo cutoff=900; delay d time=100ms; send aux to=gsr }",
    "gsv { env amp decay=60ms sustain=0; lfo w to=lo.cutoff depth=1 freq=2b }",
    "group gsa on main { gsv }",
    "start gsa",
    "group gsb on 93b { gsv; delay d time=0.75b }",
    "start gsb",
    "gsv gain=0.5 over 1b",
    "gsv.lo cutoff=600 and gsb.gsv.lo q=2",
    "gsv gain=(roll(0.2, 0.5) every note)",
    "gsv { crush c bits=6 }",
    "gsb.gsv on 100b",
    "stop gsb",
    "start gsv gsb",
    "mute gsv",
    "unmute gsv",
    "group gsc on main { voice gsv from \"snare\" }",
    "start gsc",
    "ungroup gsb.gsv",
    "gsb { gsa.gsv }",
    "start gsb",
    "ungroup gsb",
    "group gse on 93b { gsa.gsv; delay d time=0.75b }",
    "start gse",
    "stop gse",
    "ungroup gse",
    "remove gsv",
    "remove gsa",
    "remove gsc",
    "remove gsr",
    // groups in groups (GROUPSb): made from the inside and from the outside,
    // joined while they play, on clocks of their own and the outer one's, with
    // echoes, a return, sends and a comp at each depth, processes and a random
    // value on the outermost, started, held, muted and cut at each level, a
    // voice at two depths, taken out, dissolved and removed while they ring
    "voice gnv from \"kick\" loop=forward { seq s 1..4%50 | melo gnv 60 67 }",
    "voice gnw from \"snare\" loop=forward",
    "group gna { gnv; delay d time=100ms }",
    "start gna",
    "group gnb on main { gnw; gna }",
    "start gnb",
    "group gnc on main { group gnr { reverb r } }",
    "start gnc",
    "gnc { gnb }",
    "gnc { filter lo cutoff=900; delay d time=0.25b }",
    "gnc { seq x 1 3; env e to=pitch depth=2st decay=50ms sustain=0; lfo w to=lo.cutoff depth=1 freq=2b }",
    "gnc { lfo g to=gain depth=0.2 freq=3hz }",
    "gnc gain=(roll(0.4, 0.9) every note)",
    "gnb.gna gain=0.5 over 1b",
    "gnc.gnb.gna.gnv { send a to=gnr }",
    "gnw { send b to=gna level=0.3 pre=yes }",
    "voice gnk from \"rim1\" loop=forward { comp c sidechain=gnc; send a to=gnb }",
    "start gnk",
    "gnk.c sidechain=gnb tap=pre",
    "gnb { comp c sidechain=gna }",
    "buffer gnt from=gnc length=1b on main",
    "start gnt",
    "seq gns 1 2 3 4 | trig gnc, trig gna",
    "gnb on 93b",
    "gna on 140b",
    "gnc on 100b",
    "tuning gne edo=19",
    "gnc tuning=gne",
    "gnb { gna.gnv }",
    "gnv gain=0.4",
    "mute gnc",
    "unmute gnc",
    "mute gna and mute gnb",
    "unmute all",
    "pause gnb",
    "pause gnc",
    "resume gnc",
    "resume gnb",
    "stop gna",
    "start gna",
    "stop gnc",
    "start gnb",
    "start gnc",
    "gnb.gnw pitch=roll(-3st, 3st)",
    "reroll gnc",
    "cut gnb",
    "start gnc",
    "cut gnc",
    "start gnc",
    "stop all",
    "start gnc gnk",
    "ungroup gna.gnv",
    "gna { gnb.gnv }",
    "start gnc",
    "ungroup gnb.gna",
    "ungroup gnc.gna",
    "gnb { gna }",
    "ungroup gnb",
    "group gnd { group gnf { group gng { voice gnx from \"kick\" loop=forward; reverb r } } }",
    "gnc { gnd }",
    "start gnc",
    "ungroup gnf",
    "remove gnd.gng",
    "remove gns",
    "remove gna",
    "ungroup gnc",
    "remove gnd",
    "remove gnk gnt",
    "remove gnv gnw",
    "remove gnr",
    "remove gne",
    // a group in several groups (GROUPSc): put in a second one while the first
    // plays, with a group and an empty one in it, effects, processes, a comp
    // and sends that stay inside, what follows a voice in it, a third place;
    // one or all changed, moved to other clocks, held, muted and cut, taken
    // out, dissolved and removed while they ring (by lines that wait: below)
    "voice gtb from \"rim1\" loop=forward gain=0.2",
    "group gth { reverb r }",
    "group gtd gain=0.7 { voice gtk from \"kick\" loop=forward; group gtr { reverb r } }",
    "gtd { group gti { voice gts from \"snare\" loop=forward } }",
    "gtk { seq s 1..4%50 | trig gts, melo gtk 60 67; filter lo cutoff=900 }",
    "gts { comp c sidechain=gtk; send a to=gtr; send b to=gth; env e decay=60ms }",
    "gtd { delay d time=0.25b; seq x 1 3; lfo w to=gain depth=0.2 freq=2b }",
    "gti follow=gtk",
    "group gtv on main { gtd; gtb }",
    "start gtv gth",
    "group gtc on 140b { delay d time=0.75b }",
    "start gtc",
    "gtc { gtd }",
    "start gtc",
    "gtc.gtd gain=0.3 over 1b",
    "gtd gain=0.5",
    "gtk gain=0.4 and gtc.gtd.gtk.lo cutoff=500 over 1b",
    "gtd { crush c bits=6 }",
    "gtc.gtd { voice gtx from \"kick\" loop=forward { delay d time=50ms } }",
    "start gtc",
    "gtc.gtd.gtk on 100b",
    "gtd on 93b",
    "gtc.gtd follow=group",
    "gtd follow=group",
    "gtk gain=(roll(0.2, 0.5) every note)",
    "gtd gain=roll(0.4, 0.9)",
    "reroll gtc.gtd",
    "reroll gtd",
    "group gte on 80b { gtc.gtd }",
    "start gte",
    "gtc.gtd.gti gain=0.5",
    "pause gtd",
    "resume gtd",
    "mute gtc.gtd",
    "unmute gtd",
    "stop gtc.gtd",
    "start gtd",
    "cut gte.gtd",
    "start gte",
    "ungroup gte.gtd",
    "ungroup gtc.gtd",
    "gtc { gtd }",
    "start gtc",
    "remove gtc.gtd",
    // which tempo they play at (FOLLOW): each `follow=`, on a voice and on
    // groups two deep, `on` while it follows something else, what is followed
    // moved, a voice in two groups, with seqs, an lfo and echoes in beats,
    // taken out to the next group and to main, and removed while followed
    "clock fok 130b",
    "start fok",
    "voice fov from \"kick\" on 95b loop=forward { seq s 1 2 3 4; seq t 1 3 on fok }",
    "voice fow from \"snare\" on 110b loop=forward",
    "fov { lfo w to=gain depth=0.2 freq=2b }",
    "group foa on fok { fov; delay d time=0.25b }",
    "group fob on 100b { foa }",
    "group foc on 90b { fob }",
    "start foc fow",
    "fov follow=group",
    "foa follow=group",
    "fob follow=fow",
    "fow on 120b",
    "fow follow=fok",
    "clock fok 140b",
    "fov on 85b",
    "fov follow=foc",
    "foc on 105b",
    "fov follow=own",
    "fob follow=own",
    "group fod on fow follow=group { fov }",
    "start fod",
    "fov follow=group",
    "foa.fov follow=fod",
    "foa.fov follow=group",
    "ungroup fod",
    "ungroup fob.foa",
    "ungroup foc.foa",
    "foc { foa }",
    "stop foc",
    "start foc",
    "fob follow=foa",
    "ungroup foc",
    "fob follow=own",
    "ungroup foa",
    "fov follow=own",
    "remove fob fov fow",
    "remove fok",
    // sends, returns and mute (SPACEc): a return started by the send made to it,
    // each setting edited, glides, random values, modulation, moved, off and
    // on, four at once, from a group's member, a return that `stop all` and
    // `cut` leave running, mutes of a voice, a group, a return and all, a send
    // removed, and its group and its voice removed while it plays
    "voice sn from \"kick\" loop=forward",
    "group sr { delay d time=100ms }",
    "group sq { reverb r }",
    "start sn",
    "sn { send s to=sr }",
    "sn.s level=0",
    "sn.s level=1",
    "sn.s level=0 over 1b",
    "sn.s level=(roll(0.2, 0.8) every note)",
    "sn.s level=(pick(0, 1) every 1b over 0.5b)",
    "sn.s level=(roll(0.2, 0.4) every note) over 1b",
    "sn.s level=0.5 pre=yes",
    "sn { lfo sl to=s.level depth=0.3 freq=2hz; env se to=s.level depth=1 decay=100ms sustain=0 }",
    "sn { filter lo cutoff=900 }",
    "sn.s to=sq pre=no",
    "sn.s to=none",
    "sn.s to=sr",
    "stop sn.s",
    "start sn.s",
    "pause sn.s",
    "resume sn.s",
    "sn { send a to=sq; send b to=sr pre=yes; send c to=none }",
    "remove sn.a",
    "mute sn",
    "unmute sn",
    "mute sr",
    "unmute sr",
    "group sg { sn }",
    "start sg",
    "mute sg",
    "ungroup sg.sn",
    "group sg { sn }",
    "unmute sg",
    "mute sg.sn",
    "unmute all",
    "mute all",
    "unmute all",
    "stop sg",
    "start sg",
    "stop sr",
    "start sr",
    "stop all",
    "start sg",
    "cut",
    "start sg",
    "remove sn.s",
    "remove sr",
    "sn.b to=sq",
    "ungroup sq",
    "group sq { reverb r }",
    "sn.b to=sq",
    "remove sn",
    "remove sg",
    "remove sq",
    // waiting lines, after the last `cut`: the mirror here never hears that
    // they ran, so nothing typed later names what they make. A delay made, then
    // changed (a new length too) by lines that wait, one made and dropped with
    // its owner before it fires, and a change of length dropped with its delay
    "start main",
    "voice dw from \"kick\" loop=forward",
    "dw { delay old }",
    "start dw",
    "wait 1 by main then dw { delay f time=0.25b }",
    "wait 2 by main then dw.f length=2s",
    "dw.old length=1s at 1",
    "dw.old time=50ms pingpong=yes at 1",
    "voice dk from \"kick\"",
    "wait 400 by main then dk { delay never }",
    "remove dk",
    "voice dj from \"kick\"",
    "dj { delay j }",
    "dj.j length=8s at 400",
    "remove dj",
    // a reverb made by a waiting line, changed by one, and one dropped with its
    // owner before it fires
    "voice rx from \"kick\" loop=forward",
    "start rx",
    "wait 1 by main then rx { reverb f size=0.4 }",
    "wait 2 by main then rx.f decay=1s",
    "voice ry from \"kick\"",
    "wait 400 by main then ry { reverb never }",
    "remove ry",
    "rx gain=0.5",
    "remove rx",
    // a recorded one made by a waiting line, changed by two on one beat, and
    // one, and a change, dropped before they fire
    "voice fw from \"kick\" loop=forward",
    "start fw",
    "wait 1 by main then fw { reverb f from \"kick\" }",
    "wait 2 by main then fw.f from \"snare\" then fw.f decay=200ms",
    "voice fx from \"kick\"",
    "fx { reverb x from \"kick\" }",
    "wait 400 by main then fx { reverb never from \"hall\" }",
    "fx.x from \"shaker\" at 400",
    "remove fx",
    "fw gain=0.5",
    "remove fw",
    // a send made by a waiting line, which starts its return, moved and levelled
    // by one, its group removed by one, mutes that wait, and a send and a mute
    // dropped with their voice before they fire
    "voice sw from \"kick\" loop=forward",
    "group swr { }",
    "group swq { }",
    "start sw",
    "wait 1 by main then sw { send f to=swr }",
    "wait 2 by main then sw.f to=swq level=1",
    "wait 2 by main then mute sw and mute swq",
    "wait 3 by main then unmute sw then sw.f level=0",
    "wait 4 by main then remove swq",
    "mute sw at 8",
    "wait 6 by main then unmute all",
    "voice sx from \"kick\"",
    "wait 400 by main then sx { send never to=swr }",
    "mute sx at 400",
    "remove sx",
    // waits: a join, a line for all of them, one taken out, a group that ends
    // while it rings
    "voice gwv from \"kick\" loop=forward",
    "group gwa on main { gwv }",
    "group gwb on main { delay d time=0.5b }",
    "start gwa gwb",
    "wait 1 by main then gwb { gwv } then start gwb",
    "wait 2 by main then gwv gain=0.5",
    "wait 3 by main then ungroup gwb.gwv",
    "wait 4 by main then ungroup gwb",
    // waits: one that would close a circle by then (GROUPSb), groups made and
    // put into others in another order than typed, taken out, dissolved, removed
    "voice gov from \"kick\" loop=forward",
    "voice gow from \"kick\" loop=forward",
    "group goa on main { gov; delay d time=0.25b }",
    "group gob on main { gow }",
    "group goc on main { delay d time=0.25b }",
    "group gof { }",
    "start goa gob goc gof",
    "wait 2 by main then goa { gob }",
    "gob { goa }",
    "wait 3 by main then group god on main { group goe { voice gox from \"snare\" loop=forward } } then start god",
    "wait 4 by main then goc { god }",
    "wait 1 by main then goc { gof }",
    "wait 5 by main then ungroup gob.goa",
    "wait 6 by main then ungroup gob",
    "wait 7 by main then ungroup god",
    "wait 8 by main then remove goc",
    // waits: `follow=` and `on` around a voice and a group that go into a
    // group and out again
    "clock fox 130b",
    "start fox",
    "voice foy from \"snare\" loop=forward gain=0",
    "voice fop from \"kick\" on fox loop=forward { seq s 1 2 3 4 }",
    "group foq on fox { fop }",
    "group foz on main { }",
    "start foq foz foy",
    "wait 1 by main then foz { foq }",
    "wait 2 by main then foq follow=group",
    "wait 3 by main then foz on fox",
    "wait 4 by main then fop follow=foy",
    "wait 5 by main then foq on main",
    "wait 6 by main then foz follow=foy",
    "wait 7 by main then ungroup foz.foq",
    "wait 8 by main then fop follow=group",
    "wait 9 by main then foq follow=own",
    "wait 10 by main then ungroup foq",
    // and a group that goes in a second and a third group, and out again (GROUPSc);
    // nothing in it is rolled any more, as `reroll` comes later
    "gtd gain=0.5 and gtk gain=0.4",
    "start gtv gth",
    "wait 1 by main then gtc { gtd } then start gtc",
    "wait 2 by main then gtd gain=0.6",
    "wait 3 by main then gtc.gtd gain=0.2 over 1b",
    "wait 5 by main then ungroup gtc.gtd",
    "wait 6 by main then gte { gtv.gtd } then start gte",
    "wait 7 by main then ungroup gtd",
    "wait 8 by main then remove gtv gtc gte gth",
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
    "organ.s2 freq=(roll(200, 400, 10) every note) over 1b",
    "organ.s2 freq=(roll(250, 500) every note) over 1b",
    "organ.s2 gain=(roll(0.2, 0.5) every note)",
    "organ.s2 freq=(roll(200hz, 400hz) every 1b over 0.5b)",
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
    // `reroll` (REROLLb): everything that was rolled, gliding, with a value
    // that also draws in its own time
    "organ gain=(roll(0.2, 0.5) every 2b)",
    "reroll over 1b",
    // a timer and its later rounds, a value that changes when the glide ends
    // and is set plainly before that, and an `every` whose ends use a variable
    // that is drawn again
    "let rrn = roll(0.2, 0.5)",
    "organ gain=$rrn",
    "organ.s2 shape=pick(saw, tri)",
    "organ pan=(pick($rrn, 0) every 4b)",
    "reroll organ rrn every 2s over 4b",
    PUMP_LINE,
    "organ.s2 shape=square",
    "reroll stop",
    "remove organ",
    "remove re pp rim",
    "remove drums",
    "remove sp rs vs",
];

/// Stands for three seconds in which the command thread does what a timer
/// needs: it hears what ran and `pump`s.
const PUMP_LINE: &str = "(three seconds pass)";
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
    // as the runtime does: with no rate a clock never reaches its next beat,
    // and nothing that waits for one runs
    sample_rate::set(RATE);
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
        let parsed = if line == "(boot)" || line == PUMP_LINE {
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
        if line != PUMP_LINE {
            continue;
        }
        // the variable the timer draws again
        let drawn = |cp: &CmdProcessor| {
            let text = cp.state(None).expect("state");
            let line = text.lines().find(|l| l.starts_with("let rrn = "));
            line.expect("rrn").to_string()
        };
        let before = drawn(&cp);
        for _ in 0..3 * 48_000 / BLOCK {
            let ((), a, f) = armed(|| {
                while let Some(cmd) = commands.try_pop() {
                    conductor.apply(cmd);
                }
                conductor.render(&mut out, CHANNELS);
            });
            if a + f > 0 {
                failures.push(format!("a timer's round: {a} allocs, {f} frees"));
            }
            rx.drain_garbage();
            while let Ok(event) = rx.events.pop() {
                if let Event::ScheduleFired {
                    seq_no,
                    total,
                    applied,
                } = event
                {
                    cp.engine_state.note_schedule_fired(seq_no, total, applied);
                }
            }
            cp.pump(&mut tx);
        }
        assert_ne!(drawn(&cp), before, "no round of the timer ran");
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

/// Recordings a reverb had, and those a dropped line had ready, are given back
/// (SPACEd): doing the same again and again holds no more than doing it twice.
#[test]
fn recordings_no_longer_used_are_freed() {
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
    let (mut tx, mut commands) = cmd_queue(64);
    let boot = cp.boot();
    tx.try_push(boot).ok().expect("empty queue has room");
    let mut out = vec![0.0f32; BLOCK * CHANNELS];
    let mut held = Vec::new();
    for _ in 0..8 {
        for line in [
            "voice k from \"kick\"",
            "k { reverb r from \"kick\" }",
            "start k",
            "k.r from \"snare\"",
            "k.r from \"shaker\" at 400",
            "wait 400 by main then k { reverb never from \"rim1\" }",
            "remove k",
        ] {
            if let Err(e) = cp.submit(line, &mut tx) {
                panic!("'{line}': {e}");
            }
            // 85 ms: over a crossfade's 50
            for _ in 0..32 {
                while let Some(cmd) = commands.try_pop() {
                    conductor.apply(cmd);
                }
                conductor.render(&mut out, CHANNELS);
                rx.drain_garbage();
                while rx.events.pop().is_ok() {}
            }
        }
        held.push(HELD.with(Cell::get));
    }
    // a recording here is half a second, 24000 frames of 4 bytes
    let more = held[7] - held[1];
    assert!(more < 24_000 * 4, "six rounds hold {more} more bytes");
}
