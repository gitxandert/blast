//! `mute`: a voice or group that goes on, silently. It fades out and in over
//! 5 ms.

use crate::audio_processing::engine::fade::fade_frames;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Mute {
    on: bool,
    // the share that is heard
    now: f32,
}

impl Mute {
    pub(crate) const OFF: Self = Self {
        on: false,
        now: 1.0,
    };

    /// Mutes or unmutes, at once if nothing is `heard`.
    pub(crate) fn set(&mut self, on: bool, heard: bool) {
        self.on = on;
        if !heard {
            self.now = self.goal();
        }
    }

    fn goal(&self) -> f32 {
        f32::from(u8::from(!self.on))
    }

    /// There at once: a note that starts now is all that sounds.
    pub(crate) fn land(&mut self) {
        self.now = self.goal();
    }

    pub(crate) fn on(&self) -> bool {
        self.on
    }

    /// Whether it is fading.
    pub(crate) fn moving(&self) -> bool {
        self.now != self.goal()
    }

    /// What to scale the output by.
    pub(crate) fn level(&self) -> f32 {
        self.now
    }

    /// Whether it does anything to the output.
    pub(crate) fn active(&self) -> bool {
        self.now != 1.0
    }

    /// One frame on.
    pub(crate) fn advance(&mut self) {
        if self.moving() {
            let step = 1.0 / fade_frames() as f32;
            self.now = match self.on {
                true => (self.now - step).max(0.0),
                false => (self.now + step).min(1.0),
            };
        }
    }
}
