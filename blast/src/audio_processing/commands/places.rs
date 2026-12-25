//! Where the voices are: their groups, their clocks, and what runs (REQ-160).
//!
//! The mirror has them where the engine has them. What a waiting line does to
//! them depends on when it runs (`remove g` takes who is in `g` then), so when
//! it has run its moves are made again here the way the engine made them. A
//! line that is lowered later sees the plan instead (`lay_places`).

use super::edits::{Edit, Edits, Fields};
use super::group::left_link;
use super::lang::ast::ActionWord;
use super::reprs::{EngineState, ProcOwner, StageRec};
use super::tempo::{clock_of, tempo_users};
use super::{
    AnyId, Command, GroupId, GroupOp, ProcId, ProcOp, Target, TempoId, TempoLink, TempoOwner,
    TempoTarget, VoiceId,
};

/// What a line that waits does to groups, clocks and what runs, in the order
/// of its commands.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum PlaceOp {
    Group(GroupId, Vec<VoiceId>),
    /// (with whether it follows its parent)
    Join(GroupId, VoiceId, bool),
    /// (with whether it follows its parent then)
    Leave(GroupId, VoiceId, bool),
    Move(VoiceId),
    Clock(TempoTarget, TempoId),
    /// A clock of its own that a move left goes, if nothing reads it.
    Free(TempoId),
    Run(ActionWord, Target),
    /// The same for a seq, an lfo or an env.
    RunProc(ProcId, ProcOp),
}

/// The place ops in `cmd`, but for those of the groups in `marked`: a group
/// that dissolves keeps its members until the line runs.
pub(crate) fn place_ops(cmd: &Command, marked: &[AnyId], out: &mut Vec<PlaceOp>) {
    match cmd {
        Command::Group(a) => out.push(PlaceOp::Group(a.group, a.members.clone())),
        Command::GroupEdit(a) => match a.op {
            GroupOp::Join { voice, follows } => out.push(PlaceOp::Join(a.group, voice, follows)),
            GroupOp::Leave { voice, follows } if !marked.contains(&AnyId::Group(a.group)) => {
                out.push(PlaceOp::Leave(a.group, voice, follows))
            }
            GroupOp::Move(voice) => out.push(PlaceOp::Move(voice)),
            GroupOp::Leave { .. } | GroupOp::Remove { .. } => {}
        },
        Command::TempoAssign(a) => out.push(PlaceOp::Clock(a.target, a.tempo.id())),
        Command::TempoFree(a) if a.waits => out.push(PlaceOp::Free(a.id)),
        Command::Start(a) => out.push(PlaceOp::Run(ActionWord::Start, a.target)),
        Command::Pause(a) => out.push(PlaceOp::Run(ActionWord::Pause, a.target)),
        Command::Resume(a) => out.push(PlaceOp::Run(ActionWord::Resume, a.target)),
        Command::Stop(a) => out.push(PlaceOp::Run(ActionWord::Stop, a.target)),
        Command::ProcEdit(a) if a.op != ProcOp::Remove => out.push(PlaceOp::RunProc(a.id, a.op)),
        // (a script's `end` stops what it started)
        Command::CancelScript(a) => a.stops.iter().for_each(|c| place_ops(c, marked, out)),
        Command::Schedule(a) => place_ops(&a.cmd, marked, out),
        Command::Batch(a) => a.cmds.iter().for_each(|c| place_ops(c, marked, out)),
        _ => {}
    }
}

// the links `target` has before and after the edits
fn planned_link(edits: &Edits, target: TempoTarget) -> Option<[TempoLink; 2]> {
    edits.iter().find_map(|e| match (e, target) {
        (Edit::Voice(p), TempoTarget::Voice(v)) if p[1].id == v => Some([p[0].link, p[1].link]),
        (Edit::Group(p), TempoTarget::Group(g)) if p[1].id == g => Some([p[0].link, p[1].link]),
        (Edit::Proc(p), TempoTarget::Proc(id)) if p[1].id == id => Some([p[0].link, p[1].link]),
        _ => None,
    })
}

impl EngineState {
    /// Whether a line that waits will move `v` to another group or clock.
    pub(crate) fn move_waits(&self, v: VoiceId) -> bool {
        self.plans().flat_map(|r| &r.ops).any(|op| match op {
            PlaceOp::Group(_, members) => members.contains(&v),
            PlaceOp::Join(_, m, _) | PlaceOp::Leave(_, m, _) | PlaceOp::Move(m) => *m == v,
            PlaceOp::Clock(TempoTarget::Voice(m), _) => *m == v,
            _ => false,
        })
    }

