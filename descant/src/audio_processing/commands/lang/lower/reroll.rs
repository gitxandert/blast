//! `reroll`: draws the values that a roll made again, by their recipes
//! (`recipes.rs`). It works out what to draw (`plan`), then puts the new values
//! the way statements would (`lower_object`), and the recipes stay.
//!
//! With `over`, what can't glide goes in entries of its own that are due when
//! the glide ends (`Out::late`). With `every`, a timer repeats it: see
//! `timers.rs`.

use super::super::parser::{Parse, parse};
use super::*;
use crate::audio_processing::commands::edits::Side;
use crate::audio_processing::commands::reprs::StageRec;
use crate::audio_processing::commands::{RndDrawArgs, TempoId, UnscheduleArgs};

/// The most entries one `reroll` that waits takes, so that a removed object
/// takes few others along and the table has room.
const ENTRIES: usize = 24;

/// An entry due when the glide of a `reroll` ends, and what the mirror knows of
/// it.
pub(in super::super) type Late = (Command, Vec<StageRec>);

/// How long the glide of a `reroll` is.
#[derive(Clone, Copy)]
pub(super) struct Slide {
    secs: f64,
    curve: Curve,
}

/// A value drawn again, and the statement that sets it.
#[derive(Clone)]
struct Fresh {
    id: RecipeOf,
    /// What it is called: `lead.lo.cutoff`.
    name: String,
    recipes: Vec<(RecipePart, Recipe)>,
    stmt: Object,
    glides: bool,
}

/// A value that was drawn for a voice in a group: what it is called there, how
/// it was made and what it was.
struct Twin {
    name: String,
    was: Vec<(RecipePart, String, Option<String>)>,
    fresh: Fresh,
}

/// What a `reroll` does.
pub(super) struct Plan {
    /// The variables as they are then, and those that were drawn.
    pub(super) vars: Vars,
    drawn: Vec<(String, String, VarValue)>,
    fresh: Vec<Fresh>,
    /// Values with `every 4b` that draw one now.
    draws: Vec<(RecipeOf, ProcId, ProcOwner)>,
    /// What kept its value, and why.
    kept: Vec<String>,
    /// The names it was given, as they are, sorted: `$x`, `lead.lo`.
    pub(super) key: Vec<String>,
}

type Found = (Plan, Option<(TempoId, f64)>, Option<Slide>, Option<TempoId>);

enum Pick {
    Var(String),
    Object(RecipeOf),
}

// `KIND PATH ITEMS`, read back
pub(super) fn read(text: &str) -> Result<Stmt, LangErr> {
    let src = super::super::errors::Source {
        name: "recipe",
        text,
    };
    let broken = || LangErr::new(Code::Unexpected, Span::default(), "it can't be read back");
    match parse(src) {
        Ok(Parse::Complete(script)) => {
            let line = script.lines.into_iter().next();
            let stmt = line.and_then(|l| l.stmts().next().cloned());
            stmt.ok_or_else(broken)
        }
        Ok(Parse::Incomplete) => Err(broken()),
        Err(e) => Err(e.into_iter().next().unwrap_or_else(broken)),
    }
}

/// A recipe as a value. That of a variable which rolls itself has an `every`.
pub(super) fn read_value(recipe: &str) -> Result<Value, LangErr> {
    match read(&format!("let v = {recipe}"))? {
        Stmt::Let(l) => Ok(l.value),
        _ => Ok(Value::Str(String::new())),
    }
}

/// `v` as it draws once: a variable's `every` is its timer's.
pub(super) fn drawn_once(mut v: Value) -> Value {
    if let Value::Random(r) = &mut v {
        r.once = true;
        r.timing = None;
    }
    v
}

fn plain<T>(r: Res<T>) -> Result<T, LangErr> {
    r.map_err(|Errs(es)| {
        let none = || LangErr::new(Code::WrongType, Span::default(), "it can't be set");
        es.into_iter().next().unwrap_or_else(none)
    })
}

// `(roll(…) every 4b)`, not `every note`
fn timed(v: &Value) -> Option<bool> {
    match v {
        Value::Random(r) if !r.once => Some(r.timing.as_ref().is_some_and(|t| t.every.is_some())),
        _ => None,
    }
}

// the variables that a text uses are drawn first, `name` after them
fn in_order(vars: &Vars, name: &str, all: &[String], out: &mut Vec<String>) {
    if out.iter().any(|n| n == name) || !all.iter().any(|n| n == name) {
        return;
    }
    // (a variable never leads back to itself: it has no recipe then)
    for v in roll::vars_in(vars.recipe(name).unwrap_or_default()) {
        in_order(vars, &v, all, out);
    }
    out.push(name.to_string());
}

// an object and what of it a recipe is for, as words of the language
fn item_text(part: RecipePart, text: &str) -> String {
    match part {
        RecipePart::Setting(name) => format!("{name}={text}"),
        RecipePart::In => format!("in {text}"),
        RecipePart::On => format!("on {text}"),
        RecipePart::Clock | RecipePart::Steps | RecipePart::Notes(_) => text.to_string(),
        RecipePart::Receiver(_, name) => format!("{name}={text}"),
    }
}

// a receiver's items with the recipes of `fresh` in the place of values, and
// the others' values
fn receiver_items(items: Vec<Item>, fresh: impl Fn(RecipePart) -> bool, i: usize) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::new();
    for item in items {
        let Item::Made(recipe) = item else {
            out.push(item);
            continue;
        };
        let steps = matches!(recipe.first(), Some(Item::Step(_)));
        let part = match recipe.first() {
            Some(Item::Setting(id, ..)) if id.name == "order" => RecipePart::Receiver(i, "order"),
            Some(Item::Setting(..)) => RecipePart::Receiver(i, "rand"),
            _ => RecipePart::Notes(i),
        };
        if !fresh(part) {
            continue;
        }
        if steps {
            out.retain(|i| !matches!(i, Item::Step(_)));
        } else {
            out.pop();
        }
        out.extend(recipe);
    }
    out
}

