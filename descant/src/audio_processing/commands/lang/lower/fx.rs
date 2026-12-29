//! Effect statements (FXa): `filter|drive|crush NAME …` in a voice's block or
//! as `voice.NAME …`, a restated `voice.NAME setting=…`, and the
//! start/stop/pause/resume of one. `remove` is in `remove_target`.

use super::*;
use crate::audio_processing::commands::fx::recorded_defaults;
use crate::audio_processing::commands::space::{Sound, SpaceErr, SpaceRepr, packaged_names};
use std::sync::Arc;

use crate::audio_processing::commands::{Bypass, FxOp, FxOwner, FxRepr, KeyTarget, TrackId};
use crate::audio_processing::engine::buffer::human_bytes;
use crate::audio_processing::engine::fx::kinds::FxMemory;
use crate::audio_processing::engine::fx::space::{Convolver, Kernel};
use crate::audio_processing::engine::fx::{
    FxFlag, FxType, alloc_line, defaults, param_of, ref_settings, spec,
};
use crate::audio_processing::engine::{FxKind, MAX_VOICE_CHANNELS};

/// One setting of an effect statement, ready for the engine.
struct Given {
    param: usize,
    value: f32,
    glide: Glide,
    // for a setting that may be in beats, whether this value is
    beats: Option<bool>,
}

/// What nothing moves in a reverb made from a recording.
pub(super) const FIXED: [&str; 3] = ["size", "wobble", "decay"];

/// Why it can't be set or moved.
pub(super) fn fixed_text(setting: &str) -> String {
    match setting {
        "decay" => "the decay of a recording doesn't move: decay takes one time".to_string(),
        _ => format!("a recording has a fixed size: no {setting} with from"),
    }
}

// whether a time was written in beats (a random one draws in one unit)
fn in_beats(v: &Value) -> bool {
    match v {
        Value::Duration(_, unit) => *unit == DurUnit::Ticks,
        Value::Random(r) => match &r.kind {
            RandomKind::Roll { lo, .. } => in_beats(lo),
            RandomKind::Pick(values) => values.first().is_some_and(in_beats),
        },
        _ => false,
    }
}

// `drums.kick`, one word, as a path
pub(super) fn word_path(w: &Ident) -> Vec<Ident> {
    let part = |part: &str| Ident {
        name: part.to_string(),
        span: w.span,
    };
    w.name.split('.').map(part).collect()
}

// the longest time a time setting's value can ask for
fn longest_time(v: &Value) -> Res<f64> {
    Ok(match v {
        Value::Num(n) | Value::Typed(n, _) => eval_num(n)?,
        Value::Duration(n, DurUnit::S) => eval_num(n)? * 1000.0,
        Value::Duration(n, _) => eval_num(n)?,
        Value::Random(r) => match &r.kind {
            RandomKind::Roll { lo, hi, .. } => longest_time(lo)?.max(longest_time(hi)?),
            RandomKind::Pick(values) => {
                let mut most = 0.0f64;
                for v in values {
                    most = most.max(longest_time(v)?);
                }
                most
            }
        },
        _ => 0.0,
    })
}

// whether a setting carries a glide, its own or a random value's
fn glides_there(value: &Value, over: Option<&Over>) -> bool {
    over.is_some()
        || matches!(value, Value::Random(r) if r.timing.as_ref().is_some_and(|t| t.over.is_some()))
}

fn proc_owner_of(owner: FxOwner) -> ProcOwner {
    match owner {
        FxOwner::Voice(v) => ProcOwner::Voice(v),
        FxOwner::Group(g) => ProcOwner::Group(g),
    }
}

fn fx_target(id: u16, param: usize) -> crate::audio_processing::processes::LfoTarget {
    crate::audio_processing::processes::LfoTarget::Fx {
        id,
        param: param as u8,
    }
}

impl CmdProcessor {
    // a glide in frames by the clock the owner is on right now
    fn fx_glide_frames(&self, owner: FxOwner, g: Glide, at: Span) -> Res<u32> {
        match owner {
            FxOwner::Voice(v) => self.voice_glide_frames(v, g, at),
            FxOwner::Group(gr) => self.group_glide_frames(gr, g, at),
        }
    }