    /// Whether a line that waits starts clock `t` (the last one to touch it).
    pub(crate) fn start_waits(&self, t: TempoId) -> bool {
        let runs = self.plans().rev().flat_map(|r| r.edits.iter());
        runs.filter_map(|e| match e {
            Edit::Tempo([old, new]) if new.id == t && new.run != old.run => Some(new.run),
            _ => None,
        })
        .next()
        .is_some_and(|run| run != super::ClockRun::Stopped)
    }

    /// Whether `v` is in a group that a waiting line removes with its members.
    pub(crate) fn goes_with_group(&self, v: VoiceId) -> bool {
        let group = self.voices.get(&v).and_then(|r| r.group);
        group.is_some_and(|g| {
            let mut limbo = self.limbo.iter();
            limbo.any(|l| l.id == AnyId::Group(g) && !l.dissolve)
        })
    }

    /// Lays the places of `edits` over the mirror (`lay_plans`). What a
    /// dropped line would have made is not there to go to.
    pub(crate) fn lay_places(&mut self, edits: &Edits) {
        for e in edits.iter() {
            match e {
                Edit::Voice(p) => {
                    let [old, new] = &**p;
                    let there = new.group.is_none_or(|g| self.groups.contains_key(&g))
                        && self.tempos.contains_key(&new.tempo);
                    let Some(r) = self.voices.get_mut(&new.id).filter(|_| there) else {
                        continue;
                    };
                    let was = r.group;
                    r.merge_places(old, new);
                    let now = r.group;
                    if was != now {
                        self.change_list(new.id, was, now, usize::MAX);
                    }
                }
                Edit::Group(p) if self.tempos.contains_key(&p[1].tempo) => {
                    if let Some(r) = self.groups.get_mut(&p[1].id) {
                        r.merge_places(&p[0], &p[1]);
                    }
                }
                Edit::Proc(p) if self.tempos.contains_key(&p[1].tempo) => {
                    if let Some(r) = self.procs.get_mut(&p[1].id) {
                        r.merge_places(&p[0], &p[1]);
                    }
                }
                Edit::Rnd(p) if self.tempos.contains_key(&p[1].tempo) => {
                    if let Some(r) = self.rnds.get_mut(&p[1].id) {
                        r.merge_places(&p[0], &p[1]);
                    }
                }
                Edit::Tempo(p) => {
                    if let Some(r) = self.tempos.get_mut(&p[1].id) {
                        r.merge_places(&p[0], &p[1]);
                    }
                }
                _ => {}
            }
        }
    }

    // moves `v` from the member list of `from` to place `at` of the one of `to`
    fn change_list(&mut self, v: VoiceId, from: Option<GroupId>, to: Option<GroupId>, at: usize) {
        if let Some(g) = from.and_then(|g| self.groups.get_mut(&g)) {
            g.members.retain(|m| *m != v);
        }
        if let Some(g) = to.and_then(|g| self.groups.get_mut(&g)) {
            g.members.retain(|m| *m != v);
            g.members.insert(at.min(g.members.len()), v);
        }
    }

    // `v` is put in `g`, as the engine does it: a voice that follows its parent
    // takes the group's clock, and so does what it owns on its old one (`made`
    // is what the statement makes, on the clock it says; `keep`: what the line
    // left where it is, if it was a join)
    fn place_in(
        &mut self,
        v: VoiceId,
        g: GroupId,
        at: usize,
        made: &[AnyId],
        keep: Option<&[ProcId]>,
    ) {
        let limit = self.limits.group_members as usize;
        let Some(group) = self.groups.get(&g) else {
            return;
        };
        let tempo = group.tempo;
        let full = group.members.len() >= limit && !group.members.contains(&v);
        let Some(r) = self.voices.get_mut(&v).filter(|_| !full) else {
            return;
        };
        let was = r.group.replace(g);
        if r.link.follows_parent() {
            r.link = TempoLink::Group(g);
            let old = std::mem::replace(&mut r.tempo, tempo);
            let owner = ProcOwner::Voice(v);
            let on_old: Vec<ProcId> = (self.procs.values())
                .map(|p| (p.id, p.owner, p.tempo))
                .chain(self.rnds.values().map(|p| (p.id, p.owner, p.tempo)))
                .filter(|p| p.1 == owner && p.2 == old && old != tempo)
                .map(|p| p.0)
                .filter(|p| !made.contains(&AnyId::Proc(*p)) && !self.is_pending(AnyId::Proc(*p)))
                .filter(|p| keep.is_none_or(|k| !k.contains(p)))
                .collect();
            for p in on_old {
                // one that named its clock after the line was typed
                let named = match (self.procs.get(&p), self.rnds.get(&p)) {
                    (Some(r), _) => !r.link.goes_along(v),
                    (_, Some(r)) => r.by,
                    _ => false,
                };
                if named && keep.is_some() {
                    self.dragged.push((TempoTarget::Proc(p), old, tempo));
                }
                self.set_proc_clock(p, tempo, None);
            }
        }
        self.change_list(v, was, Some(g), at);
    }