impl CmdProcessor {
    // ---- what there is ----

    fn holder(&self, id: RecipeOf) -> Option<RecipeOf> {
        let es = &self.engine_state;
        let of = |owner: ProcOwner| match owner {
            ProcOwner::Voice(v) => Some(RecipeOf::Object(AnyId::Voice(v))),
            ProcOwner::Group(g) => Some(RecipeOf::Object(AnyId::Group(g))),
            ProcOwner::Session => None,
        };
        match id {
            RecipeOf::Object(AnyId::Voice(v)) => {
                let g = es.voices.get(&v)?.group?;
                Some(RecipeOf::Object(AnyId::Group(g)))
            }
            RecipeOf::Object(AnyId::Group(g)) => {
                let outer = es.groups.get(&g)?.parent?;
                Some(RecipeOf::Object(AnyId::Group(outer)))
            }
            RecipeOf::Object(AnyId::Proc(p)) => {
                let r = es.procs.get(&p)?;
                r.packet.map(RecipeOf::Packet).or_else(|| of(r.owner))
            }
            RecipeOf::Object(AnyId::Fx { owner, .. }) => match owner {
                FxOwner::Voice(v) => of(ProcOwner::Voice(v)),
                FxOwner::Group(g) => of(ProcOwner::Group(g)),
            },
            RecipeOf::Object(AnyId::Wave { voice, .. }) => of(ProcOwner::Voice(voice)),
            RecipeOf::Packet(p) => of(es.packets.get(&p)?.owner),
            _ => None,
        }
    }

    fn held_by(&self, id: RecipeOf, top: RecipeOf) -> bool {
        let mut at = Some(id);
        while let Some(id) = at {
            if id == top {
                return true;
            }
            at = self.holder(id);
        }
        false
    }

    // a voice with all it holds goes in one entry
    fn entry_of(&self, id: RecipeOf) -> RecipeOf {
        let mut at = id;
        while !matches!(at, RecipeOf::Object(AnyId::Voice(_) | AnyId::Group(_)))
            && let Some(up) = self.holder(at)
        {
            at = up;
        }
        at
    }

    fn rnd_target(r: &RndRepr) -> RecipeOf {
        let owner = match r.owner {
            ProcOwner::Voice(v) => AnyId::Voice(v),
            ProcOwner::Group(g) => AnyId::Group(g),
            ProcOwner::Session => return RecipeOf::Object(AnyId::Proc(r.id)),
        };
        RecipeOf::Object(match (r.owner, r.target) {
            (ProcOwner::Voice(v), LfoTarget::Fx { id, .. }) => AnyId::Fx {
                owner: FxOwner::Voice(v),
                id,
            },
            (ProcOwner::Group(g), LfoTarget::Fx { id, .. }) => AnyId::Fx {
                owner: FxOwner::Group(g),
                id,
            },
            (ProcOwner::Voice(voice), LfoTarget::Wave { id, .. }) => AnyId::Wave { voice, id },
            _ => owner,
        })
    }

    // the kind word a statement about it needs, and its path
    fn stmt_name(&self, id: RecipeOf) -> Option<(Kind, String)> {
        let es = &self.engine_state;
        let of = |owner: FxOwner| match owner {
            FxOwner::Voice(v) => es.display_name(v),
            FxOwner::Group(g) => es.group_path(g),
        };
        Some(match id {
            RecipeOf::Packet(p) => {
                let p = es.packets.get(&p)?;
                (Kind::Packet, es.owner_path(p.owner, &p.name))
            }
            RecipeOf::Vis(v) => (Kind::Vis, es.vis_by_id(v)?.name.clone()),
            RecipeOf::Object(any) => match any {
                AnyId::Voice(v) => (Kind::Voice, es.display_name(v)?),
                AnyId::Group(g) => (Kind::Group, es.group_path(g)?),
                AnyId::Tempo(_) => (Kind::Clock, es.name_of(any)),
                AnyId::Tuning(_) => (Kind::Tuning, es.name_of(any)),
                AnyId::Buffer(_) => (Kind::Buffer, es.name_of(any)),
                AnyId::Proc(p) => {
                    let r = es.procs.get(&p)?;
                    let kind = match (&r.lfo, &r.env) {
                        (Some(_), _) => Kind::Lfo,
                        (_, Some(_)) => Kind::Env,
                        _ => Kind::Seq,
                    };
                    (kind, es.proc_path(p)?)
                }
                AnyId::Fx { owner, id } => {
                    let f = es.fx_list(owner).iter().find(|f| f.id == id)?;
                    let path = format!("{}.{}", of(owner)?, f.name);
                    (fx_language_kind(f.kind), path)
                }
                AnyId::Wave { voice, id } => {
                    let w = es.wave_list(voice).iter().find(|w| w.id == id)?;
                    (
                        Kind::Wave,
                        format!("{}.{}", es.display_name(voice)?, w.name),
                    )
                }
                AnyId::Track(_) => return None,
            },
        })
    }

    // What `name` stands for, and what a timer calls it: a voice in several
    // groups is one of each, under the name as written.
    fn picked(&self, name: &RerollName, vars: &Vars) -> Result<(Vec<Pick>, String), LangErr> {
        let path = match name {
            RerollName::Var(id) => {
                vars.lookup(id)?;
                return Ok((vec![Pick::Var(id.name.clone())], format!("${}", id.name)));
            }
            RerollName::Path(path) => path,
        };
        let several = spread(&self.engine_state, path);
        if several.len() > 1 {
            let mut picks = Vec::with_capacity(several.len());
            for path in several {
                picks.extend(self.picked(&RerollName::Path(path), vars)?.0);
            }
            return Ok((picks, roll::path_text(path)));
        }
        let path = several.first().unwrap_or(path);
        let named = match (lookup(&self.engine_state, path), path.as_slice()) {
            (Err(e), [one]) if e.code == Code::UnknownName && vars.get(&one.name).is_some() => {
                return Ok((vec![Pick::Var(one.name.clone())], format!("${}", one.name)));
            }
            (named, _) => named?,
        };
        let id = match named {
            Named::Packet(p) => RecipeOf::Packet(p),
            Named::Vis(v) => RecipeOf::Vis(v),
            named => RecipeOf::Object(any_id(named)),
        };
        let name = self.stmt_name(id).map_or_else(String::new, |(_, n)| n);
        Ok((vec![Pick::Object(id)], name))
    }

