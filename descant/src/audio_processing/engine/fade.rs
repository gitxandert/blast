//! The fade after `cut` and `remove`: the last frame a voice or group mixed,
//! ramped to silence in 5 ms where it was mixed. Nothing keeps running, so
//! the object is free at once.

use crate::audio_processing::dsc_time::sample_rate;
use crate::audio_processing::engine::MAX_VOICE_CHANNELS;

/// How many frames a fade lasts: 5 ms.
pub(crate) fn fade_frames() -> u32 {
    let rate = match sample_rate::get() {
        0 => 48_000,
        n => n,
    };
    (rate / 200).max(1)
}

/// One destination's fade.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Fade {
    from: [f32; MAX_VOICE_CHANNELS],
    left: u32,
    total: u32,
}

impl Fade {
    pub(crate) fn active(&self) -> bool {
        self.left > 0
    }

    // the share of `from` that is left
    fn share(&self) -> f32 {
        self.left as f32 / self.total.max(1) as f32
    }

    /// Adds a frame to what is left of the fade, to ramp to 0 over `frames`.
    /// Silence adds nothing.
    pub(crate) fn add(&mut self, last: &[f32; MAX_VOICE_CHANNELS], frames: u32) {
        if last.iter().all(|x| *x == 0.0) {
            return;
        }
        let share = self.share();
        for (f, l) in self.from.iter_mut().zip(last) {
            *f = *f * share + l;
        }
        self.left = frames;
        self.total = frames;
    }

    /// Adds this frame of the fade to `dest`.
    pub(crate) fn mix(&mut self, dest: &mut [f32]) {
        if self.left == 0 {
            return;
        }
        self.left -= 1;
        let share = self.share();
        for (d, f) in dest.iter_mut().zip(self.from) {
            *d += f * share;
        }
        if self.left == 0 {
            self.from = [0.0; MAX_VOICE_CHANNELS];
        }
    }
}
