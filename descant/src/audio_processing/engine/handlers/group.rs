//! Group commands (GRP).

use super::tempo::tempo_read;
use crate::audio_processing::commands::*;
use crate::audio_processing::engine::fade::{Fade, fade_frames};
use crate::audio_processing::engine::group::{inward, outward, voices_in, within};
use crate::audio_processing::engine::{Conductor, Garbage, Group, retire_into};
use crate::audio_processing::processes::Process;

impl Conductor {
    pub(crate) fn group(&mut self, args: GroupArgs) {
        let g = args.group;
        let tempo = match args.tempo {
            TempoUse::Own(init) => {
                self.add_tempo(init, TempoOwner::Group(g));
                init.id
            }
            TempoUse::Shared(id) | TempoUse::Owner(id) => id,
        };

        for &m in &args.members {
            let Some(voice) = self.voices.get_mut(m.index()) else {
                debug_assert!(false, "missing member {m:?}");
                continue;
            };
            voice.group = Some(g);

            self.adopt_clock(m, tempo);
        }

        // the members Vec moves in; nothing is allocated here
        if let Err(group) = self
            .groups
            .insert(g.index(), Group::new(tempo, args.members))
        {
            debug_assert!(false, "group slot {g:?} taken");
            // a mirror bug; freeing the members Vec here would free on the
            // audio thread
            self.retire(Garbage::Group(group));
        }
        self.order_buses();
    }

    // each group after those in it, and else by number
    fn order_buses(&mut self) {
        self.bus_order.clear();
        let depth = |i: usize| outward(&self.groups, Some(GroupId(i as u32))).count();
        let deepest = (self.groups.iter()).map(|(i, _)| depth(i)).max();
        for d in (1..=deepest.unwrap_or(0)).rev() {
            let here = (self.groups.iter()).filter(|(i, _)| depth(*i) == d);
            // never more than there are slots, which it has room for
            self.bus_order.extend(here.map(|(i, _)| i as u32));
        }
    }

    /// Puts group `g` in `to`, or in none.
    fn nest(&mut self, g: GroupId, to: Option<GroupId>) {
        let Some(group) = self.groups.get_mut(g.index()) else {
            return;
        };
        let from = std::mem::replace(&mut group.parent, to);
        if let Some(x) = from.and_then(|x| self.groups.get_mut(x.index())) {
            x.inner -= 1;
        }
        if let Some(x) = to.and_then(|x| self.groups.get_mut(x.index())) {
            x.inner += 1;
        }
        self.order_buses();
        for x in [from, to].into_iter().flatten() {
            self.resync_group_envs(x);
        }
    }

    // Takes group `g` out of the one it is in, into the next one out.
    fn unnest(&mut self, g: GroupId) {
        let Some((from, last)) =
            (self.groups.get(g.index())).and_then(|x| Some((x.parent?, x.last)))
        else {
            return;
        };
        let (mut to, mut active) = (None, true);
        if let Some(x) = self.groups.get_mut(from.index()) {
            (to, active) = (x.parent, x.state.active);
            for (h, s) in x.handed.iter_mut().zip(&last) {
                *h += s;
            }
        }
        // as for a voice: in a paused group it was silent
        if let Some(group) = self.groups.get_mut(g.index()) {
            group.state.active &= active;
        }
        self.nest(g, to);
    }

    // a group whose own parent is `g`
    fn one_in(&self, g: GroupId) -> Option<GroupId> {
        let mut groups = self.groups.iter();
        groups.find_map(|(i, x)| (x.parent == Some(g)).then_some(GroupId(i as u32)))
    }

    // A voice that follows its parent takes the clock of the group it is put
    // in, and so do its processes that read its old one (`seq` without `on`),
    // but for those just told to keep theirs.
    // It frees the old clock only if it owned it; a voice that followed `main`
    // leaves `main` alone.
    fn adopt_clock(&mut self, v: VoiceId, tempo: TempoId) {
        let Some(voice) = self.voices.get_mut(v.index()) else {
            return;
        };
        let adopts = voice.state.adopts;
        let old = voice.state.tempo;
        if adopts {
            voice.state.tempo = tempo;
            voice.state.adopts = false;
            voice.state.clock_of_group = true;
        }
        for (_, slot) in self.procs.iter_mut() {
            if slot.owner == ProcOwner::Voice(v) {
                let keeps = std::mem::take(&mut slot.keeps_clock);
                if adopts && slot.tempo == old && !keeps {
                    slot.tempo = tempo;
                }
            }
        }
        if !adopts || old == tempo {
            return;
        }
        let owns_old = self
            .tempos
            .get(old.index())
            .is_some_and(|t| t.owner == TempoOwner::Voice(v));
        if owns_old {
            // tempos are plain data, dropped in place
            self.tempos.remove(old.index());
        }
    }

