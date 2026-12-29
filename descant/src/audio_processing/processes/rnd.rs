//! `rnd`: sets one parameter's base value to a random draw, on each hit of
//! its owner or on each multiple of `every` on a clock (RNDc).
//!
//! The first value is drawn on the command thread when the line applies;
//! this process makes the later ones.

use crate::audio_processing::engine::glide::Curve;
use crate::audio_processing::engine::group::voices_in;
use crate::audio_processing::{
    commands::{GroupId, ProcOwner, RecvSpec, RndArgs, RndEditArgs, SeqEditArgs, SeqVecs, VoiceId},
    dsc_rand::X128P,
    dsc_time::dsc_time::TempoState,
    engine::{Group, Tuning, Voice, VoiceParam, arena::Arena},
    processes::{Draw, Ends, LfoTarget, RangeGlide, RangeOver},
};

/// A random parameter value. Plain data, plus the box made on the command
/// thread (it leaves with the process, through the garbage queue).
pub struct Rnd {
    draw: Box<Draw<f32>>,
    target: LfoTarget,
    every: Option<f64>,
    glide: u32,
    curve: Curve,
    /// The range on its way (`over` after the value).
    range: RangeGlide<f32>,
    rng: X128P,
    enabled: bool,
    // on-hit rolls: the owner's trigger count at the last frame
    seen: Option<u32>,
    // `every` rolls: the period the clock was in, and where to compare it
    last_period: i64,
    last_current: u64,
    epoch: u32,
    anchored: bool,
}

impl Rnd {
    pub fn new(a: RndArgs) -> Self {
        Self {
            draw: a.draw,
            target: a.target,
            every: a.every,
            glide: a.glide,
            curve: a.curve,
            range: RangeGlide::default(),
            rng: a.rng,
            enabled: true,
            seen: None,
            last_period: 0,
            last_current: 0,
            epoch: 0,
            anchored: false,
        }
    }

    /// The range glides from the value `v` the parameter has now.
    pub(crate) fn glide_from_value(&mut self, v: f32, over: RangeOver) {
        let step = match *self.draw {
            Draw::Range { step, .. } => step.unwrap_or(0.0),
            _ => 0.0,
        };
        self.range.start(
            Ends {
                step,
                ..Ends::at(v)
            },
            over,
        );
    }

    /// Takes a new range in place (`Command::RndEdit`), keeping the rng.
    /// While `running`, it glides there from where it is now; else it lands.
    /// `every`, the clock and the inner glide change at once. Answers the box
    /// of a list that came with it, which must not be freed here.
    pub(crate) fn retarget(
        &mut self,
        a: &mut RndEditArgs,
        running: bool,
    ) -> Option<Box<Draw<f32>>> {
        let list = a.pick.take();
        let new = match &list {
            Some(list) => **list,
            None => Draw::Range {
                lo: a.lo,
                hi: a.hi,
                step: a.step,
            },
        };
        if running && a.over.frames > 0 && list.is_none() {
            let from = self.range.start_ends(&self.draw, a.step.unwrap_or(0.0));
            self.range.start(from, a.over);
        } else {
            self.range.stop();
        }
        *self.draw = new;
        if self.every != a.every {
            self.every = a.every;
            self.anchored = false;
            self.seen = None;
        }
        self.glide = a.glide;
        self.curve = a.curve;
        list
    }

    /// Draws a value and writes it, outside any roll. `glide` is the frames it
    /// takes if it has no glide of its own, `None` on an owner that isn't
    /// playing.
    pub(crate) fn draw_now(
        &mut self,
        voices: &mut Arena<Voice>,
        groups: &mut Arena<Group>,
        owner: ProcOwner,
        glide: Option<u32>,
    ) {
        let x = self.range.draw(&self.draw, &mut self.rng);
        let frames = match glide {
            // nothing would move a glide
            None => 0,
            Some(_) if self.glide > 0 => self.glide,
            Some(frames) => frames,
        };
        self.write(voices, groups, owner, x, frames);
    }

    /// The parameter it writes.
    pub(crate) fn target(&self) -> LfoTarget {
        self.target
    }

    /// What it draws, and where it writes (read by `state` tests).
    pub fn spec(&self) -> (&Draw<f32>, LfoTarget, Option<f64>, u32) {
        (&self.draw, self.target, self.every, self.glide)
    }

