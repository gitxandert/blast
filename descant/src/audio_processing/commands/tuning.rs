//! Tunings (TUNa): the mirror's `TuningRepr`, the values a tuning is written
//! in (`PitchVal`), the table the engine gets, and the commands that make,
//! restate, remove and assign tunings.

use super::errors::CmdResult;
use super::reprs::{EngineState, GroupId, TuningId, VoiceId, alloc};
use super::{AnyId, Command};
use crate::audio_processing::engine::glide::Curve;
use crate::audio_processing::engine::{MAX_STEPS, Table};

/// What a tuning's values are measured in when a number has no unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bare {
    Ratio,
    Cents,
}

/// A pitch as it was typed: kept so `state` can print it back.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PitchVal {
    /// A frequency ratio (`3/2`, `1.5`, `1.5x`).
    Ratio(f64),
    Cents(f64),
    Semitones(f64),
    /// Hertz: a ratio to the root's frequency (REQ-130).
    Hz(f64),
    /// A MIDI note (12-EDO, A4 = 440 Hz): only for `root=`.
    Note(i32),
}

/// The frequency of MIDI note 60 (C4), which an untuned voice plays at its
/// normal pitch.
const C4_HZ: f64 = 261.6256;

/// Where a tuning's pitches come from.
#[derive(Clone, Debug, PartialEq)]
pub enum TuningSrc {
    /// `edo=N`: N equal steps of the period.
    Edo(u16),
    /// `ratios="…"` or `cents="…"`: one period's pitches above the root.
    List {
        values: Vec<PitchVal>,
        /// Written as `cents=` (bare numbers are cents).
        cents_list: bool,
    },
}

/// A tuning in the mirror.
#[derive(Clone, Debug, PartialEq)]
pub struct TuningRepr {
    pub(crate) id: TuningId,
    pub(crate) name: String,
    pub(crate) source: TuningSrc,
    pub(crate) period: PitchVal,
    pub(crate) root: PitchVal,
}

/// The default period: an octave.
pub const DEFAULT_PERIOD: PitchVal = PitchVal::Ratio(2.0);
/// The default root: no offset.
pub const DEFAULT_ROOT: PitchVal = PitchVal::Ratio(1.0);

/// What a value in Hz says when the root has no frequency.
pub(crate) const NEEDS_ROOT: &str = "a value in Hz needs the root's frequency";

// a number or a fraction (`3/2`)
fn parse_num(s: &str) -> Option<f64> {
    let v = match s.split_once('/') {
        Some((a, b)) => {
            let (a, b): (f64, f64) = (a.trim().parse().ok()?, b.trim().parse().ok()?);
            if b == 0.0 {
                return None;
            }
            a / b
        }
        None => s.trim().parse().ok()?,
    };
    v.is_finite().then_some(v)
}

/// The MIDI number of a note name (`a3` is 57), if `word` is one.
pub(crate) fn note_midi(word: &str) -> Option<i32> {
    let hz = super::lang::lower::note_hz(word)?;
    Some((69.0 + 12.0 * (hz / 440.0).log2()).round() as i32)
}

/// One pitch value as typed in a list or file: `3/2`, `1.5`, `1.5x`,
/// `701.955c`, `7st`, `330hz`, or a note name. A number without a unit is
/// measured in `bare`. Pure, so TUNb's `.txt` parser reuses it.
pub(crate) fn parse_pitch_value(text: &str, bare: Bare) -> Result<PitchVal, String> {
    let t = text.trim();
    let bad = || format!("'{t}' is not a pitch (try 3/2, 1.5x, 700c, 7st, 330hz)");
    if let Some(m) = note_midi(t) {
        return Ok(PitchVal::Note(m));
    }
    let unit = |suffix: &str| t.strip_suffix(suffix).and_then(parse_num);
    if let Some(n) = unit("hz") {
        return Ok(PitchVal::Hz(n));
    }
    if let Some(n) = unit("st") {
        return Ok(PitchVal::Semitones(n));
    }
    if let Some(n) = unit("c") {
        return Ok(PitchVal::Cents(n));
    }
    if let Some(n) = unit("x") {
        return Ok(PitchVal::Ratio(n));
    }
    let n = parse_num(t).ok_or_else(bad)?;
    Ok(match bare {
        Bare::Ratio => PitchVal::Ratio(n),
        Bare::Cents => PitchVal::Cents(n),
    })
}