    // Takes a voice out of the group it is in. With `follows` one that took the
    // group's clock follows its parent again (and takes the next group's);
    // otherwise it stays on the clock it hears.
    fn leave(&mut self, v: VoiceId, follows: bool) {
        let Some(g) = self.voices.get(v.index()).and_then(|v| v.group) else {
            return;
        };
        let active = self.groups.get(g.index()).is_some_and(|g| g.state.active);
        if let Some(group) = self.groups.get_mut(g.index())
            && let Some(pos) = group.members.iter().position(|m| *m == v)
        {
            // keeps member order; never allocates
            group.members.remove(pos);
        }
        if let Some(voice) = self.voices.get_mut(v.index()) {
            voice.group = None;
            // what you hear stays: a member of a paused group was silent, and
            // is silent on its own too
            voice.state.active &= active;
            voice.state.adopts = follows && voice.state.clock_of_group;
            voice.state.clock_of_group = false;
        }
        self.resync_group_envs(g);
    }

    // `leave`, for a voice that goes on outside: in the next group out, if
    // there is one.
    fn leave_out(&mut self, v: VoiceId, follows: bool) {
        let mut to = None;
        let mut on_groups = false;
        if let Some(voice) = self.voices.get(v.index())
            && let Some(group) = voice.group.and_then(|g| self.groups.get_mut(g.index()))
        {
            for (h, s) in group.handed.iter_mut().zip(&voice.last) {
                *h += s;
            }
            (to, on_groups) = (group.parent, voice.state.clock_of_group);
        }
        self.leave(v, follows);
        let Some(g) = to else {
            return;
        };
        if let Some(group) = self.groups.get_mut(g.index())
            && group.members.len() < group.members.capacity()
            && let Some(voice) = self.voices.get_mut(v.index())
        {
            voice.group = Some(g);
            group.members.push(v);
            // its old group followed this one
            voice.state.clock_of_group = on_groups && voice.state.tempo == group.state.tempo;
            voice.state.adopts = false;
            self.resync_group_envs(g);
        }
    }

    // The clocks of a group that is gone: one that something reads stays, as a
    // named clock; the others go.
    fn free_clocks_of(&mut self, g: GroupId) {
        let (voices, groups, procs) = (&self.voices, &self.groups, &self.procs);
        for (i, tempo) in self.tempos.iter_mut() {
            let id = TempoId(i as u32);
            if tempo.owner == TempoOwner::Group(g) && tempo_read(voices, groups, procs, id) {
                tempo.owner = TempoOwner::Context;
            }
        }
        self.tempos
            .remove_where(|_, t| t.owner == TempoOwner::Group(g), |_, _| ());
    }

