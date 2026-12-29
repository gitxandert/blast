//! Tempo states and clocks.

use super::errors::CmdResult;
use super::follow::ClockOf;
use super::lang::ast::ActionWord;
use super::reprs::Target;
use super::reprs::{
    EngineState, GroupId, ProcId, ProcOwner, TempoId, TempoLink, TempoOwner, VoiceId, alloc,
};
use super::{BatchArgs, CmdProcessor, Command, VisId};
use crate::audio_processing::commands::AnyId;
use crate::audio_processing::dsc_time::dsc_time::TempoUnit;
use crate::audio_processing::engine::glide::Curve;

/// Whether a clock runs, as the engine's `TempoState.active` and the
/// start/stop history say (CLKG). `Running` is exactly `active`; `Paused`
/// and `Stopped` are both inactive, but only a stopped clock refuses a
/// glide (E409).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockRun {
    Stopped,
    Paused,
    Running,
}

/// A live TempoState in the mirror.
#[derive(Clone, Debug, PartialEq)]
pub struct TempoRepr {
    pub(crate) id: TempoId,
    pub(crate) owner: TempoOwner,
    pub(crate) unit: TempoUnit,
    /// In `unit`s.
    pub(crate) interval: f32,
    /// Kept by the same rules the engine follows (`EngineState::run_*`):
    /// nothing in the engine changes it except a command.
    pub(crate) run: ClockRun,
}

/// A tempo a command creates. The engine converts `interval` to samples.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TempoInit {
    pub id: TempoId,
    pub unit: TempoUnit,
    pub interval: f32,
}

/// How a new object gets its tempo. An `Own` tempo's owner follows from the
/// command (voice: the voice; group: the group; seq: the process's owner).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TempoUse {
    Own(TempoInit),
    Shared(TempoId),
    /// For a process that a line which waits makes: the clock its owner is on
    /// when the line runs (this one, as far as the line knows).
    Owner(TempoId),
}

impl TempoUse {
    /// `tempo`, for a process that is on it because its owner is (`along`).
    pub(crate) fn for_proc(self, along: bool) -> Self {
        match self {
            TempoUse::Shared(id) if along => TempoUse::Owner(id),
            tempo => tempo,
        }
    }

    /// The tempo's ID, own or shared.
    pub fn id(self) -> TempoId {
        match self {
            TempoUse::Own(init) => init.id,
            TempoUse::Shared(id) | TempoUse::Owner(id) => id,
        }
    }
}

/// Arguments for `Command::Tc`.
pub struct TcArgs {
    pub tempo: TempoInit,
}

/// Arguments for `Command::TempoSet`: a tempo changes its rate, keeping its
/// position (`unit` and `interval` as written, as in `TempoInit`).
pub struct TempoSetArgs {
    pub id: TempoId,
    pub unit: TempoUnit,
    pub interval: f32,
    /// 0: at once. Otherwise the rate glides to the new one over this many
    /// frames of the clock running (REQ-074).
    pub frames: u32,
    /// The shape of the glide.
    pub curve: Curve,
}

/// Arguments for `Command::TempoFree`: a tempo nothing uses is dropped.
pub struct TempoFreeArgs {
    /// The clock of its own that something leaves in a line that waited: it
    /// goes only if it is still there and nothing reads it by then.
    pub waits: bool,
    pub id: TempoId,
}

/// Arguments for `Command::TempoAssign`: an existing object takes another
/// tempo. An `Own` tempo is created for it, owned by the target.
pub struct TempoAssignArgs {
    pub target: TempoTarget,
    pub tempo: TempoUse,
    /// For a voice: it takes the clock of the next group it is put in
    /// (`TempoLink::follows_parent`).
    pub adopts: bool,
    /// For a voice: whether it is on this clock because its group is; `None`
    /// leaves that as it was.
    pub of_group: Option<bool>,
    /// Only if this voice or group is in that group when the line runs (or in
    /// none): it is what the clock was chosen by.
    pub placed: Option<(TempoTarget, Option<GroupId>)>,
    /// A line that waited: a group takes along who came since it was typed.
    pub waits: bool,
}

/// What a `TempoAssign` points at another tempo.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TempoTarget {
    Voice(VoiceId),
    Group(GroupId),
    Proc(ProcId),
}

/// A tempo still to be created: its unit and interval, before it has an ID.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct NewTempo {
    pub(crate) unit: TempoUnit,
    pub(crate) interval: f32,
}

/// How a command chose its tempo, before any ID is allocated.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum TempoChoice {
    Own(NewTempo),
    Shared(TempoId),
}

impl CmdProcessor {
    /// Turns a validated choice into a `TempoUse`, allocating a tempo ID for
    /// an own tempo. The `TempoRepr` is inserted by `insert_tempo` once every
    /// allocation of the command has succeeded.
    pub(super) fn alloc_tempo(&mut self, choice: TempoChoice) -> CmdResult<TempoUse> {
        Ok(match choice {
            TempoChoice::Own(t) => TempoUse::Own(TempoInit {
                id: alloc(&mut self.engine_state.ids.tempos, "tempos")?,
                unit: t.unit,
                interval: t.interval,
            }),
            TempoChoice::Shared(id) => TempoUse::Shared(id),
        })
    }

    /// Records an own tempo in the mirror; a shared one is already there.
    pub(super) fn insert_tempo(&mut self, tempo: TempoUse, owner: TempoOwner, run: ClockRun) {
        if let TempoUse::Own(init) = tempo {
            self.engine_state.tempos.insert(
                init.id,
                TempoRepr {
                    id: init.id,
                    owner,
                    unit: init.unit,
                    interval: init.interval,
                    run,
                },
            );
        }
    }

