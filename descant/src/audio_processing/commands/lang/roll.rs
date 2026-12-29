//! `roll(…)` and `pick(…)` that draw once: the pass that puts a drawn value in
//! their place before a statement is lowered, so nothing after it knows of
//! them, and the recipes that remember how a value was made.

use super::ast::*;
use super::errors::{Code, LangErr, Span};
use super::names::{groups_named, member_named, spread};
use super::schema::{db_to_linear, eval_num, pitch_semitones};
use super::vars::Vars;
use crate::audio_processing::commands::EngineState;
use crate::audio_processing::dsc_rand::{X128P, fast_seed};
use crate::audio_processing::dsc_time::sample_rate;

// ---- drawing ----

/// How a value is chosen.
pub(super) enum Dice {
    /// A real draw.
    Draw(X128P),
    /// The n-th try-out, which nobody hears: an end of a roll, or a value of a
    /// pick.
    Try(usize),
}

impl Dice {
    pub(super) fn new() -> Dice {
        Dice::Draw(X128P::new(fast_seed()))
    }

    // a number of 0..n
    fn below(&mut self, n: usize) -> usize {
        match self {
            Dice::Draw(rng) => ((u128::from(rng.next_u64()) * n as u128) >> 64) as usize,
            Dice::Try(i) => *i % n,
        }
    }
}

// the shortest number that a setting (32 bits) can't tell from `v`
fn tidy(v: f64) -> f64 {
    match v.fract() == 0.0 {
        true => v,
        false => format!("{}", v as f32).parse().unwrap_or(v),
    }
}

// A drawn value in four digits, for people to read; more where that would
// leave a narrow range (`spread` wide) fewer than a hundred values, and never
// less than whole.
fn short(v: f64, spread: f64) -> f64 {
    let place = |x: f64| x.abs().log10().floor() as i32;
    if v == 0.0 || !(v.is_finite() && spread > 0.0) {
        return tidy(v);
    }
    let digits = (3 - place(v)).max(2 - place(spread)).clamp(0, 12);
    tidy(format!("{v:.0$}", digits as usize).parse().unwrap_or(v))
}

/// The scale the ends of a roll are on.
#[derive(Clone, Copy, PartialEq)]
enum Scale {
    Num,
    Time(DurUnit),
    /// Decibels: drawn evenly in linear gain, but stepped as written.
    Db,
    Pitch(PitchUnit),
    /// A bare number on `pitch`.
    BareRatio,
}

fn scale_of(v: &Value, pitch: bool) -> Option<Scale> {
    Some(match v {
        Value::Num(_) | Value::Typed(..) if pitch => Scale::BareRatio,
        Value::Num(_) | Value::Typed(..) => Scale::Num,
        Value::Duration(_, unit) => Scale::Time(*unit),
        Value::Db(_) => Scale::Db,
        Value::Pitch(_, unit) => Scale::Pitch(*unit),
        Value::Word(_) | Value::Words(_) | Value::Str(_) | Value::Random(_) => return None,
    })
}

fn number_of(v: &Value) -> Result<f64, LangErr> {
    match v {
        Value::Num(n)
        | Value::Typed(n, _)
        | Value::Duration(n, _)
        | Value::Db(n)
        | Value::Pitch(n, _) => eval_num(n),
        _ => Ok(0.0),
    }
}

fn millis(n: f64, unit: DurUnit) -> Option<f64> {
    let rate = match sample_rate::get() {
        0 => 48_000.0,
        r => f64::from(r),
    };
    Some(match unit {
        DurUnit::S => n * 1e3,
        DurUnit::Ms => n,
        DurUnit::Us => n / 1e3,
        DurUnit::Ns => n / 1e6,
        DurUnit::Frames => n / rate * 1e3,
        DurUnit::Ticks | DurUnit::Hz => return None,
    })
}

