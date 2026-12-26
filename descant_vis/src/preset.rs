//! Presets: named settings of a morph's curve, pattern and disorders (and,
//! for `instant`, of `over`). Everything a preset sets stays editable.

use crate::{
    morph::{Curve, Disorder, Morph, Pattern},
    show::{Dur, Timing},
};

/// A named morph.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Preset {
    pub name: &'static str,
    pub morph: Morph,
    /// Sets `over` to 0: the new picture is there on the change.
    pub instant: bool,
}

const fn preset(name: &'static str, curve: Curve, pattern: Pattern, disorder: Disorder) -> Preset {
    Preset {
        name,
        morph: Morph {
            curve,
            pattern,
            disorder,
        },
        instant: false,
    }
}

const fn disorder(scatter: f32, stutter: f32, glitch: f32, scramble: f32) -> Disorder {
    Disorder {
        scatter,
        stutter,
        glitch,
        scramble,
    }
}

/// Every preset, in the order of the number keys (1 to 9, then 0).
pub const PRESETS: [Preset; 10] = [
    Preset {
        instant: true,
        ..preset("instant", Curve::Linear, Pattern::Fade, Disorder::NONE)
    },
    preset("gradual", Curve::Linear, Pattern::Fade, Disorder::NONE),
    preset("smooth", Curve::Ease, Pattern::Fade, Disorder::NONE),
    preset("log", Curve::Log, Pattern::Fade, Disorder::NONE),
    preset("exp", Curve::Exp, Pattern::Fade, Disorder::NONE),
    preset("wipe", Curve::Linear, Pattern::Wipe, Disorder::NONE),
    preset("dissolve", Curve::Linear, Pattern::Dissolve, Disorder::NONE),
    preset(
        "stutter",
        Curve::Linear,
        Pattern::Fade,
        disorder(0.0, 0.7, 0.0, 0.0),
    ),
    preset(
        "glitch",
        Curve::Ease,
        Pattern::Fade,
        disorder(0.3, 0.0, 0.8, 0.0),
    ),
    preset(
        "scramble",
        Curve::Linear,
        Pattern::Fade,
        disorder(0.5, 0.0, 0.0, 0.8),
    ),
];

/// The preset called `name`.
pub fn find(name: &str) -> Result<&'static Preset, String> {
    PRESETS.iter().find(|p| p.name == name).ok_or_else(|| {
        let names: Vec<&str> = PRESETS.iter().map(|p| p.name).collect();
        format!("unknown preset '{name}' ({})", names.join(", "))
    })
}

impl Preset {
    /// Sets `morph`, and `over` when the preset needs it: 0 for `instant`;
    /// back to a beat (at most `every`) for the others if it was 0.
    pub fn apply(&self, morph: &mut Morph, timing: &mut Timing) {
        *morph = self.morph;
        if self.instant {
            timing.over = Dur::Beats(0.0);
        } else if timing.over_beats() == 0.0 {
            timing.over = Dur::Beats(timing.every_beats().min(1.0));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_unique_and_found() {
        for p in &PRESETS {
            assert_eq!(find(p.name), Ok(p));
        }
        assert!(find("melt").unwrap_err().contains("instant, gradual"));
    }

    #[test]
    fn instant_sets_over_to_0_and_others_restore_it() {
        let mut morph = Morph::default();
        let mut timing = Timing::default();
        find("instant")
            .expect("instant")
            .apply(&mut morph, &mut timing);
        assert_eq!(timing.over_beats(), 0.0);
        find("wipe").expect("wipe").apply(&mut morph, &mut timing);
        assert_eq!(morph.pattern, Pattern::Wipe);
        assert_eq!(timing.over, Dur::Beats(1.0));
        // a set over stays
        timing.over = Dur::Beats(3.0);
        find("log").expect("log").apply(&mut morph, &mut timing);
        assert_eq!(timing.over, Dur::Beats(3.0));
    }

    #[test]
    fn restored_over_fits_a_short_every() {
        let mut morph = Morph::default();
        let mut timing = Timing {
            every: Dur::Beats(0.5),
            over: Dur::Beats(0.0),
            ..Timing::default()
        };
        find("smooth")
            .expect("smooth")
            .apply(&mut morph, &mut timing);
        assert_eq!(timing.over, Dur::Beats(0.5));
    }
}
