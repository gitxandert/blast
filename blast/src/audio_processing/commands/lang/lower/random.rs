//! Random values (RND) in lowering: a `rand(…)`/`pick(…)` becomes a `Draw`,
//! and any value can be printed back as it was written. Env settings (RNDb)
//! and parameters (RNDc) use it; LFO settings (RNDd) will.

use super::lfo::unit_text;
use super::*;
use crate::audio_processing::blast_rand::{X128P, fast_seed};
use crate::audio_processing::commands::procs::rnd::NewRnd;
use crate::audio_processing::commands::tempo::TempoUse;
use crate::audio_processing::commands::{RndEditArgs, TempoAssignArgs};
use crate::audio_processing::processes::{Draw, LfoTarget, RangeOver};

/// A value as it was written (variables are the numbers they held):
/// `200ms`, `0.5`, `7st`, `pick(0.5b, 1b, 2b)`.
pub(super) fn value_text(value: &Value) -> Res<String> {
    Ok(match value {
        Value::Num(n) | Value::Typed(n, _) => format!("{}", eval_num(n)?),
        Value::Duration(n, unit) => format!("{}{}", eval_num(n)?, unit_text(*unit)),
        Value::Db(n) => format!("{}db", eval_num(n)?),
        Value::Pitch(n, unit) => format!(
            "{}{}",
            eval_num(n)?,
            match unit {
                PitchUnit::Semitones => "st",
                PitchUnit::Cents => "c",
                PitchUnit::Ratio => "x",
            }
        ),
        Value::Word(w) => w.name.clone(),
        Value::Words(w) => w
            .iter()
            .map(|w| w.name.as_str())
            .collect::<Vec<_>>()
            .join("+"),
        Value::Str(s) => format!("\"{s}\""),
        Value::Random(r) => {
            let list = |values: &[&Value]| -> Res<String> {
                let parts: Res<Vec<String>> = values.iter().map(|v| value_text(v)).collect();
                Ok(parts?.join(", "))
            };
            let body = match &r.kind {
                RandomKind::Rand { lo, hi, step } => {
                    let mut args = vec![lo, hi];
                    args.extend(step);
                    format!("rand({})", list(&args)?)
                }
                RandomKind::Pick(values) => {
                    format!("pick({})", list(&values.iter().collect::<Vec<_>>())?)
                }
            };
            // `(rand(1, 2) every 4b by main over 1b)`
            match &r.timing {
                Some(t) => {
                    let mut text = format!("({body}");
                    if let Some(every) = &t.every {
                        text.push_str(&format!(" every {}", value_text(every)?));
                        if let Some(ClockRef::Path(path)) = &t.by {
                            let names: Vec<&str> = path.iter().map(|i| i.name.as_str()).collect();
                            text.push_str(&format!(" by {}", names.join(".")));
                        }
                    }
                    if let Some(over) = &t.over {
                        text.push_str(&format!(" over {}", value_text(over)?));
                        if t.over_curve != Curve::Lin {
                            text.push_str(&format!(" {}", t.over_curve.text()));
                        }
                    }
                    text.push(')');
                    text
                }
                None => body,
            }
        }
    })
}

/// A setting's value as a `Draw`: a plain value is `Fix`. `one` lowers a
/// plain value (each argument of a random one was checked by the schema
/// already, and is lowered by the same `one`). `lo` and `hi` may come either
/// way round.
pub(super) fn lower_draw<T: Copy + PartialOrd>(
    value: &Value,
    one: &mut dyn FnMut(&Value) -> Res<T>,
) -> Res<Draw<T>> {
    let Value::Random(r) = value else {
        return Ok(Draw::Fix(one(value)?));
    };
    match &r.kind {
        RandomKind::Rand { lo, hi, step } => {
            let (a, b) = (one(lo)?, one(hi)?);
            let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
            let step = match step {
                Some(s) => Some(one(s)?),
                None => None,
            };
            Ok(Draw::Range { lo, hi, step })
        }
        RandomKind::Pick(values) => {
            let mut all = Vec::with_capacity(values.len());
            for v in values {
                all.push(one(v)?);
            }
            Draw::pick(&all).ok_or_else(|| wrong_type(r.span, "pick needs 2 to 16 values").into())
        }
    }
}

/// A parameter that is set to a random value.
pub(super) struct RandomSet<'a> {
    pub owner: ProcOwner,
    pub target: LfoTarget,
    /// Where `state` prints it: `pan`, `lo.cutoff`.
    pub param: String,
    /// The `Value::Random`.
    pub value: &'a Value,
    /// `over` after the value: the range glides.
    pub over: Option<&'a Over>,
    pub span: Span,
}