    // the group a `to=` names, or none
    fn send_target(&self, s: &CheckedSetting) -> Res<Option<KeyTarget>> {
        let Value::Word(w) = s.value else {
            return Err(wrong_type(s.span, "to takes a group or none").into());
        };
        if w.name == "none" {
            return Ok(None);
        }
        let g = match lookup(&self.engine_state, &word_path(w))? {
            Named::Group(g) => g,
            other => {
                let what = article(other.kind());
                let text = format!("'{}' is {what}: a send goes to a group", w.name);
                return Err(LangErr::new(Code::WrongType, w.span, text).into());
            }
        };
        if !self.engine_state.staging && self.engine_state.in_limbo(AnyId::Group(g)) {
            return Err(in_use_waiting(w.span, &w.name));
        }
        Ok(Some(KeyTarget::Group(g)))
    }

    // a group with no members that a send goes to runs, unless it was stopped
    // by name. A line that waits always brings the start: another one that
    // starts it by the plan may run later, or never
    fn start_return(&mut self, to: Option<Option<KeyTarget>>, out: &mut Out) {
        if let Some(Some(KeyTarget::Group(g))) = to
            && let Some(r) = self.engine_state.groups.get(&g)
            && self.engine_state.is_empty_group(g)
            && (!r.active || self.engine_state.staging)
            && !r.off
        {
            let cmd = self.run_group(g);
            out.push(cmd);
        }
    }

    // what a `sidechain=` names: a voice or a group (`drums.kick` is one
    // word), or none. A comp that names its own owner listens to itself.
    fn sidechain_target(&self, owner: FxOwner, s: &CheckedSetting) -> Res<Option<KeyTarget>> {
        let Value::Word(w) = s.value else {
            return Err(wrong_type(s.span, "sidechain takes a voice, a group or none").into());
        };
        if w.name == "none" {
            return Ok(None);
        }
        let from = match owner {
            FxOwner::Voice(v) => ProcOwner::Voice(v),
            FxOwner::Group(g) => ProcOwner::Group(g),
        };
        let found = lookup_from(&self.engine_state, from, &word_path(w))?;
        let (target, id) = match found {
            Named::Voice(v) => (KeyTarget::Voice(v), AnyId::Voice(v)),
            Named::Group(g) => (KeyTarget::Group(g), AnyId::Group(g)),
            other => {
                return Err(LangErr::new(
                    Code::WrongType,
                    w.span,
                    format!(
                        "'{}' is {}: sidechain takes a voice or a group",
                        w.name,
                        article(other.kind())
                    ),
                )
                .into());
            }
        };
        if !self.engine_state.staging && self.engine_state.in_limbo(id) {
            return Err(in_use_waiting(w.span, &w.name));
        }
        let own = match (owner, target) {
            (FxOwner::Voice(a), KeyTarget::Voice(b)) => a == b,
            (FxOwner::Group(a), KeyTarget::Group(b)) => a == b,
            _ => false,
        };
        Ok((!own).then_some(target))
    }