    // ---- what to draw ----

    /// What `r` draws, drawn. `again`: a timer's, which goes on while something
    /// it names is left.
    pub(super) fn plan_reroll(&self, r: &Reroll, vars: &Vars, again: bool) -> Res<Plan> {
        let es = &self.engine_state;
        let mut key = Vec::new();
        let mut objects = Vec::new();
        let mut first: Vec<String> = Vec::new();
        let nothing = |what: String| {
            LangErr::new(
                Code::WrongType,
                r.span,
                format!("{what} has nothing to reroll"),
            )
            .with_hint("reroll draws again what a roll(…) or pick(…) made")
        };
        let of_object = |top: RecipeOf| {
            es.recipes.iter().any(|(id, ..)| self.held_by(*id, top))
                || (es.rnds.values())
                    .any(|r| rnd_timed(r) && self.held_by(Self::rnd_target(r), top))
        };
        for name in &r.names {
            let (mut picks, text) = match self.picked(name, vars) {
                Ok(p) => p,
                Err(_) if again => continue,
                Err(e) => return Err(e.into()),
            };
            picks.retain(|pick| match pick {
                Pick::Var(v) => vars.recipe(v).is_some(),
                Pick::Object(id) => of_object(*id),
            });
            if picks.is_empty() && !again {
                return Err(nothing(format!("'{}'", text.trim_start_matches('$'))).into());
            }
            key.push(text);
            for pick in picks {
                match pick {
                    Pick::Var(v) => first.push(v),
                    Pick::Object(id) => objects.push(id),
                }
            }
        }
        key.sort();
        key.dedup();
        let all = r.names.is_empty();
        let is_picked = |id: RecipeOf| all || objects.iter().any(|top| self.held_by(id, *top));

        // the variables: those named or used by what is, with what they are
        // made from, and then all that is made from any of them
        if all {
            first.extend(vars.rolled().iter().map(|(n, _)| n.to_string()));
        }
        for (id, _, recipe) in es.recipes.iter() {
            if is_picked(*id) {
                first.extend(roll::vars_in(&recipe.text));
            }
        }
        let mut changed: Vec<String> = Vec::new();
        while let Some(name) = first.pop() {
            if let Some(recipe) = vars.recipe(&name)
                && !changed.contains(&name)
            {
                first.extend(roll::vars_in(recipe));
                changed.push(name);
            }
        }
        let rolled = vars.rolled();
        loop {
            let n = changed.len();
            for (name, recipe) in &rolled {
                let uses = roll::vars_in(recipe).iter().any(|v| changed.contains(v));
                if uses && !changed.iter().any(|c| c == name) {
                    changed.push(name.to_string());
                }
            }
            if changed.len() == n {
                break;
            }
        }
        // (in the order they were made, as far as they allow)
        let mut order = Vec::new();
        for (name, _) in &rolled {
            in_order(vars, name, &changed, &mut order);
        }

        let mut dice = Dice::new();
        let mut now = vars.clone();
        let mut drawn = Vec::new();
        let mut kept = Vec::new();
        for name in order {
            match draw_var(&now, &name, &mut dice) {
                Ok(value) => {
                    let by = now.recipe(&name).unwrap_or_default().to_string();
                    now.change(&name, &by, value.clone());
                    drawn.push((name, by, value));
                }
                Err(e) => kept.push(format!("${name} keeps its value: {}", e.message)),
            }
        }

        let mut fresh = Vec::new();
        let mut draws = Vec::new();
        let mut pipes: Vec<RecipeOf> = Vec::new();
        let mut twins = Vec::new();
        for (id, part, recipe) in es.recipes.iter() {
            let follows = (roll::vars_in(&recipe.text).iter()).any(|v| changed.contains(v));
            if !(follows || is_picked(*id)) {
                continue;
            }
            if let RecipePart::Notes(_) | RecipePart::Receiver(..) = part {
                if !pipes.contains(id) {
                    pipes.push(*id);
                }
                continue;
            }
            // `every` draws in its own time, from the ends it has
            if !follows
                && let RecipePart::Setting(_) = part
                && let Ok(v) = read_value_of(&recipe.text)
                && timed(&v).is_some()
            {
                continue;
            }
            match self.fresh(*id, *part, recipe, &now, &mut dice) {
                Ok(Some(f)) => fresh.push(self.as_its_twin(f, &mut twins)),
                Ok(None) => {}
                Err((name, e)) => kept.push(format!("{name} keeps its value: {}", e.message)),
            }
        }
        for id in pipes {
            let picked = is_picked(id);
            let of =
                |text: &str| picked || (roll::vars_in(text).iter()).any(|v| changed.contains(v));
            match self.fresh_pipe(id, &of, &now, &mut dice) {
                Ok(Some(f)) => fresh.push(self.as_its_twin(f, &mut twins)),
                Ok(None) => {}
                Err((name, e)) => kept.push(format!("{name} keeps its notes: {}", e.message)),
            }
        }
        for r in es.rnds.values().filter(|r| rnd_timed(r)) {
            let target = Self::rnd_target(r);
            let follows = (roll::vars_in(&self.rnd_recipe(r)).iter()).any(|v| changed.contains(v));
            if (follows || is_picked(target)) && (es.staging || !es.is_pending(AnyId::Proc(r.id))) {
                draws.push((target, r.id, r.owner));
            }
        }
        if drawn.is_empty() && fresh.is_empty() && draws.is_empty() && kept.is_empty() {
            if again {
                let text = "nothing it draws is left";
                return Err(LangErr::new(Code::WrongType, r.span, text).into());
            }
            let what = match key.as_slice() {
                [] => "the session".to_string(),
                names => format!("'{}'", names.join(" ")),
            };
            return Err(nothing(what).into());
        }
        Ok(Plan {
            vars: now,
            drawn,
            fresh,
            draws,
            kept,
            key,
        })
    }