/// A parameter's plain number in the units its engine setter takes: `db`
/// is gain, a bare number on `pitch` is a ratio and `st`/`c` are
/// semitones.
pub(super) fn plain_param(name: &str, v: &Value, span: Span) -> Res<f32> {
    Ok(match v {
        Value::Num(n) | Value::Typed(n, _) if name == "pitch" => {
            pitch_semitones(eval_num(n)?, PitchUnit::Ratio)
                .ok_or_else(|| wrong_type(span, "a pitch ratio must be above 0"))?
                as f32
        }
        Value::Num(n) | Value::Typed(n, _) => eval_num(n)? as f32,
        Value::Db(n) => db_to_linear(eval_num(n)?) as f32,
        Value::Pitch(n, unit) => pitch_semitones(eval_num(n)?, *unit)
            .ok_or_else(|| wrong_type(span, "a pitch ratio must be above 0"))?
            as f32,
        Value::Duration(n, DurUnit::Hz) => eval_num(n)? as f32,
        // a time setting (`.ms()`) is held in milliseconds; the schema only
        // lets one through for those
        Value::Duration(n, DurUnit::Ms) => eval_num(n)? as f32,
        Value::Duration(n, DurUnit::S) => (eval_num(n)? * 1000.0) as f32,
        _ => return Err(wrong_type(span, format!("{name} takes a number")).into()),
    })
}

impl CmdProcessor {
    // `every`, in ticks of the clock it counts on
    fn rnd_every_ticks(
        &self,
        value: &Value,
        owner: ProcOwner,
        tempo: TempoId,
        at: Span,
    ) -> Res<f64> {
        let period = f64::from(self.lfo_owner_period(owner));
        Ok(match Glide::of_value(value, at)?.time {
            GlideTime::Instant => 0.0,
            GlideTime::Periods(n) => n * period,
            GlideTime::Ticks(t) => t,
            GlideTime::Secs(s) => {
                let (unit, interval) = self
                    .engine_state
                    .tempos
                    .get(&tempo)
                    .map(|t| (t.unit, t.interval))
                    .ok_or_else(|| wrong_type(at, "the clock isn't known"))?;
                s / tick_secs(unit, interval)
            }
        })
    }

