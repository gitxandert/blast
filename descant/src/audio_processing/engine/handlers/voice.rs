//! Voice commands (VOX): load, start, pause, resume, stop, unload, and their settings.
//! Transport on groups and tempos is here too, since `start` & co. take
//! any `Target`.

use crate::audio_processing::commands::*;
use crate::audio_processing::engine::arena::Arena;
use crate::audio_processing::engine::fade::{Fade, fade_frames};
use crate::audio_processing::engine::glide::Curve;
use crate::audio_processing::engine::group::{inward, voices_in, within};
use crate::audio_processing::engine::{
    Conductor, Event, Garbage, Group, ProcSlot, Voice, VoiceParam, group_running, voice_running,
};
use crate::audio_processing::processes::Process;

/// Sets a voice's base value for `param`, at once or as a glide of `frames`.
/// For GRP's group-wide commands too.
pub(crate) fn set_voice_param(
    c: &mut Conductor,
    v: VoiceId,
    param: VoiceParam,
    value: f32,
    frames: u32,
    curve: Curve,
) {
    if let Some(voice) = c.voices.get_mut(v.index()) {
        let used = voice.state.set_param(param, value, frames, curve);
        c.note_glide(used);
    } else {
        debug_assert!(false, "missing voice {v:?}");
    }
}

impl Conductor {
    pub(crate) fn load(&mut self, args: LoadArgs) {
        let tempo = match args.tempo {
            TempoUse::Own(init) => {
                self.add_tempo(init, TempoOwner::Voice(args.voice));
                init.id
            }
            TempoUse::Shared(id) | TempoUse::Owner(id) => id,
        };
        let voice = match args.source {
            LoadSource::Track(id) => {
                let Some(track) = self.tracks.get(id.index()) else {
                    debug_assert!(false, "load of a missing track {id:?}");
                    return;
                };
                Voice::new(track, tempo, args.adopts)
            }
            LoadSource::Buffer(data) => Voice::from_buffer(data, tempo, args.adopts),
            LoadSource::Waves => Voice::from_waves(tempo, args.adopts),
        };
        if let Err(voice) = self.voices.insert(args.voice.index(), voice) {
            debug_assert!(false, "voice slot {:?} taken", args.voice);
            self.retire(Garbage::Voice(voice));
        }
    }

    pub(crate) fn start(&mut self, args: StartArgs) {
        match args.target {
            Target::Voice(v) => self.start_voice(v),
            Target::Group(g) => self.start_group(g),
            Target::Tempo(t) => self.with_tempo(t, |ts| ts.start()),
        }
    }

    pub(crate) fn pause(&mut self, args: PauseArgs) {
        match args.target {
            Target::Voice(v) => {
                if let Some(voice) = self.voice_mut(v) {
                    voice.state.active = false;
                }
            }
            Target::Group(g) => {
                // its voices stay active, but don't run while it's paused
                if let Some(group) = self.groups.get_mut(g.index()) {
                    group.state.active = false;
                }
            }
            Target::Tempo(t) => self.with_tempo(t, |ts| ts.pause()),
        }
    }

    pub(crate) fn resume(&mut self, args: ResumeArgs) {
        match args.target {
            Target::Voice(v) => {
                let Some(voice) = self.voice_mut(v) else {
                    return;
                };
                voice.state.active = true;
                let tempo = voice.state.tempo;
                self.rejoin_grid(v, None);
                self.warn_if_shared_tempo_inactive(tempo, TempoOwner::Voice(v));
            }
            Target::Group(g) => {
                let Some(group) = self.groups.get_mut(g.index()) else {
                    debug_assert!(false, "missing group {g:?}");
                    return;
                };
                group.state.active = true;
                let tempo = group.state.tempo;
                self.rejoin_group(g, g, false);
                self.warn_if_shared_tempo_inactive(tempo, TempoOwner::Group(g));
            }
            Target::Tempo(t) => self.with_tempo(t, |ts| ts.resume()),
        }
    }

    pub(crate) fn stop(&mut self, args: StopArgs) {
        match args.target {
            Target::Voice(v) => self.stop_voice(v),
            Target::Group(g) => self.stop_group(g),
            Target::Tempo(t) => self.with_tempo(t, |ts| ts.stop()),
        }
    }

