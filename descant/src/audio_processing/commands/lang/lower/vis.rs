//! `vis` statements, `images from`, `audio from` (VIS).

use super::*;
use crate::audio_processing::commands::vis::{
    Images, MorphEdit, MorphSet, VisAct, VisId, VisMode, VisOp, VisSet, VisSource, user_dir,
};
use descant_vis::show::{Dur, Timing};

/// The act of a vis that a word means; `None` for words it has none for.
pub(super) fn vis_act(word: ActionWord) -> Option<VisAct> {
    Some(match word {
        ActionWord::Start => VisAct::Start,
        // (`cut` arrives as `stop`)
        ActionWord::Stop | ActionWord::Cut => VisAct::Stop,
        ActionWord::Pause => VisAct::Pause,
        ActionWord::Resume => VisAct::Resume,
        _ => return None,
    })
}

fn no_folder(span: Span, why: String) -> LangErr {
    LangErr::new(Code::ImportFailed, span, why)
}

fn unreadable(span: Span, dir: &std::path::Path, e: &std::io::Error) -> LangErr {
    no_folder(span, format!("could not read '{}': {e}", dir.display()))
}

impl CmdProcessor {
    /// What the images folder holds now.
    pub(in crate::audio_processing::commands) fn images(
        &self,
        span: Span,
    ) -> Result<Images, LangErr> {
        let Some(dir) = self.engine_state.images_dir() else {
            return Err(no_folder(span, "there is no images folder yet".to_string())
                .with_hint("images from \"FOLDER\", or start dsc with --images FOLDER"));
        };
        Images::scan(dir).map_err(|e| unreadable(span, dir, &e))
    }

    fn vis_source(&self, name: &str, span: Span) -> Res<VisSource> {
        let images = self.images(span)?;
        if let Some(found) = images.find(name) {
            return Ok(found);
        }
        let e = LangErr::new(
            Code::UnknownName,
            span,
            format!("no image or collection \"{name}\" in the images folder"),
        );
        // a folder of collections isn't one itself
        let inside: Vec<&str> = (images.sets.keys())
            .filter(|n| n.strip_prefix(name).is_some_and(|r| r.starts_with('/')))
            .map(String::as_str)
            .collect();
        Err(match inside.is_empty() {
            true => e.with_suggestion(name, images.names()),
            false => e.with_hint(format!("there is \"{}\"", inside.join("\", \""))),
        }
        .into())
    }

    // the named clock a vis goes on
    fn vis_clock(&self, on: Option<&ClockRef>, at: Span) -> Res<(TempoId, String)> {
        let id = match self.resolve_on(on, at)? {
            (TempoChoice::Shared(t), TempoLink::Parent | TempoLink::Context) => t,
            _ => {
                let span = on.map_or(at, clock_ref_span);
                return Err(wrong_type(span, "a vis goes on a clock with a name")
                    .with_hint("clock c 93b, then vis … on c")
                    .into());
            }
        };
        Ok((id, self.engine_state.name_of(AnyId::Tempo(id))))
    }