    /// Sets a parameter to a random value (RNDc): the first value is drawn
    /// now and set at once (`first` makes that command), and a hidden `Rnd`
    /// process draws the rest. A random value that is already there is
    /// replaced. With `over` the range glides instead: a random value that is
    /// there is edited in place, and the engine decides whether to draw.
    /// `plain` lowers each argument to the parameter's own units. True if it
    /// changed something.
    pub(super) fn lower_random_param(
        &mut self,
        set: RandomSet<'_>,
        plain: &mut dyn FnMut(&Value) -> Res<f32>,
        first: &mut dyn FnMut(&mut CmdProcessor, f32, u32, Curve) -> Command,
        out: &mut Out,
    ) -> Res<bool> {
        let RandomSet {
            owner,
            target,
            param,
            value,
            over,
            span,
        } = set;
        let Value::Random(r) = value else {
            return Ok(false);
        };
        self.check_rnd_editable(owner, target, span)?;
        let text = value_text(value)?;
        let timing = r.timing.as_ref();
        let (tempo, by) = match timing.and_then(|t| t.by.as_ref()) {
            Some(c) => (self.rnd_by_clock(c)?, true),
            None => match self.engine_state.owner_tempo(owner) {
                Some(t) => (t, false),
                None => return Err(wrong_type(span, "the owner isn't known").into()),
            },
        };
        if let Some(old) = self.engine_state.rnd_on(owner, target)
            && old.text == text
            && old.tempo == tempo
        {
            return Ok(false);
        }
        // a step is a difference on the parameter's own scale, so it can't be
        // a decibel value or a pitch ratio
        if let RandomKind::Rand {
            lo,
            hi,
            step: Some(step),
        } = &r.kind
        {
            if [lo, hi, step].iter().any(|v| matches!(v, Value::Db(_))) {
                return Err(wrong_type(r.span, "a stepped rand can't be written in db")
                    .with_hint("steps count in the plain value: gain=rand(0.25, 1, 0.25)")
                    .into());
            }
            if target == LfoTarget::Voice(VoiceParam::Pitch)
                && !matches!(
                    step,
                    Value::Pitch(_, PitchUnit::Semitones | PitchUnit::Cents)
                )
            {
                return Err(LangErr::new(
                    Code::WrongType,
                    span,
                    "the step of a rand on pitch is in semitones or cents",
                )
                .with_hint("write the step in st or c: pitch=rand(-12st, 12st, 1st)")
                .into());
            }
        }
        let draw = lower_draw(value, plain)?;
        if let Draw::Range {
            step: Some(step), ..
        } = draw
            && !(step.is_finite() && step > 0.0)
        {
            return Err(LangErr::new(
                Code::OutOfRange,
                span,
                "the step of rand(…) must be above 0",
            )
            .into());
        }
        let glide = match timing.and_then(|t| t.over.as_ref()) {
            Some(over) => Glide {
                curve: timing.map_or(Curve::Lin, |t| t.over_curve),
                ..Glide::of_value(over, span)?
            },
            None => Glide::INSTANT,
        };
        let frames = match owner {
            ProcOwner::Voice(v) => self.voice_glide_frames(v, glide, span)?,
            ProcOwner::Group(g) => self.group_glide_frames(g, glide, span)?,
            ProcOwner::Session => 0,
        };
        let every = match timing.and_then(|t| t.every.as_ref()) {
            Some(v) => Some(self.rnd_every_ticks(v, owner, tempo, span)?),
            None => None,
        };
        let range = match over {
            Some(o) => {
                let outer = Glide::of(Some(o))?;
                let frames = match owner {
                    ProcOwner::Voice(v) => self.voice_glide_frames(v, outer, o.span)?,
                    ProcOwner::Group(g) => self.group_glide_frames(g, outer, o.span)?,
                    ProcOwner::Session => 0,
                };
                Some(RangeOver {
                    frames,
                    curve: outer.curve,
                })
            }
            None => None,
        };

        // the first value is drawn here; the process goes on from the rng
        let mut rng = X128P::new(fast_seed());
        let x = draw.draw(&mut rng);
        let mut cmds = Vec::new();
        if let Some(over) = range {
            // the mirror keeps a value from the new range, but nothing is
            // set: the engine draws if the owner isn't playing
            let _ = first(self, x, 0, Curve::Lin);
            if let Some(r) = self.engine_state.rnd_on(owner, target) {
                // the parser refuses `over` after a pick
                let Draw::Range { lo, hi, step } = draw else {
                    return Err(wrong_type(span, "only rand ranges glide").into());
                };
                let (id, old_tempo) = (r.id, r.tempo);
                if let Some(r) = self.engine_state.rnds.get_mut(&id) {
                    r.text = text;
                    r.tempo = tempo;
                    r.by = by;
                }
                if old_tempo != tempo {
                    out.push(Command::TempoAssign(TempoAssignArgs {
                        target: TempoTarget::Proc(id),
                        tempo: TempoUse::Shared(tempo),
                    }));
                }
                out.push(Command::RndEdit(RndEditArgs {
                    id,
                    owner,
                    lo,
                    hi,
                    step,
                    every,
                    glide: frames,
                    curve: glide.curve,
                    over,
                }));
                return Ok(true);
            }
        } else {
            cmds.extend(self.engine_state.remove_rnd_on(owner, target));
            cmds.push(first(self, x, frames, glide.curve));
        }
        let add = self
            .make_rnd(NewRnd {
                owner,
                target,
                param,
                text,
                tempo,
                by,
                draw,
                every,
                glide: frames,
                curve: glide.curve,
                rng,
                over: range,
            })
            .map_err(|e| self.cmd_err(e, span))?;
        cmds.push(add);
        out.push(Command::Batch(BatchArgs { cmds }));
        Ok(true)
    }
}

impl CmdProcessor {
    /// The clock `by` names in a random value: a clock made with `clock
    /// NAME`, or `main`, and nothing else (a voice or seq could go or move,
    /// and `state` could not print the line back in order).
    fn rnd_by_clock(&self, by: &ClockRef) -> Res<TempoId> {
        let at = clock_ref_span(by);
        let ClockRef::Path(path) = by else {
            return Err(by_takes_a_clock(at).into());
        };
        match lookup(&self.engine_state, path)? {
            Named::Clock(t) => Ok(t),
            _ => Err(by_takes_a_clock(at).into()),
        }
    }
}

fn by_takes_a_clock(at: Span) -> LangErr {
    wrong_type(at, "by takes the name of a clock")
        .with_hint("by takes a clock: name a clock, or leave by off to count on the owner's clock")
}

