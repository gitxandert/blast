//! `tuning` statements (TUNa): `tuning NAME edo=N | ratios="…" | cents="…"
//! [period=] [root=]`, restating one (`NAME edo=24 over 8b` glides it), and
//! the `tuning=` setting of voices and groups.

use super::*;
use crate::audio_processing::commands::TuningId;
use crate::audio_processing::commands::tuning::{
    Bare, NEEDS_ROOT, PitchVal, TuningSrc, note_midi, parse_pitch_value,
};

const NEEDS_ROOT_HINT: &str = "give the root a frequency: root=220hz or root=a3";
const ONE_SOURCE: &str = "a tuning takes one of edo=, ratios= or cents=";

// a tuning's own settings, as written
struct Given {
    source: Option<(TuningSrc, Span)>,
    period: Option<PitchVal>,
    root: Option<PitchVal>,
    glides: Vec<(Glide, Span)>,
}

// a period or root value
fn interval_value(s: &CheckedSetting) -> Res<PitchVal> {
    Ok(match s.value {
        Value::Num(n) => PitchVal::Ratio(eval_num(n)?),
        Value::Pitch(n, unit) => {
            let v = eval_num(n)?;
            match unit {
                PitchUnit::Ratio => PitchVal::Ratio(v),
                PitchUnit::Semitones => PitchVal::Semitones(v),
                PitchUnit::Cents => PitchVal::Cents(v),
            }
        }
        Value::Duration(n, DurUnit::Hz) => PitchVal::Hz(eval_num(n)?),
        Value::Word(w) => match note_midi(&w.name) {
            Some(m) => PitchVal::Note(m),
            None => return Err(wrong_type(s.span, format!("'{}' is not a note", w.name)).into()),
        },
        _ => return Err(wrong_type(s.span, format!("{} takes a pitch", s.spec.name)).into()),
    })
}

// a list setting: `ratios="1 9/8 5/4"` or `cents="204 386"`
fn list_value(s: &CheckedSetting, cents_list: bool) -> Res<TuningSrc> {
    let Value::Str(text) = s.value else {
        return Err(wrong_type(s.span, format!("{} takes a quoted list", s.spec.name)).into());
    };
    let bare = if cents_list { Bare::Cents } else { Bare::Ratio };
    let mut values = Vec::new();
    for item in text.split_whitespace() {
        let v = parse_pitch_value(item, bare)
            .map_err(|e| LangErr::new(Code::WrongType, s.span, format!("{}: {e}", s.spec.name)))?;
        values.push(v);
    }
    if values.is_empty() {
        return Err(wrong_type(s.span, format!("{} needs at least one value", s.spec.name)).into());
    }
    Ok(TuningSrc::List { values, cents_list })
}

fn given(checked: &Checked) -> Res<Given> {
    let mut g = Given {
        source: None,
        period: None,
        root: None,
        glides: Vec::new(),
    };
    for s in &checked.settings {
        let src = match s.spec.name {
            "edo" => {
                let Value::Num(n) = s.value else {
                    return Err(wrong_type(s.span, "edo takes a whole number").into());
                };
                Some(TuningSrc::Edo(eval_num(n)? as u16))
            }
            "ratios" => Some(list_value(s, false)?),
            "cents" => Some(list_value(s, true)?),
            "period" => {
                g.period = Some(interval_value(s)?);
                None
            }
            "root" => {
                g.root = Some(interval_value(s)?);
                None
            }
            _ => None,
        };
        if let Some(src) = src {
            if g.source.is_some() {
                return Err(wrong_type(s.span, ONE_SOURCE).into());
            }
            g.source = Some((src, s.span));
        }
        if s.over.is_some() {
            g.glides.push((Glide::of(s.over)?, s.span));
        }
    }
    Ok(g)
}

// the message for values that can't make a table
fn table_err(span: Span, msg: &str) -> Errs {
    let e = LangErr::new(Code::WrongType, span, msg);
    if msg.ends_with(NEEDS_ROOT) {
        e.with_hint(NEEDS_ROOT_HINT).into()
    } else {
        e.into()
    }
}