    /// Silences a voice or group that goes on, or lets it be heard again. The
    /// fade is left out where nothing runs or rings (and where a note starts:
    /// see the render loop), so that no attack gets through.
    pub(crate) fn mute(&mut self, args: MuteArgs) {
        match args.target {
            Target::Voice(v) => {
                let running = voice_running(&self.voices, &self.groups, v);
                if let Some(voice) = self.voices.get_mut(v.index()) {
                    voice.mute.set(args.on, running || voice.fx.rings());
                }
            }
            Target::Group(g) => {
                let rings = |m: VoiceId| (self.voices.get(m.index())).is_some_and(|v| v.fx.rings());
                let heard = group_running(&self.groups, g)
                    || inward(&self.groups, g).any(|x| x.fx.rings())
                    || voices_in(&self.groups, g).any(rings);
                if let Some(group) = self.groups.get_mut(g.index()) {
                    group.mute.set(args.on, heard);
                }
            }
            Target::Tempo(t) => debug_assert!(false, "mute of a clock {t:?}"),
        }
    }

    /// The part of `cut` that `stop` doesn't do: what was last heard fades
    /// out, and the echoes go.
    pub(crate) fn cut(&mut self, args: CutArgs) {
        match args.target {
            Target::Voice(v) => self.cut_voice(v),
            Target::Group(g) => self.cut_group(g),
            Target::Tempo(t) => debug_assert!(false, "cut of a clock {t:?}"),
        }
    }

    fn cut_voice(&mut self, v: VoiceId) {
        let Some(voice) = self.voices.get_mut(v.index()) else {
            debug_assert!(false, "missing voice {v:?}");
            return;
        };
        let last = std::mem::take(&mut voice.last);
        voice.fx.clear_lines();
        let dest = self.fade_of(voice_group(&self.voices, v));
        self.fades[dest].add(&last, fade_frames());
    }

    // the group's own last frame counts, not that of what is in it
    fn cut_group(&mut self, g: GroupId) {
        let Some(group) = self.groups.get_mut(g.index()) else {
            debug_assert!(false, "missing group {g:?}");
            return;
        };
        let last = std::mem::take(&mut group.last);
        let around = group.parent;
        let out = self.fade_of(around);
        for m in voices_in(&self.groups, g) {
            if let Some(voice) = self.voices.get_mut(m.index()) {
                voice.last = Default::default();
                voice.fx.clear_lines();
            }
        }
        for i in 0..self.groups.capacity() {
            if within(&self.groups, Some(GroupId(i as u32)), g)
                && let Some(group) = self.groups.get_mut(i)
            {
                group.last = Default::default();
                group.fx.clear_lines();
                self.fades[i] = Fade::default();
            }
        }
        self.fades[out].add(&last, fade_frames());
    }

    pub(crate) fn unload(&mut self, args: UnloadArgs) {
        self.remove_voice(args.voice);
    }

    /// Sets a voice's base value for one parameter (clamped), at once or as a
    /// glide of `frames`.
    pub(crate) fn set_param(&mut self, args: SetParamArgs) {
        set_voice_param(
            self,
            args.voice,
            args.param,
            args.value,
            args.frames,
            args.curve,
        );
    }

    /// Sets a voice's loop mode or slice count.
    pub(crate) fn set_mode(&mut self, args: SetModeArgs) {
        let Some(voice) = self.voice_mut(args.voice) else {
            return;
        };
        match args.mode {
            VoiceMode::Loop(mode) => voice.state.set_loop_mode(mode),
            VoiceMode::Slices(n) => voice.state.set_slices(n),
            VoiceMode::Choir(n) => voice.set_choir(n),
            VoiceMode::ChoirMode(m) => voice.state.set_choir_mode(m),
            VoiceMode::Shift(m) => voice.set_shift_mode(m),
            VoiceMode::Resample(m) => voice.state.set_resample(m),
            VoiceMode::Bounce(n) => voice.state.set_bounce(n),
        }
    }

    /// Gives a voice its shifters (REQ-099). The old set leaves through the
    /// garbage queue, since dropping it frees memory. A voice that isn't
    /// there (the mirror prevents that) hands the new set straight back.
    pub(crate) fn set_shifters(&mut self, args: SetShiftersArgs) {
        let Some(voice) = self.voices.get_mut(args.voice.index()) else {
            debug_assert!(false, "shifters for a missing voice {:?}", args.voice);
            self.retire(Garbage::Shifters(args.shifters));
            return;
        };
        if let Some(old) = voice.set_shifters(args.shifters) {
            self.retire(Garbage::Shifters(old));
        }
    }

