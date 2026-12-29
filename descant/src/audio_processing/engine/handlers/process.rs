//! Process commands (PRC).

use crate::audio_processing::commands::*;
use crate::audio_processing::engine::glide::Curve;
use crate::audio_processing::engine::{
    Conductor, Garbage, ProcSlot, VoiceParam, group_running, voice_running,
};
use crate::audio_processing::processes::*;

impl Conductor {
    // whether a process's owner is playing
    fn owner_running(&self, owner: ProcOwner) -> bool {
        match owner {
            ProcOwner::Voice(v) => voice_running(&self.voices, &self.groups, v),
            ProcOwner::Group(g) => group_running(&self.groups, g),
            ProcOwner::Session => true,
        }
    }

    // the value `target` of `owner` has now, with any glide on it stopped
    // there: what a range glide from a plain value starts from
    fn hold_param(&mut self, owner: ProcOwner, target: LfoTarget) -> Option<f32> {
        let lin = Curve::Lin;
        match (owner, target) {
            (ProcOwner::Voice(v), LfoTarget::Voice(p)) => {
                let voice = self.voices.get_mut(v.index())?;
                let now = voice.state.get_param(p);
                voice.state.set_param(p, now, 0, lin);
                Some(now)
            }
            (ProcOwner::Voice(v), LfoTarget::Fx { id, param }) => {
                let voice = self.voices.get_mut(v.index())?;
                let now = voice.fx.base(id, param)?;
                voice.fx.set(id, param, now, 0, lin);
                Some(now)
            }
            (ProcOwner::Voice(v), LfoTarget::Wave { id, param }) => {
                let voice = self.voices.get_mut(v.index())?;
                let now = voice.waves.base(id, param)?;
                voice.waves.set(id, param, now, 0, lin);
                Some(now)
            }
            (ProcOwner::Group(g), LfoTarget::Voice(VoiceParam::Gain)) => {
                let group = self.groups.get_mut(g.index())?;
                let now = group.state.gain;
                group.state.set_gain(now, 0, lin);
                Some(now)
            }
            (ProcOwner::Group(g), LfoTarget::Fx { id, param }) => {
                let group = self.groups.get_mut(g.index())?;
                let now = group.fx.base(id, param)?;
                group.fx.set(id, param, now, 0, lin);
                Some(now)
            }
            _ => None,
        }
    }

    // Processes
    //
    // the tempo a new process reads: an own one is created (and started if
    // its owner is playing), a shared one is already there
    fn proc_tempo(&mut self, owner: ProcOwner, tempo: TempoUse) -> TempoId {
        match tempo {
            TempoUse::Own(init) => {
                self.add_tempo(init, TempoOwner::from(owner));
                // the voice's start only starts the tempos that exist at
                // the time, so start this one if the voice is already playing
                let playing = match owner {
                    ProcOwner::Voice(v) => {
                        self.voices.get(v.index()).is_some_and(|v| v.state.active)
                    }
                    ProcOwner::Group(g) => {
                        self.groups.get(g.index()).is_some_and(|g| g.state.active)
                    }
                    // nothing gates it
                    ProcOwner::Session => true,
                };
                if playing && let Some(t) = self.tempos.get_mut(init.id.index()) {
                    t.state.start();
                }
                init.id
            }
            TempoUse::Shared(id) => id,
            TempoUse::Owner(id) => match owner {
                ProcOwner::Voice(v) => self.voices.get(v.index()).map(|v| v.state.tempo),
                ProcOwner::Group(g) => self.groups.get(g.index()).map(|g| g.state.tempo),
                ProcOwner::Session => None,
            }
            .unwrap_or(id),
        }
    }

    pub(crate) fn seq(&mut self, args: SeqArgs) {
        let (proc, owner) = (args.proc, args.owner);
        let tempo = self.proc_tempo(owner, args.tempo);
        let epoch = self.tempo_state(tempo).map_or(0, |t| t.epoch);

        let slot = ProcSlot {
            owner,
            tempo,
            // moves the step Vecs in; nothing is allocated here
            process: Process::Seq(Seq::new(args, epoch)),
            generations: [0; ProcSetting::SLOTS],
            keeps_clock: false,
        };
        if let Err(slot) = self.procs.insert(proc.index(), slot) {
            debug_assert!(false, "process slot {proc:?} taken");
            self.retire(Garbage::Process(slot.process));
        }
    }

    /// Adds an lfo: plain data, so nothing is allocated.
    pub(crate) fn lfo(&mut self, args: LfoArgs) {
        let (proc, owner) = (args.proc, args.owner);
        let tempo = self.proc_tempo(owner, args.tempo);
        let slot = ProcSlot {
            owner,
            tempo,
            process: Process::Lfo(Lfo::new(args)),
            generations: [0; ProcSetting::SLOTS],
            keeps_clock: false,
        };
        if let Err(slot) = self.procs.insert(proc.index(), slot) {
            debug_assert!(false, "process slot {proc:?} taken");
            self.retire(Garbage::Process(slot.process));
        }
    }