impl CmdProcessor {
    // a glide in frames: a tuning has no clock, so `b` and a bare number
    // count beats of main
    fn tuning_frames(&self, g: Glide, at: Span) -> Res<u32> {
        if g.is_instant() {
            return Ok(0);
        }
        let main = self
            .main_clock()
            .and_then(|m| self.engine_state.tempos.get(&m))
            .ok_or_else(|| wrong_type(at, "there is no clock 'main' to count a glide on"))?;
        let time = match g.time {
            GlideTime::Periods(p) => GlideTime::Ticks(p),
            t => t,
        };
        Ok(glide_frames(
            Glide { time, ..g },
            1,
            tick_secs(main.unit, main.interval),
        ))
    }

    /// `tuning NAME …`, or `NAME …` for an existing tuning. True if it
    /// changed anything.
    pub(super) fn lower_tuning(
        &mut self,
        name: &Ident,
        checked: &Checked,
        existing: Option<TuningId>,
        span: Span,
        out: &mut Out,
    ) -> Res<bool> {
        let g = given(checked)?;
        let Some(id) = existing else {
            let Some((source, _)) = g.source else {
                return Err(wrong_type(span, ONE_SOURCE).into());
            };
            if let Some((_, at)) = g.glides.first() {
                return Err(wrong_type(
                    *at,
                    format!(
                        "tuning '{}' doesn't exist yet, so it has nothing to glide from",
                        name.name
                    ),
                )
                .with_hint("make it without over, then glide it")
                .into());
            }
            let made = self
                .engine_state
                .make_tuning(
                    &name.name,
                    source,
                    g.period
                        .unwrap_or(crate::audio_processing::commands::tuning::DEFAULT_PERIOD),
                    g.root
                        .unwrap_or(crate::audio_processing::commands::tuning::DEFAULT_ROOT),
                )
                .map_err(|e| self.cmd_err(e, span))?;
            out.push(made.map_err(|e| table_err(span, &e))?);
            return Ok(true);
        };
        let Some(old) = self.engine_state.tuning_by_id(id) else {
            return Ok(false);
        };
        let source = g.source.map(|(s, _)| s).filter(|s| *s != old.source);
        let period = g.period.filter(|p| *p != old.period);
        let root = g.root.filter(|r| *r != old.root);
        if source.is_none() && period.is_none() && root.is_none() {
            return Ok(false);
        }
        // the longest `over` given, with its curve
        let (mut frames, mut curve) = (0, Curve::Lin);
        for (glide, at) in &g.glides {
            let f = self.tuning_frames(*glide, *at)?;
            if f > frames {
                (frames, curve) = (f, glide.curve);
            }
        }
        let cmd = self
            .engine_state
            .restate_tuning(id, (source, period, root), frames, curve)
            .map_err(|e| table_err(span, &e))?;
        out.push(cmd);
        Ok(true)
    }

    /// The tuning a voice's or group's `tuning=` names: `Some(None)` for
    /// `none`, `None` when the setting isn't there.
    pub(super) fn tuning_choice(&self, checked: &Checked) -> Res<Option<Option<TuningId>>> {
        let Some(s) = checked.setting("tuning") else {
            return Ok(None);
        };
        let Value::Word(w) = s.value else {
            return Err(wrong_type(s.span, "tuning takes a tuning's name, or none").into());
        };
        if w.name == "none" {
            return Ok(Some(None));
        }
        let es = &self.engine_state;
        match lookup(es, std::slice::from_ref(w)) {
            Ok(Named::Tuning(t)) => Ok(Some(Some(t))),
            Ok(other) => Err(LangErr::new(
                Code::WrongType,
                w.span,
                format!("'{}' is {}, not a tuning", w.name, article(other.kind())),
            )
            .into()),
            Err(e) if e.code == Code::UnknownName => Err(LangErr::new(
                Code::UnknownName,
                w.span,
                format!("'{}' is not a tuning", w.name),
            )
            .with_suggestion(&w.name, es.tunings.values().map(|t| t.name.as_str()))
            .into()),
            Err(e) => Err(e.into()),
        }
    }
}