    /// Points a voice at another track. The old samples leave through the
    /// garbage queue: this may hold the last reference.
    pub(crate) fn set_track(&mut self, args: SetTrackArgs) {
        let Some(track) = self.tracks.get(args.track.index()) else {
            debug_assert!(false, "set_track to a missing track {:?}", args.track);
            return;
        };
        let Some(voice) = self.voices.get_mut(args.voice.index()) else {
            debug_assert!(false, "missing voice {:?}", args.voice);
            return;
        };
        let old = voice.swap_track(track);
        self.retire_source(old);
    }

    /// Plays a voice from the top (or parks it, if it has a seq): resets its processes, starts the tempos
    /// it owns (its own and its processes').
    pub(crate) fn start_voice(&mut self, v: VoiceId) {
        // a voice with a seq waits, silent, for the seq's next step, so it
        // comes in on the grid; otherwise it plays at once
        let has_seq = self.sequenced(v);
        let Some(voice) = self.voice_mut(v) else {
            return;
        };
        voice.state.active = true;
        // an effect starts from silence, as the voice does
        voice.fx.reset();
        voice.fx.restart();
        match has_seq {
            true => voice.park(),
            false => voice.hit(),
        }
        let tempo = voice.state.tempo;

        self.reset_procs(ProcOwner::Voice(v));
        if has_seq {
            // a parked voice's first hit is its seq's first step: its envs
            // wait for that instead of firing now and again at the step
            for (_, slot) in self.procs.iter_mut() {
                if slot.owner != ProcOwner::Voice(v) {
                    continue;
                }
                match &mut slot.process {
                    Process::Env(e) => e.wait_for_hit(&self.voices, &self.groups, slot.owner),
                    Process::Rnd(r) => r.wait_for_hit(&self.voices, &self.groups, slot.owner),
                    _ => {}
                }
            }
        }
        self.for_owned_tempos(TempoOwner::Voice(v), |ts| ts.start());
        self.warn_if_shared_tempo_inactive(tempo, TempoOwner::Voice(v));
    }

    /// Stops and rewinds a voice, its processes and the tempos it owns.
    pub(crate) fn stop_voice(&mut self, v: VoiceId) {
        let Some(voice) = self.voice_mut(v) else {
            return;
        };
        voice.state.active = false;
        voice.rewind();

        self.reset_procs(ProcOwner::Voice(v));
        self.for_owned_tempos(TempoOwner::Voice(v), |ts| ts.stop());
    }

    /// Whether a seq will trigger voice `v`: one of its own, its group's, or
    /// any whose receivers name it (or its group), that isn't paused. Such a
    /// voice waits, silent, for the seq's step.
    pub(super) fn sequenced(&self, v: VoiceId) -> bool {
        let group = self.voices.get(v.index()).and_then(|x| x.group);
        self.procs
            .iter()
            .any(|(_, slot)| slot.process.fires() && slot_hits(slot, v, group, &self.groups))
    }

    // a missing ID is a mirror bug
    fn voice_mut(&mut self, v: VoiceId) -> Option<&mut Voice> {
        let voice = self.voices.get_mut(v.index());
        debug_assert!(voice.is_some(), "missing voice {v:?}");
        voice
    }

    fn with_tempo(
        &mut self,
        t: TempoId,
        f: impl FnOnce(&mut crate::audio_processing::dsc_time::dsc_time::TempoState),
    ) {
        match self.tempos.get_mut(t.index()) {
            Some(tempo) => f(&mut tempo.state),
            None => debug_assert!(false, "missing tempo {t:?}"),
        }
    }