    /// Edits an lfo in place. A glide on an lfo nothing advances lands at
    /// once.
    pub(crate) fn lfo_edit(&mut self, args: LfoEditArgs) {
        let id = args.id.index();
        let Some(slot) = self.procs.get(id) else {
            debug_assert!(false, "edit of a missing process {:?}", args.id);
            return;
        };
        let running = match slot.owner {
            ProcOwner::Voice(v) => voice_running(&self.voices, &self.groups, v),
            ProcOwner::Group(g) => group_running(&self.groups, g),
            ProcOwner::Session => true,
        } && slot.process.enabled();
        // the glides this edit starts, if the lfo is playing
        let range = if args.set.is_some() {
            args.over.frames
        } else {
            0
        };
        let used = [args.depth, args.offset, args.freq]
            .into_iter()
            .flatten()
            .map(|e| e.frames)
            .fold(range, u32::max);
        let used = if running { used } else { 0 };
        // the settings this edit sets
        let set = args.set.map(|s| s.setting());
        let touched = [
            (ProcSetting::Depth, args.depth.is_some()),
            (ProcSetting::Offset, args.offset.is_some()),
            (
                ProcSetting::Freq,
                args.freq.is_some() || args.rate.is_some(),
            ),
        ];
        if let Some(slot) = self.procs.get_mut(id) {
            for (setting, edited) in touched {
                if edited || set == Some(setting) {
                    slot.bump(setting);
                }
            }
            if let Process::Lfo(l) = &mut slot.process {
                l.edit_lfo(args, !running);
            }
        }
        self.note_glide(used);
    }

    /// Adds an env: plain data, so nothing is allocated.
    pub(crate) fn env(&mut self, args: EnvArgs) {
        let (proc, owner) = (args.proc, args.owner);
        let tempo = self.proc_tempo(owner, args.tempo);
        let slot = ProcSlot {
            owner,
            tempo,
            process: Process::Env(Env::new(args)),
            generations: [0; ProcSetting::SLOTS],
            keeps_clock: false,
        };
        if let Err(slot) = self.procs.insert(proc.index(), slot) {
            debug_assert!(false, "process slot {proc:?} taken");
            self.retire(Garbage::Process(slot.process));
        }
    }

    /// Adds a random parameter value (RNDc). One with `over` glides its
    /// range from the value the parameter has now; if the owner isn't
    /// playing, the range lands and the first value is drawn here.
    pub(crate) fn rnd(&mut self, args: RndArgs) {
        let (proc, owner, over) = (args.proc, args.owner, args.over);
        let tempo = self.proc_tempo(owner, args.tempo);
        let mut rnd = Rnd::new(args);
        if let Some(over) = over {
            let running = self.owner_running(owner);
            let now = self.hold_param(owner, rnd.target());
            match now {
                Some(now) if running && over.frames > 0 => {
                    rnd.glide_from_value(now, over);
                    self.note_glide(over.frames);
                }
                _ if !running => rnd.draw_now(&mut self.voices, &mut self.groups, owner, None),
                _ => {}
            }
        }
        let slot = ProcSlot {
            owner,
            tempo,
            process: Process::Rnd(rnd),
            generations: [0; ProcSetting::SLOTS],
            keeps_clock: false,
        };
        if let Err(slot) = self.procs.insert(proc.index(), slot) {
            debug_assert!(false, "process slot {proc:?} taken");
            self.retire(Garbage::Process(slot.process));
        }
    }

    /// Gives a random value a new range in place (`(roll(…) every …) over D`): it
    /// glides there if the owner is playing, else it lands and a value is
    /// drawn.
    pub(crate) fn rnd_edit(&mut self, mut args: RndEditArgs) {
        let running = self.owner_running(args.owner);
        let used = if running { args.over.frames } else { 0 };
        let Some(slot) = self.procs.get_mut(args.id.index()) else {
            debug_assert!(false, "edit of a missing process {:?}", args.id);
            if let Some(list) = args.pick {
                self.retire(Garbage::Draw(list));
            }
            return;
        };
        slot.bump(ProcSetting::Rnd(args.owner));
        let mut list = None;
        if let Process::Rnd(r) = &mut slot.process {
            list = r.retarget(&mut args, running);
            if !running {
                r.draw_now(&mut self.voices, &mut self.groups, args.owner, None);
            }
        }
        if let Some(list) = list.or(args.pick) {
            self.retire(Garbage::Draw(list));
        }
        self.note_glide(used);
    }

    /// Draws a value now, besides those a clock draws.
    pub(crate) fn rnd_draw(&mut self, args: RndDrawArgs) {
        let running = self.owner_running(args.owner);
        if let Some(slot) = self.procs.get_mut(args.id.index())
            && let Process::Rnd(r) = &mut slot.process
        {
            let glide = running.then_some(args.glide);
            r.draw_now(&mut self.voices, &mut self.groups, args.owner, glide);
        }
    }