    /// `vis NAME from "X" …`, or `NAME …` for one there is. True if it
    /// changed anything.
    pub(super) fn lower_vis(
        &mut self,
        o: &Object,
        name: &Ident,
        checked: &Checked,
        existing: Option<VisId>,
        out: &mut Out,
    ) -> Res<bool> {
        if o.block.is_some() {
            return Err(wrong_type(o.span, "a vis takes no block").into());
        }
        if let Some(id) = checked.from_name {
            return Err(
                wrong_type(id.span, "a vis is made from an image or a collection")
                    .with_hint(format!("write it in quotes: from \"{}\"", id.name))
                    .into(),
            );
        }
        let mut set = VisSet::default();
        if let Some((from, span)) = checked.from {
            set.source = Some(self.vis_source(from, span)?);
        }
        if checked.on.is_some() || existing.is_none() {
            set.clock = Some(self.vis_clock(checked.on, o.span)?);
        }
        set.period = checked.period.map(|p| p.0);
        for s in &checked.settings {
            match (s.spec.name, s.value) {
                ("mode", Value::Word(w)) => {
                    set.mode = Some(match w.name.as_str() {
                        "ascii" => VisMode::Ascii,
                        _ => VisMode::Half,
                    });
                }
                ("color", Value::Word(w)) => set.color = Some(w.name == "yes"),
                _ => {}
            }
        }
        let es = &mut self.engine_state;
        let Some(id) = existing else {
            let id = es.next_vis();
            es.vis_do(VisOp::Make(id, name.name.clone(), set));
            if std::mem::take(&mut es.vis.undrawn) {
                out.warns.push(LangErr::new(
                    Code::NotDrawn,
                    o.span,
                    "visuals are only drawn in the terminal",
                ));
            }
            return Ok(true);
        };
        let Some(now) = es.vis_by_id(id) else {
            return Ok(false);
        };
        if let Some(s) = &set.source
            && !s.many
            && now.morph.is_some()
        {
            let at = checked.from.map_or(o.span, |f| f.1);
            return Err(wrong_type(
                at,
                format!("\"{}\" is one image, and {} has a morph", s.name, name.name),
            )
            .with_hint(format!("remove {}.morph first", name.name))
            .into());
        }
        let same = set
            .source
            .as_ref()
            .is_none_or(|s| s.name == now.source && s.dir == now.dir && s.files == now.files)
            && set.clock.as_ref().is_none_or(|c| c.0 == now.tempo)
            && set.period.is_none_or(|p| p == now.period)
            && set.mode.is_none_or(|m| m == now.mode)
            && set.color.is_none_or(|c| c == now.color);
        if same {
            return Ok(false);
        }
        es.vis_do(VisOp::Set(id, set));
        Ok(true)
    }

    /// `morph NAME [settings]`. True if it changed anything.
    pub(super) fn lower_morph(&mut self, o: &Object, out: &mut Out) -> Res<bool> {
        let path = match &o.target {
            Target::Path(path) => path,
            Target::Track(_, span) => {
                return Err(wrong_type(*span, "morph takes the name of a vis").into());
            }
        };
        let at = path
            .first()
            .zip(path.last())
            .map_or(o.span, |(a, b)| a.span.to(b.span));
        let id = match lookup(&self.engine_state, path)? {
            Named::Vis(id) => id,
            other => {
                let what = format!("morph takes a vis, not {}", article(other.kind()));
                return Err(wrong_type(at, what).into());
            }
        };
        if o.block.is_some() || o.pipe.is_some() {
            return Err(wrong_type(o.span, "morph takes no block and no pipe").into());
        }
        let checked = check_items(schema(Kind::Morph), "morph", &o.items, false, o.span)?;
        let mut set = MorphSet::default();
        let mut over_at = o.span;
        for s in &checked.settings {
            let share = || match s.value {
                Value::Num(n) => eval_num(n).map(|v| Some(v as f32)),
                _ => Ok(None),
            };
            match (s.spec.name, s.value) {
                ("every", v) => set.every = Some(morph_length("every", v, s.span)?.0),
                ("over", v) => {
                    let (over, at) = morph_length("over", v, s.span)?;
                    set.over = Some(over);
                    over_at = at;
                }
                ("preset", Value::Word(w)) => set.preset = descant_vis::preset::find(&w.name).ok(),
                ("curve", Value::Word(w)) => set.curve = w.name.parse().ok(),
                ("pattern", Value::Word(w)) => set.pattern = w.name.parse().ok(),
                ("scatter", _) => set.scatter = share()?,
                ("stutter", _) => set.stutter = share()?,
                ("glitch", _) => set.glitch = share()?,
                ("scramble", _) => set.scramble = share()?,
                _ => {}
            }
        }
        let Some(now) = self.engine_state.vis_by_id(id) else {
            return Ok(false);
        };
        let name = &now.name;
        if !now.many {
            return Err(wrong_type(
                at,
                format!("{name} is one image, there is nothing to morph into"),
            )
            .with_hint("a folder in the images folder is a collection: vis sky from \"space\"")
            .into());
        }
        if let Some(over) = set.over {
            let period = f64::from(now.period);
            let every = (set.every)
                .or(now.morph.map(|m| m.every))
                .unwrap_or(Timing::default().every);
            if over.beats(period) > every.beats(period) {
                return Err(LangErr::new(
                    Code::OutOfRange,
                    over_at,
                    format!("over={over} is longer than every={every}"),
                )
                .with_hint("a change has to be done when the next one begins")
                .into());
            }
        }
        if now.morph == Some(set.on(now.morph, now.period)) {
            out.warn_unchanged(o.span, &format!("the morph of '{name}'"));
            return Ok(false);
        }
        self.engine_state.vis_do(VisOp::Set(
            id,
            VisSet {
                morph: Some(MorphEdit::Set(set)),
                ..VisSet::default()
            },
        ));
        Ok(true)
    }