    /// Creates a clock called `name` (the language's `clock`).
    pub(crate) fn make_clock(
        &mut self,
        name: &str,
        unit: TempoUnit,
        interval: f32,
    ) -> CmdResult<Command> {
        let tempo = TempoInit {
            id: alloc(&mut self.engine_state.ids.tempos, "tempos")?,
            unit,
            interval,
        };
        self.insert_tempo(TempoUse::Own(tempo), TempoOwner::Context, ClockRun::Stopped);
        self.engine_state
            .context_names
            .insert(name.to_string(), tempo.id);
        Ok(Command::Tc(TcArgs { tempo }))
    }
}

/// Something that uses a tempo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TempoUser {
    Voice(VoiceId),
    Group(GroupId),
    Proc(ProcId),
    Vis(VisId),
}

impl From<TempoTarget> for TempoUser {
    fn from(t: TempoTarget) -> Self {
        match t {
            TempoTarget::Voice(v) => TempoUser::Voice(v),
            TempoTarget::Group(g) => TempoUser::Group(g),
            TempoTarget::Proc(p) => TempoUser::Proc(p),
        }
    }
}

/// The name a user is listed by: `kick`, `drums.hat`, `kick.hats`.
fn user_name(state: &EngineState, user: TempoUser) -> String {
    if let TempoUser::Proc(p) = user
        && let Some(r) = state.rnds.get(&p)
    {
        return state.owner_path(r.owner, &r.param);
    }
    match user {
        TempoUser::Vis(v) => state
            .vis_by_id(v)
            .map(|r| r.name.clone())
            .unwrap_or_default(),
        TempoUser::Voice(v) => state.display_name(v).unwrap_or_default(),
        TempoUser::Group(g) => state.group_path(g).unwrap_or_default(),
        TempoUser::Proc(p) => state
            .procs
            .get(&p)
            .map(|r| match r.owner {
                ProcOwner::Voice(v) => {
                    format!("{}.{}", state.display_name(v).unwrap_or_default(), r.name)
                }
                ProcOwner::Group(g) => {
                    format!("{}.{}", state.group_path(g).unwrap_or_default(), r.name)
                }
                ProcOwner::Session => r.name.clone(),
            })
            .unwrap_or_default(),
    }
}

/// Everything in the mirror that reads tempo `id`, voices first, then seqs,
/// then groups, each by name.
pub(crate) fn tempo_users(state: &EngineState, id: TempoId) -> Vec<TempoUser> {
    // a user an earlier waiting line of the same script removes is gone by
    // the time a waiting line runs (REQ-152); a line typed now sees them all
    let proc_gone = |p: ProcId, owner: ProcOwner| {
        state.marked_here(AnyId::Proc(p)) || state.owner_gone_here(owner)
    };
    let mut users: Vec<TempoUser> = Vec::new();
    users.extend(
        state
            .voices
            .values()
            .filter(|v| {
                (v.tempo == id || state.names_clock(TempoTarget::Voice(v.id), ClockOf::Tempo(id)))
                    && !state.gone_here(v)
            })
            .map(|v| TempoUser::Voice(v.id)),
    );
    users.extend(
        state
            .procs
            .values()
            .filter(|p| p.tempo == id && !proc_gone(p.id, p.owner))
            .map(|p| TempoUser::Proc(p.id)),
    );
    users.extend(
        state
            .groups
            .values()
            .filter(|g| {
                (g.tempo == id || state.names_clock(TempoTarget::Group(g.id), ClockOf::Tempo(id)))
                    && !(state.marked_here(AnyId::Group(g.id)) && state.hides_group(g.id))
            })
            .map(|g| TempoUser::Group(g.id)),
    );
    // a random parameter value counts on a clock too (RNDc)
    users.extend(
        state
            .rnds
            .values()
            .filter(|r| r.tempo == id && !proc_gone(r.id, r.owner))
            .map(|r| TempoUser::Proc(r.id)),
    );
    users.extend(state.vis_on(id).map(|r| TempoUser::Vis(r.id)));
    sort_users(state, &mut users);
    users
}