    /// A `filter`, `drive` or `crush` statement, or a restated effect
    /// (`kick.lo cutoff=2000 over 4`). `block_owner` is the voice or group whose block
    /// it is in; outside a block the path is `voice.NAME`. A restated effect
    /// is edited in place and says so itself (W101) when nothing changed.
    /// True if it changed something.
    pub(super) fn lower_fx_stmt(
        &mut self,
        o: &Object,
        block_owner: Option<FxOwner>,
        out: &mut Out,
    ) -> Res<bool> {
        let Target::Path(path) = &o.target else {
            return Err(wrong_type(o.span, "an effect is named by a word, not a track").into());
        };
        let Some((name, owner_path)) = path.split_last() else {
            return Err(wrong_type(o.span, "a statement needs a name").into());
        };
        let at = path_span(path);
        let voice = match block_owner {
            Some(v) if owner_path.is_empty() => v,
            Some(_) => {
                return Err(wrong_type(at, "in a block an effect is named by one word").into());
            }
            None if owner_path.is_empty() => {
                return Err(wrong_type(
                    at,
                    "an effect belongs to a voice or group: write it in its block, or as owner.NAME",
                )
                .into());
            }
            None => match lookup(&self.engine_state, owner_path)? {
                Named::Voice(v) => FxOwner::Voice(v),
                Named::Group(g) => FxOwner::Group(g),
                other => {
                    return Err(wrong_type(
                        at,
                        format!("{} can't hold an effect", article(other.kind())),
                    )
                    .into());
                }
            },
        };

        let existing = self
            .engine_state
            .fx_list(voice)
            .iter()
            .find(|f| f.name == name.name)
            .cloned();
        let kind = match (o.kind, &existing) {
            (Some((k, _)), None) => k,
            (None, Some(f)) => fx_language_kind(f.kind),
            (Some((k, span)), Some(f)) => {
                let have = fx_language_kind(f.kind);
                if k != have {
                    return Err(LangErr::new(
                        Code::InUse,
                        span,
                        format!("'{}' is {}, not {}", name.name, article(have), article(k)),
                    )
                    .into());
                }
                k
            }
            (None, None) => {
                return Err(LangErr::new(
                    Code::UnknownName,
                    name.span,
                    format!("unknown name '{}'", name.name),
                )
                .into());
            }
        };

        let creating = existing.is_none();
        if creating {
            self.check_new_fx(voice, name)?;
        }
        if o.block.is_some() {
            return Err(wrong_type(o.span, format!("{} takes no block", kind_word(kind))).into());
        }
        if let Some(receivers) = &o.pipe {
            let span = receivers.first().map_or(o.span, |r| r.kind.1);
            return Err(wrong_type(span, format!("{} takes no pipe", kind_word(kind))).into());
        }
        let Kind::Fx(fx_ty) = kind else {
            return Err(wrong_type(o.span, "not an effect").into());
        };
        if fx_ty == FxType::Send && matches!(voice, FxOwner::Group(_)) {
            return Err(
                wrong_type(o.span, "a send belongs to a voice: groups can't send yet").into(),
            );
        }
        let sc = schema(kind);
        let checked = check_items(sc, &name.name, &o.items, creating, o.span)?;
        if creating && fx_ty == FxType::Send && checked.setting("to").is_none() {
            return Err(LangErr::new(
                Code::MissingItem,
                o.span,
                format!("a send needs a group to go to: send {} to=GROUP", name.name),
            )
            .into());
        }

        // the type, and every other setting as a parameter
        let mut ty = None;
        let mut given: Vec<Given> = Vec::new();
        let mut randoms: Vec<(usize, &str, &Value, Option<&Over>, Span)> = Vec::new();
        // the references (not parameters): what a comp listens to, and where
        let mut sidechain: Option<Option<KeyTarget>> = None;
        let mut tap: Option<bool> = None;
        let mut pingpong: Option<bool> = None;
        // `time=` and `length=`, for the units and W104
        let mut time: Option<(&Value, Option<&Over>, Span)> = None;
        let mut length_given = None;
        // a reverb made from a recording, and its `decay=` in ms
        let has_from = checked.from.is_some() || checked.from_name.is_some();
        let recorded = has_from || existing.as_ref().is_some_and(|f| f.space.is_some());
        let mut decay: Option<(f32, Span)> = None;
        for setting in sc.settings {
            let Some(s) = checked.setting(setting.name) else {
                continue;
            };
            if recorded && FIXED.contains(&setting.name) {
                let ms = match s.value {
                    Value::Num(n) | Value::Typed(n, _) | Value::Duration(n, DurUnit::Ms) => {
                        eval_num(n)?
                    }
                    Value::Duration(n, DurUnit::S) => eval_num(n)? * 1000.0,
                    _ => f64::NAN,
                };
                if setting.name != "decay" || s.over.is_some() || ms.is_nan() {
                    return Err(wrong_type(s.span, fixed_text(setting.name)).into());
                }
                decay = Some((ms as f32, s.span));
                continue;
            }
            if setting.name == "type" {
                if let Value::Word(w) = s.value {
                    ty = spec(fx_ty).types.iter().position(|t| *t == w.name);
                }
                continue;
            }
            if setting.name == "pingpong" {
                if let Value::Word(w) = s.value {
                    pingpong = Some(w.name == "yes");
                }
                continue;
            }
            if setting.beats {
                time = Some((s.value, s.over, s.span));
            }
            if spec(fx_ty)
                .memory
                .is_some_and(|m| m.length == Some(setting.name))
            {
                length_given = Some(s.span);
            }
            // before `param_of`, which doesn't know a reference
            if ref_settings(fx_ty).iter().any(|r| r.name == setting.name) {
                match (setting.name, s.value) {
                    ("sidechain", _) => sidechain = Some(self.sidechain_target(voice, s)?),
                    ("tap", Value::Word(w)) => tap = Some(w.name == "pre"),
                    ("to", _) => sidechain = Some(self.send_target(s)?),
                    ("pre", Value::Word(w)) => tap = Some(w.name == "yes"),
                    _ => {}
                }
                continue;
            }
            let Some(param) = param_of(fx_ty, setting.name) else {
                continue;
            };
            // a random value is lowered once the effect exists
            if matches!(s.value, Value::Random(_)) {
                randoms.push((param, setting.name, s.value, s.over, s.span));
                continue;
            }
            let value = match s.value {
                // `ratio=4` is kept as typed (the parser does it for tunings)
                Value::Num(n) | Value::Typed(n, _) => eval_num(n)?,
                Value::Db(n) => db_to_linear(eval_num(n)?),
                // a time setting is held in milliseconds
                Value::Duration(n, DurUnit::S) => eval_num(n)? * 1000.0,
                Value::Duration(n, DurUnit::Ms) => eval_num(n)?,
                Value::Duration(n, DurUnit::Ticks) if setting.beats => eval_num(n)?,
                _ => {
                    return Err(
                        wrong_type(s.span, format!("{} takes a number", setting.name)).into(),
                    );
                }
            };
            given.push(Given {
                param,
                value: value as f32,
                glide: Glide::of(s.over)?,
                beats: setting.beats.then(|| in_beats(s.value)),
            });
        }

        let space = match recorded {
            true => self.lower_space(name, &checked, existing.as_ref(), decay)?,
            false => None,
        };

        // across beats and ms nothing glides
        let new_beats = time.map(|(v, ..)| in_beats(v));
        if let (Some((value, over, span)), Some(beats)) = (time, new_beats)
            && beats != existing.as_ref().is_none_or(|f| f.beats())
            && glides_there(value, over)
        {
            return Err(wrong_type(
                span,
                "a time doesn't glide from beats to ms or back: change it without over",
            )
            .into());
        }
        // the line of a delay or a reverb that is new, or of a delay whose
        // length changes
        let line = match spec(fx_ty).memory {
            _ if recorded => None,
            Some(m) if m.length.is_none() => match &existing {
                None => Some(self.fx_memory(&name.name, fx_ty, m, 0.0, o.span)?),
                Some(_) => None,
            },
            Some(m) => {
                let param = m.length.and_then(|l| param_of(fx_ty, l)).unwrap_or(0);
                let new = given.iter().find(|g| g.param == param).map(|g| g.value);
                let length = match &existing {
                    None => Some(new.unwrap_or_else(|| defaults(fx_ty)[param])),
                    Some(f) => new.filter(|v| *v != f.params[param]),
                };
                match length {
                    Some(ms) => Some(self.fx_memory(&name.name, fx_ty, m, ms, o.span)?),
                    None => None,
                }
            }
            None => None,
        };

        let Some(repr) = existing else {
            let fx_kind = FxKind {
                ty: fx_ty,
                variant: ty.unwrap_or(0) as u8,
            };
            // a glide on a new effect starts from the default
            let mut params = defaults(fx_ty);
            if recorded {
                recorded_defaults(&mut params);
            }
            let space = match space {
                Some((repr, kernel)) => {
                    let convolver = self.convolver(&name.name, kernel, o.span)?;
                    let track = self.space_track(&repr);
                    Some((repr, FxOp::Space { track, convolver }))
                }
                None => None,
            };
            for g in given.iter().filter(|g| g.glide.is_instant()) {
                params[g.param] = g.value;
            }
            let cmd = self
                .make_fx(voice, &name.name, fx_kind, params)
                .map_err(|e| self.cmd_err(e, o.span))?;
            out.push(cmd);
            let id = self.engine_state.fx_list(voice).last().map_or(0, |f| f.id);
            if let Some(line) = line {
                out.push(self.line_fx(voice, id, line));
            }
            if let Some((repr, op)) = space {
                out.push(self.space_fx(voice, id, repr, op));
            }
            // flags go before anything sets the time
            if let Some(on) = pingpong {
                let cmd = self.flag_fx(voice, id, FxFlag::PingPong, on);
                out.push(cmd);
            }
            if let Some(on) = new_beats {
                let cmd = self.flag_fx(voice, id, FxFlag::Beats, on);
                out.push(cmd);
            }
            for cmd in self.set_fx_key(voice, id, sidechain, tap).1 {
                out.push(cmd);
            }
            if fx_ty == FxType::Send {
                self.start_return(sidechain, out);
            }
            for g in given.iter().filter(|g| !g.glide.is_instant()) {
                if g.value != params[g.param] {
                    let frames = self.fx_glide_frames(voice, g.glide, o.span)?;
                    let cmd = self.set_fx_param(voice, id, g.param, g.value, frames, g.glide.curve);
                    out.push(cmd);
                }
            }
            for &(param, setting, value, over, span) in &randoms {
                self.lower_fx_random(
                    voice,
                    &name.name,
                    id,
                    (param, setting),
                    (value, over),
                    span,
                    out,
                )?;
            }
            if time.is_some() || length_given.is_some() {
                self.warn_long_time(voice, id, time, length_given, out)?;
            }
            return Ok(true);
        };

        let mut changed = false;
        if let Some((space, kernel)) = space {
            let track = self.space_track(&space);
            let op = FxOp::Kernel { track, kernel };
            out.push(self.space_fx(voice, repr.id, space, op));
            changed = true;
        }
        let (moved, cmds) = self.set_fx_key(voice, repr.id, sidechain, tap);
        changed |= moved;
        for cmd in cmds {
            out.push(cmd);
        }
        if fx_ty == FxType::Send {
            self.start_return(sidechain, out);
        }
        if let Some(variant) = ty
            && variant as u8 != repr.kind.variant
        {
            let new_kind = FxKind {
                ty: fx_ty,
                variant: variant as u8,
            };
            let cmd = self.retype_fx(voice, repr.id, new_kind);
            out.push(cmd);
            changed = true;
        }
        if let Some(on) = pingpong
            && on != repr.pingpong()
        {
            let cmd = self.flag_fx(voice, repr.id, FxFlag::PingPong, on);
            out.push(cmd);
            changed = true;
        }
        // the unit goes before the value it is the unit of
        if let Some(on) = new_beats {
            let target = param_of(fx_ty, "time").map(|p| fx_target(repr.id, p));
            let rnd =
                target.is_some_and(|t| self.engine_state.rnd_on(proc_owner_of(voice), t).is_some());
            let same = !rnd
                && on == repr.beats()
                && given
                    .iter()
                    .any(|g| g.beats.is_some() && g.value == repr.params[g.param]);
            if !same {
                changed |= on != repr.beats();
                let cmd = self.flag_fx(voice, repr.id, FxFlag::Beats, on);
                out.push(cmd);
            }
        }
        for g in &given {
            // a plain value ends a random one, even if it is the same
            self.check_rnd_editable(proc_owner_of(voice), fx_target(repr.id, g.param), o.span)?;
            let random = self
                .engine_state
                .rnd_on(proc_owner_of(voice), fx_target(repr.id, g.param))
                .is_some();
            let unit = g.beats.is_some_and(|b| b != repr.beats());
            if g.value != repr.params[g.param] || random || unit {
                let frames = self.fx_glide_frames(voice, g.glide, o.span)?;
                let cmd =
                    self.set_fx_param(voice, repr.id, g.param, g.value, frames, g.glide.curve);
                out.push(cmd);
                changed = true;
            }
        }
        for &(param, setting, value, over, span) in &randoms {
            changed |= self.lower_fx_random(
                voice,
                &name.name,
                repr.id,
                (param, setting),
                (value, over),
                span,
                out,
            )?;
        }
        // the new length's memory, after its value
        if let Some(line) = line {
            out.push(self.line_fx(voice, repr.id, line));
        }
        if time.is_some() || length_given.is_some() {
            self.warn_long_time(voice, repr.id, time, length_given, out)?;
        }
        if !changed {
            out.warn_unchanged(o.span, &format!("'{}'", name.name));
        }
        Ok(changed)
    }