// `v` on the scale all of a roll's values share
fn on_scale(v: &Value, pitch: bool, to: Scale) -> Result<Option<f64>, LangErr> {
    let n = number_of(v)?;
    Ok(match (scale_of(v, pitch), to) {
        (Some(from), to) if from == to => Some(n),
        (Some(Scale::Time(unit)), Scale::Time(DurUnit::Ms)) => millis(n, unit),
        (Some(Scale::Db), Scale::Num) => Some(db_to_linear(n)),
        (Some(Scale::Pitch(unit)), Scale::Pitch(PitchUnit::Semitones)) => pitch_semitones(n, unit),
        (Some(Scale::BareRatio), Scale::Pitch(PitchUnit::Semitones)) => {
            pitch_semitones(n, PitchUnit::Ratio)
        }
        _ => None,
    })
}

fn wrong(span: Span, msg: &str) -> LangErr {
    LangErr::new(Code::WrongType, span, msg)
}

fn roll(
    (lo, hi, step): (&Value, &Value, Option<&Value>),
    span: Span,
    pitch: bool,
    dice: &mut Dice,
) -> Result<Value, LangErr> {
    let all: Vec<&Value> = [lo, hi].into_iter().chain(step).collect();
    let mut scales = Vec::new();
    for v in &all {
        scales.push(scale_of(v, pitch).ok_or_else(|| {
            wrong(span, "roll takes numbers").with_hint("pick(saw, tri) takes a list")
        })?);
    }
    // a roll of one kind stays on it, but gain is drawn linear and pitch in
    // semitones, unless there are steps to count
    let first = scales[0];
    let same = scales.iter().all(|s| *s == first);
    let scale = match first {
        Scale::Db if step.is_none() => Scale::Num,
        Scale::Num if !same => Scale::Num,
        Scale::Time(_) if !same => Scale::Time(DurUnit::Ms),
        Scale::Pitch(_) if !same => Scale::Pitch(PitchUnit::Semitones),
        Scale::BareRatio if !same => Scale::Pitch(PitchUnit::Semitones),
        s => s,
    };
    // the evenly drawn ratio
    let ratio =
        step.is_none() && matches!(scale, Scale::BareRatio | Scale::Pitch(PitchUnit::Ratio));
    let mut on = Vec::new();
    for v in &all {
        let n = match ratio {
            true => pitch_semitones(number_of(v)?, PitchUnit::Ratio),
            false => on_scale(v, pitch, scale)?,
        };
        let n = n.ok_or_else(|| match ratio {
            true => LangErr::new(Code::OutOfRange, span, "a pitch ratio must be above 0"),
            false => wrong(span, "the values of roll(…) must be of one kind")
                .with_hint("beats with beats, times with times, numbers with numbers"),
        })?;
        on.push(n);
    }
    let (a, b) = (on[0].min(on[1]), on[0].max(on[1]));
    let n = match on.get(2) {
        Some(&step) => {
            if !(step.is_finite() && step > 0.0) {
                return Err(LangErr::new(
                    Code::OutOfRange,
                    span,
                    "the step of roll(…) must be above 0",
                ));
            }
            // a little slack, so that 0.1 steps reach 1.0
            let count = (((b - a) / step + 1e-6).floor() as usize).saturating_add(1);
            match dice {
                Dice::Try(0) => a,
                Dice::Try(1) => b,
                Dice::Try(_) => (a + step).min(b),
                Dice::Draw(_) => (a + dice.below(count) as f64 * step).min(b),
            }
        }
        None => match dice {
            Dice::Try(0) => a,
            Dice::Try(1) => b,
            // neither whole nor round
            Dice::Try(_) => a + (b - a) * 0.618_034,
            Dice::Draw(rng) => a + rng.next_f64() * (b - a),
        },
    };
    // a step's values are exact, and so are the ends that are tried
    let drawn = step.is_none() && matches!(dice, Dice::Draw(_));
    let as_ratio = |n: f64| (n / 12.0).exp2();
    let n = match (ratio, drawn) {
        (true, true) => {
            let (a, b) = (as_ratio(a), as_ratio(b));
            short(as_ratio(n), b - a).clamp(tidy(a), tidy(b))
        }
        (true, false) => tidy(as_ratio(n)),
        (false, true) => short(n, b - a).clamp(a, b),
        (false, false) => tidy(n).clamp(a, b),
    };
    let n = Num::Lit(n, span);
    Ok(match scale {
        Scale::Num | Scale::BareRatio => Value::Num(n),
        Scale::Time(unit) => Value::Duration(n, unit),
        Scale::Db => Value::Db(n),
        Scale::Pitch(unit) => Value::Pitch(n, unit),
    })
}

