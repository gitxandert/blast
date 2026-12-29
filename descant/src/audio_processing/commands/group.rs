//! Groups of Voices.

use super::errors::{CmdErr, CmdResult};
use super::follow::{ClockOf, Follow, own_from};
use super::reprs::{
    EngineState, GroupId, ProcId, ProcOwner, TempoId, TempoLink, TempoOwner, VoiceId, alloc,
};
use super::tempo::{
    ClockRun, TempoChoice, TempoTarget, TempoUse, TempoUser, tempo_users, voice_followers,
};
use super::{AnyId, BatchArgs, CmdProcessor, Command, TempoFreeArgs};
use crate::audio_processing::engine::BufSource;
use crate::audio_processing::engine::glide::Curve;
use crate::audio_processing::processes::LfoTarget;
use std::collections::{BTreeMap, HashMap};

/// A Group in the mirror.
#[derive(Clone)]
pub struct GroupRepr {
    #[allow(dead_code)] // the map key; kept so a repr names itself
    pub(crate) id: GroupId,
    pub(crate) name: String,
    pub(crate) tempo: TempoId,
    #[allow(dead_code)] // for TMP's tempo listing (wave 3)
    pub(crate) link: TempoLink,
    /// Its own clock (`on`), and what it listens to (`follow=`).
    pub(crate) own: Option<ClockOf>,
    pub(crate) follow: Follow,
    /// Its period in ticks of its clock (`in N`, G5).
    pub(crate) period: u32,
    /// What its members are scaled by (`gain=`).
    pub(crate) gain: f32,
    /// The group it is in (GROUPSb).
    pub(crate) parent: Option<GroupId>,
    /// Its voices, in the order the block lists them.
    pub(crate) members: Vec<VoiceId>,
    pub(crate) member_names: HashMap<String, VoiceId>,
    /// Its seqs by name (`group.name`).
    pub(crate) procs: BTreeMap<String, ProcId>,
    /// The engine's `GroupState.active`; kept for CLKG's clock run states.
    pub(crate) active: bool,
    /// `mute`d: silent, but it goes on.
    pub(crate) muted: bool,
    /// Stopped or paused by name, and not started since: a send to it doesn't
    /// start it.
    pub(crate) off: bool,
    /// Effects on its mix, in chain order (FXb).
    pub(crate) fx: Vec<super::FxRepr>,
    /// Room the engine's chain has (see `VoiceRepr::fx_cap`).
    pub(crate) fx_cap: usize,
    /// Its `tuning=`: members without their own use it (TUNa).
    pub(crate) tuning: Option<super::TuningId>,
}

/// Arguments for `Command::Group`.
pub struct GroupArgs {
    pub group: GroupId,
    pub tempo: TempoUse,
    /// Allocated with capacity `Limits::group_members` on the REPL
    /// thread; the engine keeps this Vec as the group's member list.
    pub members: Vec<VoiceId>,
}

/// What a `Command::GroupEdit` does to a group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupOp {
    /// A top-level voice becomes a member.
    /// (`follows`: it follows its parent, so it goes on the group's clock.)
    Join { voice: VoiceId, follows: bool },
    /// A member returns to the top level, if it is still in this group: to
    /// follow its parent (`follows`) or on the clock it hears.
    Leave { voice: VoiceId, follows: bool },
    /// A voice on its way into another group leaves the one it is in, if any,
    /// whichever that is when the line runs (`GroupEditArgs::group` is where
    /// it goes; REQ-160).
    Move(VoiceId),
    /// Another group goes in it, from wherever that is (not if it would then
    /// be in itself).
    Nest(GroupId),
    /// A group in it goes to the next group out, or to the top level.
    Unnest(GroupId),
    /// It starts, if it isn't running (a send goes to it).
    Run,
    /// The group itself goes. What is still in it is removed with it
    /// (`members`), or leaves it as `Leave` does. In a line that waited
    /// (`waits`) its clocks go too, if nothing reads them by then.
    Remove {
        members: bool,
        follows: bool,
        waits: bool,
    },
}

/// Arguments for `Command::GroupEdit`.
pub struct GroupEditArgs {
    pub group: GroupId,
    pub op: GroupOp,
}

/// Arguments for `Command::GroupGain`: the members are scaled by `gain`,
/// at once or gliding over `frames` (REQ-074).
pub struct GroupGainArgs {
    pub group: GroupId,
    pub gain: f32,
    pub frames: u32,
    pub curve: Curve,
}

fn edit(group: GroupId, op: GroupOp) -> Command {
    Command::GroupEdit(GroupEditArgs { group, op })
}

fn no_cmds() -> Command {
    Command::Batch(BatchArgs { cmds: Vec::new() })
}

/// Removes `group` with its members from the mirror, and answers the commands
/// that do it in the engine.
pub(crate) fn remove_group_in(es: &mut EngineState, group: GroupId) -> Command {
    let members = es
        .groups
        .get(&group)
        .map(|g| g.members.clone())
        .unwrap_or_default();
    let mut cmds: Vec<Command> = Vec::new();
    // (in a line that waits each has a removal of its own)
    for inner in es.inner_groups(group) {
        let cmd = remove_group_in(es, inner);
        if !es.staging {
            cmds.push(cmd);
        }
    }
    for m in members {
        // one a waiting line will put in it isn't there; that line is dropped.
        // If it has just run, the group in the engine goes with it
        if !es.staging && es.is_pending(AnyId::Voice(m)) {
            leave_group_in(es, m, false);
            continue;
        }
        match es.unload_voice(m) {
            // a line that waits takes who is in the group when it runs, so it
            // names no member (`GroupOp::Remove`)
            Ok(Command::Batch(b)) if es.staging => {
                cmds.extend((b.cmds.into_iter()).filter(|c| !matches!(c, Command::Unload(_))))
            }
            Ok(Command::Unload(_)) if es.staging => {}
            Ok(cmd) => cmds.push(cmd),
            Err(_) => {}
        }
    }
    cmds.push(drop_group_in(es, group, true));
    Command::Batch(BatchArgs { cmds })
}

