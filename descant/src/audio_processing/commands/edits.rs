//! What a statement that waits will change (REQ-161).
//!
//! The mirror holds what the engine has run. A waiting statement is lowered
//! against its plan (`EngineState::lay_plans`): the mirror with what the lines
//! before it will change laid over it. What the statement changes in the plan
//! is kept in its record as `Edit`s, the object before and after, and the
//! mirror goes back to what plays. The edits go in when the line has run, field
//! by field, and never if it is dropped.
//!
//! Every field of a record is one of three things, listed once below:
//! - `values`: what an edit carries (a gain, a tuning).
//! - `places`: a group, a clock, whether it runs. The plan carries them, but
//!   the engine works them out when the line runs, and so does the mirror
//!   (`places.rs`).
//! - `keeps`: what follows the commands that were sent, not what plays, and the
//!   lists that hold what a waiting line makes. Only the lowering changes them.

use super::follow::{ClockOf, Follow, forget};
use std::sync::Arc;

use super::lang::Span;
use super::lang::ast::Ident;
use super::lang::vars::{VarValue, Vars};
use super::procs::lfo::LfoRepr;
use super::procs::packet::PacketRepr;
use super::procs::rnd::RndRepr;
use super::recipes::{Recipe, RecipeEdit, RecipeOf, RecipePart};
use super::reprs::{EngineState, Limbo, StageRec, WaitingLine};
use super::vis::VisOp;
use super::{
    EnvRepr, FxOwner, FxRepr, GroupRepr, ProcRepr, SeqRepr, TempoRepr, TuningRepr, VoiceId,
    VoiceRepr, WaveRepr,
};
use crate::audio_processing::processes::env::EnvShape;
use crate::audio_processing::processes::lfo::LfoDraws;

use super::procs::env::EnvText;

/// A record whose changes can be told apart and carried over.
pub(crate) trait Fields {
    /// Whether an edit from `old` to `new` changes anything.
    fn differs(old: &Self, new: &Self) -> bool;
    /// Gives `self` every value that differs between `old` and `new`.
    fn merge(&mut self, old: &Self, new: &Self);
    /// The same for the places.
    fn merge_places(&mut self, old: &Self, new: &Self);
    /// `self` with the values and places of `now`.
    fn restore(&mut self, now: &Self);
}

/// Writes `Fields` for a struct. Each field is named once; one that is
/// missing doesn't compile.
macro_rules! fields {
    ($ty:ident {
        values: [$($v:ident),* $(,)?],
        nested: [$($n:ident),* $(,)?],
        places: [$($p:ident),* $(,)?],
        keeps: [$($k:ident),* $(,)?] $(,)?
    }) => {
        impl Fields for $ty {
            fn differs(old: &Self, new: &Self) -> bool {
                let $ty { $($v: _,)* $($n: _,)* $($p: _,)* $($k: _,)* } = old;
                false
                    $(|| old.$v != new.$v)*
                    $(|| Fields::differs(&old.$n, &new.$n))*
                    $(|| old.$p != new.$p)*
            }
            #[allow(unused_variables)]
            fn merge(&mut self, old: &Self, new: &Self) {
                $(if old.$v != new.$v {
                    self.$v = new.$v.clone();
                })*
                $(self.$n.merge(&old.$n, &new.$n);)*
            }
            #[allow(unused_variables)]
            fn merge_places(&mut self, old: &Self, new: &Self) {
                $(if old.$p != new.$p {
                    self.$p = new.$p.clone();
                })*
                $(self.$n.merge_places(&old.$n, &new.$n);)*
            }
            fn restore(&mut self, now: &Self) {
                $(self.$v = now.$v.clone();)*
                $(self.$n.restore(&now.$n);)*
                $(self.$p = now.$p.clone();)*
            }
        }
    };
}

fields!(VoiceRepr {
    values: [
        source,
        period,
        loop_mode,
        slices,
        choir,
        choir_mode,
        shift,
        resample,
        window,
        bounce,
        tuning,
        // (changes only with the `SetShifters` of a voice that isn't made yet)
        muted,
        shifters_built,
    ],
    nested: [params],
    places: [group, own, follow, tempo, link, active],
    // (a name changes only when a line that ran makes two alike)
    keeps: [id, name, procs, fx, fx_cap, waves],
});