fn draw(r: &RandomValue, pitch: bool, dice: &mut Dice) -> Result<Value, LangErr> {
    match &r.kind {
        RandomKind::Roll { lo, hi, step } => roll((lo, hi, step.as_ref()), r.span, pitch, dice),
        RandomKind::Pick(values) => Ok(values[dice.below(values.len())].clone()),
    }
}

// Calls `f` for every place in `stmt` that a roll can be in: a value (with
// the name of its setting) or a number.
enum Place<'a> {
    Value(&'a mut Value, &'a str),
    Num(&'a mut Num),
    Clock(&'a mut ClockLit),
}

type Visit<'v> = &'v mut dyn FnMut(Place<'_>, Option<Kind>) -> Result<(), LangErr>;

fn each_item(items: &mut [Item], kind: Option<Kind>, f: Visit<'_>) -> Result<(), LangErr> {
    for item in items {
        match item {
            Item::Setting(id, v, over) => {
                f(Place::Value(v, &id.name), kind)?;
                if let Some(o) = over {
                    f(Place::Value(&mut o.value, "over"), kind)?;
                }
            }
            Item::In(n) => f(Place::Num(n), kind)?,
            Item::On(ClockRef::Lit(c)) | Item::Clock(c) => {
                f(Place::Clock(c), kind)?;
                if let Some(o) = &mut c.over {
                    f(Place::Value(&mut o.value, "over"), kind)?;
                }
            }
            Item::Step(s) => {
                f(Place::Num(&mut s.at), kind)?;
                for n in [&mut s.to, &mut s.chance, &mut s.jitter]
                    .into_iter()
                    .flatten()
                {
                    f(Place::Num(n), kind)?;
                }
            }
            Item::From(..) | Item::FromName(_) | Item::On(ClockRef::Path(_)) | Item::Made(_) => {}
        }
    }
    Ok(())
}

fn each_place(stmt: &mut Stmt, f: Visit<'_>) -> Result<(), LangErr> {
    match stmt {
        Stmt::Object(o) => {
            each_item(&mut o.items, o.kind.map(|k| k.0), f)?;
            for r in o.pipe.iter_mut().flatten() {
                each_item(&mut r.items, None, f)?;
            }
            for line in o.block.iter_mut().flat_map(|b| &mut b.lines) {
                for s in line.stmts_mut() {
                    each_place(s, f)?;
                }
            }
            Ok(())
        }
        Stmt::Let(l) => f(Place::Value(&mut l.value, &l.name.name), None),
        _ => Ok(()),
    }
}

/// How many try-outs cover every end and every value of the rolls in `stmt`
/// (none if it has no roll).
pub(super) fn tries(stmt: &mut Stmt) -> Result<usize, LangErr> {
    let mut most = 0;
    let mut count = |r: &RandomValue| {
        most = most.max(match &r.kind {
            RandomKind::Roll { .. } => 3,
            RandomKind::Pick(values) => values.len(),
        });
    };
    each_place(stmt, &mut |p, _| {
        match p {
            Place::Value(Value::Random(r), _) if r.once => count(r),
            Place::Num(Num::Roll(r)) => count(r),
            Place::Clock(c) => {
                if let Num::Roll(r) = &c.n {
                    count(r);
                }
            }
            _ => {}
        }
        Ok(())
    })?;
    Ok(most)
}

/// Puts a value in the place of each `roll(…)` and `pick(…)` of `stmt` that
/// draws once. `voice` is whether an object without a kind word is a voice
/// (`p` is its pitch).
pub(super) fn draw_all(stmt: &mut Stmt, voice: bool, dice: &mut Dice) -> Result<(), LangErr> {
    each_place(stmt, &mut |p, kind| {
        let is_voice = kind == Some(Kind::Voice) || (kind.is_none() && voice);
        match p {
            Place::Value(v, name) => {
                let pitch = name == "pitch" || (name == "p" && is_voice);
                if let Value::Random(r) = v
                    && r.once
                {
                    let drawn = draw(r, pitch, dice)?;
                    *v = drawn;
                }
            }
            Place::Num(n) => {
                if let Num::Roll(r) = n {
                    let span = r.span;
                    let Value::Num(drawn) = draw(r, false, dice)? else {
                        return Err(wrong(span, "a number is needed here"));
                    };
                    *n = drawn;
                }
            }
            Place::Clock(c) => {
                if let Num::Roll(r) = &c.n {
                    let span = r.span;
                    let Value::Duration(drawn, unit) = draw(r, false, dice)? else {
                        return Err(wrong(span, "a clock needs a unit: roll(80b, 130b)"));
                    };
                    c.n = drawn;
                    c.unit = Some(unit);
                }
            }
        }
        Ok(())
    })
}

// ---- text ----

fn expr_text(e: &Expr) -> String {
    let level = |e: &Expr| match e {
        Expr::Bin(_, BinOp::Add | BinOp::Sub, _) => 0,
        Expr::Bin(..) => 1,
        Expr::Neg(_) => 2,
        Expr::Num(_) | Expr::Var(_) => 3,
    };
    let at_least = |e: &Expr, l: u8| match level(e) >= l {
        true => expr_text(e),
        false => format!("({})", expr_text(e)),
    };
    match e {
        Expr::Num(n) => n.to_string(),
        Expr::Var(id) => format!("${}", id.name),
        Expr::Neg(e) => format!("-{}", at_least(e, 3)),
        Expr::Bin(a, op, b) => {
            // (the right side of `-` and `/` keeps its own)
            let (sign, left, right) = match op {
                BinOp::Add => ('+', 0, 0),
                BinOp::Sub => ('-', 0, 1),
                BinOp::Mul => ('*', 1, 1),
                BinOp::Div => ('/', 1, 2),
            };
            format!("{} {sign} {}", at_least(a, left), at_least(b, right))
        }
    }
}

/// A number as it was written.
pub(super) fn num_text(n: &Num) -> String {
    match n {
        Num::Lit(v, _) => v.to_string(),
        Num::Var(id) => format!("${}", id.name),
        Num::Expr(e, _) => format!("({})", expr_text(e)),
        Num::Roll(r) => random_text(r),
    }
}

fn unit_text(unit: DurUnit) -> &'static str {
    super::lower::unit_text(unit)
}

fn list(values: &[&Value]) -> String {
    let parts: Vec<String> = values.iter().map(|v| value_text(v)).collect();
    parts.join(", ")
}

fn random_text(r: &RandomValue) -> String {
    let body = match &r.kind {
        RandomKind::Roll { lo, hi, step } => {
            let args: Vec<&Value> = [lo, hi].into_iter().chain(step).collect();
            format!("roll({})", list(&args))
        }
        RandomKind::Pick(values) => format!("pick({})", list(&values.iter().collect::<Vec<_>>())),
    };
    if r.once {
        return body;
    }
    // `(roll(1, 2) every 4b by main over 1b)`
    let mut text = format!("({body} every ");
    let timing = r.timing.as_ref();
    match timing.and_then(|t| t.every.as_ref()) {
        Some(every) => text.push_str(&value_text(every)),
        None => text.push_str("note"),
    }
    if let Some(t) = timing {
        if let Some(ClockRef::Path(path)) = &t.by {
            text.push_str(&format!(" by {}", path_text(path)));
        }
        if let Some(over) = &t.over {
            text.push_str(&format!(" over {}", value_text(over)));
            if t.over_curve != crate::audio_processing::engine::glide::Curve::Lin {
                text.push_str(&format!(" {}", t.over_curve.text()));
            }
        }
    }
    text.push(')');
    text
}

pub(super) fn path_text(path: &[Ident]) -> String {
    let names: Vec<&str> = path.iter().map(|i| i.name.as_str()).collect();
    names.join(".")
}

/// A value as it was written: `200ms`, `($x * 2)`, `pick(0.5b, 1b, 2b)`.
pub(super) fn value_text(value: &Value) -> String {
    match value {
        Value::Num(n) | Value::Typed(n, _) => num_text(n),
        Value::Duration(n, unit) => format!("{}{}", num_text(n), unit_text(*unit)),
        Value::Db(n) => format!("{}db", num_text(n)),
        Value::Pitch(n, unit) => {
            let unit = match unit {
                PitchUnit::Semitones => "st",
                PitchUnit::Cents => "c",
                PitchUnit::Ratio => "x",
            };
            format!("{}{unit}", num_text(n))
        }
        Value::Word(w) => w.name.clone(),
        Value::Words(w) => w
            .iter()
            .map(|w| w.name.as_str())
            .collect::<Vec<_>>()
            .join("+"),
        Value::Str(s) => super::state::quoted(s),
        Value::Random(r) => random_text(r),
    }
}

fn clock_text(c: &ClockLit) -> String {
    format!("{}{}", num_text(&c.n), c.unit.map_or("", unit_text))
}

fn step_text(s: &Step) -> String {
    let mut out = num_text(&s.at);
    for (mark, n) in [("..", &s.to), ("%", &s.chance), ("~", &s.jitter)] {
        if let Some(n) = n {
            out.push_str(&format!("{mark}{}", num_text(n)));
        }
    }
    out
}

/// The names of the variables in a text of the language.
pub(super) fn vars_in(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut quoted = false;
    let mut escaped = false;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            '#' if !quoted => while chars.next_if(|(_, c)| *c != '\n').is_some() {},
            '$' if !quoted => {
                let rest = &text[i + 1..];
                let end = rest
                    .find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '-')))
                    .unwrap_or(rest.len());
                let name = rest[..end].to_string();
                if !out.contains(&name) {
                    out.push(name);
                }
            }
            _ => {}
        }
    }
    out
}

