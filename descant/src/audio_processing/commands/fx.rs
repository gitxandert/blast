//! Voice effects (FXa): the arguments of `Command::Fx`, the mirror of a
//! voice's chain, and the typed core the language lowers into. The mirror
//! decides the ids and when an insert must carry a bigger `Vec` (`room`);
//! the engine applies what arrives.

use std::sync::Arc;

use super::errors::{CmdErr, CmdResult};
use super::reprs::{EngineState, GroupId, ProcOwner, TrackId, VoiceId};
use super::space::SpaceRepr;
use super::{CmdProcessor, Command};
use crate::audio_processing::engine::fx::space::{Convolver, Kernel};
use crate::audio_processing::engine::fx::{FxFlag, FxType, KeyRef, own_settings, param_of};
use crate::audio_processing::engine::glide::Curve;
use crate::audio_processing::engine::{FX_PARAMS, FxKind, FxSlot};
use crate::audio_processing::processes::LfoTarget;

/// Whose chain a command acts on: a voice's own, or a group's mix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FxOwner {
    Voice(VoiceId),
    Group(GroupId),
}

/// What a `Command::Fx` does to one effect.
pub enum FxOp {
    /// Appends an effect. `room` is a bigger empty `Vec`, sent when the chain
    /// is full; the engine moves the chain into it.
    Insert {
        kind: FxKind,
        params: [f32; FX_PARAMS],
        room: Option<Vec<FxSlot>>,
    },
    /// A filter changes type: it keeps its place and parameters, and its
    /// memory is cleared.
    Retype {
        kind: FxKind,
        params: [f32; FX_PARAMS],
    },
    /// Sets a parameter (an index among the kind's settings that aren't `type`), at once or as a
    /// glide of `frames`.
    Set {
        param: u8,
        value: f32,
        frames: u32,
        curve: Curve,
    },
    /// `stop`: `(true, true)`; `pause`: `(true, false)`; `start`:
    /// `(false, true)`; `resume`: `(false, false)`.
    Bypass {
        on: bool,
        clear: bool,
    },
    Remove,
    /// Gives a delay its memory: after its `Insert`, and when `length`
    /// changes. Its echoes start empty.
    Line {
        line: Box<[f32]>,
    },
    /// Makes a reverb a recorded one, right after its `Insert`.
    Space {
        /// The sound it is made from, if it isn't a packaged one.
        track: Option<TrackId>,
        convolver: Box<Convolver>,
    },
    /// Another recording for a recorded reverb: it crossfades.
    Kernel {
        /// As for `Space`.
        track: Option<TrackId>,
        kernel: Arc<Kernel>,
    },
    /// Sets `pingpong`, or whether the time is in beats. No parameter.
    Flag {
        which: FxFlag,
        on: bool,
    },
    /// Points reference `which` of the effect (a `comp`'s `sidechain=`) at an
    /// object, or at none. The engine counts which objects are keys again.
    SetRef {
        which: u8,
        target: KeyRef,
    },
    /// Where the effect reads what its reference `which` names: the pre key
    /// (`tap=pre`) or the post key. Names no object.
    SetTap {
        which: u8,
        pre: bool,
    },
}

/// Arguments for `Command::Fx`.
pub struct FxArgs {
    pub owner: FxOwner,
    /// The effect, by its id within the owner (16 bits).
    pub id: u16,
    pub op: FxOp,
}

/// How a bypassed effect got that way (`stop` clears its memory, `pause`
/// keeps it); `state` prints it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bypass {
    Stopped,
    Paused,
}

/// What an effect's `sidechain=` names: a voice or a group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyTarget {
    Voice(VoiceId),
    Group(GroupId),
}

impl KeyTarget {
    /// The engine's reference to it.
    pub fn key_ref(self) -> KeyRef {
        match self {
            KeyTarget::Voice(v) => KeyRef::Voice { index: v.0 },
            KeyTarget::Group(g) => KeyRef::Group { index: g.0 },
        }
    }
}