    /// Edits an env in place: a new shape waits for the next hit. A glide on
    /// an env nothing advances lands at once.
    pub(crate) fn env_edit(&mut self, args: EnvEditArgs) {
        let id = args.id.index();
        let Some(slot) = self.procs.get(id) else {
            debug_assert!(false, "edit of a missing env {:?}", args.id);
            return;
        };
        let running = self.owner_running(slot.owner) && slot.process.enabled();
        let setting = args.set.and_then(|s| s.setting());
        let used = if running && setting.is_some() {
            args.over.frames
        } else {
            0
        };
        if let Some(slot) = self.procs.get_mut(id) {
            if let Some(setting) = setting {
                slot.bump(setting);
            }
            if let Process::Env(e) = &mut slot.process {
                e.edit_env(args, !running);
            }
        }
        self.note_glide(used);
    }

    /// Edits a seq in place: the vectors built on the command thread move
    /// in, and the ones they replace leave through the garbage queue. No
    /// allocation, free, lock or print.
    pub(crate) fn seq_edit(&mut self, args: SeqEditArgs) {
        let Some(slot) = self.procs.get(args.id.index()) else {
            debug_assert!(false, "edit of a missing process {:?}", args.id);
            // dropping the new vectors here would free on the audio thread
            self.retire(Garbage::SeqData(SeqVecs {
                steps: args.steps,
                chance: args.chance,
                jit: args.jit,
                pend: args.pend,
                mask: args.mask,
                recv: Vec::new(),
            }));
            return;
        };
        // a glide on a seq nothing advances lands at once
        let running = match slot.owner {
            ProcOwner::Voice(v) => voice_running(&self.voices, &self.groups, v),
            ProcOwner::Group(g) => group_running(&self.groups, g),
            ProcOwner::Session => true,
        } && slot.process.enabled();
        let id = args.id.index();
        let used = args
            .feel
            .iter()
            .flatten()
            .map(|e| if running { e.frames } else { 0 })
            .max()
            .unwrap_or(0);
        let Some(slot) = self.procs.get_mut(id) else {
            return;
        };
        for (edit, setting) in args.feel.iter().zip(ProcSetting::FEEL) {
            if edit.is_some() {
                slot.bump(setting);
            }
        }
        let old = slot.process.edit(args, !running);
        self.note_glide(used);
        if old.steps.capacity()
            + old.chance.capacity()
            + old.jit.capacity()
            + old.mask.capacity()
            + old.pend.capacity()
            + old.recv.capacity()
            > 0
        {
            self.retire(Garbage::SeqData(old));
        }
    }

    /// Replaces a seq's receivers. The `Vec` built on the command thread
    /// moves in, and the old one leaves through the garbage queue (it owns
    /// the melo notes). No allocation, free, lock or print.
    pub(crate) fn seq_recv(&mut self, args: SeqRecvArgs) {
        let old = match self.procs.get_mut(args.id.index()) {
            Some(slot) => slot.process.set_recv(args.recv),
            None => {
                debug_assert!(false, "receivers of a missing process {:?}", args.id);
                // dropping the new Vec here would free on the audio thread
                args.recv
            }
        };
        if old.capacity() > 0 {
            self.retire(Garbage::SeqData(SeqVecs {
                recv: old,
                ..SeqVecs::default()
            }));
        }
    }

    /// Pauses, resumes, resets or removes a process.
    pub(crate) fn proc_edit(&mut self, args: ProcEditArgs) {
        let id = args.id.index();
        match args.op {
            ProcOp::Remove => {
                // a Seq owns its step Vecs, so it leaves as garbage
                if let Some(slot) = self.procs.remove(id) {
                    self.retire(Garbage::Process(slot.process));
                }
                // (or the line that was to make it is gone, or a line that waited
                // took it along)
            }
            // it may have gone while the line waited
            ProcOp::KeepClock => {
                if let Some(slot) = self.procs.get_mut(id) {
                    slot.keeps_clock = true;
                }
            }
            op => {
                let Some(slot) = self.procs.get_mut(id) else {
                    debug_assert!(false, "edit of a missing process {:?}", args.id);
                    return;
                };
                match op {
                    ProcOp::Enable => slot.process.set_enabled(true),
                    ProcOp::Disable => slot.process.set_enabled(false),
                    ProcOp::Reset => {
                        slot.process.reset();
                        // `stop` and `start` of an lfo ask for this; its
                        // owner starting or stopping doesn't
                        match &mut slot.process {
                            Process::Lfo(l) => l.unfreeze(),
                            // and the env waits for its next hit
                            Process::Env(e) => e.unfreeze(),
                            Process::Seq(_) | Process::Rnd(_) => {}
                        }
                    }
                    ProcOp::Remove | ProcOp::KeepClock => {}
                }
            }
        }
    }
}
