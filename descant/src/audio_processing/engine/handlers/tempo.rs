//! Tempo commands (TMP). `retime_tempo`, `free_tempo` and `assign_tempo` run
//! on the audio thread: the tempo arena is preallocated and a `Tempo` is plain
//! data, so none of them allocates, frees or locks.

use crate::audio_processing::commands::*;
use crate::audio_processing::engine::arena::Arena;
use crate::audio_processing::engine::process::ProcSlot;
use crate::audio_processing::engine::{
    Conductor, Group, Tempo, Voice, group_running, voice_running,
};

impl Conductor {
    pub(crate) fn tempo_context(&mut self, args: TcArgs) {
        self.add_tempo(args.tempo, TempoOwner::Context);
    }

    /// Changes a tempo's rate, at once or over `frames`; its position carries
    /// on. Lowering has already checked that a glide has a running clock.
    pub(crate) fn retime_tempo(&mut self, args: TempoSetArgs) {
        match self.tempos.get_mut(args.id.index()) {
            Some(tempo) => {
                tempo.glide_gen = tempo.glide_gen.wrapping_add(1);
                if args.frames > 0 {
                    tempo
                        .state
                        .glide(args.unit, args.interval, args.frames, args.curve);
                } else {
                    tempo.state.retime(args.unit, args.interval);
                }
                self.note_glide(args.frames);
            }
            None => debug_assert!(false, "retime of a missing tempo {:?}", args.id),
        }
    }

    /// Drops a tempo nothing uses any more. It is plain data, so it drops in
    /// place instead of leaving as garbage.
    /// One in a line that waited goes only if it is still its owner's and
    /// nothing reads it.
    pub(crate) fn free_tempo(&mut self, args: TempoFreeArgs) {
        if args.waits {
            let owned =
                (self.tempos.get(args.id.index())).is_some_and(|t| t.owner != TempoOwner::Context);
            if owned && !tempo_read(&self.voices, &self.groups, &self.procs, args.id) {
                self.tempos.remove(args.id.index());
            }
            return;
        }
        // (a group that went with a waiting line may have taken it along)
        let _: Option<Tempo> = self.tempos.remove(args.id.index());
    }

    /// Points a voice, a group or a process at a tempo. An `Own` tempo is
    /// created first, owned by the target; if the target is playing, it
    /// starts at once (the owner's start only reaches tempos that exist).
    /// One that was chosen by the group its target is in counts only if it is
    /// there when the line runs.
    pub(crate) fn assign_tempo(&mut self, args: TempoAssignArgs) {
        if let Some((t, place)) = args.placed {
            let now = match t {
                TempoTarget::Voice(v) => self.voices.get(v.index()).map(|v| v.group),
                TempoTarget::Group(g) => self.groups.get(g.index()).map(|g| g.parent),
                TempoTarget::Proc(_) => Some(place),
            };
            // (or it is gone)
            if now != Some(place) {
                self.forget_keeps();
                return;
            }
        }
        let (owner, running) = match args.target {
            TempoTarget::Voice(v) => (
                TempoOwner::Voice(v),
                voice_running(&self.voices, &self.groups, v),
            ),
            TempoTarget::Group(g) => (TempoOwner::Group(g), group_running(&self.groups, g)),
            TempoTarget::Proc(p) => {
                // (a line that waited may just have removed it)
                let Some(slot) = self.procs.get(p.index()) else {
                    return;
                };
                let running = match slot.owner {
                    ProcOwner::Voice(v) => voice_running(&self.voices, &self.groups, v),
                    ProcOwner::Group(g) => group_running(&self.groups, g),
                    ProcOwner::Session => true,
                };
                (TempoOwner::from(slot.owner), running)
            }
        };

        let id = match args.tempo {
            TempoUse::Own(init) => {
                self.add_tempo(init, owner);
                if running && let Some(t) = self.tempos.get_mut(init.id.index()) {
                    t.state.start();
                }
                init.id
            }
            TempoUse::Shared(id) | TempoUse::Owner(id) => id,
        };

        match args.target {
            TempoTarget::Voice(v) => {
                if let Some(voice) = self.voices.get_mut(v.index()) {
                    let group = voice.group.and_then(|g| self.groups.get(g.index()));
                    voice.state.tempo = id;
                    // an explicit clock: no longer adopts its group's, unless
                    // it is the group that moved, with the members on its clock
                    voice.state.adopts = args.adopts;
                    voice.state.clock_of_group = match args.of_group {
                        Some(of) => of,
                        None => {
                            voice.state.clock_of_group && group.is_some_and(|g| g.state.tempo == id)
                        }
                    };
                }
            }
            TempoTarget::Group(g) => {
                if let Some(group) = self.groups.get_mut(g.index()) {
                    let old = std::mem::replace(&mut group.state.tempo, id);
                    if args.waits {
                        self.take_along(g, old, id);
                    }
                }
            }
            TempoTarget::Proc(p) => {
                if let Some(slot) = self.procs.get_mut(p.index()) {
                    slot.tempo = id;
                }
            }
        }
    }
}

impl Conductor {
    // The voices of group `g` that are on its clock `old` because it is, with
    // their processes and its own, go on `new`. The line names those that were
    // there when it was typed; others may have come since.
    fn take_along(&mut self, g: GroupId, old: TempoId, new: TempoId) {
        for (_, slot) in self.procs.iter_mut() {
            let along = match slot.owner {
                ProcOwner::Voice(v) => self.voices.get(v.index()).is_some_and(|v| {
                    v.group == Some(g) && v.state.clock_of_group && v.state.tempo == old
                }),
                ProcOwner::Group(o) => o == g,
                ProcOwner::Session => false,
            };
            if along && slot.tempo == old && !slot.keeps_clock {
                slot.tempo = new;
            }
        }
        for (_, voice) in self.voices.iter_mut() {
            let along = voice.group == Some(g) && voice.state.clock_of_group;
            if along && voice.state.tempo == old {
                voice.state.tempo = new;
            }
        }
        self.forget_keeps();
    }

    // what a line told to keep its clock was told so for that move only
    fn forget_keeps(&mut self) {
        for (_, slot) in self.procs.iter_mut() {
            slot.keeps_clock = false;
        }
    }
}

/// Whether a voice, a group or a process reads tempo `t`.
pub(super) fn tempo_read(
    voices: &Arena<Voice>,
    groups: &Arena<Group>,
    procs: &Arena<ProcSlot>,
    t: TempoId,
) -> bool {
    voices.iter().any(|(_, v)| v.state.tempo == t)
        || groups.iter().any(|(_, g)| g.state.tempo == t)
        || procs.iter().any(|(_, p)| p.tempo == t)
}