// Takes an empty group out of the mirror. Its clock is promoted to a
// clock named after the group if anything still reads it (what was on
// the group goes on the clock), or freed.
fn drop_group_in(es: &mut EngineState, group: GroupId, members: bool) -> Command {
    let waits = es.staging;
    let removed = es.groups.remove(&group);
    let follows = removed.as_ref().is_some_and(|g| g.link.follows_parent());
    let op = GroupOp::Remove {
        members,
        follows,
        waits,
    };
    let mut cmds = vec![edit(group, op)];
    let Some(repr) = removed else {
        return Command::Batch(BatchArgs { cmds });
    };
    // a comp that listened to it goes back to its own input (W110)
    es.key_gone
        .retain(|(o, _, _)| *o != super::FxOwner::Group(group));
    es.drop_key_refs(super::KeyTarget::Group(group), &repr.name);
    es.drop_group_name(&repr.name, group);
    es.limbo.retain(|l| l.id != AnyId::Group(group));
    es.ids.groups.free(group);
    for g in es.groups.values_mut().filter(|g| g.parent == Some(group)) {
        g.parent = repr.parent;
    }

    // its seqs go with it (the engine retires them in GroupOp::Remove)
    for p in repr.procs.values() {
        es.procs.remove(p);
        es.ids.procs.free(*p);
    }
    es.drop_rnds_of(ProcOwner::Group(group));

    // its packets go with its seqs, and a pipe that named the group (or
    // a member it removed) stops naming it
    es.drop_packets_of(ProcOwner::Group(group));
    cmds.extend(es.strip_receivers(ProcOwner::Group(group), &repr.name));
    // and a buffer that recorded the group records the mix instead
    cmds.extend(es.orphan_buffers(BufSource::Group(group), &repr.name));

    // the tempos the group owned: its clock, and any of its seqs'
    let mut stays = None;
    let owned: Vec<TempoId> = es
        .tempos
        .values()
        .filter(|t| t.owner == TempoOwner::Group(group))
        .map(|t| t.id)
        .collect();
    for t in owned {
        if t == repr.tempo && !tempo_users(es, t).is_empty() {
            if let Some(r) = es.tempos.get_mut(&t) {
                r.owner = TempoOwner::Context;
            }
            // (another group may have the name)
            let name = es.free_name(&repr.name, None);
            es.context_names.insert(name, t);
            // (for those that say `on` this group; the others go on to theirs)
            es.left_clocks.push(t);
            stays = Some(t);
        } else {
            es.tempos.remove(&t);
            es.ids.tempos.free(t);
            // (the engine sees to it when the group goes with a line that
            // waits: what reads the clock may have changed by then)
            if !es.staging {
                cmds.push(Command::TempoFree(TempoFreeArgs {
                    id: t,
                    waits: false,
                }));
            }
        }
    }

    es.forget_clock_of(ClockOf::Group(group), stays.or(Some(repr.tempo)));
    let linked = TempoLink::Group(group);
    for v in es.voices.values_mut().filter(|v| v.link == linked) {
        v.link = TempoLink::Context;
    }
    for p in es.procs.values_mut().filter(|p| p.link == linked) {
        p.link = TempoLink::Context;
    }
    for g in es.groups.values_mut().filter(|g| g.link == linked) {
        g.link = TempoLink::Context;
    }
    Command::Batch(BatchArgs { cmds })
}

/// Dissolves `group` in the mirror: every member leaves, then the group goes.
pub(crate) fn dissolve_group_in(es: &mut EngineState, group: GroupId) -> Command {
    let mut cmds = empty_group_in(es, group);
    cmds.push(drop_group_in(es, group, false));
    Command::Batch(BatchArgs { cmds })
}

// Takes all that is in `group` out of it. For a line that waits, what an earlier
// one removes is gone by then.
fn empty_group_in(es: &mut EngineState, group: GroupId) -> Vec<Command> {
    let gone = |es: &EngineState, id| es.staging && es.in_limbo(id);
    let members = es.groups.get(&group).map(|g| g.members.clone());
    let mut cmds: Vec<Command> = Vec::new();
    for m in members.unwrap_or_default() {
        if !gone(es, AnyId::Voice(m)) {
            cmds.push(leave_group_in(es, m, false));
        }
    }
    for inner in es.inner_groups(group) {
        if !gone(es, AnyId::Group(inner)) {
            cmds.push(unnest_in(es, inner));
        }
    }
    cmds
}

/// The link of a voice that had `link` once it is out of `group`, which has
/// `group_link`: see `CmdProcessor::leave_group`.
pub(crate) fn left_link(
    link: TempoLink,
    group: GroupId,
    group_link: TempoLink,
    moving: bool,
) -> TempoLink {
    if link != TempoLink::Group(group) {
        return link;
    }
    if moving {
        return TempoLink::Parent;
    }
    match group_link {
        TempoLink::Parent => TempoLink::Parent,
        TempoLink::Context => TempoLink::Context,
        follow @ (TempoLink::Follow(_) | TempoLink::Group(_)) => follow,
        // its own clock, which stays the group's
        TempoLink::Own | TempoLink::Voice => TempoLink::Group(group),
    }
}

