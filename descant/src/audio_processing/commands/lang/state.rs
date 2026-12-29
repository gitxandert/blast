//! `state` (REQ-056 §7): the session printed in the language itself, so that
//! feeding it back changes nothing (D2). It prints what the mirror holds:
//! clocks, imported tracks, groups with their members, voices, and the voices' seqs. Defaults
//! and relations that follow the parent are left out; steps print 1-based.
//! Wave 5 adds what it builds (voice settings, receivers) to this file.

use crate::audio_processing::commands::TempoTarget;
use crate::audio_processing::commands::follow::{ClockOf, Follow};
use std::path::Path;

use super::ast::{Ident, Kind, PitchUnit};
use super::errors::{LangErr, Span};
use super::names::{Named, fx_language_kind, lookup, spread};
use super::schema::{db_to_linear, kind_word, pitch_semitones, schema};
use crate::audio_processing::commands::fx::recorded_defaults;
use crate::audio_processing::commands::procs::env::curve_word;
use crate::audio_processing::commands::procs::rnd::RndRepr;
use crate::audio_processing::commands::procs::seq::MeloOrder;
use crate::audio_processing::commands::recipes::{RecipeOf, RecipePart};
use crate::audio_processing::commands::reprs::{DEFAULT_PERIOD, EngineState, MAIN};
use crate::audio_processing::commands::track::{engine_rate, resolve_track_path};
use crate::audio_processing::commands::tuning::{
    Bare, DEFAULT_PERIOD as DEFAULT_TUNING_PERIOD, DEFAULT_ROOT as DEFAULT_TUNING_ROOT, TuningSrc,
};
use crate::audio_processing::commands::{
    AnyId, BufferRepr, Bypass, CmdErr, CmdProcessor, CmdResult, DEFAULT_TABLE_FRAMES,
    DEFAULT_TABLE_SLICES, FxOwner, FxRepr, GroupId, KeyTarget, LenSpec, PacketRepr, ProcId,
    ProcOwner, RecvSpec, ResampleMode, SeqStep, ShiftMode, TempoId, TempoLink, TrigTarget,
    TuningId, TuningRepr, VisMode, VisRepr, VoiceId, VoiceRepr, VoiceSrc, WaveFrom, WaveRepr,
};
use crate::audio_processing::dsc_time::dsc_time::TempoUnit;
use crate::audio_processing::engine::default_bounce;
use crate::audio_processing::engine::fx::{FxType, defaults, own_settings, spec};
use crate::audio_processing::engine::shift::default_window;
use crate::audio_processing::engine::{BufSource, ChoirMode, LoopMode, VoiceParam};
use crate::audio_processing::engine::{WaveParam, WaveShape, wave_defaults};
use crate::audio_processing::processes::{Draw, EnvCurve, LfoShape, LfoTarget};

/// The text a random value was written as, for the parameter `target`.
fn rnd_text<'a>(rnds: &[&'a RndRepr], target: LfoTarget) -> Option<&'a str> {
    rnds.iter()
        .find(|r| r.target == target)
        .map(|r| r.text.as_str())
}

const NOTHING: &str = "# nothing here yet";

/// The default rate of `main` (G2); `state` omits it.
const MAIN_BPM: f32 = 120.0;

fn clock_text(unit: TempoUnit, interval: f32) -> String {
    let letter = match unit {
        TempoUnit::Bpm => "b",
        TempoUnit::Millis => "ms",
        TempoUnit::Samples => "f",
    };
    format!("{interval}{letter}")
}