fn note_name(midi: i32) -> String {
    const NAMES: [&str; 12] = [
        "c", "c#", "d", "d#", "e", "f", "f#", "g", "g#", "a", "a#", "b",
    ];
    format!(
        "{}{}",
        NAMES[midi.rem_euclid(12) as usize],
        midi.div_euclid(12) - 1
    )
}

// `p/q` for a ratio that is one exactly, else the decimal
fn ratio_text(r: f64) -> String {
    for q in 2..=64u32 {
        let p = (r * f64::from(q)).round();
        if p / f64::from(q) == r && p >= 1.0 && r.fract() != 0.0 {
            return format!("{p}/{q}");
        }
    }
    format!("{r}")
}

impl PitchVal {
    /// The value written so `parse_pitch_value` (or the language) reads it
    /// back: a number without a unit is in `bare`.
    pub(crate) fn text(&self, bare: Bare) -> String {
        match (*self, bare) {
            (PitchVal::Ratio(r), Bare::Ratio) => ratio_text(r),
            (PitchVal::Ratio(r), Bare::Cents) => format!("{r}x"),
            (PitchVal::Cents(c), Bare::Cents) => format!("{c}"),
            (PitchVal::Cents(c), Bare::Ratio) => format!("{c}c"),
            (PitchVal::Semitones(s), _) => format!("{s}st"),
            (PitchVal::Hz(f), _) => format!("{f}hz"),
            (PitchVal::Note(m), _) => note_name(m),
        }
    }

    // the frequency a root of this value stands for, if it names one
    fn reference_hz(&self) -> Option<f64> {
        match *self {
            PitchVal::Hz(f) if f > 0.0 => Some(f),
            PitchVal::Note(m) => Some(440.0 * (f64::from(m - 69) / 12.0).exp2()),
            _ => None,
        }
    }

    // an interval in cents; Hz needs the root's frequency
    fn interval_cents(&self, reference: Option<f64>) -> Result<f64, String> {
        match *self {
            PitchVal::Ratio(r) if r > 0.0 => Ok(1200.0 * r.log2()),
            PitchVal::Ratio(r) => Err(format!("a ratio must be above 0, not {r}")),
            PitchVal::Cents(c) => Ok(c),
            PitchVal::Semitones(s) => Ok(s * 100.0),
            PitchVal::Hz(f) if f <= 0.0 => Err(format!("a frequency must be above 0, not {f}hz")),
            PitchVal::Hz(f) => reference
                .map(|r| 1200.0 * (f / r).log2())
                .ok_or_else(|| NEEDS_ROOT.to_string()),
            PitchVal::Note(_) => Err("a note is only for root=".to_string()),
        }
    }

    // the root as a pitch offset in cents
    fn root_cents(&self) -> Result<f64, String> {
        match *self {
            PitchVal::Note(m) => Ok(f64::from(m - 60) * 100.0),
            PitchVal::Hz(f) if f > 0.0 => Ok(1200.0 * (f / C4_HZ).log2()),
            PitchVal::Hz(f) => Err(format!("a frequency must be above 0, not {f}hz")),
            other => other.interval_cents(None),
        }
    }
}

impl TuningSrc {
    /// The list as written: `ratios="…"` or `cents="…"` text, if it is one.
    pub(crate) fn list_text(&self) -> Option<(&'static str, String)> {
        let TuningSrc::List { values, cents_list } = self else {
            return None;
        };
        let bare = if *cents_list {
            Bare::Cents
        } else {
            Bare::Ratio
        };
        let items: Vec<String> = values.iter().map(|v| v.text(bare)).collect();
        Some((
            if *cents_list { "cents" } else { "ratios" },
            items.join(" "),
        ))
    }
}

