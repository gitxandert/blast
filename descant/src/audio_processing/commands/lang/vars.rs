//! `let` variables (REQ-056 §6): a session table, and the pass that replaces
//! `$name` and `(expr)` by plain numbers before a statement is lowered, so
//! objects store numbers and `state` shows those.

use super::ast::*;
use super::errors::{Code, LangErr, Span, no_roll_here, not_here};
use super::schema::db_to_linear;
use std::collections::HashMap;

/// What a `let` holds.
#[derive(Clone, Debug, PartialEq)]
pub enum VarValue {
    Num(f64),
    Duration(f64, DurUnit),
    Pitch(f64, PitchUnit),
    Word(String),
    Str(String),
}

impl VarValue {
    fn what(&self) -> &'static str {
        match self {
            VarValue::Num(_) => "a number",
            VarValue::Duration(..) => "a duration",
            VarValue::Pitch(..) => "a pitch",
            VarValue::Word(_) => "a word",
            VarValue::Str(_) => "a text",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Var {
    value: VarValue,
    /// How it was made, if by a roll or from a rolled variable.
    recipe: Option<String>,
    /// Later ones are higher.
    age: u64,
}

/// The session's variables.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Vars {
    map: HashMap<String, Var>,
    age: u64,
}

// a recipe without its `every`: its timer can have ended since
fn once_text(recipe: &str) -> String {
    let v = super::lower::recipe_value(recipe);
    v.map_or_else(|| recipe.to_string(), |v| super::roll::value_text(&v))
}

impl Vars {
    /// Stores (or replaces) `name`; `recipe` is how a rolled one was made.
    pub fn set(&mut self, name: &str, value: VarValue, recipe: Option<String>) {
        self.age += 1;
        let var = Var {
            value,
            recipe,
            age: self.age,
        };
        self.map.insert(name.to_string(), var);
    }

    /// The value of `name`.
    pub fn get(&self, name: &str) -> Option<VarValue> {
        self.map.get(name).map(|v| v.value.clone())
    }

    /// Whether `name` was rolled, or made from a rolled one.
    pub fn is_rolled(&self, name: &str) -> bool {
        self.map.get(name).is_some_and(|v| v.recipe.is_some())
    }

    /// How `name` was made, if it was rolled.
    pub(super) fn recipe(&self, name: &str) -> Option<&str> {
        self.map.get(name)?.recipe.as_deref()
    }

    /// Every rolled variable, oldest first, with how it was made.
    pub(super) fn rolled(&self) -> Vec<(&str, &str)> {
        let mut all: Vec<_> = (self.map.iter())
            .filter_map(|(n, v)| Some((v.age, n.as_str(), v.recipe.as_deref()?)))
            .collect();
        all.sort_unstable();
        all.into_iter().map(|(_, n, r)| (n, r)).collect()
    }

    /// A rolled variable was rolled again, by the recipe `by`: one that was made
    /// in another way since stays as it is.
    pub(super) fn change(&mut self, name: &str, by: &str, value: VarValue) {
        if let Some(v) = self.map.get_mut(name)
            && let Some(recipe) = &v.recipe
            && (recipe == by || once_text(recipe) == once_text(by))
        {
            v.value = value;
        }
    }

    /// `then` with the values that its rolled variables have now.
    pub(super) fn rolled_since(&self, mut then: Vars) -> Vars {
        for (name, v) in &mut then.map {
            if let Some(now) = self.map.get(name).filter(|_| v.recipe.is_some()) {
                *v = now.clone();
            }
        }
        then
    }

    /// Whether no variable was made since `old`.
    pub(super) fn same_as(&self, old: &Vars) -> bool {
        self.age == old.age
    }

    /// `name` has another recipe for the same value.
    pub(super) fn set_recipe(&mut self, name: &str, recipe: String) {
        if let Some(v) = self.map.get_mut(name)
            && v.recipe.is_some()
        {
            v.recipe = Some(recipe);
        }
    }

    /// Whether `text` uses the variable `name`, also by way of others.
    pub(super) fn made_from(&self, text: &str, name: &str) -> bool {
        let mut left = super::roll::vars_in(text);
        let mut seen: Vec<String> = Vec::new();
        while let Some(v) = left.pop() {
            if v == name {
                return true;
            }
            if !seen.contains(&v) {
                let recipe = self.recipe(&v);
                left.extend(recipe.map(super::roll::vars_in).unwrap_or_default());
                seen.push(v);
            }
        }
        false
    }

