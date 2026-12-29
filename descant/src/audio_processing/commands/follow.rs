//! Which clock a voice or a group is on: its own (`on`), and which one it
//! listens to (`follow=`). `on` never changes what it follows, and `follow=`
//! never changes its own clock; a private one (`on 80b`) lives as long as its
//! owner, also while that listens to another.

use super::errors::CmdResult;
use super::reprs::{EngineState, GroupId, TempoId, TempoLink, TempoOwner, VoiceId};
use super::tempo::{
    ClockRun, NewTempo, TempoChoice, TempoTarget, TempoUse, clock_of, movers, tempo_users,
};
use super::{AnyId, CmdProcessor, Command, TempoAssignArgs, TempoFreeArgs};
use crate::audio_processing::engine::glide::Curve;

/// A clock, or whatever a voice or group is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ClockOf {
    Tempo(TempoId),
    Voice(VoiceId),
    Group(GroupId),
}

/// `follow=`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Follow {
    /// Its own clock, else its group's, else `main`.
    #[default]
    Own,
    /// Its group's, else its own, else `main`.
    Group,
    Named(ClockOf),
}

/// The own clock of what is made with `on`: none without one.
pub(crate) fn own_from(tempo: TempoId, link: TempoLink) -> Option<ClockOf> {
    match link {
        TempoLink::Parent | TempoLink::Voice => None,
        TempoLink::Own | TempoLink::Context => Some(ClockOf::Tempo(tempo)),
        TempoLink::Group(g) => Some(ClockOf::Group(g)),
        TempoLink::Follow(v) => Some(ClockOf::Voice(v)),
    }
}

/// `gone` is `now` instead, or nothing.
pub(super) fn forget(
    own: &mut Option<ClockOf>,
    follow: &mut Follow,
    gone: ClockOf,
    now: Option<ClockOf>,
) {
    if *own == Some(gone) {
        *own = now;
    }
    if *follow == Follow::Named(gone) {
        *follow = now.map_or(Follow::Own, Follow::Named);
    }
}

impl EngineState {
    /// The own clock of `t`, what it follows and the group it is in.
    pub(crate) fn clock_fields(
        &self,
        t: TempoTarget,
    ) -> Option<(Option<ClockOf>, Follow, Option<GroupId>)> {
        match t {
            TempoTarget::Voice(v) => self.voices.get(&v).map(|r| (r.own, r.follow, r.group)),
            TempoTarget::Group(g) => self.groups.get(&g).map(|r| (r.own, r.follow, r.parent)),
            TempoTarget::Proc(_) => None,
        }
    }

    pub(crate) fn clock_fields_mut(
        &mut self,
        t: TempoTarget,
    ) -> Option<(&mut Option<ClockOf>, &mut Follow)> {
        match t {
            TempoTarget::Voice(v) => (self.voices.get_mut(&v)).map(|r| (&mut r.own, &mut r.follow)),
            TempoTarget::Group(g) => (self.groups.get_mut(&g)).map(|r| (&mut r.own, &mut r.follow)),
            TempoTarget::Proc(_) => None,
        }
    }

    // whether `g` has a tempo to give to what is in it: its own, one it
    // follows by name, or that of a group around it
    fn gives_tempo(&self, g: GroupId) -> bool {
        self.outward(Some(g))
            .any(|r| r.own.is_some() || matches!(r.follow, Follow::Named(_)))
    }

    // the clock `c` is now, for `t`; None if it is gone
    fn read_clock(&self, t: TempoTarget, c: ClockOf) -> Option<(TempoId, TempoLink)> {
        match c {
            ClockOf::Tempo(id) => {
                let owner = self.tempos.get(&id)?.owner;
                let link = match owner == owner_as(t) {
                    true => TempoLink::Own,
                    false => TempoLink::Context,
                };
                Some((id, link))
            }
            ClockOf::Voice(v) => Some((self.voices.get(&v)?.tempo, TempoLink::Follow(v))),
            ClockOf::Group(g) => Some((self.groups.get(&g)?.tempo, TempoLink::Group(g))),
        }
    }

    /// The clock `t` should be on.
    pub(crate) fn wanted_clock(&self, t: TempoTarget) -> Option<(TempoId, TempoLink)> {
        let (own, follow, around) = self.clock_fields(t)?;
        let own = own.and_then(|c| self.read_clock(t, c));
        let around = around.and_then(|g| Some((g, self.groups.get(&g)?.tempo)));
        let groups = around.map(|(g, tempo)| (tempo, TempoLink::Group(g)));
        let given = groups.filter(|_| around.is_some_and(|(g, _)| self.gives_tempo(g)));
        let named = match follow {
            Follow::Named(c) => self.read_clock(t, c),
            Follow::Group => given,
            Follow::Own => None,
        };
        let main = || Some((self.main_id()?, TempoLink::Parent));
        named.or(own).or(groups).or_else(main)
    }