/// Takes `inner` out of the group it is in, into the next one out.
pub(crate) fn unnest_in(es: &mut EngineState, inner: GroupId) -> Command {
    let around = es.groups.get(&inner).and_then(|g| g.parent);
    let Some((outer, from)) = around.and_then(|o| Some((o, es.groups.get(&o)?))) else {
        return no_cmds();
    };
    let (link, active, to) = (from.link, from.active, from.parent);
    if let Some(g) = es.groups.get_mut(&inner) {
        g.link = left_link(g.link, outer, link, false);
        // as for a voice: in a paused group it was silent
        g.active &= active;
        g.parent = to;
    }
    edit(outer, GroupOp::Unnest(inner))
}

// (a voice that isn't on its way elsewhere goes to the next group out)
fn leave_group_in(es: &mut EngineState, voice: VoiceId, moving: bool) -> Command {
    let Some(group) = es.voices.get(&voice).and_then(|v| v.group) else {
        return no_cmds();
    };
    let group_link = es.groups.get(&group).map_or(TempoLink::Own, |g| g.link);
    let Some(v) = es.voices.get_mut(&voice) else {
        return no_cmds();
    };

    v.link = left_link(v.link, group, group_link, moving);
    let (name, link) = (v.name.clone(), v.link);
    v.group = None;
    // what you hear stays: a member of a paused group was silent, and is
    // silent on its own too (the engine's `Leave`)
    v.active &= es.groups.get(&group).is_some_and(|g| g.active);

    if let Some(g) = es.groups.get_mut(&group) {
        g.members.retain(|m| *m != voice);
        g.member_names.remove(&name);
    }
    let next = es.groups.get(&group).and_then(|g| g.parent);
    match next.filter(|g| !moving && es.has_room(*g)) {
        Some(g) => es.put_member(voice, name, g),
        None => {
            es.voice_names.insert(name, voice);
        }
    }

    let follows = link.follows_parent();
    edit(
        group,
        match moving {
            true => GroupOp::Move(voice),
            false => GroupOp::Leave { voice, follows },
        },
    )
}

impl EngineState {
    /// `g`, the group it is in, the one that is in, and so on.
    pub(crate) fn outward(&self, g: Option<GroupId>) -> impl Iterator<Item = &GroupRepr> {
        let at = |g: Option<GroupId>| self.groups.get(&g?);
        std::iter::successors(at(g), move |r| at(r.parent)).take(self.groups.len())
    }

    /// Whether `inner` is `outer`, or in it at any depth.
    pub(crate) fn is_within(&self, inner: GroupId, outer: GroupId) -> bool {
        self.outward(Some(inner)).any(|r| r.id == outer)
    }

    /// The groups that are in `g` itself.
    pub(crate) fn inner_groups(&self, g: GroupId) -> Vec<GroupId> {
        let inside = self.groups.values().filter(|r| r.parent == Some(g));
        inside.map(|r| r.id).collect()
    }

    /// `g` and every group in it, at any depth, each before those in it.
    pub(crate) fn groups_in(&self, g: GroupId) -> Vec<GroupId> {
        let mut out = vec![g];
        for inner in self.inner_groups(g) {
            out.extend(self.groups_in(inner));
        }
        out
    }

    /// Every voice in `g`, at any depth.
    pub(crate) fn voices_in(&self, g: GroupId) -> Vec<VoiceId> {
        let groups = self.groups_in(g).into_iter();
        let members = groups.filter_map(|g| Some(self.groups.get(&g)?.members.clone()));
        members.flatten().collect()
    }

    /// Whether a voice or a group called `name` is in `g` itself.
    pub(crate) fn has_member(&self, g: GroupId, name: &str) -> bool {
        (self.groups.get(&g)).is_some_and(|r| r.member_names.contains_key(name))
            || (self.groups.values()).any(|r| r.parent == Some(g) && r.name == name)
    }

    /// Whether a voice called `name` is in `g` itself.
    pub(crate) fn has_voice(&self, g: GroupId, name: &str) -> bool {
        let voices = (self.groups.get(&g)).map(|r| r.member_names.keys());
        voices.is_some_and(|mut v| v.any(|n| n == name))
    }

    fn has_room(&self, g: GroupId) -> bool {
        let limit = self.limits.group_members as usize;
        self.groups.get(&g).is_some_and(|r| r.members.len() < limit)
    }

    fn put_member(&mut self, voice: VoiceId, name: String, group: GroupId) {
        if let Some(g) = self.groups.get_mut(&group) {
            g.members.push(voice);
            g.member_names.entry(name).or_insert(voice);
        }
        if let Some(v) = self.voices.get_mut(&voice) {
            v.group = Some(group);
        }
    }
}

impl CmdProcessor {
    /// Puts `inner` in `outer`, and in no other group. If it follows its
    /// parent it goes on that group's clock, with what follows it.
    pub(crate) fn nest_group(&mut self, inner: GroupId, outer: GroupId) -> CmdResult<Command> {
        let es = &self.engine_state;
        let (Some(i), Some(o)) = (es.groups.get(&inner), es.groups.get(&outer)) else {
            return Ok(no_cmds());
        };
        let (follows, tempo) = (i.link.follows_parent(), o.tempo);
        let mut cmds = Vec::new();
        if follows {
            cmds.push(self.move_to_clock(
                TempoTarget::Group(inner),
                TempoChoice::Shared(tempo),
                TempoLink::Group(outer),
            )?);
        }
        if let Some(g) = self.engine_state.groups.get_mut(&inner) {
            g.parent = Some(outer);
        }
        self.silent_nested(inner, Some(outer));
        cmds.push(edit(outer, GroupOp::Nest(inner)));
        Ok(Command::Batch(BatchArgs { cmds }))
    }

