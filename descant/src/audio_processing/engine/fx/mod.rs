//! Voice effects (FXa): a chain of named inserts that process a voice's
//! output frame, in the order they were written. The chain is a `Vec` the
//! command thread grows (an insert carries a bigger empty `Vec` when the
//! chain is full, and the old one leaves as garbage), so nothing here
//! allocates or frees on the audio thread.
//!
//! The effects themselves live in `kinds/`, one file each (FXR); the chain
//! only knows the registry.

pub mod kinds;
pub mod space;

use std::sync::Arc;

use crate::audio_processing::engine::buffer::NoMemory;
pub use kinds::{
    FxMem, FxType, defaults, from_word, own_count, own_settings, param_of, ref_settings, spec,
};

use crate::audio_processing::dsc_time::sample_rate;
use crate::audio_processing::engine::glide::Curve;
use crate::audio_processing::engine::param::Param;
use crate::audio_processing::engine::voice::{MAX_VOICE_CHANNELS, ModOp, ModSlot};
use space::{Convolver, Kernel};

/// Parameters per effect: the most settings an effect has besides `type`
/// (its own, then mix and gain).
pub const FX_PARAMS: usize = 8;

/// An object an effect listens to (`comp`'s `sidechain=`), by arena index.
/// Whether its pre key is read is the slot's `tap`, kept apart from this.
/// (a group).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyRef {
    None,
    Voice { index: u32 },
    Group { index: u32 },
}

/// Where the key of `r` is in a keys table of `total` entries for `voices`
/// voice slots: the post keys (voices, then groups), then the same again
/// for the pre keys. `None` for no reference, or an index outside the table.
pub fn key_index(r: KeyRef, pre: bool, voices: usize, total: usize) -> Option<usize> {
    let index = match r {
        KeyRef::None => return None,
        KeyRef::Voice { index } => index as usize,
        KeyRef::Group { index } => voices + index as usize,
    };
    let half = total / 2;
    (index < half).then(|| index + if pre { half } else { 0 })
}

/// A setting of an effect that is a word, not a parameter, held by its slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FxFlag {
    /// `pingpong=`.
    PingPong,
    /// The `time` setting is in beats, not milliseconds.
    Beats,
}

// what a time in beats is clamped to: anything above 0
const BEATS_RANGE: (f32, f32) = (1e-6, 1e9);

/// An effect's memory for `samples` samples, zeroed; its pages are written
/// here, so belongs on the command thread.
pub fn alloc_line(samples: usize) -> Result<Box<[f32]>, NoMemory> {
    let bytes = (samples as u128) * 4;
    let mut line = Vec::new();
    line.try_reserve_exact(samples)
        .map_err(|_| NoMemory { bytes })?;
    // `black_box` keeps this from becoming untouched zero pages
    line.resize_with(samples, || std::hint::black_box(0.0));
    Ok(line.into_boxed_slice())
}

/// What an effect may read besides its own frame: the sample rate, and the
/// previous frame's mono key of every voice and group (the conductor's
/// `keys`). `FxSlot` narrows `key` to the slot's own `sidechain`.
#[derive(Clone, Copy, Debug)]
pub struct FxCtx<'a> {
    pub sr: f32,
    keys: &'a [f32],
    voices: usize,
    key: Option<usize>,
    /// Frames per beat of the owner's clock, as it is on this frame.
    pub frames_per_beat: f32,
    // the slot's own flags, and what modulation adds to its time (ms)
    pub beats: bool,
    pub pingpong: bool,
    pub time_mod: f32,
}

impl<'a> FxCtx<'a> {
    /// A context over `keys` (see `key_index` for the layout), for `voices`
    /// voice slots.
    pub fn new(sr: f32, keys: &'a [f32], voices: usize) -> Self {
        Self {
            sr,
            keys,
            voices,
            key: None,
            frames_per_beat: sr * 0.5,
            beats: false,
            pingpong: false,
            time_mod: 0.0,
        }
    }

    /// The same, on a clock whose beat is `frames` long (if it is one).
    pub(crate) fn at_beat(self, frames: Option<f32>) -> Self {
        Self {
            frames_per_beat: frames.unwrap_or(self.frames_per_beat),
            ..self
        }
    }