pub(super) fn quoted(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// A step position as written (1-based): the shortest text that reads back
/// as the stored 0-based position.
fn position(at: f32) -> String {
    let short = format!("{}", at + 1.0);
    let reads_back = short.parse::<f64>().is_ok_and(|p| ((p - 1.0) as f32) == at);
    if reads_back {
        short
    } else {
        format!("{}", f64::from(at) + 1.0)
    }
}

/// A step's timing feel: how early and how late it may land (ticks).
type Feel = (f32, f32);

/// The seq's base feel, printed as settings on the seq line. A one-sided
/// feel (early differs from late) wins, since only settings can make one;
/// otherwise the feel most steps share, ties going to the earliest step.
fn base_feel(steps: &[SeqStep]) -> Feel {
    if let Some(s) = steps.iter().find(|s| s.early != s.late) {
        return (s.early, s.late);
    }
    let mut best: Option<(usize, Feel)> = None;
    for s in steps {
        let f = (s.early, s.late);
        let n = steps.iter().filter(|o| (o.early, o.late) == f).count();
        if best.is_none_or(|(m, _)| n > m) {
            best = Some((n, f));
        }
    }
    best.map_or((0.0, 0.0), |(_, f)| f)
}

/// The seq-wide settings that reproduce `steps`' chance and base feel.
fn seq_settings_text(steps: &[SeqStep], base: Feel) -> String {
    let mut out = String::new();
    if let Some(c) = shared_chance(steps) {
        out.push_str(&format!(" chance={c}"));
    }
    let (early, late) = base;
    if early == late {
        if early != 0.0 {
            out.push_str(&format!(" jitter={early}"));
        }
    } else {
        if early != 0.0 {
            out.push_str(&format!(" early={early}"));
        }
        if late != 0.0 {
            out.push_str(&format!(" late={late}"));
        }
    }
    out
}

/// The chance every step has, when it is not 100 and there are two or more
/// steps (then it is written once as `chance=`).
fn shared_chance(steps: &[SeqStep]) -> Option<f32> {
    let first = steps.first()?.chance;
    (steps.len() >= 2 && first != 100.0 && steps.iter().all(|s| s.chance == first)).then_some(first)
}

fn step_text(s: &SeqStep, base: Feel, chance_is_shared: bool) -> String {
    let mut out = position(s.at);
    if s.chance != 100.0 && !chance_is_shared {
        out.push_str(&format!("%{}", s.chance));
    }
    if (s.early, s.late) != base {
        // a step's `~a` is symmetric
        out.push_str(&format!("~{}", s.early.max(s.late)));
    }
    out
}

// a step with only the marks it was written with
fn own_step_text(s: &SeqStep) -> String {
    let mut out = position(s.at);
    if s.own_chance {
        out.push_str(&format!("%{}", s.chance));
    }
    if s.own_jit {
        out.push_str(&format!("~{}", s.early));
    }
    out
}

/// A pitch (kept in semitones) as it is written back: a ratio when that
/// reads back as the same pitch (`2`, `0.5`, `1.25`), else semitones (`7st`).
fn pitch_text(semitones: f32) -> String {
    let ratio = (f64::from(semitones) / 12.0).exp2();
    let rounded = (ratio * 1e4).round() / 1e4;
    match pitch_semitones(rounded, PitchUnit::Ratio) {
        Some(st) if st as f32 == semitones => format!("{rounded}"),
        _ => format!("{semitones}st"),
    }
}

/// A depth as it is written back: on pitch always in semitones (`0.5st`), so
/// it doesn't read as a ratio; bare elsewhere.
fn depth_text(target: &str, depth: f32) -> String {
    match target {
        "pitch" => format!("{depth}st"),
        _ => depth.to_string(),
    }
}

/// A gain (or a filter's `base`) as the shorter of its linear and decibel
/// spellings, taking decibels only when they read back as the same value:
/// `gain=-6db` prints `-6db`, not `0.5011872`, and `gain=0.5` stays `0.5`.
fn gain_text(g: f32) -> String {
    let linear = g.to_string();
    if g > 0.0 {
        let db = (20.0 * f64::from(g).log10() * 100.0).round() / 100.0;
        let text = format!("{db}db");
        if db_to_linear(db) as f32 == g && text.len() < linear.len() {
            return text;
        }
    }
    linear
}

/// ` name=value` for each setting that isn't at its default, in schema
/// order (gain in decibels when that reads better; `slice` counts from 1).
fn voice_settings_text(r: &VoiceRepr, rnds: &[&RndRepr]) -> String {
    let param = |p: VoiceParam| r.params[p.index()];
    let mut out = String::new();
    let mut put = |name: &str, value: String| out.push_str(&format!(" {name}={value}"));
    for p in [
        VoiceParam::Gain,
        VoiceParam::Pan,
        VoiceParam::Rate,
        VoiceParam::Pitch,
        VoiceParam::Stretch,
        VoiceParam::Start,
        VoiceParam::End,
    ] {
        // a random value is printed as written, whatever its first draw was
        if let Some(text) = rnd_text(rnds, LfoTarget::Voice(p)) {
            put(p.name(), text.to_string());
        } else if param(p) != p.default_value() {
            let text = match p {
                VoiceParam::Pitch => pitch_text(param(p)),
                VoiceParam::Gain => gain_text(param(p)),
                _ => param(p).to_string(),
            };
            put(p.name(), text);
        }
    }
    if r.loop_mode != LoopMode::Off {
        let word = match r.loop_mode {
            LoopMode::PingPong => "pingpong",
            _ => "forward",
        };
        put("loop", word.into());
    }
    for p in [VoiceParam::LoopStart, VoiceParam::LoopEnd] {
        if let Some(text) = rnd_text(rnds, LfoTarget::Voice(p)) {
            put(p.name(), text.to_string());
        } else if param(p) != p.default_value() {
            put(p.name(), param(p).to_string());
        }
    }
    if r.slices != 0 {
        put("slices", r.slices.to_string());
    }
    if param(VoiceParam::Slice) != 0.0 {
        put("slice", (param(VoiceParam::Slice) + 1.0).to_string());
    }
    if r.choir != 1 {
        put("choir", r.choir.to_string());
    }
    if r.choir_mode != ChoirMode::Sequential {
        put("choirmode", "sim".into());
    }
    if param(VoiceParam::Intonation) != VoiceParam::Intonation.default_value() {
        put("intonation", param(VoiceParam::Intonation).to_string());
    }
    if r.shift != ShiftMode::Grains {
        put("shift", "spectral".into());
    }
    if r.resample != ResampleMode::initial() {
        let word = match r.resample {
            ResampleMode::Cubic => "cubic",
            ResampleMode::Iir => "iir",
        };
        put("resample", word.into());
    }
    if r.window != default_window(engine_rate() as f32) {
        // whole milliseconds read best; anything else is exact in frames
        let rate = u64::from(engine_rate());
        put(
            "window",
            match (r.window as u64 * 1000).is_multiple_of(rate) {
                true => format!("{}ms", r.window as u64 * 1000 / rate),
                false => format!("{}f", r.window),
            },
        );
    }
    if r.bounce != default_bounce(engine_rate() as f32) {
        let rate = u64::from(engine_rate());
        put(
            "bounce",
            match (u64::from(r.bounce) * 1000).is_multiple_of(rate) {
                true => format!("{}ms", u64::from(r.bounce) * 1000 / rate),
                false => format!("{}f", r.bounce),
            },
        );
    }
    out
}

/// `filter lo type=hp cutoff=800`: an effect with the settings that differ
/// from the defaults, in schema order (gain and base through `gain_text`).
fn fx_line(f: &FxRepr, rnds: &[&RndRepr]) -> String {
    let mut out = format!("{} {}", kind_word(fx_language_kind(f.kind)), f.name);
    let mut defaults = defaults(f.kind.ty);
    if let Some(space) = &f.space {
        out.push_str(&format!(" from {}", quoted(&space.name)));
        if let Some(ms) = space.decay {
            out.push_str(&format!(" decay={ms}ms"));
        }
        recorded_defaults(&mut defaults);
    }
    if f.kind.variant != 0
        && let Some(word) = spec(f.kind.ty).types.get(usize::from(f.kind.variant))
    {
        out.push_str(&format!(" type={word}"));
    }
    if f.pingpong() {
        out.push_str(" pingpong=yes");
    }
    for (i, s) in own_settings(f.kind.ty).iter().enumerate() {
        let target = LfoTarget::Fx {
            id: f.id,
            param: i as u8,
        };
        if let Some(text) = rnd_text(rnds, target) {
            out.push_str(&format!(" {}={text}", s.name));
        } else if f.params[i] != defaults[i] || (s.beats && !f.beats()) {
            let value = match (s.db, s.ms) {
                _ if s.beats && f.beats() => format!("{}b", f.params[i]),
                (true, _) => gain_text(f.params[i]),
                (_, true) => format!("{}ms", f.params[i]),
                _ => f.params[i].to_string(),
            };
            out.push_str(&format!(" {}={value}", s.name));
        }
    }
    out
}

// the words of a line: split at the spaces that aren't in quotes or
// parentheses
fn words(line: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let (mut quoted, mut escaped, mut depth) = (false, false, 0);
    for c in line.chars() {
        match c {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            '(' if !quoted => depth += 1,
            ')' if !quoted => depth -= 1,
            ' ' if !quoted && depth == 0 => {
                out.push(String::new());
                continue;
            }
            _ => {}
        }
        if let Some(word) = out.last_mut() {
            word.push(c);
        }
    }
    out
}

// whether a recipe of a vis is its morph's
pub(super) fn is_morph(setting: &str) -> bool {
    schema(Kind::Morph)
        .settings
        .iter()
        .any(|s| s.name == setting)
}

/// The settings of an effect that are written by path, after every voice
/// exists.
const KEY_SETTINGS: [&str; 2] = ["sidechain", "tap"];

/// `mute drums`, if it is muted.
fn mute_line(muted: bool, name: &str) -> Option<String> {
    muted.then(|| format!("mute {name}"))
}

/// Whether a table wave's source was removed: no script can say it.
fn table_gone(w: &WaveRepr) -> bool {
    w.shape == WaveShape::Table && w.from == Some(WaveFrom::Gone)
}

impl EngineState {
    /// `line` (an object's, without block and pipe) with ` = RECIPE` after each
    /// value that has one. A value that was left out, being the default, is
    /// put in. `of`: which settings (and `in`, `on`) the line is for.
    fn with_recipes(&self, line: String, id: RecipeOf, of: impl Fn(&str) -> bool) -> String {
        if self.recipes.of(id).next().is_none() {
            return line;
        }
        let mut words = words(&line);
        for (part, recipe) in self.recipes.of(id) {
            let after_word = |word: &str| {
                let i = words.iter().skip(2).position(|w| w == word)? + 2;
                Some(i + 1).filter(|i| *i < words.len())
            };
            let (at, left_out) = match part {
                RecipePart::Setting(name) if of(name) => {
                    let start = format!("{name}=");
                    let at = words.iter().position(|w| w.starts_with(&start));
                    (at, format!("{start}{}", recipe.value))
                }
                RecipePart::In if of("in") => (after_word("in"), format!("in {}", recipe.value)),
                RecipePart::On if of("on") => (after_word("on"), format!("on {}", recipe.value)),
                RecipePart::Clock => (Some(2), String::new()),
                // the last step
                RecipePart::Steps => {
                    let other = |w: &String| w.contains('=') || w == "in" || w == "on";
                    let n = words.iter().skip(2).position(other);
                    (Some(n.map_or(words.len(), |n| n + 2) - 1), String::new())
                }
                _ => continue,
            };
            let made = format!(" = {}", recipe.text);
            match at.and_then(|i| words.get_mut(i)) {
                Some(word) => word.push_str(&made),
                None => words.push(left_out + &made),
            }
        }
        words.join(" ")
    }

    // `with_recipes` for all of an object
    fn told(&self, line: String, id: AnyId) -> String {
        self.with_recipes(line, RecipeOf::Object(id), |_| true)
    }

    // `fx_line`; a send also says where it goes (the groups are printed before
    // any voice's block)
    fn effect_line(&self, owner: FxOwner, f: &FxRepr, rnds: &[&RndRepr]) -> String {
        let mut line = fx_line(f, rnds);
        if f.kind.ty == FxType::Send {
            let to = match f.sidechain {
                Some(KeyTarget::Group(g)) => self.name_of(AnyId::Group(g)),
                _ => "none".to_string(),
            };
            let pre = if f.tap_pre { " pre=yes" } else { "" };
            line.insert_str("send ".len() + f.name.len(), &format!(" to={to}{pre}"));
        }
        let id = RecipeOf::Object(AnyId::Fx { owner, id: f.id });
        self.with_recipes(line, id, |name| !KEY_SETTINGS.contains(&name))
    }

    // `mute drums.kick`, if it is
    fn voice_mute_line(&self, v: VoiceId) -> Option<String> {
        let r = self.voices.get(&v)?;
        if self.voice_hidden(v) {
            return None;
        }
        mute_line(r.muted, &self.display_name(v)?)
    }

    /// `wave s1 shape=saw freq=110`: a wave with the settings that differ
    /// from the defaults, in schema order (a table wave says where it was cut
    /// from, and into how many cycles of how many samples).
    fn wave_line(&self, r: &VoiceRepr, w: &WaveRepr) -> String {
        // the modulator is named only if a script can write it
        let names: Vec<&str> = self
            .writable_waves(r)
            .filter(|x| w.fm >> x.id & 1 == 1)
            .map(|m| m.name.as_str())
            .collect();
        let fm = (!names.is_empty()).then(|| names.join("+"));
        let rnds = self.rnds_of(ProcOwner::Voice(r.id));
        let mut out = wave_line(w, fm.as_deref(), &rnds);
        let id = AnyId::Wave {
            voice: r.id,
            id: w.id,
        };
        if w.shape != WaveShape::Table {
            return self.told(out, id);
        }
        let from = match w.from {
            Some(WaveFrom::Track(t)) => self.track_name(t).map(quoted),
            Some(WaveFrom::Buffer(b)) => self.buffer_by_id(b).map(|b| b.name.clone()),
            Some(WaveFrom::Gone) | None => None,
        };
        let mut table = String::new();
        if let Some(from) = from {
            table.push_str(&format!(" from {from}"));
        }
        if w.slices != DEFAULT_TABLE_SLICES {
            table.push_str(&format!(" slices={}", w.slices));
        }
        if w.frames != DEFAULT_TABLE_FRAMES {
            table.push_str(&format!(" frames={}", w.frames));
        }
        // right after `shape=table`
        let at = " shape=table";
        match out.find(at) {
            Some(i) => out.insert_str(i + at.len(), &table),
            None => out.push_str(&table),
        }
        self.told(out, id)
    }

    /// The waves of voice `r` a script can write, in evaluation order:
    /// a modulator before the waves it modulates (otherwise as they were
    /// made), so that what is printed replays.
    fn writable_waves<'a>(&self, r: &'a VoiceRepr) -> std::vec::IntoIter<&'a WaveRepr> {
        let mut left: Vec<&WaveRepr> = r.waves.iter().filter(|w| !table_gone(w)).collect();
        let mut ordered: Vec<&WaveRepr> = Vec::with_capacity(left.len());
        while !left.is_empty() {
            // a wave is ready when what it follows is placed (or not written)
            let ready = left.iter().position(|w| {
                (0..8u8).all(|m| {
                    w.fm >> m & 1 == 0
                        || ordered.iter().any(|o| o.id == m)
                        || !left.iter().any(|o| o.id == m)
                })
            });
            // (the mirror has no loops; one would be printed as it stands)
            ordered.push(left.remove(ready.unwrap_or(0)));
        }
        ordered.into_iter()
    }

    /// True for a voice of waves only that has none a script can write: it
    /// prints as a comment, and so does everything that belongs to it.
    fn voice_hidden(&self, v: VoiceId) -> bool {
        self.voices
            .get(&v)
            .is_some_and(|r| r.source == VoiceSrc::Waves && self.writable_waves(r).next().is_none())
    }

    // the comment for one table wave whose source was removed
    fn table_note(voice: &str, w: &WaveRepr) -> String {
        format!(
            "# wave {voice}.{} was cut from a track or buffer that was removed",
            w.name
        )
    }

    // the target (as written) of an lfo or env of a voice when it is a wave
    // a script can't write
    fn hidden_target<'a>(
        &self,
        r: &'a crate::audio_processing::commands::ProcRepr,
    ) -> Option<&'a str> {
        let ProcOwner::Voice(v) = r.owner else {
            return None;
        };
        let (target, text) = match (&r.lfo, &r.env) {
            (Some(l), _) => (l.target, l.target_text.as_str()),
            (None, Some(e)) => (e.target, e.target_text.as_str()),
            (None, None) => return None,
        };
        let crate::audio_processing::processes::LfoTarget::Wave { id, .. } = target else {
            return None;
        };
        let voice = self.voices.get(&v)?;
        let w = voice.waves.iter().find(|w| w.id == id)?;
        (table_gone(w) || self.voice_hidden(v)).then_some(text)
    }

    /// What a voice that prints as a comment took with it: one comment
    /// naming its seqs, lfos, envs and effects (none if it had none).
    fn hidden_voice_notes(&self, v: VoiceId) -> Vec<String> {
        let Some(r) = self.voices.get(&v) else {
            return Vec::new();
        };
        let mut names: Vec<String> = r
            .procs
            .iter()
            .map(|(n, p)| {
                let kind = match self.procs.get(p) {
                    Some(pr) if pr.lfo.is_some() => "lfo",
                    Some(pr) if pr.env.is_some() => "env",
                    _ => "seq",
                };
                format!("{kind} {n}")
            })
            .collect();
        names.extend(r.fx.iter().map(|f| format!("effect {}", f.name)));
        match names.is_empty() {
            true => Vec::new(),
            false => vec![format!(
                "# {} is a comment, so these are dropped with it: {}",
                r.name,
                names.join(", ")
            )],
        }
    }

    /// A comment for each table wave of voice `v` whose source was removed
    /// (a voice with nothing else to say has its own comment).
    fn table_notes(&self, v: VoiceId) -> Vec<String> {
        let Some(r) = self.voices.get(&v) else {
            return Vec::new();
        };
        if r.source == VoiceSrc::Waves && self.writable_waves(r).next().is_none() {
            return Vec::new();
        }
        r.waves
            .iter()
            .filter(|w| table_gone(w))
            .map(|w| Self::table_note(&r.name, w))
            .collect()
    }
}