    /// Adds a voice to a group, takes one out, or removes the group itself.
    /// Runs on the audio thread: the member list never grows past the
    /// capacity it was created with, and a removed group leaves as garbage.
    pub(crate) fn group_edit(&mut self, args: GroupEditArgs) {
        let g = args.group;
        match args.op {
            GroupOp::Join { voice: v, follows } => {
                let Some(group) = self.groups.get_mut(g.index()) else {
                    debug_assert!(false, "join of a missing group {g:?}");
                    return;
                };
                // the mirror checks `Limits::group_members` when the line is
                // typed; lines that wait may fill the group in the meantime,
                // and the push must not reallocate
                if group.members.len() >= group.members.capacity() {
                    return;
                }
                let Some(voice) = self.voices.get_mut(v.index()) else {
                    debug_assert!(false, "join of a missing voice {v:?}");
                    return;
                };
                voice.group = Some(g);
                group.members.push(v);
                let tempo = group.state.tempo;
                // the line may have put it on the group's clock itself
                voice.state.clock_of_group = follows && voice.state.tempo == tempo;
                self.adopt_clock(v, tempo);
                self.resync_group_envs(g);
            }
            // it may have left in the meantime, or be in another group: then
            // the line has nothing to take out
            GroupOp::Leave { voice, follows } => {
                let here = self.voices.get(voice.index()).and_then(|v| v.group);
                if here == Some(g) {
                    self.leave_out(voice, follows);
                }
            }
            GroupOp::Move(voice) => self.leave(voice, true),
            // of several lines that move it the last to run counts, unless it
            // would then be in itself
            GroupOp::Nest(inner) => {
                let there = |x: GroupId| self.groups.get(x.index()).is_some();
                if there(g) && there(inner) && !within(&self.groups, Some(g), inner) {
                    self.nest(inner, Some(g));
                }
            }
            GroupOp::Unnest(inner) => {
                if self.groups.get(inner.index()).and_then(|x| x.parent) == Some(g) {
                    self.unnest(inner);
                }
            }
            GroupOp::Run => {
                if self.groups.get(g.index()).is_some_and(|x| !x.state.active) {
                    self.start_group(g);
                }
            }
            GroupOp::Remove {
                members,
                follows,
                waits,
            } => {
                // a group with echoes, its own or a member's (one that was
                // just removed left its fade here), fades out as a whole
                let around = self.groups.get(g.index()).and_then(|x| x.parent);
                let fade = self.groups.get(g.index()).is_some_and(|group| {
                    let delayed =
                        |m: VoiceId| self.voices.get(m.index()).is_some_and(|v| v.fx.has_line());
                    self.fades.get(g.index()).is_some_and(|f| f.active())
                        || group.lost_line
                        || group.fx.has_line()
                        || members
                            && (inward(&self.groups, g).any(|x| x.fx.has_line())
                                || voices_in(&self.groups, g).any(delayed))
                });
                if fade && members {
                    let out = self.fade_of(around);
                    if let Some(group) = self.groups.get_mut(g.index()) {
                        let last = std::mem::take(&mut group.last);
                        self.fades[out].add(&last, fade_frames());
                    }
                }

                // the groups in it go with it, or go on in the next one out
                while let Some(inner) = self.one_in(g) {
                    if members {
                        self.group_edit(GroupEditArgs {
                            group: inner,
                            op: args.op,
                        });
                    } else {
                        self.unnest(inner);
                    }
                }
                // who is still in it, though the line was typed for others: a
                // line that would have moved it hasn't run, or one ran that
                // put it here
                while let Some(v) = self
                    .groups
                    .get(g.index())
                    .and_then(|g| g.members.last().copied())
                {
                    if self.voices.get(v.index()).and_then(|v| v.group) != Some(g) {
                        debug_assert!(false, "{v:?} is in {g:?}'s list only");
                        if let Some(group) = self.groups.get_mut(g.index()) {
                            group.members.pop();
                        }
                    } else if members {
                        self.remove_voice(v);
                    } else {
                        self.leave_out(v, follows);
                    }
                }
                // one that dissolves leaves its echoes: what they were at,
                // over what its members add outside it from now on
                if !members
                    && let out = self.fade_of(around)
                    && let Some(group) = self.groups.get_mut(g.index())
                    && group.fx.has_line()
                {
                    let mut last = std::mem::take(&mut group.last);
                    for (l, h) in last.iter_mut().zip(&group.handed) {
                        *l -= h;
                    }
                    self.fades[out].add(&last, fade_frames());
                }
                // the members' fades are in the group's own
                if let Some(f) = self.fades.get_mut(g.index()) {
                    *f = Fade::default();
                }
                if around.is_some() {
                    self.nest(g, None);
                }
                let removed = self.groups.remove(g.index());
                self.order_buses();
                let Some(group) = removed else {
                    debug_assert!(false, "removal of a missing group {g:?}");
                    return;
                };
                let (procs, parked, garbage, leaked) = (
                    &mut self.procs,
                    &mut self.parked,
                    &mut self.garbage,
                    &mut self.leaked,
                );
                procs.remove_where(
                    |_, p| p.owner == ProcOwner::Group(g),
                    |_, slot| retire_into(garbage, parked, leaked, Garbage::Process(slot.process)),
                );
                // its tempos stay for whoever still reads them; the mirror
                // frees the ones nothing uses (TempoFree), or `waits` does
                if !waits {
                    for (_, tempo) in self.tempos.iter_mut() {
                        if tempo.owner == TempoOwner::Group(g) {
                            tempo.owner = TempoOwner::Context;
                        }
                    }
                }
                if waits {
                    self.free_clocks_of(g);
                }
                // effects that listened to it go back to their own input
                self.clear_key_refs(true, g.0);
                // the member list owns a buffer
                self.retire(Garbage::Group(group));
            }
        }
    }