    /// A context with no keys, at the session's sample rate (tests, and
    /// anything that runs a chain on its own).
    pub fn alone() -> FxCtx<'static> {
        let sr = match sample_rate::get() {
            0 => 48_000.0,
            n => n as f32,
        };
        FxCtx::new(sr, &[], 0)
    }

    /// The key this effect's `sidechain` names: `None` if it names nothing
    /// (the effect listens to its own input), silence if the key is out of
    /// the table.
    #[inline]
    pub fn key(&self) -> Option<f32> {
        self.key.map(|i| self.keys.get(i).copied().unwrap_or(0.0))
    }
}

/// What an effect is: its registry entry, and the `type=` word it runs as
/// (an index into `spec(ty).types`; 0 when the effect has none).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FxKind {
    pub ty: FxType,
    pub variant: u8,
}

impl FxKind {
    /// The effect with its default `type=`.
    pub const fn new(ty: FxType) -> Self {
        Self { ty, variant: 0 }
    }
}

/// One effect: kind, parameters with their glides, its memory, its own
/// modulation bank (cleared each frame), and its bypass state.
#[derive(Debug)]
pub struct FxSlot {
    id: u16,
    kind: FxKind,
    params: [Param; FX_PARAMS],
    mem: FxMem,
    mods: [ModSlot; FX_PARAMS],
    bypass: bool,
    // its references (`sidechain=`; the second is spare, for an effect with
    // two objects to name), and `tap=pre`, kept apart so that it can be set
    // before or without a sidechain
    refs: [KeyRef; 2],
    pre: bool,
    // the effect's own settings (the first `n` parameters), then mix and gain
    n: u8,
    mix: u8,
    gain: u8,
    // each parameter's clamp range, and (as bits) which ones move in octaves
    ranges: [(f32, f32); FX_PARAMS],
    octaves: u8,
    // long memory (a delay's), made on the command thread
    line: Option<Box<[f32]>>,
    // a reverb made from a recording: it runs instead of the effect
    space: Option<Box<Convolver>>,
    // the modulation of the last frame the owner ran, for when it rings
    held: [ModSlot; FX_PARAMS],
    // the parameter that may be in beats, or `FX_PARAMS` for none
    time: u8,
    beats: bool,
    pingpong: bool,
}

impl FxSlot {
    fn new(id: u16, kind: FxKind, values: [f32; FX_PARAMS]) -> Self {
        let own = own_settings(kind.ty);
        let n = own_count(kind.ty);
        let mut ranges = [(0.0, 1.0); FX_PARAMS];
        let mut octaves = 0u8;
        let mut time = FX_PARAMS;
        for (i, s) in own.iter().enumerate() {
            ranges[i] = kinds::range_of(s);
            if s.beats {
                // a new effect's time is in beats
                time = i;
                ranges[i] = BEATS_RANGE;
            }
            if spec(kind.ty).octaves.contains(&s.name) {
                octaves |= 1 << i;
            }
        }
        let mut slot = Self {
            id,
            kind,
            params: [Param::new(0.0); FX_PARAMS],
            mem: FxMem::new(kind.ty),
            mods: [ModSlot::IDENTITY; FX_PARAMS],
            bypass: false,
            refs: [KeyRef::None; 2],
            pre: false,
            n: n as u8,
            mix: n as u8,
            gain: n as u8 + 1,
            ranges,
            octaves,
            line: None,
            space: None,
            held: [ModSlot::IDENTITY; FX_PARAMS],
            time: time as u8,
            beats: time < FX_PARAMS,
            pingpong: false,
        };
        slot.load(values);
        slot
    }

    // every parameter at once, clamped
    fn load(&mut self, values: [f32; FX_PARAMS]) {
        for (i, (p, v)) in self.params.iter_mut().zip(values).enumerate() {
            let (lo, hi) = self.ranges[i];
            let v = if v.is_finite() { v.clamp(lo, hi) } else { lo };
            let generation = p.generation.wrapping_add(1);
            *p = Param::new(v);
            p.generation = generation;
        }
    }

    // `(base + add) * mul`, clamped; an octave setting moves in octaves
    fn effective(&self, i: usize) -> f32 {
        let (lo, hi) = self.ranges[i];
        let (base, m) = (self.params[i].base, self.mods[i]);
        let v = match (self.octaves >> i) & 1 {
            1 => base * m.add.exp2() * m.mul,
            _ => (base + m.add) * m.mul,
        };
        if v.is_finite() { v.clamp(lo, hi) } else { base }
    }

