//! Effect commands (FXa).

use crate::audio_processing::commands::*;
use crate::audio_processing::engine::{Conductor, Garbage};

impl Conductor {
    /// Applies an op to one effect of a voice's chain. Nothing allocates:
    /// an insert's bigger `Vec` was built on the command thread, and the old
    /// one leaves as garbage.
    pub(crate) fn fx(&mut self, args: FxArgs) {
        let (chain, active) = match args.owner {
            FxOwner::Voice(v) => match self.voices.get_mut(v.index()) {
                Some(voice) => {
                    let active = voice.state.active || voice.fx.rings();
                    (&mut voice.fx, active)
                }
                None => return self.fx_without_owner(args),
            },
            FxOwner::Group(g) => {
                // a ringing owner's glides go on
                let voices = &self.voices;
                match self.groups.get_mut(g.index()) {
                    Some(group) => {
                        let active = group.state.active
                            || group.fx.rings()
                            || group
                                .members
                                .iter()
                                .any(|m| voices.get(m.index()).is_some_and(|v| v.fx.rings()));
                        (&mut group.fx, active)
                    }
                    None => return self.fx_without_owner(args),
                }
            }
        };
        let id = args.id;
        match args.op {
            FxOp::Insert { kind, params, room } => {
                if let Some(old) = chain.insert(id, kind, params, room) {
                    self.retire(Garbage::FxChain(old));
                }
            }
            FxOp::Retype { kind, params } => chain.retype(id, kind, params),
            FxOp::Set {
                param,
                value,
                frames,
                curve,
            } => {
                // an owner that isn't running can't glide (nothing advances it)
                let frames = if active { frames } else { 0 };
                let used = chain.set(id, param, value, frames, curve);
                self.note_glide(used);
            }
            FxOp::Bypass { on, clear } => chain.bypass(id, on, clear),
            FxOp::Remove => {
                let (line, space) = chain.remove(id);
                if let Some(line) = line {
                    self.retire(Garbage::FxLine(line));
                }
                if let Some(space) = space {
                    self.retire(Garbage::FxSpace(space));
                }
                self.recount_keys();
            }
            FxOp::Line { line } => {
                if let Some(old) = chain.set_line(id, line) {
                    self.retire(Garbage::FxLine(old));
                }
            }
            FxOp::Space { convolver, .. } => {
                if let Some(old) = chain.set_space(id, convolver) {
                    self.retire(Garbage::FxSpace(old));
                }
            }
            FxOp::Kernel { kernel, .. } => chain.set_kernel(id, kernel),
            FxOp::Flag { which, on } => chain.set_flag(id, which, on),
            FxOp::SetRef { which, target } => {
                chain.set_ref(id, which, target);
                self.recount_keys();
            }
            FxOp::SetTap { which: _, pre } => {
                chain.set_tap(id, pre);
                self.recount_keys();
            }
        }
    }

    // the mirror prevents it; a line must still not be freed here
    fn fx_without_owner(&mut self, args: FxArgs) {
        match args.op {
            FxOp::Line { line } => return self.retire(Garbage::FxLine(line)),
            FxOp::Space { convolver, .. } => return self.retire(Garbage::FxSpace(convolver)),
            _ => {}
        }
        debug_assert!(false, "effect command for a missing owner {:?}", args.owner);
    }
}
