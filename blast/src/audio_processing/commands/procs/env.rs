//! `env`: an envelope on one parameter of a voice or group, fired by the
//! hits of its owner.

use crate::audio_processing::blast_rand::{X128P, fast_seed};
use crate::audio_processing::commands::errors::{CmdErr, CmdResult};
use crate::audio_processing::commands::process::{ProcRepr, SeqRepr};
use crate::audio_processing::commands::reprs::{ProcId, ProcOwner, TempoId, TempoLink, alloc};
use crate::audio_processing::commands::tempo::TempoUse;
use crate::audio_processing::commands::{BatchArgs, CmdProcessor, Command, ProcSetting};
use crate::audio_processing::processes::{Draw, EnvCurve, EnvShape, LfoTarget, RangeOver};

/// Arguments for `Command::Env`.
pub struct EnvArgs {
    pub proc: ProcId,
    pub owner: ProcOwner,
    /// The clock of its owner (an env reads no clock, but a process slot
    /// has one).
    pub tempo: TempoUse,
    /// The stages and the depth, each possibly drawn on every hit. Boxed so
    /// that a command stays small; it moves into the env as it is.
    pub shape: Box<EnvShape>,
    pub target: LfoTarget,
    /// Where the draws come from (`seed=`, or a fresh seed).
    pub rng: X128P,
}

/// One setting of an env's shape. An edit sends one at a time (a pick is
/// 68 bytes, so a whole shape would swell every `Command`, and boxing it
/// would free the old box on the audio thread).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EnvSet {
    Attack(Draw<u32>),
    Decay(Draw<u32>),
    Sustain(Draw<f32>),
    Hold(Option<Draw<u32>>),
    Release(Draw<u32>),
    Depth(Draw<f32>),
    Curve(EnvCurve),
}

impl EnvSet {
    /// The setting it sets; `curve` has no glide.
    pub fn setting(&self) -> Option<ProcSetting> {
        Some(match self {
            EnvSet::Attack(_) => ProcSetting::Attack,
            EnvSet::Decay(_) => ProcSetting::Decay,
            EnvSet::Sustain(_) => ProcSetting::Sustain,
            EnvSet::Hold(_) => ProcSetting::Hold,
            EnvSet::Release(_) => ProcSetting::Release,
            EnvSet::Depth(_) => ProcSetting::EnvDepth,
            EnvSet::Curve(_) => return None,
        })
    }

    /// What differs between two shapes, one `EnvSet` each.
    pub fn diff(old: &EnvShape, new: &EnvShape) -> Vec<EnvSet> {
        let mut out = Vec::new();
        if old.attack != new.attack {
            out.push(EnvSet::Attack(new.attack));
        }
        if old.decay != new.decay {
            out.push(EnvSet::Decay(new.decay));
        }
        if old.sustain != new.sustain {
            out.push(EnvSet::Sustain(new.sustain));
        }
        if old.hold != new.hold {
            out.push(EnvSet::Hold(new.hold));
        }
        if old.release != new.release {
            out.push(EnvSet::Release(new.release));
        }
        if old.depth != new.depth {
            out.push(EnvSet::Depth(new.depth));
        }
        if old.curve != new.curve {
            out.push(EnvSet::Curve(new.curve));
        }
        out
    }
}

/// Arguments for `Command::EnvEdit`: one change to an env, without removing
/// it (a restated env with several changes makes several of these, in a
/// batch). A new setting takes effect at the next hit.
pub struct EnvEditArgs {
    pub id: ProcId,
    pub set: Option<EnvSet>,
    pub target: Option<LfoTarget>,
    /// Re-seeds the draws.
    pub rng: Option<X128P>,
    /// `over` after `set`'s value: the range glides there.
    pub over: RangeOver,
}

/// The settings of an env as written (`200ms`, `0.5`, `pick(0.5b, 1b)`,
/// `retrigger`); empty for a default. `state` prints them back. `sustain`
/// and `depth` are kept only when they are random: a plain number is
/// printed from its value.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EnvText {
    pub(crate) attack: String,
    pub(crate) decay: String,
    pub(crate) sustain: String,
    pub(crate) hold: String,
    pub(crate) release: String,
    pub(crate) depth: String,
}

/// What the mirror keeps of an env, for `state` and the no-op check.
#[derive(Clone, Debug, PartialEq)]
pub struct EnvRepr {
    /// In frames, as lowered.
    pub(crate) shape: EnvShape,
    pub(crate) text: EnvText,
    pub(crate) target: LfoTarget,
    /// The target as written (`gain`, `lo.cutoff`).
    pub(crate) target_text: String,
    /// `seed=`, if one was given.
    pub(crate) seed: Option<u64>,
    /// Whether the engine's rng was seeded for real (a seed, or something
    /// random to draw); a later random setting seeds it if not.
    pub(crate) live_rng: bool,
    pub(crate) paused: bool,
    pub(crate) stopped: bool,
}

/// An env to make: the language's `env` statement, lowered.
pub(crate) struct NewEnv {
    pub shape: EnvShape,
    pub text: EnvText,
    pub target: LfoTarget,
    pub target_text: String,
    pub seed: Option<u64>,
}

