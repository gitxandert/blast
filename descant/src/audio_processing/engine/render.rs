//! The per-frame mix (README §3.4).

use crate::audio_processing::commands::{GroupId, ProcOwner, TempoOwner};
use crate::audio_processing::dsc_time::dsc_time::clock;
use crate::audio_processing::dsc_time::sample_rate;
use crate::audio_processing::engine::arena::Arena;
use crate::audio_processing::engine::buffer::{BufSource, BufferSlot};
use crate::audio_processing::engine::fx::{FxChain, FxCtx};
use crate::audio_processing::engine::group::{inward, outward, voices_in};
use crate::audio_processing::engine::shift::ColdBudget;
use crate::audio_processing::engine::{
    Conductor, Event, Garbage, Group, MAX_VOICE_CHANNELS, group_running, retire_into,
    voice_is_running, voice_running,
};

// a voice in a group that is being unmuted has gone quiet below this
const QUIET: f32 = 1e-3;

// where a playing voice mixes: a grouped one into its group's bus (the
// group's chain and gain come after all its members)
fn mix_of<'a>(
    group: Option<GroupId>,
    bus: &'a mut [f32],
    frame: &'a mut [f32],
    width: usize,
) -> &'a mut [f32] {
    match group {
        Some(g) => &mut bus[g.index() * width..(g.index() + 1) * width],
        None => frame,
    }
}

fn loud(frame: &[f32]) -> bool {
    frame.iter().any(|x| x.abs() > QUIET)
}

// how much of its members' sends a group lets through, with those around it
fn group_mute(groups: &Arena<Group>, group: Option<GroupId>) -> f32 {
    outward(groups, group).fold(1.0, |level, (_, g)| level * g.mute.level())
}

// writes one frame to the buffer in `slot`, if it is recording; a take that
// the frame filled is reported
fn tap(
    buffers: &mut [Option<BufferSlot>],
    (events, garbage, parked, leaked): (
        &mut rtrb::Producer<Event>,
        &mut rtrb::Producer<Garbage>,
        &mut Vec<Garbage>,
        &mut u32,
    ),
    slot: u32,
    frame: &[f32],
) {
    if let Some(Some(buffer)) = buffers.get_mut(slot as usize)
        && let Some(frames) = buffer.push(frame)
    {
        // a full queue means the REPL isn't reading; losing a notice is fine
        let take = buffer.take_no();
        let _ = events.push(Event::BufferEnded { slot, take, frames });
        // a take with `to=` hands its copy back
        if let Some((ticket, data, saved)) = buffer.take_save() {
            retire_into(
                garbage,
                parked,
                leaked,
                Garbage::BufferSave {
                    slot,
                    ticket,
                    data,
                    frames: saved,
                },
            );
        }
    }
}

// the mean of a frame's channels: a voice's or group's key
fn mean(frame: &[f32]) -> f32 {
    frame.iter().sum::<f32>() / frame.len().max(1) as f32
}

// `dest - before`: what was just added to it
fn added(dest: &[f32], before: &[f32; MAX_VOICE_CHANNELS]) -> [f32; MAX_VOICE_CHANNELS] {
    let mut out = [0.0; MAX_VOICE_CHANNELS];
    for ((o, d), b) in out.iter_mut().zip(dest).zip(before) {
        *o = d - b;
    }
    out
}

// adds a voice's frame, before (`pre`) or after its effects, to the bus of
// every group it sends to that runs (whose bus was cleared for this frame)
fn send(
    bus: &mut [f32],
    groups: &Arena<Group>,
    fx: &FxChain,
    (pre, post): (&[f32], &[f32]),
    heard: f32,
) {
    let width = post.len();
    for s in fx.sends() {
        let level = s.level * heard;
        if level == 0.0 || !group_running(groups, GroupId(s.group as u32)) {
            continue;
        }
        let from = if s.pre { pre } else { post };
        let to = &mut bus[s.group * width..(s.group + 1) * width];
        for (o, x) in to.iter_mut().zip(from) {
            *o += level * x;
        }
    }
}