// the part of a wave line that doesn't need the mirror (`fm`: the name of its
// modulator, if it has one a script can write)
fn wave_line(w: &WaveRepr, fm: Option<&str>, rnds: &[&RndRepr]) -> String {
    let mut out = format!("wave {}", w.name);
    if w.shape != WaveShape::Sine {
        out.push_str(&format!(" shape={}", w.shape.name()));
    }
    let defaults = wave_defaults();
    for p in [
        WaveParam::Freq,
        WaveParam::Gain,
        WaveParam::Phase,
        WaveParam::Pw,
        WaveParam::Pos,
        WaveParam::Ratio,
        WaveParam::Index,
        WaveParam::Fb,
    ] {
        let v = w.params[p.index()];
        let random = rnd_text(
            rnds,
            LfoTarget::Wave {
                id: w.id,
                param: p.index() as u8,
            },
        );
        // a position means something to a table only; in ratio mode the
        // frequency is the ratio, which is always said (it is the mode)
        let shown = match p {
            WaveParam::Pos => v != defaults[p.index()] && w.shape == WaveShape::Table,
            WaveParam::Freq => v != defaults[p.index()] && !w.ratio_mode,
            WaveParam::Ratio => w.ratio_mode,
            _ => v != defaults[p.index()],
        };
        if let Some(text) = random {
            out.push_str(&format!(" {}={text}", p.name()));
        } else if shown {
            let text = match p {
                WaveParam::Gain => gain_text(v),
                WaveParam::Ratio if w.ratio_text.is_some() => {
                    w.ratio_text.clone().unwrap_or_default()
                }
                _ => v.to_string(),
            };
            out.push_str(&format!(" {}={text}", p.name()));
        }
        // the modulator comes between the settings that precede `index`
        if p == WaveParam::Ratio
            && let Some(m) = fm
        {
            out.push_str(&format!(" fm={m}"));
        }
    }
    if !w.retrig {
        out.push_str(" retrig=no");
    }
    if !w.out {
        out.push_str(" out=no");
    }
    out
}

impl EngineState {
    /// `stop kick.lo` / `pause kick.lo` for each bypassed effect or wave of `v`.
    fn fx_bypass_lines(&self, v: VoiceId) -> Vec<String> {
        let Some(name) = self.display_name(v) else {
            return Vec::new();
        };
        if self.voice_hidden(v) {
            return Vec::new();
        }
        let mut lines = Self::bypass_lines(&name, &self.voices[&v].fx);
        for w in &self.voices[&v].waves {
            let word = match w.bypass {
                Some(Bypass::Stopped) => "stop",
                Some(Bypass::Paused) => "pause",
                None => continue,
            };
            lines.push(match table_gone(w) {
                true => format!("# {word} {name}.{} was dropped with the wave", w.name),
                false => format!("{word} {name}.{}", w.name),
            });
        }
        lines
    }

    /// `pads.c sidechain=kick tap=pre` for each effect of `v` that listens
    /// to something, or keeps a `tap=pre`: written by path, after every voice
    /// exists.
    fn fx_key_lines(&self, v: VoiceId) -> Vec<String> {
        let Some(name) = self.display_name(v) else {
            return Vec::new();
        };
        if self.voice_hidden(v) {
            return Vec::new();
        }
        self.key_lines(&name, FxOwner::Voice(v), &self.voices[&v].fx)
    }

    // the same for a list of effects under `name`
    fn key_lines(&self, name: &str, owner: FxOwner, fx: &[FxRepr]) -> Vec<String> {
        fx.iter()
            .filter(|f| f.kind.ty != FxType::Send)
            .filter_map(|f| {
                let mut line = format!("{name}.{}", f.name);
                if let Some(t) = f.sidechain {
                    let target = match t {
                        KeyTarget::Voice(v) => self.name_of(AnyId::Voice(v)),
                        KeyTarget::Group(g) => self.name_of(AnyId::Group(g)),
                    };
                    line.push_str(&format!(" sidechain={target}"));
                }
                if f.tap_pre {
                    line.push_str(" tap=pre");
                }
                let id = RecipeOf::Object(AnyId::Fx { owner, id: f.id });
                (f.sidechain.is_some() || f.tap_pre)
                    .then(|| self.with_recipes(line, id, |name| KEY_SETTINGS.contains(&name)))
            })
            .collect()
    }

    // the same for a list of effects under `name`
    fn bypass_lines(name: &str, fx: &[FxRepr]) -> Vec<String> {
        fx.iter()
            .filter_map(|f| {
                let word = match f.bypass? {
                    Bypass::Stopped => "stop",
                    Bypass::Paused => "pause",
                };
                Some(format!("{word} {name}.{}", f.name))
            })
            .collect()
    }

    /// `lfo wob to=pan depth=0.3 freq=2hz shape=tri`: an lfo with the
    /// settings that differ from the defaults.
    fn lfo_line(&self, p: ProcId) -> Option<String> {
        // what a waiting line will make isn't there yet
        if self.is_pending(AnyId::Proc(p)) {
            return None;
        }
        let r = self.procs.get(&p)?;
        let l = r.lfo.as_ref()?;
        // a random setting is printed as it was written
        let depth = match l.depth_text.is_empty() {
            true => depth_text(&l.target_text, l.depth),
            false => l.depth_text.clone(),
        };
        let mut out = format!("lfo {} to={} depth={depth}", r.name, l.target_text);
        if !l.freq_text.is_empty() {
            out.push_str(&format!(" freq={}", l.freq_text));
        }
        if l.shape != LfoShape::Sine {
            let word = match l.shape {
                LfoShape::Tri => "tri",
                LfoShape::Square => "square",
                LfoShape::Saw => "saw",
                LfoShape::SampleHold => "sh",
                LfoShape::Sine => "sine",
            };
            out.push_str(&format!(" shape={word}"));
        }
        if !l.offset_text.is_empty() {
            out.push_str(&format!(" offset={}", l.offset_text));
        } else if l.offset != 0.0 {
            out.push_str(&format!(" offset={}", l.offset));
        }
        if l.phase != 0.0 {
            out.push_str(&format!(" phase={}", l.phase));
        }
        if let Some(seed) = l.seed {
            out.push_str(&format!(" seed={seed}"));
        }
        Some(self.told(out, AnyId::Proc(p)))
    }