/// What a restated env changes (`edit_env`).
#[derive(Default)]
pub(crate) struct EnvChange {
    pub shape: Option<EnvShape>,
    pub text: Option<EnvText>,
    pub target: Option<(LfoTarget, String)>,
    pub seed: Option<u64>,
    /// Another spelling of the same target.
    pub target_text: Option<String>,
    /// The `over` of each setting that changes, by `ProcSetting::slot`.
    pub over: [RangeOver; ProcSetting::SLOTS],
}

impl EnvChange {
    pub(crate) fn is_empty(&self) -> bool {
        self.shape.is_none()
            && self.text.is_none()
            && self.target.is_none()
            && self.seed.is_none()
            && self.target_text.is_none()
    }
}

impl CmdProcessor {
    /// Creates an env called `name` on `owner`, a voice or a group, on the
    /// owner's clock `tempo` (linked by `link`).
    pub(in crate::audio_processing::commands) fn make_env(
        &mut self,
        owner: ProcOwner,
        name: &str,
        new: &NewEnv,
        tempo: TempoId,
        link: TempoLink,
    ) -> CmdResult<Command> {
        let es = &self.engine_state;
        let Some(procs) = es.owner_procs(owner) else {
            return Err(CmdErr::NoItem {
                ty: "Owner".to_string(),
                name: name.to_string(),
            });
        };
        let member = match owner {
            ProcOwner::Group(g) => es
                .groups
                .get(&g)
                .is_some_and(|g| g.member_names.contains_key(name)),
            ProcOwner::Voice(_) | ProcOwner::Session => false,
        };
        if procs
            .get(name)
            .is_some_and(|p| !es.hidden(crate::audio_processing::commands::AnyId::Proc(*p)))
            || member
        {
            return Err(CmdErr::AlreadyIs {
                ty: "Process".to_string(),
                name: name.to_string(),
            });
        }

        let proc = alloc(&mut self.engine_state.ids.procs, "processes")?;
        let es = &mut self.engine_state;
        es.procs.insert(
            proc,
            ProcRepr {
                id: proc,
                name: name.to_string(),
                owner,
                tempo,
                link,
                enabled: true,
                packet: None,
                seq: SeqRepr::default(),
                lfo: None,
                env: Some(EnvRepr {
                    shape: new.shape,
                    text: new.text.clone(),
                    target: new.target,
                    target_text: new.target_text.clone(),
                    seed: new.seed,
                    live_rng: false,
                    paused: false,
                    stopped: false,
                }),
            },
        );
        if let Some(procs) = es.owner_procs_mut(owner) {
            procs.insert(name.to_string(), proc);
        }
        // an env with nothing random draws nothing, so it leaves `fast_seed`
        // alone (a seeded render stays as it was before random envs)
        let live = new.seed.is_some() || new.shape.is_random();
        let rng = match new.seed {
            Some(seed) => X128P::new(seed),
            None if live => X128P::new(fast_seed()),
            None => X128P::new(0),
        };
        if let Some(env) = es.procs.get_mut(&proc).and_then(|p| p.env.as_mut()) {
            env.live_rng = live;
        }
        Ok(Command::Env(EnvArgs {
            proc,
            owner,
            tempo: TempoUse::Shared(tempo),
            shape: Box::new(new.shape),
            target: new.target,
            rng,
        }))
    }

    /// Changes an env in the mirror and returns the `EnvEdit` that does the
    /// same in the engine.
    pub(in crate::audio_processing::commands) fn edit_env(
        &mut self,
        id: ProcId,
        change: EnvChange,
    ) -> Command {
        let Some(env) = self
            .engine_state
            .procs
            .get_mut(&id)
            .and_then(|r| r.env.as_mut())
        else {
            return Command::Batch(BatchArgs { cmds: Vec::new() });
        };
        let old = env.shape;
        let mut sets = Vec::new();
        if let Some(shape) = change.shape {
            sets = EnvSet::diff(&old, &shape);
            env.shape = shape;
        }
        if let Some(text) = change.text {
            env.text = text;
        }
        if let Some((target, text)) = &change.target {
            env.target = *target;
            env.target_text = text.clone();
        }
        if let Some(text) = &change.target_text {
            env.target_text = text.clone();
        }
        if let Some(seed) = change.seed {
            env.seed = Some(seed);
        }
        // the first random setting of an env that had none seeds its rng
        let mut rng = change.seed.map(X128P::new);
        if rng.is_none() && !env.live_rng && env.shape.is_random() {
            rng = Some(X128P::new(fast_seed()));
        }
        env.live_rng |= rng.is_some();
        let mut cmds: Vec<Command> = sets
            .into_iter()
            .map(|set| {
                Command::EnvEdit(EnvEditArgs {
                    id,
                    set: Some(set),
                    target: None,
                    rng: None,
                    over: set
                        .setting()
                        .map_or_else(RangeOver::default, |s| change.over[s.slot()]),
                })
            })
            .collect();
        if change.target.is_some() || rng.is_some() {
            cmds.push(Command::EnvEdit(EnvEditArgs {
                id,
                set: None,
                target: change.target.map(|t| t.0),
                rng,
                over: RangeOver::default(),
            }));
        }
        match cmds.len() {
            1 => cmds.remove(0),
            _ => Command::Batch(BatchArgs { cmds }),
        }
    }
}

/// The word for a curve, as written.
pub(crate) fn curve_word(curve: EnvCurve) -> &'static str {
    match curve {
        EnvCurve::Lin => "lin",
        EnvCurve::Exp => "exp",
    }
}
