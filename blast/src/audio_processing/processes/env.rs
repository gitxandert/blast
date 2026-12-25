//! The envelope (ENV): fires on every hit of its owner and shapes one
//! parameter through the modulation bank: attack, decay to a sustain level,
//! hold, release. On `gain` it multiplies; on any other target it adds.

use super::draw::{Draw, Ends, RangeGlide, RangeOver};
use super::lfo::LfoTarget;
use crate::audio_processing::commands::procs::env::EnvSet;
use crate::audio_processing::{
    blast_rand::X128P,
    blast_time::blast_time::TempoState,
    commands::{EnvArgs, EnvEditArgs, GroupId, ProcOwner, RecvSpec, SeqEditArgs, SeqVecs, VoiceId},
    engine::{
        Group, ModOp, ModTarget, Tuning, Voice, VoiceParam, WaveParam, arena::Arena,
        voice_is_running,
    },
};

/// How decay and release fall (the attack is always linear).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnvCurve {
    Lin,
    /// -60 dB at the end of the stage.
    Exp,
}

/// The stages of an envelope, in frames, each of which may be drawn at
/// random (`rand(…)`, `pick(…)`) on every hit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EnvShape {
    pub attack: Draw<u32>,
    pub decay: Draw<u32>,
    pub sustain: Draw<f32>,
    /// Frames at the sustain level before the release; `None` = until the
    /// next hit.
    pub hold: Option<Draw<u32>>,
    pub release: Draw<u32>,
    /// The amount: see `Env::op`.
    pub depth: Draw<f32>,
    pub curve: EnvCurve,
}

/// What one hit drew from an `EnvShape`: what a running envelope keeps.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RunShape {
    pub attack: u32,
    pub decay: u32,
    pub sustain: f32,
    pub hold: Option<u32>,
    pub release: u32,
    pub depth: f32,
    pub curve: EnvCurve,
}

impl EnvShape {
    /// Whether any setting is drawn (so the env needs a seeded rng).
    pub fn is_random(&self) -> bool {
        self.attack.fixed().is_none()
            || self.decay.fixed().is_none()
            || self.sustain.fixed().is_none()
            || self.hold.is_some_and(|h| h.fixed().is_none())
            || self.release.fixed().is_none()
            || self.depth.fixed().is_none()
    }

    /// One hit's values, from each range as it is now. Fixed settings leave
    /// the rng alone, so a fixed env is as it was before random values
    /// existed.
    fn draw(&self, glides: &EnvGlides, rng: &mut X128P) -> RunShape {
        RunShape {
            attack: glides.attack.draw(&self.attack, rng),
            decay: glides.decay.draw(&self.decay, rng),
            sustain: {
                let s = glides.sustain.draw(&self.sustain, rng);
                // the nearest grid value of a range between two may lie past
                // the end of the scale
                if glides.sustain.running() {
                    s.clamp(0.0, 1.0)
                } else {
                    s
                }
            },
            hold: self.hold.map(|h| glides.hold.draw(&h, rng)),
            release: glides.release.draw(&self.release, rng),
            depth: glides.depth.draw(&self.depth, rng),
            curve: self.curve,
        }
    }
}

/// The range glides of an env's settings (`over`).
#[derive(Clone, Copy, Debug, Default)]
struct EnvGlides {
    attack: RangeGlide<u32>,
    decay: RangeGlide<u32>,
    sustain: RangeGlide<f32>,
    hold: RangeGlide<u32>,
    release: RangeGlide<u32>,
    depth: RangeGlide<f32>,
}

impl EnvGlides {
    fn advance(&mut self) {
        self.attack.advance();
        self.decay.advance();
        self.sustain.advance();
        self.hold.advance();
        self.release.advance();
        self.depth.advance();
    }
}