    fn set_proc_clock(&mut self, p: ProcId, tempo: TempoId, link: Option<TempoLink>) {
        if let Some(r) = self.procs.get_mut(&p) {
            r.tempo = tempo;
            r.link = link.unwrap_or(r.link);
        } else if let Some(r) = self.rnds.get_mut(&p) {
            r.tempo = tempo;
        }
    }

    // `v` leaves the group it is in: any on its way to another one, else `only`
    // that group
    fn place_out(&mut self, v: VoiceId, only: Option<(GroupId, bool)>) {
        let Some(r) = self.voices.get_mut(&v) else {
            return;
        };
        let Some(g) = r.group.filter(|g| only.is_none_or(|o| o.0 == *g)) else {
            return;
        };
        let Some(group) = self.groups.get(&g) else {
            return;
        };
        r.group = None;
        if r.link == TempoLink::Group(g) {
            let link = left_link(r.link, g, group.link, only.is_none());
            // the line said whether it follows its parent now
            r.link = match (only, link.follows_parent()) {
                (Some((_, true)), false) => TempoLink::Parent,
                (Some((_, false)), true) => TempoLink::Context,
                _ => link,
            };
        }
        // a member of a paused group is silent on its own too
        r.active &= group.active;
        self.change_list(v, Some(g), None, 0);
    }

    /// A waiting statement ran: does to the groups, clocks and what runs what
    /// the engine did.
    pub(crate) fn replay_places(&mut self, rec: &StageRec) {
        let keep: Vec<ProcId> = (rec.ops.iter())
            .filter_map(|op| match op {
                PlaceOp::RunProc(p, ProcOp::KeepClock) => Some(*p),
                _ => None,
            })
            .collect();
        for op in &rec.ops {
            match op {
                PlaceOp::Group(g, members) => {
                    for (i, v) in members.iter().enumerate() {
                        self.place_in(*v, *g, i, &rec.created, None);
                    }
                }
                PlaceOp::Join(g, v, follows) => {
                    let clock = self.groups.get(g).map(|g| g.tempo);
                    // the line may have put it on the group's clock itself
                    if let Some(r) = self.voices.get_mut(v)
                        && *follows
                        && Some(r.tempo) == clock
                    {
                        r.link = TempoLink::Group(*g);
                    }
                    self.place_in(*v, *g, usize::MAX, &rec.created, Some(&keep));
                }
                PlaceOp::Leave(g, v, follows) => self.place_out(*v, Some((*g, *follows))),
                PlaceOp::Move(v) => self.place_out(*v, None),
                PlaceOp::Clock(target, t) => {
                    if !self.tempos.contains_key(t) {
                        continue;
                    }
                    // what went along had a leader; if it has another one by
                    // now, or none, the move wasn't for it any more
                    let link = match planned_link(&rec.edits, *target) {
                        Some([was, link]) if was == link && link.has_leader() => {
                            if let Some((from, now, _)) = clock_of(self, *target)
                                && now != link
                            {
                                self.dragged.push((*target, from, *t));
                            }
                            None
                        }
                        links => links.map(|l| l[1]),
                    };
                    match target {
                        TempoTarget::Voice(v) => {
                            if let Some(r) = self.voices.get_mut(v) {
                                r.tempo = *t;
                                r.link = link.unwrap_or(r.link);
                            }
                        }
                        TempoTarget::Group(g) => {
                            if let Some(r) = self.groups.get_mut(g) {
                                r.tempo = *t;
                                r.link = link.unwrap_or(r.link);
                            }
                        }
                        TempoTarget::Proc(p) => self.set_proc_clock(*p, *t, link),
                    }
                }
                PlaceOp::Free(t) => {
                    let own = self.tempos.get(t).map(|r| r.owner);
                    if own.is_some_and(|o| o != TempoOwner::Context)
                        && tempo_users(self, *t).is_empty()
                    {
                        self.tempos.remove(t);
                        self.ids.tempos.free(*t);
                    }
                }
                PlaceOp::Run(word, target) => self.run_transport(*word, *target),
                PlaceOp::RunProc(p, op) => self.run_proc_op(*p, *op),
            }
        }
        self.relink(&rec.edits);
    }

