//! dsc vis: pictures drawn in the terminal as ASCII or half-block pixels,
//! changing on the beats of a clock.
//!
//! A frame is a function of a beat position: [`stage::Stage::draw`] takes a
//! beat (from [`clock::Clock`] in [`player`], `dsc vis`, or from a session's
//! clock) and draws that moment. Nothing carries over from one frame to the
//! next, so pausing, rewinding and tempo changes need no special handling,
//! and every random-looking effect comes from stateless noise ([`noise`]).

#![forbid(unsafe_code)]

/// `ALL`, `name`, `step`, `Display` and `FromStr` for a fieldless enum whose
/// values have one-word names.
macro_rules! named {
    ($ty:ident, $what:literal, { $($variant:ident => $name:literal),+ $(,)? }) => {
        impl $ty {
            /// Every value, in the order keys step through them.
            pub const ALL: &'static [$ty] = &[$($ty::$variant),+];

            /// The name the command line takes.
            pub fn name(self) -> &'static str {
                match self {
                    $($ty::$variant => $name),+
                }
            }

            /// The value `by` places on in [`Self::ALL`], wrapping around.
            pub fn step(self, by: isize) -> Self {
                let all = Self::ALL;
                let at = all.iter().position(|&v| v == self).unwrap_or(0) as isize;
                all[(at + by).rem_euclid(all.len() as isize) as usize]
            }
        }

        impl std::fmt::Display for $ty {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.name())
            }
        }

        impl std::str::FromStr for $ty {
            type Err = String;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                Self::ALL.iter().copied().find(|v| v.name() == s).ok_or_else(|| {
                    let names: Vec<&str> = Self::ALL.iter().map(|v| v.name()).collect();
                    format!("unknown {} '{s}' ({})", $what, names.join(", "))
                })
            }
        }
    };
}

pub mod clock;
pub mod morph;
pub mod noise;
pub mod picture;
pub mod pixels;
pub mod player;
pub mod preset;
pub mod render;
pub mod show;
pub mod stage;
