//! The shape a chain of `then`, `thenif` and `wait` takes on its way to the
//! engine (PKa). The parts are already lowered; this only arranges them as
//! `Schedule`s.
//!
//! `a and b then c and d then e` becomes, left to right:
//!
//! ```text
//! MarkGlides, a, b,
//! Schedule(AfterGlides, [MarkGlides])          the "head"
//! Schedule(AfterGlides, c)                     one entry per statement
//! Schedule(AfterGlides, d)
//! Schedule(AfterGlides, [ ...how e follows... ])   the "tail"
//! ```
//!
//! All of them resolve to the same frame (the longest glide of `a` and `b`),
//! and fire in the order they were sent. The head resets the engine's glide
//! mark just before `c` and `d` start their glides, and the tail (which holds
//! no statement of its own, so a removed object can only take the statement
//! that names it) schedules `e` once they have all started, resolving to the
//! longest of those. `thenif` is one entry for everything after it, since a
//! cut-short glide drops the whole rest; a `wait` is an entry that holds
//! nothing but the rest, or, at the start, is simply the timing of the first
//! entries.

use crate::audio_processing::commands::{
    AnyId, BatchArgs, Command, GlideRef, GlideWatch, GroupEditArgs, GroupOp, ScheduleArgs, Target,
    TempoId, TempoUse, WhenSpec, glide_ids, glide_refs, visit_ids,
};

use super::super::ast::Join;

/// A part of a chain after its statements were lowered.
pub(super) enum Lowered {
    /// The commands of each statement, and how many filed ones they are.
    Stmts(Vec<(Vec<Command>, u64)>),
    /// Does nothing; done after `ticks` of `tempo`.
    Wait { tempo: TempoId, ticks: f64 },
}

// how the entries that follow a part are timed
#[derive(Clone, Copy)]
enum Timing {
    /// When the glides started since the last `MarkGlides` are over.
    Glides,
    /// After a wait.
    After { tempo: TempoId, ticks: f64 },
}

pub(super) struct Chain {
    parts: Vec<Option<Lowered>>,
    joins: Vec<Join>,
    // what each part's commands glide and name, for a `thenif` after it
    watched: Vec<Vec<GlideRef>>,
    // how many of each part's statements were filed (`Out::filed`)
    filed: Vec<u64>,
}

impl Chain {
    /// `watched` is each part's `watch_list`, cut to what was there once the
    /// part was lowered.
    pub(super) fn new(
        parts: Vec<Lowered>,
        joins: Vec<Join>,
        watched: Vec<Vec<GlideRef>>,
        filed: Vec<u64>,
    ) -> Self {
        Chain {
            parts: parts.into_iter().map(Some).collect(),
            joins,
            watched,
            filed,
        }
    }

    /// A `Schedule` of `cmds` (one command or a `Batch`), which are those of
    /// `filed` statements.
    pub(super) fn schedule(when: WhenSpec, mut cmds: Vec<Command>, filed: u64) -> Command {
        let cmd = match cmds.len() {
            1 => cmds.remove(0),
            _ => Command::Batch(BatchArgs { cmds }),
        };
        Command::Schedule(ScheduleArgs {
            when,
            cmd: Box::new(cmd),
            seq_no: filed,
            script: None,
        })
    }

    fn entry(timing: Timing, cmds: Vec<Command>, filed: u64) -> Command {
        let when = match timing {
            Timing::Glides => WhenSpec::AfterGlides { watch: None },
            Timing::After { tempo, ticks } => WhenSpec::After { tempo, ticks },
        };
        Self::schedule(when, cmds, filed)
    }

    /// The commands that carry out part `i` and everything after it, at the
    /// moment part `i` begins, and how many filed statements are in them, not
    /// in an entry.
    pub(super) fn run(&mut self, i: usize) -> (Vec<Command>, u64) {
        let more = i + 1 < self.parts.len();
        match self.parts[i].take() {
            Some(Lowered::Stmts(each)) => {
                let mut out = Vec::new();
                if more {
                    out.push(Command::MarkGlides(
                        crate::audio_processing::commands::MarkGlidesArgs {},
                    ));
                }
                out.extend(each.into_iter().flat_map(|(cmds, _)| cmds));
                if more {
                    out.extend(self.follow(i + 1, Timing::Glides));
                }
                (out, self.filed[i])
            }
            Some(Lowered::Wait { tempo, ticks }) if more => {
                (self.follow(i + 1, Timing::After { tempo, ticks }), 0)
            }
            _ => (Vec::new(), 0),
        }
    }