    // the recording a reverb is to have, prepared; none if it has it already
    fn lower_space(
        &self,
        fx: &Ident,
        checked: &Checked,
        existing: Option<&FxRepr>,
        decay: Option<(f32, Span)>,
    ) -> Res<Option<(SpaceRepr, Arc<Kernel>)>> {
        let have = existing.and_then(|f| f.space.as_ref());
        if let Some(id) = checked.from_name {
            let text = format!("a reverb takes a sound in quotes: from \"{}\"", id.name);
            return Err(wrong_type(id.span, text).into());
        }
        let (name, track, at) = match (checked.from, have) {
            (Some((from, at)), _) => {
                if existing.is_some() && have.is_none() {
                    let text = format!("'{}' is an artificial reverb: remove it first", fx.name);
                    return Err(LangErr::new(Code::InUse, at, text).into());
                }
                let tracks = &self.engine_state.tracks;
                let track = tracks.get(from).map(|t| Sound {
                    samples: t.samples.clone(),
                    channels: t.channels as usize,
                });
                if track.is_none() && !packaged_names().any(|n| n == from) {
                    let names = tracks.keys().map(String::as_str).chain(packaged_names());
                    let text = format!("unknown sound '{from}'");
                    return Err(LangErr::new(Code::UnknownName, at, text)
                        .with_suggestion(from, names)
                        .into());
                }
                (from.to_string(), track, at)
            }
            (None, Some(s)) => (s.name.clone(), s.track.clone(), fx.span),
            (None, None) => return Ok(None),
        };
        let kept = have.and_then(|s| s.decay);
        let mut repr = SpaceRepr {
            name,
            track,
            decay: decay.map(|d| d.0).or(kept),
        };
        if have == Some(&repr) {
            return Ok(None);
        }
        let mono = self.engine_state.out_channels() == 1;
        let mut kernel = self.spaces.kernel(&repr, frame_rate() as u32, mono);
        if matches!(kernel, Err(SpaceErr::Longer(_))) && decay.is_none() {
            // a decay from before is no limit to a shorter recording
            repr.decay = None;
            if have == Some(&repr) {
                return Ok(None);
            }
            kernel = self.spaces.kernel(&repr, frame_rate() as u32, mono);
        }
        match kernel {
            Ok(kernel) => Ok(Some((repr, kernel))),
            Err(SpaceErr::Longer(own)) => Err(LangErr::new(
                Code::OutOfRange,
                decay.map_or(at, |d| d.1),
                format!(
                    "'{}' rings for {}ms by itself: decay can only shorten it",
                    repr.name,
                    own.ceil()
                ),
            )
            .into()),
            Err(SpaceErr::Silent) => {
                Err(wrong_type(at, format!("there is no sound in '{}'", repr.name)).into())
            }
            Err(SpaceErr::NoMemory(e)) => Err(self.no_fx_memory("reverb", &fx.name, e.bytes, at)),
        }
    }