    /// `env amp attack=5ms decay=200ms sustain=0 to=lo.cutoff depth=3`: an
    /// env with the settings that differ from the defaults.
    fn env_line(&self, p: ProcId) -> Option<String> {
        // what a waiting line will make isn't there yet
        if self.is_pending(AnyId::Proc(p)) {
            return None;
        }
        let r = self.procs.get(&p)?;
        let e = r.env.as_ref()?;
        let mut out = format!("env {}", r.name);
        for (name, text) in [("attack", &e.text.attack), ("decay", &e.text.decay)] {
            if !text.is_empty() {
                out.push_str(&format!(" {name}={text}"));
            }
        }
        match e.shape.sustain {
            Draw::Fix(v) if v != 1.0 => out.push_str(&format!(" sustain={v}")),
            Draw::Fix(_) => {}
            // a random one, as written
            _ => out.push_str(&format!(" sustain={}", e.text.sustain)),
        }
        if !e.text.hold.is_empty() && e.text.hold != "retrigger" {
            out.push_str(&format!(" hold={}", e.text.hold));
        }
        if !e.text.release.is_empty() {
            out.push_str(&format!(" release={}", e.text.release));
        }
        if e.target_text != "gain" {
            out.push_str(&format!(" to={}", e.target_text));
        }
        match e.shape.depth {
            Draw::Fix(v) if v != 1.0 => {
                out.push_str(&format!(" depth={}", depth_text(&e.target_text, v)));
            }
            Draw::Fix(_) => {}
            _ => out.push_str(&format!(" depth={}", e.text.depth)),
        }
        if e.shape.curve != EnvCurve::Exp {
            out.push_str(&format!(" curve={}", curve_word(e.shape.curve)));
        }
        if let Some(seed) = e.seed {
            out.push_str(&format!(" seed={seed}"));
        }
        Some(self.told(out, AnyId::Proc(p)))
    }

    /// The lfos and envs `owner` holds, one line each, after its effects
    /// (they may target them).
    fn lfo_lines(&self, owner: ProcOwner) -> Vec<String> {
        let Some(procs) = self.owner_procs(owner) else {
            return Vec::new();
        };
        procs
            .values()
            .filter_map(|&p| {
                let line = self.lfo_line(p).or_else(|| self.env_line(p))?;
                let r = self.procs.get(&p)?;
                Some(match self.hidden_target(r) {
                    Some(to) => format!(
                        "# {} was dropped: it targeted {to}, which has no table",
                        r.name
                    ),
                    None => line,
                })
            })
            .collect()
    }

    /// `stop kick.wob` / `pause kick.wob` for each lfo of `owner` that is.
    fn lfo_bypass_lines(&self, owner: ProcOwner, owner_name: &str) -> Vec<String> {
        let Some(procs) = self.owner_procs(owner) else {
            return Vec::new();
        };
        procs
            .values()
            .filter_map(|p| self.procs.get(p))
            .filter_map(|r| {
                let (paused, stopped) = match (&r.lfo, &r.env) {
                    (Some(l), _) => (l.paused, l.stopped),
                    (None, Some(e)) => (e.paused, e.stopped),
                    (None, None) => return None,
                };
                let word = if stopped {
                    "stop"
                } else if paused {
                    "pause"
                } else {
                    return None;
                };
                if self.hidden_target(r).is_some() {
                    return Some(format!(
                        "# {word} {owner_name}.{} was dropped with it",
                        r.name
                    ));
                }
                Some(format!("{word} {owner_name}.{}", r.name))
            })
            .collect()
    }

    // the same for the lfos of voice `v`
    fn lfo_bypass_lines_of(&self, v: VoiceId) -> Vec<String> {
        match self.display_name(v) {
            Some(_) if self.voice_hidden(v) => Vec::new(),
            Some(name) => self.lfo_bypass_lines(ProcOwner::Voice(v), &name),
            None => Vec::new(),
        }
    }

    fn clock_name(&self, tempo: TempoId) -> Option<&str> {
        self.context_names
            .iter()
            .find(|(_, t)| **t == tempo)
            .map(|(n, _)| n.as_str())
    }

    fn track_name(&self, id: crate::audio_processing::commands::TrackId) -> Option<&str> {
        self.tracks
            .iter()
            .find(|(_, t)| t.id == id)
            .map(|(n, _)| n.as_str())
    }

    /// ` on …` for an object with this clock link, or nothing when it just
    /// follows its parent. `parent` is the group a voice is a member of.
    fn on_text(&self, link: TempoLink, tempo: TempoId, parent: Option<GroupId>) -> String {
        match link {
            TempoLink::Parent | TempoLink::Voice => String::new(),
            TempoLink::Group(g) if Some(g) == parent => String::new(),
            TempoLink::Group(g) => self
                .group_path(g)
                .map(|g| format!(" on {g}"))
                .unwrap_or_default(),
            TempoLink::Follow(v) => self
                .short_name(v)
                .map(|v| format!(" on {v}"))
                .unwrap_or_default(),
            TempoLink::Context => self
                .clock_name(tempo)
                .map(|n| format!(" on {n}"))
                .unwrap_or_default(),
            TempoLink::Own => self
                .tempos
                .get(&tempo)
                .map(|t| format!(" on {}", clock_text(t.unit, t.interval)))
                .unwrap_or_default(),
        }
    }

    /// `on …` as written, for a voice's or group's own clock.
    pub(super) fn clock_of_text(&self, c: ClockOf) -> Option<String> {
        match c {
            ClockOf::Tempo(t) => match self.clock_name(t) {
                Some(name) => Some(name.to_string()),
                None => (self.tempos.get(&t)).map(|t| clock_text(t.unit, t.interval)),
            },
            ClockOf::Voice(v) => self.short_name(v),
            ClockOf::Group(g) => self.group_path(g),
        }
    }

    pub(super) fn follow_text(&self, f: Follow) -> String {
        match f {
            Follow::Own => "own".to_string(),
            Follow::Group => "group".to_string(),
            Follow::Named(c) => self.clock_of_text(c).unwrap_or_default(),
        }
    }

    // whether the line of `t` comes after that of `c`, so that it can name it
    fn printed_before(&self, c: ClockOf, t: TempoTarget) -> bool {
        // (`verse.drums.kick` is there when all of `verse` is)
        let root = |g: Option<GroupId>| self.outward(g).last().map(|r| r.id);
        let of = |t: TempoTarget| match t {
            TempoTarget::Voice(v) => self.voices.get(&v).and_then(|r| r.group),
            TempoTarget::Group(g) => Some(g),
            TempoTarget::Proc(_) => None,
        };
        let theirs = match c {
            ClockOf::Tempo(_) => return true,
            ClockOf::Voice(v) => root(of(TempoTarget::Voice(v))),
            ClockOf::Group(g) => root(Some(g)),
        };
        if theirs.is_some()
            && theirs == root(of(t))
            && self.clock_of_text(c).is_some_and(|n| n.contains('.'))
        {
            return false;
        }
        let mut order: Vec<TempoTarget> = Vec::new();
        for g in self.groups_in_order() {
            order.push(TempoTarget::Group(g));
            let members = self.groups[&g].members.iter();
            order.extend(members.map(|v| TempoTarget::Voice(*v)));
        }
        let alone = self.voices.values().filter(|v| v.group.is_none());
        order.extend(alone.map(|v| TempoTarget::Voice(v.id)));
        let at = |t: TempoTarget| order.iter().position(|o| *o == t);
        let (c, inside) = match c {
            ClockOf::Tempo(_) => return true,
            ClockOf::Voice(v) => (TempoTarget::Voice(v), false),
            ClockOf::Group(g) => {
                let around = self.clock_fields(t).and_then(|f| f.2);
                (
                    TempoTarget::Group(g),
                    self.outward(around).any(|r| r.id == g),
                )
            }
        };
        !inside && at(c) < at(t)
    }

    /// ` on …` and ` follow=…` of a voice or a group: with `late` only what
    /// names something that is printed after it, for a line of its own; else
    /// the rest.
    fn clocks_text(&self, t: TempoTarget, late: bool) -> String {
        let Some((own, follow, _)) = self.clock_fields(t) else {
            return String::new();
        };
        let mut out = String::new();
        // (a copy is made where all that it names is there)
        let bare = matches!(t, TempoTarget::Voice(v) if self.bare == Some(v));
        let own = own.filter(|c| bare || self.printed_before(*c, t) != late);
        if let Some(c) = own.and_then(|c| self.clock_of_text(c)) {
            out.push_str(&format!(" on {c}"));
        }
        let now = match follow {
            Follow::Own => false,
            Follow::Group => !late,
            Follow::Named(c) => bare || self.printed_before(c, t) != late,
        };
        // (with a late `on`, so that it doesn't warn)
        if now || late && own.is_some() && follow != Follow::Own {
            out.push_str(&format!(" follow={}", self.follow_text(follow)));
        }
        out
    }

    // what `clocks_text` left for later, as lines: what is named by another of
    // them first
    fn late_clocks(&self, all: impl IntoIterator<Item = TempoTarget>) -> Vec<String> {
        let line = |t| {
            let text = Some(self.clocks_text(t, true)).filter(|t| !t.is_empty())?;
            let name = match t {
                TempoTarget::Voice(v) => self.short_name(v)?,
                TempoTarget::Group(g) => self.group_path(g)?,
                TempoTarget::Proc(_) => return None,
            };
            Some(format!("{name}{text}"))
        };
        let mut left: Vec<(TempoTarget, String)> = all
            .into_iter()
            .filter_map(|t| Some((t, line(t)?)))
            .collect();
        let mut out = Vec::new();
        while !left.is_empty() {
            let waits = |t: TempoTarget| {
                let names = |c| self.names_clock(t, c);
                left.iter().any(|(other, _)| match *other {
                    TempoTarget::Voice(v) => names(ClockOf::Voice(v)),
                    TempoTarget::Group(g) => names(ClockOf::Group(g)),
                    TempoTarget::Proc(_) => false,
                })
            };
            let next = left.iter().position(|(t, _)| !waits(*t)).unwrap_or(0);
            out.push(left.remove(next).1);
        }
        out
    }

