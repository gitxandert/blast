//! The low-frequency oscillator (LFO): adds a periodic value to one
//! parameter of its owner every frame, through the modulation bank. The
//! base value the language set never changes.

use super::{Draw, Ends, RangeGlide, RangeOver, seq::Ramp};
use crate::audio_processing::engine::group::voices_in;
use crate::audio_processing::{
    commands::{
        GroupId, LfoArgs, LfoEditArgs, ProcOwner, ProcSetting, RecvSpec, SeqEditArgs, SeqVecs,
        VoiceId,
    },
    dsc_rand::X128P,
    dsc_time::dsc_time::TempoState,
    engine::{Group, ModOp, ModTarget, Tuning, Voice, VoiceParam, arena::Arena, voice_is_running},
};

/// The wave an lfo draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LfoShape {
    Sine,
    Tri,
    Square,
    Saw,
    /// Sample and hold: a random value, held for each cycle.
    SampleHold,
}

/// Where an LFO writes: a voice parameter or an fx parameter, of the owner
/// (a group's `Voice` target means every member).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LfoTarget {
    Voice(VoiceParam),
    Fx {
        id: u16,
        param: u8,
    },
    /// A parameter (a `WaveParam` index) of one of a voice's waves; groups
    /// have none.
    Wave {
        id: u8,
        param: u8,
    },
}

/// Free-running (`hz`, or a time length turned into Hz) or locked to the
/// slot's clock (bare periods, `b`: a cycle of `ticks` ticks).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LfoRate {
    Hz(f32),
    Clock { ticks: f32 },
}

impl LfoRate {
    // the number the lfo's `freq` ramp holds in this mode
    pub fn value(self) -> f32 {
        match self {
            LfoRate::Hz(hz) => hz,
            LfoRate::Clock { ticks } => ticks,
        }
    }
}

/// The settings of an lfo that may be drawn at random, once per cycle
/// (RNDd). `Fix` means the setting isn't drawn. `freq` is over the number
/// `LfoRate::value` gives (Hz, or ticks per cycle), in the lfo's own kind.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LfoDraws {
    pub depth: Draw<f32>,
    pub offset: Draw<f32>,
    pub freq: Draw<f32>,
}

impl LfoDraws {
    /// Nothing drawn.
    pub const FIXED: Self = Self {
        depth: Draw::Fix(0.0),
        offset: Draw::Fix(0.0),
        freq: Draw::Fix(0.0),
    };
}

/// One drawn setting of an lfo, for an edit (a pick is 68 bytes, so an edit
/// carries one at a time and the audio thread frees nothing).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LfoSet {
    Depth(Draw<f32>),
    Offset(Draw<f32>),
    Freq(Draw<f32>),
}

impl LfoSet {
    /// The setting it sets.
    pub fn setting(&self) -> ProcSetting {
        match self {
            LfoSet::Depth(_) => ProcSetting::Depth,
            LfoSet::Offset(_) => ProcSetting::Offset,
            LfoSet::Freq(_) => ProcSetting::Freq,
        }
    }
}

/// The range glides of an lfo's drawn settings.
#[derive(Clone, Copy, Debug, Default)]
struct LfoGlides {
    depth: RangeGlide<f32>,
    offset: RangeGlide<f32>,
    freq: RangeGlide<f32>,
}

impl LfoGlides {
    fn advance(&mut self) {
        self.depth.advance();
        self.offset.advance();
        self.freq.advance();
    }
}

// puts `new` in `draw`; with frames, its range glides there from what
// `draw` gives now, or (not drawn yet) from the ramp's value
fn set_draw(
    draw: &mut Draw<f32>,
    glide: &mut RangeGlide<f32>,
    ramp: &mut Ramp,
    new: Draw<f32>,
    over: RangeOver,
) {
    match new {
        Draw::Range { step, .. } if over.frames > 0 => {
            let step = step.unwrap_or(0.0);
            let from = if draw.fixed().is_none() {
                glide.start_ends(draw, step)
            } else {
                Ends {
                    step,
                    ..Ends::at(ramp.value)
                }
            };
            // a glide of the plain value stops where it is
            *ramp = Ramp::at(ramp.value);
            glide.start(from, over);
        }
        _ => glide.stop(),
    }
    *draw = new;
}