    // the track a recording is from, for a line that waits with it
    fn space_track(&self, space: &SpaceRepr) -> Option<TrackId> {
        let track = self.engine_state.tracks.get(&space.name)?;
        space.track.as_ref().map(|_| track.id)
    }

    fn convolver(&self, fx: &str, kernel: Arc<Kernel>, at: Span) -> Res<Box<Convolver>> {
        let channels = self.engine_state.out_channels();
        Convolver::new(kernel, channels, frame_rate() as f32)
            .map(Box::new)
            .map_err(|e| self.no_fx_memory("reverb", fx, e.bytes, at))
    }

    fn no_fx_memory(&self, word: &str, fx: &str, bytes: u128, at: Span) -> Errs {
        let text = format!("not enough memory for {word} {fx} ({})", human_bytes(bytes));
        LangErr::new(Code::NoMemory, at, text).into()
    }

    // an effect's line for `length_ms`, or E709
    fn fx_memory(
        &self,
        fx: &str,
        ty: FxType,
        m: FxMemory,
        length_ms: f32,
        at: Span,
    ) -> Res<Box<[f32]>> {
        let channels = self.engine_state.out_channels().min(MAX_VOICE_CHANNELS);
        let samples = (m.samples)(length_ms, frame_rate() as f32, channels);
        alloc_line(samples).map_err(|e| self.no_fx_memory(spec(ty).word, fx, e.bytes, at))
    }