    /// Takes `inner` out of the group it is in, into the next one out, on the
    /// clock it hears now.
    pub(crate) fn unnest_group(&mut self, inner: GroupId) -> Command {
        let cmd = unnest_in(&mut self.engine_state, inner);
        let to = self.engine_state.groups.get(&inner).and_then(|g| g.parent);
        self.silent_nested(inner, to);
        cmd
    }

    /// Sets a group's gain in the mirror (the glide's target, for
    /// `frames > 0`) and returns the command. A random gain ends (RNDc).
    pub(crate) fn set_group_gain(
        &mut self,
        group: GroupId,
        gain: f32,
        frames: u32,
        curve: Curve,
    ) -> Command {
        let removed = self.engine_state.remove_rnd_on(
            ProcOwner::Group(group),
            LfoTarget::Voice(crate::audio_processing::engine::VoiceParam::Gain),
        );
        let set = self.set_group_gain_raw(group, gain, frames, curve);
        match removed {
            Some(r) => super::procs::rnd::batch(vec![r, set]),
            None => set,
        }
    }

    /// `set_group_gain` that leaves a random value alone: its first value.
    pub(crate) fn set_group_gain_raw(
        &mut self,
        group: GroupId,
        gain: f32,
        frames: u32,
        curve: Curve,
    ) -> Command {
        if let Some(repr) = self.engine_state.groups.get_mut(&group) {
            repr.gain = gain;
        }
        Command::GroupGain(GroupGainArgs {
            group,
            gain,
            frames,
            curve,
        })
    }

    /// Makes top-level `voice` a member of `group`, last in its order. A
    /// voice that follows its parent moves to the group's clock (TMP's move,
    /// with its seqs); any other clock is kept. Nothing changes if the group
    /// is full.
    pub(crate) fn join_group(&mut self, voice: VoiceId, group: GroupId) -> CmdResult<Command> {
        let limit = self.engine_state.limits.group_members;
        let (Some(g), Some(v)) = (
            self.engine_state.groups.get(&group),
            self.engine_state.voices.get(&voice),
        ) else {
            return Ok(no_cmds());
        };
        if v.group.is_some() {
            return Err(CmdErr::Formatting {
                err: format!("Voice '{}' is already in a group", v.name),
            });
        }
        if g.members.len() >= limit as usize {
            return Err(CmdErr::LimitReached {
                kind: "group members",
                limit,
            });
        }
        let (group_tempo, follows_parent, name) =
            (g.tempo, v.link.follows_parent(), v.name.clone());

        let mut cmds: Vec<Command> = Vec::new();
        if follows_parent {
            let waits = self.engine_state.staging || self.engine_state.move_waits(voice);
            let moved = self.move_to_clock(
                TempoTarget::Voice(voice),
                TempoChoice::Shared(group_tempo),
                TempoLink::Group(group),
            )?;
            // by the time a line that waits runs, the voice may have a clock
            // of its own: the engine moves it then (`GroupOp::Join`), and what
            // it owns, but not the voices that follow it
            match moved {
                Command::Batch(b) if waits => {
                    let es = &self.engine_state;
                    let own = |c: &Command| match c {
                        Command::TempoAssign(a) => match a.target {
                            TempoTarget::Voice(v) => v == voice,
                            TempoTarget::Proc(p) => {
                                let owner = (es.procs.get(&p).map(|r| r.owner))
                                    .or_else(|| es.rnds.get(&p).map(|r| r.owner));
                                owner == Some(ProcOwner::Voice(voice))
                            }
                            TempoTarget::Group(_) => false,
                        },
                        _ => false,
                    };
                    cmds.extend(b.cmds.into_iter().filter(|c| !own(c)));
                    // but not a seq on a clock it names (`seq s on main`)
                    let named = (es.procs.values())
                        .filter(|p| p.owner == ProcOwner::Voice(voice) && !p.link.goes_along(voice))
                        .map(|p| p.id)
                        .chain(
                            (es.rnds.values())
                                .filter(|r| r.owner == ProcOwner::Voice(voice) && r.by)
                                .map(|r| r.id),
                        );
                    cmds.extend(named.map(|id| {
                        Command::ProcEdit(super::ProcEditArgs {
                            id,
                            op: super::ProcOp::KeepClock,
                        })
                    }));
                }
                cmd => cmds.push(cmd),
            }
        }

        let es = &mut self.engine_state;
        es.voice_names.remove(&name);
        if let Some(g) = es.groups.get_mut(&group) {
            g.members.push(voice);
            g.member_names.insert(name, voice);
        }
        if let Some(v) = es.voices.get_mut(&voice) {
            v.group = Some(group);
        }
        self.silent_member(voice, Some(group));
        cmds.push(edit(
            group,
            GroupOp::Join {
                voice,
                follows: follows_parent,
            },
        ));
        Ok(Command::Batch(BatchArgs { cmds }))
    }

    /// Takes `voice` out of its group, into the group that one is in or back to
    /// the top level, on the clock it hears now. A member that followed the group follows what the group
    /// follows: `main` again if the group did, else the clock the group is
    /// on. If the group has a clock of its own, the voice stays on it
    /// (linked to the group; `drop_group` promotes it when the group goes).
    /// With `moving` (on its way into another group), a member that followed
    /// its group follows its parent again whatever the group was on, so the
    /// next join or `group` takes it to the new group's clock.
    pub(crate) fn leave_group(&mut self, voice: VoiceId, moving: bool) -> Command {
        let cmd = leave_group_in(&mut self.engine_state, voice, moving);
        let to = self.engine_state.voices.get(&voice).and_then(|v| v.group);
        self.silent_member(voice, to);
        cmd
    }