/// An effect in the mirror.
#[derive(Clone)]
pub struct FxRepr {
    pub(crate) name: String,
    pub(crate) id: u16,
    pub(crate) kind: FxKind,
    /// Every parameter's value, as the engine will hold it (a glide's
    /// target), whether or not the kind uses it.
    pub(crate) params: [f32; FX_PARAMS],
    pub(crate) bypass: Option<Bypass>,
    /// The recording a reverb is made `from`.
    pub(crate) space: Option<SpaceRepr>,
    /// What its `sidechain=` (a comp) or `to=` (a send) names, if anything.
    pub(crate) sidechain: Option<KeyTarget>,
    /// Its `tap=pre`, or a send's `pre=yes`; kept with no sidechain too, for when one is set.
    pub(crate) tap_pre: bool,
    /// What the engine's reference names right now. `sidechain` is what the
    /// mirror says, which a line that waits has already changed; this is set
    /// when a `SetRef` goes out at once, or when the waiting line carrying
    /// one runs. W110 is for what the engine held.
    pub(crate) held: Option<KeyTarget>,
    /// `held` isn't known: reports of waiting lines were lost, and the order
    /// the lines ran in can't be told. No W110 until a `SetRef` makes it
    /// known again.
    pub(crate) held_unknown: bool,
}

// An effect's flags are kept in the last two parameters of the mirror, which
// no effect with flags uses, so they follow every rule a parameter does (a
// waiting line's, a rollback's). A delay's time is in beats until one says ms.
const MS_SLOT: usize = FX_PARAMS - 2;
const PINGPONG_SLOT: usize = FX_PARAMS - 1;

impl FxRepr {
    /// Whether its time setting, if it has one that may be, is in beats.
    pub(crate) fn beats(&self) -> bool {
        self.params[MS_SLOT] == 0.0
    }

    /// After the parameters of an edit from `old` to `new` were merged: if
    /// it changed a time that may be in beats, or its unit, takes both.
    pub(crate) fn merge_time(&mut self, old: &Self, new: &Self) {
        let Some(time) = own_settings(self.kind.ty).iter().position(|s| s.beats) else {
            return;
        };
        if old.params[time] != new.params[time] || old.params[MS_SLOT] != new.params[MS_SLOT] {
            self.params[time] = new.params[time];
            self.params[MS_SLOT] = new.params[MS_SLOT];
        }
    }

    /// Its `pingpong=yes`.
    pub(crate) fn pingpong(&self) -> bool {
        self.kind.ty == FxType::Delay && self.params[PINGPONG_SLOT] != 0.0
    }
}

/// The most sends a voice can have.
pub(crate) const MAX_SENDS: usize = 4;

/// The most effects a voice can have: ids are 16 bits.
const MAX_FX: u32 = u16::MAX as u32 + 1;

/// What a reverb made from a recording starts on, where that isn't what an
/// artificial one does: a recording has its own highs and its own gap.
pub(crate) fn recorded_defaults(params: &mut [f32; FX_PARAMS]) {
    for (setting, value) in [("tone", 20_000.0), ("pre", 0.0)] {
        if let Some(p) = param_of(FxType::Reverb, setting) {
            params[p] = value;
        }
    }
}

impl EngineState {
    /// The reverbs made from the track called `name`, as `pads.r`.
    pub(crate) fn reverbs_using_track(&self, name: &str) -> Vec<String> {
        let made = |f: &&FxRepr| {
            f.space
                .as_ref()
                .is_some_and(|s| s.track.is_some() && s.name == name)
        };
        let voices = self.voices.values().flat_map(|r| {
            let owner = self.display_name(r.id).unwrap_or_default();
            let fx = r.fx.iter().filter(made);
            fx.map(move |f| format!("{owner}.{}", f.name))
        });
        let groups = self.groups.iter().flat_map(|(g, r)| {
            let owner = self.name_of(super::AnyId::Group(*g));
            let fx = r.fx.iter().filter(made);
            fx.map(move |f| format!("{owner}.{}", f.name))
        });
        let mut out: Vec<String> = voices.chain(groups).collect();
        out.sort();
        out
    }

    /// Whether `owner` has an effect called `name`.
    pub(crate) fn has_fx(&self, owner: ProcOwner, name: &str) -> bool {
        match owner {
            ProcOwner::Voice(v) => self
                .voices
                .get(&v)
                .is_some_and(|r| r.fx.iter().any(|f| f.name == name)),
            ProcOwner::Group(g) => self
                .groups
                .get(&g)
                .is_some_and(|r| r.fx.iter().any(|f| f.name == name)),
            ProcOwner::Session => false,
        }
    }
}

