//! Lowering: a parsed script becomes one `Command` for the engine, checked
//! against the mirror as it evolves. A script applies whole or not at all
//! (G3): any error restores the mirror to what it was before.

use super::ast::*;
use super::errors::{Code, LangErr, Span, not_here};
use super::names::{
    Named, OUT, any_id, article, check_new, fx_language_kind, groups_named, lookup, lookup_from,
    member_named, morph_of, only_vis_waits, shorten, spread, voices_named,
};
use super::roll::{self, Dice, Part as SetPart, Sets};
use super::schema::{
    Checked, CheckedSetting, MELO_SETTINGS, SettingSpec, check_items, check_melo_value,
    db_to_linear, eval_num, hz_is_a_rate, kind_word, melo_setting, not_built, pitch_semitones,
    schema,
};
use super::vars::{self, VarValue, Vars};
use crate::audio_processing::commands::follow::{ClockOf, Follow};
use crate::audio_processing::commands::procs::lfo::LfoChange;
use crate::audio_processing::commands::procs::rnd::RndRepr;
use crate::audio_processing::commands::procs::seq::{
    Euclid, MeloOrder, NewSeq, RecvSpec, SeqChange, SeqStep, SlotGen, TrigTarget,
};
use crate::audio_processing::commands::recipes::{Recipe, RecipeOf, RecipePart};
use crate::audio_processing::commands::reprs::{
    DEFAULT_PERIOD, EngineState, PacketId, Target as Eng, schedule_count,
};
use crate::audio_processing::commands::tempo::{
    NewTempo, TempoChoice, TempoUser, clock_of, describe_users, leaving_users, movers,
    voice_followers,
};
use crate::audio_processing::commands::track::{TrackSource, engine_rate, is_raw_path, read_track};
use crate::audio_processing::commands::vis::{VisAct, VisId, VisOp};
use crate::audio_processing::commands::{
    AnyId, BatchArgs, ClockRun, CmdErr, CmdProcessor, Command, CutArgs, FxOwner, GlideRef, GroupId,
    MuteArgs, Parsed, ProcId, ProcOp, ProcOwner, QuitArgs, RESERVED_ALL, ResampleMode, ShiftMode,
    TempoId, TempoLink, TempoOwner, TempoTarget, VoiceId, VoiceMode, VoiceSrc, WhenSpec,
    cannot_stage, creates_or_removes,
};
use crate::audio_processing::dsc_time::dsc_time::TempoUnit;
use crate::audio_processing::dsc_time::sample_rate;
use crate::audio_processing::engine::BOUNCE_RANGE_S;
use crate::audio_processing::engine::glide::Curve;
use crate::audio_processing::engine::shift::WINDOW_RANGE_S;
use crate::audio_processing::engine::{ChoirMode, LoopMode, VoiceParam};
use crate::audio_processing::processes::{LfoRate, LfoTarget};
use crate::file_parsing::raw::RawParams;
use crate::file_parsing::{load_assets, scan_assets};

/// One or more errors from lowering.
pub(super) struct Errs(pub Vec<LangErr>);

impl From<LangErr> for Errs {
    fn from(e: LangErr) -> Self {
        Errs(vec![e])
    }
}

impl From<Vec<LangErr>> for Errs {
    fn from(e: Vec<LangErr>) -> Self {
        Errs(e)
    }
}

mod buffer;
mod chain;
mod env;
mod fx;
mod tuning;
mod vis;
mod wave;
pub(super) use lfo::unit_text;
pub(crate) use wave::note_hz;
mod lfo;
mod random;
mod reroll;
mod timers;

use vis::vis_act;

pub(super) use reroll::Late;
pub(super) use timers::Timer;

/// A recipe as a value that draws once.
pub(super) fn recipe_value(recipe: &str) -> Option<Value> {
    reroll::read_value(recipe).ok().map(reroll::drawn_once)
}

use chain::{Chain, Lowered, watch_list};

type Res<T> = Result<T, Errs>;

/// What an `on` asks of an object (see `on_change`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OnChange {
    Same,
    Link,
    Move,
}

/// One voice setting, ready for the engine (`slice` is 0-based).
#[derive(Clone, Copy, Debug, PartialEq)]
enum VoiceSetting {
    Param(VoiceParam, f32, Glide),
    Mode(VoiceMode),
    /// `window=`: the spectral shifter's window, a length. Mirror-only: the
    /// shifters it rebuilds are sent by `send_shifters`.
    Window(Glide),
    /// `bounce=`: the fade at a ping-pong turnaround, a length. Resolved to
    /// frames (clamped) and sent as `VoiceMode::Bounce`.
    Bounce(Glide),
}

/// How long a setting takes to get to its value (`over`), before the
/// voice's clock turns it into frames.
#[derive(Clone, Copy, Debug, PartialEq)]
enum GlideTime {
    Instant,
    /// Periods of the voice (`in N`).
    Periods(f64),
    Ticks(f64),
    Secs(f64),
}

/// A glide as written: how long it takes and the curve it follows.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Glide {
    time: GlideTime,
    curve: Curve,
}

impl Glide {
    const INSTANT: Glide = Glide {
        time: GlideTime::Instant,
        curve: Curve::Lin,
    };

    fn is_instant(self) -> bool {
        self.time == GlideTime::Instant
    }

    fn of(over: Option<&Over>) -> Result<Glide, LangErr> {
        let Some(o) = over else {
            return Ok(Glide::INSTANT);
        };
        Ok(Glide {
            curve: o.curve,
            ..Glide::of_value(&o.value, o.span)?
        })
    }

    // a length written as a value: a bare number is periods
    fn of_value(value: &Value, span: Span) -> Result<Glide, LangErr> {
        let time = match value {
            Value::Num(n) => GlideTime::Periods(eval_num(n)?),
            Value::Duration(n, unit) => {
                let n = eval_num(n)?;
                match unit {
                    DurUnit::Ticks => GlideTime::Ticks(n),
                    DurUnit::S => GlideTime::Secs(n),
                    DurUnit::Ms => GlideTime::Secs(n / 1e3),
                    DurUnit::Us => GlideTime::Secs(n / 1e6),
                    DurUnit::Ns => GlideTime::Secs(n / 1e9),
                    DurUnit::Frames => GlideTime::Secs(n / frame_rate()),
                    DurUnit::Hz => return Err(hz_is_a_rate(span)),
                }
            }
            _ => GlideTime::Instant,
        };
        Ok(Glide {
            time,
            curve: Curve::Lin,
        })
    }
}

/// E402: a depth in `st` or `c` on something that isn't pitch, or one that
/// is a time on something that isn't a delay's time (`timed_ok`).
pub(super) fn check_depth_unit(
    checked: &Checked,
    target: Option<&str>,
    now: Option<&str>,
    timed_ok: bool,
) -> Result<(), LangErr> {
    let Some(d) = checked.setting("depth") else {
        return Ok(());
    };
    // a random value's arguments count too
    let any = |is: fn(&Value) -> bool| match d.value {
        Value::Random(r) => match &r.kind {
            RandomKind::Roll { lo, hi, step } => [lo, hi].into_iter().chain(step.as_ref()).any(is),
            RandomKind::Pick(values) => values.iter().any(is),
        },
        v => is(v),
    };
    if any(|v| matches!(v, Value::Duration(..))) && !timed_ok {
        return Err(wrong_type(
            d.span,
            "a time is for a depth on a delay's time (to=d.time depth=4ms)",
        ));
    }
    if !any(|v| matches!(v, Value::Pitch(..))) || target.or(now) == Some("pitch") {
        return Ok(());
    }
    Err(wrong_type(
        d.span,
        "st and c are for a depth on pitch (to=pitch depth=7st)",
    ))
}

fn frame_rate() -> f64 {
    match sample_rate::get() {
        0 => 48_000.0,
        n => f64::from(n),
    }
}

/// What lowering produces: commands, and warnings for statements that
/// change nothing.
#[derive(Default)]
pub(super) struct Out {
    pub(super) cmds: Vec<Command>,
    pub(super) warns: Vec<LangErr>,
    /// What queries (`state`, `help`, `check`) answered.
    pub(super) texts: Vec<String>,
    /// Files `state … to NAME` will write, once the whole input lowered.
    pub(super) writes: Vec<Write>,
    /// How many statements that wait it holds the commands of itself, not in
    /// an entry (`EngineState::stage_end`): the entry it goes in takes them.
    pub(super) filed: u64,
    /// Where each statement of a `reroll` that waits ends in `cmds`, and how
    /// many were filed by then: each goes in an entry of its own.
    pub(super) cuts: Vec<(usize, u64)>,
    /// Entries due when the glide of a `reroll` ends, and in a line that doesn't
    /// wait those of a timer. They come after what the line does itself, and
    /// have no number yet.
    pub(super) late: Vec<Late>,
    /// The voices it made by copying one, whose recipes are theirs already.
    pub(super) copied: Vec<VoiceId>,
    /// The same for groups.
    copied_groups: Vec<GroupId>,
    /// Those voices of them whose original plays.
    playing: Vec<VoiceId>,
    /// The group it made last.
    made_group: Option<GroupId>,
}

impl Out {
    /// The commands as statements, each with how many filed ones it is; the
    /// late entries last. (`filed` is then what those hold themselves.)
    pub(super) fn take_statements(&mut self, es: &mut EngineState) -> Vec<(Vec<Command>, u64)> {
        let mut cmds = std::mem::take(&mut self.cmds);
        let mut out = Vec::new();
        let (mut at, mut taken) = (0, 0);
        for (end, filed) in std::mem::take(&mut self.cuts) {
            let rest = cmds.split_off(end - at);
            out.push((std::mem::replace(&mut cmds, rest), filed - taken));
            (at, taken) = (end, filed);
        }
        if !cmds.is_empty() {
            out.push((cmds, self.filed - taken));
        }
        out.extend(self.take_late(es));
        out
    }

    /// The late entries, their records filed after the others.
    pub(super) fn take_late(&mut self, es: &mut EngineState) -> Vec<(Vec<Command>, u64)> {
        let mut out = Vec::new();
        for (cmd, recs) in std::mem::take(&mut self.late) {
            es.stage_log.extend(recs);
            out.push((vec![cmd], 0));
        }
        out
    }
}

/// A statement with its values drawn, and how they were made.
struct Ready {
    stmt: Stmt,
    sets: Vec<Sets>,
    /// It had rolls.
    rolls: bool,
}

/// A file to write: where, the text, and where it was asked for.
pub(super) struct Write {
    pub(super) path: std::path::PathBuf,
    pub(super) text: String,
    pub(super) span: Span,
}

impl Out {
    // a Batch is flattened, so a chain is one Batch
    pub(super) fn push(&mut self, cmd: Command) {
        match cmd {
            Command::Batch(args) => self.cmds.extend(args.cmds),
            cmd => self.cmds.push(cmd),
        }
    }

    fn warn_unchanged(&mut self, span: Span, what: &str) {
        self.warns.push(LangErr::new(
            Code::ChangesNothing,
            span,
            format!("{what} is already as stated"),
        ));
    }
}

/// E407: something still reads what was asked to go.
fn in_use(span: Span, what: &str, path: &[Ident], users: &str) -> Errs {
    let name = path.last().map_or("", |i| i.name.as_str());
    LangErr::new(
        Code::InUse,
        span,
        format!("can't remove {what} '{name}': used by {users}"),
    )
    .into()
}

fn wrong_type(span: Span, msg: impl Into<String>) -> LangErr {
    LangErr::new(Code::WrongType, span, msg)
}

fn clock_ref_span(c: &ClockRef) -> Span {
    match c {
        ClockRef::Lit(l) => l.span,
        ClockRef::Path(p) => p.first().map(|i| i.span).unwrap_or_default(),
    }
}

/// The unit and interval a clock literal stands for.
fn clock_lit(c: &ClockLit) -> Res<(TempoUnit, f32)> {
    let v = eval_num(&c.n)?;
    if !(v.is_finite() && v > 0.0) {
        return Err(LangErr::new(
            Code::OutOfRange,
            c.span,
            format!("a clock rate must be above 0, not {v}"),
        )
        .into());
    }
    let Some(unit) = c.unit else {
        return Err(LangErr::new(Code::WrongType, c.span, "a clock needs a unit: ($x)b").into());
    };
    let (unit, v) = match unit {
        DurUnit::Ticks => (TempoUnit::Bpm, v),
        DurUnit::Ms => (TempoUnit::Millis, v),
        DurUnit::S => (TempoUnit::Millis, v * 1000.0),
        DurUnit::Us => (TempoUnit::Millis, v / 1000.0),
        DurUnit::Ns => (TempoUnit::Millis, v / 1.0e6),
        DurUnit::Frames => (TempoUnit::Samples, v),
        DurUnit::Hz => return Err(hz_is_a_rate(c.span).into()),
    };
    Ok((unit, v as f32))
}

/// The process kinds a block may hold that aren't built yet (their tasks
/// build them).
fn process_task(kind: Kind) -> Option<&'static str> {
    match kind {
        Kind::Wave => schema(kind).built,
        _ => None,
    }
}

/// The most steps one range may expand to.
const MAX_RANGE: f64 = 65_536.0;

/// A seq's timing feel from its settings: what a step uses when it has no
/// `%` or `~` of its own. Chance is a percentage; early and late are ticks.
#[derive(Clone, Copy, Debug)]
struct Feel {
    chance: f64,
    early: f64,
    late: f64,
}

impl Default for Feel {
    fn default() -> Self {
        Feel {
            chance: 100.0,
            early: 0.0,
            late: 0.0,
        }
    }
}

/// A seq's feel with the glide each of its values asked for (`over`):
/// chance, early, late.
#[derive(Clone, Copy, Debug)]
struct FeelSet {
    feel: Feel,
    glide: [Glide; 3],
}

impl Feel {
    fn of(values: [f32; 3]) -> Feel {
        Feel {
            chance: f64::from(values[0]),
            early: f64::from(values[1]),
            late: f64::from(values[2]),
        }
    }

    fn values(self) -> [f32; 3] {
        [self.chance as f32, self.early as f32, self.late as f32]
    }
}

/// What a seq already has for its steps.
struct Have<'a> {
    r#gen: Option<Euclid>,
    slots: Option<&'a SlotGen>,
    /// The steps of a seq that wasn't generated.
    written: &'a [SeqStep],
}

/// Where a seq's steps come from: the steps to put (if any), the generator
/// and the written grid and rotation the seq ends up with.
struct StepSource(Option<Vec<SeqStep>>, Option<Euclid>, Option<SlotGen>);

/// A generator's steps for a cycle of `period` ticks, with the seq-wide
/// `[chance, early, late]`. E403 if it has more hits than slots.
fn generated_steps(g: Euclid, period: u32, feel: [f32; 3], at: Span) -> Res<Vec<SeqStep>> {
    let grid = g.grid.unwrap_or(period);
    if g.hits > grid {
        let hint = match g.grid {
            Some(_) => "raise grid= or lower steps=".to_string(),
            None => format!("the grid is the cycle's {period} beats; raise 'in' or set grid="),
        };
        return Err(LangErr::new(
            Code::OutOfRange,
            at,
            format!("steps={} needs grid={} or more", g.hits, g.hits),
        )
        .with_hint(hint)
        .into());
    }
    let mut steps = g.steps(period);
    for s in &mut steps {
        s.chance = feel[0];
        s.early = feel[1];
        s.late = feel[2];
    }
    Ok(steps)
}

/// Whether two step lists hold the same positions and values (the marks
/// the steps wrote don't matter).
fn same_values(a: &[SeqStep], b: &[SeqStep]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(x, y)| {
            x.at == y.at && x.chance == y.chance && x.early == y.early && x.late == y.late
        })
}

/// Seconds in one tick of a clock.
pub(super) fn tick_secs(unit: TempoUnit, interval: f32) -> f64 {
    let sr = match sample_rate::get() {
        0 => 48_000.0,
        n => f64::from(n),
    };
    let interval = f64::from(interval);
    match unit {
        TempoUnit::Bpm => 60.0 / interval,
        TempoUnit::Millis => interval / 1000.0,
        TempoUnit::Samples => interval / sr,
    }
}

/// The period of a clock, in ticks, for a bare `over N` (a clock has no `in`).
const CLOCK_PERIOD: u32 = 4;

/// A glide in frames of the voice's clock at this moment (0 = instant).
fn glide_frames(g: Glide, period: u32, tick_secs: f64) -> u32 {
    let secs = match g.time {
        GlideTime::Instant => return 0,
        GlideTime::Secs(s) => s,
        GlideTime::Ticks(t) => t * tick_secs,
        GlideTime::Periods(p) => p * f64::from(period) * tick_secs,
    };
    (secs * frame_rate()).round().max(0.0) as u32
}

/// A feel setting in ticks: a bare number or `b` is beats; time units are
/// converted with `tick` (seconds per tick of the seq's clock).
fn feel_ticks(value: &Value, tick: &dyn Fn() -> Res<f64>) -> Res<f64> {
    let (n, unit) = match value {
        Value::Num(n) => return Ok(eval_num(n)?),
        Value::Duration(n, unit) => (eval_num(n)?, *unit),
        _ => return Ok(0.0),
    };
    let secs = match unit {
        DurUnit::Ticks => return Ok(n),
        DurUnit::S => n,
        DurUnit::Ms => n / 1e3,
        DurUnit::Us => n / 1e6,
        DurUnit::Ns => n / 1e9,
        DurUnit::Frames => {
            let sr = match sample_rate::get() {
                0 => 48_000.0,
                n => f64::from(n),
            };
            n / sr
        }
        // the schema refuses hz and b before it gets here
        DurUnit::Hz => return Ok(0.0),
    };
    Ok(secs / tick()?)
}

/// A seq's steps in a cycle of `period` ticks: ranges expanded (inclusive,
/// step 1), positions checked against `1 <= p < period + 1` and stored
/// 0-based, marks read (`%` chance, `~` jitter), duplicates refused.
///
/// With a `grid` the numbers are slots of it: checked against `1 <= p < grid
/// + 1` and stored as slots (0-based); the caller places them on the cycle.
fn lower_steps(steps: &[&Step], period: u32, grid: Option<u32>, feel: Feel) -> Res<Vec<SeqStep>> {
    let mut errs: Vec<LangErr> = Vec::new();
    let mut out: Vec<SeqStep> = Vec::new();
    let size = grid.unwrap_or(period);
    let end = f64::from(size) + 1.0;

    for step in steps {
        let mut one = || -> Result<(), LangErr> {
            let at = eval_num(&step.at)?;
            let to = step.to.as_ref().map(eval_num).transpose()?.unwrap_or(at);
            if to < at {
                return Err(wrong_type(
                    step.span,
                    format!("a range runs upward, not {at}..{to}"),
                ));
            }
            if to - at >= MAX_RANGE {
                return Err(LangErr::new(
                    Code::OutOfRange,
                    step.span,
                    format!("a range holds at most {MAX_RANGE} steps"),
                ));
            }

            let chance = match &step.chance {
                Some(n) => {
                    let c = eval_num(n)?;
                    if !(0.0..=100.0).contains(&c) {
                        return Err(LangErr::new(
                            Code::OutOfRange,
                            n.span(),
                            format!("a chance is a percentage from 0 to 100, not {c}"),
                        ));
                    }
                    c
                }
                None => feel.chance,
            };
            let (early, late) = match &step.jitter {
                Some(n) => {
                    let a = eval_num(n)?;
                    if a < 0.0 {
                        return Err(LangErr::new(
                            Code::OutOfRange,
                            n.span(),
                            format!("a jitter can't be negative, not {a}"),
                        ));
                    }
                    (a, a)
                }
                None => (feel.early, feel.late),
            };

            let mut p = at;
            while p <= to + 1e-9 {
                if p < 1.0 {
                    let why = if p < 0.5 {
                        "counting starts at 1".to_string()
                    } else {
                        "the cycle starts at 1".to_string()
                    };
                    return Err(LangErr::new(
                        Code::StepOutsideCycle,
                        step.span,
                        format!("step {p}: {why}"),
                    ));
                }
                if p >= end {
                    let what = match grid {
                        Some(g) => format!("step {p} is outside the grid of {g} (1 to {g})"),
                        None => {
                            format!("step {p} is outside the cycle of {period} (1 to {period})")
                        }
                    };
                    return Err(LangErr::new(Code::StepOutsideCycle, step.span, what));
                }
                let at0 = (p - 1.0) as f32;
                if out.iter().any(|s| s.at == at0) {
                    return Err(wrong_type(step.span, format!("step {p} is listed twice")));
                }
                out.push(SeqStep {
                    at: at0,
                    chance: chance as f32,
                    early: early as f32,
                    late: late as f32,
                    own_chance: step.chance.is_some(),
                    own_jit: step.jitter.is_some(),
                });
                p += 1.0;
            }
            Ok(())
        };
        if let Err(e) = one() {
            errs.push(e);
        }
    }
    if errs.is_empty() {
        Ok(out)
    } else {
        Err(errs.into())
    }
}

// E410 for what the mirror can't take back yet if its line is dropped
/// E302: the object is there until the waiting line that removes it runs.
fn in_use_waiting(span: Span, name: &str) -> Errs {
    LangErr::new(
        Code::KindClash,
        span,
        format!("'{name}' is still in use: a waiting line removes it"),
    )
    .with_hint("name it differently, or create it in a line that waits too")
    .into()
}

fn cannot_stage_err(span: Span) -> LangErr {
    LangErr::new(
        Code::CannotWait,
        span,
        "that can't wait yet: buffers, tracks, removing an effect or a wave and moving onto a clock of its own are not staged",
    )
    .with_hint("do it before the wait, or at the prompt")
}

// whether `cmd` (or a command in a batch) loads `voice`
fn loads_voice(cmd: &Command, voice: VoiceId) -> bool {
    match cmd {
        Command::Load(a) => a.voice == voice,
        Command::Batch(b) => b.cmds.iter().any(|c| loads_voice(c, voice)),
        _ => false,
    }
}