/// A periodic value added to one parameter. Plain data: nothing here
/// allocates.
pub struct Lfo {
    shape: LfoShape,
    target: LfoTarget,
    /// Where in the cycle it starts (0..1).
    phase0: f64,
    /// Locked to the slot's clock; `freq` is then ticks per cycle, else Hz.
    clocked: bool,
    freq: Ramp,
    /// Cycles run since the start, not counting `phase0`.
    pos: f64,
    /// Seconds per frame.
    frame: f64,
    depth: Ramp,
    offset: Ramp,
    /// The value `SampleHold` holds now.
    sh: f32,
    /// The cycle `sh` was drawn for.
    last_cycle: i64,
    rng: X128P,
    /// The settings drawn at each new cycle (boxed, as an env's shape is).
    draws: Box<LfoDraws>,
    /// Their ranges on the way (`over` after a random value).
    glides: LfoGlides,
    /// `sh` must draw again (its shape changed), though the cycle didn't.
    sh_stale: bool,
    // clock mode: the clock's position at the last frame, and the clock's
    // restart count then. `anchored` is false until `pos` is taken from the
    // clock (at the start, after a pause, after a restart).
    last_steps: f64,
    epoch: u32,
    anchored: bool,
    enabled: bool,
    /// `Some(value)` while paused; `None` while stopped.
    frozen: Option<f32>,
    /// The value written at the last frame.
    last: f32,
}

// the wave at `p` in [0, 1): -1..1
fn wave(shape: LfoShape, p: f32, held: f32) -> f32 {
    match shape {
        LfoShape::Sine => (std::f32::consts::TAU * p).sin(),
        // 0 rising at p = 0
        LfoShape::Tri => 1.0 - 4.0 * ((p + 0.25).fract() - 0.5).abs(),
        LfoShape::Square => {
            if p < 0.5 {
                1.0
            } else {
                -1.0
            }
        }
        LfoShape::Saw => 2.0 * p - 1.0,
        LfoShape::SampleHold => held,
    }
}

impl Lfo {
    pub fn new(a: LfoArgs) -> Self {
        let rate = a.rate;
        Self {
            shape: a.shape,
            target: a.target,
            phase0: f64::from(a.phase),
            clocked: matches!(rate, LfoRate::Clock { .. }),
            freq: Ramp::at(rate.value()),
            pos: 0.0,
            frame: 1.0 / f64::from(a.sample_rate.max(1.0)),
            depth: Ramp::at(a.depth),
            offset: Ramp::at(a.offset),
            sh: 0.0,
            last_cycle: i64::MIN,
            rng: a.rng,
            draws: a.draws,
            glides: LfoGlides::default(),
            sh_stale: false,
            last_steps: 0.0,
            epoch: 0,
            anchored: false,
            enabled: true,
            frozen: None,
            last: 0.0,
        }
    }

    // `offset + depth · w` for this frame; moves the position on
    fn value(&mut self, tempo: &TempoState) -> f32 {
        let mut reanchored = false;
        if self.clocked {
            let steps = tempo.steps();
            let ticks = f64::from(self.freq.value).max(1e-9);
            if !self.anchored || tempo.epoch != self.epoch || steps < self.last_steps {
                self.pos = steps / ticks;
                self.anchored = true;
                self.epoch = tempo.epoch;
                reanchored = true;
            } else {
                self.pos += (steps - self.last_steps) / ticks;
            }
            self.last_steps = steps;
        }
        let mut x = self.pos + self.phase0;
        let mut cycle = x.floor();
        let new_cycle = cycle as i64 != self.last_cycle;
        if self.shape == LfoShape::SampleHold && (new_cycle || self.sh_stale) {
            self.sh = self.rng.next_f32() * 2.0 - 1.0;
        }
        self.sh_stale = false;
        if new_cycle && self.draw_settings() && self.clocked && reanchored {
            // just taken from the clock: it starts with the length it drew
            let ticks = f64::from(self.freq.value).max(1e-9);
            self.pos = self.last_steps / ticks;
            x = self.pos + self.phase0;
            cycle = x.floor();
        }
        self.last_cycle = cycle as i64;
        let w = wave(self.shape, (x - cycle) as f32, self.sh);
        if !self.clocked {
            self.pos += f64::from(self.freq.value) * self.frame;
        }
        self.offset.value + self.depth.value * w
    }