impl TuningRepr {
    /// The table the engine gets, or why the values can't make one.
    pub(crate) fn to_table(&self) -> Result<Table, String> {
        build_table(&self.source, &self.period, &self.root)
    }
}

// values closer than this are the same pitch
const SAME_CENTS: f64 = 1e-6;

/// The engine's table for a source, period and root.
pub(crate) fn build_table(
    source: &TuningSrc,
    period: &PitchVal,
    root: &PitchVal,
) -> Result<Table, String> {
    let reference = root.reference_hz();
    let period_c = period
        .interval_cents(reference)
        .map_err(|e| format!("period: {e}"))?;
    if period_c <= 0.0 {
        return Err("the period must be above 0 cents (a ratio above 1)".to_string());
    }
    let root_c = root.root_cents().map_err(|e| format!("root: {e}"))?;
    let steps: Vec<f64> = match source {
        TuningSrc::Edo(n) => {
            let n = f64::from(*n);
            (1..n as usize).map(|i| period_c * i as f64 / n).collect()
        }
        TuningSrc::List { values, .. } => {
            if values.is_empty() {
                return Err("the list needs at least one value".to_string());
            }
            if values.len() > MAX_STEPS {
                return Err(format!(
                    "too many values ({}): at most {MAX_STEPS} per period",
                    values.len()
                ));
            }
            let mut cs = Vec::with_capacity(values.len());
            for v in values {
                cs.push(v.interval_cents(reference)?);
            }
            // the root is implied, and the period is where the next one starts
            if cs.first().is_some_and(|c| c.abs() < SAME_CENTS) {
                cs.remove(0);
            }
            if cs.last().is_some_and(|c| (c - period_c).abs() < SAME_CENTS) {
                cs.pop();
            }
            if cs.iter().any(|c| c.abs() < SAME_CENTS) {
                return Err(
                    "a value equal to the root (0c) is only allowed first, where it is dropped"
                        .to_string(),
                );
            }
            cs
        }
    };
    let steps: Vec<f32> = steps.iter().map(|c| *c as f32).collect();
    Ok(Table::new(&steps, period_c as f32, root_c as f32))
}

/// Arguments for `Command::Tuning`.
pub struct TuningArgs {
    pub id: TuningId,
    pub op: TuningOp,
}

/// What a `Command::Tuning` does.
pub enum TuningOp {
    /// A new tuning at rest on a table; `copy` is the same table again
    /// (both boxes are built on the command thread).
    Insert { table: Box<Table>, copy: Box<Table> },
    /// New pitches, at once (`frames` 0) or gliding over `frames`.
    Set {
        table: Box<Table>,
        frames: u32,
        curve: Curve,
    },
    /// The tuning goes; voices on it lose it.
    Remove,
    /// A voice's own tuning (`tuning=`); `id` is the new one, if any.
    AssignVoice {
        voice: VoiceId,
        tuning: Option<TuningId>,
    },
    /// A group's tuning, which its members without their own use.
    AssignGroup {
        group: GroupId,
        tuning: Option<TuningId>,
    },
}

impl EngineState {
    /// The tuning with this ID.
    pub(crate) fn tuning_by_id(&self, id: TuningId) -> Option<&TuningRepr> {
        self.tunings.get(&id)
    }

    /// The tuning `name` as the line being lowered sees it.
    pub(crate) fn tuning_named(&self, name: &str) -> Option<TuningId> {
        if !self.staging
            && let Some(t) = self.limbo_tuning(name)
        {
            return Some(t);
        }
        self.tunings
            .values()
            .find(|t| t.name == name && !self.hidden(AnyId::Tuning(t.id)))
            .map(|t| t.id)
    }

    /// The tuning voice `v` sounds its melo degrees in: its own, else its
    /// group's, else that of the next group out (what the engine works out for itself; tests compare).
    #[cfg(test)]
    pub(crate) fn effective_tuning(&self, v: VoiceId) -> Option<TuningId> {
        let repr = self.voices.get(&v)?;
        let id = repr
            .tuning
            .or_else(|| self.outward(repr.group).find_map(|g| g.tuning))?;
        self.tuning_by_id(id).map(|t| t.id)
    }