    /// The command that takes `voice` out of whatever group it is in when the
    /// line runs, on its way into another, though the mirror has it in none:
    /// a line typed before may run after this one (REQ-160).
    pub(crate) fn move_out(&self, voice: VoiceId) -> Option<Command> {
        let es = &self.engine_state;
        (es.staging || es.move_waits(voice)).then(|| edit(GroupId(0), GroupOp::Move(voice)))
    }

    /// Dissolves `group`: every member leaves (`leave_group`), then the
    /// group goes.
    pub(crate) fn dissolve_group(&mut self, group: GroupId) -> Command {
        self.silent_members_leave(group);
        let es = &mut self.engine_state;
        // a line that waits only marks the group (PKb3); for those after it
        // nothing is in it any more
        if es.staging {
            let gone = es
                .staged_removal(AnyId::Group(group), true, |es| {
                    empty_group_in(es, group);
                    Ok(drop_group_in(es, group, false))
                })
                .unwrap_or_else(|_| no_cmds());
            let mut cmds = empty_group_in(es, group);
            // (they are off its clock before it goes, which may end the clock)
            cmds.extend(self.settle_follow());
            cmds.push(gone);
            Command::Batch(BatchArgs { cmds })
        } else {
            dissolve_group_in(es, group)
        }
    }

    /// Removes `group` with its members and their seqs. A member that
    /// something outside the group follows (`on member`) stops it: the
    /// followers are returned for the error.
    pub(crate) fn remove_group(&mut self, group: GroupId) -> Result<Command, Vec<TempoUser>> {
        let members = self.engine_state.voices_in(group);
        let es = &self.engine_state;
        let inside = |u: &TempoUser| match *u {
            TempoUser::Voice(v) => members.contains(&v),
            TempoUser::Proc(p) => es
                .procs
                .get(&p)
                .is_some_and(|r| matches!(r.owner, ProcOwner::Voice(v) if members.contains(&v))),
            TempoUser::Group(g) => es.is_within(g, group),
            TempoUser::Vis(_) => false,
        };
        let followers: Vec<TempoUser> = members
            .iter()
            .flat_map(|&m| voice_followers(es, m))
            .filter(|u| !inside(u))
            .collect();
        if !followers.is_empty() {
            return Err(followers);
        }
        self.silent_members_leave(group);
        Ok(self.remove_group_unchecked(group))
    }

    /// `remove_group` for a caller that removes whatever follows the members
    /// too (`remove all`).
    pub(crate) fn remove_group_unchecked(&mut self, group: GroupId) -> Command {
        // (each group in it is marked too)
        if self.engine_state.staging {
            let mut cmds: Vec<Command> = Vec::new();
            for inner in self.engine_state.inner_groups(group) {
                if !self.engine_state.in_limbo(AnyId::Group(inner)) {
                    cmds.push(self.remove_group_unchecked(inner));
                }
            }
            if !cmds.is_empty() {
                cmds.push(self.remove_group_marked(group));
                return Command::Batch(BatchArgs { cmds });
            }
        }
        self.remove_group_marked(group)
    }

    fn remove_group_marked(&mut self, group: GroupId) -> Command {
        let es = &mut self.engine_state;
        // a line that waits only marks the group: it and its members stay
        // until the line runs (PKb3)
        if es.staging {
            es.staged_removal(AnyId::Group(group), false, |es| {
                Ok(remove_group_in(es, group))
            })
            .unwrap_or_else(|_| no_cmds())
        } else {
            remove_group_in(es, group)
        }
    }