    fn clear_state(&mut self) {
        self.mem = FxMem::new(self.kind.ty);
        if let Some(space) = &mut self.space {
            space.clear();
        }
    }

    // whether its long memory holds a sound, heard or not
    fn holds(&self) -> bool {
        match &self.space {
            Some(space) => space.ringing(),
            None => self.line.is_some() && self.mem.ringing(),
        }
    }

    // how many parameters it has
    fn count(&self) -> usize {
        usize::from(self.n) + if spec(self.kind.ty).bare { 0 } else { 2 }
    }

    // whether its memory still has something to say (a bypassed one is
    // silent whatever it holds)
    fn rings(&self) -> bool {
        !self.bypass && self.holds()
    }

    /// Runs the effect over one frame in place: the effect makes the wet
    /// frame, the chain blends it with the dry one and applies the gain.
    fn run(&mut self, frame: &mut [f32], ctx: &FxCtx) {
        // a send only works out its level
        if self.kind.ty == FxType::Send {
            let level = self.effective(0);
            return self.mem.run(0, &[level], &mut [], ctx);
        }
        let mix = self.effective(usize::from(self.mix));
        let gain = self.effective(usize::from(self.gain));
        let mut dry = [0.0; MAX_VOICE_CHANNELS];
        let len = frame.len().min(MAX_VOICE_CHANNELS);
        dry[..len].copy_from_slice(&frame[..len]);
        let mut p = [0.0; FX_PARAMS];
        let n = usize::from(self.n);
        for (i, v) in p[..n].iter_mut().enumerate() {
            *v = self.effective(i);
        }
        // a time is modulated in ms after the effect's smoothing, so it
        // gets the two apart
        let mut time_mod = 0.0;
        let time = usize::from(self.time);
        if time < n {
            p[time] = self.params[time].base;
            time_mod = self.mods[time].add;
        }
        // the key this slot names; a reference outside the table is silence
        let key = match self.refs[0] {
            KeyRef::None => None,
            r => Some(key_index(r, self.pre, ctx.voices, ctx.keys.len()).unwrap_or(usize::MAX)),
        };
        let ctx = FxCtx {
            key,
            beats: self.beats,
            pingpong: self.pingpong,
            time_mod,
            ..*ctx
        };
        match (&mut self.space, &mut self.line) {
            // (`tone` and `pre`, by their places among the reverb's settings)
            (Some(space), _) => space.run(p[2], p[4], frame, &ctx),
            (_, Some(line)) => self
                .mem
                .run_line(self.kind.variant, &p[..n], frame, &ctx, line),
            _ => self
                .mem
                .run_line(self.kind.variant, &p[..n], frame, &ctx, &mut []),
        }
        for (s, d) in frame.iter_mut().zip(dry) {
            *s = gain * ((1.0 - mix) * d + mix * *s);
        }
    }
}

/// The chain, in written order. Grown only by `insert` with a `room`.
pub struct FxChain {
    fx: Vec<FxSlot>,
    // whether any ramp has frames left, or a mod was written since the last
    // clear; keeps the per-frame work off an idle chain
    ramping: bool,
    mods_dirty: bool,
    // whether `held` differs from the identity
    held_dirty: bool,
    // whether any effect holds a line, so chains without cost one test
    lines: bool,
    // the same for sends
    sends: bool,
}

/// Where a voice also goes on this frame, and how loud.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SendTo {
    /// The group, by arena index.
    pub group: usize,
    /// The voice before its chain, not after it.
    pub pre: bool,
    pub level: f32,
}

