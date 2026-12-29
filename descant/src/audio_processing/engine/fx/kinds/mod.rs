//! The effects, and the registry that makes each one a single file.
//!
//! # Adding an effect
//!
//! 1. Write `kinds/NAME.rs`: a `Copy` struct that holds the effect's memory,
//!    and `impl Effect for NAME` with its `SPEC` (the language word, the
//!    article, the doc, the settings and their types) and its `run`.
//! 2. Add `mod NAME;` below and one line to `fx_kinds!`: `Name => name::Name,`.
//!
//! That is all. The schema, `help`, the card, completion, `state`, LFO and
//! envelope targets, lowering and the engine's dispatch read the registry.
//! `thru.rs` (test only) is the proof: it is a whole effect and nothing outside
//! its file and its macro line knows about it.
//!
//! A setting's range is its `SettingType` bounds, its default is the
//! `default` string, and its parameter index is its position among the
//! settings that are not `type` or a reference. Every effect ends with
//! `FX_MIX` and `FX_GAIN`; the chain applies them, so `run` only produces the
//! wet frame.
//!
//! A *reference* is a setting that is not a parameter: it names an object
//! (`comp`'s `sidechain=`) or picks a word (`tap=`). It has no glide, is not
//! an lfo or env target, and is held by the engine slot as a `KeyRef`. An
//! effect lists them right after `type` and says how many (`with_refs`).

use crate::audio_processing::commands::lang::ast::Kind;
use crate::audio_processing::commands::lang::schema::{
    BlockUse, KindSchema, Positional, Req, SettingSpec, SettingType,
};

pub(super) mod biquad;
mod comp;
mod crush;
mod delay;
mod drive;
mod filter;
mod loud;
mod reverb;
pub(crate) mod send;
#[cfg(test)]
mod thru;

use super::FX_PARAMS;
pub use super::FxCtx;

/// One effect: its memory and what it does to a frame.
pub trait Effect: Copy + std::fmt::Debug {
    /// The language word, article, doc, settings and types.
    const SPEC: &'static FxSpec;
    /// Fresh memory (a `start`, a retype, a voice that starts over).
    fn new() -> Self;
    /// Turns the dry frame into the wet frame in place. `p` holds the
    /// effective value of each of this effect's own settings, in the order
    /// written (mix and gain are not in it: the chain applies them).
    /// `variant` is the position of the `type=` word in `SPEC.types`. `ctx`
    /// has the sample rate and the keys of the other objects.
    fn run(&mut self, variant: u8, p: &[f32], frame: &mut [f32], ctx: &FxCtx);
    /// `run` for an effect with long memory: `line` is what `SPEC.memory`
    /// asked for, or empty before it has arrived.
    fn run_line(
        &mut self,
        variant: u8,
        p: &[f32],
        frame: &mut [f32],
        ctx: &FxCtx,
        _line: &mut [f32],
    ) {
        self.run(variant, p, frame, ctx);
    }
    /// The owner starts (again) over a memory that still rings.
    fn restart(&mut self) {}
    /// Whether the long memory still holds something audible.
    fn ringing(&self) -> bool {
        false
    }
}

/// The long memory an effect needs.
#[derive(Clone, Copy)]
pub struct FxMemory {
    /// How many samples a line of `length_ms` takes at `sr` frames a second.
    pub samples: fn(length_ms: f32, sr: f32, channels: usize) -> usize,
    /// The setting that is the length, in ms; none for an effect that always
    /// needs the same (`samples` gets 0).
    pub length: Option<&'static str>,
}

/// What the language and the engine know about an effect.
pub struct FxSpec {
    pub word: &'static str,
    pub article: &'static str,
    pub doc: &'static str,
    /// `type=` words, the first is the default; empty if the effect has none.
    pub types: &'static [&'static str],
    /// Every setting, in schema order: `type` first if `types` isn't empty,
    /// then the `refs` references, then the effect's own, then `FX_MIX` and
    /// `FX_GAIN`.
    pub settings: &'static [SettingSpec],
    /// How many settings after `type` are references, not parameters.
    pub refs: u8,
    /// Settings whose modulation moves in octaves (filter: `cutoff`).
    pub octaves: &'static [&'static str],
    /// Settings after `type` that are neither parameters nor references: a
    /// choice the slot holds as a flag (a delay's `pingpong`).
    pub flags: u8,
    /// The line the effect needs, if any.
    pub memory: Option<FxMemory>,
    /// Without `mix` and `gain`: it leaves the frame alone (`send`).
    pub bare: bool,
    pub schema: KindSchema,
}