    // whether the clock of `t` depends on the group it is in
    fn clock_by_place(&self, t: TempoTarget) -> bool {
        let Some((own, follow, _)) = self.clock_fields(t) else {
            return false;
        };
        let there = |c| self.read_clock(t, c).is_some();
        match follow {
            Follow::Named(c) if there(c) => false,
            Follow::Group => true,
            _ => !own.is_some_and(there),
        }
    }

    /// The group that `t` is in.
    pub(crate) fn place_of(&self, t: TempoTarget) -> Option<GroupId> {
        match t {
            TempoTarget::Voice(v) => self.voices.get(&v)?.group,
            TempoTarget::Group(g) => self.groups.get(&g)?.parent,
            TempoTarget::Proc(_) => None,
        }
    }

    /// What `t` would come back to itself by, if each went on the clock it
    /// wants: who follows it, or it.
    pub(crate) fn wants_circle(&self, t: TempoTarget) -> bool {
        let leader = |t: TempoTarget| match self.wanted_clock(t)?.1 {
            TempoLink::Follow(v) => Some(TempoTarget::Voice(v)),
            TempoLink::Group(g) => Some(TempoTarget::Group(g)),
            _ => None,
        };
        let most = self.voices.len() + self.groups.len();
        std::iter::successors(leader(t), |x| leader(*x))
            .take(most)
            .any(|x| x == t)
    }

    /// True if `t` on a clock with `link` would follow itself.
    pub(crate) fn follows_itself(&self, t: TempoTarget, link: TempoLink) -> bool {
        let leader = match link {
            TempoLink::Follow(v) => TempoTarget::Voice(v),
            TempoLink::Group(g) => TempoTarget::Group(g),
            _ => return false,
        };
        movers(self, t).contains(&leader)
    }

    /// A voice or group that is on its own clock by way of others: a group that
    /// follows a voice, with that voice in it and following the group.
    pub(crate) fn clock_circle(&self) -> Option<TempoTarget> {
        let leader = |t: TempoTarget| match clock_of(self, t)?.1 {
            TempoLink::Follow(v) => Some(TempoTarget::Voice(v)),
            TempoLink::Group(g) => Some(TempoTarget::Group(g)),
            _ => None,
        };
        let voices = self.voices.keys().map(|v| TempoTarget::Voice(*v));
        let most = self.voices.len() + self.groups.len();
        let around = |t: &TempoTarget| {
            let mut on = std::iter::successors(leader(*t), |x| leader(*x)).take(most);
            on.any(|x| x == *t)
        };
        voices
            .chain(self.groups.keys().map(|g| TempoTarget::Group(*g)))
            .find(around)
    }

    /// Whether `t` listens to another clock than its own.
    pub(crate) fn own_unheard(&self, t: TempoTarget) -> bool {
        let own = (self.clock_fields(t)).and_then(|f| self.read_clock(t, f.0?));
        own.is_some_and(|own| self.wanted_clock(t) != Some(own))
    }

    /// Voice or group `gone` goes: who named it is on `now` instead (its
    /// clock, if that stays), or on nothing.
    pub(crate) fn forget_clock_of(&mut self, gone: ClockOf, now: Option<TempoId>) {
        let now = now.map(ClockOf::Tempo);
        let voices = self
            .voices
            .values_mut()
            .map(|r| (&mut r.own, &mut r.follow));
        let groups = self
            .groups
            .values_mut()
            .map(|r| (&mut r.own, &mut r.follow));
        for (own, follow) in voices.chain(groups) {
            forget(own, follow, gone, now);
        }
        // nor may a line that waits name it when it runs
        for rec in self.waiting.iter_mut().flat_map(|w| &mut w.staged) {
            rec.edits.forget_clock(gone, now);
        }
    }

    /// Whether `t` names `c`, as its own clock or as what it follows.
    pub(crate) fn names_clock(&self, t: TempoTarget, c: ClockOf) -> bool {
        self.clock_fields(t)
            .is_some_and(|(own, follow, _)| own == Some(c) || follow == Follow::Named(c))
    }

    // lets go of a clock that was somebody's private one, if nothing is on it or
    // names it any more
    fn let_go(&mut self, id: TempoId) -> Option<Command> {
        if !self.tempos.contains_key(&id) || !tempo_users(self, id).is_empty() {
            return None;
        }
        // (it is there until the line runs: `PlaceOp::Free`)
        let waits = self.staging;
        if !waits {
            self.tempos.remove(&id);
            self.context_names.retain(|_, t| *t != id);
            self.ids.tempos.free(id);
        }
        Some(Command::TempoFree(TempoFreeArgs { id, waits }))
    }
}

fn owner_as(t: TempoTarget) -> TempoOwner {
    match t {
        TempoTarget::Voice(v) => TempoOwner::Voice(v),
        TempoTarget::Group(g) => TempoOwner::Group(g),
        // (never asked: a process has no `follow=`)
        TempoTarget::Proc(_) => TempoOwner::Context,
    }
}