// puts `new` in a frame setting; with frames, it glides there from what it
// gives now (`run`, the last hit's value, for a plain value after a random one)
fn set_frames(
    draw: &mut Draw<u32>,
    glide: &mut RangeGlide<u32>,
    new: Draw<u32>,
    run: u32,
    over: RangeOver,
) {
    if over.frames == 0 {
        glide.stop();
    } else {
        let from = match new {
            Draw::Range { step, .. } => glide.start_ends(draw, step.unwrap_or(0)),
            _ if draw.fixed().is_some() => glide.current(draw),
            _ => Ends::at(run),
        };
        glide.start(from, over);
    }
    *draw = new;
}

// `set_frames` for a number
fn set_value(
    draw: &mut Draw<f32>,
    glide: &mut RangeGlide<f32>,
    new: Draw<f32>,
    run: f32,
    over: RangeOver,
) {
    if over.frames == 0 {
        glide.stop();
    } else {
        let from = match new {
            Draw::Range { step, .. } => glide.start_ends(draw, step.unwrap_or(0.0)),
            _ if draw.fixed().is_some() => glide.current(draw),
            _ => Ends::at(run),
        };
        glide.start(from, over);
    }
    *draw = new;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Idle,
    Attack,
    Decay,
    Hold,
    Release,
}

/// An envelope on one parameter. Plain data: nothing here allocates.
pub struct Env {
    /// As last written; a hit draws it into `run`. Boxed (made on the
    /// command thread) so that a `Process` stays small; settings change in
    /// place, so nothing is freed here.
    shape: Box<EnvShape>,
    /// Their ranges on the way.
    glides: EnvGlides,
    /// What the running envelope uses (an edit waits for the next hit).
    run: RunShape,
    /// Where the draws come from.
    rng: X128P,
    target: LfoTarget,
    stage: Stage,
    level: f32,
    /// The level the stage started from.
    from: f32,
    /// Frames into the stage, and its length.
    t: u32,
    len: u32,
    /// The per-frame factor of an exponential stage.
    k: f32,
    /// The trigger count at the last frame (the sum over the members for a
    /// group); `None` until the first frame after a reset.
    seen: Option<u32>,
    /// `start` of the envelope itself: the first frame only takes the count,
    /// so the next hit fires it.
    quiet: bool,
    enabled: bool,
    /// `Some(level)` while paused; `None` while stopped.
    frozen: Option<f32>,
}

// -60 dB over a stage of `frames`, a step at a time
fn exp_factor(frames: u32) -> f32 {
    (0.001f32.ln() / frames.max(1) as f32).exp()
}

impl Env {
    pub fn new(a: EnvArgs) -> Self {
        let mut rng = a.rng;
        let glides = EnvGlides::default();
        Self {
            run: a.shape.draw(&glides, &mut rng),
            shape: a.shape,
            glides,
            rng,
            target: a.target,
            stage: Stage::Idle,
            level: 0.0,
            from: 0.0,
            t: 0,
            len: 0,
            k: 1.0,
            seen: None,
            quiet: false,
            enabled: true,
            frozen: None,
        }
    }

    // starts `stage` at the current level
    fn enter(&mut self, stage: Stage) {
        self.stage = stage;
        self.from = self.level;
        self.t = 0;
        self.len = match stage {
            Stage::Attack => self.run.attack,
            Stage::Decay => self.run.decay,
            Stage::Hold => self.run.hold.unwrap_or(u32::MAX),
            Stage::Release => self.run.release,
            Stage::Idle => 0,
        };
        self.k = match stage {
            Stage::Decay | Stage::Release => exp_factor(self.len),
            _ => 1.0,
        };
    }

    // one frame: moves time on (unless the stage just began), and falls
    // through the stages that are over, zero-length ones included
    fn step(&mut self, fresh: bool) {
        if !fresh && self.stage != Stage::Idle {
            self.t = self.t.saturating_add(1);
        }
        loop {
            let (goal, next) = match self.stage {
                Stage::Idle => {
                    self.level = 0.0;
                    return;
                }
                Stage::Attack => (1.0, Stage::Decay),
                Stage::Decay => (self.run.sustain, Stage::Hold),
                Stage::Hold => {
                    if self.run.hold.is_none() {
                        // until the next hit
                        self.level = self.run.sustain;
                        return;
                    }
                    (self.run.sustain, Stage::Release)
                }
                Stage::Release => (0.0, Stage::Idle),
            };
            if self.t >= self.len {
                self.level = goal;
                self.enter(next);
                continue;
            }
            let expo = self.run.curve == EnvCurve::Exp
                && matches!(self.stage, Stage::Decay | Stage::Release);
            if expo {
                if self.t > 0 {
                    self.level = goal + (self.level - goal) * self.k;
                }
            } else {
                self.level = self.from + (goal - self.from) * self.t as f32 / self.len as f32;
            }
            return;
        }
    }

