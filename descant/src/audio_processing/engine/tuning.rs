//! Tunings (TUNa): a table of pitches per period, and the glide from one
//! table to the next. Plain data: tables arrive boxed from the command
//! thread and leave as garbage, so nothing here allocates.

use crate::audio_processing::commands::TuningId;
use crate::audio_processing::engine::glide::Curve;
use crate::audio_processing::engine::group::outward;
use crate::audio_processing::engine::{Group, Voice, arena::Arena};

/// The tuning voice's melo notes are degrees of: its own, else its
/// group's, else that of the next group out.
pub fn effective_tuning(voice: &Voice, groups: &Arena<Group>) -> Option<TuningId> {
    let mut of_groups = outward(groups, voice.group).filter_map(|(_, g)| g.state.tuning);
    voice.state.tuning.or_else(|| of_groups.next())
}

/// The most pitches one period can hold, besides its root.
pub const MAX_STEPS: usize = 311;

/// One tuning's pitches, in cents.
#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    /// The pitches above the root within one period, in cents, in the
    /// order written; degree 0 (the root, 0 c) is not stored.
    pub cents: [f32; MAX_STEPS],
    /// Degrees in one period, the root included (1..=MAX_STEPS + 1).
    pub n: u16,
    /// The interval that repeats, in cents.
    pub period: f32,
    /// Degree 0's pitch offset, in cents.
    pub root: f32,
}

impl Table {
    /// A table of `steps` (cents above the root, root left out) with the
    /// given period and root; steps past `MAX_STEPS` are ignored.
    pub fn new(steps: &[f32], period: f32, root: f32) -> Self {
        let mut cents = [0.0; MAX_STEPS];
        let k = steps.len().min(MAX_STEPS);
        cents[..k].copy_from_slice(&steps[..k]);
        Self {
            cents,
            n: k as u16 + 1,
            period,
            root,
        }
    }

    // degree `k` of a period, in cents above the root; `n` is the next
    // period's root
    fn step(&self, k: usize) -> f64 {
        let n = usize::from(self.n);
        match k {
            0 => 0.0,
            k if k >= n => f64::from(self.period),
            k => f64::from(self.cents[k - 1]),
        }
    }

    /// The pitch offset of `degree` in cents: 0 is the root, negative goes
    /// below it, a fraction is linear in cents between the degrees around it.
    pub fn cents(&self, degree: f32) -> f32 {
        if !degree.is_finite() {
            return self.root;
        }
        let n = i64::from(self.n.max(1));
        let floor = f64::from(degree).floor();
        let frac = f64::from(degree) - floor;
        let i = floor as i64;
        let (octave, k) = (i.div_euclid(n), i.rem_euclid(n) as usize);
        let lo = self.step(k);
        let hi = self.step(k + 1);
        (f64::from(self.root) + octave as f64 * f64::from(self.period) + lo + frac * (hi - lo))
            as f32
    }
}

/// A tuning in the engine: the table it glides from, the one it glides to,
/// and how far along it is.
pub struct Tuning {
    pub from: Box<Table>,
    pub to: Box<Table>,
    pub left: u32,
    pub total: u32,
    /// The shape of the glide.
    pub curve: Curve,
    /// Whether the last `advance` moved it (the voices on it retune).
    pub moved: bool,
}

impl Tuning {
    /// A tuning at rest on `table`; `copy` is the same table again (the
    /// command thread builds both boxes).
    pub fn at_rest(table: Box<Table>, copy: Box<Table>) -> Self {
        Self {
            from: copy,
            to: table,
            left: 0,
            total: 0,
            curve: Curve::Lin,
            moved: false,
        }
    }

    /// How far the glide has gone along its curve, 0 to 1 (1 when it isn't
    /// gliding).
    pub fn progress(&self) -> f32 {
        if self.total == 0 || self.left == 0 {
            1.0
        } else {
            self.curve.at(1.0 - self.left as f32 / self.total as f32)
        }
    }

    /// Whether a glide is in progress.
    pub fn gliding(&self) -> bool {
        self.left > 0
    }

    /// Moves a glide on by one frame.
    pub fn advance(&mut self) {
        self.moved = self.left > 0;
        self.left = self.left.saturating_sub(1);
    }

    /// The pitch of `degree` now, in cents, for a note that was at
    /// `from_cents` when the glide began.
    pub fn cents_now(&self, degree: f32, from_cents: f32) -> f32 {
        let to = self.to.cents(degree);
        from_cents + (to - from_cents) * self.progress()
    }
}