    /// Brings a resumed voice's seqs back on the grid: the seqs that read a
    /// tempo which kept ticking while the voice was paused are resynced, and
    /// then the voice is parked, so it waits, silent, for the next step.
    /// Seqs on a tempo that froze with it (the voice's own, and with `resumed`,
    /// the group that goes on, that group's and those of the groups between)
    /// pick up exactly where they left off.
    pub(super) fn rejoin_grid(&mut self, v: VoiceId, resumed: Option<GroupId>) {
        let group = self.voices.get(v.index()).and_then(|x| x.group);
        let groups = &self.groups;
        let frozen = |o: TempoOwner| match o {
            TempoOwner::Voice(x) => x == v,
            TempoOwner::Group(x) => {
                resumed.is_some_and(|r| within(groups, Some(x), r)) && within(groups, group, x)
            }
            TempoOwner::Context => false,
        };
        let mut ticked = false;
        for (_, slot) in self.procs.iter_mut() {
            let own = slot.owner == ProcOwner::Voice(v);
            // its group's seqs (and any that name it) keep firing for the
            // others, so they aren't resynced here; the voice just waits for
            // their next step
            let shared = !own && slot_hits(slot, v, group, groups);
            if !(own || shared) || !slot.process.fires() {
                continue;
            }
            let owner = self.tempos.get(slot.tempo.index()).map(|t| t.owner);
            if owner.is_some_and(frozen) {
                continue;
            }
            if own {
                slot.process.resync();
            }
            ticked = true;
        }
        if ticked && let Some(voice) = self.voices.get_mut(v.index()) {
            voice.park();
        }
    }

    // Group `g`, which is `resumed` or in it, goes on with it: its own seqs on
    // a clock that kept ticking while it was paused are resynced, and its
    // voices wait for the next step; a seq on a clock that froze with it goes
    // on. (`ticked`: a group around it had such a seq.) One that was paused
    // by itself stays so.
    fn rejoin_group(&mut self, g: GroupId, resumed: GroupId, mut ticked: bool) {
        for (_, slot) in self.procs.iter_mut() {
            if slot.owner != ProcOwner::Group(g) || !slot.process.fires() {
                continue;
            }
            let owner = self.tempos.get(slot.tempo.index()).map(|t| t.owner);
            if let Some(TempoOwner::Group(x)) = owner
                && within(&self.groups, Some(g), x)
                && within(&self.groups, Some(x), resumed)
            {
                continue;
            }
            slot.process.resync();
            ticked = true;
        }
        // by index, since rejoin_grid needs the whole Conductor
        let mut i = 0;
        while let Some(&m) = (self.groups.get(g.index())).and_then(|x| x.members.get(i)) {
            self.rejoin_grid(m, Some(resumed));
            if ticked && let Some(voice) = self.voices.get_mut(m.index()) {
                voice.park();
            }
            i += 1;
        }
        for i in 0..self.groups.capacity() {
            if (self.groups.get(i)).is_some_and(|x| x.parent == Some(g) && x.state.active) {
                self.rejoin_group(GroupId(i as u32), resumed, ticked);
            }
        }
    }

    pub(super) fn reset_procs(&mut self, owner: ProcOwner) {
        for (_, slot) in self.procs.iter_mut() {
            if slot.owner == owner {
                slot.process.reset();
            }
        }
    }

    pub(super) fn for_owned_tempos(
        &mut self,
        owner: TempoOwner,
        mut f: impl FnMut(&mut crate::audio_processing::dsc_time::dsc_time::TempoState),
    ) {
        for (_, tempo) in self.tempos.iter_mut() {
            if tempo.owner == owner {
                f(&mut tempo.state);
            }
        }
    }

    // a tempo someone else runs (a context, or a group's) may not be playing
    pub(super) fn warn_if_shared_tempo_inactive(&mut self, tempo: TempoId, owner: TempoOwner) {
        let Some(t) = self.tempos.get(tempo.index()) else {
            return;
        };
        if t.owner != owner && !t.state.active {
            self.emit(Event::TempoInactive { owner });
        }
    }
}

fn voice_group(voices: &Arena<Voice>, v: VoiceId) -> Option<GroupId> {
    voices.get(v.index()).and_then(|v| v.group)
}

// Whether the process in `slot` hits voice `v` (in `group`): it is the
// voice's seq, that of a group it is in, or one whose receivers name the voice
// or such a group.
fn slot_hits(slot: &ProcSlot, v: VoiceId, group: Option<GroupId>, groups: &Arena<Group>) -> bool {
    let inside = |g: GroupId| within(groups, group, g);
    slot.owner == ProcOwner::Voice(v)
        || matches!(slot.owner, ProcOwner::Group(g) if inside(g))
        || slot.process.targets(v, inside)
}