    /// Creates a group called `name` holding `members` (the language's
    /// `group`). Members that follow their parent (`TempoLink::follows_parent`)
    /// adopt the group's tempo, with the processes that follow them; a tempo
    /// the voice owned is freed. Nothing changes if it fails.
    pub(crate) fn make_group(
        &mut self,
        name: &str,
        choice: TempoChoice,
        link: TempoLink,
        members: &[VoiceId],
        period: u32,
    ) -> CmdResult<Command> {
        let limit = self.engine_state.limits.group_members;
        if members.len() > limit as usize {
            return Err(CmdErr::LimitReached {
                kind: "group members",
                limit,
            });
        }
        for m in members {
            match self.engine_state.voices.get(m) {
                Some(v) if v.group.is_none() => {}
                Some(v) => {
                    return Err(CmdErr::Formatting {
                        err: format!("Voice '{}' is already in a group", v.name),
                    });
                }
                None => {
                    return Err(CmdErr::Formatting {
                        err: format!("No voice with ID {}", m.0),
                    });
                }
            }
        }

        // the processes that go to the group's clock with their voices
        let es = &self.engine_state;
        let moving: Vec<TempoTarget> = members
            .iter()
            .filter_map(|m| es.voices.get(m))
            .filter(|v| v.link.follows_parent() && choice != TempoChoice::Shared(v.tempo))
            .flat_map(|v| {
                v.procs
                    .values()
                    .filter(|p| es.procs.get(p).is_some_and(|r| r.tempo == v.tempo))
            })
            .map(|p| TempoTarget::Proc(*p))
            .collect();
        self.movers_exist(&moving)?;

        // everything is valid; allocate, undoing on failure
        let group = alloc(&mut self.engine_state.ids.groups, "groups")?;
        let tempo = match self.alloc_tempo(choice) {
            Ok(tempo) => tempo,
            Err(e) => {
                self.engine_state.ids.groups.free(group);
                return Err(e);
            }
        };
        self.insert_tempo(tempo, TempoOwner::Group(group), ClockRun::Stopped);
        let group_tempo = tempo.id();

        // the engine keeps this Vec, so it never grows on the audio thread
        let mut members_vec = Vec::with_capacity(limit as usize);
        members_vec.extend_from_slice(members);
        let members = members_vec;

        let es = &mut self.engine_state;
        let mut member_names = HashMap::with_capacity(members.len());
        for &m in &members {
            let Some(voice) = es.voices.get_mut(&m) else {
                continue; // checked above
            };
            es.voice_names.remove(&voice.name);
            member_names.insert(voice.name.clone(), m);
            voice.group = Some(group);

            // a voice that follows its parent adopts the group's tempo, and
            // so do its processes that read the voice's old one (a seq
            // without `on`, or with `on main` while the voice follows main)
            if voice.link.follows_parent() {
                let old = voice.tempo;
                // a voice that shared its parent's clock doesn't own it
                if es
                    .tempos
                    .get(&old)
                    .is_some_and(|t| t.owner == TempoOwner::Voice(m))
                {
                    es.tempos.remove(&old);
                    es.ids.tempos.free(old);
                }
                voice.tempo = group_tempo;
                voice.link = TempoLink::Group(group);
                for proc in voice.procs.values() {
                    if let Some(p) = es.procs.get_mut(proc)
                        && p.tempo == old
                    {
                        p.tempo = group_tempo;
                    }
                }
            }
        }

        es.groups.insert(
            group,
            super::GroupRepr {
                id: group,
                name: name.to_string(),
                tempo: group_tempo,
                link,
                own: own_from(group_tempo, link),
                follow: Follow::Own,
                period,
                gain: 1.0,
                parent: None,
                members: members.clone(),
                member_names,
                procs: BTreeMap::new(),
                muted: false,
                off: false,
                active: false,
                fx: Vec::new(),
                fx_cap: 0,
                tuning: None,
            },
        );
        es.group_names.entry(name.to_string()).or_insert(group);

        Ok(Command::Group(GroupArgs {
            group,
            tempo,
            members,
        }))
    }
}

#[cfg(test)]
mod tests {
    use crate::audio_processing::commands::lang::Code;
    use crate::audio_processing::commands::testing::*;
    use crate::audio_processing::commands::*;
    use crate::audio_processing::dsc_time::dsc_time::TempoUnit;

    const PERMS: [&str; 6] = [
        "a; b; c", "a; c; b", "b; a; c", "b; c; a", "c; a; b", "c; b; a",
    ];

    fn members(cp: &CmdProcessor, g: &str) -> Vec<VoiceId> {
        cp.engine_state.groups[&gid(cp, g)].members.clone()
    }

    fn link(cp: &CmdProcessor, v: &str) -> TempoLink {
        cp.engine_state.voices[&vid(cp, v)].link
    }

    fn tempo_of(cp: &CmdProcessor, v: &str) -> TempoId {
        cp.engine_state.voices[&vid(cp, v)].tempo
    }

    fn proc_tempo(cp: &CmdProcessor, v: &str, p: &str) -> TempoId {
        let es = &cp.engine_state;
        es.procs[&es.voices[&vid(cp, v)].procs[p]].tempo
    }

    #[test]
    fn group_voice_order_matches_block() {
        let mut cp = loaded(&["a", "b", "c"]);
        let args = group_args(ok(&mut cp, "group g on 240b { c; a }"));

        // in-group order is c, a, and nobody's ID moved
        assert_eq!(args.members, vec![VoiceId(2), VoiceId(0)]);
        assert_eq!(members(&cp, "g"), args.members);
        assert_eq!(vid(&cp, "g.c"), VoiceId(2));
        assert_eq!(vid(&cp, "g.a"), VoiceId(0));
        assert_eq!(vid(&cp, "b"), VoiceId(1));
        assert!(!cp.engine_state.voice_names.contains_key("a"));
        assert_eq!(gid(&cp, "g"), GroupId(0));
        assert_eq!(args.group, GroupId(0));
        assert!(args.members.capacity() >= cp.engine_state.limits.group_members as usize);
    }

    #[test]
    fn group_own_tempo_is_owned() {
        let mut cp = loaded(&["a"]);
        let args = group_args(ok(&mut cp, "group g on 240b { a }"));
        let TempoUse::Own(t) = args.tempo else {
            panic!("not an own tempo")
        };
        assert_eq!(t.unit, TempoUnit::Bpm);
        assert_eq!(t.interval, 240.0);
        assert_eq!(
            cp.engine_state.tempos[&t.id].owner,
            TempoOwner::Group(args.group)
        );

        let mut cp = loaded(&["a"]);
        let args = group_args(ok(&mut cp, "group g on 250ms { a }"));
        let TempoUse::Own(t) = args.tempo else {
            panic!("not an own tempo")
        };
        assert_eq!(t.unit, TempoUnit::Millis);
        assert_eq!(t.interval, 250.0);
    }

    #[test]
    fn group_shares_named_context() {
        let mut cp = booted(&["a"]);
        ok(&mut cp, "clock other 60b");
        ok(&mut cp, "clock clk 120b");
        ok(&mut cp, "voice a from \"a\"");
        let args = group_args(ok(&mut cp, "group g on clk { a }"));
        assert_eq!(args.tempo, TempoUse::Shared(ctx(&cp, "clk")));
        // main is clock 0
        assert_eq!(ctx(&cp, "clk"), TempoId(2));
        // the voice that followed main follows the group, i.e. the context
        assert_eq!(link(&cp, "g.a"), TempoLink::Group(args.group));
        assert_eq!(tempo_of(&cp, "g.a"), TempoId(2));
    }

