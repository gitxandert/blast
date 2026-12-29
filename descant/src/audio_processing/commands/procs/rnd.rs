//! `rnd`: a random value for one parameter of a voice, group, effect or
//! wave, re-rolled on each hit of its owner or on a clock (RNDc). It has no
//! name of its own: the language makes one per parameter.
//!
//! The mirror keeps one `RndRepr` per random parameter, apart from the
//! named processes (`EngineState::rnds`): it has no name, so it isn't
//! listed, paused or removed by name.

use crate::audio_processing::commands::errors::CmdResult;
use crate::audio_processing::commands::process::{ProcEditArgs, ProcOp};
use crate::audio_processing::commands::reprs::{ProcId, ProcOwner, TempoId, alloc};
use crate::audio_processing::commands::tempo::TempoUse;
use crate::audio_processing::commands::{BatchArgs, CmdProcessor, Command, EngineState};
use crate::audio_processing::dsc_rand::X128P;
use crate::audio_processing::engine::glide::Curve;
use crate::audio_processing::processes::{Draw, LfoTarget, RangeOver};

/// Arguments for `Command::Rnd`.
pub struct RndArgs {
    pub proc: ProcId,
    pub owner: ProcOwner,
    /// The clock it counts `every` on: its owner's, or another with `by`.
    pub tempo: TempoUse,
    pub target: LfoTarget,
    /// What each roll draws. Boxed so that a command stays small (a pick
    /// is 68 bytes); it moves into the process as it is.
    pub draw: Box<Draw<f32>>,
    /// `every`: a roll on each multiple of this many ticks of `tempo`.
    /// `None`: a roll on each hit of the owner.
    pub every: Option<f64>,
    /// `over`: frames each new value glides over (0: it jumps).
    pub glide: u32,
    /// The shape of that glide.
    pub curve: Curve,
    /// Where the draws come from (`seed=`, or a fresh seed).
    pub rng: X128P,
    /// `over` after the value: the range glides from what the parameter has
    /// now, and no first value comes with the command (the engine draws one
    /// if the owner isn't playing).
    pub over: Option<RangeOver>,
}

/// Arguments for `Command::RndEdit`: a restated `(roll(…) every …) over D` changes the
/// random value in place, keeping its ID and rng.
pub struct RndEditArgs {
    pub id: ProcId,
    pub owner: ProcOwner,
    pub lo: f32,
    pub hi: f32,
    pub step: Option<f32>,
    pub every: Option<f64>,
    /// The inner `over`: frames each new value glides over, and its curve.
    pub glide: u32,
    pub curve: Curve,
    /// How the range gets there.
    pub over: RangeOver,
    /// It draws from this list instead of a range.
    pub pick: Option<Box<Draw<f32>>>,
}

/// Arguments for `Command::RndDraw`: a value that draws on a clock draws one
/// now as well (`reroll`), and goes on in its own time.
pub struct RndDrawArgs {
    pub id: ProcId,
    pub owner: ProcOwner,
    /// Frames it glides over to the new value, if it has no `over` of its own.
    pub glide: u32,
}

/// What the mirror keeps of a random parameter.
#[derive(Clone, Debug)]
pub struct RndRepr {
    pub(crate) id: ProcId,
    pub(crate) owner: ProcOwner,
    pub(crate) target: LfoTarget,
    /// Where it prints: `pan`, `lo.cutoff`.
    pub(crate) param: String,
    /// The setting as written: `(roll(0.5, 2) every 4b over 1b)`.
    pub(crate) text: String,
    /// The clock it counts on.
    pub(crate) tempo: TempoId,
    /// Whether `by` chose that clock (otherwise it follows its owner's).
    pub(crate) by: bool,
}

fn remove_cmd(id: ProcId) -> Command {
    Command::ProcEdit(ProcEditArgs {
        id,
        op: ProcOp::Remove,
    })
}

impl EngineState {
    /// The random value on `target` of `owner`, if it has one.
    pub(crate) fn rnd_on(&self, owner: ProcOwner, target: LfoTarget) -> Option<&RndRepr> {
        self.rnds
            .values()
            .find(|r| r.owner == owner && r.target == target)
    }