    // W104: a time longer than the line, as this statement leaves them
    fn warn_long_time(
        &self,
        owner: FxOwner,
        id: u16,
        time: Option<(&Value, Option<&Over>, Span)>,
        length_given: Option<Span>,
        out: &mut Out,
    ) -> Res<()> {
        let es = &self.engine_state;
        let Some(f) = es.fx_list(owner).iter().find(|f| f.id == id) else {
            return Ok(());
        };
        let Some(m) = spec(f.kind.ty).memory else {
            return Ok(());
        };
        let length = m.length.and_then(|l| param_of(f.kind.ty, l));
        let (Some(t), Some(l)) = (param_of(f.kind.ty, "time"), length) else {
            return Ok(());
        };
        let value = match time {
            Some((v, ..)) => longest_time(v)?,
            None => f64::from(f.params[t]),
        };
        let ms = match f.beats() {
            true => {
                let clock = es.owner_tempo(proc_owner_of(owner));
                match clock.and_then(|c| es.tempos.get(&c)) {
                    Some(c) => value * tick_secs(c.unit, c.interval) * 1000.0,
                    None => return Ok(()),
                }
            }
            false => value,
        };
        let length = f64::from(f.params[l]);
        // a frame of rounding isn't longer
        if ms > length + 0.05
            && let Some(at) = time.map(|t| t.2).or(length_given)
        {
            out.warns.push(LangErr::new(
                Code::Clamped,
                at,
                format!(
                    "time is {}ms: longer than length, so it is heard at {length}ms",
                    ms.round()
                ),
            ));
        }
        Ok(())
    }