    /// `let x = 2.7 = roll(1, 4)`, oldest first: each variable that `text`
    /// uses, or that these use, and with `rolled` every rolled one.
    /// Those that roll themselves come apart, for after the clocks they count on.
    pub fn lines(&self, text: &str, rolled: bool) -> (Vec<String>, Vec<String>) {
        let mut names: Vec<String> = super::roll::vars_in(text);
        if rolled {
            let all = self.map.iter().filter(|(_, v)| v.recipe.is_some());
            names.extend(all.map(|(n, _)| n.clone()));
        }
        let mut vars: Vec<(&String, &Var)> = Vec::new();
        while let Some(name) = names.pop() {
            let Some((name, var)) = self.map.get_key_value(&name) else {
                continue;
            };
            if vars.iter().any(|(n, _)| *n == name) {
                continue;
            }
            names.extend(var.recipe.iter().flat_map(|r| super::roll::vars_in(r)));
            vars.push((name, var));
        }
        vars.sort_by_key(|(_, v)| v.age);
        let (mut first, mut last) = (Vec::new(), Vec::new());
        for (name, v) in vars {
            let value = super::roll::value_text(&v.value.literal(Span::default()));
            match &v.recipe {
                Some(r) if r.contains(" every ") => {
                    last.push(format!("let {name} = {value} = {r}"));
                }
                Some(r) => first.push(format!("let {name} = {value} = {r}")),
                None => first.push(format!("let {name} = {value}")),
            }
        }
        (first, last)
    }

