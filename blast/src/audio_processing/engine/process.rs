//! Process slots: every Process lives in the Conductor's process arena.

use crate::audio_processing::commands::{ProcOwner, ProcSetting, TempoId};
use crate::audio_processing::processes::Process;

/// A Process, who owns it (and so whom it acts on), and the tempo it reads.
pub struct ProcSlot {
    pub owner: ProcOwner,
    pub tempo: TempoId,
    pub process: Process,
    /// One per setting (`ProcSetting::slot`): changes whenever an edit sets
    /// that setting (`thenif` compares it).
    pub generations: [u32; ProcSetting::SLOTS],
    /// The next join leaves its clock alone (`ProcOp::KeepClock`).
    pub keeps_clock: bool,
}

impl ProcSlot {
    /// `setting` was set.
    pub fn bump(&mut self, setting: ProcSetting) {
        let g = &mut self.generations[setting.slot()];
        *g = g.wrapping_add(1);
    }
}