    #[test]
    fn group_without_on_follows_main() {
        let mut cp = booted(&["a"]);
        ok(&mut cp, "voice a from \"a\"");
        let args = group_args(ok(&mut cp, "group g { a }"));
        assert_eq!(args.tempo, TempoUse::Shared(TempoId(0)));
        assert_eq!(cp.engine_state.groups[&args.group].link, TempoLink::Parent);
        assert_eq!(cp.engine_state.groups[&args.group].period, 4);
        assert_eq!(tempo_of(&cp, "g.a"), TempoId(0));
    }

    #[test]
    fn group_tempo_errors() {
        let mut cp = loaded(&["a"]);
        ok(&mut cp, "clock clk 120b");
        let code = |cp: &mut CmdProcessor, line: &str| lerr(cp, line)[0].code;
        assert_eq!(code(&mut cp, "group g on nope { a }"), Code::UnknownName);
        assert_eq!(code(&mut cp, "group g on x1 { a }"), Code::UnknownName);
        assert_eq!(code(&mut cp, "group g on 0b { a }"), Code::OutOfRange);
        // a group can't be put on a seq's clock
        ok(&mut cp, "a { seq s 1 }");
        assert_eq!(code(&mut cp, "group g on a.s { a }"), Code::WrongType);
        assert!(cp.engine_state.groups.is_empty());
    }

    #[test]
    fn group_follows_its_voices() {
        for perm in PERMS {
            let mut cp = booted(&["a", "b", "c"]);
            ok(&mut cp, "voice a from \"a\"");
            ok(&mut cp, "voice b from \"b\" on 90b");
            ok(&mut cp, "voice c from \"c\"");
            ok(&mut cp, "a { seq s 1 }");
            ok(&mut cp, "c { seq s 1 }");
            // a and c follow main
            let main = TempoId(0);
            assert_eq!(tempo_of(&cp, "a"), main);
            assert_eq!(tempo_of(&cp, "c"), main);
            let args = group_args(ok(&mut cp, &format!("group g on 240b {{ {perm} }}")));
            let g = args.group;
            let gt = args.tempo.id();

            let order: Vec<VoiceId> = perm
                .split("; ")
                .map(|n| vid(&cp, &format!("g.{n}")))
                .collect();
            assert_eq!(args.members, order, "{perm}");

            // a and c adopted the group's tempo, with their seqs; b kept its own
            assert_eq!(link(&cp, "g.a"), TempoLink::Group(g), "{perm}");
            assert_eq!(link(&cp, "g.c"), TempoLink::Group(g), "{perm}");
            assert_eq!(link(&cp, "g.b"), TempoLink::Own, "{perm}");
            assert_eq!(tempo_of(&cp, "g.a"), gt);
            assert_eq!(tempo_of(&cp, "g.c"), gt);
            assert_ne!(tempo_of(&cp, "g.b"), gt);
            assert_eq!(proc_tempo(&cp, "g.a", "s"), gt, "{perm}");
            assert_eq!(proc_tempo(&cp, "g.c", "s"), gt, "{perm}");
            // main is shared, not owned by a voice, so it stays
            assert!(cp.engine_state.tempos.contains_key(&main));
        }
    }

    #[test]
    fn group_keeps_owned_process_tempos() {
        let mut cp = booted(&["a"]);
        ok(&mut cp, "voice a from \"a\"");
        ok(&mut cp, "a { seq s 1 on 140b }");
        let own = proc_tempo(&cp, "a", "s");
        let args = group_args(ok(&mut cp, "group g on 240b { a }"));
        assert_eq!(link(&cp, "g.a"), TempoLink::Group(args.group));
        assert_eq!(proc_tempo(&cp, "g.a", "s"), own);
        assert_ne!(own, args.tempo.id());
        assert_eq!(
            cp.engine_state.tempos[&own].owner,
            TempoOwner::Voice(vid(&cp, "g.a"))
        );
    }

    #[test]
    fn group_moves_voice_following_processes() {
        let mut cp = booted(&["a"]);
        ok(&mut cp, "voice a from \"a\"");
        ok(&mut cp, "a { seq s 1 }");
        let args = group_args(ok(&mut cp, "group g on 240b { a }"));
        assert_eq!(proc_tempo(&cp, "g.a", "s"), args.tempo.id());
        let es = &cp.engine_state;
        let p = &es.procs[&es.voices[&vid(&cp, "g.a")].procs["s"]];
        assert_eq!(p.link, TempoLink::Voice);
    }

    #[test]
    fn failed_group_leaves_mirror_unchanged() {
        let names = ["a", "b", "c"];
        for cmd in [
            "group g on 240b { a; nope }",
            "group g on 240b { nope; b }",
            "group g on x1 { a }",
            "group g on nope { a }",
            "group g on 240b { c; nope }",
            // a name in use
            "group a on 240b { b }",
            "group g on 240b { voice b from \"nope\" }",
        ] {
            let mut cp = loaded(&names);
            err(&mut cp, cmd);
            assert_untouched(&cp, &names);
        }
    }

    #[test]
    fn group_unknown_voice_is_unknown_name() {
        let mut cp = loaded(&["a"]);
        let errs = lerr(&mut cp, "group g on 240b { a; nope }");
        assert_eq!(errs[0].code, Code::UnknownName);
        assert!(errs[0].message.contains("nope"), "{}", errs[0]);
    }