impl CmdProcessor {
    /// Lowers a whole script into one command (a Batch if several), or
    /// the warnings as text if nothing needs the engine. On any error the
    /// mirror is restored (G3).
    pub(in crate::audio_processing::commands) fn lower_script(
        &mut self,
        script: &Script,
    ) -> Result<Parsed, Vec<LangErr>> {
        let snapshot = (self.engine_state.clone(), self.vars.clone());
        let runner_before = self.runner.clone();
        let clear_before = self.clear_requested;
        self.outbox.clear();
        self.silent = Default::default();
        let mut out = Out::default();
        for line in &script.lines {
            if let Err(Errs(errs)) = self.lower_line(line, &mut out) {
                (self.engine_state, self.vars) = snapshot;
                // the scripts that run follow the mirror
                self.runner = runner_before;
                self.clear_requested = clear_before;
                return Err(errs);
            }
        }
        out.warns.extend(self.silent_warnings());
        if !out.cmds.is_empty() || !self.vars.same_as(&snapshot.1) {
            self.withdraw_rounds(&mut out);
        }
        let Out {
            mut cmds,
            warns,
            mut texts,
            writes,
            ..
        } = out;
        self.send_shifters(&mut cmds);
        // the writes wait until every line lowered; a failed write is
        // reported but rolls nothing back (the mirror has the line)
        let (wrote, failed) = self.perform_writes(writes);
        texts.extend(wrote);
        if !failed.is_empty() {
            if cmds.is_empty() {
                return Err(failed);
            }
            texts.extend(failed.iter().map(ToString::to_string));
        }
        let warned: Vec<String> = warns.iter().map(ToString::to_string).collect();
        Ok(match cmds.len() {
            0 => Parsed::Local(
                texts
                    .into_iter()
                    .chain(warns.iter().map(ToString::to_string))
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
            n => {
                // the engine gets the commands; the answers of queries wait
                // for `submit` to print them
                texts.extend(warned);
                self.outbox = texts.join("\n");
                if n == 1 {
                    Parsed::Engine(cmds.remove(0))
                } else {
                    Parsed::Engine(Command::Batch(BatchArgs { cmds }))
                }
            }
        })
    }

    // puts the shifters the script made voices want in front of the other
    // commands, so they are in place before `pitch=` or `stretch=` moves; for
    // a voice the script loads, right after its `Load`. Every path that
    // queues lowered commands calls it (`apply_lines`, the runner's
    // segments), not just `lower_script`.
    pub(super) fn send_shifters(&mut self, cmds: &mut Vec<Command>) {
        for (voice, shifters) in self.owed_shifters() {
            let at = cmds
                .iter()
                .position(|c| loads_voice(c, voice))
                .map_or(0, |i| i + 1);
            cmds.insert(at, shifters);
        }
    }

    pub(super) fn lower_line(&mut self, line: &Line, out: &mut Out) -> Res<()> {
        self.settle_sides();
        if line.is_simple() && line.when.is_none() {
            for stmt in line.stmts() {
                self.lower_stmt(stmt, out)?;
                self.note_silent_starts(stmt, line.span);
            }
            // a random value that counts on its owner's clock follows it
            self.rnds_follow_owner_clocks(out);
            self.number_entries(line, out)?;
        } else {
            self.lower_timed(line, out)?;
            self.silent.forget_moves();
        }
        // what the line removed: pipes it emptied (W102), waiting lines it
        // dropped (W103)
        for (code, msg) in self.engine_state.settle_warnings() {
            out.warns.push(LangErr::new(code, line.span, msg));
        }
        self.settle_silent_starts();
        Ok(())
    }

    // The entries that a `reroll` leaves behind in a line that doesn't wait:
    // what changes when its glide ends, and its timer's.
    fn number_entries(&mut self, line: &Line, out: &mut Out) -> Res<()> {
        if self.engine_state.staging {
            return Ok(());
        }
        let late = out.take_late(&mut self.engine_state);
        if late.is_empty() {
            return Ok(());
        }
        let cmds: Vec<Command> = late.into_iter().flat_map(|(cmds, _)| cmds).collect();
        let limit = u64::from(self.engine_state.limits.scheduled);
        let count: u64 = cmds.iter().map(schedule_count).sum();
        if self.engine_state.scheduled_pending() + count > limit {
            return Err(LangErr::new(
                Code::LimitReached,
                line.span,
                format!("too many waiting lines ({limit})"),
            )
            .with_hint("wait for one to fire")
            .into());
        }
        let mut cmd = Command::Batch(BatchArgs { cmds });
        self.engine_state.note_scheduled(&line.text, &mut cmd);
        self.note_timers(&cmd);
        out.push(cmd);
        Ok(())
    }

    /// A line with `at`, `after`, `then`, `thenif` or `wait` (SCHED, PKa):
    /// each part is lowered like any other, in order, then the parts are
    /// wrapped so the engine holds them until their turn. Every check is
    /// here; the engine applies what arrives. The mirror takes the whole
    /// line's changes at once, so `state` shows them before they sound.
    fn lower_timed(&mut self, line: &Line, out: &mut Out) -> Res<()> {
        let when = line.when.as_ref();
        let n = line.parts.len();
        if let Some(when) = when {
            let beats = vars::eval(&self.vars_there(), &when.n)?;
            if !(beats.is_finite() && beats > 0.0) {
                return Err(LangErr::new(
                    Code::OutOfRange,
                    when.n.span(),
                    "the wait must be more than 0 beats",
                )
                .into());
            }
        }
        if let Some(Part::Wait(w)) = line.parts.last() {
            return Err(LangErr::new(
                Code::Unexpected,
                w.span,
                "wait needs 'then' and something to run; a wait of its own goes in a script",
            )
            .into());
        }
        for join in &line.joins {
            if let Join::WaitAnd(span) = join {
                out.warns.push(LangErr::new(
                    Code::WaitAnd,
                    *span,
                    "'and' after a wait means 'then'",
                ));
            }
        }
        // the statements that wait must be about objects
        for (i, part) in line.parts.iter().enumerate() {
            let Part::And(stmts) = part else { continue };
            if when.is_none() && i == 0 {
                continue;
            }
            for stmt in stmts {
                let span = match stmt {
                    Stmt::Object(_) | Stmt::Action(_) | Stmt::Reroll(_) => continue,
                    // the running script's own `end` waits like any statement
                    Stmt::End(e) if e.name.is_none() && e.after.is_none() => continue,
                    Stmt::End(e) => e.span,
                    Stmt::Let(l) => l.span,
                    Stmt::Source(s) => s.span,
                    // (E410 where it is lowered)
                    Stmt::Folder(f) if f.from.is_some() => continue,
                    Stmt::Folder(f) => f.span,
                    Stmt::Query(_) => when.map_or(line.span, |w| w.span),
                };
                return Err(LangErr::new(
                    Code::Unexpected,
                    span,
                    "only a statement about an object can wait, not a let, source or query",
                )
                .into());
            }
        }
        // the clock is judged before the line changes anything; a line that
        // waits may name what another waiting line makes
        let prev_staging = self.engine_state.staging;
        self.engine_state.staging = prev_staging || when.is_some();
        let counting = self.with_plans(|me| match when {
            Some(w) => match &w.by {
                Some(by) => me.by_clock(by).map(Some),
                None => Ok(match line.parts.first() {
                    Some(Part::And(stmts)) => stmts.first().and_then(|s| me.stmt_clock(s)),
                    _ => me.main_clock(),
                }),
            },
            None => Ok(None),
        });
        self.engine_state.staging = prev_staging;
        let counting = counting?;
        // a stopped clock never counts, so the line would never fire; a
        // paused one is fine, the line waits for `resume`
        if let (Some(t), Some(w)) = (counting, when)
            && self.clock_is_stopped(t)
        {
            let name = self.engine_state.name_of(AnyId::Tempo(t));
            let fix = match w.by {
                Some(_) => "count on a running clock",
                None => "add by main",
            };
            return Err(LangErr::new(
                Code::ClockOff,
                w.span,
                format!("clock '{name}' is off, so it can't count; {fix}"),
            )
            .into());
        }

        // each part against the mirror as the one before left it
        let mut lowered = Vec::with_capacity(n);
        let mut watched = Vec::with_capacity(n);
        let mut filed = Vec::with_capacity(n);
        for (i, part) in line.parts.iter().enumerate() {
            let waits_for = |j: usize| -> Span {
                match (j, when, line.joins.get(j.wrapping_sub(1))) {
                    (0, Some(w), _) => w.span,
                    (_, _, Some(Join::Then(s) | Join::ThenIf(s) | Join::WaitAnd(s))) => *s,
                    (_, Some(w), _) => w.span,
                    _ => line.span,
                }
            };
            match part {
                Part::And(stmts) => {
                    let mut each = Vec::with_capacity(stmts.len());
                    let mut count = 0;
                    let mut late = Vec::new();
                    for stmt in stmts {
                        let mut inner = Out::default();
                        // the right side of `then` and the lines of a
                        // segment may create and remove (PKb2); the first
                        // part of an `at` or `after` line may not
                        let prev = self.engine_state.staging;
                        let waits = prev || i > 0 || when.is_some();
                        self.engine_state.staging = waits;
                        let lowered_stmt = self.lower_stmt(stmt, &mut inner);
                        self.engine_state.staging = prev;
                        lowered_stmt?;
                        count += inner.filed;
                        out.warns.append(&mut inner.warns);
                        out.texts.append(&mut inner.texts);
                        late.append(&mut inner.late);
                        let parts = inner.take_statements(&mut self.engine_state);
                        let cmds = || parts.iter().flat_map(|(cmds, _)| cmds);
                        if i == 0 && when.is_some() && cmds().any(creates_or_removes) {
                            return Err(LangErr::new(
                                Code::CannotWait,
                                waits_for(i),
                                "creating or removing can't wait for a beat",
                            )
                            .with_hint("start it with 'then', or schedule a start instead")
                            .into());
                        }
                        if waits && cmds().any(cannot_stage) {
                            return Err(cannot_stage_err(waits_for(i)).into());
                        }
                        each.extend(parts);
                    }
                    let mut after = Out {
                        late,
                        ..Out::default()
                    };
                    each.extend(after.take_late(&mut self.engine_state));
                    // (the first part runs in its turn, the others wait)
                    if i == 0 && when.is_none() {
                        self.silent.keep_moves();
                    }
                    // what this part removed goes now, before a later part
                    // is given a freed ID: nothing of this line is a waiting
                    // line yet, so only older ones can be dropped (W103)
                    if i == 0 && when.is_none() && !self.engine_state.staging {
                        for (code, msg) in self.engine_state.settle_warnings() {
                            out.warns.push(LangErr::new(code, line.span, msg));
                        }
                    }
                    // as the part left it: what it removed isn't watched,
                    // what it made is, even under an ID it freed
                    let mut watch = watch_list(each.iter().flat_map(|(cmds, _)| cmds), i > 0);
                    watch.retain(|g| match g {
                        GlideRef::Object(id) => self.engine_state.has_object(*id),
                        _ => true,
                    });
                    watched.push(watch);
                    lowered.push(Lowered::Stmts(each));
                    filed.push(count);
                }
                Part::Wait(w) => {
                    let (tempo, ticks) = self.with_plans(|me| me.wait_ticks(w))?;
                    lowered.push(Lowered::Wait { tempo, ticks });
                    filed.push(0);
                    watched.push(Vec::new());
                }
            }
        }

        let mut chain = Chain::new(lowered, line.joins.clone(), watched, filed);
        // `own` statements of the first part wait for an entry to take them
        let (mut cmds, mut own) = chain.run(0);
        if cmds.is_empty() {
            return Ok(());
        }
        if let Some(w) = when {
            let Some(tempo) = counting else {
                return Err(LangErr::new(
                    Code::Unexpected,
                    w.span,
                    "this line has no clock to count on",
                )
                .with_hint("name one: ... at 4 by main")
                .into());
            };
            let beats = vars::eval(&self.vars_there(), &w.n)?;
            let when_spec = match w.word {
                WhenWord::At => WhenSpec::At {
                    tempo,
                    every: beats,
                },
                WhenWord::After => WhenSpec::After {
                    tempo,
                    ticks: beats,
                },
            };
            cmds = vec![Chain::schedule(when_spec, cmds, own)];
            own = 0;
        }
        // a segment of a timed script is numbered and counted as a whole by
        // the runner, once its lines are wrapped
        if self.runner.defer_numbering {
            out.filed += own;
            out.push(match cmds.len() {
                1 => cmds.remove(0),
                _ => Command::Batch(BatchArgs { cmds }),
            });
            return Ok(());
        }
        // every Schedule in the tree takes a slot in the engine's table
        let limit = u64::from(self.engine_state.limits.scheduled);
        let count: u64 = cmds.iter().map(schedule_count).sum();
        if self.engine_state.scheduled_pending() + count > limit {
            return Err(LangErr::new(
                Code::LimitReached,
                when.map_or(line.span, |w| w.span),
                format!("too many waiting lines ({limit})"),
            )
            .with_hint("wait for one to fire")
            .into());
        }
        let mut cmd = match cmds.len() {
            1 => cmds.remove(0),
            _ => Command::Batch(BatchArgs { cmds }),
        };
        // (a line `check` reads as if it waited: its first part is no entry's)
        self.engine_state.note_ran(own);
        self.engine_state.note_scheduled(&line.text, &mut cmd);
        self.note_timers(&cmd);
        out.push(cmd);
        Ok(())
    }

    /// Whether `t` is off, and no line that waits starts it.
    pub(super) fn clock_is_stopped(&self, t: TempoId) -> bool {
        let es = &self.engine_state;
        es.tempos
            .get(&t)
            .is_some_and(|r| r.run == ClockRun::Stopped)
            && !es.start_waits(t)
    }

    /// Runs `f` on the mirror as the lines that wait will leave it: for the
    /// clock another such line counts on.
    pub(super) fn with_plans<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        if self.engine_state.plans().next().is_none() {
            return f(self);
        }
        let now = self.engine_state.clone();
        self.engine_state.lay_plans();
        let planned = self.planned_vars_of(&now);
        let vars = std::mem::replace(&mut self.vars, planned);
        let out = f(self);
        self.vars = vars;
        self.engine_state = now;
        out
    }

    /// The session clock, which a `wait` counts on unless it says `by`.
    fn main_clock(&self) -> Option<TempoId> {
        self.engine_state.main_id()
    }

    /// The clock a `wait` counts on and how many of its ticks it lasts. A
    /// bare number and `b` are ticks (beats); the time units are clock time,
    /// turned into ticks at the clock's rate now.
    pub(super) fn wait_ticks(&self, w: &Wait) -> Res<(TempoId, f64)> {
        let tempo = self.wait_clock(w)?;
        let secs = |s: f64| -> Res<f64> {
            let Some(r) = self.engine_state.tempos.get(&tempo) else {
                return Err(wrong_type(w.span, "that has no clock to count on").into());
            };
            Ok(s / tick_secs(r.unit, r.interval))
        };
        let ticks = match &w.value {
            Value::Num(n) => vars::eval(&self.vars, n)?,
            Value::Duration(n, unit) => {
                let n = vars::eval(&self.vars, n)?;
                match unit {
                    DurUnit::Ticks => n,
                    DurUnit::S => secs(n)?,
                    DurUnit::Ms => secs(n / 1e3)?,
                    DurUnit::Us => secs(n / 1e6)?,
                    DurUnit::Ns => secs(n / 1e9)?,
                    DurUnit::Frames => secs(n / frame_rate())?,
                    DurUnit::Hz => return Err(hz_is_a_rate(w.span).into()),
                }
            }
            _ => 0.0,
        };
        if !(ticks.is_finite() && ticks > 0.0) {
            return Err(
                LangErr::new(Code::OutOfRange, w.span, "the wait must be more than 0").into(),
            );
        }
        Ok((tempo, ticks))
    }

    /// The clock a `wait` counts on: `main` or its `by`. It must be running.
    pub(super) fn wait_clock(&self, w: &Wait) -> Res<TempoId> {
        let tempo = match &w.by {
            Some(by) => self.by_clock(by)?,
            None => self.main_clock().ok_or_else(|| {
                LangErr::new(
                    Code::Unexpected,
                    w.span,
                    "there is no 'main' clock to wait on",
                )
                .with_hint("name one: wait 4 by clk")
            })?,
        };
        if self.clock_is_stopped(tempo) {
            let name = self.engine_state.name_of(AnyId::Tempo(tempo));
            return Err(LangErr::new(
                Code::ClockOff,
                w.span,
                format!("clock '{name}' is off, so it can't count; wait on a running clock"),
            )
            .into());
        }
        Ok(tempo)
    }

    /// The clock `by` names: a clock, or whatever clock a group, voice or
    /// seq reads.
    fn by_clock(&self, by: &ClockRef) -> Res<TempoId> {
        let ClockRef::Path(path) = by else {
            return Err(wrong_type(clock_ref_span(by), "'by' takes the name of a clock").into());
        };
        let named = lookup(&self.engine_state, path)?;
        self.named_clock(named)
            .ok_or_else(|| wrong_type(clock_ref_span(by), "that has no clock to count on").into())
    }

    /// The clock a named thing reads.
    fn named_clock(&self, named: Named) -> Option<TempoId> {
        let es = &self.engine_state;
        match named {
            Named::Clock(t) => Some(t),
            Named::Voice(v) => es.voices.get(&v).map(|r| r.tempo),
            Named::Group(g) => es.groups.get(&g).map(|r| r.tempo),
            Named::Buffer(b) => es.buffer_by_id(b).and_then(|r| r.clock),
            Named::Seq(p) | Named::Lfo(p) | Named::Env(p) => es.procs.get(&p).map(|r| r.tempo),
            Named::Fx {
                owner: FxOwner::Voice(v),
                ..
            } => es.voices.get(&v).map(|r| r.tempo),
            Named::Fx {
                owner: FxOwner::Group(g),
                ..
            } => es.groups.get(&g).map(|r| r.tempo),
            Named::Wave { voice, .. } => es.voices.get(&voice).map(|r| r.tempo),
            // a tuning has no clock of its own
            Named::Tuning(_) => None,
            Named::Vis(v) => es.vis_by_id(v).map(|r| r.tempo),
            Named::Packet(pk) => es
                .packets
                .get(&pk)
                .and_then(|p| p.seqs.first())
                .and_then(|p| es.procs.get(p))
                .map(|r| r.tempo),
        }
    }

    /// The clock of a statement's first target, if it names one that exists.
    fn stmt_clock(&self, stmt: &Stmt) -> Option<TempoId> {
        let path_clock = |t: &Target| match t {
            Target::Path(path) => (spread(&self.engine_state, path).first())
                .and_then(|path| lookup(&self.engine_state, path).ok())
                .and_then(|n| self.named_clock(n)),
            Target::Track(..) => None,
        };
        match stmt {
            Stmt::Object(o) => path_clock(&o.target),
            Stmt::Action(a) => match &a.targets {
                ActionTargets::List(list) => list.first().and_then(path_clock),
                ActionTargets::All(_) => self.every_target().first().and_then(|t| match *t {
                    Eng::Tempo(t) => Some(t),
                    Eng::Voice(v) => self.engine_state.voices.get(&v).map(|r| r.tempo),
                    Eng::Group(g) => self.engine_state.groups.get(&g).map(|r| r.tempo),
                }),
            },
            _ => None,
        }
    }

    // A statement of a line that waits is filed as it lowers (PKb2): what it
    // makes and removes in the mirror, until its entry is numbered.
    fn lower_stmt(&mut self, stmt: &Stmt, out: &mut Out) -> Res<()> {
        // (these file what they do themselves)
        match stmt {
            Stmt::Reroll(r) => return self.lower_reroll(r, out),
            Stmt::Let(l) => return self.lower_let(l, out),
            _ => {}
        }
        if !self.engine_state.staging {
            return self.lower_stmt_now(stmt, out);
        }
        // one that changes no object is done now (a `state` when the line runs)
        let state = matches!(stmt, Stmt::Query(Query::State(..)));
        if matches!(stmt, Stmt::Query(_) | Stmt::Source(_)) && !state {
            return self.lower_stmt_now(stmt, out);
        }
        // `$x` is what the lines before it will have made it
        let planned = self.planned_vars();
        let vars = std::mem::replace(&mut self.vars, planned);
        let done = match self.split(stmt) {
            Ok(None) => self.filed(out, |me, out| me.lower_stmt_now(stmt, out)),
            Ok(Some(each)) => self.lower_split(each, out),
            Err(e) => Err(e),
        };
        self.vars = vars;
        done
    }

    // A statement that waits for a voice in several groups is one for each, as
    // if they were written out with `and`: one that is gone by then takes only
    // its own with it. None if it isn't about such a voice.
    fn split(&mut self, stmt: &Stmt) -> Res<Option<Vec<Ready>>> {
        self.with_plans(|me| {
            let es = &me.engine_state;
            match stmt {
                Stmt::Object(o) if voice_paths(es, o).len() > 1 => {
                    let ready = me.ready(stmt)?;
                    let Stmt::Object(o) = &ready.stmt else {
                        return Ok(None);
                    };
                    let Target::Path(from) = &o.target else {
                        return Ok(None);
                    };
                    let one = |path: Vec<Ident>| Ready {
                        sets: ready.sets.iter().map(|s| s.moved(from, &path)).collect(),
                        stmt: Stmt::Object(Object {
                            target: Target::Path(path),
                            ..o.clone()
                        }),
                        rolls: ready.rolls,
                    };
                    let paths = voice_paths(&me.engine_state, o);
                    Ok(Some(paths.into_iter().map(one).collect()))
                }
                Stmt::Action(a) => {
                    let ActionTargets::List(list) = &a.targets else {
                        return Ok(None);
                    };
                    let all = spread_targets(es, list);
                    if all.len() == list.len() {
                        return Ok(None);
                    }
                    let one = |t: Target| Ready {
                        stmt: Stmt::Action(Action {
                            targets: ActionTargets::List(vec![t]),
                            ..a.clone()
                        }),
                        sets: Vec::new(),
                        rolls: false,
                    };
                    Ok(Some(all.into_iter().map(one).collect()))
                }
                _ => Ok(None),
            }
        })
    }

    fn lower_split(&mut self, each: Vec<Ready>, out: &mut Out) -> Res<()> {
        let (n, warned) = (each.len(), out.warns.len());
        for one in each {
            self.as_statement(out, |me, out| me.lower_ready(one, out))?;
        }
        said_once(&mut out.warns, warned, n);
        Ok(())
    }

    /// Files what `f` does in the mirror until its entry is numbered.
    fn filed(&mut self, out: &mut Out, f: impl FnOnce(&mut Self, &mut Out) -> Res<()>) -> Res<()> {
        let mark = self.engine_state.stage_begin();
        let n = out.cmds.len();
        if let Err(e) = f(self, out) {
            self.engine_state.stage_abort(mark);
            return Err(e);
        }
        // a voice that doesn't exist yet gets its shifters with the statement
        // that makes it want them
        for (_, cmd) in self.owed_shifters_pending() {
            out.cmds.push(cmd);
        }
        if self.engine_state.stage_end(mark, &out.cmds[n..]) {
            out.filed += 1;
            // the mirror hears from the entry when it is due
            if out.cmds.len() == n {
                out.cmds
                    .push(Command::Batch(BatchArgs { cmds: Vec::new() }));
            }
        }
        Ok(())
    }

    fn lower_stmt_now(&mut self, stmt: &Stmt, out: &mut Out) -> Res<()> {
        let ready = self.ready(stmt)?;
        self.lower_ready(ready, out)
    }

    fn ready(&mut self, stmt: &Stmt) -> Res<Ready> {
        // `$x` and `(expr)` become plain numbers first
        let mut stmt = stmt.clone();
        let mut sets = roll::take_sets(&mut stmt, &self.vars);
        vars::substitute(&self.vars, &mut stmt)?;
        // then the rolls
        let rolls = self.draw_rolls(&mut stmt)?;
        roll::put_values(&stmt, &mut sets);
        if let Stmt::Object(o) = &mut stmt {
            shorten_target(&self.engine_state, o);
            roll::spread_pipes(&self.engine_state, o, &mut sets);
        }
        Ok(Ready { stmt, sets, rolls })
    }

    fn lower_ready(&mut self, ready: Ready, out: &mut Out) -> Res<()> {
        let (places, at) = match &ready.stmt {
            Stmt::Object(o) => (true, Some(o.span)),
            Stmt::Action(_) => (true, None),
            _ => (false, None),
        };
        // (one that waiting lines made is no fault of this line)
        let at = at.filter(|_| self.engine_state.clock_circle().is_none());
        self.lower_parts(ready, out)?;
        if places {
            for cmd in self.settle_follow() {
                out.push(cmd);
            }
        }
        if let Some(span) = at
            && let Some(t) = self.engine_state.clock_circle()
        {
            let es = &self.engine_state;
            let name = match t {
                TempoTarget::Voice(v) => es.display_name(v).unwrap_or_default(),
                TempoTarget::Group(g) => es.group_path(g).unwrap_or_default(),
                TempoTarget::Proc(_) => String::new(),
            };
            let text = format!("'{name}' would follow itself");
            return Err(LangErr::new(Code::WrongType, span, text).into());
        }
        Ok(())
    }