// a frame of a muted voice, or of one that is fading out or in
fn scale(frame: &mut [f32], by: f32) {
    for s in frame {
        *s *= by;
    }
}

// the first channels of a frame
fn head(frame: &[f32]) -> [f32; MAX_VOICE_CHANNELS] {
    let mut out = [0.0; MAX_VOICE_CHANNELS];
    for (o, s) in out.iter_mut().zip(frame) {
        *o = *s;
    }
    out
}

// `tap` over the fields it needs, so the render loop can call it while
// other arenas are borrowed
macro_rules! tap {
    ($s:ident, $slot:expr, $frame:expr) => {
        tap(
            &mut $s.buffers,
            (
                &mut $s.events,
                &mut $s.garbage,
                &mut $s.parked,
                &mut $s.leaked,
            ),
            $slot,
            $frame,
        )
    };
}

impl Conductor {
    /// Renders `out.len() / channels` interleaved frames, unclamped,
    /// full scale ±1.0. Never allocates or frees. Retries parked garbage
    /// first, and reports leaked garbage at the end.
    ///
    /// Every frame runs, in order: (1) every scheduled line that is due,
    /// (2) every process whose owner is playing, (3) every tempo whose
    /// owner is playing (contexts always), (4) the pending shifter hits of every
    /// playing voice, then its mix, (5) their `advance`, (6) the clock.
    pub fn render(&mut self, out: &mut [f32], channels: usize) {
        self.flush_parked();
        if channels == 0 {
            self.report_leaks();
            return;
        }

        // the bus and the scratch frame are sized by `out_channels`; slice
        // by that, whatever `channels` says, so a mismatch can't index past
        // either (the mixes below zip)
        let width = self.out_channels;
        // fresh shifter seeks this callback may start (REQ-099 section 4)
        let mut budget = ColdBudget::for_callback(out.len() / channels);
        let sr = match sample_rate::get() {
            0 => 48_000.0,
            n => n as f32,
        };
        // keys: voices, then groups; the pre keys start `half` later
        let voice_slots = self.limits.voices as usize;
        let half = self.keys.len() / 2;
        let mut frames = out.chunks_exact_mut(channels);
        for frame in &mut frames {
            frame.fill(0.0);
            self.retune();
            // before the seqs, so one started (or edited) on a beat plays the
            // step on that beat, and before the tempos tick, so a scheduled
            // `start` sounds on the frame it is due
            self.fire_due();
            self.halt_if_ended();
            self.run_processes();
            self.tick_tempos();

            // each running group's bus starts silent
            for (i, _) in self.groups.iter() {
                if group_running(&self.groups, GroupId(i as u32)) {
                    self.bus[i * width..(i + 1) * width].fill(0.0);
                    self.bus_at[i] = self.frame + 1;
                }
            }

            // a voice or group that doesn't render this frame is a silent key
            // next frame; nothing keyed, no key work
            if self.any_key {
                self.keys_next.fill(0.0);
            }
            let ctx = FxCtx::new(sr, &self.keys, voice_slots);

            // a group unmuted on a beat: the notes on it are heard (and sent)
            // whole, if nothing else sounds in it that would jump
            for i in 0..self.groups.capacity() {
                let Some(group) = self.groups.get(i) else {
                    continue;
                };
                if !group.mute.moving() || group.mute.on() {
                    continue;
                }
                let g = GroupId(i as u32);
                if inward(&self.groups, g).any(|x| x.fx.rings()) {
                    continue;
                }
                let (mut fresh, mut carries) = (false, false);
                for m in voices_in(&self.groups, g) {
                    let Some(voice) = self.voices.get(m.index()) else {
                        continue;
                    };
                    let running = voice_is_running(voice, &self.groups);
                    if running && voice.has_new_note() {
                        fresh = true;
                        carries |= voice.overlaps();
                    } else {
                        carries |=
                            !running && voice.fx.rings() || voice.hidden || loud(&voice.last);
                    }
                }
                if fresh
                    && !carries
                    && let Some(group) = self.groups.get_mut(i)
                {
                    group.mute.land();
                }
            }

            for (i, voice) in self.voices.iter_mut() {
                if !voice_is_running(voice, &self.groups) {
                    // stopped, but its echoes ring: the chain runs on over
                    // silence, and mixes where the voice did
                    if voice.fx.rings() {
                        self.fx_scratch.fill(0.0);
                        let ctx = ctx.at_beat(
                            self.tempos
                                .get(voice.state.tempo.index())
                                .map(|t| t.state.interval),
                        );
                        voice.fx.ring(&mut self.fx_scratch, &ctx);
                        let heard = voice.mute.level() * group_mute(&self.groups, voice.group);
                        send(
                            &mut self.bus,
                            &self.groups,
                            &voice.fx,
                            (&[], &self.fx_scratch),
                            heard,
                        );
                        if voice.mute.active() {
                            scale(&mut self.fx_scratch, voice.mute.level());
                        }
                        let dest: &mut [f32] = match voice.group {
                            Some(g) => {
                                let i = g.index();
                                let bus = &mut self.bus[i * width..(i + 1) * width];
                                // a group that isn't running clears its bus
                                // when a member first needs it
                                if self.bus_at[i] != self.frame + 1 {
                                    bus.fill(0.0);
                                    self.bus_at[i] = self.frame + 1;
                                }
                                bus
                            }
                            None => &mut *frame,
                        };
                        for (o, s) in dest.iter_mut().zip(&self.fx_scratch) {
                            *o += s;
                        }
                        voice.last = head(&self.fx_scratch);
                        if self.any_key && self.is_key[i] {
                            self.keys_next[i] = mean(&self.fx_scratch);
                        }
                        for &slot in &voice.taps {
                            tap!(self, slot, &self.fx_scratch);
                        }
                        continue;
                    }
                    voice.last = [0.0; MAX_VOICE_CHANNELS];
                    voice.hidden = false;
                    // a buffer recording a voice that isn't playing records
                    // the silence: time passes in the take
                    if !voice.taps.is_empty() {
                        self.fx_scratch.fill(0.0);
                        for &slot in &voice.taps {
                            tap!(self, slot, &self.fx_scratch);
                        }
                    }
                    continue;
                }
                voice.sync_len();
                // hits since the last frame (seqs, `start`, a changed
                // setting) get their shifter state before the voice sounds
                voice.resolve_hits(&mut budget);
                let keyed = self.any_key && self.is_key[i];
                let group_muted = outward(&self.groups, voice.group).any(|(_, g)| g.mute.on());
                if voice.new_note() {
                    voice.fx.note();
                    // what sounded is over, unless it overlaps: a mute or
                    // an unmute on the beat has this note whole
                    let overlaps = voice.overlaps();
                    if !overlaps {
                        voice.mute.land();
                    }
                    voice.hushed = group_muted && !overlaps;
                } else {
                    voice.hushed &= group_muted;
                }
                let muted = voice.mute.active() || voice.hushed;
                if !voice.fx.is_empty() || !voice.taps.is_empty() || keyed || muted {
                    // a voice with effects, a buffer recording it or a comp
                    // listening to it renders alone, runs its chain, is
                    // tapped (after its effects, pan and gain, before its
                    // group), and then mixes in
                    self.fx_scratch.fill(0.0);
                    voice.render_frame(&mut self.fx_scratch, &self.blep, self.frame);
                    let before = match voice.fx.has_sends() {
                        true => head(&self.fx_scratch),
                        false => [0.0; MAX_VOICE_CHANNELS],
                    };
                    if voice.fx.has_line() {
                        let beat = self.tempos.get(voice.state.tempo.index());
                        let ctx = ctx.at_beat(beat.map(|t| t.state.interval));
                        voice.fx.process(&mut self.fx_scratch, &ctx);
                    } else if !voice.fx.is_empty() {
                        voice.fx.process(&mut self.fx_scratch, &ctx);
                    }
                    if voice.fx.has_sends() {
                        let heard = match voice.hushed {
                            true => 0.0,
                            false => voice.mute.level() * group_mute(&self.groups, voice.group),
                        };
                        send(
                            &mut self.bus,
                            &self.groups,
                            &voice.fx,
                            (&before, &self.fx_scratch),
                            heard,
                        );
                    }
                    if voice.mute.active() {
                        scale(&mut self.fx_scratch, voice.mute.level());
                    }
                    for &slot in &voice.taps {
                        tap!(self, slot, &self.fx_scratch);
                    }
                    if keyed {
                        self.keys_next[i] = mean(&self.fx_scratch);
                    }
                    voice.hidden = voice.hushed && loud(&self.fx_scratch);
                    if voice.hushed {
                        self.fx_scratch.fill(0.0);
                    }
                    let dest = mix_of(voice.group, &mut self.bus, frame, width);
                    for (o, s) in dest.iter_mut().zip(&self.fx_scratch) {
                        *o += s;
                    }
                    voice.last = head(&self.fx_scratch);
                } else {
                    let dest = mix_of(voice.group, &mut self.bus, frame, width);
                    // straight into the mix, and what it added is noted
                    let before = head(dest);
                    voice.render_frame(dest, &self.blep, self.frame);
                    voice.last = added(dest, &before);
                    voice.hidden = false;
                }
                if self.any_key && self.is_key[half + i] {
                    self.keys_next[half + i] = voice.pre_key;
                }
            }

            // then each group's bus: its chain, its gain, into the output, or
            // into the bus of the group it is in, which comes after it
            for k in 0..self.bus_order.len() {
                let i = self.bus_order[k] as usize;
                let active = group_running(&self.groups, GroupId(i as u32));
                let Some(group) = self.groups.get_mut(i) else {
                    continue;
                };
                // a stopped group still renders while a member rings (which
                // cleared the bus), it rings itself, or a fade is in it
                let cleared = self.bus_at[i] == self.frame + 1;
                if !(active || cleared || group.fx.rings() || self.fades[i].active()) {
                    group.last = [0.0; MAX_VOICE_CHANNELS];
                    // as for a voice: a stopped group records silence
                    if !group.taps.is_empty() {
                        self.fx_scratch.fill(0.0);
                        for &slot in &group.taps {
                            tap!(self, slot, &self.fx_scratch);
                        }
                    }
                    continue;
                }
                let bus = &mut self.bus[i * width..(i + 1) * width];
                if !cleared {
                    bus.fill(0.0);
                }
                self.fades[i].mix(bus);
                let key = voice_slots + i;
                if self.any_key && self.is_key[half + key] {
                    self.keys_next[half + key] = mean(bus);
                }
                if !group.fx.is_empty() {
                    let ctx = ctx.at_beat(
                        self.tempos
                            .get(group.state.tempo.index())
                            .map(|t| t.state.interval),
                    );
                    match active {
                        true => group.fx.process(bus, &ctx),
                        false => group.fx.ring(bus, &ctx),
                    }
                }
                let gain = group.frame_gain(active);
                if self.any_key && self.is_key[key] {
                    self.keys_next[key] = mean(bus) * gain;
                }
                for (l, s) in group.last.iter_mut().zip(bus.iter()) {
                    *l = s * gain;
                }
                let parent = group.parent.map(GroupId::index);
                if group.taps.is_empty() && parent.is_none() {
                    for (o, s) in frame.iter_mut().zip(bus.iter()) {
                        *o += s * gain;
                    }
                } else {
                    // the group's bus after its effects and gain
                    for (m, s) in self.fx_scratch.iter_mut().zip(bus.iter()) {
                        *m = s * gain;
                    }
                    for &slot in &group.taps {
                        tap!(self, slot, &self.fx_scratch);
                    }
                    let dest: &mut [f32] = match parent {
                        Some(p) => {
                            let bus = &mut self.bus[p * width..(p + 1) * width];
                            // as for a voice that rings in it
                            if self.bus_at[p] != self.frame + 1 {
                                bus.fill(0.0);
                                self.bus_at[p] = self.frame + 1;
                            }
                            bus
                        }
                        None => &mut *frame,
                    };
                    for (o, m) in dest.iter_mut().zip(self.fx_scratch.iter()) {
                        *o += m;
                    }
                }
            }
            let out = self.fades.len() - 1;
            self.fades[out].mix(frame);

            // the whole mix, as it stands before the output clamp
            for i in 0..self.out_taps.len() {
                let slot = self.out_taps[i];
                if self.buffers.get(slot as usize).is_some_and(|b| {
                    b.as_ref()
                        .is_some_and(|b| b.source == BufSource::Out && b.is_writing())
                }) {
                    tap!(self, slot, frame);
                }
            }

            // what the effects read next frame
            if self.any_key {
                std::mem::swap(&mut self.keys, &mut self.keys_next);
            }

            // advance once per frame, after the frame is mixed
            let groups = &self.groups;
            for (_, voice) in self.voices.iter_mut() {
                voice.mute.advance();
                if voice_is_running(voice, groups) {
                    voice.advance();
                } else if voice.fx.has_line() {
                    // glides on a chain with echoes reach their end, though
                    // the echoes may go quiet first
                    voice.fx.advance();
                }
            }

            for (_, group) in self.groups.iter_mut() {
                group.lost_line = false;
                group.handed = [0.0; MAX_VOICE_CHANNELS];
                group.mute.advance();
                group.state.advance();
                group.fx.advance();
            }

            clock::advance(1);
            self.frame += 1;
            if self.halted_at.is_some() && self.quiet_at.is_none() && !self.rings() {
                self.quiet_at = Some(self.frame);
            }
        }

        // a trailing partial frame isn't rendered; keep it silent
        frames.into_remainder().fill(0.0);
        self.report_leaks();
    }