impl FxChain {
    /// An empty chain; allocates nothing.
    pub const fn new() -> Self {
        Self {
            fx: Vec::new(),
            ramping: false,
            mods_dirty: false,
            held_dirty: false,
            lines: false,
            sends: false,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.fx.is_empty()
    }

    /// How many effects the chain holds.
    pub fn len(&self) -> usize {
        self.fx.len()
    }

    /// The `Vec`'s capacity (the mirror counts the same room).
    pub fn capacity(&self) -> usize {
        self.fx.capacity()
    }

    // an edit can name an effect that is gone: a line that waited for its
    // beat (`at`, `after`) may have been overtaken by a `remove`, so a
    // missing effect is ignored, not a mirror bug
    fn slot(&mut self, id: u16) -> Option<&mut FxSlot> {
        self.fx.iter_mut().find(|s| s.id == id)
    }

    /// Appends an effect. With a `room` bigger than its own `Vec`, the chain
    /// first moves into it; the one it doesn't use comes back, to leave as
    /// garbage. A smaller one is no mirror bug: an effect that waited brings
    /// the room counted when its line was typed, and the chain may have grown
    /// since (it never shrinks, the mirror counts on that). A chain that is
    /// full even so, or an `id` already there, is a mirror bug: the effect is
    /// dropped, since pushing would allocate.
    pub fn insert(
        &mut self,
        id: u16,
        kind: FxKind,
        params: [f32; FX_PARAMS],
        room: Option<Vec<FxSlot>>,
    ) -> Option<Vec<FxSlot>> {
        let mut old = None;
        if let Some(mut room) = room {
            if room.capacity() > self.fx.capacity() {
                // it fits, so this moves the slots without allocating
                room.append(&mut self.fx);
                old = Some(std::mem::replace(&mut self.fx, room));
            } else {
                old = Some(room);
            }
        }
        if self.fx.iter().any(|s| s.id == id) {
            debug_assert!(false, "effect {id} is taken");
        } else if self.fx.len() < self.fx.capacity() {
            self.fx.push(FxSlot::new(id, kind, params));
            self.sends |= kind.ty == FxType::Send;
        } else {
            debug_assert!(false, "the effect chain is full");
        }
        // an empty Vec with no buffer frees nothing
        old.filter(|v| v.capacity() > 0)
    }

    /// Sets a parameter (clamped); non-finite values are ignored. With
    /// `frames > 0` it glides there along `curve` from where it is,
    /// replacing any glide in progress. Returns the frames the glide takes
    /// (0 if it jumped).
    pub fn set(&mut self, id: u16, param: u8, value: f32, frames: u32, curve: Curve) -> u32 {
        let i = usize::from(param);
        if i >= FX_PARAMS || !value.is_finite() {
            return 0;
        }
        let Some(slot) = self.slot(id) else {
            return 0;
        };
        if i >= slot.count() {
            return 0;
        }
        let (lo, hi) = slot.ranges[i];
        let v = value.clamp(lo, hi);
        let frames = slot.params[i].set(v, frames, curve);
        self.ramping |= frames > 0;
        frames
    }

    /// The effects' ids, in the order they run.
    #[cfg(test)]
    pub(crate) fn ids(&self) -> Vec<u16> {
        self.fx.iter().map(|s| s.id).collect()
    }

    /// The base value of one parameter of effect `id`, without modulation.
    pub fn base(&self, id: u16, param: u8) -> Option<f32> {
        let slot = self.fx.iter().find(|s| s.id == id)?;
        slot.params.get(usize::from(param)).map(|p| p.base)
    }

    /// The generation of one parameter of effect `id`: it changes whenever
    /// the parameter is set or starts a glide. `None` if there is no such
    /// effect.
    pub fn generation(&self, id: u16, param: u8) -> Option<u32> {
        let slot = self.fx.iter().find(|s| s.id == id)?;
        slot.params.get(usize::from(param)).map(|p| p.generation)
    }

    /// Switches a filter to another type: the effect keeps its place and
    /// takes `params`, and its memory is cleared.
    pub fn retype(&mut self, id: u16, kind: FxKind, params: [f32; FX_PARAMS]) {
        let Some(slot) = self.slot(id) else {
            return;
        };
        // only the `type=` word changes; the effect stays what it is
        slot.kind.variant = kind.variant;
        slot.load(params);
        slot.clear_state();
    }

    /// Points reference `which` of effect `id` at `target`. An unknown
    /// effect or reference is ignored.
    pub fn set_ref(&mut self, id: u16, which: u8, target: KeyRef) {
        if let Some(slot) = self.slot(id)
            && let Some(r) = slot.refs.get_mut(usize::from(which))
        {
            *r = target;
        }
    }

    /// Whether effect `id` reads its sidechain's pre key (`tap=pre`). An
    /// unknown effect is ignored.
    pub fn set_tap(&mut self, id: u16, pre: bool) {
        if let Some(slot) = self.slot(id) {
            slot.pre = pre;
        }
    }

    /// Sets a flag of effect `id`. An unknown effect is ignored.
    pub fn set_flag(&mut self, id: u16, which: FxFlag, on: bool) {
        let Some(slot) = self.slot(id) else {
            return;
        };
        match which {
            FxFlag::PingPong => slot.pingpong = on,
            FxFlag::Beats => {
                let time = usize::from(slot.time);
                if time >= FX_PARAMS {
                    return;
                }
                slot.beats = on;
                slot.ranges[time] = match on {
                    true => BEATS_RANGE,
                    false => kinds::range_of(&own_settings(slot.kind.ty)[time]),
                };
            }
        }
    }

    /// Gives effect `id` its memory, empty. What it replaces comes back, to
    /// leave as garbage; so does `line` if there is no such effect.
    pub fn set_line(&mut self, id: u16, line: Box<[f32]>) -> Option<Box<[f32]>> {
        let Some(slot) = self.slot(id) else {
            return Some(line);
        };
        slot.clear_state();
        let old = slot.line.replace(line);
        self.lines = true;
        old
    }

    /// Makes effect `id` a recorded reverb. What it replaces comes back, to
    /// leave as garbage; so does `space` if there is no such effect.
    pub fn set_space(&mut self, id: u16, space: Box<Convolver>) -> Option<Box<Convolver>> {
        let Some(slot) = self.slot(id) else {
            return Some(space);
        };
        let old = slot.space.replace(space);
        self.lines = true;
        old
    }

    /// Another recording for the recorded reverb `id`. An unknown one is
    /// ignored (the command thread frees kernels, never the audio thread).
    pub fn set_kernel(&mut self, id: u16, kernel: Arc<Kernel>) {
        if let Some(space) = self.slot(id).and_then(|s| s.space.as_mut()) {
            space.set_kernel(kernel);
        }
    }

    /// Whether the chain has a send.
    pub fn has_sends(&self) -> bool {
        self.sends
    }

    /// The voice starts a note: every send lands on its level (a random one is
    /// drawn for each note, and the old level must not get into its attack).
    pub fn note(&mut self) {
        if self.sends {
            for slot in self.fx.iter_mut().filter(|s| s.kind.ty == FxType::Send) {
                slot.clear_state();
            }
        }
    }

    /// Where the frame that `process` or `ring` just ran also goes.
    pub fn sends(&self) -> impl Iterator<Item = SendTo> + '_ {
        let all = if self.sends { &self.fx[..] } else { &[] };
        all.iter().filter_map(|s| match (&s.mem, s.refs[0]) {
            (FxMem::Send(send), KeyRef::Group { index }) if !s.bypass => Some(SendTo {
                group: index as usize,
                pre: s.pre,
                level: send.level(),
            }),
            _ => None,
        })
    }