    pub(super) fn lookup(&self, id: &Ident) -> Result<VarValue, LangErr> {
        self.get(&id.name).ok_or_else(|| {
            LangErr::new(
                Code::UnknownName,
                id.span,
                format!("unknown variable '${}'", id.name),
            )
            .with_suggestion(&id.name, self.map.keys().map(String::as_str))
        })
    }
}

fn not_a_number(id: &Ident, what: &str) -> LangErr {
    LangErr::new(
        Code::WrongType,
        id.span,
        format!("'${}' holds {what}, and a number is needed here", id.name),
    )
}

fn var_number(vars: &Vars, id: &Ident) -> Result<f64, LangErr> {
    match vars.lookup(id)? {
        VarValue::Num(v) => Ok(v),
        other => Err(not_a_number(id, other.what())),
    }
}

impl VarValue {
    /// It as a value, as if it had been written at `at`.
    pub(super) fn literal(&self, at: Span) -> Value {
        match self {
            VarValue::Num(n) => Value::Num(Num::Lit(*n, at)),
            VarValue::Duration(n, unit) => Value::Duration(Num::Lit(*n, at), *unit),
            VarValue::Pitch(n, unit) => Value::Pitch(Num::Lit(*n, at), *unit),
            VarValue::Word(w) => Value::Word(Ident {
                name: w.clone(),
                span: at,
            }),
            VarValue::Str(s) => Value::Str(s.clone()),
        }
    }
}

/// The value of an expression; division by zero is E403.
pub fn eval_expr(vars: &Vars, e: &Expr, span: Span) -> Result<f64, LangErr> {
    match e {
        Expr::Num(v) => Ok(*v),
        Expr::Var(id) => var_number(vars, id),
        Expr::Neg(inner) => Ok(-eval_expr(vars, inner, span)?),
        Expr::Bin(a, op, b) => {
            let (a, b) = (eval_expr(vars, a, span)?, eval_expr(vars, b, span)?);
            Ok(match op {
                BinOp::Add => a + b,
                BinOp::Sub => a - b,
                BinOp::Mul => a * b,
                BinOp::Div if b == 0.0 => {
                    return Err(LangErr::new(Code::OutOfRange, span, "division by zero"));
                }
                BinOp::Div => a / b,
            })
        }
    }
}

/// The value of a number.
pub fn eval(vars: &Vars, n: &Num) -> Result<f64, LangErr> {
    let v = match n {
        Num::Lit(v, _) => *v,
        Num::Var(id) => var_number(vars, id)?,
        Num::Expr(e, span) => eval_expr(vars, e, *span)?,
        Num::Roll(r) => return Err(no_roll_here(r.span)),
    };
    if v.is_finite() {
        Ok(v)
    } else {
        Err(LangErr::new(
            Code::OutOfRange,
            n.span(),
            "the number is too large",
        ))
    }
}

fn subst_num(vars: &Vars, n: &mut Num) -> Result<(), LangErr> {
    if let Num::Roll(r) = n {
        return subst_random(vars, r);
    }
    if !matches!(n, Num::Lit(..)) {
        let span = n.span();
        *n = Num::Lit(eval(vars, n)?, span);
    }
    Ok(())
}

fn subst_clock(vars: &Vars, c: &mut ClockLit) -> Result<(), LangErr> {
    // a bare `$var` takes its unit from the variable
    if c.unit.is_none()
        && let Num::Var(id) = &c.n
    {
        return match vars.lookup(id)? {
            VarValue::Duration(n, unit) => {
                c.unit = Some(unit);
                c.n = Num::Lit(n, id.span);
                match &mut c.over {
                    Some(o) => subst_value(vars, &mut o.value),
                    None => Ok(()),
                }
            }
            _ => Err(LangErr::new(
                Code::WrongType,
                id.span,
                "a clock needs a unit: ($x)b",
            )),
        };
    }
    subst_num(vars, &mut c.n)?;
    if let Some(o) = &mut c.over {
        subst_value(vars, &mut o.value)?;
    }
    Ok(())
}

fn subst_value(vars: &Vars, v: &mut Value) -> Result<(), LangErr> {
    match v {
        // a bare `$x` can hold a duration, and then it is one
        Value::Num(Num::Var(id)) => *v = vars.lookup(id)?.literal(id.span),
        Value::Num(n)
        | Value::Typed(n, _)
        | Value::Duration(n, _)
        | Value::Db(n)
        | Value::Pitch(n, _) => subst_num(vars, n)?,
        Value::Random(r) => subst_random(vars, r)?,
        Value::Word(_) | Value::Words(_) | Value::Str(_) => {}
    }
    Ok(())
}

fn subst_random(vars: &Vars, r: &mut RandomValue) -> Result<(), LangErr> {
    match &mut r.kind {
        RandomKind::Roll { lo, hi, step } => {
            for v in [lo, hi].into_iter().chain(step) {
                subst_value(vars, v)?;
            }
        }
        RandomKind::Pick(values) => {
            for v in values {
                subst_value(vars, v)?;
            }
        }
    }
    Ok(())
}

fn subst_step(vars: &Vars, s: &mut Step) -> Result<(), LangErr> {
    subst_num(vars, &mut s.at)?;
    if let Some(n) = &mut s.to {
        subst_num(vars, n)?;
    }
    if let Some(n) = &mut s.chance {
        subst_num(vars, n)?;
    }
    if let Some(n) = &mut s.jitter {
        subst_num(vars, n)?;
    }
    Ok(())
}

fn subst_items(vars: &Vars, items: &mut [Item]) -> Result<(), LangErr> {
    for item in items {
        match item {
            Item::From(..) | Item::FromName(_) | Item::On(ClockRef::Path(_)) | Item::Made(_) => {}
            Item::On(ClockRef::Lit(c)) | Item::Clock(c) => subst_clock(vars, c)?,
            Item::In(n) => subst_num(vars, n)?,
            Item::Setting(_, v, over) => {
                subst_value(vars, v)?;
                if let Some(o) = over {
                    subst_value(vars, &mut o.value)?;
                }
            }
            Item::Step(s) => subst_step(vars, s)?,
        }
    }
    Ok(())
}

/// Replaces every variable and expression in `stmt` (and its block) by the
/// plain value; the first problem is the error (E301 unknown variable, E402
/// a duration where a number is needed, E403 division by zero).
pub fn substitute(vars: &Vars, stmt: &mut Stmt) -> Result<(), LangErr> {
    match stmt {
        Stmt::Object(o) => {
            subst_items(vars, &mut o.items)?;
            if let Some(block) = &mut o.block {
                for line in &mut block.lines {
                    for s in line.stmts_mut() {
                        substitute(vars, s)?;
                    }
                }
            }
            if let Some(receivers) = &mut o.pipe {
                for r in receivers {
                    subst_items(vars, &mut r.items)?;
                }
            }
            Ok(())
        }
        Stmt::Let(l) => subst_value(vars, &mut l.value),
        Stmt::Action(_)
        | Stmt::Source(_)
        | Stmt::Folder(_)
        | Stmt::Query(_)
        | Stmt::End(_)
        | Stmt::Reroll(_) => Ok(()),
    }
}

/// What a `let` stores. The value has been through `substitute`, and a roll has
/// been drawn.
pub fn let_value(vars: &Vars, l: &Let) -> Result<VarValue, LangErr> {
    match &l.value {
        Value::Num(n) | Value::Typed(n, _) => Ok(VarValue::Num(eval(vars, n)?)),
        Value::Duration(n, unit) => Ok(VarValue::Duration(eval(vars, n)?, *unit)),
        // decibels are stored as the linear gain they mean
        Value::Db(n) => Ok(VarValue::Num(db_to_linear(eval(vars, n)?))),
        Value::Pitch(n, unit) => Ok(VarValue::Pitch(eval(vars, n)?, *unit)),
        Value::Word(id) => Ok(VarValue::Word(id.name.clone())),
        Value::Str(s) => Ok(VarValue::Str(s.clone())),
        Value::Words(w) => Err(LangErr::new(
            Code::WrongType,
            w[0].span,
            "a variable holds one word",
        )),
        Value::Random(r) => Err(not_here(r.span)),
    }
}