    fn voice_text(&self, v: VoiceId) -> Option<String> {
        let r = self.voices.get(&v)?;
        let mut out = format!("voice {}", r.name);
        match r.source {
            VoiceSrc::Track(t) => {
                if let Some(t) = self.track_name(t) {
                    out.push_str(&format!(" from {}", quoted(t)));
                }
            }
            VoiceSrc::Buffer(b) => {
                if let Some(b) = self.buffer_by_id(b) {
                    out.push_str(&format!(" from {}", b.name));
                }
            }
            // a voice of waves says no source: its waves are its block (it
            // always has one: the last can't be removed)
            VoiceSrc::Waves if self.writable_waves(r).next().is_none() => {
                return Some(format!(
                    "# voice {} plays a table cut from a track or buffer that was removed",
                    r.name
                ));
            }
            VoiceSrc::Waves => {}
            // its buffer was removed: nothing a script could say
            VoiceSrc::Gone => {
                return Some(format!(
                    "# voice {} played a buffer that was removed",
                    r.name
                ));
            }
        }
        out.push_str(&self.clocks_text(TempoTarget::Voice(v), false));
        if r.period != DEFAULT_PERIOD {
            out.push_str(&format!(" in {}", r.period));
        }
        out.push_str(&voice_settings_text(r, &self.rnds_of(ProcOwner::Voice(v))));
        out.push_str(&self.own_tuning_text(r.tuning));
        out = self.told(out, AnyId::Voice(v));
        if r.source == VoiceSrc::Waves {
            let waves: Vec<String> = self
                .writable_waves(r)
                .map(|w| self.wave_line(r, w))
                .collect();
            out.push_str(&format!(" {{ {} }}", waves.join("; ")));
        }
        Some(out)
    }

    /// The groups in the order `state` prints them, each with those in it.
    fn groups_in_order(&self) -> Vec<GroupId> {
        let outermost = self.groups.values().filter(|r| r.parent.is_none());
        let mut out: Vec<GroupId> = outermost.flat_map(|r| self.groups_in(r.id)).collect();
        // what a waiting line will make isn't there yet
        out.retain(|g| !self.is_pending(AnyId::Group(*g)));
        out
    }

    fn group_text(&self, g: GroupId) -> Option<String> {
        let r = self.groups.get(&g)?;
        let mut out = format!("group {}", r.name);
        out.push_str(&self.clocks_text(TempoTarget::Group(g), false));
        if r.period != DEFAULT_PERIOD {
            out.push_str(&format!(" in {}", r.period));
        }
        let rnds = self.rnds_of(ProcOwner::Group(g));
        if let Some(text) = rnd_text(&rnds, LfoTarget::Voice(VoiceParam::Gain)) {
            out.push_str(&format!(" gain={text}"));
        } else if r.gain != 1.0 {
            out.push_str(&format!(" gain={}", gain_text(r.gain)));
        }
        out.push_str(&self.own_tuning_text(r.tuning));
        out = self.told(out, AnyId::Group(g));
        // the group's own seqs follow its members in the block; the ones
        // with a pipe of their own come after every voice (`owner_extras`),
        // since the pipe may name a voice that isn't printed yet
        let seqs: Vec<String> = r
            .procs
            .values()
            .filter(|&&p| self.plain_seq(p))
            .filter_map(|&p| self.seq_text(p, None))
            .collect();
        let owner = FxOwner::Group(g);
        let mut fx: Vec<String> = (r.fx.iter())
            .map(|f| self.effect_line(owner, f, &rnds))
            .collect();
        // after the effects: an lfo may target one
        fx.extend(self.lfo_lines(ProcOwner::Group(g)));
        let inner: Vec<String> = (self.inner_groups(g).into_iter())
            .filter(|g| !self.is_pending(AnyId::Group(*g)))
            .filter_map(|g| self.group_text(g))
            .collect();
        if !r.members.is_empty() || !inner.is_empty() || !seqs.is_empty() || !fx.is_empty() {
            out.push_str(" {\n");
            for &m in &r.members {
                if let Some(line) = self.voice_text(m) {
                    out.push_str(&format!("  {line}\n"));
                }
            }
            for line in inner.iter().flat_map(|text| text.lines()) {
                out.push_str(&format!("  {line}\n"));
            }
            for line in seqs.iter().chain(&fx) {
                out.push_str(&format!("  {line}\n"));
            }
            out.push('}');
        } else if self.copying.is_some()
            || (self.groups.values()).any(|o| o.id != g && o.name == r.name)
        {
            // (without a block it would be like the other)
            out.push_str(" { }");
        }
        Some(out)
    }

    /// True for a seq with the pipe it has when none is written (it
    /// triggers its owner, G6) and no packet: it prints inside its owner.
    fn plain_seq(&self, p: ProcId) -> bool {
        self.procs
            .get(&p)
            .is_some_and(|r| r.packet.is_none() && r.seq.recv == RecvSpec::owner_trig())
    }

    /// ` | trig hat, melo bass 36 43`.
    pub(super) fn pipe_text(&self, recv: &[RecvSpec], id: RecipeOf) -> String {
        let made = |part| {
            let recipe = self.recipes.get(id, part);
            recipe.map_or_else(String::new, |r| format!(" = {}", r.text))
        };
        let voice = |v: &VoiceId| self.short_name(*v).unwrap_or_default();
        let parts: Vec<String> = recv
            .iter()
            .enumerate()
            .map(|(i, r)| match r {
                RecvSpec::Trig(TrigTarget::Owner) => "trig".to_string(),
                RecvSpec::Trig(TrigTarget::Voice(v)) => format!("trig {}", voice(v)),
                RecvSpec::Trig(TrigTarget::Group(g)) => {
                    format!("trig {}", self.group_path(*g).unwrap_or_default())
                }
                RecvSpec::Melo {
                    target,
                    notes,
                    order,
                    stray,
                    ..
                } => {
                    let notes: Vec<String> = notes.iter().map(|n| n.to_string()).collect();
                    let mut line = format!("melo {} {}", voice(target), notes.join(" "));
                    line.push_str(&made(RecipePart::Notes(i)));
                    let how = made(RecipePart::Receiver(i, "order"));
                    if *order != MeloOrder::Seq || !how.is_empty() {
                        line.push_str(&format!(" order={}{how}", order.word()));
                    }
                    let how = made(RecipePart::Receiver(i, "rand"));
                    if *stray > 0.0 || !how.is_empty() {
                        line.push_str(&format!(" rand={stray}{how}"));
                    }
                    line
                }
            })
            .collect();
        if parts.is_empty() {
            return String::new();
        }
        format!(" | {}", parts.join(", "))
    }