    // draws the random settings, for a new cycle: depth, offset, freq (after
    // `sh`). A drawn value is set at once, never glided. True if the speed
    // was drawn.
    fn draw_settings(&mut self) -> bool {
        let d = &*self.draws;
        let g = &self.glides;
        if d.depth.fixed().is_none() {
            self.depth = Ramp::at(g.depth.draw(&d.depth, &mut self.rng));
        }
        if d.offset.fixed().is_none() {
            self.offset = Ramp::at(g.offset.draw(&d.offset, &mut self.rng));
        }
        if d.freq.fixed().is_none() {
            let mut x = g.freq.draw(&d.freq, &mut self.rng);
            // a stepped range between grid values can give the nearest one,
            // which a speed can't be if it isn't above 0
            if x <= 0.0 && g.freq.running() {
                let now = g.freq.current(&d.freq);
                x = 0.5 * (now.lo + now.hi);
            }
            self.freq = Ramp::at(x);
            return true;
        }
        false
    }

    // adds `v` to the target, on the owner (or every member of a group)
    fn write(
        &self,
        voices: &mut Arena<Voice>,
        groups: &mut Arena<Group>,
        owner: ProcOwner,
        v: f32,
    ) {
        let target = match self.target {
            LfoTarget::Voice(p) => ModTarget::Voice(p),
            LfoTarget::Fx { id, param } => ModTarget::Fx { id, param },
            LfoTarget::Wave { id, param } => ModTarget::Wave { id, param },
        };
        match (owner, self.target) {
            (ProcOwner::Voice(id), _) => modulate(voices, id, target, v),
            (ProcOwner::Group(g), LfoTarget::Voice(param)) => {
                // a group with no members (a return) moves its own gain
                if let Some(group) = groups.get_mut(g.index())
                    && group.is_empty()
                {
                    if param == VoiceParam::Gain {
                        group.gain_mod += v;
                    }
                    return;
                }
                for m in voices_in(groups, g) {
                    if let Some(voice) = voices.get_mut(m.index())
                        && voice_is_running(voice, groups)
                    {
                        voice.modulate(target, ModOp::Add(v));
                    }
                }
            }
            (ProcOwner::Group(g), LfoTarget::Fx { id, param }) => {
                if let Some(group) = groups.get_mut(g.index()) {
                    group.modulate_fx(id, param, ModOp::Add(v));
                }
            }
            // an lfo needs an owner (the language refuses it), and a group
            // has no waves
            (ProcOwner::Session, _) | (ProcOwner::Group(_), LfoTarget::Wave { .. }) => {}
        }
    }

    // one frame; the caller has checked that the owner is playing
    pub(super) fn process(
        &mut self,
        voices: &mut Arena<Voice>,
        groups: &mut Arena<Group>,
        owner: ProcOwner,
        tempo: &TempoState,
        _tunings: &Arena<Tuning>,
    ) {
        let v = if self.enabled {
            let v = self.value(tempo);
            self.last = v;
            self.depth.advance();
            self.offset.advance();
            self.freq.advance();
            self.glides.advance();
            v
        } else if let Some(v) = self.frozen {
            // paused: the value it had stays
            v
        } else {
            // stopped: the target plays at its base value
            return;
        };
        self.write(voices, groups, owner, v);
    }

    /// Whether the range of a drawn `freq` is still on its way.
    #[cfg(test)]
    pub(crate) fn freq_gliding(&self) -> bool {
        self.glides.freq.running()
    }

    /// Back to `phase`. A paused lfo stays paused; `unfreeze` (stop, start)
    /// is for the command that asked.
    pub(super) fn reset(&mut self) {
        self.pos = 0.0;
        self.last_cycle = i64::MIN;
        self.anchored = false;
    }

    /// An lfo that was stopped or paused writes nothing until it is enabled.
    pub fn unfreeze(&mut self) {
        self.frozen = None;
    }

    /// A clock-locked lfo rejoins its clock's position.
    pub(super) fn resync(&mut self) {
        self.anchored = false;
    }

    pub(super) fn set_enabled(&mut self, on: bool) {
        if on {
            if !self.enabled {
                self.anchored = false;
            }
            self.frozen = None;
        } else if self.enabled {
            self.frozen = Some(self.last);
        }
        self.enabled = on;
    }

    pub(super) fn enabled(&self) -> bool {
        self.enabled
    }

    pub(super) fn fires(&self) -> bool {
        false
    }