impl EngineState {
    /// Whether nothing is in `g`, no voice and no group.
    pub(crate) fn is_empty_group(&self, g: GroupId) -> bool {
        self.groups.get(&g).is_some_and(|r| r.members.is_empty())
            && !self.groups.values().any(|r| r.parent == Some(g))
    }

    /// Whether `g` is a return: nothing is in it, and a voice sends to it.
    pub(crate) fn is_return(&self, g: GroupId) -> bool {
        self.is_empty_group(g)
            && self.voices.values().any(|v| {
                v.fx.iter()
                    .any(|f| f.kind.ty == FxType::Send && f.sidechain == Some(KeyTarget::Group(g)))
            })
    }
}

impl EngineState {
    /// A removed voice or group (`name` is how it was called) is no longer
    /// listened to: every effect that named it goes back to its own input,
    /// and says so (W110, in `key_gone` until `settle_warnings`). The engine clears its own
    /// references when it applies the removal.
    pub(crate) fn drop_key_refs(&mut self, gone: KeyTarget, name: &str) {
        let owners: Vec<FxOwner> = self
            .voices
            .keys()
            .map(|v| FxOwner::Voice(*v))
            .chain(self.groups.keys().map(|g| FxOwner::Group(*g)))
            .collect();
        let mut said = Vec::new();
        for owner in owners {
            let owner_name = match owner {
                FxOwner::Voice(v) => self.display_name(v),
                FxOwner::Group(g) => self.group_path(g),
            }
            .unwrap_or_default();
            if let Some((list, _)) = self.fx_list_mut(owner) {
                for f in list.iter_mut() {
                    // W110 is for what the engine held; a name only a waiting
                    // line gave it (not run yet) is forgotten quietly
                    if f.held == Some(gone) && !f.held_unknown {
                        let now = match f.kind.ty {
                            FxType::Send => "it goes nowhere until you give it another to=",
                            _ => "it listens to its own input",
                        };
                        said.push((
                            owner,
                            f.id,
                            format!("{owner_name}.{}: {name} is gone; {now}", f.name),
                        ));
                        f.held = None;
                    }
                    if f.sidechain == Some(gone) {
                        f.sidechain = None;
                    }
                }
            }
        }
        self.key_gone.extend(said);
    }

    /// Every effect that named `gone` names nothing, with no warning (what
    /// it was is forgotten, not removed: a dropped waiting line made it).
    pub(crate) fn clear_sidechains(&mut self, gone: KeyTarget) {
        for r in self.voices.values_mut() {
            for f in r.fx.iter_mut() {
                if f.sidechain == Some(gone) {
                    f.sidechain = None;
                }
                if f.held == Some(gone) {
                    f.held = None;
                }
            }
        }
        for r in self.groups.values_mut() {
            for f in r.fx.iter_mut() {
                if f.sidechain == Some(gone) {
                    f.sidechain = None;
                }
                if f.held == Some(gone) {
                    f.held = None;
                }
            }
        }
    }

    /// The effects of an owner, in chain order (none if it doesn't exist).
    pub(crate) fn fx_list(&self, owner: FxOwner) -> &[FxRepr] {
        match owner {
            FxOwner::Voice(v) => self.voices.get(&v).map(|r| r.fx.as_slice()),
            FxOwner::Group(g) => self.groups.get(&g).map(|r| r.fx.as_slice()),
        }
        .unwrap_or(&[])
    }

    /// The effects and chain capacity of an owner, if it exists.
    pub(crate) fn fx_list_mut(&mut self, owner: FxOwner) -> Option<(&mut Vec<FxRepr>, &mut usize)> {
        match owner {
            FxOwner::Voice(v) => self.voices.get_mut(&v).map(|r| (&mut r.fx, &mut r.fx_cap)),
            FxOwner::Group(g) => self.groups.get_mut(&g).map(|r| (&mut r.fx, &mut r.fx_cap)),
        }
    }
}

impl CmdProcessor {
    // the owner's effect `id`, if both exist
    fn fx_repr_mut(&mut self, owner: FxOwner, id: u16) -> Option<&mut FxRepr> {
        self.engine_state
            .fx_list_mut(owner)?
            .0
            .iter_mut()
            .find(|f| f.id == id)
    }