// ---- recipes ----

/// What of an object has a recipe, as written in a statement.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Part {
    Setting(String),
    In,
    On,
    Clock,
    Steps,
    /// The notes of a receiver of the pipe.
    Notes(usize),
    Receiver(usize, String),
}

/// A part that a statement sets: its value, and how that was made if by a roll
/// or a rolled variable.
#[derive(Clone, Debug)]
pub(super) struct Set {
    pub(super) part: Part,
    pub(super) value: String,
    pub(super) recipe: Option<String>,
}

/// An object statement's sets, with the paths its name may stand for (it can
/// be in a block), the likeliest first.
#[derive(Clone, Debug)]
pub(super) struct Sets {
    pub(super) kind: Option<Kind>,
    pub(super) paths: Vec<Vec<Ident>>,
    pub(super) sets: Vec<Set>,
    /// How many statements of its block follow this one.
    pub(super) block: usize,
}

fn num_rolls(vars: &Vars, n: &Num) -> bool {
    match n {
        Num::Lit(..) => false,
        Num::Var(id) => vars.is_rolled(&id.name),
        Num::Roll(_) => true,
        Num::Expr(e, _) => expr_rolls(vars, e),
    }
}

fn expr_rolls(vars: &Vars, e: &Expr) -> bool {
    match e {
        Expr::Num(_) => false,
        Expr::Var(id) => vars.is_rolled(&id.name),
        Expr::Neg(e) => expr_rolls(vars, e),
        Expr::Bin(a, _, b) => expr_rolls(vars, a) || expr_rolls(vars, b),
    }
}