// a random value that sets a parameter of a thing that goes, goes with it
impl CmdProcessor {
    /// Removes the random values aimed at effect `id` of `owner`, in the
    /// mirror, and returns the commands for the engine.
    pub(super) fn drop_rnds_of_fx(
        &mut self,
        owner: FxOwner,
        id: u16,
        at: Span,
    ) -> Res<Vec<Command>> {
        let owner = match owner {
            FxOwner::Voice(v) => ProcOwner::Voice(v),
            FxOwner::Group(g) => ProcOwner::Group(g),
        };
        self.rnds_made(
            owner,
            at,
            |t| matches!(t, LfoTarget::Fx { id: i, .. } if i == id),
        )?;
        Ok(self.engine_state.drop_rnds_where(
            owner,
            "effect",
            |t| matches!(t, LfoTarget::Fx { id: i, .. } if i == id),
        ))
    }

    /// Removes the random values aimed at wave `id` of voice `v`.
    pub(super) fn drop_rnds_of_wave(&mut self, v: VoiceId, id: u8, at: Span) -> Res<Vec<Command>> {
        let owner = ProcOwner::Voice(v);
        self.rnds_made(
            owner,
            at,
            |t| matches!(t, LfoTarget::Wave { id: i, .. } if i == id),
        )?;
        Ok(self.engine_state.drop_rnds_where(
            owner,
            "wave",
            |t| matches!(t, LfoTarget::Wave { id: i, .. } if i == id),
        ))
    }

    /// E411 if a line typed now reaches a random value that a waiting line
    /// hasn't made yet: the engine doesn't have it, so it can't be changed
    /// or removed. `hit` picks the targets.
    pub(super) fn rnds_made(
        &self,
        owner: ProcOwner,
        at: Span,
        hit: impl Fn(LfoTarget) -> bool,
    ) -> Res<()> {
        let es = &self.engine_state;
        if es.staging {
            return Ok(());
        }
        let pending = es
            .rnds
            .values()
            .find(|r| r.owner == owner && hit(r.target) && es.is_pending(AnyId::Proc(r.id)));
        match pending {
            Some(r) => Err(LangErr::new(
                Code::NotCreatedYet,
                at,
                format!(
                    "the random value of '{}' doesn't exist yet (a waiting line creates it)",
                    es.owner_path(owner, &r.param)
                ),
            )
            .with_hint("name it in a line that waits too, or wait for it")
            .into()),
            None => Ok(()),
        }
    }

    /// A plain set, or a new random value, on a parameter that has one: a
    /// line that waits can't end or replace it (E410), and one typed now
    /// can't reach one that isn't made yet (E411).
    pub(super) fn check_rnd_editable(
        &self,
        owner: ProcOwner,
        target: LfoTarget,
        span: Span,
    ) -> Res<()> {
        let es = &self.engine_state;
        let Some(r) = es.rnd_on(owner, target) else {
            return Ok(());
        };
        let who = match owner {
            ProcOwner::Voice(v) => es.display_name(v).unwrap_or_default(),
            ProcOwner::Group(g) => es
                .groups
                .get(&g)
                .map(|g| g.name.clone())
                .unwrap_or_default(),
            ProcOwner::Session => String::new(),
        };
        if es.staging {
            return Err(LangErr::new(
                Code::CannotWait,
                span,
                format!(
                    "{who} {} has a random value: end it or replace it with a line that doesn't wait (no at/after/wait)",
                    r.param
                ),
            )
            .into());
        }
        if es.is_pending(AnyId::Proc(r.id)) {
            return Err(LangErr::new(
                Code::NotCreatedYet,
                span,
                format!(
                    "the random value of '{who} {}' doesn't exist yet (a waiting line creates it)",
                    r.param
                ),
            )
            .with_hint("wait for the line that creates it")
            .into());
        }
        Ok(())
    }
}

impl CmdProcessor {
    /// A random value that counts `every` on its owner's clock (no `by`)
    /// moves with the owner when a line puts the owner on another clock:
    /// the mirror's clock-moving covers the named processes only.
    pub(super) fn rnds_follow_owner_clocks(&mut self, out: &mut Out) {
        let es_staging = self.engine_state.staging;
        let moved: Vec<(ProcId, TempoId)> = self
            .engine_state
            .rnds
            .values()
            .filter(|r| !r.by)
            .filter(|r| es_staging || !self.engine_state.is_pending(AnyId::Proc(r.id)))
            .filter_map(|r| {
                let now = self.engine_state.owner_tempo(r.owner)?;
                (now != r.tempo).then_some((r.id, now))
            })
            .collect();
        for (id, tempo) in moved {
            if let Some(r) = self.engine_state.rnds.get_mut(&id) {
                r.tempo = tempo;
            }
            out.push(Command::TempoAssign(TempoAssignArgs {
                target: TempoTarget::Proc(id),
                tempo: TempoUse::Shared(tempo),
            }));
        }
    }
}