    fn lower_parts(&mut self, ready: Ready, out: &mut Out) -> Res<()> {
        let Ready { stmt, sets, rolls } = ready;
        match &stmt {
            Stmt::Object(o) => {
                let warned = out.warns.len();
                self.lower_each(o, &sets, out)?;
                if rolls {
                    // another draw of the same value isn't news
                    let mut i = 0;
                    out.warns.retain(|w| {
                        i += 1;
                        i <= warned || w.code != Code::ChangesNothing
                    });
                }
                Ok(())
            }
            Stmt::Action(a) => self.lower_action(a, out),
            // (`lower_stmt` takes them)
            Stmt::Let(_) | Stmt::Reroll(_) => Ok(()),
            Stmt::Source(s) => self.lower_source(s, out),
            Stmt::Folder(f) => self.lower_folder(f, out),
            Stmt::End(e) => self.lower_end(e, out),
            Stmt::Query(Query::Quit) => {
                out.push(Command::Quit(QuitArgs {}));
                Ok(())
            }
            Stmt::Query(Query::Clear) => {
                // only a line typed at the prompt clears the window; a
                // sourced file (or --script) has its file on the stack
                if self.src_stack.is_empty() {
                    self.clear_requested = true;
                }
                Ok(())
            }
            Stmt::Query(Query::State(path, to)) => {
                // (a name that isn't there is an error now, also in a line that waits)
                let text = self.state_answer(path.as_deref(), to.is_none())?;
                if self.engine_state.staging {
                    let to = to.as_ref().map(|to| (self.write_target(to), to.span()));
                    let side = crate::audio_processing::commands::edits::Side::State(
                        path.clone(),
                        to,
                        Box::new(self.vars.clone()),
                    );
                    self.engine_state.side_do(side);
                    return Ok(());
                }
                match to {
                    None => out.texts.push(text),
                    Some(to) => out.writes.push(Write {
                        path: self.write_target(to),
                        text,
                        span: to.span(),
                    }),
                }
                Ok(())
            }
            Stmt::Query(Query::Help(topic)) => {
                out.texts.push(super::help::help(topic.as_ref())?);
                Ok(())
            }
            Stmt::Query(Query::Check(path)) => {
                let warns = self.check_written(path)?;
                let mut text = String::from("ok");
                for w in &warns {
                    text.push('\n');
                    text.push_str(&w.to_string());
                }
                out.texts.push(text);
                Ok(())
            }
        }
    }

    /// Lowers an object statement for each voice it means (`stab` in two
    /// groups is two voices), and keeps the recipes of its values.
    fn lower_each(&mut self, o: &Object, sets: &[Sets], out: &mut Out) -> Res<()> {
        let paths = voice_paths(&self.engine_state, o);
        let from = match &o.target {
            Target::Path(from) if !paths.is_empty() => from,
            _ => {
                let before = self.recipe_objects(sets);
                self.lower_object(o, out)?;
                self.keep_recipes(sets, &before, out);
                return Ok(());
            }
        };
        let mut o = o.clone();
        let warned = out.warns.len();
        for path in &paths {
            let sets: Vec<Sets> = sets.iter().map(|s| s.moved(from, path)).collect();
            o.target = Target::Path(path.clone());
            let before = self.recipe_objects(&sets);
            self.lower_object(&o, out)?;
            self.keep_recipes(&sets, &before, out);
        }
        said_once(&mut out.warns, warned, paths.len());
        Ok(())
    }

    /// What `state` answers; `shown` if it is printed.
    fn state_answer(&self, path: Option<&[Ident]>, shown: bool) -> Res<String> {
        let mut text = self.state_text(path)?;
        // the scripts that are running, as a comment (the output stays valid
        // input)
        if shown && path.is_none() {
            text.push_str(&self.runner.describe());
        }
        Ok(text)
    }

    // ---- rolls ----

    /// Draws the rolls of `stmt`; false if it has none. The line is tried with
    /// every end and value first, so that an error never depends on the draw.
    fn draw_rolls(&mut self, stmt: &mut Stmt) -> Res<bool> {
        let tries = roll::tries(stmt)?;
        if tries == 0 {
            return Ok(false);
        }
        let es = &self.engine_state;
        let voice = matches!(stmt, Stmt::Object(Object { target: Target::Path(p), .. })
            if matches!(lookup(es, &spread(es, p)[0]), Ok(Named::Voice(_))));
        for i in 0..tries {
            let mut tried = stmt.clone();
            roll::draw_all(&mut tried, voice, &mut Dice::Try(i))?;
            let Stmt::Object(o) = &mut tried else {
                continue;
            };
            roll::spread_pipes(&self.engine_state, o, &mut []);
            let before = (
                self.engine_state.clone(),
                self.silent.clone(),
                self.checking,
            );
            self.checking = true;
            let result = self.lower_each(o, &[], &mut Out::default());
            (self.engine_state, self.silent, self.checking) = before;
            result?;
        }
        roll::draw_all(stmt, voice, &mut Dice::new())?;
        Ok(true)
    }

    // the object a statement is about, as the mirror stands
    fn recipe_object(&self, s: &Sets) -> Option<(RecipeOf, Kind)> {
        s.paths.iter().find_map(|path| {
            let named = lookup(&self.engine_state, path).ok()?;
            let kind = match s.kind {
                Some(Kind::Morph) if named.kind() == Kind::Vis => Kind::Morph,
                Some(k) if k != named.kind() => return None,
                _ => named.kind(),
            };
            let id = match named {
                Named::Packet(p) => RecipeOf::Packet(p),
                Named::Vis(v) => RecipeOf::Vis(v),
                named => RecipeOf::Object(any_id(named)),
            };
            Some((id, kind))
        })
    }

    fn recipe_objects(&self, sets: &[Sets]) -> Vec<Option<RecipeOf>> {
        if self.engine_state.recipes.is_empty() {
            return Vec::new();
        }
        let of = |s: &Sets| self.recipe_object(s).map(|(id, _)| id);
        sets.iter().map(of).collect()
    }

    /// Writes down how the values a statement set were made, and ends the
    /// recipes of those it set plainly. `before`: the objects that were there.
    fn keep_recipes(&mut self, sets: &[Sets], before: &[Option<RecipeOf>], out: &mut Out) {
        let rolled = |s: &Sets| s.sets.iter().any(|x| x.recipe.is_some());
        if self.engine_state.recipes.is_empty() && !sets.iter().any(rolled) {
            return;
        }
        let mut sets = sets.to_vec();
        for i in 0..sets.len() {
            let Some((id, kind)) = self.recipe_object(&sets[i]) else {
                continue;
            };
            // an ID can be used again
            let copied = match id {
                RecipeOf::Object(AnyId::Voice(v)) => out.copied.contains(&v),
                RecipeOf::Object(AnyId::Group(g)) => out.copied_groups.contains(&g),
                _ => false,
            };
            if before.get(i).copied().flatten() != Some(id) && !copied {
                self.engine_state.recipes.forget(id);
            }
            // a packet's `on` and `in` are its seqs'
            if let RecipeOf::Packet(pk) = id {
                let shared = |p: &SetPart| matches!(p, SetPart::On | SetPart::In);
                let of_seqs: Vec<_> = (sets[i].sets.iter())
                    .filter(|x| shared(&x.part))
                    .cloned()
                    .collect();
                sets[i].sets.retain(|x| !shared(&x.part));
                let block = i + 1..i + 1 + sets[i].block;
                if block.is_empty() {
                    let seqs = self.engine_state.packets.get(&pk).map(|p| p.seqs.clone());
                    for p in seqs.unwrap_or_default() {
                        let of = RecipeOf::Object(AnyId::Proc(p));
                        of_seqs
                            .iter()
                            .for_each(|x| self.keep(of, Kind::Seq, x, out));
                    }
                }
                for seq in &mut sets[block] {
                    for x in &of_seqs {
                        if !seq.sets.iter().any(|own| own.part == x.part) {
                            seq.sets.push(x.clone());
                        }
                    }
                }
            }
            for x in &sets[i].sets {
                self.keep(id, kind, x, out);
            }
        }
    }