    // the entries that start part `i` (`i > 0`) and all that follows, when
    // `timing` says
    fn follow(&mut self, i: usize, timing: Timing) -> Vec<Command> {
        let join = self.joins[i - 1];
        let more = i + 1 < self.parts.len();
        // `thenif` after a wait always succeeds: there is nothing to fail
        let checked = matches!(join, Join::ThenIf(_)) && matches!(timing, Timing::Glides);
        // one entry for all the rest: a `thenif`, or a wait, which holds
        // nothing but what follows it
        if checked || matches!(self.parts[i], Some(Lowered::Wait { .. })) {
            let (body, own) = self.run(i);
            if body.is_empty() {
                return body;
            }
            if !checked {
                return vec![Self::entry(timing, body, own)];
            }
            let watch: Vec<GlideWatch> = self.watched[i - 1]
                .iter()
                .map(|&glide| GlideWatch {
                    glide,
                    generation: 0,
                })
                .collect();
            let watch = (!watch.is_empty()).then(|| watch.into_boxed_slice());
            return vec![Self::schedule(WhenSpec::AfterGlides { watch }, body, own)];
        }
        let Some(Lowered::Stmts(each)) = self.parts[i].take() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        if more {
            out.push(Self::entry(
                timing,
                vec![Command::MarkGlides(
                    crate::audio_processing::commands::MarkGlidesArgs {},
                )],
                0,
            ));
        }
        for (cmds, filed) in each.into_iter().filter(|(c, _)| !c.is_empty()) {
            out.push(Self::entry(timing, cmds, filed));
        }
        if more {
            let rest = self.follow(i + 1, Timing::Glides);
            if !rest.is_empty() {
                out.push(Self::entry(timing, rest, 0));
            }
        }
        out
    }
}

/// What a `thenif` after `cmds` checks: the glides they start, then every
/// object they name that no glide covers. `waits` is that `cmds` run later than
/// the line does. The caller takes out what they removed; a voice or group
/// whose removal waits is taken out once the mirror has numbered the entry
/// (`note_entry`), which knows what goes with it.
pub(super) fn watch_list<'a>(
    cmds: impl Iterator<Item = &'a Command>,
    waits: bool,
) -> Vec<GlideRef> {
    let mut refs = Vec::new();
    let mut named = Vec::new();
    let mut random = Vec::new();
    let mut clocks = Vec::new();
    for cmd in cmds {
        glide_refs(cmd, &mut refs);
        match waits {
            true => visit_ids(cmd, &mut |id| named.push(id)),
            false => watched_ids(cmd, &mut named),
        }
        random_ids(cmd, &mut random);
        acted_clocks(cmd, &mut clocks);
    }
    // a clock that is only read isn't watched: its reader is, and a clock in
    // use can't be removed (E407)
    named.retain(|id| match id {
        AnyId::Tempo(t) => clocks.contains(t),
        _ => true,
    });
    let mut covered = random;
    for &g in &refs {
        glide_ids(g, &mut |id| covered.push(id));
    }
    for id in named {
        if !covered.contains(&id) {
            covered.push(id);
            refs.push(GlideRef::Object(id));
        }
    }
    refs
}

// what `cmd`, run as the line is typed, needs: of a voice leaving a group, the
// voice only, since the group may go once it has left. A leave that waits is
// dropped if its group goes first, so there the group is watched too
fn watched_ids(cmd: &Command, out: &mut Vec<AnyId>) {
    match cmd {
        Command::GroupEdit(GroupEditArgs {
            op: GroupOp::Leave { voice, .. },
            ..
        }) => out.push(AnyId::Voice(*voice)),
        Command::Batch(a) => a.cmds.iter().for_each(|c| watched_ids(c, out)),
        _ => visit_ids(cmd, &mut |id| out.push(id)),
    }
}

// the IDs of random values' own processes: a later set ends one, which isn't
// a failure of the line that made it
fn random_ids(cmd: &Command, out: &mut Vec<AnyId>) {
    match cmd {
        Command::Rnd(a) => out.push(AnyId::Proc(a.proc)),
        Command::RndEdit(a) => out.push(AnyId::Proc(a.id)),
        Command::RndDraw(a) => out.push(AnyId::Proc(a.id)),
        Command::Batch(a) => a.cmds.iter().for_each(|c| random_ids(c, out)),
        _ => {}
    }
}

// the clocks a command acts on themselves (makes, sets, starts, stops,
// frees) or moves something onto: nothing else in the watch goes missing when
// such a move is dropped
fn acted_clocks(cmd: &Command, out: &mut Vec<TempoId>) {
    let target = match cmd {
        Command::Tc(a) => return out.push(a.tempo.id),
        Command::TempoSet(a) => return out.push(a.id),
        Command::TempoFree(a) => return out.push(a.id),
        Command::TempoAssign(a) => {
            if let TempoUse::Shared(t) = a.tempo {
                out.push(t);
            }
            return;
        }
        Command::Start(a) => a.target,
        Command::Pause(a) => a.target,
        Command::Resume(a) => a.target,
        Command::Stop(a) => a.target,
        Command::Cut(a) => a.target,
        Command::Batch(a) => return a.cmds.iter().for_each(|c| acted_clocks(c, out)),
        _ => return,
    };
    if let Target::Tempo(t) = target {
        out.push(t);
    }
}