impl FxSpec {
    pub const fn new(
        ty: FxType,
        word: &'static str,
        article: &'static str,
        doc: &'static str,
        types: &'static [&'static str],
        settings: &'static [SettingSpec],
        octaves: &'static [&'static str],
    ) -> Self {
        Self {
            word,
            article,
            doc,
            types,
            settings,
            refs: 0,
            octaves,
            flags: 0,
            memory: None,
            bare: false,
            schema: KindSchema {
                kind: Kind::Fx(ty),
                doc,
                from: Req::No,
                on: Req::No,
                period: Req::No,
                positional: Positional::No,
                settings,
                block: BlockUse::No,
                pipe: false,
                built: None,
                update_built: None,
            },
        }
    }

    /// The same spec, with `n` flags.
    pub const fn with_flags(mut self, n: u8) -> Self {
        self.flags = n;
        self
    }

    /// The same spec, with long memory.
    pub const fn with_memory(mut self, memory: FxMemory) -> Self {
        self.memory = Some(memory);
        self
    }

    /// The same spec, that can be made `from` a sound.
    pub const fn with_from(mut self) -> Self {
        self.schema.from = Req::Optional;
        self
    }

    /// The same spec, without `mix` and `gain`.
    pub const fn bare(mut self) -> Self {
        self.bare = true;
        self
    }

    /// The same spec, with `n` references right after `type`.
    pub const fn with_refs(mut self, n: u8) -> Self {
        self.refs = n;
        self
    }
}