    fn keep(&mut self, id: RecipeOf, kind: Kind, x: &roll::Set, out: &mut Out) {
        let known = |specs: &'static [SettingSpec], name: &str| {
            (specs.iter())
                .find(|s| s.name == name || (name.len() == 1 && name.starts_with(s.short)))
                .map(|s| s.name)
        };
        let part = match &x.part {
            SetPart::Setting(n) => known(schema(kind).settings, n).map(RecipePart::Setting),
            SetPart::Receiver(i, n) => {
                known(&MELO_SETTINGS, n).map(|n| RecipePart::Receiver(*i, n))
            }
            SetPart::In => Some(RecipePart::In),
            SetPart::On => Some(RecipePart::On),
            SetPart::Clock => Some(RecipePart::Clock),
            SetPart::Steps => Some(RecipePart::Steps),
            SetPart::Notes(i) => Some(RecipePart::Notes(*i)),
        };
        let Some(part) = part else { return };
        self.drop_late(id, part, out);
        let recipes = &mut self.engine_state.recipes;
        // what this takes the place of
        const TUNINGS: [&str; 3] = ["edo", "ratios", "cents"];
        let gone: &[RecipePart] = match (kind, part) {
            (Kind::Wave, RecipePart::Setting("freq")) => &[RecipePart::Setting("ratio")],
            (Kind::Wave, RecipePart::Setting("ratio")) => &[RecipePart::Setting("freq")],
            (Kind::Seq, RecipePart::Setting("jitter")) => {
                &[RecipePart::Setting("early"), RecipePart::Setting("late")]
            }
            (Kind::Seq, RecipePart::Setting("early" | "late")) => &[RecipePart::Setting("jitter")],
            (Kind::Seq, RecipePart::Setting("steps")) => &[RecipePart::Steps],
            (Kind::Seq, RecipePart::Steps) => &[RecipePart::Setting("steps")],
            _ => &[],
        };
        for g in gone {
            recipes.set(id, *g, None);
        }
        if let (Kind::Tuning, RecipePart::Setting(name)) = (kind, part)
            && TUNINGS.contains(&name)
        {
            for t in TUNINGS {
                recipes.set(id, RecipePart::Setting(t), None);
            }
        }
        let recipe = x.recipe.as_ref().map(|text| Recipe {
            value: x.value.clone(),
            text: text.clone(),
            again: false,
        });
        recipes.set(id, part, recipe);
    }

    // ---- errors ----

    /// A family error from a typed core, with the statement's position.
    fn cmd_err(&self, e: CmdErr, span: Span) -> LangErr {
        match e {
            CmdErr::LimitReached { kind, limit } => LangErr::new(
                Code::LimitReached,
                span,
                format!("too many {kind} (limit {limit})"),
            ),
            CmdErr::QueueFull => LangErr::new(Code::QueueFull, span, "command queue full"),
            e @ CmdErr::NotCreatedYet { .. } => {
                LangErr::new(Code::NotCreatedYet, span, e.to_string())
                    .with_hint("it would change clock too: wait for the line that creates it")
            }
            CmdErr::NoItem { ty, name } if ty == "track" => {
                LangErr::new(Code::UnknownName, span, format!("unknown track '{name}'"))
                    .with_suggestion(&name, self.engine_state.tracks.keys().map(String::as_str))
            }
            other => LangErr::new(Code::WrongType, span, other.to_string()),
        }
    }

    // ---- objects ----

    /// Lowers an object statement; true if it changed something.
    fn lower_object(&mut self, o: &Object, out: &mut Out) -> Res<bool> {
        if let Some((kind, span)) = o.kind
            && let Some(task) = schema(kind).built
        {
            return Err(not_built(span, &format!("'{}'", kind_word(kind)), task).into());
        }
        if matches!(o.kind, Some((Kind::Morph, _))) {
            return self.lower_morph(o, out);
        }
        let path = match &o.target {
            Target::Path(path) => path,
            Target::Track(name, span) => return self.lower_track(o, name, *span, out),
        };
        let Some(name) = path.last() else {
            return Err(wrong_type(o.span, "a statement needs a name").into());
        };

        // a seq is named by a path through its owner, so it has its own rules
        if matches!(o.kind, Some((Kind::Seq, _))) {
            return self.lower_seq_stmt(o, None, out);
        }
        // so is a packet
        if matches!(o.kind, Some((Kind::Packet, _))) {
            return self.lower_packet_stmt(o, None, out);
        }
        // and an effect
        if matches!(o.kind, Some((Kind::Fx(_), _))) {
            return self.lower_fx_stmt(o, None, out);
        }
        // and a wave
        if matches!(o.kind, Some((Kind::Wave, _))) {
            return self.lower_wave_stmt(o, None, out);
        }
        // and an lfo
        if matches!(o.kind, Some((Kind::Lfo, _))) {
            return self.lower_lfo_stmt(o, None, out);
        }
        // and an env
        if matches!(o.kind, Some((Kind::Env, _))) {
            return self.lower_env_stmt(o, None, out);
        }

        let found = match lookup(&self.engine_state, path) {
            // a voice in several groups
            Err(e) if e.code == Code::AmbiguousPath && o.kind.is_some() => {
                match voices_named(&self.engine_state, &name.name).first() {
                    Some(&v) if path.len() == 1 => Ok(Named::Voice(v)),
                    _ => Err(e),
                }
            }
            found => found,
        };
        // a name whose object waits for its removal is still in use (PKb3)
        if let Ok(n) = &found
            && o.kind.is_some()
            && o.items
                .iter()
                .any(|i| matches!(i, Item::From(..) | Item::FromName(_)))
            && !self.engine_state.staging
            && self.engine_state.in_limbo(any_id(*n))
        {
            return Err(LangErr::new(
                Code::KindClash,
                name.span,
                format!("'{}' is still in use: a waiting line removes it", name.name),
            )
            .with_hint("name it differently, or create it in a line that waits too")
            .into());
        }
        if let Ok(Named::Tuning(t)) = &found
            && !self.engine_state.staging
            && self.engine_state.in_limbo(AnyId::Tuning(*t))
        {
            return Err(in_use_waiting(name.span, &name.name));
        }
        if let Ok(Named::Clock(t)) = &found
            && matches!(o.kind, Some((Kind::Clock, _)))
            && !self.engine_state.staging
            && self.engine_state.in_limbo(AnyId::Tempo(*t))
        {
            return Err(in_use_waiting(name.span, &name.name));
        }
        let (kind, existing) = match (o.kind, found) {
            (None, Ok(n)) => (n.kind(), Some(n)),
            (Some((k, _)), Ok(n)) if n.kind() == k => (k, Some(n)),
            (Some((k, _)), Ok(n)) => {
                return Err(LangErr::new(
                    Code::KindClash,
                    name.span,
                    format!(
                        "'{}' is already {}, not {}",
                        name.name,
                        article(n.kind()),
                        article(k)
                    ),
                )
                .into());
            }
            (Some((k, _)), Err(e))
                if path.len() == 1
                    && (e.code == Code::UnknownName
                        // a vis that a waiting line will make gives way
                        || only_vis_waits(&self.engine_state, name)) =>
            {
                (k, None)
            }
            (_, Err(e)) => return Err(e.into()),
        };

        // `kick.beat ...`: an update of a seq
        if kind == Kind::Seq {
            return self.lower_seq_stmt(o, None, out);
        }
        if kind == Kind::Packet {
            return self.lower_packet_stmt(o, None, out);
        }
        if kind == Kind::Lfo {
            return self.lower_lfo_stmt(o, None, out);
        }
        if kind == Kind::Env {
            return self.lower_env_stmt(o, None, out);
        }
        if matches!(existing, Some(Named::Fx { .. })) {
            return self.lower_fx_stmt(o, None, out);
        }
        if matches!(existing, Some(Named::Wave { .. })) {
            return self.lower_wave_stmt(o, None, out);
        }

        if let Some(receivers) = &o.pipe {
            let span = receivers.first().map_or(o.span, |r| r.kind.1);
            return Err(wrong_type(span, format!("{} takes no pipe", kind_word(kind))).into());
        }

        let creating = existing.is_none();
        if creating {
            check_new(&self.engine_state, name)?;
        }
        let sc = schema(kind);
        let checked = check_items(sc, &name.name, &o.items, creating, o.span)?;

        let changed = match (kind, existing) {
            (Kind::Clock, e) => self.lower_clock(o, name, &checked, e, out)?,
            (Kind::Voice, e) => {
                let id = match e {
                    Some(Named::Voice(v)) => Some(v),
                    _ => None,
                };
                self.lower_voice(o, name, &checked, id, out)?
            }
            (Kind::Group, e) => {
                let id = match e {
                    Some(Named::Group(g)) => Some(g),
                    _ => None,
                };
                self.lower_group(o, name, &checked, id, out)?
            }
            (Kind::Buffer, e) => {
                let id = match e {
                    Some(Named::Buffer(b)) => Some(b),
                    _ => None,
                };
                self.lower_buffer(o, name, &checked, id, out)?
            }
            (Kind::Tuning, e) => {
                let id = match e {
                    Some(Named::Tuning(t)) => Some(t),
                    _ => None,
                };
                self.lower_tuning(name, &checked, id, o.span, out)?
            }
            (Kind::Vis, e) => {
                let id = match e {
                    Some(Named::Vis(v)) => Some(v),
                    _ => None,
                };
                self.lower_vis(o, name, &checked, id, out)?
            }
            (k, _) => {
                let task = schema(k).built.unwrap_or("LANGc");
                return Err(not_built(o.span, &format!("'{}'", kind_word(k)), task).into());
            }
        };
        if !changed {
            out.warn_unchanged(o.span, &format!("'{}'", name.name));
        }
        Ok(changed)
    }

    /// `track "name" from "path" [format= rate= channels=]`: imports a file as
    /// a track; restating an existing track with another file swaps its
    /// samples (and those of every voice playing it). True if it changed
    /// anything.
    fn lower_track(&mut self, o: &Object, name: &str, name_span: Span, out: &mut Out) -> Res<bool> {
        if let Some((k, kind_span)) = o.kind
            && k != Kind::Track
        {
            return Err(
                wrong_type(kind_span, format!("'{}' can't be a track", kind_word(k))).into(),
            );
        }
        if name.is_empty() {
            return Err(wrong_type(name_span, "a track needs a name").into());
        }
        if o.block.is_some() || o.pipe.is_some() {
            return Err(wrong_type(o.span, "a track takes no block or pipe").into());
        }
        let existing = self.engine_state.tracks.get(name).map(|t| t.source.clone());
        let checked = check_items(
            schema(Kind::Track),
            name,
            &o.items,
            existing.is_none(),
            o.span,
        )?;
        let word = |n: &str| match checked.setting(n).map(|s| s.value) {
            Some(Value::Word(w)) => Some(w.name.clone()),
            _ => None,
        };
        let number = |n: &str| match checked.setting(n).map(|s| s.value) {
            Some(Value::Num(v)) => eval_num(v).ok().map(|v| v as u32),
            _ => None,
        };

        let Some((from, from_span)) = checked.from else {
            // only an existing track gets here, since a new one needs `from`
            if let Some(s) = checked.settings.first() {
                return Err(wrong_type(
                    s.span,
                    format!("{} needs 'from \"file\"' with it", s.spec.name),
                )
                .into());
            }
            out.warn_unchanged(o.span, &format!("'{name}'"));
            return Ok(false);
        };
        let source = TrackSource {
            written: from.to_string(),
            path: self.track_path(from),
            format: word("format"),
            rate: number("rate"),
            channels: number("channels"),
        };
        if let Some(Some(old)) = &existing
            && *old == source
        {
            out.warn_unchanged(o.span, &format!("'{name}'"));
            return Ok(false);
        }
        let given = source.raw_params();
        if given != RawParams::default() && !is_raw_path(&source.path) {
            let at = checked.settings.first().map_or(from_span, |s| s.span);
            return Err(wrong_type(
                at,
                "format, rate and channels are for raw PCM (.raw, .pcm or no extension)",
            )
            .into());
        }
        // decoding happens here, on the command thread (REQ-040)
        let file = read_track(
            name,
            &source.path,
            given,
            engine_rate(),
            self.engine_state.out_channels() as u32,
        )
        .map_err(|why| {
            LangErr::new(
                Code::ImportFailed,
                from_span,
                format!("could not import '{}': {why}", source.path.display()),
            )
        })?;
        if existing.is_none() {
            let cmd = self
                .engine_state
                .add_track_command(file, Some(source))
                .map_err(|e| self.cmd_err(e, name_span))?;
            out.push(cmd);
        } else {
            for cmd in self.reimport_track(name, file, source) {
                out.push(cmd);
            }
        }
        Ok(true)
    }

    /// `rescan`: imports the assets whose names aren't tracks yet, in one
    /// batch; the capacity is checked first.
    fn lower_rescan(&mut self, span: Span, out: &mut Out) -> Res<()> {
        self.import_new("rescan", span, out)
    }

    // `word` is what the user wrote
    fn import_new(&mut self, word: &str, span: Span, out: &mut Out) -> Res<()> {
        let fail = |why: String| LangErr::new(Code::ImportFailed, span, why);
        let Some(dir) = self.engine_state.assets_dir().map(ToOwned::to_owned) else {
            return Err(fail("there is no assets folder to scan".to_string()).into());
        };
        let assets = scan_assets(&dir)
            .map_err(|e| fail(format!("could not scan '{}': {e}", dir.display())))?;
        let new: Vec<_> = assets
            .into_iter()
            .filter(|a| !self.engine_state.tracks.contains_key(&a.name))
            .collect();
        if new.is_empty() {
            out.texts.push(format!("{word}: no new files"));
            return Ok(());
        }
        let free = self.engine_state.free_track_slots() as usize;
        if new.len() > free {
            return Err(LangErr::new(
                Code::LimitReached,
                span,
                format!(
                    "too many tracks (limit {}): {} new files, room for {free}",
                    self.engine_state.ids.tracks.limit(),
                    new.len()
                ),
            )
            .into());
        }
        let files = load_assets(&new, engine_rate(), self.engine_state.out_channels() as u32)
            .map_err(|e| fail(format!("could not load from '{}': {e}", dir.display())))?;
        let mut names = Vec::with_capacity(files.len());
        for file in files {
            names.push(file.file_name.clone());
            let cmd = self
                .engine_state
                .add_track_command(file, None)
                .map_err(|e| self.cmd_err(e, span))?;
            out.push(cmd);
        }
        out.texts.push(format!(
            "{word}: {} new ({})",
            names.len(),
            names.join(", ")
        ));
        Ok(())
    }

    /// `remove "name"`: refused while voices play the track.
    fn remove_track(&mut self, name: &str, span: Span) -> Res<Command> {
        let es = &self.engine_state;
        let Some(repr) = es.tracks.get(name) else {
            return Err(
                LangErr::new(Code::UnknownName, span, format!("unknown track '{name}'"))
                    .with_suggestion(name, es.tracks.keys().map(String::as_str))
                    .into(),
            );
        };
        let users: Vec<String> = es
            .voices_using_track(repr.id)
            .into_iter()
            .filter_map(|v| es.display_name(v))
            .chain(es.reverbs_using_track(name))
            .collect();
        if !users.is_empty() {
            return Err(LangErr::new(
                Code::InUse,
                span,
                format!("can't remove track '{name}': used by {}", users.join(", ")),
            )
            .with_hint("remove those first (remove kick)")
            .into());
        }
        // checked above, so the track is there
        self.engine_state
            .drop_track_command(name)
            .ok_or_else(|| wrong_type(span, "that track is gone").into())
    }

    fn lower_clock(
        &mut self,
        o: &Object,
        name: &Ident,
        checked: &Checked,
        existing: Option<Named>,
        out: &mut Out,
    ) -> Res<bool> {
        if let Some(Named::Clock(t)) = existing {
            let Some(lit) = checked.clock else {
                return Ok(false);
            };
            let (unit, interval) = clock_lit(lit)?;
            // a glide needs a clock that has started; a paused one waits for
            // `resume`. The engine never refuses (README 1.2), so this is the
            // only check.
            if lit.over.is_some() && self.clock_is_stopped(t) {
                return Err(LangErr::new(
                    Code::ClockOff,
                    lit.span,
                    format!("clock '{}' is stopped, so it can't glide", name.name),
                )
                .with_hint("start it first, or change the rate without over")
                .into());
            }
            let same = self
                .engine_state
                .tempos
                .get(&t)
                .is_some_and(|r| r.unit == unit && r.interval == interval);
            if same {
                return Ok(false);
            }
            // the beat position carries on; seqs on it neither skip nor repeat
            let (frames, curve) = match lit.over.as_ref() {
                Some(o) => {
                    let g = Glide::of(Some(o))?;
                    // a clock has no `in`: a bare `over N` counts periods of
                    // CLOCK_PERIOD ticks, at the rate the clock has now
                    let frames = self.engine_state.tempos.get(&t).map_or(0, |r| {
                        glide_frames(g, CLOCK_PERIOD, tick_secs(r.unit, r.interval))
                    });
                    (frames, g.curve)
                }
                None => (0, Curve::Lin),
            };
            let cmd = self.retime_clock(t, unit, interval, frames, curve);
            out.push(cmd);
            return Ok(true);
        }
        let Some(lit) = checked.clock else {
            return Err(wrong_type(o.span, "a clock needs a rate").into());
        };
        let (unit, interval) = clock_lit(lit)?;
        if lit.over.is_some() {
            return Err(LangErr::new(
                Code::ClockOff,
                lit.span,
                format!(
                    "clock '{}' doesn't exist yet, so it has no rate to glide from",
                    name.name
                ),
            )
            .with_hint("make it without over, then glide it once it runs")
            .into());
        }
        let cmd = self
            .make_clock(&name.name, unit, interval)
            .map_err(|e| self.cmd_err(e, o.span))?;
        out.push(cmd);
        Ok(true)
    }

    /// The tempo an `on` (or its absence) asks for.
    fn resolve_on(&self, on: Option<&ClockRef>, at: Span) -> Res<(TempoChoice, TempoLink)> {
        let es = &self.engine_state;
        let Some(on) = on else {
            let main = es.main_id().ok_or_else(|| {
                LangErr::new(
                    Code::UnknownClock,
                    at,
                    "there is no clock 'main' in this session",
                )
            })?;
            return Ok((TempoChoice::Shared(main), TempoLink::Parent));
        };
        match on {
            ClockRef::Lit(c) => {
                let (unit, interval) = clock_lit(c)?;
                Ok((
                    TempoChoice::Own(NewTempo { unit, interval }),
                    TempoLink::Own,
                ))
            }
            ClockRef::Path(path) => match lookup(es, path)? {
                Named::Clock(t) => Ok((TempoChoice::Shared(t), TempoLink::Context)),
                Named::Group(g) => Ok((
                    TempoChoice::Shared(es.groups[&g].tempo),
                    TempoLink::Group(g),
                )),
                Named::Voice(v) => Ok((
                    TempoChoice::Shared(es.voices[&v].tempo),
                    TempoLink::Follow(v),
                )),
                Named::Seq(_)
                | Named::Lfo(_)
                | Named::Env(_)
                | Named::Packet(_)
                | Named::Buffer(_)
                | Named::Tuning(_)
                | Named::Vis(_)
                | Named::Wave { .. }
                | Named::Fx { .. } => Err(wrong_type(
                    clock_ref_span(on),
                    "'on' takes a clock, a group, a voice, or a rate like 93b",
                )
                .into()),
            },
        }
    }

    /// True if `tempo` is what `choice` asks for, with `owner` owning an
    /// own tempo.
    fn same_clock(&self, tempo: TempoId, choice: TempoChoice, owner: TempoOwner) -> bool {
        match choice {
            TempoChoice::Shared(id) => id == tempo,
            TempoChoice::Own(n) => {
                self.engine_state.tempos.get(&tempo).is_some_and(|t| {
                    t.owner == owner && t.unit == n.unit && t.interval == n.interval
                })
            }
        }
    }

    /// What stating `on` asks of an object that now reads `tempo` through
    /// `link`: nothing, a new link to the clock it already reads, or a move.
    /// A voice or group that restates the clock it reads keeps its link (as
    /// before), unless a voice is followed; a seq's link must match too.
    fn on_change(
        &self,
        now: (TempoId, TempoLink, TempoOwner),
        asked: (TempoChoice, TempoLink),
        strict_link: bool,
    ) -> OnChange {
        let ((tempo, link, owner), (choice, new_link)) = (now, asked);
        if !self.same_clock(tempo, choice, owner) {
            return OnChange::Move;
        }
        let follow =
            matches!(link, TempoLink::Follow(_)) || matches!(new_link, TempoLink::Follow(_));
        if link == new_link || !(strict_link || follow) {
            OnChange::Same
        } else {
            OnChange::Link
        }
    }

    /// `x on …` for an existing voice, group or seq: moves it (and what
    /// follows it) onto the clock, retimes its own clock, or does nothing if
    /// it is already there. True if it changed anything.
    fn put_on_clock(
        &mut self,
        target: TempoTarget,
        name: &str,
        on: &ClockRef,
        strict_link: bool,
        out: &mut Out,
    ) -> Res<bool> {
        let span = clock_ref_span(on);
        let asked = self.resolve_on(Some(on), span)?;
        let Some(now) = clock_of(&self.engine_state, target) else {
            return Ok(false);
        };
        // a clock can't be read from something that reads it from this
        let leader = match asked.1 {
            TempoLink::Follow(v) => Some(TempoTarget::Voice(v)),
            TempoLink::Group(g) => Some(TempoTarget::Group(g)),
            _ => None,
        };
        if let Some(leader) = leader
            && movers(&self.engine_state, target).contains(&leader)
        {
            return Err(LangErr::new(
                Code::WrongType,
                span,
                format!("'{name}' would follow itself"),
            )
            .into());
        }
        if self.on_change(now, asked, strict_link) == OnChange::Same {
            return Ok(false);
        }
        // a random value a waiting line will make would be made on the
        // clock the owner leaves
        for m in movers(&self.engine_state, target) {
            let owner = match m {
                TempoTarget::Voice(v) => ProcOwner::Voice(v),
                TempoTarget::Group(g) => ProcOwner::Group(g),
                TempoTarget::Proc(_) => continue,
            };
            self.rnds_made(owner, span, |_| true)?;
        }
        let cmd = self
            .move_to_clock(target, asked.0, asked.1)
            .map_err(|e| self.cmd_err(e, span))?;
        out.push(cmd);
        Ok(true)
    }

    /// `on` and `follow=` for a voice or a group that is there. True if either
    /// is another one than before.
    fn put_on_own(
        &mut self,
        t: TempoTarget,
        name: &str,
        checked: &Checked,
        out: &mut Out,
    ) -> Res<bool> {
        let before = clock_of(&self.engine_state, t);
        let mut changed = false;
        if let Some(on) = checked.on {
            let span = clock_ref_span(on);
            let (choice, link) = self.resolve_on(Some(on), span)?;
            self.not_itself(t, name, link, span)?;
            let mut cmds = Vec::new();
            changed |= (self.set_own_clock(t, choice, link, &mut cmds))
                .map_err(|e| self.cmd_err(e, span))?;
            cmds.into_iter().for_each(|c| out.push(c));
        }
        let follow = checked.setting("follow");
        if let Some(s) = follow {
            let to = self.follow_choice(t, s)?;
            if let Some((_, f)) = self.engine_state.clock_fields_mut(t) {
                changed |= *f != to;
                *f = to;
            }
        }
        let span = (checked.on.map(clock_ref_span)).or(follow.map(|s| s.span));
        let (Some(span), Some((to, link))) = (span, self.engine_state.wanted_clock(t)) else {
            return Ok(changed);
        };
        self.not_itself(t, name, link, span)?;
        if before.is_some_and(|b| b.0 != to) {
            // a random value a waiting line will make would be made on the
            // clock the owner leaves
            for m in movers(&self.engine_state, t) {
                let owner = match m {
                    TempoTarget::Voice(v) => ProcOwner::Voice(v),
                    TempoTarget::Group(g) => ProcOwner::Group(g),
                    TempoTarget::Proc(_) => continue,
                };
                self.rnds_made(owner, span, |_| true)?;
            }
            let cmd = self
                .move_to_clock(t, TempoChoice::Shared(to), link)
                .map_err(|e| self.cmd_err(e, span))?;
            out.push(cmd);
        }
        if changed
            && follow.is_none()
            && let Some((Some(own), f, _)) = self.engine_state.clock_fields(t)
            && self.engine_state.own_unheard(t)
        {
            let to = self.engine_state.follow_text(f);
            let own = self.engine_state.clock_of_text(own).unwrap_or_default();
            out.warns.push(LangErr::new(
                Code::OwnNotHeard,
                span,
                format!("'{name}' has follow={to}; its own clock, {own}, counts with follow=own"),
            ));
        }
        Ok(changed)
    }

    fn not_itself(&self, t: TempoTarget, name: &str, link: TempoLink, span: Span) -> Res<()> {
        if !self.engine_state.follows_itself(t, link) {
            return Ok(());
        }
        let text = format!("'{name}' would follow itself");
        Err(LangErr::new(Code::WrongType, span, text).into())
    }

    // what `follow=` names
    fn follow_choice(&self, t: TempoTarget, s: &CheckedSetting) -> Res<Follow> {
        let what = "follow takes own, group, or the name of a voice, a group or a clock";
        let Value::Word(w) = s.value else {
            return Err(wrong_type(s.span, what).into());
        };
        let from = match t {
            TempoTarget::Voice(v) => ProcOwner::Voice(v),
            TempoTarget::Group(g) => ProcOwner::Group(g),
            TempoTarget::Proc(_) => ProcOwner::Session,
        };
        Ok(match w.name.as_str() {
            "own" => Follow::Own,
            "group" => Follow::Group,
            _ => match lookup_from(&self.engine_state, from, &fx::word_path(w))? {
                Named::Clock(id) => Follow::Named(ClockOf::Tempo(id)),
                Named::Voice(v) => Follow::Named(ClockOf::Voice(v)),
                Named::Group(g) => Follow::Named(ClockOf::Group(g)),
                _ => return Err(wrong_type(w.span, what).into()),
            },
        })
    }

    /// `follow=` for a voice or a group just made.
    fn first_follow(
        &mut self,
        t: TempoTarget,
        name: &str,
        checked: &Checked,
        out: &mut Out,
    ) -> Res<()> {
        let only = Checked {
            settings: checked.setting("follow").copied().into_iter().collect(),
            ..Checked::default()
        };
        self.put_on_own(t, name, &only, out).map(|_| ())
    }

    /// A voice's block holds processes; only seqs are built. True if it
    /// held a statement.
    fn lower_voice_block(
        &mut self,
        block: &Block,
        voice: VoiceId,
        owner: &str,
        out: &mut Out,
    ) -> Res<bool> {
        let holds = || format!("{owner}'s block holds processes, effects and waves");
        let mut any = false;
        for line in &block.lines {
            for stmt in line.stmts() {
                any = true;
                let Stmt::Object(c) = stmt else {
                    return Err(wrong_type(line.span, holds()).into());
                };
                match c.kind {
                    Some((Kind::Seq, _)) => {
                        self.lower_seq_stmt(c, Some(ProcOwner::Voice(voice)), out)?;
                    }
                    Some((Kind::Packet, _)) => {
                        self.lower_packet_stmt(c, Some(ProcOwner::Voice(voice)), out)?;
                    }
                    Some((Kind::Fx(_), _)) => {
                        self.lower_fx_stmt(c, Some(FxOwner::Voice(voice)), out)?;
                    }
                    Some((Kind::Wave, _)) => {
                        self.lower_wave_stmt(c, Some(voice), out)?;
                    }
                    Some((Kind::Lfo, _)) => {
                        self.lower_lfo_stmt(c, Some(ProcOwner::Voice(voice)), out)?;
                    }
                    Some((Kind::Env, _)) => {
                        self.lower_env_stmt(c, Some(ProcOwner::Voice(voice)), out)?;
                    }
                    Some((k, s)) => {
                        return Err(match process_task(k) {
                            Some(task) => not_built(s, &format!("'{}'", kind_word(k)), task),
                            None => wrong_type(c.span, holds()),
                        }
                        .into());
                    }
                    None => return Err(wrong_type(c.span, holds()).into()),
                }
            }
        }
        Ok(any)
    }

    /// A `seq` statement: in a voice's or group's block (`owner` is that
    /// voice or group), or a path `voice.name` / `group.name`. A restated
    /// seq is edited in place; it says so itself (W101) when it changes
    /// nothing. True if it changed something.
    fn lower_seq_stmt(&mut self, o: &Object, owner: Option<ProcOwner>, out: &mut Out) -> Res<bool> {
        self.lower_seq_in(o, owner, None, out)
    }

    /// `lower_seq_stmt`, for a seq that may be inside a packet (`packet`):
    /// it takes the packet's receivers and can't pipe on its own.
    fn lower_seq_in(
        &mut self,
        o: &Object,
        owner: Option<ProcOwner>,
        packet: Option<&PacketCtx>,
        out: &mut Out,
    ) -> Res<bool> {
        let Target::Path(path) = &o.target else {
            return Err(wrong_type(o.span, "a seq is named by a word, not a track").into());
        };
        let Some((name, owner_path)) = path.split_last() else {
            return Err(wrong_type(o.span, "a statement needs a name").into());
        };
        let path_span = path
            .first()
            .map_or(o.span, |first| first.span.to(name.span));

        let owner = match owner {
            Some(p) if owner_path.is_empty() => p,
            Some(_) => {
                return Err(wrong_type(path_span, "in a block a seq is named by one word").into());
            }
            // a seq outside any owner is the session's, and follows `main`
            None if owner_path.is_empty() => ProcOwner::Session,
            None => match lookup(&self.engine_state, owner_path)? {
                Named::Voice(v) => ProcOwner::Voice(v),
                Named::Group(g) => ProcOwner::Group(g),
                other => {
                    return Err(wrong_type(
                        path_span,
                        format!("{} can't hold a seq", article(other.kind())),
                    )
                    .into());
                }
            },
        };

        let existing = self.engine_state.proc_named(owner, &name.name);
        if let Some(p) = existing
            && o.kind.is_some()
            && !self.engine_state.staging
            && self.engine_state.in_limbo(AnyId::Proc(p))
        {
            return Err(in_use_waiting(name.span, &name.name));
        }
        let creating = existing.is_none();
        if creating && name.name == RESERVED_ALL {
            return Err(LangErr::new(
                Code::ReservedWord,
                name.span,
                format!("'{}' is reserved", name.name),
            )
            .into());
        }
        if creating && owner == ProcOwner::Session {
            // a top-level name is one in the session's namespace (D3)
            check_new(&self.engine_state, name)?;
        }
        if creating
            && owner != ProcOwner::Session
            && self.engine_state.packet_of(owner, &name.name).is_some()
        {
            return Err(LangErr::new(
                Code::KindClash,
                name.span,
                format!("'{}' is already a packet", name.name),
            )
            .into());
        }
        if creating && let Some(what) = self.engine_state.effect_or_wave(owner, &name.name) {
            return Err(LangErr::new(
                Code::KindClash,
                name.span,
                format!("'{}' is already {what}", name.name),
            )
            .into());
        }
        if o.block.is_some() {
            return Err(wrong_type(o.span, "seq takes no block").into());
        }
        if let Some(pipe) = &o.pipe
            && let Some(first) = pipe.first()
        {
            let own_packet = existing
                .and_then(|p| self.engine_state.procs.get(&p))
                .is_some_and(|r| r.packet.is_some());
            if packet.is_some() || own_packet {
                return Err(LangErr::new(
                    Code::Unexpected,
                    first.kind.1,
                    "a seq in a packet takes the packet's pipe, not its own",
                )
                .with_hint("restate the packet to change the pipe")
                .into());
            }
        }
        // what a firing step does: the pipe, or (no pipe) trigger the owner
        // (G6). A session seq has no owner to trigger, so it needs a pipe.
        let pipe_recv = match &o.pipe {
            Some(rs) => Some(self.lower_pipe(rs, owner)?),
            None => None,
        };
        if creating && pipe_recv.is_none() && packet.is_none() && owner == ProcOwner::Session {
            return Err(nothing_to_trigger(o.span));
        }

        let checked = check_items(schema(Kind::Seq), &name.name, &o.items, creating, o.span)?;

        // the cycle: `in`, else the seq's own, else its owner's
        let repr = existing.map(|p| self.engine_state.procs[&p].clone());
        let owner_period = self
            .engine_state
            .owner_period(owner)
            .unwrap_or(DEFAULT_PERIOD);
        let period = match (&checked.period, &repr) {
            (Some((n, _)), _) => *n,
            (None, Some(r)) => r.seq.period,
            (None, None) => owner_period,
        };
        let base = repr
            .as_ref()
            .map_or(Feel::default(), |r| Feel::of(r.seq.feel));
        let set = self.seq_feel(
            &checked,
            owner,
            repr.as_ref().map(|r| r.tempo),
            base,
            o.span,
        )?;
        let stored_gen = repr.as_ref().and_then(|r| r.seq.r#gen);
        let stored_slots = repr.as_ref().and_then(|r| r.seq.slots.clone());
        let written: &[SeqStep] = match &repr {
            Some(r) if r.seq.r#gen.is_none() => &r.seq.steps,
            _ => &[],
        };
        let have = Have {
            r#gen: stored_gen,
            slots: stored_slots.as_ref(),
            written,
        };
        let StepSource(steps, target_gen, target_slots) =
            self.seq_step_source(&checked, have, period, set.feel, repr.is_none(), o.span)?;
        // what the generator changes to: `Some(None)` = it is dropped
        let gen_change = (target_gen != stored_gen).then_some(target_gen);
        let slots_change = (target_slots != stored_slots).then_some(target_slots.clone());
        let seed = match checked.setting("seed").map(|s| s.value) {
            Some(Value::Num(n)) => Some(eval_num(n)? as u64),
            _ => None,
        };

        let changed = match repr {
            None => {
                let (choice, link) = match checked.on {
                    Some(on) => self.resolve_on(Some(on), o.span)?,
                    // a session seq follows `main`
                    None if owner == ProcOwner::Session => self.resolve_on(None, o.span)?,
                    // a seq follows its owner's clock (G2)
                    None => {
                        let tempo = self.engine_state.owner_tempo(owner);
                        match (owner, tempo) {
                            (ProcOwner::Voice(_), Some(t)) => {
                                (TempoChoice::Shared(t), TempoLink::Voice)
                            }
                            (ProcOwner::Group(g), Some(t)) => {
                                (TempoChoice::Shared(t), TempoLink::Group(g))
                            }
                            (ProcOwner::Session, _) | (_, None) => {
                                return Err(
                                    wrong_type(o.span, "the seq's owner isn't known").into()
                                );
                            }
                        }
                    }
                };
                let recv = match (packet, pipe_recv) {
                    (Some(p), _) => p.recv.clone(),
                    (None, Some(r)) => r,
                    (None, None) => RecvSpec::owner_trig(),
                };
                // `steps` is there: a new seq must have some (check_items)
                let new = NewSeq {
                    steps: steps.unwrap_or_default(),
                    period,
                    explicit_period: checked.period.is_some(),
                    r#gen: target_gen,
                    slots: target_slots,
                    feel: set.feel.values(),
                    seed,
                    recv,
                    packet: packet.map(|p| p.id),
                };
                let cmd = self
                    .make_seq(owner, &name.name, &new, choice, link)
                    .map_err(|e| self.cmd_err(e, o.span))?;
                out.push(cmd);
                if let Some(p) = packet
                    && let Some(&id) = self
                        .engine_state
                        .owner_procs(owner)
                        .and_then(|procs| procs.get(&name.name))
                    && let Some(repr) = self.engine_state.packets.get_mut(&p.id)
                {
                    repr.seqs.push(id);
                }
                true
            }
            Some(repr) => {
                let mut changed = false;
                if let Some(p) = packet
                    && repr.packet != Some(p.id)
                {
                    return Err(wrong_type(
                        o.span,
                        format!("'{}' is a seq outside this packet", name.name),
                    )
                    .into());
                }
                // a restated pipe replaces the receivers (G6)
                if let Some(recv) = pipe_recv
                    && recv != repr.seq.recv
                {
                    let cmd = self.set_recv(repr.id, recv);
                    out.push(cmd);
                    changed = true;
                }
                // a new `on` moves the seq first; the rest applies on the
                // clock it ends up on
                if let Some(on) = checked.on {
                    changed |=
                        self.put_on_clock(TempoTarget::Proc(repr.id), &name.name, on, true, out)?;
                }

                // the steps stay as they were unless a restated list differs
                // (marks and all, but not how the values were written)
                let new_steps = steps.filter(|s| !same_values(s, &repr.seq.steps));
                let period_changed = period != repr.seq.period;
                let explicit_flips = checked.period.is_some() && !repr.seq.explicit_period;
                if period_changed
                    && new_steps.is_none()
                    && let Some(bad) = repr.seq.steps.iter().find(|s| s.at >= period as f32)
                {
                    return Err(LangErr::new(
                        Code::StepOutsideCycle,
                        o.span,
                        format!(
                            "step {} is outside the cycle of {period} (1 to {period})",
                            bad.at + 1.0
                        ),
                    )
                    .into());
                }

                let mut feel = [None; 3];
                for (i, new) in set.feel.values().into_iter().enumerate() {
                    if new != repr.seq.feel[i] {
                        let frames =
                            self.proc_glide_frames(repr.id, set.glide[i], period, o.span)?;
                        feel[i] = Some((new, frames, set.glide[i].curve));
                    }
                }

                if new_steps.is_some()
                    || gen_change.is_some()
                    || slots_change.is_some()
                    || period_changed
                    || explicit_flips
                    || seed.is_some()
                    || feel.iter().any(Option::is_some)
                {
                    let cmd = self.edit_seq(
                        repr.id,
                        SeqChange {
                            steps: new_steps,
                            r#gen: gen_change,
                            slots: slots_change,
                            period: period_changed.then_some(period),
                            explicit_period: checked.period.is_some(),
                            seed,
                            feel,
                        },
                    );
                    out.push(cmd);
                    changed = true;
                }
                changed
            }
        };
        if !changed {
            out.warn_unchanged(o.span, &format!("'{}'", name.name));
        }
        Ok(changed)
    }

    /// A glide in frames, by the clock the seq reads right now.
    fn proc_glide_frames(&self, proc: ProcId, g: Glide, period: u32, at: Span) -> Res<u32> {
        if g.is_instant() {
            return Ok(0);
        }
        let es = &self.engine_state;
        let (unit, interval) = es
            .procs
            .get(&proc)
            .and_then(|p| es.tempos.get(&p.tempo))
            .map(|t| (t.unit, t.interval))
            .ok_or_else(|| wrong_type(at, "the seq's clock isn't known"))?;
        Ok(glide_frames(g, period, tick_secs(unit, interval)))
    }

    /// Where a seq statement's steps come from: written (`steps`, the
    /// generator dropped), generated by `steps=`/`grid=`/`rot=` (or by the
    /// stored generator, restated with some of them or with a new period),
    /// or not at all (they stay). Returns the steps to put, if any, and the
    /// generator the seq ends up with.
    fn seq_step_source(
        &self,
        checked: &Checked,
        have: Have,
        period: u32,
        feel: Feel,
        creating: bool,
        stmt: Span,
    ) -> Res<StepSource> {
        let Have {
            r#gen: stored,
            slots: stored_slots,
            written,
        } = have;
        let int = |name: &str| -> Res<Option<i64>> {
            match checked.setting(name).map(|s| s.value) {
                Some(Value::Num(n)) => Ok(Some(eval_num(n)? as i64)),
                _ => Ok(None),
            }
        };
        let (hits, grid, rot) = (int("steps")?, int("grid")?, int("rot")?);
        let at = checked.setting("steps").map_or(stmt, |s| s.span);
        let extra = checked.setting("grid").or(checked.setting("rot"));

        if !checked.steps.is_empty() {
            // written steps: grid= and rot= (or the ones the seq has) say
            // what the numbers count and how far they move
            let (grid0, rot0) = stored_slots.map_or((None, 0), |s| (s.grid, s.rot));
            let grid = grid.map(|g| g as u32).or(grid0);
            let rot = rot.map_or(rot0, |r| r as i32);
            let mut steps = lower_steps(&checked.steps, period, grid, feel)?;
            if grid.is_none() && rot == 0 {
                return Ok(StepSource(Some(steps), None, None));
            }
            steps.sort_by(|a, b| a.at.total_cmp(&b.at));
            let sg = SlotGen { grid, rot, steps };
            return Ok(StepSource(
                Some(sg.beats(period, feel.values())),
                None,
                Some(sg),
            ));
        }

        // written steps restated with a new grid, rotation or period: the
        // seq's own numbers (plain steps count as slots of the cycle)
        if hits.is_none() && stored.is_none() {
            let cur = match stored_slots {
                Some(s) => Some(s.clone()),
                None if extra.is_some() && !written.is_empty() => Some(SlotGen {
                    grid: None,
                    rot: 0,
                    steps: written.to_vec(),
                }),
                None => None,
            };
            if let Some(cur) = cur {
                if extra.is_none() && checked.period.is_none() {
                    return Ok(StepSource(None, None, stored_slots.cloned()));
                }
                let sg = SlotGen {
                    grid: grid.map(|g| g as u32).or(cur.grid),
                    rot: rot.map_or(cur.rot, |r| r as i32),
                    steps: cur.steps,
                };
                if let Some(bad) = sg.first_outside(period) {
                    let what = match sg.grid {
                        Some(g) => {
                            format!("step {} is outside the grid of {g} (1 to {g})", bad + 1.0)
                        }
                        None => format!(
                            "step {} is outside the cycle of {period} (1 to {period})",
                            bad + 1.0
                        ),
                    };
                    return Err(LangErr::new(Code::StepOutsideCycle, stmt, what).into());
                }
                let beats = sg.beats(period, feel.values());
                let keep = (sg.grid.is_some() || sg.rot != 0).then_some(sg);
                return Ok(StepSource(Some(beats), None, keep));
            }
        }

        let base = match (hits, stored) {
            (Some(h), _) => Euclid {
                hits: h as u32,
                grid: stored.and_then(|g| g.grid),
                rot: stored.map_or(0, |g| g.rot),
            },
            (None, Some(g)) => g,
            (None, None) => {
                return match extra {
                    Some(s) => Err(wrong_type(
                        s.span,
                        "grid= and rot= go with written steps or steps=",
                    )
                    .into()),
                    // nothing about the steps was said
                    None => Ok(StepSource(None, None, None)),
                };
            }
        };
        let g = Euclid {
            grid: grid.map(|g| g as u32).or(base.grid),
            rot: rot.map_or(base.rot, |r| r as i32),
            ..base
        };
        // a stored generator regenerates only when something it depends on
        // was restated (`in` too, since its default grid is the period)
        let restated = hits.is_some() || extra.is_some() || checked.period.is_some();
        if !restated && !creating {
            return Ok(StepSource(None, stored, None));
        }
        let steps = generated_steps(g, period, feel.values(), at)?;
        Ok(StepSource(Some(steps), Some(g), None))
    }

    /// The seqs of `owner` that follow its period (they never wrote `in`)
    /// move to `period`, each by a `SeqEdit`. A step that would fall outside
    /// the new cycle is E406.
    fn follow_period(&mut self, owner: ProcOwner, period: u32, at: Span, out: &mut Out) -> Res<()> {
        let ids: Vec<ProcId> = self
            .engine_state
            .owner_procs(owner)
            .map(|p| p.values().copied().collect())
            .unwrap_or_default();
        for id in ids {
            let r = &self.engine_state.procs[&id];
            // an env keeps the frames it was written in
            if r.env.is_some() {
                continue;
            }
            // an lfo whose cycle is written in periods follows them
            if let Some(l) = &r.lfo {
                if let Some(d) = lfo::random_periods(&l.freq_text, period)
                    && d != l.draws.freq
                {
                    let change = LfoChange {
                        freq_draw: Some(d),
                        ..LfoChange::default()
                    };
                    let cmd = self.edit_lfo(id, change);
                    out.push(cmd);
                } else if let LfoRate::Clock { ticks } = l.rate
                    && let Some(n) = lfo::periods_of(&l.freq_text)
                    && ticks != (n * f64::from(period)) as f32
                {
                    let change = LfoChange {
                        freq: Some(((n * f64::from(period)) as f32, 0, Curve::Lin)),
                        ..LfoChange::default()
                    };
                    let cmd = self.edit_lfo(id, change);
                    out.push(cmd);
                }
                continue;
            }
            if r.seq.explicit_period || r.seq.period == period {
                continue;
            }
            // a generated seq spreads its hits over the new cycle
            if let Some(g) = r.seq.r#gen {
                let steps = generated_steps(g, period, r.seq.feel, at)?;
                let cmd = self.edit_seq(
                    id,
                    SeqChange {
                        steps: Some(steps),
                        period: Some(period),
                        ..SeqChange::default()
                    },
                );
                out.push(cmd);
                continue;
            }
            if let Some(sg) = r.seq.slots.clone() {
                if let Some(bad) = sg.first_outside(period) {
                    return Err(LangErr::new(
                        Code::StepOutsideCycle,
                        at,
                        format!(
                            "seq '{}' has step {}, outside the cycle of {period} (1 to {period})",
                            r.name,
                            bad + 1.0
                        ),
                    )
                    .into());
                }
                let cmd = self.edit_seq(
                    id,
                    SeqChange {
                        steps: Some(sg.beats(period, r.seq.feel)),
                        period: Some(period),
                        ..SeqChange::default()
                    },
                );
                out.push(cmd);
                continue;
            }
            if let Some(bad) = r.seq.steps.iter().find(|s| s.at >= period as f32) {
                return Err(LangErr::new(
                    Code::StepOutsideCycle,
                    at,
                    format!(
                        "seq '{}' has step {}, outside the cycle of {period} (1 to {period})",
                        r.name,
                        bad.at + 1.0
                    ),
                )
                .into());
            }
            let cmd = self.edit_seq(
                id,
                SeqChange {
                    period: Some(period),
                    ..SeqChange::default()
                },
            );
            out.push(cmd);
        }
        Ok(())
    }

    /// The seq-wide feel (`chance=`, `jitter=`, `late=`, `early=`) on top of
    /// `base`, with the glide each asked for.
    fn seq_feel(
        &self,
        checked: &Checked,
        owner: ProcOwner,
        own_tempo: Option<TempoId>,
        base: Feel,
        stmt: Span,
    ) -> Res<FeelSet> {
        let mut feel = base;
        let mut glide = [Glide::INSTANT; 3];
        if let Some(c) = checked.setting("chance")
            && let Value::Num(n) = c.value
        {
            feel.chance = eval_num(n)?;
            glide[0] = Glide::of(c.over)?;
        }
        let (jitter, late, early) = (
            checked.setting("jitter"),
            checked.setting("late"),
            checked.setting("early"),
        );
        if let Some(j) = jitter
            && let Some(other) = late.or(early)
        {
            return Err(LangErr::new(
                Code::WrongType,
                j.span.to(other.span),
                "jitter, or early/late, not both",
            )
            .into());
        }
        // seconds in one tick of the seq's clock, found only when a time
        // unit needs it
        let tick = || -> Res<f64> {
            let es = &self.engine_state;
            let (unit, interval) = match (checked.on, own_tempo) {
                (Some(on), _) => match self.resolve_on(Some(on), stmt)?.0 {
                    TempoChoice::Own(n) => Some((n.unit, n.interval)),
                    TempoChoice::Shared(t) => es.tempos.get(&t).map(|t| (t.unit, t.interval)),
                },
                (None, Some(t)) => es.tempos.get(&t).map(|t| (t.unit, t.interval)),
                (None, None) => es
                    .owner_tempo(owner)
                    .and_then(|t| es.tempos.get(&t))
                    .map(|t| (t.unit, t.interval)),
            }
            .ok_or_else(|| wrong_type(stmt, "the seq's clock isn't known"))?;
            Ok(tick_secs(unit, interval))
        };
        if let Some(j) = jitter {
            let a = feel_ticks(j.value, &tick)?;
            feel.early = a;
            feel.late = a;
            glide[1] = Glide::of(j.over)?;
            glide[2] = glide[1];
        }
        if let Some(l) = late {
            feel.late = feel_ticks(l.value, &tick)?;
            glide[2] = Glide::of(l.over)?;
        }
        if let Some(e) = early {
            feel.early = feel_ticks(e.value, &tick)?;
            glide[1] = Glide::of(e.over)?;
        }
        Ok(FeelSet { feel, glide })
    }

    /// The settings a voice statement gave, in schema order. `slice` is
    /// 0-based from here on. Decibels only reach here for `gain`.
    fn voice_settings(checked: &Checked) -> Res<Vec<(VoiceSetting, Span)>> {
        let mut given = Vec::new();
        for spec in schema(Kind::Voice).settings {
            let Some(s) = checked.setting(spec.name) else {
                continue;
            };
            // a random value is lowered by `voice_randoms`
            if matches!(s.value, Value::Random(_)) {
                continue;
            }
            let num = |v: &Value| -> Res<f64> {
                match v {
                    // a bare number on pitch is a ratio
                    Value::Num(n) if spec.name == "pitch" => {
                        pitch_semitones(eval_num(n)?, PitchUnit::Ratio).ok_or_else(|| {
                            wrong_type(s.span, "a pitch ratio must be above 0").into()
                        })
                    }
                    Value::Num(n) => Ok(eval_num(n)?),
                    Value::Db(n) => Ok(db_to_linear(eval_num(n)?)),
                    Value::Pitch(n, unit) => pitch_semitones(eval_num(n)?, *unit)
                        .ok_or_else(|| wrong_type(s.span, "a pitch ratio must be above 0").into()),
                    _ => Err(wrong_type(s.span, format!("{} takes a number", spec.name)).into()),
                }
            };
            let word = |v: &Value| match v {
                Value::Word(w) => w.name.clone(),
                _ => String::new(),
            };
            let glide = Glide::of(s.over)?;
            let setting = match spec.name {
                "loop" => VoiceSetting::Mode(VoiceMode::Loop(match word(s.value).as_str() {
                    "forward" => LoopMode::Forward,
                    "pingpong" => LoopMode::PingPong,
                    _ => LoopMode::Off,
                })),
                "shift" => VoiceSetting::Mode(VoiceMode::Shift(match word(s.value).as_str() {
                    "spectral" => ShiftMode::Spectral,
                    _ => ShiftMode::Grains,
                })),
                "resample" => {
                    VoiceSetting::Mode(VoiceMode::Resample(match word(s.value).as_str() {
                        "cubic" => ResampleMode::Cubic,
                        _ => ResampleMode::Iir,
                    }))
                }
                "window" => VoiceSetting::Window(Glide::of_value(s.value, s.span)?),
                "bounce" => VoiceSetting::Bounce(Glide::of_value(s.value, s.span)?),
                "slices" => VoiceSetting::Mode(VoiceMode::Slices(num(s.value)? as u16)),
                "choir" => VoiceSetting::Mode(VoiceMode::Choir(num(s.value)? as u8)),
                "choirmode" => {
                    VoiceSetting::Mode(VoiceMode::ChoirMode(match word(s.value).as_str() {
                        "sim" | "simultaneous" => ChoirMode::Simultaneous,
                        _ => ChoirMode::Sequential,
                    }))
                }
                "slice" => {
                    VoiceSetting::Param(VoiceParam::Slice, (num(s.value)? - 1.0) as f32, glide)
                }
                name => match VoiceParam::from_name(name) {
                    Some(p) => VoiceSetting::Param(p, num(s.value)? as f32, glide),
                    None => continue,
                },
            };
            given.push((setting, s.span));
        }
        Ok(given)
    }

    /// The voice parameters that were set to a value with `every`.
    #[allow(clippy::type_complexity)]
    fn voice_randoms<'a>(
        checked: &Checked<'a>,
    ) -> Vec<(VoiceParam, &'a Value, Option<&'a Over>, Span)> {
        let mut out = Vec::new();
        for spec in schema(Kind::Voice).settings {
            let Some(s) = checked.setting(spec.name) else {
                continue;
            };
            if matches!(s.value, Value::Random(_))
                && let Some(p) = VoiceParam::from_name(spec.name)
            {
                out.push((p, s.value, s.over, s.span));
            }
        }
        out
    }

    /// A voice parameter set to a random value (RNDc). True if it changed.
    fn lower_voice_random(
        &mut self,
        voice: VoiceId,
        p: VoiceParam,
        value: &Value,
        over: Option<&Over>,
        span: Span,
        out: &mut Out,
    ) -> Res<bool> {
        let name = p.name();
        let set = random::RandomSet {
            owner: ProcOwner::Voice(voice),
            target: LfoTarget::Voice(p),
            param: name.to_string(),
            value,
            over,
            span,
        };
        self.lower_random_param(
            set,
            &mut |v| random::plain_param(name, v, span),
            &mut |cp, x, frames, curve| cp.set_voice_param_raw(voice, p, x, frames, curve),
            out,
        )
    }

    /// E403 for settings that contradict each other once `given` is applied
    /// over `params` and `slices`.
    fn check_voice_settings(
        given: &[(VoiceSetting, Span)],
        mut params: [f32; VoiceParam::COUNT],
        mut slices: u16,
    ) -> Res<()> {
        let span_of = |want: &dyn Fn(&VoiceSetting) -> bool| {
            given.iter().rev().find(|(s, _)| want(s)).map(|(_, sp)| *sp)
        };
        for (s, _) in given {
            match *s {
                VoiceSetting::Param(p, v, _) => params[p.index()] = v,
                VoiceSetting::Mode(VoiceMode::Slices(n)) => slices = n,
                VoiceSetting::Mode(_) | VoiceSetting::Window(_) | VoiceSetting::Bounce(_) => {}
            }
        }
        let touches = |a: VoiceParam, b: VoiceParam| {
            span_of(&|s| matches!(s, VoiceSetting::Param(p, _, _) if *p == a || *p == b))
        };
        let get = |p: VoiceParam| params[p.index()];
        for (lo, hi) in [
            (VoiceParam::Start, VoiceParam::End),
            (VoiceParam::LoopStart, VoiceParam::LoopEnd),
        ] {
            if let Some(span) = touches(lo, hi)
                && get(lo) >= get(hi)
            {
                return Err(LangErr::new(
                    Code::OutOfRange,
                    span,
                    format!(
                        "{} ({}) must be below {} ({})",
                        lo.name(),
                        get(lo),
                        hi.name(),
                        get(hi)
                    ),
                )
                .into());
            }
        }
        let touched = span_of(&|s| {
            matches!(
                s,
                VoiceSetting::Param(VoiceParam::Slice, _, _)
                    | VoiceSetting::Mode(VoiceMode::Slices(_))
            )
        });
        let slice = get(VoiceParam::Slice) as u16 + 1;
        if let Some(span) = touched
            && slices > 0
            && slice > slices
        {
            return Err(LangErr::new(
                Code::OutOfRange,
                span,
                format!("slice {slice} is above slices={slices}"),
            )
            .into());
        }
        Ok(())
    }

    /// A glide in frames, by the clock the voice is on right now.
    fn voice_glide_frames(&self, voice: VoiceId, g: Glide, at: Span) -> Res<u32> {
        if g.is_instant() {
            return Ok(0);
        }
        let es = &self.engine_state;
        let repr = &es.voices[&voice];
        let (unit, interval) = es
            .tempos
            .get(&repr.tempo)
            .map(|t| (t.unit, t.interval))
            .ok_or_else(|| wrong_type(at, "the voice's clock isn't known"))?;
        Ok(glide_frames(g, repr.period, tick_secs(unit, interval)))
    }

    /// Sets a voice's `window=` in the mirror, in frames, clamped to
    /// `WINDOW_RANGE_S` with a warning. Sends nothing: a changed window
    /// makes `send_shifters` rebuild the voice's shifters. True if it changed.
    fn set_voice_window(
        &mut self,
        voice: VoiceId,
        length: Glide,
        at: Span,
        out: &mut Out,
    ) -> Res<bool> {
        let want = self.voice_glide_frames(voice, length, at)? as usize;
        let rate = frame_rate();
        let (lo, hi) = WINDOW_RANGE_S;
        let (lo, hi) = ((lo * rate).round() as usize, (hi * rate).round() as usize);
        let frames = want.clamp(lo, hi);
        if frames != want {
            let ms = |f: usize| (f as f64 * 1e3 / rate).round();
            out.warns.push(LangErr::new(
                Code::Clamped,
                at,
                format!(
                    "window is {}ms: clamped to {}ms (the range is {}ms..{}ms)",
                    ms(want),
                    ms(frames),
                    ms(lo),
                    ms(hi)
                ),
            ));
        }
        let Some(repr) = self.engine_state.voices.get_mut(&voice) else {
            return Ok(false);
        };
        let changed = repr.window != frames;
        repr.window = frames;
        Ok(changed)
    }

    /// Sets a voice's `bounce=` in the mirror, in frames, clamped to
    /// `BOUNCE_RANGE_S` with a warning, and returns the `SetMode` if the
    /// value changed.
    fn set_voice_bounce(
        &mut self,
        voice: VoiceId,
        length: Glide,
        at: Span,
        out: &mut Out,
    ) -> Res<Option<Command>> {
        let want = self.voice_glide_frames(voice, length, at)?;
        let rate = frame_rate();
        let (lo, hi) = BOUNCE_RANGE_S;
        let (lo, hi) = ((lo * rate).round() as u32, (hi * rate).round() as u32);
        let frames = want.clamp(lo, hi);
        if frames != want {
            let ms = |f: u32| (f64::from(f) * 1e3 / rate * 100.0).round() / 100.0;
            out.warns.push(LangErr::new(
                Code::Clamped,
                at,
                format!(
                    "bounce is {}ms: clamped to {}ms (the range is {}ms..{}ms)",
                    ms(want),
                    ms(frames),
                    ms(lo),
                    ms(hi)
                ),
            ));
        }
        let unchanged = self
            .engine_state
            .voices
            .get(&voice)
            .is_none_or(|r| r.bounce == frames);
        Ok((!unchanged).then(|| self.set_voice_mode(voice, VoiceMode::Bounce(frames))))
    }

    // W108 for each setting that only a recorded source reads, given to a
    // voice that plays waves only (the setting is kept and sent as usual)
    fn warn_waves_only(checked: &Checked, voice: &str, out: &mut Out) {
        const RECORDED_ONLY: [&str; 12] = [
            "start",
            "end",
            "loopstart",
            "loopend",
            "slices",
            "slice",
            "stretch",
            "loop",
            "bounce",
            "shift",
            "resample",
            "window",
        ];
        for s in &checked.settings {
            if RECORDED_ONLY.contains(&s.spec.name) {
                out.warns.push(LangErr::new(
                    Code::WavesOnly,
                    s.span,
                    format!("{voice} plays waves only: {} does nothing", s.spec.name),
                ));
            }
        }
    }

    // what a voice statement's `from` names: a quoted track, or a buffer
    // (`waves`: the statement's block holds a wave, which is a source too)
    fn voice_source(&self, checked: &Checked, at: Span, waves: bool) -> Res<VoiceSrc> {
        let es = &self.engine_state;
        if let Some(id) = checked.from_name {
            return match es.buffers.get(&id.name) {
                Some(b) => Ok(VoiceSrc::Buffer(b.id)),
                None => {
                    let mut e = LangErr::new(
                        Code::UnknownName,
                        id.span,
                        format!("unknown buffer '{}'", id.name),
                    )
                    .with_suggestion(&id.name, es.buffers.keys().map(String::as_str));
                    if es.tracks.contains_key(&id.name) {
                        e = e.with_hint(format!("a track is quoted: from \"{}\"", id.name));
                    }
                    Err(e.into())
                }
            };
        }
        let Some((from, from_span)) = checked.from else {
            return match waves {
                true => Ok(VoiceSrc::Waves),
                false => Err(LangErr::new(
                    Code::MissingItem,
                    at,
                    "a voice plays a track, a buffer or waves",
                )
                .with_hint("add from \"track\", or a wave in its block")
                .into()),
            };
        };
        match es.track(from) {
            Ok(t) => Ok(VoiceSrc::Track(t.id)),
            Err(e) => {
                let mut err = self.cmd_err(e, from_span);
                if es.buffers.contains_key(from) {
                    err = err.with_hint(format!("a buffer is not quoted: from {from}"));
                }
                Err(err.into())
            }
        }
    }

    fn lower_voice(
        &mut self,
        o: &Object,
        name: &Ident,
        checked: &Checked,
        existing: Option<VoiceId>,
        out: &mut Out,
    ) -> Res<bool> {
        let given = Self::voice_settings(checked)?;
        let randoms = Self::voice_randoms(checked);
        let tuning = self.tuning_choice(checked)?;

        let Some(voice) = existing else {
            let source = self.voice_source(checked, o.span, has_waves(o))?;
            if source == VoiceSrc::Waves {
                Self::warn_waves_only(checked, &name.name, out);
            }
            let defaults = VoiceParam::ALL.map(VoiceParam::default_value);
            Self::check_voice_settings(&given, defaults, 0)?;
            let (choice, link) = self.resolve_on(checked.on, o.span)?;
            let period = checked.period.map_or(DEFAULT_PERIOD, |p| p.0);
            let cmd = self
                .load_voice(&name.name, source, choice, link, period)
                .map_err(|e| self.cmd_err(e, o.span))?;
            out.push(cmd);
            if let Some(&id) = self.engine_state.voice_names.get(&name.name) {
                // the engine starts at the defaults, so only the rest is sent
                for (setting, span) in &given {
                    let span = *span;
                    match *setting {
                        VoiceSetting::Param(p, v, g) if v != defaults[p.index()] => {
                            let frames = self.voice_glide_frames(id, g, o.span)?;
                            let cmd = self.set_voice_param(id, p, v, frames, g.curve);
                            out.push(cmd);
                        }
                        VoiceSetting::Mode(m)
                            if !matches!(
                                m,
                                VoiceMode::Loop(LoopMode::Off)
                                    | VoiceMode::Slices(0)
                                    | VoiceMode::Choir(1)
                                    | VoiceMode::ChoirMode(ChoirMode::Sequential)
                                    | VoiceMode::Shift(ShiftMode::Grains)
                            ) && m != VoiceMode::Resample(ResampleMode::initial()) =>
                        {
                            let cmd = self.set_voice_mode(id, m);
                            out.push(cmd);
                        }
                        VoiceSetting::Window(g) => {
                            self.set_voice_window(id, g, span, out)?;
                        }
                        // sent only when it differs from the default the
                        // engine starts with
                        VoiceSetting::Bounce(g) => {
                            if let Some(cmd) = self.set_voice_bounce(id, g, span, out)? {
                                out.push(cmd);
                            }
                        }
                        _ => {}
                    }
                }
            }
            if let Some(&id) = self.engine_state.voice_names.get(&name.name) {
                self.first_follow(TempoTarget::Voice(id), &name.name, checked, out)?;
                for &(p, value, over, span) in &randoms {
                    self.lower_voice_random(id, p, value, over, span, out)?;
                }
                // after its Load, in the same statement, so they stage together
                if let Some(t) = tuning
                    && let Some(cmd) = self.engine_state.assign_voice_tuning(id, t)
                {
                    out.push(cmd);
                }
            }
            if let Some(block) = &o.block
                && let Some(&id) = self.engine_state.voice_names.get(&name.name)
            {
                self.lower_voice_block(block, id, &name.name, out)?;
            }
            return Ok(true);
        };

        // an update: change what is built, refuse what isn't, and leave
        // alone what is already as stated
        let repr = self.engine_state.voices[&voice].clone();
        let mut new_source = None;
        if checked.from.is_some() || checked.from_name.is_some() {
            let source = self.voice_source(checked, o.span, false)?;
            if source != repr.source {
                new_source = Some(source);
            }
        }
        if repr.source == VoiceSrc::Waves && new_source.is_none() {
            Self::warn_waves_only(checked, &name.name, out);
        }
        let mut new_period = None;
        if let Some((period, _)) = checked.period
            && period != repr.period
        {
            new_period = Some(period);
        }
        Self::check_voice_settings(&given, repr.params, repr.slices)?;

        let mut changed = false;
        if checked.on.is_some() || checked.setting("follow").is_some() {
            changed |= self.put_on_own(TempoTarget::Voice(voice), &name.name, checked, out)?;
        }
        match new_source {
            Some(VoiceSrc::Track(track)) => {
                let cmd = self.set_voice_track(voice, track);
                out.push(cmd);
                changed = true;
            }
            Some(VoiceSrc::Buffer(buffer)) => {
                if let Some(cmd) = self.set_voice_buffer(voice, buffer) {
                    out.push(cmd);
                    changed = true;
                }
            }
            Some(VoiceSrc::Waves | VoiceSrc::Gone) | None => {}
        }
        if let Some(period) = new_period
            && let Some(r) = self.engine_state.voices.get_mut(&voice)
        {
            r.period = period;
            changed = true;
            // the seqs that never wrote `in` follow it
            self.follow_period(ProcOwner::Voice(voice), period, o.span, out)?;
        }
        for (setting, span) in &given {
            let span = *span;
            if let VoiceSetting::Param(p, ..) = *setting {
                self.check_rnd_editable(ProcOwner::Voice(voice), LfoTarget::Voice(p), span)?;
            }
            match *setting {
                VoiceSetting::Window(g) => {
                    changed |= self.set_voice_window(voice, g, span, out)?;
                }
                VoiceSetting::Bounce(g) => {
                    if let Some(cmd) = self.set_voice_bounce(voice, g, span, out)? {
                        out.push(cmd);
                        changed = true;
                    }
                }
                // a plain value ends a random one, even if it is the same
                VoiceSetting::Param(p, v, g)
                    if v != repr.params[p.index()]
                        || self
                            .engine_state
                            .rnd_on(ProcOwner::Voice(voice), LfoTarget::Voice(p))
                            .is_some() =>
                {
                    let frames = self.voice_glide_frames(voice, g, o.span)?;
                    let cmd = self.set_voice_param(voice, p, v, frames, g.curve);
                    out.push(cmd);
                    changed = true;
                }
                VoiceSetting::Mode(m) => {
                    let same = match m {
                        VoiceMode::Loop(l) => l == repr.loop_mode,
                        VoiceMode::Slices(n) => n == repr.slices,
                        VoiceMode::Choir(n) => n == repr.choir,
                        VoiceMode::ChoirMode(m) => m == repr.choir_mode,
                        VoiceMode::Shift(m) => m == repr.shift,
                        VoiceMode::Resample(m) => m == repr.resample,
                        VoiceMode::Bounce(n) => n == repr.bounce,
                    };
                    if !same {
                        let cmd = self.set_voice_mode(voice, m);
                        out.push(cmd);
                        changed = true;
                    }
                }
                VoiceSetting::Param(..) => {}
            }
        }
        for &(p, value, over, span) in &randoms {
            changed |= self.lower_voice_random(voice, p, value, over, span, out)?;
        }
        if let Some(t) = tuning
            && let Some(cmd) = self.engine_state.assign_voice_tuning(voice, t)
        {
            out.push(cmd);
            changed = true;
        }
        // the seqs in the block say for themselves if they changed anything
        if let Some(block) = &o.block {
            changed |= self.lower_voice_block(block, voice, &name.name, out)?;
        }
        Ok(changed)
    }

    fn lower_group(
        &mut self,
        o: &Object,
        name: &Ident,
        checked: &Checked,
        existing: Option<GroupId>,
        out: &mut Out,
    ) -> Res<bool> {
        // one with groups in it is made first, so that what its block declares
        // is in it, and not free for an inner group to take
        if existing.is_none() && self.holds_groups(o) {
            let head = Object {
                block: None,
                ..o.clone()
            };
            self.lower_group(&head, name, checked, None, out)?;
            let made = out.made_group;
            let none = check_items(schema(Kind::Group), &name.name, &[], false, o.span)?;
            self.lower_group(o, name, &none, made, out)?;
            out.made_group = made;
            return Ok(true);
        }

        // `gain=(roll(…) every …)` is lowered once the group exists
        let gain_random = checked
            .setting("gain")
            .filter(|s| matches!(s.value, Value::Random(_)));
        let gain = match checked.setting("gain") {
            Some(s) if gain_random.is_none() => {
                Some((Self::group_gain_value(s)?, Glide::of(s.over)?, s.span))
            }
            _ => None,
        };

        let tuning = self.tuning_choice(checked)?;
        let mut members: Vec<VoiceId> = Vec::new();
        // seqs written in a new group's block wait until the group exists
        let mut pending: Vec<Object> = Vec::new();
        let mut changed = false;
        if let Some(block) = &o.block {
            for line in &block.lines {
                for stmt in line.stmts() {
                    let Stmt::Object(child) = stmt else {
                        return Err(wrong_type(
                            line.span,
                            "a group's block holds members, processes and effects",
                        )
                        .into());
                    };
                    if let Some(outer) = existing
                        && let Some(news) = self.lower_inner_group(child, outer, out)?
                    {
                        changed |= news;
                        continue;
                    }
                    changed |=
                        self.lower_group_child(child, existing, &mut members, &mut pending, out)?;
                }
            }
        }

        let Some(group) = existing else {
            let (choice, link) = self.resolve_on(checked.on, o.span)?;
            let period = checked.period.map_or(DEFAULT_PERIOD, |p| p.0);
            let cmd = self
                .make_group(&name.name, choice, link, &members, period)
                .map_err(|e| self.cmd_err(e, o.span))?;
            let made = match &cmd {
                Command::Group(a) => Some(a.group),
                _ => None,
            };
            out.made_group = made;
            out.push(cmd);
            if let Some(id) = made {
                self.first_follow(TempoTarget::Group(id), &name.name, checked, out)?;
            }
            if let Some((value, _, _)) = gain
                && value != 1.0
                && let Some(id) = made
            {
                // a new group isn't playing, so the value lands at once
                let cmd = self.set_group_gain(id, value, 0, Curve::Lin);
                out.push(cmd);
            }
            if let Some(s) = gain_random
                && let Some(id) = made
            {
                self.lower_group_random(id, s.value, s.over, s.span, out)?;
            }
            if let Some(t) = tuning
                && let Some(id) = made
                && let Some(cmd) = self.engine_state.assign_group_tuning(id, t)
            {
                out.push(cmd);
            }
            if let Some(id) = made {
                for seq in &pending {
                    let owner = Some(ProcOwner::Group(id));
                    match seq.kind {
                        Some((Kind::Fx(_), _)) => {
                            self.lower_fx_stmt(seq, Some(FxOwner::Group(id)), out)?
                        }
                        Some((Kind::Lfo, _)) => self.lower_lfo_stmt(seq, owner, out)?,
                        Some((Kind::Env, _)) => self.lower_env_stmt(seq, owner, out)?,
                        Some((Kind::Packet, _)) => self.lower_packet_stmt(seq, owner, out)?,
                        _ => self.lower_seq_stmt(seq, owner, out)?,
                    };
                }
            }
            return Ok(true);
        };

        // an update: the block adds and moves members (G4); the period is
        // the group's own, which its members don't read
        if let Some((period, _)) = checked.period
            && let Some(r) = self.engine_state.groups.get_mut(&group)
            && period != r.period
        {
            r.period = period;
            changed = true;
            // the seqs that never wrote `in` follow it
            self.follow_period(ProcOwner::Group(group), period, o.span, out)?;
        }
        if checked.on.is_some() || checked.setting("follow").is_some() {
            changed |= self.put_on_own(TempoTarget::Group(group), &name.name, checked, out)?;
        }
        // a plain value ends a random one, even if it is the same
        if let Some((_, _, span)) = gain {
            self.check_rnd_editable(
                ProcOwner::Group(group),
                LfoTarget::Voice(VoiceParam::Gain),
                span,
            )?;
        }
        if let Some((value, glide, span)) = gain
            && (value != self.engine_state.groups[&group].gain
                || self
                    .engine_state
                    .rnd_on(ProcOwner::Group(group), LfoTarget::Voice(VoiceParam::Gain))
                    .is_some())
        {
            let frames = self.group_glide_frames(group, glide, span)?;
            let cmd = self.set_group_gain(group, value, frames, glide.curve);
            out.push(cmd);
            changed = true;
        }
        if let Some(s) = gain_random {
            changed |= self.lower_group_random(group, s.value, s.over, s.span, out)?;
        }
        if let Some(t) = tuning
            && let Some(cmd) = self.engine_state.assign_group_tuning(group, t)
        {
            out.push(cmd);
            changed = true;
        }
        Ok(changed)
    }

    // Whether a group's block puts groups in it.
    fn holds_groups(&self, o: &Object) -> bool {
        let mut lines = o.block.iter().flat_map(|b| &b.lines);
        lines.any(|l| {
            l.stmts().any(|s| match s {
                Stmt::Object(Object {
                    kind: None,
                    target: Target::Path(path),
                    ..
                }) => {
                    let es = &self.engine_state;
                    matches!(lookup(es, &spread(es, path)[0]), Ok(Named::Group(_)))
                }
                Stmt::Object(c) => matches!(c.kind, Some((Kind::Group, _))),
                _ => false,
            })
        })
    }

    // `c`, written in the block of `outer`, if it is a group: one it names, or
    // declares or changes there (`group stabs { … }`). One that another group
    // has stays there, and `outer` gets its own: like that one, or, with a block,
    // with what is in the block. True if it changed `outer`; None if it is no
    // group.
    fn lower_inner_group(
        &mut self,
        c: &Object,
        outer: GroupId,
        out: &mut Out,
    ) -> Res<Option<bool>> {
        let Target::Path(path) = &c.target else {
            return Ok(None);
        };
        let declared = matches!(c.kind, Some((Kind::Group, _)));
        let bare = c.kind.is_none() && c.items.is_empty() && c.block.is_none() && c.pipe.is_none();
        let Some(name) = path.last().filter(|_| declared || bare) else {
            return Ok(None);
        };
        let es = &self.engine_state;
        // a member or a process of `outer` comes first
        let all = spread(es, path);
        let named: Vec<GroupId> = (all.iter())
            .filter_map(|p| match lookup(es, p) {
                Ok(Named::Group(g)) => Some(g),
                _ => None,
            })
            .collect();
        let here = |g: &&GroupId| es.groups[*g].parent == Some(outer);
        let own = named.iter().find(here).copied();
        let mut news = own.is_none();
        let inner = match own.or(named.first().copied()) {
            // (with a block it is another one than those in other groups)
            Some(g) if c.block.is_none() || es.groups[&g].parent.is_none() => {
                self.can_nest(g, outer, c.span)?;
                Some(g)
            }
            other => other,
        };
        let es = &self.engine_state;
        let inner = match inner {
            None if bare => return Ok(None),
            // a new one
            None => {
                self.new_inner_group(c, name, outer, out)?;
                return Ok(Some(true));
            }
            Some(g) if own.is_some() || es.groups[&g].parent.is_none() => g,
            Some(_) if c.block.is_some() => {
                self.new_inner_group(c, name, outer, out)?;
                return Ok(Some(true));
            }
            Some(g) => self.copy_group(g, outer, name, out)?,
        };
        if declared {
            let mut c = c.clone();
            let word = Ident {
                name: self.engine_state.group_path(inner).unwrap_or_default(),
                span: name.span,
            };
            c.target = Target::Path(vec![word]);
            // (a copy with nothing changed is news enough)
            if own.is_some() || !c.items.is_empty() || c.block.is_some() {
                self.lower_object(&c, out)?;
            }
        }
        news &= self.lower_nested(inner, outer, c.span, out)? || out.copied_groups.contains(&inner);
        Ok(Some(news))
    }

    // Makes the group that `c` declares in the block of `outer`. It is put there
    // before what it holds is made: that may name it by its path.
    fn new_inner_group(
        &mut self,
        c: &Object,
        name: &Ident,
        outer: GroupId,
        out: &mut Out,
    ) -> Res<GroupId> {
        if !matches!(&c.target, Target::Path(p) if p.len() == 1) {
            // (an unknown path; it says so)
            self.lower_object(c, out)?;
        }
        if groups_named(&self.engine_state, &name.name).is_empty() {
            check_new(&self.engine_state, name)?;
        }
        let sc = schema(Kind::Group);
        let checked = check_items(sc, &name.name, &c.items, true, c.span)?;
        let head = Object {
            block: None,
            ..c.clone()
        };
        self.lower_group(&head, name, &checked, None, out)?;
        let Some(made) = out.made_group else {
            return Err(wrong_type(c.span, "no group was made").into());
        };
        self.lower_nested(made, outer, c.span, out)?;
        if c.block.is_some() {
            let none = check_items(sc, &name.name, &[], false, c.span)?;
            self.lower_group(c, name, &none, Some(made), out)?;
        }
        out.made_group = Some(made);
        Ok(made)
    }

    // Makes a group in `outer` like `from`, which another group has, from the
    // lines `state` writes for it. If that one plays and `outer` does, it plays.
    fn copy_group(
        &mut self,
        from: GroupId,
        outer: GroupId,
        name: &Ident,
        out: &mut Out,
    ) -> Res<GroupId> {
        let es = &self.engine_state;
        let around = es.group_path(outer).unwrap_or_default();
        let place = format!("{around}.{}", es.groups[&from].name);
        let idle = self.idle_in(from);
        let mut made = None;
        let warned = out.warns.len();
        let lines = es.copy_group_lines(from, &place);
        let left_out = left_out(&lines);
        for line in lines.iter().filter(|l| !l.starts_with('#')) {
            let line = line.as_str();
            let mut stmt = reroll::read(line)?;
            let above = match made {
                None => vec![idents(&around, name.span)],
                Some(_) => Vec::new(),
            };
            let mut sets = roll::take_sets_in(&mut stmt, &self.vars, &above);
            roll::put_values(&stmt, &mut sets);
            let done = match (&mut stmt, made) {
                (Stmt::Object(o), None) => {
                    let before = self.recipe_objects(&sets);
                    self.new_inner_group(o, name, outer, out).map(|g| {
                        self.keep_recipes(&sets, &before, out);
                        made = Some(g);
                    })
                }
                (Stmt::Object(o), Some(_)) => {
                    shorten_target(&self.engine_state, o);
                    self.lower_each(o, &sets, out)
                }
                (Stmt::Action(a), _) => self.lower_action(a, out),
                _ => Ok(()),
            };
            // (about the line that asked for it)
            done.map_err(|Errs(mut errs)| {
                errs.iter_mut().for_each(|e| e.span = name.span);
                Errs(errs)
            })?;
        }
        // it is news in none of its settings
        out.warns.truncate(warned);
        out.warns.extend(left_out.into_iter().map(|what| {
            let text = format!("the new '{}' is not all of it: {what}", name.name);
            LangErr::new(Code::NotCopied, name.span, text)
        }));
        let Some(made) = made else {
            return Err(wrong_type(name.span, "no group was made").into());
        };
        let es = &self.engine_state;
        out.copied_groups.extend(es.groups_in(made));
        out.copied.extend(es.voices_in(made));
        let plays = |g: GroupId| es.groups.get(&g).is_some_and(|r| r.active);
        if let Some(idle) = idle.filter(|_| plays(outer)) {
            let cmd = self.transport(ActionWord::Start, &[Eng::Group(made)]);
            out.push(cmd);
            // but not what doesn't play in the other
            for rest in idle {
                let path = idents(&format!("{place}.{rest}"), name.span);
                let target = match lookup(&self.engine_state, &path) {
                    Ok(Named::Voice(v)) => Eng::Voice(v),
                    Ok(Named::Group(g)) => Eng::Group(g),
                    _ => continue,
                };
                let cmd = self.transport(ActionWord::Stop, &[target]);
                out.push(cmd);
            }
        }
        Ok(made)
    }

    // What in `g` doesn't play, by its path from there; None if `g` itself
    // doesn't.
    fn idle_in(&self, g: GroupId) -> Option<Vec<String>> {
        let es = &self.engine_state;
        let top = es.groups.get(&g).filter(|r| r.active)?;
        let mut out = Vec::new();
        for v in top.members.iter().filter_map(|v| es.voices.get(v)) {
            if !v.active {
                out.push(v.name.clone());
            }
        }
        for inner in es.inner_groups(g) {
            let name = &es.groups[&inner].name;
            match self.idle_in(inner) {
                None => out.push(name.clone()),
                Some(idle) => out.extend(idle.iter().map(|i| format!("{name}.{i}"))),
            }
        }
        Some(out)
    }

    // E402 if `inner` is `outer` or around it.
    fn can_nest(&self, inner: GroupId, outer: GroupId, at: Span) -> Res<()> {
        let es = &self.engine_state;
        let path = |g: GroupId| es.group_path(g).unwrap_or_default();
        if outer == inner {
            return Err(wrong_type(at, format!("'{}' can't be in itself", path(inner))).into());
        }
        if es.is_within(outer, inner) {
            let (name, there) = (path(inner), path(outer));
            let text = format!("'{there}' is in '{name}', so '{name}' can't go in it");
            return Err(wrong_type(at, text).into());
        }
        Ok(())
    }

    // Puts `inner`, which is in no other group, in `outer`. False if it is in it
    // already.
    fn lower_nested(
        &mut self,
        inner: GroupId,
        outer: GroupId,
        at: Span,
        out: &mut Out,
    ) -> Res<bool> {
        self.can_nest(inner, outer, at)?;
        let es = &self.engine_state;
        if !es.staging && es.in_limbo(AnyId::Group(inner)) {
            return Err(in_use_waiting(at, &es.groups[&inner].name));
        }
        if es.groups[&inner].parent == Some(outer) {
            return Ok(false);
        }
        // `outer.name` has to mean one of them
        let (name, owner) = (&es.groups[&inner].name, ProcOwner::Group(outer));
        let clash = match es.proc_named(owner, name) {
            Some(p) if es.procs[&p].lfo.is_some() => Some("an lfo"),
            Some(p) if es.procs[&p].env.is_some() => Some("an env"),
            Some(_) => Some("a seq"),
            None if es.packet_of(owner, name).is_some() => Some("a packet"),
            None if es.groups[&outer].fx.iter().any(|f| f.name == *name) => Some("an effect"),
            None => None,
        };
        if let Some(what) = clash {
            let around = es.group_path(outer).unwrap_or_default();
            let text = format!("'{name}' is already {what} of '{around}'");
            return Err(LangErr::new(Code::KindClash, at, text).into());
        }
        let cmd = (self.nest_group(inner, outer)).map_err(|e| self.cmd_err(e, at))?;
        out.push(cmd);
        Ok(true)
    }

    /// A group's `gain` set to a random value (RNDc). True if it changed.
    fn lower_group_random(
        &mut self,
        group: GroupId,
        value: &Value,
        over: Option<&Over>,
        span: Span,
        out: &mut Out,
    ) -> Res<bool> {
        let set = random::RandomSet {
            owner: ProcOwner::Group(group),
            target: LfoTarget::Voice(VoiceParam::Gain),
            param: "gain".to_string(),
            value,
            over,
            span,
        };
        self.lower_random_param(
            set,
            &mut |v| random::plain_param("gain", v, span),
            &mut |cp, x, frames, curve| cp.set_group_gain_raw(group, x, frames, curve),
            out,
        )
    }

    // the linear value of a group's `gain=` (decibels convert)
    fn group_gain_value(s: &CheckedSetting) -> Res<f32> {
        Ok(match s.value {
            Value::Num(n) => eval_num(n)? as f32,
            Value::Db(n) => db_to_linear(eval_num(n)?) as f32,
            _ => return Err(wrong_type(s.span, "gain takes a number").into()),
        })
    }

    /// A glide in frames, by the clock the group is on right now.
    fn group_glide_frames(&self, group: GroupId, g: Glide, at: Span) -> Res<u32> {
        if g.is_instant() {
            return Ok(0);
        }
        let es = &self.engine_state;
        let repr = &es.groups[&group];
        let (unit, interval) = es
            .tempos
            .get(&repr.tempo)
            .map(|t| (t.unit, t.interval))
            .ok_or_else(|| wrong_type(at, "the group's clock isn't known"))?;
        Ok(glide_frames(g, repr.period, tick_secs(unit, interval)))
    }

    /// One statement of a group's block: a member, a voice declaration, or a
    /// process. Voices to put in a new group are collected in `members`.
    /// True if it changed the group.
    fn lower_group_child(
        &mut self,
        c: &Object,
        group: Option<GroupId>,
        members: &mut Vec<VoiceId>,
        pending: &mut Vec<Object>,
        out: &mut Out,
    ) -> Res<bool> {
        let Target::Path(path) = &c.target else {
            return Err(wrong_type(c.span, "a group's block holds voices, not tracks").into());
        };
        let Some(name) = path.last() else {
            return Err(wrong_type(c.span, "a statement needs a name").into());
        };
        match c.kind {
            None => {
                if !c.items.is_empty() || c.block.is_some() || c.pipe.is_some() {
                    return Err(wrong_type(
                        c.span,
                        "in a block a bare name is membership; change an object outside the block",
                    )
                    .into());
                }
                match self.joining(path, group, members, out)? {
                    Some(v) => self.add_member(v, name, group, members, out),
                    None => Ok(false),
                }
            }
            Some((Kind::Voice, _)) => {
                let es = &self.engine_state;
                let elsewhere = path.len() == 1
                    && !matches!(lookup(es, path), Ok(Named::Clock(_)))
                    && voices_named(es, &name.name)
                        .first()
                        .is_some_and(|v| es.voices.get(v).is_some_and(|r| r.group.is_some()));
                if let Some(g) = group
                    && elsewhere
                    && member_named(es, g, &name.name).is_some()
                {
                    // the group's own
                    let mut own = c.clone();
                    let word = Ident {
                        name: es.group_path(g).unwrap_or_default(),
                        span: name.span,
                    };
                    own.target = Target::Path(vec![word, name.clone()]);
                    self.lower_object(&own, out)?;
                    return Ok(false);
                }
                if elsewhere && has_source(c) {
                    // one of its own, though another group has the name
                    let sc = schema(Kind::Voice);
                    let checked = check_items(sc, &name.name, &c.items, true, c.span)?;
                    self.lower_voice(c, name, &checked, None, out)?;
                } else {
                    if elsewhere {
                        self.joining(path, group, members, out)?;
                    }
                    // a declaration is an ordinary voice statement
                    self.lower_object(c, out)?;
                }
                let voice = match lookup(&self.engine_state, path)? {
                    Named::Voice(v) => v,
                    _ => return Err(wrong_type(c.span, "expected a voice").into()),
                };
                // the declaration says for itself if it changed anything
                self.add_member(voice, name, group, members, out)
            }
            Some((Kind::Fx(_), _)) => {
                match group {
                    Some(g) => {
                        self.lower_fx_stmt(c, Some(FxOwner::Group(g)), out)?;
                    }
                    None => pending.push(c.clone()),
                }
                Ok(true)
            }
            Some((Kind::Lfo, _)) => {
                match group {
                    Some(g) => {
                        self.lower_lfo_stmt(c, Some(ProcOwner::Group(g)), out)?;
                    }
                    None => pending.push(c.clone()),
                }
                Ok(true)
            }
            Some((Kind::Env, _)) => {
                match group {
                    Some(g) => {
                        self.lower_env_stmt(c, Some(ProcOwner::Group(g)), out)?;
                    }
                    None => pending.push(c.clone()),
                }
                Ok(true)
            }
            Some((kind @ (Kind::Seq | Kind::Packet), _)) => {
                match group {
                    // the group is there: the seq says for itself if it changed
                    Some(g) => {
                        let owner = Some(ProcOwner::Group(g));
                        if kind == Kind::Packet {
                            self.lower_packet_stmt(c, owner, out)?;
                        } else {
                            self.lower_seq_stmt(c, owner, out)?;
                        }
                    }
                    // the group is made first
                    None => pending.push(c.clone()),
                }
                Ok(true)
            }
            Some((k, span)) => Err(match process_task(k) {
                Some(task) => not_built(span, &format!("'{}'", kind_word(k)), task),
                None => wrong_type(
                    span,
                    format!("a group's block holds voices, not {}", article(k)),
                ),
            }
            .into()),
        }
    }

    // The voice that `path`, written in a group's block, puts in it: the one it
    // names if that is in no group, else a new one like it (GROUPS). None if
    // the group has one by that name.
    fn joining(
        &mut self,
        path: &[Ident],
        group: Option<GroupId>,
        members: &[VoiceId],
        out: &mut Out,
    ) -> Res<Option<VoiceId>> {
        let Some(name) = path.last() else {
            return Ok(None);
        };
        let es = &self.engine_state;
        let there = match group {
            Some(g) => member_named(es, g, &name.name).is_some(),
            None => (members.iter()).any(|m| es.voices.get(m).is_some_and(|r| r.name == name.name)),
        };
        let v = match lookup(es, &spread(es, path)[0])? {
            Named::Voice(v) => v,
            other => {
                let what = article(other.kind());
                let text = format!(
                    "'{}' is {what}; only voices and groups can be members",
                    name.name
                );
                return Err(wrong_type(name.span, text).into());
            }
        };
        if there {
            return Ok(None);
        }
        match es.voices.get(&v).and_then(|r| r.group) {
            None => Ok(Some(v)),
            Some(_) => self.copy_voice(v, name, out).map(Some),
        }
    }

    // Makes a voice like `from`, called the same and in no group yet, from the
    // lines `state` writes for it.
    fn copy_voice(&mut self, from: VoiceId, name: &Ident, out: &mut Out) -> Res<VoiceId> {
        let playing = self
            .engine_state
            .voices
            .get(&from)
            .is_some_and(|r| r.active);
        let mut made = None;
        let warned = out.warns.len();
        let lines = self.engine_state.copy_lines(from);
        let left_out = left_out(&lines);
        for line in lines.iter().filter(|l| !l.starts_with('#')) {
            let line = line.as_str();
            let mut stmt = reroll::read(line)?;
            let mut sets = roll::take_sets(&mut stmt, &self.vars);
            roll::put_values(&stmt, &mut sets);
            let done = match (&stmt, made) {
                (Stmt::Object(o), None) => {
                    check_items(schema(Kind::Voice), &name.name, &o.items, true, name.span)
                        .map_err(Errs::from)
                        .and_then(|checked| {
                            let before = self.recipe_objects(&sets);
                            self.lower_voice(o, name, &checked, None, out)?;
                            self.keep_recipes(&sets, &before, out);
                            Ok(())
                        })
                }
                (Stmt::Object(o), Some(_)) => self.lower_each(o, &sets, out),
                (Stmt::Action(a), _) => self.lower_action(a, out),
                _ => Ok(()),
            };
            // (about the line that asked for it)
            done.map_err(|Errs(mut errs)| {
                errs.iter_mut().for_each(|e| e.span = name.span);
                Errs(errs)
            })?;
            made = self.engine_state.voice_names.get(&name.name).copied();
        }
        // it is news in none of its settings
        out.warns.truncate(warned);
        out.warns.extend(left_out.into_iter().map(|what| {
            let text = format!("the new '{}' is not all of it: {what}", name.name);
            LangErr::new(Code::NotCopied, name.span, text)
        }));
        let Some(voice) = made else {
            let text = format!("'{}' plays something that was removed", name.name);
            return Err(wrong_type(name.span, text).into());
        };
        out.copied.push(voice);
        if playing {
            out.playing.push(voice);
        }
        Ok(voice)
    }

    // Puts a voice in the group the statement is about: into an existing one
    // now, or into the list a new one is made from. True if anything changed.
    fn add_member(
        &mut self,
        voice: VoiceId,
        name: &Ident,
        group: Option<GroupId>,
        members: &mut Vec<VoiceId>,
        out: &mut Out,
    ) -> Res<bool> {
        let in_group = self.engine_state.voices.get(&voice).and_then(|v| v.group);
        if in_group.is_some() && in_group == group {
            return Ok(false);
        }
        if in_group.is_some() {
            let cmd = self.leave_group(voice, true);
            out.push(cmd);
        } else if !out.copied.contains(&voice)
            && let Some(cmd) = self.move_out(voice)
        {
            out.push(cmd);
        }
        match group {
            Some(target) => {
                let cmd = self
                    .join_group(voice, target)
                    .map_err(|e| self.cmd_err(e, name.span))?;
                out.push(cmd);
                // a copy of one that plays plays, if its group does
                if out.playing.contains(&voice)
                    && self
                        .engine_state
                        .groups
                        .get(&target)
                        .is_some_and(|g| g.active)
                {
                    let cmd = self.transport(ActionWord::Start, &[Eng::Voice(voice)]);
                    out.push(cmd);
                }
            }
            None => {
                if !members.contains(&voice) {
                    members.push(voice);
                }
            }
        }
        Ok(true)
    }

    // ---- actions ----

    fn lower_action(&mut self, a: &Action, out: &mut Out) -> Res<()> {
        let mut a = a.clone();
        if let ActionTargets::List(list) = &mut a.targets {
            *list = spread_targets(&self.engine_state, list);
        }
        let a = &a;
        let (word, word_span) = a.word;
        // `cut` is a `stop` of voices and groups with a `Cut` of each before
        // it; `cut all` takes what `stop all` does, clocks too
        let cutting = word == ActionWord::Cut;
        if cutting && let ActionTargets::List(list) = &a.targets {
            for t in list {
                self.check_cuttable(t)?;
            }
        }
        let word = if cutting { ActionWord::Stop } else { word };
        match word {
            ActionWord::Rescan => return self.lower_rescan(word_span, out),
            ActionWord::Ungroup => return self.lower_ungroup(&a.targets, out),
            ActionWord::Mute | ActionWord::Unmute => return self.lower_mute(a, out),
            _ => {}
        }
        let list = match &a.targets {
            ActionTargets::All(_) if word == ActionWord::Remove => {
                self.remove_all(out);
                return Ok(());
            }
            ActionTargets::All(_) => None,
            ActionTargets::List(list) => Some(list),
        };

        if word == ActionWord::Remove {
            for t in list.map(Vec::as_slice).unwrap_or_default() {
                if let Target::Path(path) = t
                    && let Some(v) = morph_of(&self.engine_state, path)
                {
                    self.remove_morph(v, path)?;
                    continue;
                }
                if let Target::Path(path) = t
                    && let Ok(Named::Vis(v)) = lookup(&self.engine_state, path)
                {
                    self.engine_state.vis_do(VisOp::Remove(v));
                    continue;
                }
                let cmd = self.remove_target(t)?;
                out.push(cmd);
            }
            return Ok(());
        }

        // seq targets (`pause kick.beat`) become process commands
        let mut proc_cmds: Vec<Command> = Vec::new();
        let mut vis: Vec<VisId> = Vec::new();
        // the groups written by name
        let mut named_groups: Vec<GroupId> = Vec::new();
        let targets = match list {
            None => {
                vis.extend(self.engine_state.vis_list().iter().map(|v| v.id));
                self.every_target()
            }
            Some(list) => {
                let mut targets = Vec::with_capacity(list.len());
                for t in list {
                    match t {
                        Target::Track(_, span) => {
                            return Err(
                                wrong_type(*span, "a track can't be started or stopped").into()
                            );
                        }
                        Target::Path(path) => {
                            let named = match lookup(&self.engine_state, path)? {
                                Named::Clock(t) if word == ActionWord::Start => {
                                    // a clock starts everything on it
                                    for e in self.clock_and_followers(t) {
                                        if !targets.contains(&e) {
                                            targets.push(e);
                                        }
                                    }
                                    vis.extend(self.engine_state.vis_on(t).map(|v| v.id));
                                    continue;
                                }
                                Named::Clock(t) => Eng::Tempo(t),
                                Named::Voice(v) => Eng::Voice(v),
                                Named::Group(g) => {
                                    named_groups.push(g);
                                    Eng::Group(g)
                                }
                                Named::Buffer(b) => {
                                    self.buffer_action(word, b, path_span(path), out)?;
                                    continue;
                                }
                                Named::Vis(v) => {
                                    vis.push(v);
                                    continue;
                                }
                                Named::Tuning(_) if word == ActionWord::Remove => {
                                    // `remove` is lowered by `remove_target`
                                    continue;
                                }
                                Named::Tuning(_) => {
                                    return Err(wrong_type(
                                        path_span(path),
                                        "a tuning can't be started or stopped",
                                    )
                                    .into());
                                }
                                Named::Seq(p) | Named::Lfo(p) | Named::Env(p) => {
                                    for &op in seq_ops(word) {
                                        proc_cmds.push(self.proc_op(p, op));
                                    }
                                    continue;
                                }
                                Named::Fx { owner, id, .. } => {
                                    let at = path_span(path);
                                    proc_cmds.extend(self.fx_action(word, owner, id, at, out));
                                    continue;
                                }
                                Named::Wave { voice, id } => {
                                    let at = path_span(path);
                                    proc_cmds.extend(self.wave_action(word, voice, id, at, out));
                                    continue;
                                }
                                // a packet acts on its seqs
                                Named::Packet(pk) => {
                                    let seqs = self.engine_state.packets[&pk].seqs.clone();
                                    for p in seqs {
                                        for &op in seq_ops(word) {
                                            proc_cmds.push(self.proc_op(p, op));
                                        }
                                    }
                                    continue;
                                }
                            };
                            targets.push(named);
                        }
                    }
                }
                targets
            }
        };
        if let Some(act) = vis_act(word) {
            for &v in &vis {
                self.engine_state.vis_do(VisOp::Act(v, act));
                if act == VisAct::Start {
                    self.note_vis_started(v);
                }
            }
        }
        // (the engine has nothing to do)
        if list.is_some() && !vis.is_empty() && targets.is_empty() && proc_cmds.is_empty() {
            return Ok(());
        }
        // `start all` and `stop all` bring every paused seq back
        if list.is_none() && matches!(word, ActionWord::Start | ActionWord::Stop) {
            let paused: Vec<ProcId> = self
                .engine_state
                .procs
                .values()
                .filter(|p| !p.enabled)
                .map(|p| p.id)
                .collect();
            for p in paused {
                proc_cmds.push(self.proc_op(p, ProcOp::Enable));
            }
        }
        if word == ActionWord::Start {
            // a return runs for whoever sends to it, so a script's `end`
            // stops it only if the script started it by name
            let es = &self.engine_state;
            let own = |t: &Eng| match t {
                Eng::Group(g) => named_groups.contains(g) || !es.is_return(*g),
                _ => true,
            };
            let started: Vec<Eng> = targets.iter().copied().filter(own).collect();
            self.note_started(&started);
        }
        if cutting {
            for &target in &targets {
                if !matches!(target, Eng::Tempo(_)) {
                    out.push(Command::Cut(CutArgs { target }));
                }
            }
        }
        let mut targets = targets;
        for &target in &targets {
            // (whether a send may start it)
            if let Eng::Group(g) = target
                && let Some(r) = self.engine_state.groups.get_mut(&g)
            {
                r.off = match word {
                    ActionWord::Start | ActionWord::Resume => false,
                    _ => r.off || named_groups.contains(&g),
                };
            }
        }
        // `stop all`, `cut` and `pause all` leave the returns running: nothing
        // is sent to them now, and the next voice that starts is heard in them
        if list.is_none() && matches!(word, ActionWord::Stop | ActionWord::Pause) {
            targets.retain(|t| !matches!(t, Eng::Group(g) if self.engine_state.is_return(*g)));
        }
        let cmd = self.transport(word, &targets);
        out.push(cmd);
        for cmd in proc_cmds {
            out.push(cmd);
        }
        Ok(())
    }

    /// `mute` and `unmute`: of every voice and group for `all` (`mute all`
    /// leaves the members to their groups).
    fn lower_mute(&mut self, a: &Action, out: &mut Out) -> Res<()> {
        let (word, _) = a.word;
        let on = word == ActionWord::Mute;
        let mut targets: Vec<(Eng, Span)> = Vec::new();
        match &a.targets {
            ActionTargets::All(span) => {
                targets.extend(self.every_target().into_iter().map(|t| (t, *span)));
                if !on {
                    let es = &self.engine_state;
                    let inner = (es.groups.values())
                        .filter(|g| g.parent.is_some() && !es.hides_group(g.id));
                    targets.extend(inner.map(|g| (Eng::Group(g.id), *span)));
                    let members = es.voices.values().filter(|v| {
                        let there = es.staging || !es.is_pending(AnyId::Voice(v.id));
                        v.group.is_some() && es.sees_voice(v) && there
                    });
                    targets.extend(members.map(|v| (Eng::Voice(v.id), *span)));
                }
            }
            ActionTargets::List(list) => {
                for t in list {
                    let named = match t {
                        Target::Track(_, span) => (None, *span),
                        Target::Path(path) => {
                            (Some(lookup(&self.engine_state, path)?), path_span(path))
                        }
                    };
                    targets.push(match named {
                        (Some(Named::Voice(v)), at) => (Eng::Voice(v), at),
                        (Some(Named::Group(g)), at) => (Eng::Group(g), at),
                        (other, at) => {
                            let w = super::schema::action_word(word);
                            let more = match other {
                                Some(Named::Fx { .. } | Named::Seq(_) | Named::Packet(_)) => {
                                    ": this takes pause and resume"
                                }
                                _ => "",
                            };
                            let text = format!("{w} takes voices and groups{more}");
                            return Err(wrong_type(at, text).into());
                        }
                    });
                }
            }
        }
        let all = matches!(a.targets, ActionTargets::All(_));
        let mut changed = false;
        // a name that means several voices is as stated if they all are
        let mut same: Vec<(Span, String)> = Vec::new();
        let mut done: Vec<Span> = Vec::new();
        for (target, at) in targets {
            let es = &mut self.engine_state;
            let (now, name) = match target {
                Eng::Voice(v) => match es.voices.get_mut(&v) {
                    Some(r) => (&mut r.muted, &r.name),
                    None => continue,
                },
                Eng::Group(g) => match es.groups.get_mut(&g) {
                    Some(r) => (&mut r.muted, &r.name),
                    None => continue,
                },
                Eng::Tempo(_) => continue,
            };
            if *now == on {
                if !all && !same.iter().any(|(s, _)| *s == at) {
                    same.push((at, format!("'{name}'")));
                }
                continue;
            }
            *now = on;
            done.push(at);
            changed = true;
            out.push(Command::Mute(MuteArgs { target, on }));
        }
        for (at, name) in same.iter().filter(|(at, _)| !done.contains(at)) {
            out.warn_unchanged(*at, name);
        }
        if all && !changed {
            out.warn_unchanged(a.span, "everything");
        }
        Ok(())
    }

    /// `ungroup`: a group dissolves, a member returns to the top level.
    fn lower_ungroup(&mut self, targets: &ActionTargets, out: &mut Out) -> Res<()> {
        let list = match targets {
            ActionTargets::All(_) => {
                // (each before those in it)
                let es = &self.engine_state;
                let outermost = es.outermost_groups().into_iter();
                let groups: Vec<GroupId> = outermost.flat_map(|g| es.groups_in(g)).collect();
                let span = match targets {
                    ActionTargets::All(span) => *span,
                    ActionTargets::List(_) => Span::default(),
                };
                for g in groups {
                    // (an earlier line removes it, or a waiting one makes it)
                    let es = &self.engine_state;
                    if !es.groups.contains_key(&g) || !es.has_group(g) {
                        continue;
                    }
                    self.remove_twins(g, span, out)?;
                    let cmd = self.dissolve_group(g);
                    out.push(cmd);
                }
                return Ok(());
            }
            ActionTargets::List(list) => list,
        };
        for t in list {
            let path = match t {
                Target::Track(_, span) => {
                    return Err(wrong_type(*span, "a track isn't in a group").into());
                }
                Target::Path(path) => path,
            };
            let span = path
                .first()
                .zip(path.last())
                .map_or_else(Span::default, |(a, b)| a.span.to(b.span));
            let cmd = match lookup(&self.engine_state, path)? {
                // `harmony.stabs`: out of `harmony`; one of several goes
                Named::Group(g) if path.len() > 1 && self.has_group_twin(g) => {
                    self.remove_target(t)?
                }
                Named::Group(g) if path.len() > 1 => self.unnest_group(g),
                Named::Group(g) => {
                    self.remove_twins(g, span, out)?;
                    self.dissolve_group(g)
                }
                // one of several goes, the last one stays without a group (or
                // goes to the next one out)
                Named::Voice(v) if self.has_twin(v) => self.remove_target(t)?,
                Named::Voice(v) if self.engine_state.voices[&v].group.is_some() => {
                    self.leave_group(v, false)
                }
                Named::Voice(_) => {
                    return Err(wrong_type(span, "that voice isn't in a group").into());
                }
                other => {
                    return Err(wrong_type(
                        span,
                        format!(
                            "ungroup takes a group or a member, not {}",
                            article(other.kind())
                        ),
                    )
                    .into());
                }
            };
            out.push(cmd);
        }
        Ok(())
    }

    // whether there is a voice of its name where it goes when it leaves its
    // group: in the next group out, or, if there is none, in any other
    fn has_twin(&self, v: VoiceId) -> bool {
        let es = &self.engine_state;
        let group = es.voices.get(&v).and_then(|r| r.group);
        let next = group.and_then(|g| es.groups.get(&g)?.parent);
        if let Some(g) = next {
            return es.has_voice(g, &es.voices[&v].name);
        }
        (es.voices.get(&v))
            .is_some_and(|r| r.group.is_some() && voices_named(es, &r.name).iter().any(|o| *o != v))
    }

    // the same for a group
    fn has_group_twin(&self, g: GroupId) -> bool {
        let es = &self.engine_state;
        let Some(r) = es.groups.get(&g) else {
            return false;
        };
        let Some(around) = r.parent else {
            return false;
        };
        let mut others =
            (es.groups.values()).filter(|o| o.id != g && o.name == r.name && es.sees_group(o.id));
        match es.groups.get(&around).and_then(|a| a.parent) {
            Some(next) => others.any(|o| o.parent == Some(next)),
            None => others.next().is_some(),
        }
    }

    // The members of `g`, which dissolves, that another group has too go with
    // it: the voice or the group is there still.
    fn remove_twins(&mut self, g: GroupId, at: Span, out: &mut Out) -> Res<()> {
        let members = self.engine_state.groups.get(&g).map(|g| g.members.clone());
        for v in members.unwrap_or_default() {
            let es = &self.engine_state;
            let id = AnyId::Voice(v);
            // (one a waiting line will put in it isn't there)
            if !self.has_twin(v) || es.in_limbo(id) || !es.staging && es.is_pending(id) {
                continue;
            }
            let Some(name) = self.engine_state.display_name(v) else {
                continue;
            };
            let cmd = self.remove_target(&Target::Path(idents(&name, at)))?;
            out.push(cmd);
        }
        for inner in self.engine_state.inner_groups(g) {
            let es = &self.engine_state;
            let id = AnyId::Group(inner);
            if !self.has_group_twin(inner) || es.in_limbo(id) || !es.staging && es.is_pending(id) {
                continue;
            }
            let Some(name) = es.group_path(inner) else {
                continue;
            };
            let cmd = self.remove_target(&Target::Path(idents(&name, at)))?;
            out.push(cmd);
        }
        Ok(())
    }

    /// `remove all`: every group (with its members), every top-level voice,
    /// then every clock but `main`. Tracks stay. What a waiting line will
    /// make isn't there to remove.
    fn remove_all(&mut self, out: &mut Out) {
        let vis: Vec<VisId> = (self.engine_state.vis_list().iter())
            .map(|v| v.id)
            .collect();
        for v in vis {
            self.engine_state.vis_do(VisOp::Remove(v));
        }
        let es = &self.engine_state;
        let there = |id: AnyId| es.staging || !es.is_pending(id);
        // the session's own seqs first: nothing they name is gone yet
        let seqs: Vec<ProcId> = self
            .engine_state
            .session_procs
            .values()
            .copied()
            .filter(|p| there(AnyId::Proc(*p)) && !es.hidden(AnyId::Proc(*p)))
            .collect();
        for p in seqs {
            let cmd = self.remove_proc(p);
            out.push(cmd);
        }
        if !self.engine_state.staging {
            self.engine_state
                .packets
                .retain(|_, p| p.owner != ProcOwner::Session);
        }
        // buffers before what they record, so none is warned about
        let buffers: Vec<String> = self.engine_state.buffers.keys().cloned().collect();
        for b in buffers {
            for cmd in self.remove_buffer(&b) {
                out.push(cmd);
            }
        }
        for g in self.engine_state.outermost_groups() {
            let cmd = self.remove_group_unchecked(g);
            out.push(cmd);
        }
        let es = &self.engine_state;
        let voices: Vec<VoiceId> = es
            .voices
            .values()
            .filter(|v| es.sees_voice(v))
            .map(|v| v.id)
            .filter(|v| es.staging || !es.is_pending(AnyId::Voice(*v)))
            .collect();
        for v in voices {
            self.silent_member(v, None);
            if let Ok(cmd) = self.engine_state.remove_voice(v) {
                out.push(cmd);
            }
        }
        let main = self.engine_state.main_id();
        let es = &self.engine_state;
        let mut clocks: Vec<TempoId> = es
            .context_names
            .values()
            .copied()
            .filter(|t| es.staging || !es.is_pending(AnyId::Tempo(*t)))
            .filter(|t| !es.hidden(AnyId::Tempo(*t)))
            .collect();
        clocks.sort_unstable();
        for t in clocks {
            if Some(t) != main
                && let Ok(cmd) = self.remove_clock(t)
            {
                out.push(cmd);
            }
        }
        // tunings last: the voices and groups that used them are gone
        let es = &self.engine_state;
        let mut tunings: Vec<_> = es
            .tunings
            .values()
            .map(|t| t.id)
            .filter(|t| es.staging || !es.is_pending(AnyId::Tuning(*t)))
            .filter(|t| !es.hidden(AnyId::Tuning(*t)))
            .collect();
        tunings.sort_unstable();
        for t in tunings {
            let cmd = self.engine_state.remove_tuning(t);
            out.push(cmd);
        }
    }

    /// A clock, then the top-level voices and groups that follow it, each in
    /// id order. What is in a group starts through it.
    fn clock_and_followers(&self, t: TempoId) -> Vec<Eng> {
        let es: &EngineState = &self.engine_state;
        let mut targets = vec![Eng::Tempo(t)];
        targets.extend(
            es.voices
                .values()
                .filter(|v| v.group.is_none() && v.tempo == t)
                .filter(|v| es.staging || !es.is_pending(AnyId::Voice(v.id)))
                .map(|v| Eng::Voice(v.id)),
        );
        let groups = es.outermost_groups().into_iter();
        targets.extend(groups.filter(|g| es.groups[g].tempo == t).map(Eng::Group));
        targets
    }

    /// What `all` stands for: every clock, group and top-level voice.
    // E402 unless `t` names a voice or a group
    fn check_cuttable(&self, t: &Target) -> Res<()> {
        let at = match t {
            Target::Track(_, span) => *span,
            Target::Path(path) => match lookup(&self.engine_state, path)? {
                Named::Voice(_) | Named::Group(_) => return Ok(()),
                _ => path_span(path),
            },
        };
        Err(wrong_type(at, "cut takes voices and groups").into())
    }

    fn every_target(&self) -> Vec<Eng> {
        let es: &EngineState = &self.engine_state;
        // what a waiting line will make isn't there for a line typed now
        let there = |id: AnyId| es.staging || !es.is_pending(id);
        let mut targets: Vec<Eng> = Vec::new();
        let mut clocks: Vec<TempoId> = es
            .context_names
            .values()
            .copied()
            .filter(|t| there(AnyId::Tempo(*t)) && !es.hidden(AnyId::Tempo(*t)))
            .collect();
        clocks.sort_unstable();
        targets.extend(clocks.into_iter().map(Eng::Tempo));
        targets.extend(es.outermost_groups().into_iter().map(Eng::Group));
        targets.extend(
            es.voices
                .values()
                .filter(|v| v.group.is_none() && es.sees_voice(v) && there(AnyId::Voice(v.id)))
                .map(|v| Eng::Voice(v.id)),
        );
        targets
    }

    fn remove_target(&mut self, t: &Target) -> Res<Command> {
        let path = match t {
            Target::Track(name, span) => return self.remove_track(name, *span),
            Target::Path(path) => path,
        };
        let span = path
            .first()
            .zip(path.last())
            .map_or_else(Span::default, |(a, b)| a.span.to(b.span));
        let named = lookup(&self.engine_state, path)?;
        match named {
            Named::Clock(t) if Some(t) == self.engine_state.main_id() => Err(LangErr::new(
                Code::MainNotRemovable,
                span,
                "main is the session's clock and can't be removed",
            )
            .into()),
            Named::Clock(t) => self.remove_clock(t).map_err(|users| {
                let list = describe_users(&self.engine_state, &users);
                let Errs(mut errs) = in_use(span, "clock", path, &list);
                // the removal of its users waits, but may come later or never
                let first = leaving_users(&self.engine_state, &users);
                if !first.is_empty()
                    && let (Some(e), Some(clock)) = (errs.pop(), path.last())
                {
                    errs.push(e.with_hint(format!(
                        "remove both on one line: ... thenif remove {} thenif remove {}",
                        first.join(" "),
                        clock.name
                    )));
                }
                Errs(errs)
            }),
            Named::Group(g) => self.remove_group(g).map_err(|users| {
                let list = describe_users(&self.engine_state, &users);
                in_use(span, "group", path, &list)
            }),
            Named::Buffer(b) => Ok(self.remove_buffer_target(b)),
            Named::Tuning(t) => Ok(self.engine_state.remove_tuning(t)),
            // (`lower_action` does it; the engine has nothing to do)
            Named::Vis(v) => {
                self.engine_state.vis_do(VisOp::Remove(v));
                Ok(Command::Batch(BatchArgs { cmds: Vec::new() }))
            }
            Named::Seq(p) | Named::Lfo(p) | Named::Env(p) => Ok(self.remove_proc(p)),
            Named::Fx { owner, id, .. } => {
                // an lfo that modulated it goes first, with a warning
                let mut cmds = self.drop_lfos_of_fx(owner, id);
                cmds.extend(self.drop_envs_of_fx(owner, id));
                cmds.extend(self.drop_rnds_of_fx(owner, id, span)?);
                cmds.push(self.remove_fx(owner, id));
                Ok(Command::Batch(BatchArgs { cmds }))
            }
            Named::Wave { voice, id } => {
                // a voice with no track or buffer needs a wave to be a voice
                // (a wave a waiting line will make doesn't count: that line may
                // be dropped)
                let es = &self.engine_state;
                let real = es
                    .wave_list(voice)
                    .iter()
                    .filter(|w| !es.is_pending(AnyId::Wave { voice, id: w.id }))
                    .count();
                if es
                    .voices
                    .get(&voice)
                    .is_some_and(|r| r.source == VoiceSrc::Waves)
                    && real <= 1
                    // taking out a wave that is itself pending never lowers
                    // the real count
                    && !es.is_pending(AnyId::Wave { voice, id })
                {
                    let owner = path
                        .iter()
                        .rev()
                        .nth(1)
                        .map_or("the voice", |i| i.name.as_str());
                    return Err(LangErr::new(
                        Code::InUse,
                        span,
                        format!("{owner}'s last wave can't go: nothing would be left to play"),
                    )
                    .with_hint(format!("remove {owner} instead, or add another wave first"))
                    .into());
                }
                // a waiting line that sets an `fm=` naming it would find it
                // gone: it stays until that line has run
                if let Some(line) = es.waiting_fm_line(AnyId::Wave { voice, id }) {
                    let owner = path
                        .iter()
                        .rev()
                        .nth(1)
                        .map_or("the voice", |i| i.name.as_str());
                    let wave = path.last().map_or("it", |i| i.name.as_str());
                    return Err(LangErr::new(
                        Code::InUse,
                        span,
                        format!(
                            "{owner}.{wave} is named by a waiting fm= line ({})",
                            line.text
                        ),
                    )
                    .with_hint("wait for it, or remove the carrier first")
                    .into());
                }
                // an lfo or env that modulated it goes first, with a warning
                let mut cmds = self.drop_lfos_of_wave(voice, id);
                cmds.extend(self.drop_envs_of_wave(voice, id));
                cmds.extend(self.drop_rnds_of_wave(voice, id, span)?);
                cmds.push(self.remove_wave(voice, id));
                Ok(Command::Batch(BatchArgs { cmds }))
            }
            Named::Packet(pk) => {
                // its seqs go (each leaves the packet), then the packet
                let seqs = self.engine_state.packets[&pk].seqs.clone();
                let seqs_left = seqs.clone();
                let mut cmds = Vec::new();
                for p in seqs {
                    match self.remove_proc(p) {
                        Command::Batch(args) => cmds.extend(args.cmds),
                        cmd => cmds.push(cmd),
                    }
                }
                if self.engine_state.staging && !seqs_left.is_empty() {
                    // the packet goes with the last of its seqs
                    for l in &mut self.engine_state.limbo {
                        if matches!(l.id, AnyId::Proc(p) if seqs_left.contains(&p)) {
                            l.packet = Some(pk);
                        }
                    }
                } else {
                    self.engine_state.packets.remove(&pk);
                }
                Ok(Command::Batch(BatchArgs { cmds }))
            }
            Named::Voice(v) => {
                // a voice's own seqs go with it; anything else that follows
                // its clock would be left without one
                let followers: Vec<_> = voice_followers(&self.engine_state, v)
                    .into_iter()
                    .filter(|u| {
                        !matches!(u, TempoUser::Proc(p)
                            if self.engine_state.procs.get(p).is_some_and(|r| r.owner == ProcOwner::Voice(v)))
                    })
                    .collect();
                if !followers.is_empty() {
                    let list = describe_users(&self.engine_state, &followers);
                    return Err(in_use(span, "voice", path, &list));
                }
                self.silent_member(v, None);
                Ok(self
                    .engine_state
                    .remove_voice(v)
                    .map_err(|e| self.cmd_err(e, span))?)
            }
        }
    }
}