impl CmdProcessor {
    /// `on` for a voice or a group that is there: its own clock from now on.
    /// `settle_follow` then moves it, if that is what it listens to. True if
    /// it is another one than before.
    pub(crate) fn set_own_clock(
        &mut self,
        t: TempoTarget,
        choice: TempoChoice,
        link: TempoLink,
        cmds: &mut Vec<Command>,
    ) -> CmdResult<bool> {
        let es = &self.engine_state;
        let (Some((was, _, _)), Some((now, _, _))) = (es.clock_fields(t), clock_of(es, t)) else {
            return Ok(false);
        };
        let private = match was {
            Some(ClockOf::Tempo(id)) => (es.tempos.get(&id)).filter(|r| r.owner == owner_as(t)),
            _ => None,
        };
        let private = private.map(|r| (r.id, r.unit, r.interval));
        let own = match (choice, private) {
            // the phase carries on, and what is on it hears it
            (TempoChoice::Own(n), Some((id, unit, interval))) => {
                let same = (unit, interval) == (n.unit, n.interval);
                if !same {
                    cmds.push(self.retime_clock(id, n.unit, n.interval, 0, Curve::Lin));
                }
                return Ok(!same);
            }
            (TempoChoice::Own(n), None) => ClockOf::Tempo(self.make_private(t, n, now, cmds)?),
            (TempoChoice::Shared(id), _) => match own_from(id, link) {
                Some(own) => own,
                None => ClockOf::Tempo(id),
            },
        };
        if let Some((o, _)) = self.engine_state.clock_fields_mut(t) {
            *o = Some(own);
        }
        self.engine_state.left_clocks.extend(private.map(|p| p.0));
        Ok(was != Some(own))
    }

    // a private clock for `t`, which stays on `now` until it is settled
    fn make_private(
        &mut self,
        t: TempoTarget,
        n: NewTempo,
        now: TempoId,
        cmds: &mut Vec<Command>,
    ) -> CmdResult<TempoId> {
        let made = self.alloc_tempo(TempoChoice::Own(n))?;
        let run = match self.engine_state.assign_starts(t) {
            true => ClockRun::Running,
            false => ClockRun::Stopped,
        };
        self.insert_tempo(made, owner_as(t), run);
        let assign = |tempo| {
            Command::TempoAssign(TempoAssignArgs {
                target: t,
                tempo,
                adopts: false,
                of_group: None,
                placed: None,
                waits: false,
            })
        };
        cmds.push(assign(made));
        cmds.push(assign(TempoUse::Shared(now)));
        Ok(made.id())
    }

    /// Puts every voice and group on the clock it should be on, after
    /// something was put in or taken out of a group, or its `on` or `follow=`
    /// changed. One that would follow itself stays where it is.
    pub(crate) fn settle_follow(&mut self) -> Vec<Command> {
        let mut cmds = Vec::new();
        let es = &self.engine_state;
        // the outer groups first: each move takes along what follows it
        let outermost = es.groups.values().filter(|r| r.parent.is_none());
        let groups = outermost.flat_map(|r| es.groups_in(r.id));
        let voices = es
            .voices
            .keys()
            .map(|v| (TempoTarget::Voice(*v), AnyId::Voice(*v)));
        let all: Vec<TempoTarget> = (groups.map(|g| (TempoTarget::Group(g), AnyId::Group(g))))
            .chain(voices)
            // (what a line before a waiting one removes is gone by then)
            .filter(|(_, id)| match es.staging {
                true => !es.in_limbo(*id),
                false => !es.is_pending(*id),
            })
            .map(|(t, _)| t)
            .collect();
        for _ in 0..all.len() {
            let mut moved = false;
            for &t in &all {
                let es = &self.engine_state;
                let (Some((to, link)), Some((tempo, now, _))) =
                    (es.wanted_clock(t), clock_of(es, t))
                else {
                    continue;
                };
                if (to, link) == (tempo, now) || es.follows_itself(t, link) {
                    continue;
                }
                // (one with a follower that a waiting line has yet to make is
                // put right when that line has run)
                let placed = (es.staging && es.clock_by_place(t)).then(|| (t, es.place_of(t)));
                if let Ok(mut cmd) = self.move_to_clock(t, TempoChoice::Shared(to), link) {
                    if let Command::Batch(b) = &mut cmd {
                        for c in &mut b.cmds {
                            if let Command::TempoAssign(a) = c {
                                a.placed = placed;
                            }
                        }
                    }
                    cmds.push(cmd);
                    moved = true;
                }
            }
            if !moved {
                break;
            }
        }
        // the clocks nobody has any more
        let es = &mut self.engine_state;
        let left = std::mem::take(&mut es.left_clocks);
        cmds.extend(left.into_iter().filter_map(|id| es.let_go(id)));
        cmds
    }
}