    /// `seq name steps [in N] [on X] [| pipe]`. A seq without a pipe
    /// triggers its owner (G6); one in a packet has the packet's. `owner` is
    /// the path that names the owner, for a seq printed outside its block
    /// (`seq drums.hat …`).
    fn seq_text(&self, p: ProcId, owner: Option<&str>) -> Option<String> {
        // what a waiting line will make isn't there yet
        if self.is_pending(AnyId::Proc(p)) {
            return None;
        }
        let r = self.procs.get(&p)?;
        if r.lfo.is_some() || r.env.is_some() {
            return None;
        }
        // the owner's period, and the group whose clock it reads by default
        let (owner_period, parent) = match r.owner {
            ProcOwner::Voice(v) => {
                let owner = self.voices.get(&v)?;
                (owner.period, owner.group)
            }
            ProcOwner::Group(g) => (self.groups.get(&g)?.period, Some(g)),
            ProcOwner::Session => (DEFAULT_PERIOD, None),
        };
        let mut out = match owner {
            Some(o) => format!("seq {o}.{}", r.name),
            None => format!("seq {}", r.name),
        };
        // written steps with a grid or rotation print as written (slots)
        let written: Vec<SeqStep> = match &r.seq.slots {
            Some(sg) => sg.slot_steps(r.seq.feel),
            None => r.seq.steps.clone(),
        };
        let base = base_feel(&written);
        // with a recipe each step has the marks that were written on it
        let of = RecipeOf::Object(AnyId::Proc(p));
        let made = self.recipes.get(of, RecipePart::Steps).is_some();
        let shared = shared_chance(&written).is_some();
        if let Some(g) = r.seq.r#gen {
            // the generator is printed, not the steps; the seq-wide values
            // are the generated steps' own
            out.push_str(&format!(" steps={}", g.hits));
            if let Some(grid) = g.grid {
                out.push_str(&format!(" grid={grid}"));
            }
            if g.rot != 0 {
                out.push_str(&format!(" rot={}", g.rot));
            }
        } else {
            for s in &written {
                out.push(' ');
                out.push_str(&match made {
                    true => own_step_text(s),
                    false => step_text(s, base, shared),
                });
            }
            if let Some(sg) = &r.seq.slots {
                if let Some(grid) = sg.grid {
                    out.push_str(&format!(" grid={grid}"));
                }
                if sg.rot != 0 {
                    out.push_str(&format!(" rot={}", sg.rot));
                }
            }
        }
        if r.seq.r#gen.is_some() || made {
            let [chance, early, late] = r.seq.feel;
            let step = SeqStep {
                at: 0.0,
                chance,
                early,
                late,
                own_chance: false,
                own_jit: false,
            };
            out.push_str(&seq_settings_text(&[step, step], (early, late)));
        } else {
            out.push_str(&seq_settings_text(&written, base));
        }
        if let Some(seed) = r.seq.seed {
            out.push_str(&format!(" seed={seed}"));
        }
        if r.seq.period != owner_period {
            out.push_str(&format!(" in {}", r.seq.period));
        }
        out.push_str(&self.on_text(r.link, r.tempo, parent));
        out = self.told(out, AnyId::Proc(p));
        if r.packet.is_none() && r.seq.recv != RecvSpec::owner_trig() {
            out.push_str(&self.pipe_text(&r.seq.recv, RecipeOf::Object(AnyId::Proc(p))));
        }
        Some(out)
    }

    /// `packet name { seq … } | pipe`, as lines; `owner` names the owner
    /// for a packet printed outside its block (`packet drums.fills`).
    fn packet_lines(&self, pk: &PacketRepr, owner: Option<&str>) -> Vec<String> {
        let name = match owner {
            Some(o) => format!("{o}.{}", pk.name),
            None => pk.name.clone(),
        };
        let mut lines = vec![format!("packet {name} {{")];
        for &p in &pk.seqs {
            lines.extend(self.seq_text(p, None).map(|l| format!("  {l}")));
        }
        let default = pk.owner != ProcOwner::Session && pk.recv == RecvSpec::owner_trig();
        let pipe = if default {
            String::new()
        } else {
            self.pipe_text(&pk.recv, RecipeOf::Packet(pk.id))
        };
        lines.push(format!("}}{pipe}"));
        lines
    }

    /// What an owner's block holds: its seqs, then its packets, each line
    /// at the owner's indent.
    fn block_lines(&self, owner: ProcOwner) -> Vec<String> {
        let mut lines = Vec::new();
        if let Some(procs) = self.owner_procs(owner) {
            for &p in procs.values() {
                let in_packet = self.procs.get(&p).is_some_and(|r| r.packet.is_some());
                if !in_packet {
                    lines.extend(self.seq_text(p, None));
                }
            }
        }
        for pk in self.owner_packets(owner) {
            lines.extend(self.packet_lines(pk, None));
        }
        // the effects run in the order they are written
        if let ProcOwner::Voice(v) = owner
            && let Some(r) = self.voices.get(&v)
        {
            let rnds = self.rnds_of(owner);
            let fx = r.fx.iter();
            lines.extend(fx.map(|f| self.effect_line(FxOwner::Voice(v), f, &rnds)));
            // a voice of waves only writes them in its own statement
            if r.source != VoiceSrc::Waves {
                lines.extend(self.writable_waves(r).map(|w| self.wave_line(r, w)));
            }
            lines.extend(self.lfo_lines(owner));
        }
        lines
    }

    /// The seqs of voice `v`: `kick { seq … }`, or a block when several.
    fn seqs_text(&self, v: VoiceId) -> Option<String> {
        let owner = self.short_name(v)?;
        if self.voice_hidden(v) {
            let notes = self.hidden_voice_notes(v);
            return (!notes.is_empty()).then(|| notes.join("\n"));
        }
        let lines = self.block_lines(ProcOwner::Voice(v));
        match lines.as_slice() {
            [] => None,
            [one] if !one.contains('\n') && !one.ends_with('{') && !one.starts_with('#') => {
                Some(format!("{owner} {{ {one} }}"))
            }
            many => {
                let mut out = format!("{owner} {{\n");
                for line in many {
                    out.push_str(&format!("  {line}\n"));
                }
                out.push('}');
                Some(out)
            }
        }
    }

    /// A group's seqs with a pipe of their own, and its packets, written
    /// by path after every voice exists.
    fn group_extras(&self, g: GroupId) -> Vec<String> {
        let Some(group) = self.groups.get(&g) else {
            return Vec::new();
        };
        let name = self.group_path(g).unwrap_or_default();
        let mut lines = Vec::new();
        lines.extend(Self::bypass_lines(&name, &group.fx));
        lines.extend(self.key_lines(&name, FxOwner::Group(g), &group.fx));
        lines.extend(self.lfo_bypass_lines(ProcOwner::Group(g), &name));
        for &p in group.procs.values() {
            let in_packet = self.procs.get(&p).is_some_and(|r| r.packet.is_some());
            if !in_packet && !self.plain_seq(p) {
                lines.extend(self.seq_text(p, Some(&name)));
            }
        }
        for pk in self.owner_packets(ProcOwner::Group(g)) {
            lines.push(self.packet_lines(pk, Some(&name)).join("\n"));
        }
        lines
    }

    /// The seqs and packets of the session itself.
    fn session_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        for &p in self.session_procs.values() {
            if self.procs.get(&p).is_some_and(|r| r.packet.is_none()) {
                lines.extend(self.seq_text(p, None));
            }
        }
        for pk in self.owner_packets(ProcOwner::Session) {
            lines.push(self.packet_lines(pk, None).join("\n"));
        }
        lines
    }

    /// `track "bass" from "path"` for each track a statement imported, with
    /// its raw settings. Tracks from the assets folder aren't printed: they
    /// come back with the folder.
    fn track_lines(&self) -> Vec<String> {
        let mut tracks: Vec<_> = self
            .tracks
            .iter()
            .filter_map(|(name, t)| t.source.as_ref().map(|s| (name, s)))
            .collect();
        tracks.sort_by(|a, b| a.0.cmp(b.0));
        tracks
            .into_iter()
            .map(|(name, src)| {
                // written from an audio folder that isn't it any more: in full
                let home = std::env::var_os("HOME");
                let from = match resolve_track_path(self.assets_dir(), &src.written, home) {
                    path if path == src.path => src.written.clone(),
                    _ => std::path::absolute(&src.path)
                        .unwrap_or_else(|_| src.path.clone())
                        .to_string_lossy()
                        .into_owned(),
                };
                let mut line = format!("track {} from {}", quoted(name), quoted(&from));
                if let Some(f) = &src.format {
                    line.push_str(&format!(" format={f}"));
                }
                if let Some(r) = src.rate {
                    line.push_str(&format!(" rate={r}"));
                }
                if let Some(c) = src.channels {
                    line.push_str(&format!(" channels={c}"));
                }
                line
            })
            .collect()
    }

    /// `tuning t19 edo=19`: the source as typed, then a period and a root
    /// that aren't the defaults.
    fn tuning_line(&self, t: &TuningRepr) -> String {
        let mut out = format!("tuning {}", t.name);
        match &t.source {
            TuningSrc::Edo(n) => out.push_str(&format!(" edo={n}")),
            src => {
                if let Some((word, items)) = src.list_text() {
                    out.push_str(&format!(" {word}={}", quoted(&items)));
                }
            }
        }
        if t.period != DEFAULT_TUNING_PERIOD {
            out.push_str(&format!(" period={}", t.period.text(Bare::Ratio)));
        }
        if t.root != DEFAULT_TUNING_ROOT {
            out.push_str(&format!(" root={}", t.root.text(Bare::Ratio)));
        }
        self.told(out, AnyId::Tuning(t.id))
    }

    /// ` tuning=NAME`, if the voice or group has a tuning of its own.
    fn own_tuning_text(&self, own: Option<TuningId>) -> String {
        own.and_then(|t| self.tuning_by_id(t))
            .map_or_else(String::new, |t| format!(" tuning={}", t.name))
    }

    fn clock_line(&self, t: TempoId, name: &str) -> Option<String> {
        let r = self.tempos.get(&t)?;
        let line = format!("clock {name} {}", clock_text(r.unit, r.interval));
        Some(self.told(line, AnyId::Tempo(t)))
    }

    /// Voices in the order `state` prints them: each group's members in
    /// order, then the voices outside groups.
    fn voices_in_order(&self) -> Vec<VoiceId> {
        let mut out: Vec<VoiceId> = Vec::new();
        for g in self.groups_in_order() {
            out.extend(&self.groups[&g].members);
        }
        out.extend(
            self.voices
                .values()
                .filter(|v| v.group.is_none())
                .map(|v| v.id),
        );
        out.retain(|v| !self.is_pending(AnyId::Voice(*v)));
        out
    }

    /// A buffer as `buffer NAME …`, with what is not at its default. A
    /// source of `out` is the default; `buffer_source_lines` says the rest.
    fn buffer_line(&self, b: &BufferRepr) -> String {
        let mut out = format!("buffer {}", b.name);
        match b.length {
            LenSpec::Secs(s) if (s - 30.0).abs() > f64::EPSILON => {
                out.push_str(&format!(" length={s}s"));
            }
            LenSpec::Ticks(t) => out.push_str(&format!(" length={t}b")),
            LenSpec::Secs(_) => {}
        }
        if b.looping {
            out.push_str(" loop=yes");
        }
        if b.live {
            out.push_str(" live=yes");
        }
        if b.bits != 32 {
            out.push_str(&format!(" bits={}", b.bits));
        }
        if let Some(to) = &b.to {
            out.push_str(&format!(" to=\"{}\"", to.written));
        }
        if let Some(c) = b.clock.and_then(|c| self.clock_name(c)) {
            out.push_str(&format!(" on {c}"));
        }
        let id = RecipeOf::Object(AnyId::Buffer(b.id));
        self.with_recipes(out, id, |name| name != "from")
    }

    /// `buffer NAME from=…` for each buffer that records a voice or a group.
    fn buffer_source_lines(&self) -> Vec<String> {
        self.buffers
            .values()
            .filter_map(|b| {
                let from = match b.source {
                    BufSource::Out => return None,
                    BufSource::Voice(v) => self.display_name(v)?,
                    BufSource::Group(g) => self.group_path(g)?,
                };
                let line = format!("buffer {} from={from}", b.name);
                let id = RecipeOf::Object(AnyId::Buffer(b.id));
                Some(self.with_recipes(line, id, |name| name == "from"))
            })
            .collect()
    }

    /// The images folder and the vis objects. One made from a folder that was
    /// the images folder before is found there again.
    fn vis_lines(&self) -> Vec<String> {
        let folder = |dir: &Path| format!("images from {}", quoted(&dir.to_string_lossy()));
        let mut lines = Vec::new();
        let mut dir: Option<&Path> = None;
        for v in self.vis_list() {
            if dir != Some(&v.dir) {
                dir = Some(&v.dir);
                lines.push(folder(&v.dir));
            }
            lines.push(self.vis_line(v));
            lines.extend(self.morph_line(v));
        }
        if let Some(now) = self.images_dir()
            && dir != Some(now)
        {
            lines.push(folder(now));
        }
        lines
    }

    fn vis_line(&self, v: &VisRepr) -> String {
        let mut out = format!("vis {} from {}", v.name, quoted(&v.source));
        if Some(v.tempo) != self.main_id()
            && let Some(c) = self.clock_name(v.tempo)
        {
            out.push_str(&format!(" on {c}"));
        }
        if v.period != DEFAULT_PERIOD {
            out.push_str(&format!(" in {}", v.period));
        }
        if v.mode == VisMode::Ascii {
            out.push_str(" mode=ascii");
        }
        if !v.color {
            out.push_str(" color=no");
        }
        self.with_recipes(out, RecipeOf::Vis(v.id), |name| !is_morph(name))
    }

    fn morph_line(&self, v: &VisRepr) -> Option<String> {
        let m = v.morph?;
        let mut out = format!("morph {} every={} over={}", v.name, m.every, m.over);
        let plain = descant_vis::morph::Morph::default();
        if m.look.curve != plain.curve {
            out.push_str(&format!(" curve={}", m.look.curve.name()));
        }
        if m.look.pattern != plain.pattern {
            out.push_str(&format!(" pattern={}", m.look.pattern.name()));
        }
        let d = m.look.disorder;
        for (name, share) in [
            ("scatter", d.scatter),
            ("stutter", d.stutter),
            ("glitch", d.glitch),
            ("scramble", d.scramble),
        ] {
            if share != 0.0 {
                out.push_str(&format!(" {name}={share}"));
            }
        }
        Some(self.with_recipes(out, RecipeOf::Vis(v.id), is_morph))
    }

    /// The mirror without the effects, waves and packets that a waiting line
    /// will make (REQ-163). The other kinds are left out where they are
    /// printed.
    fn without_unmade(&self) -> EngineState {
        let mut made = self.clone();
        for (&voice, v) in &mut made.voices {
            let owner = FxOwner::Voice(voice);
            v.fx.retain(|f| !self.is_pending(AnyId::Fx { owner, id: f.id }));
            v.waves
                .retain(|w| !self.is_pending(AnyId::Wave { voice, id: w.id }));
        }
        for (&group, g) in &mut made.groups {
            let owner = FxOwner::Group(group);
            g.fx.retain(|f| !self.is_pending(AnyId::Fx { owner, id: f.id }));
        }
        made.packets.retain(|p, _| !self.packet_pending(*p));
        made
    }

    // The mirror that a copy is made from.
    fn to_copy_from(&self) -> EngineState {
        if !self.staging {
            return self.without_unmade();
        }
        // what the lines before it make is there by then, and what they remove
        // isn't
        let mut es = self.clone();
        es.waiting.clear();
        es.stage_log.clear();
        for l in es.limbo.clone() {
            es.apply_removal(l.id);
        }
        es
    }

    // `stop kick.p` for each seq of `owner` that is off (`stop` or `pause`): the
    // lines of a seq don't say so
    fn silent_seq_lines(&self, owner: ProcOwner) -> Vec<String> {
        let procs = self.owner_procs(owner).into_iter().flatten();
        procs
            .filter_map(|(_, p)| self.procs.get(p))
            .filter(|r| !r.enabled && r.lfo.is_none() && r.env.is_none())
            .filter(|r| !self.is_pending(AnyId::Proc(r.id)) && !self.hidden(AnyId::Proc(r.id)))
            .filter_map(|r| Some(format!("stop {}", self.proc_path(r.id)?)))
            .collect()
    }

    /// The lines that make a voice like `v`, called the same, in no group. A
    /// line that starts with `#` says what can't be made again.
    pub(super) fn copy_lines(&self, v: VoiceId) -> Vec<String> {
        let mut es = self.to_copy_from();
        es.bare = Some(v);
        let mut lines: Vec<String> = es.voice_text(v).into_iter().collect();
        lines.extend(es.seqs_text(v));
        lines.extend(es.fx_bypass_lines(v));
        lines.extend(es.fx_key_lines(v));
        lines.extend(es.lfo_bypass_lines_of(v));
        lines.extend(es.voice_mute_line(v));
        lines.extend(es.silent_seq_lines(ProcOwner::Voice(v)));
        lines.extend(es.table_notes(v));
        lines
    }

    /// The lines that make a group like `g` at `place` (`chorus.drums`), the
    /// first of them the group itself. What is connected inside it is
    /// connected inside the new one.
    pub(super) fn copy_group_lines(&self, g: GroupId, place: &str) -> Vec<String> {
        let mut es = self.to_copy_from();
        es.copying = Some((g, place.to_string()));
        let there = |id| !es.is_pending(id);
        let mut groups = es.groups_in(g);
        groups.retain(|g| there(AnyId::Group(*g)));
        let mut voices = es.voices_in(g);
        voices.retain(|v| there(AnyId::Voice(*v)));
        let mut lines: Vec<String> = es.group_text(g).into_iter().collect();
        let all = groups.iter().map(|g| TempoTarget::Group(*g));
        let voices_too = voices.iter().map(|v| TempoTarget::Voice(*v));
        lines.extend(es.late_clocks(all.chain(voices_too)));
        for &v in &voices {
            lines.extend(es.seqs_text(v));
            lines.extend(es.fx_bypass_lines(v));
            lines.extend(es.fx_key_lines(v));
            lines.extend(es.lfo_bypass_lines_of(v));
            lines.extend(es.voice_mute_line(v));
            lines.extend(es.silent_seq_lines(ProcOwner::Voice(v)));
            lines.extend(es.table_notes(v));
        }
        for &g in &groups {
            lines.extend(es.group_extras(g));
            lines.extend(es.silent_seq_lines(ProcOwner::Group(g)));
            let muted = es.groups.get(&g).is_some_and(|r| r.muted);
            lines.extend(es.group_path(g).and_then(|name| mute_line(muted, &name)));
        }
        lines
    }

    fn state_all(&self) -> String {
        let mut lines: Vec<String> = Vec::new();
        for dir in &self.audio_dirs {
            lines.push(format!("audio from {}", quoted(&dir.to_string_lossy())));
        }

        // clocks: main when it isn't the default, then the others
        let mut clocks: Vec<(&String, &TempoId)> = self
            .context_names
            .iter()
            .filter(|(_, t)| !self.is_pending(AnyId::Tempo(**t)))
            .collect();
        clocks.sort_by_key(|(_, t)| **t);
        for (name, &t) in clocks {
            let is_default = name == MAIN
                && self
                    .tempos
                    .get(&t)
                    .is_some_and(|r| r.unit == TempoUnit::Bpm && r.interval == MAIN_BPM)
                && (self.recipes.of(RecipeOf::Object(AnyId::Tempo(t))))
                    .next()
                    .is_none();
            if !is_default && let Some(line) = self.clock_line(t, name) {
                lines.push(line);
            }
        }

        // tunings next: voices and groups name them
        let mut tunings: Vec<&TuningRepr> = self
            .tunings
            .values()
            .filter(|t| !self.is_pending(AnyId::Tuning(t.id)))
            .collect();
        tunings.sort_by_key(|t| t.id);
        lines.extend(tunings.into_iter().map(|t| self.tuning_line(t)));

        // tracks first: the voices read them
        lines.extend(self.track_lines());
        // buffers next, without a source (voices play them); what records a
        // voice or a group is restated once those exist
        lines.extend(self.buffers.values().map(|b| self.buffer_line(b)));

        // what a waiting line will make isn't there yet; what one will
        // remove still is
        let there = |id: AnyId| !self.is_pending(id);
        let groups = self.groups_in_order();
        for &g in &groups {
            if self.groups.get(&g).is_some_and(|r| r.parent.is_none()) {
                lines.extend(self.group_text(g));
            }
        }
        for v in self
            .voices
            .values()
            .filter(|v| v.group.is_none() && there(AnyId::Voice(v.id)))
        {
            lines.extend(self.voice_text(v.id));
        }
        let all = groups.iter().map(|g| TempoTarget::Group(*g));
        let voices = self.voices_in_order().into_iter().map(TempoTarget::Voice);
        lines.extend(self.late_clocks(all.chain(voices)));
        for v in self.voices_in_order() {
            lines.extend(self.seqs_text(v));
            lines.extend(self.table_notes(v));
            lines.extend(self.fx_bypass_lines(v));
            lines.extend(self.fx_key_lines(v));
            lines.extend(self.lfo_bypass_lines_of(v));
            lines.extend(self.voice_mute_line(v));
        }
        for &g in &groups {
            lines.extend(self.group_extras(g));
            lines.extend(
                self.groups
                    .get(&g)
                    .and_then(|r| mute_line(r.muted, &self.group_path(g)?)),
            );
        }
        lines.extend(self.buffer_source_lines());
        lines.extend(self.session_lines());
        lines.extend(self.vis_lines());

        if lines.is_empty() {
            return NOTHING.to_string();
        }
        lines.join("\n")
    }

    fn state_named(&self, named: Named, name: &str) -> String {
        let text = match named {
            Named::Clock(t) => self.clock_line(t, name),
            Named::Group(g) => {
                let mut parts: Vec<String> = self.group_text(g).into_iter().collect();
                let voices = self.voices_in(g);
                let mut groups = self.groups_in(g);
                groups.retain(|g| !self.is_pending(AnyId::Group(*g)));
                let all = groups.iter().map(|g| TempoTarget::Group(*g));
                let voices_too = voices.iter().map(|v| TempoTarget::Voice(*v));
                parts.extend(self.late_clocks(all.chain(voices_too)));
                parts.extend(voices.iter().filter_map(|&m| self.seqs_text(m)));
                for &g in &groups {
                    parts.extend(self.group_extras(g));
                }
                parts.extend(voices.iter().filter_map(|&m| self.voice_mute_line(m)));
                for r in groups.iter().filter_map(|g| self.groups.get(g)) {
                    let name = self.group_path(r.id).unwrap_or_default();
                    parts.extend(mute_line(r.muted, &name));
                }
                Some(parts.join("\n"))
            }
            Named::Voice(v) => {
                let mut parts: Vec<String> = self.voice_text(v).into_iter().collect();
                parts.extend(self.late_clocks([TempoTarget::Voice(v)]));
                parts.extend(self.seqs_text(v));
                parts.extend(self.fx_bypass_lines(v));
                parts.extend(self.fx_key_lines(v));
                parts.extend(self.lfo_bypass_lines_of(v));
                parts.extend(self.voice_mute_line(v));
                Some(parts.join("\n"))
            }
            Named::Lfo(p) | Named::Env(p) => self.procs.get(&p).and_then(|r| {
                let line = self.lfo_line(p).or_else(|| self.env_line(p))?;
                let (owner_name, text) = match r.owner {
                    ProcOwner::Voice(v) => (
                        self.display_name(v)?,
                        format!("{} {{ {line} }}", self.short_name(v)?),
                    ),
                    ProcOwner::Group(g) => {
                        let owner = self.group_path(g)?;
                        let text = format!("{owner} {{ {line} }}");
                        (owner, text)
                    }
                    ProcOwner::Session => return None,
                };
                let mut parts = vec![text];
                parts.extend(
                    self.lfo_bypass_lines(r.owner, &owner_name)
                        .into_iter()
                        .filter(|l| l.ends_with(&format!(".{}", r.name))),
                );
                Some(parts.join("\n"))
            }),
            Named::Fx {
                owner: FxOwner::Group(g),
                id,
                ..
            } => self.groups.get(&g).and_then(|owner| {
                let f = owner.fx.iter().find(|f| f.id == id)?;
                let name = self.group_path(g)?;
                let rnds = self.rnds_of(ProcOwner::Group(g));
                let mut parts = vec![format!(
                    "{} {{ {} }}",
                    name,
                    self.effect_line(FxOwner::Group(g), f, &rnds)
                )];
                parts.extend(
                    Self::bypass_lines(&name, &owner.fx)
                        .into_iter()
                        .filter(|l| l.ends_with(&format!(".{}", f.name))),
                );
                let f = std::slice::from_ref(f);
                parts.extend(self.key_lines(&name, FxOwner::Group(g), f));
                Some(parts.join("\n"))
            }),
            Named::Fx {
                owner: FxOwner::Voice(v),
                id,
                ..
            } => self.voices.get(&v).and_then(|owner| {
                let f = owner.fx.iter().find(|f| f.id == id)?;
                let rnds = self.rnds_of(ProcOwner::Voice(v));
                let mut parts = vec![format!(
                    "{} {{ {} }}",
                    self.short_name(v)?,
                    self.effect_line(FxOwner::Voice(v), f, &rnds)
                )];
                parts.extend(
                    self.fx_bypass_lines(v)
                        .into_iter()
                        .filter(|l| l.ends_with(&format!(".{}", f.name))),
                );
                if let Some(name) = self.display_name(v) {
                    let f = std::slice::from_ref(f);
                    parts.extend(self.key_lines(&name, FxOwner::Voice(v), f));
                }
                Some(parts.join("\n"))
            }),
            Named::Wave { voice, id } => self.voices.get(&voice).and_then(|owner| {
                let w = owner.waves.iter().find(|w| w.id == id)?;
                if table_gone(w) {
                    return Some(Self::table_note(&owner.name, w));
                }
                let mut parts = vec![format!(
                    "{} {{ {} }}",
                    self.short_name(voice)?,
                    self.wave_line(owner, w)
                )];
                parts.extend(
                    self.fx_bypass_lines(voice)
                        .into_iter()
                        .filter(|l| l.ends_with(&format!(".{}", w.name))),
                );
                Some(parts.join("\n"))
            }),
            Named::Seq(p) => self.procs.get(&p).and_then(|r| {
                // a seq in a packet is told as its packet
                if let Some(pk) = r.packet.and_then(|k| self.packets.get(&k)) {
                    return Some(self.packet_text(pk));
                }
                match r.owner {
                    ProcOwner::Voice(v) => {
                        let owner = self.short_name(v)?;
                        Some(format!("{owner} {{ {} }}", self.seq_text(p, None)?))
                    }
                    ProcOwner::Group(g) => {
                        let owner = self.group_path(g)?;
                        if self.plain_seq(p) {
                            let line = self.seq_text(p, None)?;
                            return Some(format!("{owner} {{ {line} }}"));
                        }
                        self.seq_text(p, Some(&owner))
                    }
                    ProcOwner::Session => self.seq_text(p, None),
                }
            }),
            Named::Packet(k) => self.packets.get(&k).map(|pk| self.packet_text(pk)),
            Named::Tuning(t) => self.tuning_by_id(t).map(|t| self.tuning_line(t)),
            Named::Vis(v) => self.vis_by_id(v).map(|v| {
                let morph = self.morph_line(v).map(|m| format!("\n{m}"));
                self.vis_line(v) + &morph.unwrap_or_default()
            }),
            Named::Buffer(b) => self.buffer_by_id(b).map(|r| {
                let mut parts = vec![self.buffer_line(r)];
                parts.extend(
                    self.buffer_source_lines()
                        .into_iter()
                        .filter(|l| l.starts_with(&format!("buffer {} ", r.name))),
                );
                parts.join("\n")
            }),
        };
        text.unwrap_or_default()
    }
}