    // the sum of the trigger counts of the owner (of all voices in it, for a group)
    fn count(voices: &Arena<Voice>, groups: &Arena<Group>, owner: ProcOwner) -> Option<u32> {
        match owner {
            ProcOwner::Voice(v) => voices.get(v.index()).map(|v| v.state.trigger_count()),
            ProcOwner::Group(g) => groups.get(g.index()).map(|_| {
                voices_in(groups, g)
                    .filter_map(|m| voices.get(m.index()))
                    .fold(0u32, |sum, v| sum.wrapping_add(v.state.trigger_count()))
            }),
            ProcOwner::Session => None,
        }
    }

    // whether the clock crossed a multiple of `every` since the last frame.
    // Anything but one frame of a running clock (a restart, a gap while the
    // owner was paused) re-anchors without rolling.
    fn crossed(&mut self, every: f64, tempo: &TempoState) -> bool {
        let period = (tempo.steps() / every.max(1e-9)).floor() as i64;
        let step = tempo.current.wrapping_sub(self.last_current);
        let continuous =
            self.anchored && tempo.epoch == self.epoch && period >= self.last_period && step <= 1;
        self.anchored = true;
        self.epoch = tempo.epoch;
        self.last_current = tempo.current;
        let rolled = continuous && period != self.last_period;
        self.last_period = period;
        rolled
    }

    // writes `x` to the target as the base value, on the owner, over `frames`
    fn write(
        &self,
        voices: &mut Arena<Voice>,
        groups: &mut Arena<Group>,
        owner: ProcOwner,
        x: f32,
        frames: u32,
    ) {
        let curve = self.curve;
        match (owner, self.target) {
            (ProcOwner::Voice(v), LfoTarget::Voice(p)) => {
                if let Some(voice) = voices.get_mut(v.index()) {
                    voice.state.set_param(p, x, frames, curve);
                }
            }
            (ProcOwner::Voice(v), LfoTarget::Fx { id, param }) => {
                if let Some(voice) = voices.get_mut(v.index()) {
                    voice.fx.set(id, param, x, frames, curve);
                }
            }
            (ProcOwner::Voice(v), LfoTarget::Wave { id, param }) => {
                if let Some(voice) = voices.get_mut(v.index()) {
                    voice.waves.set(id, param, x, frames, curve);
                }
            }
            (ProcOwner::Group(g), LfoTarget::Voice(VoiceParam::Gain)) => {
                if let Some(group) = groups.get_mut(g.index()) {
                    // the group takes any number; a draw between grid
                    // values may lie off gain's scale
                    let (lo, hi) = VoiceParam::Gain.range();
                    group.state.set_gain(x.clamp(lo, hi), frames, curve);
                }
            }
            (ProcOwner::Group(g), LfoTarget::Fx { id, param }) => {
                if let Some(group) = groups.get_mut(g.index()) {
                    group.fx.set(id, param, x, frames, curve);
                }
            }
            // the language refuses the rest
            _ => {}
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
        self.range.advance();
        let roll = match self.every {
            None => {
                let Some(count) = Self::count(voices, groups, owner) else {
                    return;
                };
                // the first look isn't a hit: the first value is drawn
                // when the line applies
                let hit = self.seen.is_some_and(|c| c != count);
                self.seen = Some(count);
                hit
            }
            Some(every) => self.crossed(every, tempo),
        };
        if roll && self.enabled {
            let x = self.range.draw(&self.draw, &mut self.rng);
            self.write(voices, groups, owner, x, self.glide);
        }
    }

    /// Re-reads the owner's trigger count, so a change of the group's
    /// members (which moves the sum) isn't taken as a hit.
    pub(crate) fn resync_count(
        &mut self,
        voices: &Arena<Voice>,
        groups: &Arena<Group>,
        owner: ProcOwner,
    ) {
        if self.seen.is_some()
            && let Some(count) = Self::count(voices, groups, owner)
        {
            self.seen = Some(count);
        }
    }

    /// The owner starts parked, waiting for its seq's first step: take
    /// its count now, so only the step's hit rolls (not the start too).
    pub(crate) fn wait_for_hit(
        &mut self,
        voices: &Arena<Voice>,
        groups: &Arena<Group>,
        owner: ProcOwner,
    ) {
        if let Some(count) = Self::count(voices, groups, owner) {
            self.seen = Some(count);
        }
    }

    pub(super) fn reset(&mut self) {
        self.seen = None;
        self.anchored = false;
    }

    pub(super) fn resync(&mut self) {
        self.anchored = false;
    }

    pub(super) fn set_enabled(&mut self, on: bool) {
        if on && !self.enabled {
            self.anchored = false;
        }
        self.enabled = on;
    }

    pub(super) fn enabled(&self) -> bool {
        self.enabled
    }

    pub(super) fn fires(&self) -> bool {
        false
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