fields!(GroupRepr {
    values: [period, gain, tuning, muted, off],
    nested: [],
    places: [parent, own, follow, tempo, link, active],
    keeps: [id, name, members, member_names, procs, fx, fx_cap],
});

fields!(TempoRepr {
    values: [unit, interval],
    nested: [],
    places: [owner, run],
    keeps: [id],
});

fields!(ProcRepr {
    values: [packet],
    nested: [seq, lfo, env],
    places: [tempo, link, enabled],
    keeps: [id, name, owner],
});

fields!(LfoRepr {
    values: [
        shape,
        target,
        target_text,
        depth,
        offset,
        phase,
        seed,
        rate,
        freq_text,
        depth_text,
        offset_text,
    ],
    nested: [draws],
    places: [paused, stopped],
    keeps: [],
});

fields!(LfoDraws {
    values: [depth, offset, freq],
    nested: [],
    places: [],
    keeps: [],
});

fields!(EnvRepr {
    values: [target, target_text, seed, live_rng],
    nested: [shape, text],
    places: [paused, stopped],
    keeps: [],
});

fields!(EnvShape {
    values: [attack, decay, sustain, hold, release, depth, curve],
    nested: [],
    places: [],
    keeps: [],
});

fields!(EnvText {
    values: [attack, decay, sustain, hold, release, depth],
    nested: [],
    places: [],
    keeps: [],
});

// by hand: a delay's time and its unit are two parameters and one value
impl Fields for FxRepr {
    fn differs(old: &Self, new: &Self) -> bool {
        let FxRepr {
            bypass,
            sidechain,
            tap_pre,
            space,
            params,
            name: _,
            id: _,
            kind: _,
            held: _,
            held_unknown: _,
        } = old;
        *bypass != new.bypass
            || *sidechain != new.sidechain
            || *tap_pre != new.tap_pre
            || *space != new.space
            || *params != new.params
    }
    fn merge(&mut self, old: &Self, new: &Self) {
        if old.bypass != new.bypass {
            self.bypass = new.bypass;
        }
        if old.sidechain != new.sidechain {
            self.sidechain = new.sidechain;
        }
        if old.tap_pre != new.tap_pre {
            self.tap_pre = new.tap_pre;
        }
        if old.space != new.space {
            self.space.clone_from(&new.space);
        }
        self.params.merge(&old.params, &new.params);
        self.merge_time(old, new);
    }
    fn merge_places(&mut self, _: &Self, _: &Self) {}
    fn restore(&mut self, now: &Self) {
        self.bypass = now.bypass;
        self.sidechain = now.sidechain;
        self.tap_pre = now.tap_pre;
        self.space.clone_from(&now.space);
        self.params = now.params;
    }
}

fields!(WaveRepr {
    values: [
        shape, retrig, fm, ratio_text, out, ratio_mode, bypass, from, slices, frames
    ],
    nested: [params],
    places: [],
    keeps: [name, id],
});

fields!(RndRepr {
    values: [target, param, text, by],
    nested: [],
    places: [tempo],
    keeps: [id, owner],
});

fields!(TuningRepr {
    values: [source, period, root],
    nested: [],
    places: [],
    keeps: [id, name],
});

fields!(PacketRepr {
    values: [recv],
    nested: [],
    places: [],
    keeps: [id, name, owner, seqs],
});

// a list of settings: each on its own
impl<const N: usize> Fields for [f32; N] {
    fn differs(old: &Self, new: &Self) -> bool {
        old != new
    }
    fn merge(&mut self, old: &Self, new: &Self) {
        for (i, v) in self.iter_mut().enumerate() {
            if old[i] != new[i] {
                *v = new[i];
            }
        }
    }
    fn merge_places(&mut self, _: &Self, _: &Self) {}
    fn restore(&mut self, now: &Self) {
        *self = *now;
    }
}