    /// The random values of `owner`, in the order `state` prints them.
    /// One a waiting line makes isn't there yet.
    pub(crate) fn rnds_of(&self, owner: ProcOwner) -> Vec<&RndRepr> {
        let mut v: Vec<&RndRepr> = (self.rnds.values())
            .filter(|r| r.owner == owner && !self.is_pending(super::super::AnyId::Proc(r.id)))
            .collect();
        v.sort_by(|a, b| a.param.cmp(&b.param));
        v
    }

    /// Takes a random value out of the mirror and returns the command that
    /// removes its process from the engine.
    pub(crate) fn remove_rnd(&mut self, id: ProcId) -> Option<Command> {
        self.rnds.remove(&id)?;
        self.ids.procs.free(id);
        Some(remove_cmd(id))
    }

    /// The random value on `target` of `owner` goes: the command for the
    /// engine, if there was one.
    pub(crate) fn remove_rnd_on(&mut self, owner: ProcOwner, target: LfoTarget) -> Option<Command> {
        let id = self.rnd_on(owner, target)?.id;
        self.remove_rnd(id)
    }

    /// The owner is going, and the engine removes its processes: free the
    /// random values' IDs in the mirror.
    pub(crate) fn drop_rnds_of(&mut self, owner: ProcOwner) {
        let ids: Vec<ProcId> = self
            .rnds
            .values()
            .filter(|r| r.owner == owner)
            .map(|r| r.id)
            .collect();
        for id in ids {
            self.rnds.remove(&id);
            self.ids.procs.free(id);
        }
    }

    /// The random values of `owner` aimed at what `hit` names are removed,
    /// in the mirror and (by the commands returned) in the engine, with a
    /// warning each.
    pub(crate) fn drop_rnds_where(
        &mut self,
        owner: ProcOwner,
        what: &str,
        hit: impl Fn(LfoTarget) -> bool,
    ) -> Vec<Command> {
        let doomed: Vec<(ProcId, String)> = self
            .rnds
            .values()
            .filter(|r| r.owner == owner && hit(r.target))
            .map(|r| (r.id, r.param.clone()))
            .collect();
        let mut cmds = Vec::new();
        for (id, param) in doomed {
            let who = self.owner_path(owner, &param);
            cmds.extend(self.remove_rnd(id));
            self.warnings.push((
                crate::audio_processing::commands::lang::Code::ReceiverDropped,
                format!("the random value of '{who}' went with the {what} it set"),
            ));
        }
        cmds
    }
}

/// A `Batch` of commands, or the one command.
pub(crate) fn batch(mut cmds: Vec<Command>) -> Command {
    if cmds.len() == 1 {
        return cmds.remove(0);
    }
    Command::Batch(BatchArgs { cmds })
}

/// What a random parameter is, before it has an ID.
pub(crate) struct NewRnd {
    pub owner: ProcOwner,
    pub target: LfoTarget,
    pub param: String,
    pub text: String,
    pub tempo: TempoId,
    pub by: bool,
    pub draw: Draw<f32>,
    pub every: Option<f64>,
    pub glide: u32,
    pub curve: Curve,
    pub rng: X128P,
    pub over: Option<RangeOver>,
}

impl CmdProcessor {
    /// Records a random parameter in the mirror and returns the
    /// `Command::Rnd` that adds its process.
    pub(in crate::audio_processing::commands) fn make_rnd(
        &mut self,
        new: NewRnd,
    ) -> CmdResult<Command> {
        let proc = alloc(&mut self.engine_state.ids.procs, "processes")?;
        self.engine_state.rnds.insert(
            proc,
            RndRepr {
                id: proc,
                owner: new.owner,
                target: new.target,
                param: new.param,
                text: new.text,
                tempo: new.tempo,
                by: new.by,
            },
        );
        let along = self.engine_state.staging && !new.by;
        Ok(Command::Rnd(RndArgs {
            proc,
            owner: new.owner,
            tempo: TempoUse::Shared(new.tempo).for_proc(along),
            target: new.target,
            draw: Box::new(new.draw),
            every: new.every,
            glide: new.glide,
            curve: new.curve,
            rng: new.rng,
            over: new.over,
        }))
    }
}