    /// Re-reads the hit count into each env the group owns. A group env
    /// watches the sum over all voices in it, so one joining or leaving moves
    /// it; only real hits should fire the env. The same for the groups it is in.
    pub(crate) fn resync_group_envs(&mut self, g: GroupId) {
        for (_, slot) in self.procs.iter_mut() {
            let owner = slot.owner;
            if !matches!(owner, ProcOwner::Group(x) if within(&self.groups, Some(g), x)) {
                continue;
            }
            match &mut slot.process {
                Process::Env(e) => e.resync_count(&self.voices, &self.groups, owner),
                Process::Rnd(r) => r.resync_count(&self.voices, &self.groups, owner),
                _ => {}
            }
        }
    }

    /// Scales a group's members, at once or over `frames`.
    pub(crate) fn group_gain(&mut self, args: GroupGainArgs) {
        match self.groups.get_mut(args.group.index()) {
            Some(group) => {
                let used = group.state.set_gain(args.gain, args.frames, args.curve);
                self.note_glide(used);
            }
            None => debug_assert!(false, "gain of a missing group {:?}", args.group),
        }
    }

    /// Plays a group from the top: starts the tempos it owns (its own and
    /// its processes'), resets its processes and starts every member.
    pub(crate) fn start_group(&mut self, g: GroupId) {
        if self.groups.get(g.index()).is_none() {
            debug_assert!(false, "missing group {g:?}");
            return;
        }
        // a group that starts over starts its effects clean
        // (not while something in it rings: they carry its echoes)
        let inside = |x: &Group| x.fx.rings();
        let echoes = voices_in(&self.groups, g)
            .any(|m| self.voices.get(m.index()).is_some_and(|v| v.fx.rings()))
            || inward(&self.groups, g).skip(1).any(inside);
        let Some(group) = self.groups.get_mut(g.index()) else {
            return;
        };
        if !group.state.active && !echoes {
            group.fx.reset();
        }
        group.fx.restart();
        group.state.active = true;
        let tempo = group.state.tempo;

        // before the members, so a member on the group's tempo sees it running
        self.for_owned_tempos(TempoOwner::Group(g), |ts| ts.start());
        self.warn_if_shared_tempo_inactive(tempo, TempoOwner::Group(g));
        self.reset_procs(ProcOwner::Group(g));
        self.for_members(g, Self::start_voice);
        self.for_inner(g, Self::start_group);
    }

    /// Stops and rewinds a group, its members, processes and tempos.
    pub(crate) fn stop_group(&mut self, g: GroupId) {
        let Some(group) = self.groups.get_mut(g.index()) else {
            debug_assert!(false, "missing group {g:?}");
            return;
        };
        group.state.active = false;

        self.for_members(g, Self::stop_voice);
        self.for_inner(g, Self::stop_group);
        self.reset_procs(ProcOwner::Group(g));
        self.for_owned_tempos(TempoOwner::Group(g), |ts| ts.stop());
    }

    // the groups that are in `g` itself
    fn for_inner(&mut self, g: GroupId, f: fn(&mut Self, GroupId)) {
        for i in 0..self.groups.capacity() {
            if self.groups.get(i).is_some_and(|x| x.parent == Some(g)) {
                f(self, GroupId(i as u32));
            }
        }
    }

    // by index, since `f` needs the whole Conductor
    fn for_members(&mut self, g: GroupId, f: fn(&mut Self, VoiceId)) {
        let mut i = 0;
        while let Some(&m) = self
            .groups
            .get(g.index())
            .and_then(|group| group.members.get(i))
        {
            f(self, m);
            i += 1;
        }
    }
}