// the lfo or env part of a process, which never comes or goes
impl<T: Fields + Clone> Fields for Option<T> {
    fn differs(old: &Self, new: &Self) -> bool {
        match (old, new) {
            (Some(old), Some(new)) => T::differs(old, new),
            _ => false,
        }
    }
    fn merge(&mut self, old: &Self, new: &Self) {
        if let (Some(me), Some(old), Some(new)) = (self, old, new) {
            me.merge(old, new);
        }
    }
    fn merge_places(&mut self, old: &Self, new: &Self) {
        if let (Some(me), Some(old), Some(new)) = (self, old, new) {
            me.merge_places(old, new);
        }
    }
    fn restore(&mut self, now: &Self) {
        self.clone_from(now);
    }
}

// by hand: a step without a chance or feel of its own shows the seq-wide one,
// so a change of that alone is no change of the steps
impl Fields for SeqRepr {
    fn differs(old: &Self, new: &Self) -> bool {
        old != new
    }
    fn merge(&mut self, old: &Self, new: &Self) {
        let SeqRepr {
            steps,
            period,
            explicit_period,
            seed,
            feel,
            recv,
            r#gen,
            slots,
        } = new;
        let plain = |s: &SeqRepr| {
            let mut s = s.clone();
            s.feel = [0.0; 3];
            s.follow_feel();
            s.steps
        };
        if plain(old) != plain(new) {
            self.steps.clone_from(steps);
        }
        if old.period != *period {
            self.period = *period;
        }
        if old.explicit_period != *explicit_period {
            self.explicit_period = *explicit_period;
        }
        if old.seed != *seed {
            self.seed = *seed;
        }
        if old.recv != *recv {
            self.recv.clone_from(recv);
        }
        if old.r#gen != *r#gen {
            self.r#gen = *r#gen;
        }
        if old.slots != *slots {
            self.slots.clone_from(slots);
        }
        self.feel.merge(&old.feel, feel);
        self.follow_feel();
    }
    fn merge_places(&mut self, _: &Self, _: &Self) {}
    fn restore(&mut self, now: &Self) {
        self.clone_from(now);
    }
}

/// An object before and after a statement that waits.
#[derive(Clone)]
pub(crate) enum Edit {
    Voice(Box<[VoiceRepr; 2]>),
    Group(Box<[GroupRepr; 2]>),
    Tempo([TempoRepr; 2]),
    Proc(Box<[ProcRepr; 2]>),
    Rnd(Box<[RndRepr; 2]>),
    Tuning(Box<[TuningRepr; 2]>),
    Packet(Box<[PacketRepr; 2]>),
    Fx(FxOwner, Box<[FxRepr; 2]>),
    Wave(VoiceId, Box<[WaveRepr; 2]>),
    Vis(VisOp),
    Recipe(Box<RecipeEdit>),
    Side(Side),
}

/// What a statement does besides changing objects. The processor does it
/// (`settle_sides`): at once, or when the line has run.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Side {
    /// A variable has a new value, by the recipe it had then.
    Var(String, String, VarValue),
    /// A `let` in a line that waits, for a variable that is rolled.
    Let(String, VarValue, Option<String>),
    /// The timer with this mark slot started.
    TimerStart(u8),
    TimerStop(u8),
    /// A `state` in a line that waits: of what, and the file with where it was
    /// asked for, and the variables the line had. Its session is the next of
    /// `EngineState::shots`.
    State(
        Option<Vec<Ident>>,
        Option<(std::path::PathBuf, Span)>,
        Box<Vars>,
    ),
}

/// The edits of a statement; the mirror is copied often, they hardly ever
/// change (`forget_clock`).
#[derive(Clone, Default)]
pub(crate) struct Edits(Arc<Vec<Edit>>);

impl std::fmt::Debug for Edits {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Edits({})", self.0.len())
    }
}

impl PartialEq for Edits {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Edits {
    pub(crate) fn iter(&self) -> std::slice::Iter<'_, Edit> {
        self.0.iter()
    }