/// The voices and groups to remove first, by name, if the removal of
/// everything in `users` waits (REQ-158); none if anything else is there.
pub(crate) fn leaving_users(state: &EngineState, users: &[TempoUser]) -> Vec<String> {
    let voice = |v: VoiceId| {
        let group = state.voices.get(&v).and_then(|r| r.group);
        match group {
            _ if state.in_limbo(AnyId::Voice(v)) => Some(TempoUser::Voice(v)),
            Some(g) if state.in_limbo(AnyId::Group(g)) => Some(TempoUser::Group(g)),
            _ => None,
        }
    };
    let group = |g: GroupId| {
        state
            .in_limbo(AnyId::Group(g))
            .then_some(TempoUser::Group(g))
    };
    let mut names: Vec<String> = Vec::new();
    for &u in users {
        let leaving = match u {
            TempoUser::Voice(v) => voice(v),
            TempoUser::Group(g) => group(g),
            TempoUser::Vis(_) => None,
            TempoUser::Proc(p) if state.in_limbo(AnyId::Proc(p)) => Some(u),
            TempoUser::Proc(p) => {
                let owner = state.procs.get(&p).map(|r| r.owner);
                match owner.or_else(|| state.rnds.get(&p).map(|r| r.owner)) {
                    Some(ProcOwner::Voice(v)) => voice(v),
                    Some(ProcOwner::Group(g)) => group(g),
                    _ => None,
                }
            }
        };
        let Some(leaving) = leaving else {
            return Vec::new();
        };
        let name = user_name(state, leaving);
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

fn sort_users(state: &EngineState, users: &mut [TempoUser]) {
    let rank = |u: &TempoUser| match u {
        TempoUser::Voice(_) => 0,
        TempoUser::Proc(_) => 1,
        TempoUser::Group(_) => 2,
        TempoUser::Vis(_) => 3,
    };
    users.sort_by_cached_key(|u| (rank(u), user_name(state, *u)));
}

/// `voice kick, seq kick.hats, group drums`.
pub(crate) fn describe_users(state: &EngineState, users: &[TempoUser]) -> String {
    users
        .iter()
        .map(|&u| {
            let kind = match u {
                TempoUser::Voice(_) => "voice",
                TempoUser::Proc(p) if state.rnds.contains_key(&p) => "random value",
                TempoUser::Proc(p) if state.procs.get(&p).is_some_and(|r| r.lfo.is_some()) => "lfo",
                TempoUser::Proc(p) if state.procs.get(&p).is_some_and(|r| r.env.is_some()) => "env",
                TempoUser::Proc(_) => "seq",
                TempoUser::Group(_) => "group",
                TempoUser::Vis(_) => "vis",
            };
            format!("{kind} {}", user_name(state, u))
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// What follows a voice's clock: voices, groups and seqs linked `Follow`.
pub(crate) fn voice_followers(state: &EngineState, leader: VoiceId) -> Vec<TempoUser> {
    let (link, named) = (TempoLink::Follow(leader), ClockOf::Voice(leader));
    let mut users: Vec<TempoUser> = Vec::new();
    users.extend(
        state
            .voices
            .values()
            .filter(|v| v.link == link || state.names_clock(TempoTarget::Voice(v.id), named))
            .map(|v| TempoUser::Voice(v.id)),
    );
    users.extend(
        state
            .procs
            .values()
            .filter(|p| p.link == link)
            .map(|p| TempoUser::Proc(p.id)),
    );
    users.extend(
        state
            .groups
            .values()
            .filter(|g| g.link == link || state.names_clock(TempoTarget::Group(g.id), named))
            .map(|g| TempoUser::Group(g.id)),
    );
    sort_users(state, &mut users);
    users
}

fn tempo_of(state: &EngineState, t: TempoTarget) -> Option<TempoId> {
    match t {
        TempoTarget::Voice(v) => state.voices.get(&v).map(|r| r.tempo),
        TempoTarget::Group(g) => state.groups.get(&g).map(|r| r.tempo),
        TempoTarget::Proc(p) => state.procs.get(&p).map(|r| r.tempo),
    }
}

fn link_of(state: &EngineState, t: TempoTarget) -> Option<TempoLink> {
    match t {
        TempoTarget::Voice(v) => state.voices.get(&v).map(|r| r.link),
        TempoTarget::Group(g) => state.groups.get(&g).map(|r| r.link),
        TempoTarget::Proc(p) => state.procs.get(&p).map(|r| r.link),
    }
}

fn follows_parent(state: &EngineState, t: TempoTarget) -> bool {
    link_of(state, t).is_some_and(|l| l.follows_parent())
}

// whether `t` is on a clock because its group is
fn on_group(state: &EngineState, t: TempoTarget) -> bool {
    link_of(state, t).is_some_and(|l| matches!(l, TempoLink::Group(_)))
}

fn set_tempo_link(
    state: &mut EngineState,
    t: TempoTarget,
    tempo: Option<TempoId>,
    link: Option<TempoLink>,
) {
    let (t_ref, l_ref) = match t {
        TempoTarget::Voice(v) => match state.voices.get_mut(&v) {
            Some(r) => (&mut r.tempo, &mut r.link),
            None => return,
        },
        TempoTarget::Group(g) => match state.groups.get_mut(&g) {
            Some(r) => (&mut r.tempo, &mut r.link),
            None => return,
        },
        TempoTarget::Proc(p) => match state.procs.get_mut(&p) {
            Some(r) => (&mut r.tempo, &mut r.link),
            None => return,
        },
    };
    if let Some(tempo) = tempo {
        *t_ref = tempo;
    }
    if let Some(link) = link {
        *l_ref = link;
    }
}

fn owner_of(state: &EngineState, t: TempoTarget) -> Option<TempoOwner> {
    match t {
        TempoTarget::Voice(v) => Some(TempoOwner::Voice(v)),
        TempoTarget::Group(g) => Some(TempoOwner::Group(g)),
        TempoTarget::Proc(p) => state.procs.get(&p).map(|r| TempoOwner::from(r.owner)),
    }
}

/// The objects that read `leader`'s clock because of how they were made, so
/// they move when it moves: voices, groups and seqs linked to it.
fn followers(state: &EngineState, leader: TempoTarget) -> Vec<TempoTarget> {
    let follows = |link: TempoLink| match leader {
        TempoTarget::Voice(v) => link == TempoLink::Follow(v),
        TempoTarget::Group(g) => link == TempoLink::Group(g),
        TempoTarget::Proc(_) => false,
    };
    let mut out: Vec<TempoTarget> = Vec::new();
    for v in state.voices.values() {
        // a member that follows its parent adopted the group's clock
        let adopted = match leader {
            TempoTarget::Group(g) => {
                v.group == Some(g)
                    && v.link == TempoLink::Parent
                    && state.groups.get(&g).is_some_and(|r| r.tempo == v.tempo)
            }
            _ => false,
        };
        if follows(v.link) || adopted {
            out.push(TempoTarget::Voice(v.id));
        }
    }
    out.extend(
        state
            .groups
            .values()
            .filter(|g| follows(g.link))
            .map(|g| TempoTarget::Group(g.id)),
    );
    out.extend(
        state
            .procs
            .values()
            .filter(|p| follows(p.link))
            .map(|p| TempoTarget::Proc(p.id)),
    );
    out
}

/// `target` and everything that moves with it (see TMP "Who moves"): a
/// voice takes its seqs that follow it and whatever follows its clock; a
/// group takes whatever follows its clock (adopted members); a seq goes
/// alone. `target` comes first.
pub(crate) fn movers(state: &EngineState, target: TempoTarget) -> Vec<TempoTarget> {
    let mut out = vec![target];
    let mut i = 0;
    while let Some(&t) = out.get(i) {
        i += 1;
        let mut more: Vec<TempoTarget> = Vec::new();
        match t {
            TempoTarget::Voice(v) => {
                more.extend(
                    state
                        .procs
                        .values()
                        .filter(|p| p.owner == ProcOwner::Voice(v) && p.link == TempoLink::Voice)
                        .map(|p| TempoTarget::Proc(p.id)),
                );
                more.extend(followers(state, t));
            }
            TempoTarget::Group(_) => more.extend(followers(state, t)),
            TempoTarget::Proc(_) => {}
        }
        for m in more {
            // (what a line before a waiting one removes is gone by then)
            let gone = match m {
                TempoTarget::Voice(v) => state.in_limbo(AnyId::Voice(v)),
                TempoTarget::Group(g) => state.in_limbo(AnyId::Group(g)),
                TempoTarget::Proc(p) => state.in_limbo(AnyId::Proc(p)),
            };
            if !out.contains(&m) && !(state.staging && gone) {
                out.push(m);
            }
        }
    }
    out
}

/// The tempo, link and tempo owner of a voice, group or seq in the mirror.
pub(crate) fn clock_of(
    state: &EngineState,
    t: TempoTarget,
) -> Option<(TempoId, TempoLink, TempoOwner)> {
    Some((tempo_of(state, t)?, link_of(state, t)?, owner_of(state, t)?))
}

impl EngineState {
    // the clock of what `t` follows, if it follows something
    fn leader_clock(&self, t: TempoTarget) -> Option<TempoId> {
        let owner = match t {
            TempoTarget::Proc(p) => match self.rnds.get(&p) {
                Some(r) if r.by => return None,
                Some(r) => return self.owner_tempo(r.owner),
                None => self.procs.get(&p).map(|r| r.owner),
            },
            _ => None,
        };
        match link_of(self, t)? {
            TempoLink::Voice => self.owner_tempo(owner?),
            TempoLink::Follow(v) => tempo_of(self, TempoTarget::Voice(v)),
            TempoLink::Group(g) => tempo_of(self, TempoTarget::Group(g)),
            TempoLink::Own | TempoLink::Parent | TempoLink::Context => None,
        }
    }

    /// After a line that waited has run: puts everything that follows
    /// something back on its clock. A clock move that waits takes along what
    /// followed when it was typed; what came since stayed behind, and what has
    /// left went with it. Clocks of their own that nothing reads then go.
    pub(crate) fn settle_clocks(&mut self) -> Vec<Command> {
        let mut moves: Vec<(TempoTarget, TempoId)> = Vec::new();
        let mut olds: Vec<TempoId> = Vec::new();
        let set = |es: &mut Self, t: TempoTarget, to: TempoId, olds: &mut Vec<TempoId>| {
            let rnd = match t {
                TempoTarget::Proc(p) => es.rnds.get_mut(&p),
                _ => None,
            };
            match rnd {
                Some(r) => olds.push(std::mem::replace(&mut r.tempo, to)),
                None => {
                    olds.extend(tempo_of(es, t));
                    set_tempo_link(es, t, Some(to), None);
                }
            }
        };
        for (t, from, to) in std::mem::take(&mut self.dragged) {
            let now = match t {
                TempoTarget::Proc(p) => (self.rnds.get(&p).map(|r| r.tempo)).or(tempo_of(self, t)),
                _ => tempo_of(self, t),
            };
            if now == Some(to) && self.tempos.contains_key(&from) {
                set(self, t, from, &mut olds);
                moves.push((t, from));
            }
        }
        let all: Vec<(TempoTarget, AnyId)> = (self.voices.keys())
            .map(|&v| (TempoTarget::Voice(v), AnyId::Voice(v)))
            .chain((self.groups.keys()).map(|&g| (TempoTarget::Group(g), AnyId::Group(g))))
            .chain(
                (self.procs.keys().chain(self.rnds.keys()))
                    .map(|&p| (TempoTarget::Proc(p), AnyId::Proc(p))),
            )
            .filter(|(_, id)| !self.is_pending(*id))
            .collect();
        // a follower may itself be followed: as many rounds as the longest chain
        for _ in 0..all.len() {
            let mut moved = false;
            for (t, _) in &all {
                let now = match *t {
                    TempoTarget::Proc(p) => self.rnds.get(&p).map(|r| r.tempo),
                    _ => None,
                };
                if let Some(to) = self.leader_clock(*t)
                    && now.or(tempo_of(self, *t)) != Some(to)
                    && self.tempos.contains_key(&to)
                {
                    set(self, *t, to, &mut olds);
                    moves.retain(|m| m.0 != *t);
                    moves.push((*t, to));
                    moved = true;
                }
            }
            if !moved {
                break;
            }
        }
        for t in std::mem::take(&mut self.unsure) {
            let rnd = match t {
                TempoTarget::Proc(p) => self.rnds.get(&p).map(|r| r.tempo),
                _ => None,
            };
            if let Some(tempo) = rnd.or(tempo_of(self, t)) {
                moves.retain(|m| m.0 != t);
                moves.push((t, tempo));
            }
        }
        // where those that joined a group are now, with what goes along
        for v in std::mem::take(&mut self.joined) {
            if let Some(r) = self.voices.get(&v) {
                moves.retain(|m| m.0 != TempoTarget::Voice(v));
                moves.push((TempoTarget::Voice(v), r.tempo));
                let own = |p: &&super::ProcRepr| {
                    p.owner == ProcOwner::Voice(v) && p.link == TempoLink::Voice
                };
                let procs = self.procs.values().filter(own).map(|p| p.id);
                let rnds = self.rnds.values();
                let rnds = rnds.filter(|p| p.owner == ProcOwner::Voice(v) && !p.by);
                let all = procs.chain(rnds.map(|p| p.id));
                let there = all.filter(|p| !self.is_pending(AnyId::Proc(*p)));
                for p in there {
                    moves.retain(|m| m.0 != TempoTarget::Proc(p));
                    moves.push((TempoTarget::Proc(p), r.tempo));
                }
            }
        }
        let mut cmds: Vec<Command> = (moves.into_iter())
            .map(|(target, to)| {
                Command::TempoAssign(TempoAssignArgs {
                    target,
                    tempo: TempoUse::Shared(to),
                    adopts: follows_parent(self, target),
                    of_group: Some(on_group(self, target)),
                    placed: None,
                    waits: false,
                })
            })
            .collect();
        for id in olds {
            let own = (self.tempos.get(&id)).is_some_and(|t| t.owner != TempoOwner::Context);
            if own && tempo_users(self, id).is_empty() {
                self.tempos.remove(&id);
                self.ids.tempos.free(id);
                cmds.push(Command::TempoFree(TempoFreeArgs { id, waits: false }));
            }
        }
        cmds
    }

    fn set_owned_run(&mut self, owner: TempoOwner, run: ClockRun) {
        for t in self.tempos.values_mut().filter(|t| t.owner == owner) {
            t.run = run;
        }
    }

    /// `voice_running` in the engine: active, and every group around it too.
    fn voice_plays(&self, v: VoiceId) -> bool {
        self.voices
            .get(&v)
            .is_some_and(|r| r.active && r.group.is_none_or(|g| self.group_plays(g)))
    }

    fn group_plays(&self, g: GroupId) -> bool {
        self.groups.contains_key(&g) && self.outward(Some(g)).all(|r| r.active)
    }

    /// Whether `assign_tempo` starts the own clock it creates for `target`.
    pub(crate) fn assign_starts(&self, target: TempoTarget) -> bool {
        match target {
            TempoTarget::Voice(v) => self.voice_plays(v),
            TempoTarget::Group(g) => self.group_plays(g),
            TempoTarget::Proc(p) => match self.procs.get(&p).map(|r| r.owner) {
                Some(ProcOwner::Voice(v)) => self.voice_plays(v),
                Some(ProcOwner::Group(g)) => self.group_plays(g),
                Some(ProcOwner::Session) => true,
                None => false,
            },
        }
    }

    /// Whether the engine's `seq` starts the own clock it creates for a seq
    /// owned by `owner`: the owner's own `active` flag (the groups around it are
    /// not asked), or always for a session seq.
    pub(crate) fn seq_starts(&self, owner: ProcOwner) -> bool {
        match owner {
            ProcOwner::Voice(v) => self.voices.get(&v).is_some_and(|r| r.active),
            ProcOwner::Group(g) => self.groups.get(&g).is_some_and(|r| r.active),
            ProcOwner::Session => true,
        }
    }

    /// `start_voice` in the engine.
    fn run_start_voice(&mut self, v: VoiceId) {
        if let Some(r) = self.voices.get_mut(&v) {
            r.active = true;
        }
        self.set_owned_run(TempoOwner::Voice(v), ClockRun::Running);
    }

    /// `stop_voice` in the engine.
    fn run_stop_voice(&mut self, v: VoiceId) {
        if let Some(r) = self.voices.get_mut(&v) {
            r.active = false;
        }
        self.set_owned_run(TempoOwner::Voice(v), ClockRun::Stopped);
    }

    /// Follows the engine's `start`, `pause`, `resume` and `stop` handlers
    /// for one target, so the mirror knows which clocks run.
    pub(crate) fn run_transport(&mut self, word: ActionWord, target: Target) {
        match (word, target) {
            (ActionWord::Start, Target::Voice(v)) => self.run_start_voice(v),
            (ActionWord::Start, Target::Group(g)) => {
                if let Some(r) = self.groups.get_mut(&g) {
                    r.active = true;
                }
                self.set_owned_run(TempoOwner::Group(g), ClockRun::Running);
                for m in self.members_there(g) {
                    self.run_start_voice(m);
                }
                for inner in self.inner_groups(g) {
                    self.run_transport(word, Target::Group(inner));
                }
            }
            (ActionWord::Start | ActionWord::Resume, Target::Tempo(t)) => {
                self.set_run(t, ClockRun::Running)
            }
            (ActionWord::Pause, Target::Voice(v)) => {
                if let Some(r) = self.voices.get_mut(&v) {
                    r.active = false;
                }
            }
            (ActionWord::Pause, Target::Group(g)) => {
                if let Some(r) = self.groups.get_mut(&g) {
                    r.active = false;
                }
            }
            // pausing a stopped clock leaves it stopped (its position is 0)
            (ActionWord::Pause, Target::Tempo(t)) => {
                if let Some(r) = self.tempos.get_mut(&t)
                    && r.run == ClockRun::Running
                {
                    r.run = ClockRun::Paused;
                }
            }
            (ActionWord::Resume, Target::Voice(v)) => {
                if let Some(r) = self.voices.get_mut(&v) {
                    r.active = true;
                }
            }
            (ActionWord::Resume, Target::Group(g)) => {
                if let Some(r) = self.groups.get_mut(&g) {
                    r.active = true;
                }
            }
            (ActionWord::Stop, Target::Voice(v)) => self.run_stop_voice(v),
            (ActionWord::Stop, Target::Group(g)) => {
                if let Some(r) = self.groups.get_mut(&g) {
                    r.active = false;
                }
                for m in self.members_there(g) {
                    self.run_stop_voice(m);
                }
                for inner in self.inner_groups(g) {
                    self.run_transport(word, Target::Group(inner));
                }
                self.set_owned_run(TempoOwner::Group(g), ClockRun::Stopped);
            }
            (ActionWord::Stop, Target::Tempo(t)) => self.set_run(t, ClockRun::Stopped),
            _ => {}
        }
    }

    // the voices in `g`, without those a waiting line has yet to make
    fn members_there(&self, g: GroupId) -> Vec<VoiceId> {
        let members = self.groups.get(&g).map(|r| r.members.iter().copied());
        let there = |v: &VoiceId| self.staging || !self.is_pending(AnyId::Voice(*v));
        members.into_iter().flatten().filter(there).collect()
    }

    fn set_run(&mut self, t: TempoId, run: ClockRun) {
        if let Some(r) = self.tempos.get_mut(&t) {
            r.run = run;
        }
    }
}

/// A command that does nothing (the mirror changed, the engine need not).
fn empty_batch() -> Command {
    Command::Batch(BatchArgs { cmds: Vec::new() })
}

impl CmdProcessor {
    /// Fails if a line typed now would move something a waiting line hasn't
    /// made yet: the engine doesn't have it, and the waiting line would make
    /// it on the clock its owner left (REQ-157).
    pub(super) fn movers_exist(&self, movers: &[TempoTarget]) -> CmdResult<()> {
        let es = &self.engine_state;
        if es.staging {
            return Ok(());
        }
        let pending = movers.iter().find(|m| {
            es.is_pending(match **m {
                TempoTarget::Voice(v) => AnyId::Voice(v),
                TempoTarget::Group(g) => AnyId::Group(g),
                TempoTarget::Proc(p) => AnyId::Proc(p),
            })
        });
        match pending {
            Some(&m) => Err(super::errors::CmdErr::NotCreatedYet {
                name: user_name(es, m.into()),
            }),
            None => Ok(()),
        }
    }

    /// Puts `target` on the clock `choice` names, with `link`, and whatever
    /// moves with it (`movers`). An own clock for a target that already owns
    /// its clock retimes that one instead. An old own clock nobody uses any
    /// more is freed. Fails, changing nothing, if a waiting line still has to
    /// make one of the movers or the tempo pool is full. Returns one command
    /// (a Batch for several).
    pub(crate) fn move_to_clock(
        &mut self,
        target: TempoTarget,
        choice: TempoChoice,
        link: TempoLink,
    ) -> CmdResult<Command> {
        let es = &self.engine_state;
        let (Some(current), Some(old_link), Some(owner)) = (
            tempo_of(es, target),
            link_of(es, target),
            owner_of(es, target),
        ) else {
            return Ok(empty_batch());
        };

        // an own clock on a target that has one: change its rate, so the
        // phase carries on and the followers hear it
        if let TempoChoice::Own(n) = choice
            && old_link == TempoLink::Own
            && es.tempos.get(&current).is_some_and(|t| t.owner == owner)
        {
            if let Some(repr) = self.engine_state.tempos.get_mut(&current) {
                repr.unit = n.unit;
                repr.interval = n.interval;
            }
            return Ok(Command::TempoSet(TempoSetArgs {
                id: current,
                unit: n.unit,
                interval: n.interval,
                frames: 0,
                curve: Curve::Lin,
            }));
        }

        // the same clock reached another way: only the link changes
        if choice == TempoChoice::Shared(current) {
            set_tempo_link(&mut self.engine_state, target, None, Some(link));
            // the engine has to know whether it takes a group's clock now
            let of_group = |l: TempoLink| matches!(l, TempoLink::Group(_));
            if matches!(target, TempoTarget::Voice(_))
                && (old_link.follows_parent() != link.follows_parent()
                    || of_group(old_link) != of_group(link))
            {
                // (a batch, as below: `join_group` sorts out what a line that
                // waits may do)
                let assign = Command::TempoAssign(TempoAssignArgs {
                    target,
                    tempo: TempoUse::Shared(current),
                    adopts: link.follows_parent(),
                    of_group: Some(of_group(link)),
                    placed: None,
                    waits: false,
                });
                return Ok(Command::Batch(BatchArgs { cmds: vec![assign] }));
            }
            return Ok(empty_batch());
        }

        let movers = movers(es, target);
        self.movers_exist(&movers)?;
        // the last step that can fail; nothing has changed yet
        let tempo = self.alloc_tempo(choice)?;
        // the engine starts an own clock at once if its target is playing
        let run = match self.engine_state.assign_starts(target) {
            true => ClockRun::Running,
            false => ClockRun::Stopped,
        };
        self.insert_tempo(tempo, owner, run);
        let id = tempo.id();

        let es = &mut self.engine_state;
        let mut cmds: Vec<Command> = Vec::new();
        let mut olds: Vec<TempoId> = Vec::new();
        // (those that join a group before this line runs go along then, but for
        // what names its clock)
        if let TempoTarget::Group(g) = target
            && es.staging
        {
            let ours = |o: ProcOwner| match o {
                ProcOwner::Voice(v) => es.voices.get(&v).is_some_and(|r| r.group == Some(g)),
                o => o == ProcOwner::Group(g),
            };
            let along = |p: &super::ProcRepr| match p.owner {
                ProcOwner::Voice(v) => p.link.goes_along(v),
                o => p.link.by_owner(o),
            };
            let named = (es.procs.values())
                .filter(|p| p.tempo == current && ours(p.owner) && !along(p))
                .map(|p| p.id);
            let rnds = (es.rnds.values())
                .filter(|r| r.tempo == current && r.by && ours(r.owner))
                .map(|r| r.id);
            cmds.extend(named.chain(rnds).map(|id| {
                Command::ProcEdit(super::ProcEditArgs {
                    id,
                    op: super::ProcOp::KeepClock,
                })
            }));
        }
        for (i, &m) in movers.iter().enumerate() {
            if let Some(old) = tempo_of(es, m)
                && !olds.contains(&old)
            {
                olds.push(old);
            }
            set_tempo_link(es, m, Some(id), (i == 0).then_some(link));
            cmds.push(Command::TempoAssign(TempoAssignArgs {
                target: m,
                tempo: if i == 0 { tempo } else { TempoUse::Shared(id) },
                adopts: follows_parent(es, m),
                of_group: (i == 0).then(|| on_group(es, m)),
                placed: None,
                waits: es.staging,
            }));
        }

        // the random values on the clock of what moved go with it (the ones
        // a waiting line hasn't made yet stay, and keep the old clock in use)
        let moved_owners: Vec<ProcOwner> = movers
            .iter()
            .filter_map(|m| match *m {
                TempoTarget::Voice(v) => Some(ProcOwner::Voice(v)),
                TempoTarget::Group(g) => Some(ProcOwner::Group(g)),
                TempoTarget::Proc(_) => None,
            })
            .collect();
        let follow: Vec<ProcId> = es
            .rnds
            .values()
            .filter(|r| !r.by && r.tempo != id && moved_owners.contains(&r.owner))
            .filter(|r| es.staging || !es.is_pending(super::AnyId::Proc(r.id)))
            .map(|r| r.id)
            .collect();
        for rid in follow {
            if let Some(r) = es.rnds.get_mut(&rid) {
                if !olds.contains(&r.tempo) {
                    olds.push(r.tempo);
                }
                r.tempo = id;
            }
            cmds.push(Command::TempoAssign(TempoAssignArgs {
                target: TempoTarget::Proc(rid),
                tempo: TempoUse::Shared(id),
                adopts: false,
                of_group: None,
                placed: None,
                waits: false,
            }));
        }

        // a clock of its own that nobody reads now is let go; a named
        // clock never is
        for old in olds {
            let ownable = es
                .tempos
                .get(&old)
                .is_some_and(|t| t.owner != TempoOwner::Context);
            if ownable && tempo_users(es, old).is_empty() {
                // (it is there until the line runs: `PlaceOp::Free`)
                if !es.staging {
                    es.tempos.remove(&old);
                    es.ids.tempos.free(old);
                }
                cmds.push(Command::TempoFree(TempoFreeArgs {
                    id: old,
                    waits: es.staging,
                }));
            }
        }
        Ok(Command::Batch(BatchArgs { cmds }))
    }

    /// Removes the clock `id` (and its name) if nothing uses it; otherwise
    /// the users, for the error. Returns the `TempoFree`.
    pub(crate) fn remove_clock(&mut self, id: TempoId) -> Result<Command, Vec<TempoUser>> {
        let users = tempo_users(&self.engine_state, id);
        if !users.is_empty() {
            return Err(users);
        }
        let es = &mut self.engine_state;
        let remove = |es: &mut EngineState| {
            es.tempos.remove(&id);
            es.context_names.retain(|_, t| *t != id);
            es.ids.tempos.free(id);
            Ok(Command::TempoFree(TempoFreeArgs { id, waits: false }))
        };
        // a line that waits only marks the clock (PKb3)
        if es.staging {
            return es
                .staged_removal(
                    crate::audio_processing::commands::AnyId::Tempo(id),
                    false,
                    remove,
                )
                .map_err(|_| Vec::new());
        }
        remove(es).map_err(|_: super::errors::CmdErr| Vec::new())
    }

    /// Changes a named clock's rate in the mirror (to the target, if it
    /// glides) and returns the command. `frames` is 0 for at once.
    pub(crate) fn retime_clock(
        &mut self,
        id: TempoId,
        unit: TempoUnit,
        interval: f32,
        frames: u32,
        curve: Curve,
    ) -> Command {
        if let Some(repr) = self.engine_state.tempos.get_mut(&id) {
            repr.unit = unit;
            repr.interval = interval;
        }
        Command::TempoSet(TempoSetArgs {
            id,
            unit,
            interval,
            frames,
            curve,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_processing::commands::lang::Code;
    use crate::audio_processing::commands::testing::*;
    use crate::audio_processing::dsc_time::sample_rate;

    #[test]
    fn clock_makes_a_tempo() {
        let mut cp = processor(&[]);
        let t = tc_tempo(ok(&mut cp, "clock a 120b"));
        assert_eq!(
            t,
            TempoInit {
                id: TempoId(0),
                unit: TempoUnit::Bpm,
                interval: 120.0
            }
        );
        assert_eq!(
            cp.engine_state.tempos[&TempoId(0)].owner,
            TempoOwner::Context
        );
        let t = tc_tempo(ok(&mut cp, "clock b 500ms"));
        assert_eq!(t.unit, TempoUnit::Millis);
        assert_eq!(t.id, TempoId(1));
        let t = tc_tempo(ok(&mut cp, "clock c 100f"));
        assert_eq!(t.unit, TempoUnit::Samples);

        let code = |cp: &mut CmdProcessor, line: &str| lerr(cp, line)[0].code;
        assert_eq!(code(&mut cp, "clock d"), Code::MissingItem);
        assert_eq!(code(&mut cp, "clock d 0b"), Code::OutOfRange);
        assert!(cp.parse("clock d b").is_err());
        assert!(cp.parse("clock d x:1").is_err());
        assert_eq!(cp.engine_state.context_names.len(), 3);
        assert_eq!(cp.engine_state.ids.tempos.live(), 3);
    }

    #[test]
    fn clock_glides_over() {
        sample_rate::set(48000);
        let mut cp = processor(&[]);
        ok(&mut cp, "clock a 120b");
        ok(&mut cp, "start a");
        let a = ctx(&cp, "a");
        let frames = |c: Command| match c {
            Command::TempoSet(s) => (s.frames, s.interval),
            _ => panic!("not a TempoSet"),
        };
        // a bare number is periods of 4 ticks; a tick is 0.5 s at 120b
        assert_eq!(
            frames(ok(&mut cp, "clock a 140b over 8")),
            (8 * 4 * 24000, 140.0)
        );
        // the mirror holds the target
        assert_eq!(cp.engine_state.tempos[&a].interval, 140.0);
        // ticks are at the rate the clock has now (140b)
        let tick = (60.0_f64 / 140.0 * 48000.0).round() as u32;
        let (f, _) = frames(ok(&mut cp, "clock a 120b over 2b"));
        assert!(f.abs_diff(2 * tick) <= 1, "{f}");
        assert_eq!(frames(ok(&mut cp, "clock a 100b over 2s")).0, 96000);
        assert_eq!(frames(ok(&mut cp, "clock a 90b over 4800f")).0, 4800);
        assert_eq!(frames(ok(&mut cp, "clock a 80b")).0, 0);
        // variables work in the rate and the duration
        local(&mut cp, "let n = 2s");
        assert_eq!(frames(ok(&mut cp, "clock a 70b over $n")).0, 96000);
        assert!(cp.parse("clock a 90b over").is_err());
        assert!(cp.parse("clock a 90b over -1").is_err());
    }

    #[test]
    fn glide_on_new_clock_e409() {
        let mut cp = processor(&[]);
        // a new clock has nothing to glide from: refused, nothing created
        assert_eq!(lerr(&mut cp, "clock b 100b over 4")[0].code, Code::ClockOff);
        assert!(!cp.engine_state.context_names.contains_key("b"));
        assert_eq!(Code::ClockOff.as_str(), "E409");
        // without over, it's made as ever
        tc_tempo(ok(&mut cp, "clock b 100b"));
    }

    #[test]
    fn glide_on_stopped_clock_e409() {
        sample_rate::set(48000);
        let mut cp = processor(&[]);
        ok(&mut cp, "clock a 120b");
        // never started
        assert_eq!(lerr(&mut cp, "clock a 140b over 4")[0].code, Code::ClockOff);
        // and the mirror kept the rate
        assert_eq!(cp.engine_state.tempos[&ctx(&cp, "a")].interval, 120.0);
        // stopped again
        ok(&mut cp, "start a");
        ok(&mut cp, "stop a");
        assert_eq!(lerr(&mut cp, "clock a 140b over 4")[0].code, Code::ClockOff);
        // a plain retime is fine on a stopped clock
        ok(&mut cp, "clock a 140b");
    }

    #[test]
    fn glide_on_paused_clock_waits_for_resume() {
        sample_rate::set(48000);
        let mut cp = processor(&[]);
        ok(&mut cp, "clock a 120b");
        ok(&mut cp, "start a");
        ok(&mut cp, "pause a");
        // a paused clock accepts the glide
        match ok(&mut cp, "clock a 140b over 4") {
            Command::TempoSet(s) => assert!(s.frames > 0),
            _ => panic!("not a TempoSet"),
        }
        ok(&mut cp, "resume a");
        ok(&mut cp, "clock a 150b over 4");
    }

    #[test]
    fn glide_on_running_clock_works() {
        let mut cp = booted(&[]);
        // `main` starts with the session
        match ok(&mut cp, "clock main 140b over 8") {
            Command::TempoSet(s) => assert!(s.frames > 0),
            _ => panic!("not a TempoSet"),
        }
    }

    #[test]
    fn restated_clock_is_not_remade() {
        let mut cp = processor(&[]);
        ok(&mut cp, "clock a 120b");
        // the same rate changes nothing; another retimes the clock
        assert!(local(&mut cp, "clock a 120b").contains("W101"));
        let Command::TempoSet(set) = ok(&mut cp, "clock a 90b") else {
            panic!("not a TempoSet")
        };
        let a = ctx(&cp, "a");
        assert_eq!((set.id, set.unit, set.interval), (a, TempoUnit::Bpm, 90.0));
        assert_eq!(cp.engine_state.tempos[&a].interval, 90.0);
        assert_eq!(cp.engine_state.context_names.len(), 1);
        assert_eq!(cp.engine_state.ids.tempos.live(), 1);

        // the next clock gets the next ID
        let t = tc_tempo(ok(&mut cp, "clock b 60b"));
        assert_eq!(
            t,
            TempoInit {
                id: TempoId(1),
                unit: TempoUnit::Bpm,
                interval: 60.0
            }
        );
        assert_eq!(ctx(&cp, "b"), TempoId(1));
    }
}