    // One roll that set a voice or a group in several groups is drawn once for all
    // of them: `f` with the draw of the first (`seen`), if it has the same recipe
    // and the same value there.
    fn as_its_twin(&self, mut f: Fresh, seen: &mut Vec<Twin>) -> Fresh {
        let Some(name) = self.name_in_group(f.id) else {
            return f;
        };
        let was: Vec<_> = (f.recipes.iter())
            .map(|(part, new)| {
                let old = self.engine_state.recipes.get(f.id, *part);
                (*part, new.text.clone(), old.map(|r| r.value.clone()))
            })
            .collect();
        let twin = |t: &&Twin| t.name == name && t.was == was;
        let Some(t) = seen.iter().find(twin) else {
            seen.push(Twin {
                name,
                was,
                fresh: f.clone(),
            });
            return f;
        };
        f.recipes.clone_from(&t.fresh.recipes);
        f.stmt.items.clone_from(&t.fresh.stmt.items);
        let of = t.fresh.stmt.pipe.iter().flatten();
        for (r, t) in f.stmt.pipe.iter_mut().flatten().zip(of) {
            r.items.clone_from(&t.items);
        }
        f
    }

    // what `id` is called without the group that its voice, or its group, is in, if
    // it is in one (`drums.lo` of `verse.drums.lo`)
    fn name_in_group(&self, id: RecipeOf) -> Option<String> {
        let es = &self.engine_state;
        let owner = match id {
            RecipeOf::Packet(p) => es.packets.get(&p)?.owner,
            RecipeOf::Object(AnyId::Proc(p)) => es.procs.get(&p)?.owner,
            RecipeOf::Object(AnyId::Voice(v) | AnyId::Wave { voice: v, .. }) => ProcOwner::Voice(v),
            RecipeOf::Object(AnyId::Group(g)) => ProcOwner::Group(g),
            RecipeOf::Object(AnyId::Fx { owner, .. }) => match owner {
                FxOwner::Voice(v) => ProcOwner::Voice(v),
                FxOwner::Group(g) => ProcOwner::Group(g),
            },
            _ => return None,
        };
        let group = match owner {
            ProcOwner::Voice(v) => es.voices.get(&v)?.group?,
            ProcOwner::Group(g) => es.groups.get(&g)?.parent?,
            ProcOwner::Session => return None,
        };
        let (_, path) = self.stmt_name(id)?;
        let group = es.group_path(group)?;
        Some(path.strip_prefix(&format!("{group}."))?.to_string())
    }

    // how the ends of a random value were written, if from a rolled variable
    fn rnd_recipe(&self, r: &RndRepr) -> String {
        let param = r.param.rsplit('.').next().unwrap_or_default();
        let mut of = self.engine_state.recipes.of(Self::rnd_target(r));
        let found = of.find(|(p, _)| matches!(p, RecipePart::Setting(n) if *n == param));
        found.map_or_else(String::new, |(_, r)| r.text.clone())
    }

    // a value drawn again, by itself
    fn fresh(
        &self,
        id: RecipeOf,
        part: RecipePart,
        recipe: &Recipe,
        vars: &Vars,
        dice: &mut Dice,
    ) -> Result<Option<Fresh>, (String, LangErr)> {
        let Some((mut kind, path)) = self.stmt_name(id) else {
            return Ok(None);
        };
        if let RecipePart::Setting(name) = part
            && kind == Kind::Vis
            && super::super::state::is_morph(name)
        {
            kind = Kind::Morph;
        }
        let name = match part {
            RecipePart::Setting(n) => format!("{path}.{n}"),
            RecipePart::In => format!("{path}.in"),
            RecipePart::On => format!("{path}.on"),
            RecipePart::Steps => format!("the steps of {path}"),
            _ => path.clone(),
        };
        let mut drawn = || -> Result<Fresh, LangErr> {
            let items = item_text(part, &recipe.text);
            // (a voice or group is named without its kind)
            let word = match kind {
                Kind::Voice | Kind::Group => "",
                k => kind_word(k),
            };
            let mut stmt = read(&format!("{word} {path} {items}"))?;
            vars::substitute(vars, &mut stmt)?;
            roll::draw_all(&mut stmt, kind == Kind::Voice, dice)?;
            let Stmt::Object(stmt) = stmt else {
                return Err(LangErr::new(
                    Code::WrongType,
                    Span::default(),
                    "not a value",
                ));
            };
            let value = roll::items_text(&stmt.items);
            let glides = self.takes_over(id, kind, &stmt.items);
            let new = Recipe {
                value,
                text: recipe.text.clone(),
                again: true,
            };
            Ok(Fresh {
                id,
                name: name.clone(),
                recipes: vec![(part, new)],
                stmt,
                glides,
            })
        };
        drawn().map(Some).map_err(|e| (name.clone(), e))
    }