    #[test]
    fn group_block_over_several_lines() {
        let mut cp = loaded(&["a", "b", "c", "d"]);
        let args = group_args(ok(&mut cp, "group g on 240b {\n  c\n  a\n}"));
        assert_eq!(args.members, vec![VoiceId(2), VoiceId(0)]);
        assert_eq!(vid(&cp, "g.c"), VoiceId(2));
        assert_eq!(vid(&cp, "g.a"), VoiceId(0));
        assert_eq!(vid(&cp, "b"), VoiceId(1));
        assert_eq!(vid(&cp, "d"), VoiceId(3));
    }

    #[test]
    fn restated_group_is_not_remade() {
        let mut cp = loaded(&["a", "b", "c"]);
        ok(&mut cp, "group g on 240b { a }");
        assert_eq!(cp.engine_state.groups.len(), 1);
        assert_eq!(members(&cp, "g"), vec![VoiceId(0)]);
        assert!(local(&mut cp, "group g on 240b { a }").contains("W101"));

        ok(&mut cp, "group h on 240b { b }");
        assert_eq!(gid(&cp, "h"), GroupId(1));
    }

    #[test]
    fn grouped_voice_stays_in_voice_map() {
        let mut cp = loaded(&["a", "b"]);
        let args = group_args(ok(&mut cp, "group g on 240b { a; b }"));
        for v in &args.members {
            assert_eq!(cp.engine_state.voices[v].group, Some(args.group));
        }
        assert!(cp.engine_state.voice_names.is_empty());
    }

    // the state text recreates the session from nothing
    fn round_trips(cp: &CmdProcessor, names: &[&str]) -> String {
        let text = cp.state(None).unwrap();
        let mut fresh = booted(names);
        ok(&mut fresh, &text);
        assert_eq!(fresh.state(None).unwrap(), text);
        text
    }

    #[test]
    fn group_gain_state_round_trip() {
        let mut cp = booted(&["a", "b"]);
        ok(&mut cp, "voice a from \"a\"");
        ok(&mut cp, "voice b from \"b\"");
        ok(&mut cp, "group g on 240b { a }");
        ok(&mut cp, "g gain=0.5 over 2");
        assert_eq!(cp.engine_state.groups[&gid(&cp, "g")].gain, 0.5);
        let text = round_trips(&cp, &["a", "b"]);
        assert!(text.contains("group g on 240b gain=0.5 {"), "{text}");
        // the same gain again changes nothing
        assert!(local(&mut cp, "g gain=0.5").contains("W101"));
        // decibels convert
        ok(&mut cp, "g gain=-6db");
        assert!((cp.engine_state.groups[&gid(&cp, "g")].gain - 0.501).abs() < 0.01);
        ok(&mut cp, "g gain=1");
        assert!(!cp.state(None).unwrap().contains("gain="));

        // a new group can state it, and a bad value is refused
        ok(&mut cp, "group h gain=2 { b }");
        round_trips(&cp, &["a", "b"]);
        assert_eq!(lerr(&mut cp, "g gain=9")[0].code, Code::OutOfRange);
        assert!(cp.parse("g gain=1 over -1").is_err());
    }

    #[test]
    fn group_period_state_round_trip() {
        let mut cp = booted(&["a"]);
        ok(&mut cp, "voice a from \"a\"");
        ok(&mut cp, "group g on 240b { a }");
        assert!(!cp.state(None).unwrap().contains(" in "));
        // the members don't read it: only the group changes
        let before = cp.engine_state.voices[&vid(&cp, "g.a")].period;
        // mirror only: nothing goes to the engine
        assert_eq!(local(&mut cp, "g in 8"), "");
        assert_eq!(cp.engine_state.groups[&gid(&cp, "g")].period, 8);
        assert_eq!(cp.engine_state.voices[&vid(&cp, "g.a")].period, before);
        let text = round_trips(&cp, &["a"]);
        assert!(text.contains("group g on 240b in 8 {"), "{text}");
        assert!(local(&mut cp, "g in 8").contains("W101"));
    }

    #[test]
    fn edits_round_trip_through_state() {
        let names = ["a", "b", "c"];
        let mut cp = booted(&names);
        for l in [
            "voice a from \"a\"",
            "voice b from \"b\" on 93b",
            "voice c from \"c\"",
            "group kit on 240b { a; b }",
            "group drums { c }",
            "drums { a }",
            "kit { c }",
            "ungroup kit.b kit.a drums.c",
        ] {
            ok(&mut cp, l);
        }
        let text = round_trips(&cp, &names);
        // b is back on the top level, with its own clock
        assert!(text.contains("voice b from \"b\" on 93b"), "{text}");
        // a and c were copied, and the ones they were copied from went
        assert_eq!(members(&cp, "kit"), vec![vid(&cp, "kit.c")]);
        assert_eq!(members(&cp, "drums"), vec![vid(&cp, "drums.a")]);
    }

    #[test]
    fn ungroup_errors() {
        let mut cp = booted(&["a", "b"]);
        ok(&mut cp, "voice a from \"a\"");
        ok(&mut cp, "voice b from \"b\"");
        ok(&mut cp, "group g { a }");
        ok(&mut cp, "clock clk 60b");
        assert_eq!(lerr(&mut cp, "ungroup b")[0].code, Code::WrongType);
        assert_eq!(lerr(&mut cp, "ungroup clk")[0].code, Code::WrongType);
        assert_eq!(lerr(&mut cp, "ungroup nope")[0].code, Code::UnknownName);
        assert_eq!(lerr(&mut cp, "ungroup g.b")[0].code, Code::AmbiguousPath);
        // one bad target undoes the whole line
        assert!(cp.parse("ungroup g.a b").is_err());
        assert_eq!(members(&cp, "g"), vec![VoiceId(0)]);
    }
}