/// Whether `v` is made by a roll that draws once, or from a rolled variable.
pub(super) fn value_rolls(vars: &Vars, v: &Value) -> bool {
    match v {
        Value::Num(n)
        | Value::Typed(n, _)
        | Value::Duration(n, _)
        | Value::Db(n)
        | Value::Pitch(n, _) => num_rolls(vars, n),
        Value::Word(_) | Value::Words(_) | Value::Str(_) => false,
        Value::Random(r) => {
            let of = |vs: &[&Value]| vs.iter().any(|v| value_rolls(vars, v));
            r.once
                || match &r.kind {
                    RandomKind::Roll { lo, hi, step } => {
                        of(&[lo, hi]) || step.as_ref().is_some_and(|s| of(&[s]))
                    }
                    RandomKind::Pick(values) => values.iter().any(|v| value_rolls(vars, v)),
                }
                || r.timing.as_ref().is_some_and(|t| {
                    [&t.every, &t.over]
                        .into_iter()
                        .flatten()
                        .any(|v| value_rolls(vars, v))
                })
        }
    }
}

fn step_rolls(vars: &Vars, s: &Step) -> bool {
    [
        Some(&s.at),
        s.to.as_ref(),
        s.chance.as_ref(),
        s.jitter.as_ref(),
    ]
    .into_iter()
    .flatten()
    .any(|n| num_rolls(vars, n))
}