    /// Appends an effect called `name` to the voice's chain, in the mirror,
    /// and returns the command. The id is the lowest free one; the command
    /// carries `room` when the chain is full.
    pub(crate) fn make_fx(
        &mut self,
        owner: FxOwner,
        name: &str,
        kind: FxKind,
        params: [f32; FX_PARAMS],
    ) -> CmdResult<Command> {
        let staged = self.engine_state.staging;
        let (list, cap) = self
            .engine_state
            .fx_list_mut(owner)
            .ok_or_else(|| match owner {
                FxOwner::Voice(v) => CmdErr::NoItem {
                    ty: "voice".to_string(),
                    name: v.0.to_string(),
                },
                FxOwner::Group(g) => CmdErr::NoItem {
                    ty: "group".to_string(),
                    name: g.0.to_string(),
                },
            })?;
        let sends = list.iter().filter(|f| f.kind.ty == FxType::Send).count();
        if kind.ty == FxType::Send && sends >= MAX_SENDS {
            return Err(CmdErr::LimitReached {
                kind: "sends in one voice",
                limit: MAX_SENDS as u32,
            });
        }
        let id = (0..=u16::MAX)
            .find(|id| !list.iter().any(|f| f.id == *id))
            .ok_or(CmdErr::LimitReached {
                kind: "effects",
                limit: MAX_FX - 1,
            })?;
        // the engine's chain has room for `fx_cap` effects; a full one is
        // moved into a Vec with twice the room. An effect that waits always
        // brings room for the whole mirror list and leaves `fx_cap` alone: if
        // its line is dropped the engine's chain did not grow, and a later
        // insert (which sees a list longer than `fx_cap`) brings its own.
        let room = (staged || list.len() >= *cap).then(|| {
            let room = (*cap * 2).max(list.len() + 1).max(1);
            if !staged {
                *cap = room;
            }
            Vec::with_capacity(room)
        });
        list.push(FxRepr {
            name: name.to_string(),
            id,
            kind,
            params,
            bypass: None,
            space: None,
            sidechain: None,
            tap_pre: false,
            held: None,
            held_unknown: false,
        });
        Ok(Command::Fx(FxArgs {
            owner,
            id,
            op: FxOp::Insert { kind, params, room },
        }))
    }

    /// Sets a parameter in the mirror and returns the command; `frames > 0`
    /// is a glide to `value`. A random value on the parameter ends (RNDc).
    pub(crate) fn set_fx_param(
        &mut self,
        owner: FxOwner,
        id: u16,
        param: usize,
        value: f32,
        frames: u32,
        curve: Curve,
    ) -> Command {
        let proc_owner = match owner {
            FxOwner::Voice(v) => ProcOwner::Voice(v),
            FxOwner::Group(g) => ProcOwner::Group(g),
        };
        let removed = self.engine_state.remove_rnd_on(
            proc_owner,
            LfoTarget::Fx {
                id,
                param: param as u8,
            },
        );
        let set = self.set_fx_param_raw(owner, id, param, value, frames, curve);
        match removed {
            Some(r) => super::procs::rnd::batch(vec![r, set]),
            None => set,
        }
    }

    /// `set_fx_param` that leaves a random value alone: its first value.
    pub(crate) fn set_fx_param_raw(
        &mut self,
        owner: FxOwner,
        id: u16,
        param: usize,
        value: f32,
        frames: u32,
        curve: Curve,
    ) -> Command {
        if let Some(r) = self.fx_repr_mut(owner, id) {
            r.params[param] = value;
        }
        Command::Fx(FxArgs {
            owner,
            id,
            op: FxOp::Set {
                param: param as u8,
                value,
                frames,
                curve,
            },
        })
    }

    /// The command that gives effect `id` its memory, empty.
    pub(crate) fn line_fx(&self, owner: FxOwner, id: u16, line: Box<[f32]>) -> Command {
        Command::Fx(FxArgs {
            owner,
            id,
            op: FxOp::Line { line },
        })
    }

    /// Gives a reverb a recording in the mirror, and returns the command.
    pub(crate) fn space_fx(
        &mut self,
        owner: FxOwner,
        id: u16,
        space: SpaceRepr,
        op: FxOp,
    ) -> Command {
        if let Some(r) = self.fx_repr_mut(owner, id) {
            r.space = Some(space);
        }
        Command::Fx(FxArgs { owner, id, op })
    }