/// What a seq inside a packet takes from it.
struct PacketCtx {
    id: PacketId,
    /// The packet's receivers, which its new seqs start with.
    recv: Vec<RecvSpec>,
}

/// E502: a seq or packet outside an owner has no owner to trigger.
fn nothing_to_trigger(span: Span) -> Errs {
    LangErr::new(
        Code::NothingToTrigger,
        span,
        "nothing to trigger: outside a voice or group, a seq needs a pipe that names one",
    )
    .with_hint("seq x 1 3 | trig kick")
    .into()
}

/// The actions' effect on a seq: start and stop also go back to step 1.
fn seq_ops(word: ActionWord) -> &'static [ProcOp] {
    match word {
        ActionWord::Start => &[ProcOp::Enable, ProcOp::Reset],
        ActionWord::Stop => &[ProcOp::Disable, ProcOp::Reset],
        ActionWord::Pause => &[ProcOp::Disable],
        _ => &[ProcOp::Enable],
    }
}

// The warnings after the first `warned` came from a statement lowered for `n`
// voices: what holds for all is said once, and it changes nothing only if it
// does for none.
fn said_once(warns: &mut Vec<LangErr>, warned: usize, n: usize) {
    let new = warns.split_off(warned);
    for w in &new {
        let same = |x: &&LangErr| x.code == w.code && x.span == w.span;
        let all = new.iter().filter(same).count() >= n;
        let said = (warns[warned..].iter()).any(|x| same(&x) && x.message == w.message);
        if !said && (all || w.code != Code::ChangesNothing) {
            warns.push(w.clone());
        }
    }
}