    /// What the statement gives as own clocks and `follow=`: `gone` is `now`
    /// instead, or nothing.
    pub(crate) fn forget_clock(&mut self, gone: ClockOf, now: Option<ClockOf>) {
        let names = |own: Option<ClockOf>, follow: Follow| {
            own == Some(gone) || follow == Follow::Named(gone)
        };
        let any = self.iter().any(|e| match e {
            Edit::Voice(p) => p.iter().any(|r| names(r.own, r.follow)),
            Edit::Group(p) => p.iter().any(|r| names(r.own, r.follow)),
            _ => false,
        });
        if !any {
            return;
        }
        for e in Arc::make_mut(&mut self.0) {
            match e {
                Edit::Voice(p) => {
                    (p.iter_mut()).for_each(|r| forget(&mut r.own, &mut r.follow, gone, now));
                }
                Edit::Group(p) => {
                    (p.iter_mut()).for_each(|r| forget(&mut r.own, &mut r.follow, gone, now));
                }
                _ => {}
            }
        }
    }

    /// With what the statement did to vis objects, and besides.
    pub(crate) fn and(mut self, ops: Vec<VisOp>, sides: Vec<Side>) -> Edits {
        if let Some(list) = Arc::get_mut(&mut self.0) {
            list.extend(ops.into_iter().map(Edit::Vis));
            list.extend(sides.into_iter().map(Edit::Side));
        }
        self
    }

    pub(crate) fn sides(&self) -> impl Iterator<Item = &Side> {
        self.iter().filter_map(|e| match e {
            Edit::Side(s) => Some(s),
            _ => None,
        })
    }

    pub(crate) fn vis_ops(&self) -> impl Iterator<Item = &VisOp> {
        self.iter().filter_map(|e| match e {
            Edit::Vis(op) => Some(op),
            _ => None,
        })
    }
}

fn pair<T: Fields + Clone>(old: Option<&T>, new: &T) -> Option<[T; 2]> {
    let old = old?;
    T::differs(old, new).then(|| [old.clone(), new.clone()])
}

fn fx_edits(owner: FxOwner, old: &[FxRepr], new: &[FxRepr], out: &mut Vec<Edit>) {
    for f in new {
        let was = old.iter().find(|o| o.id == f.id);
        out.extend(pair(was, f).map(|p| Edit::Fx(owner, Box::new(p))));
    }
}

fn restore_fx(list: &mut [FxRepr], now: &[FxRepr]) {
    for f in list {
        if let Some(n) = now.iter().find(|n| n.id == f.id) {
            f.restore(n);
        }
    }
}

impl EngineState {
    /// What differs from `old`, among the objects that are in both.
    pub(crate) fn edits_since(&self, old: &EngineState) -> Edits {
        let mut out = Vec::new();
        for (id, r) in &self.voices {
            let was = old.voices.get(id);
            out.extend(pair(was, r).map(|p| Edit::Voice(Box::new(p))));
            let Some(was) = was else {
                continue;
            };
            fx_edits(FxOwner::Voice(*id), &was.fx, &r.fx, &mut out);
            for w in &r.waves {
                let was = was.waves.iter().find(|o| o.id == w.id);
                out.extend(pair(was, w).map(|p| Edit::Wave(*id, Box::new(p))));
            }
        }
        for (id, r) in &self.groups {
            let was = old.groups.get(id);
            out.extend(pair(was, r).map(|p| Edit::Group(Box::new(p))));
            if let Some(was) = was {
                fx_edits(FxOwner::Group(*id), &was.fx, &r.fx, &mut out);
            }
        }
        for (id, r) in &self.tempos {
            out.extend(pair(old.tempos.get(id), r).map(Edit::Tempo));
        }
        for (id, r) in &self.procs {
            out.extend(pair(old.procs.get(id), r).map(|p| Edit::Proc(Box::new(p))));
        }
        for (id, r) in &self.rnds {
            out.extend(pair(old.rnds.get(id), r).map(|p| Edit::Rnd(Box::new(p))));
        }
        for (id, r) in &self.tunings {
            out.extend(pair(old.tunings.get(id), r).map(|p| Edit::Tuning(Box::new(p))));
        }
        for (id, r) in &self.packets {
            out.extend(pair(old.packets.get(id), r).map(|p| Edit::Packet(Box::new(p))));
        }
        let recipes = self.recipe_edits(old).into_iter();
        out.extend(recipes.map(|r| Edit::Recipe(Box::new(r))));
        Edits(Arc::new(out))
    }

