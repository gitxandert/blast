//! `send`: a copy of the voice into a group's bus, times `level`.
//!
//! It is an entry of the voice's chain, so it is named, edited, glided,
//! modulated, scheduled and removed as an effect is, but it does nothing to
//! what passes through the chain. The chain works out its level on each frame
//! it runs; the render loop then adds the voice, as it was before or after
//! the whole chain, to the bus of the group (`FxChain::sends`).

use super::{Effect, FxCtx, FxSpec, FxType};
use crate::audio_processing::commands::lang::schema::{SettingSpec, SettingType, setting};

const SETTINGS: &[SettingSpec] = &[
    setting(
        "to",
        't',
        SettingType::Word(&[]),
        "none",
        "the group it goes to, or none. A group with no members is a return: the first send starts it. Not a number: it doesn't glide",
        None,
    ),
    setting(
        "pre",
        'p',
        SettingType::Word(&["no", "yes"]),
        "no",
        "yes = the voice before its effects (after its gain and pan); no = after them all, wherever the send is written",
        None,
    ),
    setting(
        "level",
        'l',
        SettingType::Number { min: 0.0, max: 8.0 },
        // -6 dB
        "0.5011872",
        "how much of the voice goes there, linear or in decibels (-6db). A sudden change up is heard at once, one down takes 5 ms or until the next note",
        None,
    )
    .glides()
    .db(),
];

/// How long a sudden drop takes.
const DROP_S: f32 = 0.005;

#[derive(Clone, Copy, Debug)]
pub struct Send {
    // the level it sends at now; none before its first frame
    level: Option<f32>,
    // while it drops: how much each frame
    step: f32,
}

impl Send {
    pub(crate) fn level(&self) -> f32 {
        self.level.unwrap_or(0.0)
    }
}

impl Effect for Send {
    const SPEC: &'static FxSpec = &FxSpec::new(
        FxType::Send,
        "send",
        "a send",
        "sends a copy of the voice to a group, so that several voices share its effects",
        &[],
        SETTINGS,
        &[],
    )
    .with_refs(2)
    .bare();

    fn new() -> Self {
        Send {
            level: None,
            step: 0.0,
        }
    }

    // up at once, so that a note thrown in keeps its attack; down slowly
    // enough not to click
    fn run(&mut self, _variant: u8, p: &[f32], _frame: &mut [f32], ctx: &FxCtx) {
        let to = p.first().copied().unwrap_or(0.0);
        let now = self.level.unwrap_or(to);
        if to < now {
            self.step = self.step.max((now - to) / (DROP_S * ctx.sr).max(1.0));
            self.level = Some(to.max(now - self.step));
        } else {
            self.level = Some(to);
        }
        if self.level == Some(to) {
            self.step = 0.0;
        }
    }
}