// the steps of `items`, as text
fn steps_text(items: &[Item]) -> String {
    let steps: Vec<String> = items
        .iter()
        .filter_map(|i| match i {
            Item::Step(s) => Some(step_text(s)),
            _ => None,
        })
        .collect();
    steps.join(" ")
}

// what an item sets, in text, and whether by a roll
fn item_set(vars: &Vars, item: &Item, receiver: Option<usize>) -> Option<(Part, String, bool)> {
    Some(match item {
        Item::Setting(id, v, _) => (
            match receiver {
                Some(i) => Part::Receiver(i, id.name.clone()),
                None => Part::Setting(id.name.clone()),
            },
            value_text(v),
            value_rolls(vars, v),
        ),
        Item::In(n) => (Part::In, num_text(n), num_rolls(vars, n)),
        Item::On(ClockRef::Lit(c)) => (Part::On, clock_text(c), num_rolls(vars, &c.n)),
        Item::On(ClockRef::Path(p)) => (Part::On, path_text(p), false),
        Item::Clock(c) => (Part::Clock, clock_text(c), num_rolls(vars, &c.n)),
        Item::Step(_) | Item::From(..) | Item::FromName(_) | Item::Made(_) => return None,
    })
}

// The sets of `items`, the steps last. Takes the `Made` items out.
fn sets_of(items: &mut Vec<Item>, vars: &Vars, receiver: Option<usize>, out: &mut Vec<Set>) {
    let steps = match receiver {
        Some(i) => Part::Notes(i),
        None => Part::Steps,
    };
    let mut made_steps = None;
    let mut kept = Vec::with_capacity(items.len());
    for item in items.drain(..) {
        if let Item::Made(recipe) = &item {
            let text = recipe.first().and_then(|r| item_set(vars, r, receiver));
            match (text, out.last_mut()) {
                (Some((_, text, _)), Some(last)) => last.recipe = Some(text),
                _ => made_steps = Some(steps_text(recipe)),
            }
            continue;
        }
        if let Some((part, text, rolls)) = item_set(vars, &item, receiver) {
            out.push(Set {
                part,
                value: String::new(),
                recipe: rolls.then_some(text),
            });
        }
        kept.push(item);
    }
    *items = kept;
    let has = items.iter().any(|i| matches!(i, Item::Step(_)));
    if has {
        let rolls = (items.iter()).any(|i| matches!(i, Item::Step(s) if step_rolls(vars, s)));
        let recipe = made_steps.or_else(|| rolls.then(|| steps_text(items)));
        out.push(Set {
            part: steps,
            value: String::new(),
            recipe,
        });
    }
}