// Leaves out the groups in front of a target that aren't needed
// (`harmony.stabs.s1`).
fn shorten_target(es: &EngineState, o: &mut Object) {
    let Target::Path(path) = &mut o.target else {
        return;
    };
    let short = shorten(es, path);
    // (`seq harmony.stabs 1 2` makes a seq)
    let group = matches!(o.kind, None | Some((Kind::Group, _)));
    if short.len() < path.len() && (short.len() > 1 || group) {
        *path = short;
    }
}

// The paths of the voices an object statement is for, if it names them by the
// name that several groups have; else none.
fn voice_paths(es: &EngineState, o: &Object) -> Vec<Vec<Ident>> {
    match (&o.target, o.kind) {
        // (`seq stab 1 2` is the session's own)
        (Target::Path(path), kind)
            if path.len() > 1 || matches!(kind, None | Some((Kind::Voice | Kind::Group, _))) =>
        {
            let paths = spread(es, path);
            match paths.as_slice() {
                [one] if one == path => Vec::new(),
                _ => paths,
            }
        }
        _ => Vec::new(),
    }
}

// what `lines`, which make a copy, say can't be made again
fn left_out(lines: &[String]) -> Vec<String> {
    let lines = lines.iter().flat_map(|l| l.lines());
    let said = lines.filter_map(|l| l.trim_start().strip_prefix("# "));
    said.map(str::to_string).collect()
}