/// Generates `FxType`, `spec`, `FxMem` from the list of effects.
macro_rules! fx_kinds {
    ($($(#[$m:meta])* $v:ident => $t:path),* $(,)?) => {
        /// An effect, by registry entry.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum FxType {
            $($(#[$m])* $v),*
        }

        impl FxType {
            /// Every effect, in the order `help` lists them.
            pub const ALL: &'static [FxType] = &[$($(#[$m])* FxType::$v),*];
        }

        /// The declaration of an effect.
        pub fn spec(ty: FxType) -> &'static FxSpec {
            match ty {
                $($(#[$m])* FxType::$v => <$t as Effect>::SPEC),*
            }
        }

        /// What an effect remembers between frames. Every effect is held
        /// inline (a `Box` would allocate on the audio thread), so the
        /// biggest one (`loud`) sets the size of the rest.
        #[derive(Clone, Copy, Debug)]
        #[allow(clippy::large_enum_variant)]
        pub enum FxMem {
            $($(#[$m])* $v($t)),*
        }

        impl FxMem {
            /// Fresh memory for `ty`.
            pub fn new(ty: FxType) -> Self {
                match ty {
                    $($(#[$m])* FxType::$v => FxMem::$v(<$t as Effect>::new())),*
                }
            }

            /// Runs the effect: dry frame in, wet frame out.
            pub fn run(&mut self, variant: u8, p: &[f32], frame: &mut [f32], ctx: &FxCtx) {
                match self {
                    $($(#[$m])* FxMem::$v(e) => e.run(variant, p, frame, ctx)),*
                }
            }

            /// `run`, with the effect's line.
            pub fn run_line(
                &mut self,
                variant: u8,
                p: &[f32],
                frame: &mut [f32],
                ctx: &FxCtx,
                line: &mut [f32],
            ) {
                match self {
                    $($(#[$m])* FxMem::$v(e) => e.run_line(variant, p, frame, ctx, line)),*
                }
            }

            /// The owner starts over a memory that still rings.
            pub fn restart(&mut self) {
                match self {
                    $($(#[$m])* FxMem::$v(e) => e.restart()),*
                }
            }

            /// Whether the long memory still holds something audible.
            pub fn ringing(&self) -> bool {
                match self {
                    $($(#[$m])* FxMem::$v(e) => e.ringing()),*
                }
            }
        }
    };
}

fx_kinds! {
    Filter => filter::Filter,
    Drive => drive::Drive,
    Crush => crush::Crush,
    Loud => loud::Loud,
    Comp => comp::Comp,
    Delay => delay::Delay,
    Reverb => reverb::Reverb,
    Send => send::Send,
    #[cfg(test)]
    Thru => thru::Thru,
}

/// The settings that become parameters: everything but `type`, the
/// references and the flags. The last two are mix and gain, but for a bare
/// effect.
pub fn own_settings(ty: FxType) -> &'static [SettingSpec] {
    let s = spec(ty);
    let skip = usize::from(!s.types.is_empty()) + usize::from(s.refs) + usize::from(s.flags);
    &s.settings[skip..]
}

/// The reference settings (not parameters), in written order.
pub fn ref_settings(ty: FxType) -> &'static [SettingSpec] {
    let s = spec(ty);
    let from = usize::from(!s.types.is_empty());
    &s.settings[from..from + usize::from(s.refs)]
}

/// How many parameters are the effect's own (before mix and gain).
pub fn own_count(ty: FxType) -> usize {
    own_settings(ty).len() - if spec(ty).bare { 0 } else { 2 }
}

/// The parameter a setting writes (its index among the settings that aren't
/// `type`), or `None` if the effect has no such setting.
pub fn param_of(ty: FxType, setting: &str) -> Option<usize> {
    own_settings(ty).iter().position(|s| s.name == setting)
}

/// The inclusive range a setting is clamped to.
pub fn range_of(s: &SettingSpec) -> (f32, f32) {
    match s.ty {
        SettingType::Number { min, max } => (min as f32, max as f32),
        SettingType::Int { min, max } => (min as f32, max as f32),
        _ => (0.0, 1.0),
    }
}

/// What a new effect's parameters start at (unused slots are 0). Parses the
/// `default` strings, so it belongs on the command thread.
pub fn defaults(ty: FxType) -> [f32; FX_PARAMS] {
    let mut out = [0.0; FX_PARAMS];
    for (o, s) in out.iter_mut().zip(own_settings(ty)) {
        // a default in beats is written `0.75b`
        *o = s.default.trim_end_matches('b').parse().unwrap_or(0.0);
    }
    out
}

/// Where an effect word lexes: the registry entry with that `word`.
pub fn from_word(word: &str) -> Option<FxType> {
    FxType::ALL.iter().copied().find(|t| spec(*t).word == word)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_processing::commands::lang::lexer::{KEYWORDS, Tok, lex};

    #[test]
    fn every_effect_spec_is_consistent() {
        for &ty in FxType::ALL {
            let s = spec(ty);
            let own = own_settings(ty);
            assert!(own.len() <= FX_PARAMS, "{}: too many settings", s.word);
            let n = s.settings.len();
            if !s.bare {
                assert_eq!(s.settings[n - 2].name, "mix", "{}", s.word);
                assert_eq!(s.settings[n - 1].name, "gain", "{}", s.word);
            }
            assert_eq!(
                !s.types.is_empty(),
                s.settings[0].name == "type",
                "{}: types iff the first setting is type",
                s.word
            );
            assert!(
                s.settings[1..].iter().all(|x| x.name != "type"),
                "{}: type is first",
                s.word
            );
            if let Some(SettingType::Word(words)) = s.settings.first().map(|x| x.ty)
                && !s.types.is_empty()
            {
                assert_eq!(words, s.types, "{}: type words", s.word);
            }
            // references: words (a name, or a choice whose first word is the
            // default), never parameters, and their defaults aren't numbers
            for x in ref_settings(ty) {
                let SettingType::Word(words) = x.ty else {
                    panic!("{}.{}: a reference is a word", s.word, x.name);
                };
                match words.first() {
                    None => assert_eq!(x.default, "none", "{}.{}", s.word, x.name),
                    Some(first) => assert_eq!(x.default, *first, "{}.{}", s.word, x.name),
                }
                assert!(
                    !x.glides,
                    "{}.{}: a reference doesn't glide",
                    s.word, x.name
                );
                assert_eq!(param_of(ty, x.name), None, "{}.{}", s.word, x.name);
            }
            for (i, x) in own.iter().enumerate() {
                let (lo, hi) = range_of(x);
                // a time may be in beats (`0.75b`): the range is of the
                // other unit
                let beats = x.default.strip_suffix('b');
                let d: f32 = beats
                    .unwrap_or(x.default)
                    .parse()
                    .unwrap_or_else(|_| panic!("{}.{}: default parses", s.word, x.name));
                assert!(
                    if beats.is_some() {
                        d > 0.0
                    } else {
                        (lo..=hi).contains(&d)
                    },
                    "{}.{}: default in range",
                    s.word,
                    x.name
                );
                assert_eq!(param_of(ty, x.name), Some(i));
            }
            for o in s.octaves {
                assert!(own.iter().any(|x| x.name == *o), "{}: octave {o}", s.word);
            }
            assert_eq!(s.schema.kind, Kind::Fx(ty));
        }
    }

    #[test]
    fn effect_words_are_keywords() {
        for &ty in FxType::ALL {
            let w = spec(ty).word;
            assert_eq!(from_word(w), Some(ty));
            assert_eq!(lex(w).tokens[0].kind, Tok::Kind(Kind::Fx(ty)), "{w} lexes");
            assert!(KEYWORDS.iter().all(|(k, _)| *k != w), "{w} is a keyword");
            assert_eq!(
                FxType::ALL.iter().filter(|t| spec(**t).word == w).count(),
                1,
                "{w} is in another spec"
            );
        }
    }
}