    // an effect parameter set to a random value (RNDc); true if it changed
    #[allow(clippy::too_many_arguments)]
    fn lower_fx_random(
        &mut self,
        owner: FxOwner,
        fx: &str,
        id: u16,
        (param, setting): (usize, &str),
        (value, over): (&Value, Option<&Over>),
        span: Span,
        out: &mut Out,
    ) -> Res<bool> {
        let set = super::random::RandomSet {
            owner: proc_owner_of(owner),
            target: fx_target(id, param),
            param: format!("{fx}.{setting}"),
            value,
            over,
            span,
        };
        self.lower_random_param(
            set,
            &mut |v| super::random::plain_param(setting, v, span),
            &mut |cp, x, frames, curve| cp.set_fx_param_raw(owner, id, param, x, frames, curve),
            out,
        )
    }

    // a name for a new effect: not `all`, and not a seq or packet of the
    // same voice (they share its scope)
    fn check_new_fx(&self, owner: FxOwner, name: &Ident) -> Res<()> {
        if name.name == RESERVED_ALL {
            return Err(LangErr::new(
                Code::ReservedWord,
                name.span,
                format!("'{}' is reserved", name.name),
            )
            .into());
        }
        let es = &self.engine_state;
        let (procs, proc_owner) = match owner {
            FxOwner::Voice(v) => (&es.voices[&v].procs, ProcOwner::Voice(v)),
            FxOwner::Group(g) => (&es.groups[&g].procs, ProcOwner::Group(g)),
        };
        let member = matches!(owner, FxOwner::Group(g)
            if es.has_member(g, &name.name));
        let clash = if procs.contains_key(&name.name) {
            Some("a seq")
        } else if es.packet_of(proc_owner, &name.name).is_some() {
            Some("a packet")
        } else if matches!(owner, FxOwner::Voice(v) if es.has_wave(v, &name.name)) {
            Some("a wave")
        } else if member {
            Some("a voice")
        } else {
            None
        };
        match clash {
            Some(what) => Err(LangErr::new(
                Code::KindClash,
                name.span,
                format!("'{}' is already {what}", name.name),
            )
            .into()),
            None => Ok(()),
        }
    }

    /// `start`, `stop`, `pause` or `resume` of one effect. `stop` bypasses it
    /// and clears its memory, `pause` bypasses it and keeps the memory;
    /// `start` and `resume` bring it back (`start` from a clean state). One
    /// that is already in that state warns and does nothing.
    pub(super) fn fx_action(
        &mut self,
        word: ActionWord,
        voice: FxOwner,
        id: u16,
        at: Span,
        out: &mut Out,
    ) -> Option<Command> {
        let repr = self
            .engine_state
            .fx_list(voice)
            .iter()
            .find(|f| f.id == id)?;
        let (name, now) = (repr.name.clone(), repr.bypass);
        let (to, clear) = match word {
            ActionWord::Stop if now != Some(Bypass::Stopped) => (Some(Bypass::Stopped), true),
            ActionWord::Pause if now.is_none() => (Some(Bypass::Paused), false),
            ActionWord::Start if now.is_some() => (None, true),
            ActionWord::Resume if now.is_some() => (None, false),
            _ => {
                out.warn_unchanged(at, &format!("'{name}'"));
                return None;
            }
        };
        Some(self.bypass_fx(voice, id, to, clear))
    }
}