    // a pipe is stated whole: the values that `of` is false for as they are
    fn fresh_pipe(
        &self,
        id: RecipeOf,
        of: &dyn Fn(&str) -> bool,
        vars: &Vars,
        dice: &mut Dice,
    ) -> Result<Option<Fresh>, (String, LangErr)> {
        let es = &self.engine_state;
        let recv = match id {
            RecipeOf::Packet(p) => es.packets.get(&p).map(|p| &p.recv),
            RecipeOf::Object(AnyId::Proc(p)) => es.procs.get(&p).map(|r| &r.seq.recv),
            _ => None,
        };
        let (Some(recv), Some((kind, path))) = (recv, self.stmt_name(id)) else {
            return Ok(None);
        };
        let mut drawn = || -> Result<Option<Fresh>, LangErr> {
            let text = format!("{} {path}{}", kind_word(kind), es.pipe_text(recv, id));
            let mut stmt = read(&text)?;
            let Stmt::Object(o) = &mut stmt else {
                return Ok(None);
            };
            let is_fresh = |part: RecipePart| es.recipes.get(id, part).is_some_and(|r| of(&r.text));
            for (i, r) in o.pipe.iter_mut().flatten().enumerate() {
                r.items = receiver_items(std::mem::take(&mut r.items), is_fresh, i);
            }
            vars::substitute(vars, &mut stmt)?;
            roll::draw_all(&mut stmt, false, dice)?;
            let Stmt::Object(stmt) = stmt else {
                return Ok(None);
            };
            let mut recipes = Vec::new();
            for (part, old) in es.recipes.of(id) {
                let (i, setting) = match part {
                    RecipePart::Notes(i) => (i, None),
                    RecipePart::Receiver(i, n) => (i, Some(n)),
                    _ => continue,
                };
                let Some(r) = stmt.pipe.as_ref().and_then(|p| p.get(i)) else {
                    continue;
                };
                let own = r.items.iter().filter(|item| match (item, setting) {
                    (Item::Step(_), None) => true,
                    (Item::Setting(id, ..), Some(n)) => id.name == n,
                    _ => false,
                });
                let own: Vec<Item> = own.cloned().collect();
                let new = Recipe {
                    value: roll::items_text(&own),
                    text: old.text.clone(),
                    again: true,
                };
                recipes.push((part, new));
            }
            Ok(Some(Fresh {
                id,
                name: format!("the pipe of {path}"),
                recipes,
                stmt,
                glides: false,
            }))
        };
        drawn().map_err(|e| (path.clone(), e))
    }

    // whether `over` may follow what these items set
    fn takes_over(&self, id: RecipeOf, kind: Kind, items: &[Item]) -> bool {
        items.iter().all(|item| match item {
            Item::Setting(n, v, _) => {
                let list = matches!(v, Value::Random(r) if matches!(r.kind, RandomKind::Pick(_)));
                let spec = schema(kind).settings.iter().find(|s| s.name == n.name);
                !list && spec.is_some_and(|s| s.glides)
            }
            // (one that stands still changes at once)
            Item::Clock(_) => !self.stands_still(id),
            _ => false,
        })
    }

    // a stopped clock, which has nothing to glide on
    fn stands_still(&self, id: RecipeOf) -> bool {
        matches!(id, RecipeOf::Object(AnyId::Tempo(t)) if self.clock_is_stopped(t))
    }

    // ---- putting it ----

    /// `reroll …`, now or in a line that waits.
    pub(super) fn lower_reroll(&mut self, r: &Reroll, out: &mut Out) -> Res<()> {
        if r.stop {
            return self.lower_reroll_stop(r, out);
        }
        // before anything is drawn
        self.with_plans_if_staging(|me, vars| {
            let due = me.reroll_due(r, vars, false)?;
            me.clock_runs(due, r.span)
        })?;
        let (plan, due) = self.reroll_once(r, out)?;
        if let Some(due) = due {
            self.start_timer(r, plan.key, due, None, out)?;
        }
        Ok(())
    }

    /// Runs `f` on the mirror and the variables as a line sees them: one that
    /// waits, as the lines before it will leave them.
    pub(super) fn with_plans_if_staging<R>(&mut self, f: impl FnOnce(&mut Self, &Vars) -> R) -> R {
        if !self.engine_state.staging {
            let vars = self.vars.clone();
            return f(self, &vars);
        }
        let vars = self.planned_vars();
        self.with_plans(|me| f(me, &vars))
    }

    /// The variables as the line being lowered finds them.
    pub(super) fn vars_there(&self) -> Vars {
        match self.engine_state.staging {
            true => self.planned_vars(),
            false => self.vars.clone(),
        }
    }

    /// The variables once the lines that wait have run.
    pub(super) fn planned_vars(&self) -> Vars {
        self.planned_vars_of(&self.engine_state)
    }

    pub(super) fn planned_vars_of(&self, es: &EngineState) -> Vars {
        let mut vars = self.vars.clone();
        for side in es.planned_sides() {
            match side {
                Side::Var(name, by, value) => vars.change(name, by, value.clone()),
                Side::Let(name, value, recipe) => vars.set(name, value.clone(), recipe.clone()),
                Side::TimerStart(_) | Side::TimerStop(_) | Side::State(..) => {}
            }
        }
        vars
    }

    /// Draws what `r` names again. Answers what it drew and, with `every`, the
    /// clock and the beats until the next time.
    fn reroll_once(&mut self, r: &Reroll, out: &mut Out) -> Res<(Plan, Option<(TempoId, f64)>)> {
        let (plan, due, over, clock) =
            self.with_plans_if_staging(|me, vars| me.find(r, vars, false))?;
        self.put(&plan, over, clock, r.span, out)?;
        Ok((plan, due))
    }

    // what to draw, when the next time is, and the glide with its clock
    fn find(&mut self, r: &Reroll, vars: &Vars, again: bool) -> Res<Found> {
        let plan = self.plan_reroll(r, vars, again)?;
        let due = self.reroll_due(r, &plan.vars, true)?;
        let clock = self.reroll_clock(r)?;
        let over = match &r.over {
            Some(o) => {
                let secs = self.reroll_secs(&o.value, &plan.vars, clock, o.span)?;
                Some(Slide {
                    secs,
                    curve: o.curve,
                })
            }
            None => None,
        };
        Ok((plan, due, over, clock))
    }