    /// Applies an edit. `instant` (its owner isn't playing): glides land at
    /// once.
    pub fn edit_lfo(&mut self, a: LfoEditArgs, instant: bool) {
        let frames = |f: u32| if instant { 0 } else { f };
        // a setting that starts (or stops) being drawn: its ramp holds until
        // a glide or the next draw
        let over = RangeOver {
            frames: frames(a.over.frames),
            ..a.over
        };
        let (draws, glides) = (&mut *self.draws, &mut self.glides);
        match a.set {
            Some(LfoSet::Depth(d)) => set_draw(
                &mut draws.depth,
                &mut glides.depth,
                &mut self.depth,
                d,
                over,
            ),
            Some(LfoSet::Offset(d)) => set_draw(
                &mut draws.offset,
                &mut glides.offset,
                &mut self.offset,
                d,
                over,
            ),
            Some(LfoSet::Freq(d)) => {
                set_draw(&mut draws.freq, &mut glides.freq, &mut self.freq, d, over);
            }
            None => {}
        }
        if let Some(e) = a.depth {
            self.depth.set(e.value, frames(e.frames), e.curve);
        }
        if let Some(e) = a.offset {
            self.offset.set(e.value, frames(e.frames), e.curve);
        }
        if let Some(e) = a.freq {
            self.freq.set(e.value, frames(e.frames), e.curve);
        }
        if let Some(shape) = a.shape {
            self.shape = shape;
            self.sh_stale = true;
        }
        if let Some(target) = a.target {
            self.target = target;
        }
        if let Some(phase) = a.phase {
            self.phase0 = f64::from(phase);
        }
        if let Some(rng) = a.rng {
            self.rng = rng;
            self.last_cycle = i64::MIN;
        }
        // the other kind of speed: the cycle starts over at `phase`
        if let Some(rate) = a.rate {
            self.clocked = matches!(rate, LfoRate::Clock { .. });
            self.freq = Ramp::at(rate.value());
            self.reset();
        }
    }

    // the seq-only methods of `Process`, trivially
    pub(super) fn set_recv(&mut self, recv: Vec<RecvSpec>) -> Vec<RecvSpec> {
        recv
    }

    pub(super) fn targets(&self, _v: VoiceId, _inside: impl Fn(GroupId) -> bool) -> bool {
        false
    }

    pub(super) fn edit(&mut self, args: SeqEditArgs, _instant: bool) -> SeqVecs {
        SeqVecs {
            steps: args.steps,
            chance: args.chance,
            jit: args.jit,
            pend: args.pend,
            mask: args.mask,
            recv: Vec::new(),
        }
    }
}

