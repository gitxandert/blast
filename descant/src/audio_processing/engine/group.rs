//! Groups: Voices played and sequenced together. A grouped Voice stays in
//! the voice arena; its Group holds its ID.

use crate::audio_processing::commands::{GroupId, TempoId, TuningId, VoiceId};
use crate::audio_processing::engine::arena::Arena;
use crate::audio_processing::engine::fx::FxChain;
use crate::audio_processing::engine::glide::{Curve, Glide};
use crate::audio_processing::engine::mute::Mute;
use crate::audio_processing::engine::{MAX_VOICE_CHANNELS, ModOp};

/// A Group's transport, gain and tempo.
pub struct GroupState {
    pub active: bool,
    pub gain: f32,
    /// Its own tempo or a context's.
    pub tempo: TempoId,
    /// Changes whenever the gain is set or starts a glide (`thenif`
    /// compares it).
    pub generation: u32,
    /// The tuning its members play melo degrees in, if they have none of
    /// their own (TUNa).
    pub tuning: Option<TuningId>,
    // a gain glide in progress (`over`), ending exactly on its target
    glide: Glide,
}

impl GroupState {
    /// Sets the gain its members are scaled by. With `frames > 0` and the
    /// group playing, it glides there along `curve`; a group that isn't
    /// playing can't glide (nothing advances it), so it jumps. Returns the
    /// frames the glide really takes (0 if it jumped).
    pub fn set_gain(&mut self, gain: f32, frames: u32, curve: Curve) -> u32 {
        if !gain.is_finite() {
            return 0;
        }
        self.generation = self.generation.wrapping_add(1);
        if frames == 0 || !self.active {
            self.gain = gain;
            self.glide.stop();
            return 0;
        }
        self.glide.set(self.gain, gain, frames, curve);
        frames
    }

    /// Moves a gain glide one frame; a finished one lands exactly on target.
    pub fn advance(&mut self) {
        self.gain = self.glide.advance(self.gain);
    }
}

/// Voices that start, stop and are sequenced together.
pub struct Group {
    pub state: GroupState,
    /// The group it is in: its mix goes into that one's.
    pub(crate) parent: Option<GroupId>,
    /// How many groups are in it.
    pub(crate) inner: u32,
    /// In command-line order. Moved in from `GroupArgs` with capacity
    /// `Limits::group_members`, so it never grows here.
    pub members: Vec<VoiceId>,
    /// Effects on the group's mix.
    pub fx: FxChain,
    /// The buffers recording the group's bus (slots).
    pub(crate) taps: Vec<u32>,
    /// What it mixed into the output on the last frame, as a voice's `last`.
    pub(crate) last: [f32; MAX_VOICE_CHANNELS],
    pub(crate) mute: Mute,
    /// What an lfo adds to the gain on this frame (a group without members
    /// only; otherwise it moves the members' gains), and what it added on the
    /// last one that ran, for when it rings.
    pub(crate) gain_mod: f32,
    held_mod: f32,
    /// A member with a delay was removed since the last frame: a typed
    /// `remove GROUP` unloads its members first, and still fades.
    pub(crate) lost_line: bool,
    /// What the members that left since the last frame mixed on it: they go on
    /// outside, so the fade of a group that dissolves is without them.
    pub(crate) handed: [f32; MAX_VOICE_CHANNELS],
}

impl Group {
    pub(crate) fn new(tempo: TempoId, members: Vec<VoiceId>) -> Self {
        Self {
            state: GroupState {
                active: false,
                gain: 1.0,
                tempo,
                generation: 0,
                tuning: None,
                glide: Glide::IDLE,
            },
            parent: None,
            inner: 0,
            members,
            fx: FxChain::new(),
            taps: Vec::new(),
            last: [0.0; MAX_VOICE_CHANNELS],
            mute: Mute::OFF,
            gain_mod: 0.0,
            held_mod: 0.0,
            lost_line: false,
            handed: [0.0; MAX_VOICE_CHANNELS],
        }
    }

    /// Whether nothing is in it, so that it only plays what is sent to it.
    pub(crate) fn is_empty(&self) -> bool {
        self.members.is_empty() && self.inner == 0
    }

    /// What this frame of its mix is scaled by (`running`: it plays).
    pub(crate) fn frame_gain(&mut self, running: bool) -> f32 {
        if running {
            self.held_mod = std::mem::take(&mut self.gain_mod);
        }
        let gain = match self.held_mod {
            0.0 => self.state.gain,
            add => (self.state.gain + add).clamp(0.0, 8.0),
        };
        gain * self.mute.level()
    }

    /// Adds this frame's modulation to one parameter of one of the group's
    /// effects.
    pub fn modulate_fx(&mut self, id: u16, param: u8, op: ModOp) {
        self.fx.modulate(id, param, op);
    }
}

/// `g`, the group it is in, the one that is in, and so on.
pub(crate) fn outward(
    groups: &Arena<Group>,
    g: Option<GroupId>,
) -> impl Iterator<Item = (GroupId, &Group)> {
    let at = |g: Option<GroupId>| g.and_then(|g| Some((g, groups.get(g.index())?)));
    std::iter::successors(at(g), move |(_, group)| at(group.parent))
}

/// Whether `inner` is `outer`, or in it at any depth.
pub(crate) fn within(groups: &Arena<Group>, inner: Option<GroupId>, outer: GroupId) -> bool {
    outward(groups, inner).any(|(g, _)| g == outer)
}

/// `g` and every group in it, at any depth.
pub(crate) fn inward(groups: &Arena<Group>, g: GroupId) -> impl Iterator<Item = &Group> {
    let own = groups.get(g.index());
    let inside = (groups.iter())
        .filter(move |(i, x)| *i != g.index() && within(groups, x.parent, g))
        .map(|(_, x)| x);
    // most groups have none in them
    own.into_iter()
        .chain(inside.take(own.map_or(0, |o| match o.inner {
            0 => 0,
            _ => usize::MAX,
        })))
}

/// The voices of `g`, at any depth.
pub(crate) fn voices_in(groups: &Arena<Group>, g: GroupId) -> impl Iterator<Item = VoiceId> {
    inward(groups, g).flat_map(|x| x.members.iter().copied())
}