    /// The next round of a timer, for an entry of its own: drawn from what is
    /// there now. What other lines will do comes after it, or it is drawn again.
    pub(super) fn reroll_round(
        &mut self,
        r: &Reroll,
        out: &mut Out,
    ) -> Res<Option<(TempoId, f64)>> {
        let vars = self.vars.clone();
        let (plan, due, over, clock) = self.find(r, &vars, true)?;
        let (waiting, limbo, hidden) = self.engine_state.hide_plans();
        self.engine_state.staging = true;
        let done = self.put(&plan, over, clock, r.span, out);
        self.engine_state.staging = false;
        self.engine_state.show_plans(waiting, limbo, hidden);
        done.map(|()| due)
    }

    // Sets what was drawn.
    fn put(
        &mut self,
        plan: &Plan,
        over: Option<Slide>,
        clock: Option<TempoId>,
        at_span: Span,
        out: &mut Out,
    ) -> Res<()> {
        for why in &plan.kept {
            out.warns
                .push(LangErr::new(Code::RerollSkipped, at_span, why.clone()));
        }
        if !plan.drawn.is_empty() {
            let drawn = plan.drawn.clone();
            self.as_statement(out, |me, _| {
                for (name, by, value) in drawn {
                    me.engine_state.side_do(Side::Var(name, by, value));
                }
                Ok(())
            })?;
        }

        // those that glide, or have nothing to wait for, and the rest
        let over = over.filter(|o| o.secs > 0.0);
        let clock = clock.filter(|t| over.is_some() && !self.clock_is_stopped(*t));
        let (now, late): (Vec<Fresh>, Vec<Fresh>) = plan
            .fresh
            .iter()
            .cloned()
            .partition(|f| f.glides || clock.is_none() || self.stands_still(f.id));
        type Entry = (RecipeOf, Vec<Fresh>, Vec<(ProcId, ProcOwner)>);
        let mut entries: Vec<Entry> = Vec::new();
        let mut at = |id: RecipeOf| {
            entries.iter().position(|e| e.0 == id).unwrap_or_else(|| {
                entries.push((id, Vec::new(), Vec::new()));
                entries.len() - 1
            })
        };
        let places: Vec<usize> = now.iter().map(|f| at(self.entry_of(f.id))).collect();
        let draws: Vec<usize> = (plan.draws.iter())
            .map(|d| at(self.entry_of(d.0)))
            .collect();
        for (f, i) in now.into_iter().zip(places) {
            entries[i].1.push(f);
        }
        for ((_, id, owner), i) in plan.draws.iter().zip(draws) {
            entries[i].2.push((*id, *owner));
        }
        let most = match self.engine_state.staging {
            true => entries.len().div_ceil(ENTRIES),
            // at once: they need no entries
            false => entries.len(),
        };
        let frames = over.map_or(0, |o| (o.secs * frame_rate()).round() as u32);
        for some in entries.chunks(most.max(1)) {
            let fresh: Vec<Fresh> = some.iter().flat_map(|e| e.1.iter().cloned()).collect();
            self.put_fresh(&fresh, over, at_span, out)?;
            let draws: Vec<_> = some.iter().flat_map(|e| e.2.iter().copied()).collect();
            if draws.is_empty() {
                continue;
            }
            self.as_statement(out, |_, out| {
                for (id, owner) in draws {
                    out.push(Command::RndDraw(RndDrawArgs {
                        id,
                        owner,
                        glide: frames,
                    }));
                }
                Ok(())
            })?;
        }
        if let (Some(tempo), Some(over)) = (clock, over)
            && !late.is_empty()
        {
            self.put_late(late, tempo, over, at_span, out)?;
        }
        Ok(())
    }

    // Each value by itself, so that a plain set typed during the glide takes the
    // place of just that one (`late_entry`).
    fn put_late(
        &mut self,
        late: Vec<Fresh>,
        tempo: TempoId,
        over: Slide,
        at: Span,
        out: &mut Out,
    ) -> Res<()> {
        let Some(tick) = self.tick_of(tempo) else {
            return Ok(());
        };
        let was = std::mem::replace(&mut self.engine_state.staging, true);
        // (a cycle and its steps can need each other)
        let whole = |f: &Fresh| !matches!(f.recipes.as_slice(), [(RecipePart::Setting(_), _)]);
        let mut parts: Vec<Vec<Fresh>> = Vec::new();
        for f in late {
            let same = |p: &&mut Vec<Fresh>| p[0].id == f.id && whole(&p[0]) && whole(&f);
            match parts.iter_mut().find(same) {
                Some(p) => p.push(f),
                None => parts.push(vec![f]),
            }
        }
        let some = parts.len().div_ceil(ENTRIES * 2).max(1);
        let mut done = Ok(());
        for fresh in parts.chunks(some) {
            let fresh = &fresh.concat();
            let mark = self.engine_state.stage_log.len();
            let mut inner = Out::default();
            done = self.put_fresh(fresh, None, at, &mut inner);
            out.warns.append(&mut inner.warns);
            let mut recs = self.engine_state.stage_log.split_off(mark);
            if done.is_err() {
                break;
            }
            if inner.cmds.is_empty() {
                continue;
            }
            recs.iter_mut().for_each(|r| r.late = true);
            let when = WhenSpec::After {
                tempo,
                ticks: over.secs / tick,
            };
            let entry = Chain::schedule(when, inner.cmds, recs.len() as u64);
            out.late.push((entry, recs));
        }
        self.engine_state.staging = was;
        done
    }