    /// One frame given the trigger `count` of the owner. `Some(level)` is
    /// what to write; `None` writes nothing (stopped).
    fn tick(&mut self, count: u32) -> Option<f32> {
        let hit = match self.seen {
            Some(c) => c != count,
            None => !self.quiet,
        };
        self.seen = Some(count);
        self.quiet = false;
        if !self.enabled {
            // paused keeps its level and ignores hits; stopped writes nothing
            return self.frozen;
        }
        self.glides.advance();
        if hit {
            self.run = self.shape.draw(&self.glides, &mut self.rng);
            // on the voice's gain a depth past the scale is refused, so one
            // drawn there by a range on its way is brought back
            if self.glides.depth.running()
                && matches!(self.target, LfoTarget::Voice(VoiceParam::Gain))
            {
                self.run.depth = self.run.depth.clamp(0.0, 1.0);
            }
            self.enter(Stage::Attack);
            self.step(true);
        } else {
            self.step(false);
        }
        Some(self.level)
    }

    // the sum of the trigger counts of the owner (its members, for a group)
    fn count(voices: &Arena<Voice>, groups: &Arena<Group>, owner: ProcOwner) -> Option<u32> {
        match owner {
            ProcOwner::Voice(v) => voices.get(v.index()).map(|v| v.state.trigger_count()),
            ProcOwner::Group(g) => groups.get(g.index()).map(|group| {
                group
                    .members
                    .iter()
                    .filter_map(|m| voices.get(m.index()))
                    .fold(0u32, |sum, v| sum.wrapping_add(v.state.trigger_count()))
            }),
            ProcOwner::Session => None,
        }
    }

    // gain multiplies, so that full depth is silence outside the envelope;
    // the rest add
    fn op(&self, level: f32) -> ModOp {
        let depth = self.run.depth;
        match self.target {
            LfoTarget::Voice(VoiceParam::Gain) => ModOp::Mul(1.0 - depth + depth * level),
            // a wave's gain is shaped like the voice's
            LfoTarget::Wave { param, .. } if param == WaveParam::Gain.index() as u8 => {
                ModOp::Mul(1.0 - depth + depth * level)
            }
            _ => ModOp::Add(depth * level),
        }
    }