impl EngineState {
    /// A packet by itself: by path when an owner holds it.
    fn packet_text(&self, pk: &PacketRepr) -> String {
        let owner = match pk.owner {
            ProcOwner::Voice(v) => self.short_name(v),
            ProcOwner::Group(g) => self.group_path(g),
            ProcOwner::Session => None,
        };
        self.packet_lines(pk, owner.as_deref()).join("\n")
    }
}

impl CmdProcessor {
    /// The session as a script; `path` (`drums`, `kick.beat`) limits it to
    /// one object.
    pub fn state(&self, path: Option<&str>) -> CmdResult<String> {
        let idents: Option<Vec<Ident>> = path.map(|p| {
            p.split('.')
                .map(|name| Ident {
                    name: name.to_string(),
                    span: Span::default(),
                })
                .collect()
        });
        self.state_text(idents.as_deref())
            .map_err(|e| CmdErr::Lang(vec![e]))
    }

    pub(super) fn state_text(&self, path: Option<&[Ident]>) -> Result<String, LangErr> {
        let es = &self.engine_state;
        let made = es.without_unmade();
        let text = match path {
            None => made.state_all(),
            Some(path) => {
                let name = path.last().map_or("", |i| i.name.as_str());
                let mut parts = Vec::new();
                for path in spread(es, path) {
                    parts.push(made.state_named(lookup(es, &path)?, name));
                }
                parts.join("\n")
            }
        };
        // the variables first: rolled ones, and those that recipes use
        let (mut lines, last) = self.vars.lines(&text, path.is_none());
        if lines.len() + last.len() == 0 || text != NOTHING {
            lines.push(text);
        }
        lines.extend(last);
        if path.is_none() {
            lines.extend(self.describe_timers());
        }
        Ok(lines.join("\n"))
    }
}

#[cfg(test)]
mod gain_text_tests {
    use super::{db_to_linear, gain_text};

    #[test]
    fn decibels_only_when_they_read_back_and_are_shorter() {
        let db = |d: f64| db_to_linear(d) as f32;
        assert_eq!(gain_text(db(-6.0)), "-6db");
        assert_eq!(gain_text(db(12.0)), "12db");
        assert_eq!(gain_text(db(-4.5)), "-4.5db");
        assert_eq!(gain_text(db(-6.25)), "-6.25db");
        // short linear values stay linear
        assert_eq!(gain_text(0.5), "0.5");
        assert_eq!(gain_text(1.0), "1");
        assert_eq!(gain_text(2.0), "2");
        assert_eq!(gain_text(0.0), "0");
        // no round decibel value gives it back: linear
        assert_eq!(gain_text(0.123_456_7), "0.1234567");
    }
}