    /// Gives the mirror the values `edits` changed, where the object is still
    /// there.
    pub(crate) fn merge_values(&mut self, edits: &Edits) {
        for e in edits.iter() {
            match e {
                Edit::Voice(p) => put(self.voices.get_mut(&p[1].id), p),
                Edit::Group(p) => put(self.groups.get_mut(&p[1].id), p),
                Edit::Tempo(p) => put(self.tempos.get_mut(&p[1].id), p),
                Edit::Proc(p) => put(self.procs.get_mut(&p[1].id), p),
                Edit::Rnd(p) => put(self.rnds.get_mut(&p[1].id), p),
                Edit::Tuning(p) => put(self.tunings.get_mut(&p[1].id), p),
                Edit::Packet(p) => put(self.packets.get_mut(&p[1].id), p),
                Edit::Vis(op) => self.vis_apply(op),
                Edit::Recipe(r) => self.merge_recipe(r),
                Edit::Side(s) => {
                    if matches!(s, Side::State(..)) {
                        let now = self.clone();
                        self.shots.push(now);
                    }
                    self.sides.push(s.clone());
                }
                Edit::Fx(owner, p) => {
                    let list = self.fx_list_mut(*owner).map(|(list, _)| list);
                    put(list.and_then(|l| l.iter_mut().find(|f| f.id == p[1].id)), p);
                }
                Edit::Wave(v, p) => {
                    let voice = self.voices.get_mut(v);
                    put(
                        voice.and_then(|r| r.waves.iter_mut().find(|w| w.id == p[1].id)),
                        p,
                    );
                }
            }
        }
    }

    fn merge_recipe(&mut self, r: &RecipeEdit) {
        // a `reroll` that waited drew by the recipe there was then: one that was
        // written since stays, and so does its absence
        if let Some(new) = r.2.as_ref().filter(|new| new.again) {
            let now = self.recipes.get(r.0, r.1).cloned();
            if let Some(now) =
                now.filter(|now| !now.text.contains(" every ") || now.text == new.text)
            {
                let text = now.text;
                self.recipes.set(
                    r.0,
                    r.1,
                    Some(Recipe {
                        text,
                        ..new.clone()
                    }),
                );
            }
            return;
        }
        self.recipes.set(r.0, r.1, r.2.clone());
    }

    /// Does `side`, and keeps it if the statement waits.
    pub(crate) fn side_do(&mut self, side: Side) {
        self.sides.push(side.clone());
        if self.staging {
            self.side_log.push(side);
        }
    }

    /// What lines that ran, and then those that wait, do besides.
    pub(crate) fn planned_sides(&self) -> impl Iterator<Item = &Side> {
        let waits = self.plans().flat_map(|r| r.edits.sides());
        self.sides.iter().chain(waits)
    }

    /// The entries that will change this value when a `reroll`'s glide ends.
    pub(crate) fn late_entries(&self, id: RecipeOf, part: RecipePart) -> Vec<u64> {
        let sets = |e: &Edit| matches!(e, Edit::Recipe(r) if r.0 == id && r.1 == part);
        let late = |r: &StageRec| r.late && r.edits.iter().any(sets);
        let lines = self.waiting.iter();
        let lines = lines.filter(|w| w.staged.iter().any(late));
        lines.map(|w| w.seq_no).collect()
    }

    // A line that ran set values which a `reroll` typed after it would change
    // when its glide ends: they are set now.
    pub(crate) fn settle_late(&mut self, rec: &StageRec) {
        for e in rec.edits.iter() {
            if let Edit::Recipe(r) = e {
                for seq in self.late_entries(r.0, r.1) {
                    let line = self.waiting.iter().find(|w| w.seq_no == seq);
                    let parent = line.and_then(|w| w.parent);
                    // (one that isn't there yet comes later)
                    if !parent.is_some_and(|p| self.is_waiting(p)) {
                        self.unschedule.push(seq);
                    }
                }
            }
        }
    }

    /// Whether all that waits is a timer's, or the end of a `reroll`'s glide.
    pub(crate) fn only_rerolls_wait(&self) -> bool {
        let late = |w: &WaitingLine| !w.staged.is_empty() && w.staged.iter().all(|r| r.late);
        self.waiting.iter().all(|w| w.timer || late(w))
    }

