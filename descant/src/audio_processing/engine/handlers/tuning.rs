//! Tuning commands (TUNa). Tables arrive boxed from the command thread and
//! leave as garbage, so none of this allocates or frees.

use crate::audio_processing::commands::*;
use crate::audio_processing::engine::glide::Curve;
use crate::audio_processing::engine::group::voices_in;
use crate::audio_processing::engine::{
    Conductor, Garbage, Table, Tuning, VoiceParam, effective_tuning,
};

impl Conductor {
    pub(crate) fn tuning(&mut self, args: TuningArgs) {
        let id = args.id;
        match args.op {
            TuningOp::Insert { table, copy } => {
                if let Err(t) = self
                    .tunings
                    .insert(id.index(), Tuning::at_rest(table, copy))
                {
                    debug_assert!(false, "tuning slot {id:?} taken");
                    self.retire(Garbage::Tuning(t.from));
                    self.retire(Garbage::Tuning(t.to));
                }
            }
            TuningOp::Set {
                table,
                frames,
                curve,
            } => self.set_tuning(id, table, frames, curve),
            TuningOp::Remove => {
                let Some(t) = self.tunings.remove(id.index()) else {
                    debug_assert!(false, "removal of a missing tuning {id:?}");
                    return;
                };
                // voices and groups lose it; a sounding note keeps its pitch
                for (_, v) in self.voices.iter_mut() {
                    if v.state.tuning == Some(id) {
                        v.state.tuning = None;
                    }
                    if v.state.degree.is_some_and(|(t, _)| t == id) {
                        v.state.degree = None;
                    }
                }
                for (_, g) in self.groups.iter_mut() {
                    if g.state.tuning == Some(id) {
                        g.state.tuning = None;
                    }
                }
                self.tuning_glide = self.tunings.iter().any(|(_, t)| t.gliding());
                self.retire(Garbage::Tuning(t.from));
                self.retire(Garbage::Tuning(t.to));
            }
            TuningOp::AssignVoice { voice, tuning } => {
                if let Some(v) = self.voices.get_mut(voice.index()) {
                    v.state.tuning = tuning;
                    // the pitch it has stays until its next melo note
                    v.state.degree = None;
                } else {
                    debug_assert!(false, "assign to a missing voice {voice:?}");
                }
            }
            TuningOp::AssignGroup { group, tuning } => {
                let Some(g) = self.groups.get_mut(group.index()) else {
                    debug_assert!(false, "assign to a missing group {group:?}");
                    return;
                };
                g.state.tuning = tuning;
                // members that follow it keep their pitch until their next note
                for m in voices_in(&self.groups, group) {
                    if let Some(v) = self.voices.get_mut(m.index())
                        && v.state.tuning.is_none()
                    {
                        v.state.degree = None;
                    }
                }
            }
        }
    }

    fn set_tuning(&mut self, id: TuningId, table: Box<Table>, frames: u32, curve: Curve) {
        let Some(t) = self.tunings.get_mut(id.index()) else {
            debug_assert!(false, "set of a missing tuning {id:?}");
            self.retire(Garbage::Tuning(table));
            return;
        };
        // every voice that sounds a degree of it starts from where it is now
        for (_, v) in self.voices.iter_mut() {
            if let Some((tid, d)) = v.state.degree
                && tid == id
            {
                if effective_tuning(v, &self.groups) == Some(id) {
                    v.state.from_cents = t.cents_now(d, v.state.from_cents);
                } else {
                    // its tuning moved on: it keeps its pitch from now on
                    v.state.degree = None;
                }
            }
        }
        // the old `to` is what the new glide starts from; the old `from` goes
        let old_to = std::mem::replace(&mut t.to, table);
        let old_from = std::mem::replace(&mut t.from, old_to);
        t.left = frames;
        t.total = frames;
        t.curve = curve;
        if frames == 0 {
            // at once: held notes land on the new pitches
            for (_, v) in self.voices.iter_mut() {
                if let Some((tid, d)) = v.state.degree
                    && tid == id
                    && effective_tuning(v, &self.groups) == Some(id)
                {
                    v.state
                        .set_param(VoiceParam::Pitch, t.to.cents(d) / 100.0, 0, Curve::Lin);
                }
            }
        } else {
            self.tuning_glide = true;
            self.note_glide(frames);
        }
        self.retire(Garbage::Tuning(old_from));
    }

    /// Moves every gliding tuning on a frame, and the voices holding a
    /// degree of one with it. Reads only.
    pub(crate) fn retune(&mut self) {
        if !self.tuning_glide {
            return;
        }
        for (_, t) in self.tunings.iter_mut() {
            t.advance();
        }
        for (_, v) in self.voices.iter_mut() {
            let Some((id, d)) = v.state.degree else {
                continue;
            };
            // a voice whose tuning moved on keeps the pitch it has, and no
            // longer follows this tuning if it comes back to it
            if effective_tuning(v, &self.groups) != Some(id) {
                v.state.degree = None;
                continue;
            }
            if let Some(t) = self.tunings.get(id.index())
                && t.moved
            {
                let cents = t.cents_now(d, v.state.from_cents);
                v.state
                    .set_param(VoiceParam::Pitch, cents / 100.0, 0, Curve::Lin);
            }
        }
        self.tuning_glide = self.tunings.iter().any(|(_, t)| t.gliding());
    }
}