    // writes `level` to the target, on the owner (or every member of a group)
    fn write(
        &self,
        voices: &mut Arena<Voice>,
        groups: &mut Arena<Group>,
        owner: ProcOwner,
        level: f32,
    ) {
        let op = self.op(level);
        let target = match self.target {
            LfoTarget::Voice(p) => ModTarget::Voice(p),
            LfoTarget::Fx { id, param } => ModTarget::Fx { id, param },
            LfoTarget::Wave { id, param } => ModTarget::Wave { id, param },
        };
        match (owner, self.target) {
            (ProcOwner::Voice(id), _) => {
                if let Some(voice) = voices.get_mut(id.index()) {
                    voice.modulate(target, op);
                }
            }
            (ProcOwner::Group(g), LfoTarget::Voice(_)) => {
                let Some(group) = groups.get(g.index()) else {
                    return;
                };
                for &m in &group.members {
                    if let Some(voice) = voices.get_mut(m.index())
                        && voice_is_running(voice, groups)
                    {
                        voice.modulate(target, op);
                    }
                }
            }
            (ProcOwner::Group(g), LfoTarget::Fx { id, param }) => {
                if let Some(group) = groups.get_mut(g.index()) {
                    group.modulate_fx(id, param, op);
                }
            }
            // an env needs an owner (the language refuses it), and a group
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
        _tempo: &TempoState,
        _tunings: &Arena<Tuning>,
    ) {
        let Some(count) = Self::count(voices, groups, owner) else {
            return;
        };
        if let Some(level) = self.tick(count) {
            self.write(voices, groups, owner, level);
        }
    }

    /// Re-reads the owner's trigger count into `seen`, so a change of
    /// the group's members (which moves the sum) isn't taken as a hit.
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

    /// The owner starts parked, waiting for its seq's first step: the env
    /// takes the owner's count now, so only the step's hit fires it (not
    /// the start too).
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

    /// Idle at level 0, as when its owner starts or stops. A paused env
    /// stays paused; `unfreeze` (stop, start) is for the command that asked.
    pub(super) fn reset(&mut self) {
        self.stage = Stage::Idle;
        self.level = 0.0;
        self.from = 0.0;
        self.t = 0;
        self.seen = None;
        self.quiet = false;
    }

    /// `stop` and `start` of the envelope itself: it stops being paused, and
    /// waits for the next hit.
    pub fn unfreeze(&mut self) {
        self.frozen = None;
        self.quiet = true;
    }

    pub(super) fn resync(&mut self) {}

    pub(super) fn set_enabled(&mut self, on: bool) {
        if on {
            self.frozen = None;
        } else if self.enabled {
            self.frozen = Some(self.level);
        }
        self.enabled = on;
    }

    pub(super) fn enabled(&self) -> bool {
        self.enabled
    }

    pub(super) fn fires(&self) -> bool {
        false
    }

    /// Applies an edit: a new shape waits for the next hit (but a fixed
    /// depth is at once), a new target is at once, a new seed from the next
    /// draw. `instant` (its owner isn't playing): a glide lands at once.
    pub fn edit_env(&mut self, a: EnvEditArgs, instant: bool) {
        let over = RangeOver {
            frames: if instant { 0 } else { a.over.frames },
            ..a.over
        };
        let (shape, glides, run) = (&mut *self.shape, &mut self.glides, &mut self.run);
        match a.set {
            Some(EnvSet::Attack(d)) => {
                set_frames(&mut shape.attack, &mut glides.attack, d, run.attack, over)
            }
            Some(EnvSet::Decay(d)) => {
                set_frames(&mut shape.decay, &mut glides.decay, d, run.decay, over);
            }
            Some(EnvSet::Sustain(d)) => set_value(
                &mut shape.sustain,
                &mut glides.sustain,
                d,
                run.sustain,
                over,
            ),
            Some(EnvSet::Hold(d)) => match (&mut shape.hold, d) {
                (Some(old), Some(new)) => {
                    set_frames(old, &mut glides.hold, new, run.hold.unwrap_or(0), over)
                }
                // nothing to glide from, or to
                (old, new) => {
                    glides.hold.stop();
                    *old = new;
                }
            },
            Some(EnvSet::Release(d)) => set_frames(
                &mut shape.release,
                &mut glides.release,
                d,
                run.release,
                over,
            ),
            Some(EnvSet::Curve(c)) => shape.curve = c,
            Some(EnvSet::Depth(d)) => {
                set_value(&mut shape.depth, &mut glides.depth, d, run.depth, over);
                // a fixed depth is at once, as it always was; a drawn or
                // gliding one comes with the next hit's draw
                if over.frames == 0
                    && let Some(depth) = d.fixed()
                {
                    run.depth = depth;
                }
            }
            None => {}
        }
        if let Some(target) = a.target {
            self.target = target;
        }
        if let Some(rng) = a.rng {
            self.rng = rng;
        }
    }

    /// Whether the envelope is at rest, waiting for a hit.
    #[cfg(test)]
    pub(crate) fn is_idle(&self) -> bool {
        self.stage == Stage::Idle
    }

    // the seq-only methods of `Process`, trivially
    pub(super) fn set_recv(&mut self, recv: Vec<RecvSpec>) -> Vec<RecvSpec> {
        recv
    }

    pub(super) fn targets(&self, _v: VoiceId, _group: Option<GroupId>) -> bool {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_processing::blast_time::blast_time::TempoUnit;
    use crate::audio_processing::commands::{ProcId, TempoId, TempoInit, TempoUse};

    fn shape(attack: u32, decay: u32, sustain: f32, curve: EnvCurve) -> EnvShape {
        EnvShape {
            attack: Draw::Fix(attack),
            decay: Draw::Fix(decay),
            sustain: Draw::Fix(sustain),
            hold: None,
            release: Draw::Fix(0),
            depth: Draw::Fix(1.0),
            curve,
        }
    }

    fn env(shape: EnvShape, target: LfoTarget, depth: f32) -> Env {
        Env::new(EnvArgs {
            proc: ProcId(0),
            owner: ProcOwner::Voice(VoiceId(0)),
            tempo: TempoUse::Own(TempoInit {
                id: TempoId(0),
                unit: TempoUnit::Samples,
                interval: 1.0,
            }),
            shape: Box::new(EnvShape {
                depth: Draw::Fix(depth),
                ..shape
            }),
            target,
            rng: X128P::new(1),
        })
    }

    fn gain() -> LfoTarget {
        LfoTarget::Voice(VoiceParam::Gain)
    }

    fn near(got: f32, want: f32) {
        assert!((got - want).abs() < 1e-5, "got {got}, wanted {want}");
    }

    // the levels of `n` frames after a hit at the first
    fn run(e: &mut Env, n: usize) -> Vec<f32> {
        let mut out = vec![e.tick(1).unwrap()];
        for _ in 1..n {
            out.push(e.tick(1).unwrap());
        }
        out
    }

    #[test]
    fn ad_linear_shape() {
        let mut e = env(shape(10, 20, 0.0, EnvCurve::Lin), gain(), 1.0);
        let l = run(&mut e, 40);
        near(l[0], 0.0);
        near(l[1], 0.1);
        near(l[10], 1.0);
        near(l[20], 0.5);
        near(l[30], 0.0);
        near(l[39], 0.0);
    }

    #[test]
    fn adsr_with_hold_then_release() {
        let s = EnvShape {
            attack: Draw::Fix(2),
            decay: Draw::Fix(2),
            sustain: Draw::Fix(0.5),
            hold: Some(Draw::Fix(4)),
            release: Draw::Fix(4),
            depth: Draw::Fix(1.0),
            curve: EnvCurve::Lin,
        };
        let mut e = env(s, gain(), 1.0);
        let l = run(&mut e, 16);
        near(l[2], 1.0);
        near(l[4], 0.5);
        // held for 4 frames
        for v in &l[4..=8] {
            near(*v, 0.5);
        }
        // then 4 frames of release
        near(l[10], 0.25);
        near(l[12], 0.0);
        near(l[15], 0.0);
    }

    #[test]
    fn hold_until_next_hit_by_default() {
        let mut e = env(
            EnvShape {
                release: Draw::Fix(4),
                ..shape(1, 1, 0.7, EnvCurve::Lin)
            },
            gain(),
            1.0,
        );
        for l in run(&mut e, 5000).iter().skip(2) {
            near(*l, 0.7);
        }
    }

    #[test]
    fn exp_reaches_minus_60db_at_stage_end() {
        let mut e = env(shape(0, 100, 0.0, EnvCurve::Exp), gain(), 1.0);
        let l = run(&mut e, 101);
        near(l[0], 1.0);
        // the last step before the snap is within a hair of -60 dB
        assert!(l[99] > 0.001 && l[99] < 0.0012, "{}", l[99]);
        assert!(l[50] > 0.02 && l[50] < 0.05, "{}", l[50]);
        near(l[100], 0.0);
    }

    #[test]
    fn zero_length_stages_fall_through() {
        // no attack, no decay: sustain at once
        let mut e = env(shape(0, 0, 0.4, EnvCurve::Lin), gain(), 1.0);
        near(run(&mut e, 1)[0], 0.4);
        // nothing at all but a release of zero: back to idle in the same call
        let s = EnvShape {
            hold: Some(Draw::Fix(0)),
            ..shape(0, 0, 0.4, EnvCurve::Lin)
        };
        let mut e = env(s, gain(), 1.0);
        near(run(&mut e, 1)[0], 0.0);
    }

    #[test]
    fn retrigger_restarts_from_current_level() {
        let mut e = env(shape(10, 20, 0.0, EnvCurve::Lin), gain(), 1.0);
        run(&mut e, 5);
        let l = e.level;
        near(l, 0.4);
        // a hit: the attack continues from 0.4, not from 0
        near(e.tick(2).unwrap(), 0.4);
        near(e.tick(2).unwrap(), 0.46);
        // the decay's end is relative to the new hit
        for _ in 0..9 {
            e.tick(2);
        }
        near(e.level, 1.0);
    }

    #[test]
    fn gain_is_mul_others_add() {
        // before its first hit an env is at level 0: gain depth 1 is silence
        let e = env(shape(1, 1, 1.0, EnvCurve::Lin), gain(), 1.0);
        assert_eq!(e.level, 0.0);
        assert_eq!(e.op(e.level), ModOp::Mul(0.0));
        // depth 0.5 leaves half
        let e = env(shape(1, 1, 1.0, EnvCurve::Lin), gain(), 0.5);
        assert_eq!(e.op(0.0), ModOp::Mul(0.5));
        assert_eq!(e.op(1.0), ModOp::Mul(1.0));
        // any other target adds depth * level
        let e = env(
            shape(1, 1, 1.0, EnvCurve::Lin),
            LfoTarget::Voice(VoiceParam::Pitch),
            12.0,
        );
        assert_eq!(e.op(0.5), ModOp::Add(6.0));
        let e = env(
            shape(1, 1, 1.0, EnvCurve::Lin),
            LfoTarget::Fx { id: 0, param: 0 },
            3.0,
        );
        assert_eq!(e.op(1.0), ModOp::Add(3.0));
    }

    #[test]
    fn pause_holds_level_and_ignores_hits() {
        let mut e = env(shape(10, 20, 0.0, EnvCurve::Lin), gain(), 1.0);
        run(&mut e, 5);
        e.set_enabled(false);
        assert_eq!(e.frozen, Some(e.level));
        for _ in 0..30 {
            // a hit while paused changes nothing
            near(e.tick(9).unwrap(), 0.4);
        }
        e.set_enabled(true);
        // resume continues the attack, and the stale hit doesn't fire it
        near(e.tick(9).unwrap(), 0.5);
        near(e.tick(9).unwrap(), 0.6);
    }

    #[test]
    fn stop_writes_nothing_start_waits_for_a_hit() {
        let mut e = env(shape(10, 20, 0.0, EnvCurve::Lin), gain(), 1.0);
        run(&mut e, 5);
        // stop = Disable + Reset + unfreeze
        e.set_enabled(false);
        e.reset();
        e.unfreeze();
        assert_eq!(e.tick(1), None);
        // start = Enable + Reset + unfreeze: idle until the next hit
        e.set_enabled(true);
        e.reset();
        e.unfreeze();
        near(e.tick(1).unwrap(), 0.0);
        near(e.tick(1).unwrap(), 0.0);
        near(e.tick(2).unwrap(), 0.0);
        near(e.tick(2).unwrap(), 0.1);
    }

    #[test]
    fn owner_start_fires_on_the_first_frame() {
        let mut e = env(shape(10, 20, 0.0, EnvCurve::Lin), gain(), 1.0);
        e.reset();
        near(e.tick(1).unwrap(), 0.0);
        near(e.tick(1).unwrap(), 0.1);
    }

    #[test]
    fn an_edited_shape_waits_for_the_next_hit() {
        let mut e = env(shape(10, 20, 0.0, EnvCurve::Lin), gain(), 1.0);
        run(&mut e, 3);
        for set in EnvSet::diff(
            &shape(10, 20, 0.0, EnvCurve::Lin),
            &shape(0, 0, 0.9, EnvCurve::Lin),
        ) {
            e.edit_env(
                EnvEditArgs {
                    id: ProcId(0),
                    set: Some(set),
                    target: None,
                    rng: None,
                    over: RangeOver::default(),
                },
                false,
            );
        }
        near(e.tick(1).unwrap(), 0.3);
        near(e.tick(2).unwrap(), 0.9);
    }

    #[test]
    fn a_fixed_depth_edit_applies_at_once() {
        let mut e = env(shape(10, 20, 0.0, EnvCurve::Lin), gain(), 1.0);
        run(&mut e, 3);
        e.edit_env(
            EnvEditArgs {
                id: ProcId(0),
                set: Some(EnvSet::Depth(Draw::Fix(0.5))),
                target: None,
                rng: None,
                over: RangeOver::default(),
            },
            false,
        );
        assert_eq!(e.run.depth, 0.5);
    }

    #[test]
    fn env_edit_waits_for_next_hit() {
        // a drawn setting: the running envelope keeps what it drew
        let mut e = env(shape(10, 20, 0.0, EnvCurve::Lin), gain(), 1.0);
        run(&mut e, 3);
        let random = EnvShape {
            attack: Draw::pick(&[0, 0]).unwrap(),
            depth: Draw::pick(&[0.25, 0.25]).unwrap(),
            ..shape(0, 0, 0.9, EnvCurve::Lin)
        };
        for set in EnvSet::diff(&{ *e.shape }, &random) {
            e.edit_env(
                EnvEditArgs {
                    id: ProcId(0),
                    set: Some(set),
                    target: None,
                    rng: None,
                    over: RangeOver::default(),
                },
                false,
            );
        }
        // still the old attack, and the old depth until the next hit
        near(e.tick(1).unwrap(), 0.3);
        assert_eq!(e.run.depth, 1.0);
        near(e.tick(2).unwrap(), 0.9);
        assert_eq!(e.run.depth, 0.25);
    }

    // a hold drawn from a pick, `hits` times, in frames
    fn hold_per_hit(seed: u64, hits: u32) -> Vec<u32> {
        let mut s = shape(0, 0, 0.5, EnvCurve::Lin);
        s.hold = Some(Draw::pick(&[10, 20, 40]).unwrap());
        let mut e = env(s, gain(), 1.0);
        e.rng = X128P::new(seed);
        (1..=hits)
            .map(|n| {
                e.tick(n);
                e.len
            })
            .collect()
    }

    #[test]
    fn env_hold_pick_varies_per_hit() {
        // the length is read at the first frame of the hold stage
        let holds = hold_per_hit(5, 40);
        assert!(holds.iter().all(|h| [10, 20, 40].contains(h)), "{holds:?}");
        for want in [10, 20, 40] {
            assert!(holds.contains(&want), "{holds:?}");
        }
    }

    #[test]
    fn env_seed_repeats() {
        assert_eq!(hold_per_hit(9, 30), hold_per_hit(9, 30));
        assert_ne!(hold_per_hit(9, 30), hold_per_hit(10, 30));
    }

    #[test]
    fn env_fixed_renders_unchanged() {
        // today's shape, by hand: attack 4, decay 4 to 0.5, hold 3, release 2
        let s = EnvShape {
            hold: Some(Draw::Fix(3)),
            release: Draw::Fix(2),
            ..shape(4, 4, 0.5, EnvCurve::Lin)
        };
        let mut e = env(s, gain(), 1.0);
        let want = [
            0.0, 0.25, 0.5, 0.75, 1.0, 0.875, 0.75, 0.625, 0.5, 0.5, 0.5, 0.5, 0.25, 0.0, 0.0,
        ];
        for w in want {
            near(e.tick(1).unwrap(), w);
        }
        // no rng was touched
        let mut fresh = X128P::new(1);
        assert_eq!(e.rng.next_u64(), fresh.next_u64());
    }
}