    /// Makes tuning `name` in the mirror; the caller has checked
    /// `build_table`.
    pub(crate) fn make_tuning(
        &mut self,
        name: &str,
        source: TuningSrc,
        period: PitchVal,
        root: PitchVal,
    ) -> CmdResult<Result<Command, String>> {
        let repr = TuningRepr {
            id: TuningId(0),
            name: name.to_string(),
            source,
            period,
            root,
        };
        let table = match repr.to_table() {
            Ok(t) => t,
            Err(e) => return Ok(Err(e)),
        };
        let id = alloc(&mut self.ids.tunings, "tunings")?;
        self.tunings.insert(id, TuningRepr { id, ..repr });
        Ok(Ok(Command::Tuning(TuningArgs {
            id,
            op: TuningOp::Insert {
                copy: Box::new(table.clone()),
                table: Box::new(table),
            },
        })))
    }

    /// Changes tuning `id`; `frames` > 0 glides. The command, or why the
    /// new values can't make a table.
    pub(crate) fn restate_tuning(
        &mut self,
        id: TuningId,
        change: (Option<TuningSrc>, Option<PitchVal>, Option<PitchVal>),
        frames: u32,
        curve: Curve,
    ) -> Result<Command, String> {
        let Some(old) = self.tuning_by_id(id).cloned() else {
            return Err("that tuning is gone".to_string());
        };
        let (source, period, root) = change;
        let new = TuningRepr {
            source: source.unwrap_or(old.source),
            period: period.unwrap_or(old.period),
            root: root.unwrap_or(old.root),
            ..old
        };
        let table = new.to_table()?;
        self.tunings.insert(id, new);
        Ok(Command::Tuning(TuningArgs {
            id,
            op: TuningOp::Set {
                table: Box::new(table),
                frames,
                curve,
            },
        }))
    }

    /// Takes the tuning out of the mirror, and off every voice and group
    /// that had it.
    pub(crate) fn drop_tuning(&mut self, id: TuningId) {
        self.tunings.remove(&id);
        for g in self.groups.values_mut() {
            if g.tuning == Some(id) {
                g.tuning = None;
            }
        }
        for v in self.voices.values_mut() {
            if v.tuning == Some(id) {
                v.tuning = None;
            }
        }
        self.limbo.retain(|l| l.id != AnyId::Tuning(id));
        self.ids.tunings.free(id);
    }

    /// Removes a tuning, or marks it for removal when a line that waits does
    /// it (PKb3). Voices that used it become untuned.
    pub(crate) fn remove_tuning(&mut self, id: TuningId) -> Command {
        let cmd = Command::Tuning(TuningArgs {
            id,
            op: TuningOp::Remove,
        });
        if self.staging {
            let _ = self.staged_removal(AnyId::Tuning(id), false, |_| Ok(()));
        } else {
            self.drop_tuning(id);
        }
        cmd
    }

    /// Gives a voice its own tuning (`tuning=`; `None` takes it away). The
    /// command, if that changed anything.
    pub(crate) fn assign_voice_tuning(
        &mut self,
        voice: VoiceId,
        tuning: Option<TuningId>,
    ) -> Option<Command> {
        let repr = self.voices.get_mut(&voice)?;
        if repr.tuning == tuning {
            return None;
        }
        repr.tuning = tuning;
        Some(Command::Tuning(TuningArgs {
            id: tuning.unwrap_or(TuningId(u32::MAX)),
            op: TuningOp::AssignVoice { voice, tuning },
        }))
    }

    /// Gives a group a tuning for its members without their own. The
    /// command, if that changed anything.
    pub(crate) fn assign_group_tuning(
        &mut self,
        group: GroupId,
        tuning: Option<TuningId>,
    ) -> Option<Command> {
        let repr = self.groups.get_mut(&group)?;
        if repr.tuning == tuning {
            return None;
        }
        repr.tuning = tuning;
        Some(Command::Tuning(TuningArgs {
            id: tuning.unwrap_or(TuningId(u32::MAX)),
            op: TuningOp::AssignGroup { group, tuning },
        }))
    }
}