// the words of `verse.drums.kick`
fn idents(path: &str, span: Span) -> Vec<Ident> {
    let word = |name: &str| Ident {
        name: name.to_string(),
        span,
    };
    path.split('.').map(word).collect()
}

fn has_waves(o: &Object) -> bool {
    let wave = |s: &Stmt| matches!(s, Stmt::Object(c) if matches!(c.kind, Some((Kind::Wave, _))));
    let mut lines = o.block.iter().flat_map(|b| &b.lines);
    lines.any(|l| l.stmts().any(wave))
}

/// Whether a voice statement says what the voice plays.
fn has_source(o: &Object) -> bool {
    let from = |i: &Item| matches!(i, Item::From(..) | Item::FromName(_));
    o.items.iter().any(from) || has_waves(o)
}

fn item_span(i: &Item) -> Span {
    match i {
        Item::From(_, s) => *s,
        Item::FromName(id) => id.span,
        Item::On(c) => clock_ref_span(c),
        Item::In(n) => n.span(),
        Item::Setting(id, ..) => id.span,
        Item::Step(s) => s.span,
        Item::Clock(c) => c.span,
        Item::Made(_) => Span::default(),
    }
}

/// `list` with a name that several groups have (`stab`) as one for each.
pub(super) fn spread_targets(es: &EngineState, list: &[Target]) -> Vec<Target> {
    let mut out: Vec<Target> = Vec::with_capacity(list.len());
    for t in list {
        match t {
            Target::Path(p) => out.extend(spread(es, p).into_iter().map(Target::Path)),
            t => out.push(t.clone()),
        }
    }
    out
}