/// The value of what one part of a statement sets: `0.5`, `1 3%50`.
pub(super) fn items_text(items: &[Item]) -> String {
    let vars = Vars::default();
    match items.iter().find_map(|i| item_set(&vars, i, None)) {
        Some((_, text, _)) => text,
        None => steps_text(items),
    }
}

/// What `stmt` sets, itself first and then what its block holds. Takes the
/// `= RECIPE`s out of it.
pub(super) fn take_sets(stmt: &mut Stmt, vars: &Vars) -> Vec<Sets> {
    take_sets_in(stmt, vars, &[])
}

/// The same for a statement that is about something in `above`.
pub(super) fn take_sets_in(stmt: &mut Stmt, vars: &Vars, above: &[Vec<Ident>]) -> Vec<Sets> {
    let mut out = Vec::new();
    take(stmt, vars, above, &mut out);
    out
}

fn take(stmt: &mut Stmt, vars: &Vars, above: &[Vec<Ident>], out: &mut Vec<Sets>) {
    let Stmt::Object(o) = stmt else { return };
    let mut sets = Vec::new();
    sets_of(&mut o.items, vars, None, &mut sets);
    for (i, r) in o.pipe.iter_mut().flatten().enumerate() {
        sets_of(&mut r.items, vars, Some(i), &mut sets);
    }
    let Target::Path(path) = &o.target else {
        return;
    };
    let mut paths: Vec<Vec<Ident>> = above
        .iter()
        .rev()
        .map(|p| p.iter().chain(path).cloned().collect())
        .collect();
    paths.push(path.clone());
    // what is declared deeper in a group's block: by its whole path first
    if above.len() > 1 {
        paths.insert(0, above.iter().flatten().chain(path).cloned().collect());
    }
    let me = out.len();
    out.push(Sets {
        kind: o.kind.map(|k| k.0),
        paths,
        sets,
        block: 0,
    });
    let mut above = above.to_vec();
    above.push(path.clone());
    for line in o.block.iter_mut().flat_map(|b| &mut b.lines) {
        for s in line.stmts_mut() {
            take(s, vars, &above, out);
        }
    }
    out[me].block = out.len() - me - 1;
}

impl Sets {
    /// The same for the voice `to` stands for, of the several that `from` does.
    pub(super) fn moved(&self, from: &[Ident], to: &[Ident]) -> Sets {
        let mut sets = self.clone();
        for path in &mut sets.paths {
            if let Some(rest) = path.strip_prefix(from) {
                *path = to.iter().chain(rest).cloned().collect();
            }
        }
        sets
    }

    // the sets of a receiver, for each of those it became (`now[i]`: how many
    // the `i`th did)
    fn widen(&mut self, now: &[usize]) {
        let of = |part: &Part| match part {
            Part::Notes(i) | Part::Receiver(i, _) => Some(*i),
            _ => None,
        };
        let mut wide = Vec::with_capacity(self.sets.len());
        for set in &self.sets {
            let Some(i) = of(&set.part) else {
                wide.push(set.clone());
                continue;
            };
            let first: usize = now[..i].iter().sum();
            for to in first..first + now[i] {
                let part = match &set.part {
                    Part::Receiver(_, n) => Part::Receiver(to, n.clone()),
                    _ => Part::Notes(to),
                };
                wide.push(Set {
                    part,
                    ..set.clone()
                });
            }
        }
        self.sets = wide;
    }
}