    /// Takes away what other lines will do, for a timer's round: it is drawn from
    /// what is there. `show_plans` brings it back.
    pub(crate) fn hide_plans(&mut self) -> (Vec<WaitingLine>, Vec<Limbo>, Vec<StageRec>) {
        let waiting = std::mem::take(&mut self.waiting);
        let limbo = std::mem::take(&mut self.limbo);
        let log = std::mem::take(&mut self.stage_log);
        self.rebuild_names(None);
        (waiting, limbo, log)
    }

    pub(crate) fn show_plans(
        &mut self,
        waiting: Vec<WaitingLine>,
        limbo: Vec<Limbo>,
        log: Vec<StageRec>,
    ) {
        self.waiting = waiting;
        self.limbo = limbo;
        self.stage_log.splice(0..0, log);
        self.rebuild_names(None);
    }

    /// The records of the statements that wait, as they were typed.
    pub(crate) fn plans(&self) -> impl DoubleEndedIterator<Item = &StageRec> {
        let filed = self.waiting.iter().flat_map(|w| &w.staged);
        filed.chain(self.stage_log.iter())
    }

    /// Makes the mirror what it will be once the lines that wait have run in
    /// the order they were typed.
    pub(crate) fn lay_plans(&mut self) {
        self.lay_plans_and(|_, _| ());
    }

    /// `lay_plans`, with the shifters each edited voice wants on the way.
    pub(crate) fn lay_plans_with_shapes(&mut self) -> Vec<(VoiceId, (usize, usize, usize))> {
        let mut seen = Vec::new();
        self.lay_plans_and(|es, edits| {
            for e in edits.iter() {
                if let Edit::Voice(p) = e {
                    let shape = es.shifters_shape(p[1].id);
                    seen.extend(shape.map(|s| (p[1].id, s)));
                }
            }
        });
        seen
    }

    fn lay_plans_and(&mut self, mut each: impl FnMut(&Self, &Edits)) {
        let plans: Vec<Edits> = self.plans().map(|r| r.edits.clone()).collect();
        for edits in &plans {
            self.merge_values(edits);
            self.lay_places(edits);
            each(self, edits);
        }
        if !plans.is_empty() {
            self.rebuild_names(None);
        }
    }

    /// Takes the plans off again: every object that was in `now` has the
    /// values and the place it had there.
    pub(crate) fn lift_plans(&mut self, now: &EngineState) {
        for (id, r) in &mut self.voices {
            let Some(n) = now.voices.get(id) else {
                continue;
            };
            r.restore(n);
            restore_fx(&mut r.fx, &n.fx);
            for w in &mut r.waves {
                if let Some(n) = n.waves.iter().find(|n| n.id == w.id) {
                    w.restore(n);
                }
            }
        }
        for (id, r) in &mut self.groups {
            let Some(n) = now.groups.get(id) else {
                continue;
            };
            r.restore(n);
            restore_fx(&mut r.fx, &n.fx);
            // its members now, then the ones this statement made
            r.members.retain(|m| !now.voices.contains_key(m));
            r.members.splice(0..0, n.members.iter().copied());
        }
        restore_all(&mut self.tempos, &now.tempos);
        restore_all(&mut self.procs, &now.procs);
        restore_all(&mut self.rnds, &now.rnds);
        restore_all(&mut self.tunings, &now.tunings);
        restore_all(&mut self.packets, &now.packets);
        self.recipes = now.recipes.clone();
        self.sides.clone_from(&now.sides);
        self.lift_vis(now);
        self.rebuild_names(None);
    }
}

fn put<T: Fields>(at: Option<&mut T>, p: &[T; 2]) {
    if let Some(r) = at {
        r.merge(&p[0], &p[1]);
    }
}

fn restore_all<K: Ord, T: Fields>(
    map: &mut std::collections::BTreeMap<K, T>,
    now: &std::collections::BTreeMap<K, T>,
) {
    for (id, r) in map {
        if let Some(n) = now.get(id) {
            r.restore(n);
        }
    }
}