fn path_span(path: &[Ident]) -> Span {
    path.first()
        .zip(path.last())
        .map_or_else(Span::default, |(a, b)| a.span.to(b.span))
}

impl CmdProcessor {
    /// The receivers of a pipe, checked against the mirror. A bare `trig`
    /// (or `melo`) means the owner.
    fn lower_pipe(&self, receivers: &[Receiver], owner: ProcOwner) -> Res<Vec<RecvSpec>> {
        let es = &self.engine_state;
        let mut out = Vec::with_capacity(receivers.len());
        for r in receivers {
            let kind_span = r.kind.1;
            let target = match &r.target {
                Some(path) => {
                    let name = path.last().map_or("", |i| i.name.as_str());
                    Some((lookup_from(es, owner, path)?, path_span(path), name))
                }
                None => None,
            };
            match r.kind.0 {
                ReceiverKind::Trig => {
                    if let Some(item) = r.items.first() {
                        return Err(wrong_type(
                            item_span(item),
                            "trig takes a target, not notes (melo plays notes)",
                        )
                        .into());
                    }
                    out.push(RecvSpec::Trig(match target {
                        None if owner == ProcOwner::Session => {
                            return Err(nothing_to_trigger(kind_span));
                        }
                        None => TrigTarget::Owner,
                        Some((Named::Voice(v), ..)) => TrigTarget::Voice(v),
                        Some((Named::Group(g), ..)) => TrigTarget::Group(g),
                        Some((other, span, name)) => {
                            return Err(LangErr::new(
                                Code::BadReceiver,
                                span,
                                format!(
                                    "'{name}' is {}; trig takes a voice or a group",
                                    article(other.kind())
                                ),
                            )
                            .into());
                        }
                    }));
                }
                ReceiverKind::Melo => {
                    let voice = match target {
                        None => match owner {
                            ProcOwner::Voice(v) => v,
                            ProcOwner::Session => return Err(nothing_to_trigger(kind_span)),
                            ProcOwner::Group(_) => {
                                return Err(LangErr::new(
                                    Code::BadReceiver,
                                    kind_span,
                                    "melo needs a voice to play: melo NAME 36 43",
                                )
                                .into());
                            }
                        },
                        Some((Named::Voice(v), ..)) => v,
                        Some((other, span, name)) => {
                            return Err(LangErr::new(
                                Code::BadReceiver,
                                span,
                                format!(
                                    "'{name}' is {}; melo takes a voice",
                                    article(other.kind())
                                ),
                            )
                            .into());
                        }
                    };
                    let (notes, order, stray) = melo_notes(&r.items, kind_span)?;
                    out.push(if order == MeloOrder::Seq && stray == 0.0 {
                        RecvSpec::melo(voice, notes)
                    } else {
                        RecvSpec::melo_with(voice, notes, order, stray)
                    });
                }
            }
        }
        Ok(out)
    }

    /// `packet NAME [on X] [in N] { seq … } [| receivers]`, in a block
    /// (`owner` is the voice or group) or by a path (`kick.fills`, or a
    /// top-level name). Restating changes the pipe, adds or edits the seqs
    /// in the block, and applies `on` and `in` to the seqs. True if it
    /// changed something.
    fn lower_packet_stmt(
        &mut self,
        o: &Object,
        owner: Option<ProcOwner>,
        out: &mut Out,
    ) -> Res<bool> {
        let Target::Path(path) = &o.target else {
            return Err(wrong_type(o.span, "a packet is named by a word, not a track").into());
        };
        let Some((name, owner_path)) = path.split_last() else {
            return Err(wrong_type(o.span, "a statement needs a name").into());
        };
        let owner = match owner {
            Some(p) if owner_path.is_empty() => p,
            Some(_) => {
                return Err(wrong_type(
                    path_span(path),
                    "in a block a packet is named by one word",
                )
                .into());
            }
            None if owner_path.is_empty() => ProcOwner::Session,
            None => match lookup(&self.engine_state, owner_path)? {
                Named::Voice(v) => ProcOwner::Voice(v),
                Named::Group(g) => ProcOwner::Group(g),
                other => {
                    return Err(wrong_type(
                        path_span(path),
                        format!("{} can't hold a packet", article(other.kind())),
                    )
                    .into());
                }
            },
        };

        let existing = self.engine_state.packet_of(owner, &name.name);
        let creating = existing.is_none();
        if creating {
            if name.name == RESERVED_ALL {
                return Err(LangErr::new(
                    Code::ReservedWord,
                    name.span,
                    format!("'{}' is reserved", name.name),
                )
                .into());
            }
            let taken = match owner {
                ProcOwner::Session => check_new(&self.engine_state, name).err(),
                _ => self
                    .engine_state
                    .proc_named(owner, &name.name)
                    .is_some()
                    .then(|| {
                        LangErr::new(
                            Code::KindClash,
                            name.span,
                            format!("'{}' is already a seq", name.name),
                        )
                    })
                    .or_else(|| {
                        self.engine_state
                            .effect_or_wave(owner, &name.name)
                            .map(|what| {
                                LangErr::new(
                                    Code::KindClash,
                                    name.span,
                                    format!("'{}' is already {what}", name.name),
                                )
                            })
                    }),
            };
            if let Some(e) = taken {
                return Err(e.into());
            }
        }
        check_items(schema(Kind::Packet), &name.name, &o.items, creating, o.span)?;
        // what `on` and `in` default its seqs to (the syntax, to hand down)
        let defaults: Vec<Item> = o
            .items
            .iter()
            .filter(|i| matches!(i, Item::On(_) | Item::In(_)))
            .cloned()
            .collect();

        let mut lines: Vec<&Object> = Vec::new();
        if let Some(block) = &o.block {
            for line in &block.lines {
                for stmt in line.stmts() {
                    match stmt {
                        Stmt::Object(c) if matches!(c.kind, Some((Kind::Seq, _))) => {
                            lines.push(c);
                        }
                        _ => {
                            return Err(wrong_type(line.span, "a packet's block holds seqs").into());
                        }
                    }
                }
            }
        }
        let pipe_recv = match &o.pipe {
            Some(rs) => Some(self.lower_pipe(rs, owner)?),
            None => None,
        };

        let mut changed = false;
        let id = match existing {
            Some(id) => id,
            None => {
                if lines.is_empty() {
                    return Err(LangErr::new(
                        Code::MissingItem,
                        o.span,
                        format!("packet '{}' needs a block of seqs", name.name),
                    )
                    .into());
                }
                let recv = match pipe_recv.clone() {
                    Some(r) => r,
                    None if owner == ProcOwner::Session => {
                        return Err(nothing_to_trigger(o.span));
                    }
                    None => RecvSpec::owner_trig(),
                };
                changed = true;
                self.make_packet(owner, &name.name, recv)
            }
        };
        if !creating
            && let Some(recv) = pipe_recv
            && self.engine_state.packets[&id].recv != recv
        {
            let seqs = self.engine_state.packets[&id].seqs.clone();
            for p in seqs {
                let cmd = self.set_recv(p, recv.clone());
                out.push(cmd);
            }
            if let Some(repr) = self.engine_state.packets.get_mut(&id) {
                repr.recv = recv;
            }
            changed = true;
        }

        let ctx = PacketCtx {
            id,
            recv: self.engine_state.packets[&id].recv.clone(),
        };
        // a seq written without its own `on` or `in` takes the packet's
        let with_defaults = |c: &Object| {
            let mut c = c.clone();
            for d in &defaults {
                let has = c.items.iter().any(|i| {
                    matches!(
                        (i, d),
                        (Item::On(_), Item::On(_)) | (Item::In(_), Item::In(_))
                    )
                });
                if !has {
                    c.items.push(d.clone());
                }
            }
            c
        };
        for c in &lines {
            self.lower_seq_in(&with_defaults(c), Some(owner), Some(&ctx), out)?;
            changed = true;
        }
        // `on` or `in` alone restates every seq with it
        if lines.is_empty() && !creating && !defaults.is_empty() {
            let seqs = self.engine_state.packets[&id].seqs.clone();
            for p in seqs {
                let Some(seq_name) = self.engine_state.procs.get(&p).map(|r| r.name.clone()) else {
                    continue;
                };
                let restate = Object {
                    kind: Some((Kind::Seq, o.span)),
                    target: Target::Path(vec![Ident {
                        name: seq_name,
                        span: name.span,
                    }]),
                    items: defaults.clone(),
                    block: None,
                    pipe: None,
                    span: o.span,
                };
                changed |= self.lower_seq_in(&restate, Some(owner), Some(&ctx), out)?;
            }
        }
        if !changed && lines.is_empty() {
            out.warn_unchanged(o.span, &format!("'{}'", name.name));
        }
        Ok(changed)
    }
}

/// What a `melo` receiver says: plain numbers from -1024 to 1024 (MIDI notes
/// on an untuned voice, 60 is no shift; degrees on a tuned one), then the settings `order=` and `rand=`.
fn melo_notes(items: &[Item], at: Span) -> Res<(Vec<f32>, MeloOrder, f32)> {
    let settings_late = |span: Span| -> LangErr {
        LangErr::new(Code::WrongType, span, "melo settings go after the notes")
            .with_hint("melo bass 36 43 order=urn")
    };
    let mut notes = Vec::with_capacity(items.len());
    let mut order: Option<MeloOrder> = None;
    let mut stray: Option<f32> = None;
    let mut seen_setting = false;
    for item in items {
        if let Item::Setting(id, value, over) = item {
            if notes.is_empty() {
                return Err(settings_late(id.span).into());
            }
            seen_setting = true;
            let Some(spec) = melo_setting(&id.name) else {
                let e = LangErr::new(
                    Code::UnknownSetting,
                    id.span,
                    format!("melo has no setting '{}'", id.name),
                )
                .with_suggestion(&id.name, MELO_SETTINGS.iter().map(|s| s.name));
                return Err(if e.suggestion.is_some() {
                    e
                } else {
                    e.with_hint("melo takes: order, rand")
                }
                .into());
            };
            if let Some(o) = over {
                return Err(LangErr::new(
                    Code::WrongType,
                    o.span,
                    format!("{} changes at once; 'over' isn't for melo", spec.name),
                )
                .into());
            }
            let taken = match spec.name {
                "order" => order.is_some(),
                _ => stray.is_some(),
            };
            if taken {
                return Err(wrong_type(id.span, "a setting is given once").into());
            }
            if let Value::Random(r) = value {
                return Err(not_here(r.span).into());
            }
            if spec.name == "order" {
                let Value::Word(w) = value else {
                    return Err(
                        wrong_type(id.span, "order takes one of: seq, random, urn, walk").into(),
                    );
                };
                let Some(o) = MeloOrder::ALL.into_iter().find(|o| o.word() == w.name) else {
                    return Err(LangErr::new(
                        Code::WrongType,
                        w.span,
                        format!(
                            "order takes one of: seq, random, urn, walk, not '{}'",
                            w.name
                        ),
                    )
                    .with_suggestion(&w.name, MeloOrder::ALL.iter().map(|o| o.word()))
                    .into());
                };
                order = Some(o);
            } else {
                check_melo_value(spec, value, id.span)?;
                let (Value::Num(n) | Value::Typed(n, _)) = value else {
                    return Err(wrong_type(id.span, "rand takes a number from 0 to 1").into());
                };
                stray = Some(eval_num(n)? as f32);
            }
            continue;
        }
        if seen_setting {
            return Err(settings_late(item_span(item)).into());
        }
        let Item::Step(s) = item else {
            return Err(wrong_type(item_span(item), "melo takes plain note numbers").into());
        };
        if s.to.is_some() || s.chance.is_some() || s.jitter.is_some() {
            return Err(wrong_type(s.span, "a note is a plain number").into());
        }
        let n = eval_num(&s.at)?;
        if !(-1024.0..=1024.0).contains(&n) {
            return Err(LangErr::new(
                Code::OutOfRange,
                s.span,
                format!("a note is from -1024 to 1024, not {n}"),
            )
            .into());
        }
        notes.push(n as f32);
    }
    if notes.is_empty() {
        return Err(
            LangErr::new(Code::MissingItem, at, "melo needs notes: melo bass 36 43").into(),
        );
    }
    if notes.len() > usize::from(u16::MAX) {
        return Err(LangErr::new(
            Code::OutOfRange,
            at,
            format!("a melo takes at most {} notes", u16::MAX),
        )
        .into());
    }
    Ok((notes, order.unwrap_or_default(), stray.unwrap_or(0.0)))
}