    /// Sets `pingpong`, or whether the time is in beats, in the mirror, and
    /// returns the command.
    pub(crate) fn flag_fx(&mut self, owner: FxOwner, id: u16, which: FxFlag, on: bool) -> Command {
        if let Some(r) = self.fx_repr_mut(owner, id) {
            match which {
                FxFlag::PingPong => r.params[PINGPONG_SLOT] = f32::from(u8::from(on)),
                FxFlag::Beats => r.params[MS_SLOT] = f32::from(u8::from(!on)),
            }
        }
        Command::Fx(FxArgs {
            owner,
            id,
            op: FxOp::Flag { which, on },
        })
    }

    /// Switches a filter to another type, in the mirror, and returns the
    /// command. The parameters it carries are the ones the filter has now;
    /// settings that came with the type change follow as `Set`s.
    pub(crate) fn retype_fx(&mut self, owner: FxOwner, id: u16, kind: FxKind) -> Command {
        let mut params = [0.0; FX_PARAMS];
        if let Some(r) = self.fx_repr_mut(owner, id) {
            r.kind = kind;
            params = r.params;
        }
        Command::Fx(FxArgs {
            owner,
            id,
            op: FxOp::Retype { kind, params },
        })
    }

    /// Bypasses an effect or brings it back, in the mirror, and returns the
    /// command (`state`: `Some` when it is bypassed afterwards).
    pub(crate) fn bypass_fx(
        &mut self,
        owner: FxOwner,
        id: u16,
        state: Option<Bypass>,
        clear: bool,
    ) -> Command {
        if let Some(r) = self.fx_repr_mut(owner, id) {
            r.bypass = state;
        }
        Command::Fx(FxArgs {
            owner,
            id,
            op: FxOp::Bypass {
                on: state.is_some(),
                clear,
            },
        })
    }

    /// Sets what effect `id` listens to and where it reads it (`None` leaves
    /// that part alone), in the mirror. Answers whether anything changed, and
    /// the commands: a `SetRef` when the sidechain moves, a `SetTap` when the
    /// tap does. A tap never names an object, so a waiting line's sidechain
    /// (which the engine doesn't have yet) is never sent early by it. A line
    /// typed now compares with what the engine holds (`held`), a waiting one
    /// with what the mirror says.
    pub(crate) fn set_fx_key(
        &mut self,
        owner: FxOwner,
        id: u16,
        sidechain: Option<Option<KeyTarget>>,
        tap_pre: Option<bool>,
    ) -> (bool, Vec<Command>) {
        let staging = self.engine_state.staging;
        let Some(r) = self.fx_repr_mut(owner, id) else {
            return (false, Vec::new());
        };
        let before = (r.sidechain, r.tap_pre);
        let mut cmds = Vec::new();
        let op = |op| Command::Fx(FxArgs { owner, id, op });
        let mut differs = false;
        if let Some(s) = sidechain {
            // a line that gives `sidechain=` always sends it: a repeat is
            // harmless, and it names its target, so a waiting line is
            // dropped with it
            differs = !staging && (s != r.held || r.held_unknown);
            r.sidechain = s;
            cmds.push(op(FxOp::SetRef {
                which: 0,
                target: s.map_or(KeyRef::None, KeyTarget::key_ref),
            }));
            // a reference that goes out now is held now; a waiting
            // line's is held when it runs (`note_schedule_fired`)
            if !staging {
                r.held = s;
                r.held_unknown = false;
            }
        }
        if let Some(t) = tap_pre
            && t != r.tap_pre
        {
            r.tap_pre = t;
            cmds.push(op(FxOp::SetTap { which: 0, pre: t }));
        }
        ((r.sidechain, r.tap_pre) != before || differs, cmds)
    }

    /// Takes an effect out of the chain, in the mirror, and returns the
    /// command. The ones after it move up; its id is free again.
    pub(crate) fn remove_fx(&mut self, owner: FxOwner, id: u16) -> Command {
        if let Some((list, _)) = self.engine_state.fx_list_mut(owner) {
            list.retain(|f| f.id != id);
            self.engine_state.freed_fx.push((owner, id));
        }
        Command::Fx(FxArgs {
            owner,
            id,
            op: FxOp::Remove,
        })
    }
}