    // the clocks that were reached another way (`on main` for a voice that
    // follows it): no command says so, only the link changes
    fn relink(&mut self, edits: &Edits) {
        for e in edits.iter() {
            match e {
                Edit::Voice(p) if p[0].tempo == p[1].tempo && p[0].group == p[1].group => {
                    if let Some(r) = self.voices.get_mut(&p[1].id)
                        && r.tempo == p[1].tempo
                        && p[0].link != p[1].link
                    {
                        r.link = p[1].link;
                    }
                }
                Edit::Group(p) if p[0].tempo == p[1].tempo => {
                    if let Some(r) = self.groups.get_mut(&p[1].id)
                        && r.tempo == p[1].tempo
                        && p[0].link != p[1].link
                    {
                        r.link = p[1].link;
                    }
                }
                Edit::Proc(p) if p[0].tempo == p[1].tempo => {
                    if let Some(r) = self.procs.get_mut(&p[1].id)
                        && r.tempo == p[1].tempo
                        && p[0].link != p[1].link
                    {
                        r.link = p[1].link;
                    }
                }
                _ => {}
            }
        }
    }

    /// The names of the voices, from where the voices are. One whose removal
    /// waits has none. Two may have the same until lines that wait have run:
    /// the one that isn't made yet is under it for those lines, and
    /// `playing_voice` finds the other. If both are there once `ran` has run
    /// (or was dropped), the one that was there or moved gives way (`name_`).
    pub(crate) fn rebuild_names(&mut self, ran: Option<&StageRec>) {
        let moved = |v: VoiceId| {
            ran.is_some_and(|r| {
                r.edits.iter().any(
                    |e| matches!(e, Edit::Voice(p) if p[1].id == v && p[0].group != p[1].group),
                )
            })
        };
        let mut order: Vec<(u8, VoiceId)> = (self.voices.keys())
            .filter(|v| !self.in_limbo(AnyId::Voice(**v)))
            .map(|&v| {
                let made = ran.is_some_and(|r| r.created.contains(&AnyId::Voice(v)));
                let rank = match () {
                    () if self.is_pending(AnyId::Voice(v)) => 0,
                    () if made => 1,
                    () if moved(v) => 3,
                    () => 2,
                };
                (rank, v)
            })
            .collect();
        order.sort_unstable();
        self.voice_names.clear();
        for g in self.groups.values_mut() {
            g.member_names.clear();
        }
        for (rank, v) in order {
            let Some((name, group)) = self.voices.get(&v).map(|r| (r.name.clone(), r.group)) else {
                continue;
            };
            let group = group.filter(|g| self.groups.contains_key(g));
            let other = match group {
                Some(g) => self.groups[&g].member_names.get(&name),
                None => self.voice_names.get(&name),
            };
            let name = match other {
                Some(o) if ran.is_none() || self.is_pending(AnyId::Voice(*o)) => continue,
                Some(_) => self.free_name(&name, group),
                // out of its group, where a clock or a group has its name
                None if rank == 3 => self.free_name(&name, group),
                None => name,
            };
            if let Some(r) = self.voices.get_mut(&v) {
                r.name.clone_from(&name);
            }
            match group.and_then(|g| self.groups.get_mut(&g)) {
                Some(g) => g.member_names.insert(name, v),
                None => self.voice_names.insert(name, v),
            };
        }
    }

    /// The voice `name` that is there now, in `group` (`Some(None)`: in none),
    /// for a line typed now when a waiting line makes another by that name.
    pub(crate) fn playing_voice(
        &self,
        name: &str,
        group: Option<Option<GroupId>>,
    ) -> Option<VoiceId> {
        self.voices
            .values()
            .filter(|r| r.name == name && group.is_none_or(|g| g == r.group))
            .map(|r| r.id)
            .find(|v| !self.is_pending(AnyId::Voice(*v)))
    }
}