    // Sets the values of `fresh`, all at once if that works. What can't be set
    // keeps its value (W114) and doesn't hold up the others.
    fn put_fresh(
        &mut self,
        fresh: &[Fresh],
        over: Option<Slide>,
        at: Span,
        out: &mut Out,
    ) -> Res<()> {
        if fresh.is_empty() {
            return Ok(());
        }
        let n = out.cmds.len();
        let warned = out.warns.len();
        let before = (!self.engine_state.staging).then(|| self.engine_state.clone());
        self.rerolling = true;
        let done = self.as_statement(out, |me, out| {
            let n = out.cmds.len();
            for f in together(fresh) {
                me.put_one(&f, over, out)?;
            }
            let no_wait = me.engine_state.staging && out.cmds[n..].iter().any(cannot_stage);
            match no_wait {
                true => Err(LangErr::new(Code::CannotWait, at, "it can't change later").into()),
                false => Ok(()),
            }
        });
        self.rerolling = false;
        let Err(e) = done else {
            return Ok(());
        };
        out.cmds.truncate(n);
        out.warns.truncate(warned);
        if let Some(before) = before {
            self.engine_state = before;
        }
        match fresh {
            // (a glide it can't make: at once)
            [_] if over.is_some() => self.put_fresh(fresh, None, at, out),
            [f] => {
                let why = plain::<()>(Err(e))
                    .err()
                    .map_or_else(String::new, |e| e.message);
                let text = format!("{} keeps its value: {why}", f.name);
                out.warns.push(LangErr::new(Code::RerollSkipped, at, text));
                Ok(())
            }
            _ => {
                let (a, b) = fresh.split_at(fresh.len() / 2);
                self.put_fresh(a, over, at, out)?;
                self.put_fresh(b, over, at, out)
            }
        }
    }

    fn put_one(&mut self, f: &Fresh, over: Option<Slide>, out: &mut Out) -> Res<()> {
        let mut stmt = f.stmt.clone();
        if let Some(o) = over.filter(|_| f.glides) {
            for item in &mut stmt.items {
                let over = Over {
                    value: Value::Duration(Num::Lit(o.secs, Span::default()), DurUnit::S),
                    span: Span::default(),
                    curve: o.curve,
                };
                match item {
                    Item::Setting(_, _, o) => *o = Some(over),
                    Item::Clock(c) => c.over = Some(over),
                    _ => {}
                }
            }
        }
        // a value set now is not the one a glide before it would end with
        for (part, _) in &f.recipes {
            self.drop_late(f.id, *part, out);
        }
        let warned = out.warns.len();
        self.lower_object(&stmt, out)?;
        // another draw of the same value isn't news
        let mut i = 0;
        out.warns.retain(|w| {
            i += 1;
            i <= warned || w.code != Code::ChangesNothing
        });
        for (part, recipe) in &f.recipes {
            self.engine_state
                .recipes
                .set(f.id, *part, Some(recipe.clone()));
        }
        Ok(())
    }

    /// What a `reroll` would still change at the end of its glide was set.
    pub(super) fn drop_late(&mut self, id: RecipeOf, part: RecipePart, out: &mut Out) {
        for seq_no in self.engine_state.late_entries(id, part) {
            out.push(Command::Unschedule(UnscheduleArgs { seq_no }));
        }
    }

    // ---- time ----

    /// The seconds of a beat of a clock.
    pub(super) fn tick_of(&self, tempo: TempoId) -> Option<f64> {
        let r = self.engine_state.tempos.get(&tempo)?;
        Some(tick_secs(r.unit, r.interval))
    }

    // the clock a `reroll` counts on, if there is one
    fn reroll_clock(&self, r: &Reroll) -> Res<Option<TempoId>> {
        match &r.by {
            Some(by) => self.by_clock(by).map(Some),
            None => Ok(self.main_clock()),
        }
    }

    fn reroll_secs(&self, v: &Value, vars: &Vars, clock: Option<TempoId>, at: Span) -> Res<f64> {
        let mut l = Stmt::Let(Let {
            name: Ident {
                name: String::new(),
                span: at,
            },
            value: v.clone(),
            made: None,
            span: at,
        });
        vars::substitute(vars, &mut l)?;
        let Stmt::Let(Let { value, .. }) = &l else {
            return Ok(0.0);
        };
        let beats = |n: f64| -> Res<f64> {
            let tick = clock.and_then(|t| self.tick_of(t));
            Ok(n * tick.ok_or_else(|| wrong_type(at, "there is no clock to count on"))?)
        };
        let secs = match value {
            Value::Num(n) => beats(eval_num(n)?)?,
            Value::Duration(n, unit) => {
                let n = eval_num(n)?;
                match unit {
                    DurUnit::Ticks => beats(n)?,
                    DurUnit::S => n,
                    DurUnit::Ms => n / 1e3,
                    DurUnit::Us => n / 1e6,
                    DurUnit::Ns => n / 1e9,
                    DurUnit::Frames => n / frame_rate(),
                    DurUnit::Hz => return Err(hz_is_a_rate(at).into()),
                }
            }
            _ => return Err(wrong_type(at, "a duration is needed here").into()),
        };
        if !(secs.is_finite() && secs >= 0.0) {
            return Err(LangErr::new(Code::OutOfRange, at, "the time must be above 0").into());
        }
        Ok(secs)
    }

    // nothing would come of a `reroll` that is typed with its clock off
    fn clock_runs(&self, due: Option<(TempoId, f64)>, at: Span) -> Res<()> {
        let Some((tempo, _)) = due.filter(|d| self.clock_is_stopped(d.0)) else {
            return Ok(());
        };
        let name = self.engine_state.name_of(AnyId::Tempo(tempo));
        let text = format!("clock '{name}' is off, so it can't count");
        Err(LangErr::new(Code::ClockOff, at, text).into())
    }

    /// The clock `every` counts on and how many of its beats it is; at least a
    /// second. `drawn`: a variable made it, so a shorter one is lengthened.
    pub(super) fn reroll_due(
        &self,
        r: &Reroll,
        vars: &Vars,
        drawn: bool,
    ) -> Res<Option<(TempoId, f64)>> {
        let Some(every) = &r.every else {
            return Ok(None);
        };
        let at = match every {
            Value::Num(n) | Value::Duration(n, _) => n.span(),
            _ => r.span,
        };
        let tempo = self
            .reroll_clock(r)?
            .ok_or_else(|| wrong_type(at, "there is no clock 'main' to count on"))?;
        let secs = self.reroll_secs(every, vars, Some(tempo), at)?;
        if !drawn && secs < SHORTEST {
            return Err(LangErr::new(
                Code::OutOfRange,
                at,
                "a reroll repeats every second at most",
            )
            .into());
        }
        let tick = self.tick_of(tempo).unwrap_or(1.0);
        Ok(Some((tempo, secs.max(SHORTEST) / tick)))
    }