    /// Whether any effect holds a line.
    pub fn has_line(&self) -> bool {
        self.lines
    }

    /// Whether the echoes of any effect haven't gone quiet.
    pub fn rings(&self) -> bool {
        self.lines && self.fx.iter().any(FxSlot::rings)
    }

    /// The owner starts: every delay that rings is told, so that what
    /// modulates its time (which starts over) doesn't make it jump.
    pub fn restart(&mut self) {
        if !self.lines {
            return;
        }
        for slot in &mut self.fx {
            if slot.rings() {
                slot.mem.restart();
            }
        }
    }

    /// Forgets what every line holds. Takes the same time however long they
    /// are.
    pub fn clear_lines(&mut self) {
        if !self.lines {
            return;
        }
        for slot in &mut self.fx {
            if slot.line.is_some() || slot.space.is_some() {
                slot.clear_state();
            }
        }
    }

    /// Every reference the chain listens to, with whether it reads the pre
    /// key. (A send names a group, but doesn't listen to it.)
    pub fn refs(&self) -> impl Iterator<Item = (KeyRef, bool)> + '_ {
        self.fx
            .iter()
            .filter(|s| s.kind.ty != FxType::Send)
            .flat_map(|s| s.refs.into_iter().map(|r| (r, s.pre)))
            .filter(|(r, _)| *r != KeyRef::None)
    }

    /// Clears every reference for which `gone` is true (what it named was
    /// removed). Never allocates.
    pub fn clear_refs(&mut self, gone: impl Fn(KeyRef) -> bool) {
        for slot in &mut self.fx {
            for r in &mut slot.refs {
                if gone(*r) {
                    *r = KeyRef::None;
                }
            }
        }
    }

    /// Whether the chain holds effect `id`.
    pub fn has(&self, id: u16) -> bool {
        self.fx.iter().any(|s| s.id == id)
    }

    /// Takes an effect out; the ones after it move up. Never allocates, nor
    /// frees: its memory comes back, to leave as garbage.
    pub fn remove(&mut self, id: u16) -> (Option<Box<[f32]>>, Option<Box<Convolver>>) {
        let Some(pos) = self.fx.iter().position(|s| s.id == id) else {
            return (None, None);
        };
        let gone = self.fx.remove(pos);
        self.lines = (self.fx.iter()).any(|s| s.line.is_some() || s.space.is_some());
        self.sends = self.fx.iter().any(|s| s.kind.ty == FxType::Send);
        (gone.line, gone.space)
    }

    /// Bypasses an effect or brings it back; `clear` also clears its memory
    /// (`stop` and `start`; `pause` and `resume` keep it).
    pub fn bypass(&mut self, id: u16, on: bool, clear: bool) {
        let Some(slot) = self.slot(id) else {
            return;
        };
        slot.bypass = on;
        // (a send comes back on the level it has then)
        if clear || slot.kind.ty == FxType::Send {
            slot.clear_state();
        }
    }

    /// Adds this frame's modulation to one parameter of one effect;
    /// `process` clears it. An unknown effect or parameter is ignored (an
    /// effect can be removed while an LFO still names it).
    pub fn modulate(&mut self, id: u16, param: u8, op: ModOp) {
        let i = usize::from(param);
        if i >= FX_PARAMS {
            return;
        }
        let Some(slot) = self.slot(id) else {
            return;
        };
        if i >= slot.count() {
            return;
        }
        match op {
            ModOp::Add(x) => slot.mods[i].add += x,
            ModOp::Mul(x) => slot.mods[i].mul *= x,
        }
        self.mods_dirty = true;
    }

    /// Clears every effect's memory (a voice that starts over), but for the
    /// echoes: a delay that holds some keeps them, and so does everything
    /// after one that rings, which carries them.
    pub fn reset(&mut self) {
        let mut carrying = false;
        for slot in &mut self.fx {
            carrying |= slot.rings();
            if !(carrying || slot.holds()) {
                slot.clear_state();
            }
        }
    }

    /// Moves every glide one frame.
    pub fn advance(&mut self) {
        if !self.ramping {
            return;
        }
        let mut live = false;
        for slot in &mut self.fx {
            for p in &mut slot.params {
                live |= p.advance();
            }
        }
        self.ramping = live;
    }

    /// Runs the chain over one interleaved frame in place, then clears the
    /// modulation (kept for `ring`). A bypassed effect is skipped. Channels
    /// past `MAX_VOICE_CHANNELS` pass through unprocessed.
    pub fn process(&mut self, frame: &mut [f32], ctx: &FxCtx) {
        self.run(frame, ctx);
        if self.mods_dirty || self.held_dirty {
            for slot in &mut self.fx {
                slot.held = slot.mods;
                slot.mods = [ModSlot::IDENTITY; FX_PARAMS];
            }
            self.held_dirty = self.mods_dirty;
            self.mods_dirty = false;
        }
    }

    /// `process` for an owner that isn't running: the modulation of the last
    /// frame it ran on holds, so nothing jumps.
    pub fn ring(&mut self, frame: &mut [f32], ctx: &FxCtx) {
        if self.held_dirty {
            for slot in &mut self.fx {
                slot.mods = slot.held;
            }
        }
        self.run(frame, ctx);
        if self.held_dirty || self.mods_dirty {
            for slot in &mut self.fx {
                slot.mods = [ModSlot::IDENTITY; FX_PARAMS];
            }
            self.mods_dirty = false;
        }
    }

    fn run(&mut self, frame: &mut [f32], ctx: &FxCtx) {
        let n = frame.len().min(MAX_VOICE_CHANNELS);
        for slot in &mut self.fx {
            if !slot.bypass {
                slot.run(&mut frame[..n], ctx);
            }
        }
    }
}

impl Default for FxChain {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod comp_tests;
#[cfg(test)]
mod delay_tests;
#[cfg(test)]
mod reverb_tests;
#[cfg(test)]
mod send_tests;
#[cfg(test)]
mod space_tests;
#[cfg(test)]
mod tail_tests;
#[cfg(test)]
mod tests;