    /// `remove sky.morph`.
    pub(super) fn remove_morph(&mut self, id: VisId, path: &[Ident]) -> Res<()> {
        let has = (self.engine_state.vis_by_id(id)).is_some_and(|v| v.morph.is_some());
        if !has && let [vis, morph] = path {
            return Err(LangErr::new(
                Code::UnknownName,
                vis.span.to(morph.span),
                format!("'{}' has no morph", vis.name),
            )
            .into());
        }
        self.engine_state.vis_do(VisOp::Set(
            id,
            VisSet {
                morph: Some(MorphEdit::Remove),
                ..VisSet::default()
            },
        ));
        Ok(())
    }

    /// `images`, `images from "DIR"`, `audio from "DIR"`.
    pub(super) fn lower_folder(&mut self, f: &FolderStmt, out: &mut Out) -> Res<()> {
        let Some((written, span)) = &f.from else {
            let images = self.images(f.span)?;
            warn_hidden(&images, f.span, out);
            out.texts.push(images_text(&images));
            return Ok(());
        };
        let word = if f.audio { "audio" } else { "images" };
        if self.engine_state.staging {
            return Err(LangErr::new(
                Code::CannotWait,
                f.span,
                format!("'{word} from' can't wait: it reads a folder"),
            )
            .with_hint("do it before the wait, or at the prompt")
            .into());
        }
        let dir = user_dir(written, std::env::var_os("HOME"))
            .map_err(|e| no_folder(*span, format!("could not read '{written}': {e}")))?;
        if f.audio {
            std::fs::read_dir(&dir).map_err(|e| unreadable(*span, &dir, &e))?;
            self.engine_state.name_audio_dir(&dir);
            return self.import_new(word, f.span, out);
        }
        let images = Images::scan(&dir).map_err(|e| unreadable(*span, &dir, &e))?;
        warn_hidden(&images, f.span, out);
        out.texts.push(format!("images: {}", images.count()));
        self.engine_state.images_dir = Some(dir);
        Ok(())
    }
}

// what `every=` or `over=` says, and where
fn morph_length(word: &str, value: &Value, at: Span) -> Res<(Dur, Span)> {
    let (n, d): (&Num, fn(f64) -> Dur) = match value {
        Value::Num(n) => (n, Dur::Periods),
        Value::Duration(n, DurUnit::Ticks) => (n, Dur::Beats),
        _ => {
            let what = format!("{word} takes beats (2b) or periods (1)");
            return Err(wrong_type(at, what).into());
        }
    };
    let v = eval_num(n)?;
    let every = word == "every";
    if !v.is_finite() || v < 0.0 || (every && v == 0.0) {
        let least = if every { "above 0" } else { "0 or more" };
        return Err(LangErr::new(
            Code::OutOfRange,
            n.span(),
            format!("{word} must be {least}"),
        )
        .into());
    }
    Ok((d(v), n.span()))
}

fn warn_hidden(images: &Images, span: Span, out: &mut Out) {
    let hidden = images.hidden();
    if !hidden.is_empty() {
        out.warns.push(LangErr::new(
            Code::ImageHidden,
            span,
            format!(
                "an image and a collection have the same name, the collection is used: {}",
                hidden.join(", ")
            ),
        ));
    }
}

fn images_text(images: &Images) -> String {
    let mut lines = vec![format!("images: {}", images.count())];
    for name in images.names() {
        lines.push(match images.sets.get(name) {
            Some(files) => format!("  {name} ({})", files.len()),
            None => format!("  {name}"),
        });
    }
    lines.join("\n")
}