    // the arenas are borrowed field by field, so a process can act on the
    // voice arena while the process arena is borrowed
    //
    // Two passes: the processes that make hits (seqs) first, then the ones
    // that watch or modulate (lfo, env), so an env sees a hit from another
    // voice's seq on the frame it happens, whatever order they were made in.
    fn run_processes(&mut self) {
        for firing in [true, false] {
            for (_, slot) in self.procs.iter_mut() {
                if slot.process.fires() != firing {
                    continue;
                }
                let Some(tempo) = self.tempos.get(slot.tempo.index()) else {
                    continue;
                };
                let playing = match slot.owner {
                    ProcOwner::Voice(v) => voice_running(&self.voices, &self.groups, v),
                    ProcOwner::Group(g) => group_running(&self.groups, g),
                    // no voice to gate it: it runs while its clock does
                    ProcOwner::Session => true,
                };
                if playing {
                    slot.process.process(
                        &mut self.voices,
                        &mut self.groups,
                        slot.owner,
                        &tempo.state,
                        &self.tunings,
                    );
                }
            }
        }
    }

    fn tick_tempos(&mut self) {
        for (_, tempo) in self.tempos.iter_mut() {
            let running = match tempo.owner {
                TempoOwner::Voice(v) => voice_running(&self.voices, &self.groups, v),
                TempoOwner::Group(g) => group_running(&self.groups, g),
                TempoOwner::Context => true,
            };
            // update itself does nothing while the tempo is stopped
            if running {
                tempo.state.update(1.0);
            }
        }
    }
}