fn modulate(voices: &mut Arena<Voice>, id: VoiceId, target: ModTarget, v: f32) {
    if let Some(voice) = voices.get_mut(id.index()) {
        voice.modulate(target, ModOp::Add(v));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_processing::commands::{FeelEdit, ProcId, TempoId, TempoInit, TempoUse};
    use crate::audio_processing::dsc_time::dsc_time::TempoUnit;
    use crate::audio_processing::engine::glide::Curve;

    // an lfo of unit depth at `sr` frames a second
    fn lfo(shape: LfoShape, rate: LfoRate, phase: f32, sr: f32) -> Lfo {
        lfo_drawing(shape, rate, phase, sr, LfoDraws::FIXED)
    }

    fn lfo_drawing(shape: LfoShape, rate: LfoRate, phase: f32, sr: f32, draws: LfoDraws) -> Lfo {
        Lfo::new(LfoArgs {
            proc: ProcId(0),
            owner: ProcOwner::Voice(VoiceId(0)),
            tempo: TempoUse::Own(TempoInit {
                id: TempoId(0),
                unit: TempoUnit::Samples,
                interval: 1.0,
            }),
            shape,
            target: LfoTarget::Voice(VoiceParam::Gain),
            rate,
            phase,
            depth: 1.0,
            offset: 0.0,
            draws: Box::new(draws),
            rng: X128P::new(7),
            sample_rate: sr,
        })
    }

    // a clock that ticks once a frame
    fn clock() -> TempoState {
        let mut t = TempoState::new(TempoUnit::Samples, 1.0);
        t.start();
        t
    }

    fn near(got: f32, want: f32) {
        assert!((got - want).abs() < 1e-5, "got {got}, wanted {want}");
    }

    // four frames a cycle: the values at p = 0, .25, .5, .75
    fn points(shape: LfoShape) -> Vec<f32> {
        let mut l = lfo(shape, LfoRate::Hz(1.0), 0.0, 4.0);
        let t = clock();
        (0..4).map(|_| l.value(&t)).collect()
    }

    #[test]
    fn sine_quarter_points() {
        let p = points(LfoShape::Sine);
        for (got, want) in p.iter().zip([0.0, 1.0, 0.0, -1.0]) {
            near(*got, want);
        }
    }

    #[test]
    fn tri_square_saw_points() {
        for (got, want) in points(LfoShape::Tri).iter().zip([0.0, 1.0, 0.0, -1.0]) {
            near(*got, want);
        }
        for (got, want) in points(LfoShape::Square).iter().zip([1.0, 1.0, -1.0, -1.0]) {
            near(*got, want);
        }
        for (got, want) in points(LfoShape::Saw).iter().zip([-1.0, -0.5, 0.0, 0.5]) {
            near(*got, want);
        }
    }

    #[test]
    fn hz_rate_ignores_clock() {
        // 10 Hz at 48 kHz: a cycle in 4800 frames, whatever the clock does
        let mut l = lfo(LfoShape::Sine, LfoRate::Hz(10.0), 0.0, 48_000.0);
        let mut t = clock();
        let mut out = Vec::new();
        for i in 0..4801 {
            // the clock stops and starts; the lfo doesn't care
            if i % 1000 < 500 {
                t.update(1.0);
            }
            out.push(l.value(&t));
        }
        near(out[0], 0.0);
        near(out[1200], 1.0);
        near(out[2400], 0.0);
        near(out[3600], -1.0);
        assert!(out[4800].abs() < 1e-3);
        // a quarter in, a sine starts at 1
        let mut l = lfo(LfoShape::Sine, LfoRate::Hz(10.0), 0.25, 48_000.0);
        near(l.value(&t), 1.0);
    }

    #[test]
    fn clock_mode_follows_clock_and_holds_when_clock_paused() {
        // a cycle of 4 ticks; a tick a frame
        let mut l = lfo(LfoShape::Saw, LfoRate::Clock { ticks: 4.0 }, 0.0, 48_000.0);
        let mut t = clock();
        let mut out = Vec::new();
        for _ in 0..4 {
            out.push(l.value(&t));
            t.update(1.0);
        }
        for (got, want) in out.iter().zip([-1.0, -0.5, 0.0, 0.5]) {
            near(*got, want);
        }
        // the clock pauses: the value holds
        t.pause();
        let held = l.value(&t);
        for _ in 0..10 {
            near(l.value(&t), held);
            t.update(1.0);
        }
        // 8 ticks a cycle (a bare freq=2 on a period of 4) is half as fast
        let mut l = lfo(LfoShape::Saw, LfoRate::Clock { ticks: 8.0 }, 0.0, 48_000.0);
        let mut t = clock();
        let mut out = Vec::new();
        for _ in 0..4 {
            out.push(l.value(&t));
            t.update(1.0);
        }
        for (got, want) in out.iter().zip([-1.0, -0.75, -0.5, -0.25]) {
            near(*got, want);
        }
    }

    #[test]
    fn pause_freezes_value_resume_continues() {
        let mut l = lfo(LfoShape::Sine, LfoRate::Hz(1.0), 0.0, 4.0);
        let t = clock();
        let mut voices = Arena::with_capacity(1);
        let mut groups = Arena::with_capacity(1);
        let owner = ProcOwner::Voice(VoiceId(0));
        // frames at p = 0 and p = 0.25
        l.process(
            &mut voices,
            &mut groups,
            owner,
            &t,
            &Arena::with_capacity(0),
        );
        l.process(
            &mut voices,
            &mut groups,
            owner,
            &t,
            &Arena::with_capacity(0),
        );
        near(l.last, 1.0);
        l.set_enabled(false);
        assert_eq!(l.frozen, Some(1.0));
        // paused: the phase stops
        for _ in 0..8 {
            l.process(
                &mut voices,
                &mut groups,
                owner,
                &t,
                &Arena::with_capacity(0),
            );
        }
        near(l.pos as f32, 0.5);
        l.set_enabled(true);
        assert_eq!(l.frozen, None);
        // it carries on from p = 0.5
        near(l.value(&t), 0.0);
        near(l.value(&t), -1.0);
    }

    #[test]
    fn stop_writes_nothing_start_restarts_at_phase() {
        let mut l = lfo(LfoShape::Sine, LfoRate::Hz(1.0), 0.25, 4.0);
        let t = clock();
        let mut voices = Arena::with_capacity(1);
        let mut groups = Arena::with_capacity(1);
        let owner = ProcOwner::Voice(VoiceId(0));
        for _ in 0..3 {
            l.process(
                &mut voices,
                &mut groups,
                owner,
                &t,
                &Arena::with_capacity(0),
            );
        }
        // stop = Disable + Reset (+ the unfreeze the handler adds)
        l.set_enabled(false);
        l.reset();
        l.unfreeze();
        assert_eq!(l.frozen, None);
        let (before, pos) = (l.last, l.pos);
        l.process(
            &mut voices,
            &mut groups,
            owner,
            &t,
            &Arena::with_capacity(0),
        );
        assert_eq!(
            (l.last, l.pos),
            (before, pos),
            "a stopped lfo computes nothing"
        );
        // start = Enable + Reset: runs from `phase` again (a sine a quarter in is 1)
        l.set_enabled(true);
        l.reset();
        l.unfreeze();
        near(l.value(&t), 1.0);
    }

    #[test]
    fn reset_returns_to_phase() {
        let mut l = lfo(LfoShape::Saw, LfoRate::Hz(1.0), 0.5, 4.0);
        let t = clock();
        let first = l.value(&t);
        l.value(&t);
        l.value(&t);
        l.reset();
        near(l.value(&t), first);
    }

    #[test]
    fn freq_and_depth_glides_reach_their_targets() {
        let mut l = lfo(LfoShape::Sine, LfoRate::Hz(1.0), 0.0, 48_000.0);
        l.edit_lfo(
            LfoEditArgs {
                id: ProcId(0),
                depth: Some(FeelEdit {
                    value: 3.0,
                    frames: 50,
                    curve: Curve::Lin,
                }),
                offset: None,
                freq: Some(FeelEdit {
                    value: 5.0,
                    frames: 100,
                    curve: Curve::Lin,
                }),
                shape: None,
                target: None,
                rate: None,
                phase: None,
                set: None,
                rng: None,
                over: RangeOver::default(),
            },
            false,
        );
        let t = clock();
        let mut voices = Arena::with_capacity(1);
        let mut groups = Arena::with_capacity(1);
        let owner = ProcOwner::Voice(VoiceId(0));
        for _ in 0..49 {
            l.process(
                &mut voices,
                &mut groups,
                owner,
                &t,
                &Arena::with_capacity(0),
            );
        }
        assert!(l.freq.value > 1.0 && l.freq.value < 5.0);
        assert!(l.depth.value > 1.0 && l.depth.value < 3.0);
        for _ in 0..51 {
            l.process(
                &mut voices,
                &mut groups,
                owner,
                &t,
                &Arena::with_capacity(0),
            );
        }
        assert_eq!(l.freq.value, 5.0);
        assert_eq!(l.depth.value, 3.0);
    }

    // the seq-wide values (a seq's feel) and an lfo's depth share `Ramp`
    #[test]
    fn seq_feel_and_lfo_depth_take_a_curve() {
        let curve = Curve::Exp(4.0);
        let mut l = lfo(LfoShape::Sine, LfoRate::Hz(1.0), 0.0, 48_000.0);
        l.edit_lfo(
            LfoEditArgs {
                id: ProcId(0),
                depth: Some(FeelEdit {
                    value: 3.0,
                    frames: 100,
                    curve,
                }),
                offset: None,
                freq: None,
                shape: None,
                target: None,
                rate: None,
                phase: None,
                set: None,
                rng: None,
                over: RangeOver::default(),
            },
            false,
        );
        let t = clock();
        let mut voices = Arena::with_capacity(1);
        let mut groups = Arena::with_capacity(1);
        let owner = ProcOwner::Voice(VoiceId(0));
        let mut feel = Ramp::at(0.0);
        feel.set(1.0, 100, curve);
        for i in 1..=100 {
            l.process(
                &mut voices,
                &mut groups,
                owner,
                &t,
                &Arena::with_capacity(0),
            );
            feel.advance();
            if i == 25 || i == 50 {
                let f = curve.at(i as f32 / 100.0);
                near(l.depth.value, 1.0 + 2.0 * f);
                near(feel.value, f);
            }
            if i == 25 {
                // exp is slow to start: a straight line would be at 1.5
                assert!(l.depth.value < 1.2);
            }
        }
        assert_eq!(l.depth.value, 3.0);
        assert_eq!(feel.value, 1.0);
    }

    #[test]
    fn sh_changes_once_per_cycle_and_repeats_with_seed() {
        let run = |seed: u64| {
            let mut l = lfo(LfoShape::SampleHold, LfoRate::Hz(1.0), 0.0, 4.0);
            l.rng = X128P::new(seed);
            let t = clock();
            (0..16).map(|_| l.value(&t)).collect::<Vec<_>>()
        };
        let a = run(11);
        for cycle in a.chunks(4) {
            assert!(cycle.iter().all(|v| *v == cycle[0]), "{a:?}");
            assert!((-1.0..=1.0).contains(&cycle[0]));
        }
        let firsts: Vec<f32> = a.chunks(4).map(|c| c[0]).collect();
        assert!(firsts.windows(2).all(|w| w[0] != w[1]), "{firsts:?}");
        assert_eq!(a, run(11));
        assert_ne!(a, run(12));
    }

    fn pick(v: &[f32]) -> Draw<f32> {
        Draw::pick(v).unwrap()
    }

    #[test]
    fn lfo_depth_draw_per_cycle() {
        // four frames a cycle
        for d in [
            pick(&[0.5, 2.0]),
            Draw::Range {
                lo: 0.2,
                hi: 0.8,
                step: None,
            },
        ] {
            let draws = LfoDraws {
                depth: d,
                ..LfoDraws::FIXED
            };
            let mut l = lfo_drawing(LfoShape::Saw, LfoRate::Hz(1.0), 0.0, 4.0, draws);
            let t = clock();
            let mut seen = Vec::new();
            for _ in 0..10 {
                let cycle: Vec<f32> = (0..4)
                    .map(|_| {
                        l.value(&t);
                        l.depth.value
                    })
                    .collect();
                assert!(cycle.iter().all(|v| *v == cycle[0]), "{cycle:?}");
                let (lo, hi) = d.bounds();
                assert!((lo..=hi).contains(&cycle[0]), "{cycle:?}");
                if matches!(d, Draw::Pick { .. }) {
                    assert!(cycle[0] == 0.5 || cycle[0] == 2.0, "{cycle:?}");
                }
                seen.push(cycle[0]);
            }
            assert!(seen.windows(2).any(|w| w[0] != w[1]), "{seen:?}");
        }
    }

    #[test]
    fn lfo_freq_draw_no_tear() {
        // clock mode: 1 tick a frame, cycles of 2 or 8 ticks
        let draws = LfoDraws {
            freq: pick(&[2.0, 8.0]),
            ..LfoDraws::FIXED
        };
        let mut l = lfo_drawing(
            LfoShape::Saw,
            LfoRate::Clock { ticks: 2.0 },
            0.0,
            48_000.0,
            draws,
        );
        let mut t = clock();
        let mut last = None;
        let mut lengths = std::collections::BTreeSet::new();
        let mut last_v: Option<f32> = None;
        for _ in 0..400 {
            let v = l.value(&t);
            if let Some(p) = last_v {
                // a saw of depth 1 rises 2 a cycle (and falls back once)
                let mut dv: f32 = v - p;
                if dv < 0.0 {
                    dv += 2.0;
                }
                assert!(dv > 0.0 && dv <= 1.0 + 1e-4, "jump of {dv} in the value");
            }
            last_v = Some(v);
            let ticks = l.freq.value;
            assert!(ticks == 2.0 || ticks == 8.0);
            if let Some(prev) = last {
                // the phase moves on by one tick of the cycle it is in
                let step: f64 = l.pos - prev;
                assert!(step > 0.0 && step <= 0.5 + 1e-9, "{step}");
                lengths.insert((1.0 / step).round() as u32);
            }
            last = Some(l.pos);
            t.update(1.0);
        }
        assert_eq!(lengths.len(), 2, "both lengths came up: {lengths:?}");
        // Hz mode: 8 frames a second, 1 or 2 cycles a second
        let draws = LfoDraws {
            freq: pick(&[1.0, 2.0]),
            ..LfoDraws::FIXED
        };
        let mut l = lfo_drawing(LfoShape::Saw, LfoRate::Hz(1.0), 0.0, 8.0, draws);
        let t = clock();
        let mut last = None;
        let mut last_v: Option<f32> = None;
        for _ in 0..200 {
            let v = l.value(&t);
            if let Some(p) = last_v {
                // a saw of depth 1 rises 2 a cycle (and falls back once)
                let mut dv: f32 = v - p;
                if dv < 0.0 {
                    dv += 2.0;
                }
                assert!(dv > 0.0 && dv <= 0.5 + 1e-4, "jump of {dv} in the value");
            }
            last_v = Some(v);
            if let Some(prev) = last {
                let step: f64 = l.pos - prev;
                assert!(step == 0.125 || step == 0.25, "{step}");
            }
            last = Some(l.pos);
        }
        // a clock lfo taken from a clock that has run on starts with the
        // length it drew
        let draws = LfoDraws {
            freq: pick(&[2.0, 8.0]),
            ..LfoDraws::FIXED
        };
        let mut l = lfo_drawing(
            LfoShape::Saw,
            LfoRate::Clock { ticks: 2.0 },
            0.0,
            48_000.0,
            draws,
        );
        let mut t = clock();
        t.update(5.0);
        l.value(&t);
        assert!((l.pos - 5.0 / f64::from(l.freq.value)).abs() < 1e-9);
    }

    #[test]
    fn lfo_random_seeded_repeats() {
        let run = |seed: u64| {
            let draws = LfoDraws {
                depth: Draw::Range {
                    lo: 0.0,
                    hi: 1.0,
                    step: None,
                },
                offset: pick(&[0.1, 0.2, 0.3]),
                freq: pick(&[1.0, 2.0, 4.0]),
            };
            let mut l = lfo_drawing(LfoShape::Sine, LfoRate::Hz(1.0), 0.0, 16.0, draws);
            l.rng = X128P::new(seed);
            let t = clock();
            (0..64).map(|_| l.value(&t)).collect::<Vec<_>>()
        };
        assert_eq!(run(5), run(5));
        assert_ne!(run(5), run(6));
    }

    #[test]
    fn lfo_fixed_draws_unchanged() {
        // a fixed sh lfo draws one value per cycle from its rng, as before
        let mut l = lfo(LfoShape::SampleHold, LfoRate::Hz(1.0), 0.0, 4.0);
        let t = clock();
        let got: Vec<f32> = (0..20).map(|_| l.value(&t)).collect();
        let mut rng = X128P::new(7);
        for cycle in got.chunks(4) {
            let want = rng.next_f32() * 2.0 - 1.0;
            assert!(cycle.iter().all(|v| *v == want), "{got:?}");
        }
    }

    fn edit_set(l: &mut Lfo, set: Option<LfoSet>, depth: Option<FeelEdit>) {
        l.edit_lfo(
            LfoEditArgs {
                id: ProcId(0),
                depth,
                offset: None,
                freq: None,
                shape: None,
                target: None,
                rate: None,
                phase: None,
                set,
                rng: None,
                over: RangeOver::default(),
            },
            false,
        );
    }

    #[test]
    fn lfo_random_to_fixed_glides() {
        let draws = LfoDraws {
            depth: pick(&[1.0, 3.0]),
            ..LfoDraws::FIXED
        };
        let mut l = lfo_drawing(LfoShape::Saw, LfoRate::Hz(1.0), 0.0, 4.0, draws);
        let t = clock();
        let mut voices = Arena::with_capacity(1);
        let mut groups = Arena::with_capacity(1);
        let owner = ProcOwner::Voice(VoiceId(0));
        l.process(
            &mut voices,
            &mut groups,
            owner,
            &t,
            &Arena::with_capacity(0),
        );
        let drawn = l.depth.value;
        assert!(drawn == 1.0 || drawn == 3.0);
        // back to fixed, gliding to 2 over 100 frames from the drawn value
        edit_set(
            &mut l,
            Some(LfoSet::Depth(Draw::Fix(2.0))),
            Some(FeelEdit {
                value: 2.0,
                frames: 100,
                curve: Curve::Lin,
            }),
        );
        for _ in 0..12 {
            l.process(
                &mut voices,
                &mut groups,
                owner,
                &t,
                &Arena::with_capacity(0),
            );
        }
        // three cycles on, no new draw replaced the glide
        let v = l.depth.value;
        assert!(
            v != 1.0 && v != 3.0 && (v - drawn).abs() < (2.0 - drawn).abs(),
            "{v}"
        );
        for _ in 0..100 {
            l.process(
                &mut voices,
                &mut groups,
                owner,
                &t,
                &Arena::with_capacity(0),
            );
        }
        assert_eq!(l.depth.value, 2.0);
    }

    #[test]
    fn lfo_fixed_to_random_next_cycle() {
        let mut l = lfo(LfoShape::Saw, LfoRate::Hz(1.0), 0.0, 4.0);
        let t = clock();
        l.value(&t);
        l.value(&t);
        assert_eq!(l.depth.value, 1.0);
        edit_set(&mut l, Some(LfoSet::Depth(pick(&[5.0, 6.0]))), None);
        // the rest of the cycle holds the old value
        l.value(&t);
        l.value(&t);
        assert_eq!(l.depth.value, 1.0);
        // the next cycle draws
        l.value(&t);
        assert!(l.depth.value == 5.0 || l.depth.value == 6.0);
    }
}