/// Makes each receiver of `stmt` that names a voice in several groups
/// (`| trig stab`) one for each of them, and `sets` with it.
pub(super) fn spread_pipes(es: &EngineState, stmt: &mut Object, sets: &mut [Sets]) {
    spread_in(es, stmt, &[], sets, &mut 0);
}

// `above`: what the block the statement is in belongs to
fn spread_in(
    es: &EngineState,
    o: &mut Object,
    above: &[(Ident, Vec<String>)],
    sets: &mut [Sets],
    me: &mut usize,
) {
    let Target::Path(path) = &o.target else {
        return;
    };
    let Some((name, owners)) = path.split_last() else {
        return;
    };
    let here = *me;
    *me += 1;
    if let Some(pipe) = &mut o.pipe {
        // what holds the seq: its own name is itself, and that of one of its
        // members is that member
        let holder = owners.last().or(above.last().map(|a| &a.0));
        let own = |id: &Ident| {
            holder.is_some_and(|h| {
                h.name == id.name
                    || owners.is_empty() && above.last().is_some_and(|a| a.1.contains(&id.name))
                    || (groups_named(es, &h.name).iter()).any(|g| {
                        es.groups[g].name == id.name || member_named(es, *g, &id.name).is_some()
                    })
            })
        };
        let mut now = Vec::with_capacity(pipe.len());
        let mut wide = Vec::with_capacity(pipe.len());
        for r in pipe.drain(..) {
            let to = match &r.target {
                Some(path) if !matches!(path.as_slice(), [one] if own(one)) => spread(es, path),
                _ => Vec::new(),
            };
            if to.len() < 2 {
                now.push(1);
                wide.push(r);
                continue;
            }
            now.push(to.len());
            wide.extend(to.into_iter().map(|path| Receiver {
                target: Some(path),
                ..r.clone()
            }));
        }
        *pipe = wide;
        if let Some(s) = sets.get_mut(here) {
            s.widen(&now);
        }
    }
    let Some(block) = &mut o.block else { return };
    // the voices the block of a group has
    let names = (block.lines.iter().flat_map(Line::stmts))
        .filter_map(|s| match s {
            Stmt::Object(Object {
                kind: None | Some((Kind::Voice, _)),
                target: Target::Path(p),
                ..
            }) => p.last().map(|i| i.name.clone()),
            _ => None,
        })
        .collect();
    let mut above = above.to_vec();
    above.push((name.clone(), names));
    for s in block.lines.iter_mut().flat_map(Line::stmts_mut) {
        if let Stmt::Object(o) = s {
            spread_in(es, o, &above, sets, me);
        }
    }
}

/// Fills in the values `stmt` has now that its rolls are drawn.
pub(super) fn put_values(stmt: &Stmt, sets: &mut [Sets]) {
    let mut texts = Vec::new();
    values(stmt, &mut texts);
    for (set, text) in sets.iter_mut().flat_map(|s| &mut s.sets).zip(texts) {
        set.value = text;
    }
}

fn values(stmt: &Stmt, out: &mut Vec<String>) {
    let Stmt::Object(o) = stmt else { return };
    let Target::Path(_) = &o.target else { return };
    let vars = Vars::default();
    let lists = std::iter::once((&o.items, None)).chain(
        (o.pipe.iter().flatten())
            .enumerate()
            .map(|(i, r)| (&r.items, Some(i))),
    );
    for (items, receiver) in lists {
        out.extend(
            items
                .iter()
                .filter_map(|i| Some(item_set(&vars, i, receiver)?.1)),
        );
        if items.iter().any(|i| matches!(i, Item::Step(_))) {
            out.push(steps_text(items));
        }
    }
    for line in o.block.iter().flat_map(|b| &b.lines) {
        for s in line.stmts() {
            values(s, out);
        }
    }
}