    // ---- statements ----

    // the names of a `reroll stop`, as a timer keeps them
    pub(super) fn reroll_key(&self, r: &Reroll, vars: &Vars) -> Res<Vec<String>> {
        let mut key = Vec::new();
        for name in &r.names {
            key.push(self.picked(name, vars)?.1);
        }
        key.sort();
        key.dedup();
        Ok(key)
    }

    /// `let`: a value, or one that a roll makes, which a timer can repeat.
    pub(super) fn lower_let(&mut self, l: &Let, out: &mut Out) -> Res<()> {
        let vars = self.vars_there();
        let name = &l.name.name;
        let made = l.made.as_ref().unwrap_or(&l.value);
        let recipe = (l.made.is_some() || timed(made).is_some() || roll::value_rolls(&vars, made))
            .then(|| roll::value_text(made))
            // made from itself: there is no doing it again
            .filter(|text| !vars.made_from(text, name));
        let timing = match made {
            Value::Random(r) if !r.once => r.timing.clone(),
            _ => None,
        };
        if timing.is_some() && recipe.is_none() {
            let text = format!("'{name}' can't roll itself from its own value");
            return Err(wrong_type(l.span, text).into());
        }
        let mut stmt = Stmt::Let(Let {
            value: drawn_once(l.value.clone()),
            ..l.clone()
        });
        vars::substitute(&vars, &mut stmt)?;
        roll::draw_all(&mut stmt, false, &mut Dice::new())?;
        let Stmt::Let(done) = &stmt else {
            return Ok(());
        };
        let value = vars::let_value(&vars, done)?;
        let old = self.own_timers(name);
        if !old.is_empty() {
            self.stop_timers(&old, out)?;
        }
        // of a rolled variable it happens when the line runs, like a `reroll`
        if self.engine_state.staging && (recipe.is_some() || vars.recipe(name).is_some()) {
            let side = Side::Let(name.clone(), value, recipe);
            self.as_statement(out, |me, _| {
                me.engine_state.side_do(side);
                Ok(())
            })?;
        } else {
            self.vars.set(name, value, recipe);
        }
        let Some(t) = timing else {
            return Ok(());
        };
        let r = Reroll {
            names: vec![RerollName::Var(l.name.clone())],
            every: t.every,
            by: t.by,
            over: t.over.map(|value| Over {
                value,
                span: l.span,
                curve: t.over_curve,
            }),
            stop: false,
            span: l.span,
        };
        let due = self.with_plans_if_staging(|me, vars| {
            if let Some(o) = &r.over {
                let clock = me.reroll_clock(&r)?;
                me.reroll_secs(&o.value, vars, clock, o.span)?;
            }
            let due = me.reroll_due(&r, vars, false)?;
            // (one that is read back waits for its clock to start)
            if l.made.is_none() {
                me.clock_runs(due, l.span)?;
            }
            Ok::<_, Errs>(due)
        })?;
        if let Some(due) = due {
            self.start_timer(&r, vec![format!("${name}")], due, Some(name.clone()), out)?;
        }
        Ok(())
    }

    /// Files what `f` does as a statement if the line waits (`lower_stmt`), and
    /// marks its end: it goes in an entry of its own.
    pub(super) fn as_statement(
        &mut self,
        out: &mut Out,
        f: impl FnOnce(&mut Self, &mut Out) -> Res<()>,
    ) -> Res<()> {
        if !self.engine_state.staging {
            f(self, out)?;
            self.settle_sides();
            return Ok(());
        }
        self.filed(out, f)?;
        out.cuts.push((out.cmds.len(), out.filed));
        Ok(())
    }
}

/// The shortest `every` of a timer, in seconds.
const SHORTEST: f64 = 1.0;

fn rnd_timed(r: &RndRepr) -> bool {
    !r.text.contains(" every note")
}

// a setting's recipe, which may be `every note` (a variable's can't)
fn read_value_of(recipe: &str) -> Result<Value, LangErr> {
    let Stmt::Object(o) = read(&format!("v gain={recipe}"))? else {
        return Ok(Value::Str(String::new()));
    };
    Ok(match o.items.into_iter().next() {
        Some(Item::Setting(_, v, _)) => v,
        _ => Value::Str(String::new()),
    })
}

fn draw_var(vars: &Vars, name: &str, dice: &mut Dice) -> Result<VarValue, LangErr> {
    let at = Span::default();
    let recipe = read_value(vars.recipe(name).unwrap_or_default())?;
    let mut stmt = Stmt::Let(Let {
        name: Ident {
            name: name.to_string(),
            span: at,
        },
        value: drawn_once(recipe),
        made: None,
        span: at,
    });
    vars::substitute(vars, &mut stmt)?;
    roll::draw_all(&mut stmt, false, dice)?;
    match &stmt {
        Stmt::Let(l) => vars::let_value(vars, l),
        _ => Err(LangErr::new(Code::WrongType, at, "not a value")),
    }
}

// the values of an object in one statement: a new cycle and new steps can need
// each other
fn together(fresh: &[Fresh]) -> Vec<Fresh> {
    let mut out: Vec<Fresh> = Vec::new();
    for f in fresh {
        let same = |o: &&mut Fresh| {
            o.id == f.id
                && o.stmt.kind.map(|k| k.0) == f.stmt.kind.map(|k| k.0)
                && o.glides == f.glides
        };
        match out.iter_mut().find(same) {
            Some(o) => {
                o.stmt.items.extend(f.stmt.items.iter().cloned());
                o.stmt.pipe = o.stmt.pipe.take().or_else(|| f.stmt.pipe.clone());
                o.recipes.extend(f.recipes.iter().cloned());
            }
            None => out.push(f.clone()),
        }
    }
    out
}
