//! The command thread's mirror of engine state, and the ID authority
//! (README §3.4): every ID is allocated here, from a free list, before the
//! Command that uses it is queued.

use super::buffer::{BufSaves, BufferRepr};
use super::edits::{Edits, Side};
use super::errors::{CmdErr, CmdResult};
use super::group::GroupRepr;
use super::lang::Code;
use super::places::{PlaceOp, place_ops};
use super::process::ProcRepr;
use super::procs::packet::PacketRepr;
use super::procs::rnd::RndRepr;
use super::recipes::Recipes;
use super::tempo::TempoRepr;
use super::track::TrackRepr;
use super::tuning::TuningRepr;
use super::vis::{VisOp, VisWorld};
use super::voice::{UnloadArgs, VoiceRepr};
use super::{
    AnyId, BatchArgs, Command, FxOp, FxOwner, GlideRef, KeyTarget, ProcSetting, WATCH_GONE,
    WhenSpec, created_ids, fm_modulator_ids, glide_ids, visit_ids,
};
use crate::audio_processing::engine::BufSource;
use crate::audio_processing::engine::WaveParam;
use crate::audio_processing::engine::arena::Limits;
use crate::audio_processing::engine::fx::{KeyRef, own_settings};
use crate::file_parsing::decode_helpers::AudioFile;
use std::collections::{BTreeMap, HashMap};
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::sync::Arc;

macro_rules! ids {
    ( $( $(#[$doc:meta])* $name:ident ),* $(,)? ) => {
        $(
            $(#[$doc])*
            #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
            pub struct $name(pub u32);

            impl $name {
                /// The arena slot this ID names.
                pub fn index(self) -> usize {
                    self.0 as usize
                }
            }

            impl From<u32> for $name {
                fn from(n: u32) -> Self {
                    Self(n)
                }
            }

            impl From<$name> for u32 {
                fn from(id: $name) -> u32 {
                    id.0
                }
            }
        )*
    };
}

ids! {
    /// A Voice's stable ID.
    VoiceId,
    /// A Group's stable ID.
    GroupId,
    /// A TempoState's stable ID.
    TempoId,
    /// A Process's stable ID.
    ProcId,
    /// A track's ID: its position in the name-sorted track list.
    TrackId,
    /// A buffer's slot in the engine's table.
    BufferId,
    /// A tuning's slot in the engine's arena (TUNa).
    TuningId,
    /// A packet's ID. Packets exist only in the mirror (their seqs are the
    /// engine's), so IDs are counted up and never reused.
    PacketId,
}

/// Free-list allocator for one ID kind. `alloc` reuses the most recently
/// freed ID first, and returns `None` once `limit` IDs are live.
#[derive(Clone)]
pub struct IdPool<I> {
    free: Vec<u32>,
    /// Every ID freed since `take_freed`, even if it was handed out again
    /// (the waiting lines that named it are stale either way).
    freed: Vec<u32>,
    /// Every ID handed out since `take_allocated` (the journal a waiting
    /// statement's record is made from).
    allocated: Vec<u32>,
    next: u32,
    limit: u32,
    _kind: PhantomData<I>,
}

impl<I: From<u32> + Into<u32> + Copy> IdPool<I> {
    /// An empty pool handing out at most `limit` live IDs.
    pub fn new(limit: u32) -> Self {
        Self {
            free: Vec::new(),
            freed: Vec::new(),
            allocated: Vec::new(),
            next: 0,
            limit,
            _kind: PhantomData,
        }
    }

    /// A free ID, or `None` if `limit` IDs are live.
    pub fn alloc(&mut self) -> Option<I> {
        let n = match self.free.pop() {
            Some(n) => n,
            None if self.next >= self.limit => return None,
            None => {
                self.next += 1;
                self.next - 1
            }
        };
        self.allocated.push(n);
        Some(I::from(n))
    }

    // how long the freed and allocated journals are
    fn marks(&self) -> (usize, usize) {
        (self.freed.len(), self.allocated.len())
    }

    // what the journals gained since `marks`
    fn since(&mut self, marks: (usize, usize)) -> (Vec<I>, Vec<I>) {
        let freed = self.freed.split_off(marks.0.min(self.freed.len()));
        let allocated = self.allocated.split_off(marks.1.min(self.allocated.len()));
        (
            freed.into_iter().map(I::from).collect(),
            allocated.into_iter().map(I::from).collect(),
        )
    }

    /// Returns `id` to the pool; the next `alloc` hands it out again.
    pub fn free(&mut self, id: I) {
        self.free.push(id.into());
        self.freed.push(id.into());
    }

    /// The IDs freed since the last call.
    pub fn take_freed(&mut self) -> Vec<I> {
        self.allocated.clear();
        self.freed.drain(..).map(I::from).collect()
    }

    /// How many IDs are allocated and not freed.
    pub fn live(&self) -> u32 {
        self.next - self.free.len() as u32
    }

    /// The most IDs that can be live at once.
    pub fn limit(&self) -> u32 {
        self.limit
    }
}

/// An ID from `pool`, or `LimitReached` naming `kind`.
pub(super) fn alloc<I: From<u32> + Into<u32> + Copy>(
    pool: &mut IdPool<I>,
    kind: &'static str,
) -> CmdResult<I> {
    pool.alloc().ok_or(CmdErr::LimitReached {
        kind,
        limit: pool.limit(),
    })
}

/// What a transport command acts on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Voice(VoiceId),
    Group(GroupId),
    Tempo(TempoId),
}

/// A kind of object `all` can stand for (REQ-006).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdKind {
    Voice,
    Group,
    Tempo,
}

/// Who owns a process.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProcOwner {
    Voice(VoiceId),
    Group(GroupId),
    /// No voice or group: a seq at the top level, which needs a pipe. It
    /// reads a clock (`main` by default), so it runs while that clock does.
    Session,
}

/// Whose transport runs a tempo: it ticks only while that object plays, and
/// starts/stops with it. A process's own tempo belongs to the process's owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TempoOwner {
    Voice(VoiceId),
    Group(GroupId),
    Context,
}

impl From<ProcOwner> for TempoOwner {
    fn from(owner: ProcOwner) -> Self {
        match owner {
            ProcOwner::Voice(v) => TempoOwner::Voice(v),
            ProcOwner::Group(g) => TempoOwner::Group(g),
            ProcOwner::Session => TempoOwner::Context,
        }
    }
}

/// The period of an object put on a clock without `in` (G5), in ticks.
pub const DEFAULT_PERIOD: u32 = 4;

/// The session's built-in clock (G2).
pub const MAIN: &str = "main";

/// Why an object uses the tempo it uses (REQ-011 item 4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TempoLink {
    /// A clock of its own (`on 93b`).
    Own,
    /// The default (G2): it follows its parent's clock (`main` at the top
    /// level) and adopts its group's clock when grouped.
    Parent,
    /// A named clock (`on name`).
    Context,
    /// A group's clock (`on group`, or adopted when grouped).
    Group(GroupId),
    /// Whatever its voice uses (a seq without `on`).
    Voice,
    /// A voice's clock (`on kick`): it moves when that voice moves.
    Follow(VoiceId),
}

impl TempoLink {
    /// True if an object with this link takes its group's tempo when it is
    /// grouped.
    pub fn follows_parent(self) -> bool {
        matches!(self, TempoLink::Parent)
    }

    /// True if it is on the clock of something else, and moves with it.
    pub(crate) fn has_leader(self) -> bool {
        matches!(
            self,
            TempoLink::Voice | TempoLink::Follow(_) | TempoLink::Group(_)
        )
    }

    /// True if a process of `owner` with this link is on that one's clock.
    pub(crate) fn by_owner(self, owner: ProcOwner) -> bool {
        match (self, owner) {
            (TempoLink::Voice, _) => true,
            (TempoLink::Group(g), ProcOwner::Group(o)) => g == o,
            _ => false,
        }
    }

    /// True if a process of voice `v` with this link is on `v`'s clock,
    /// whichever that is.
    pub(crate) fn goes_along(self, v: VoiceId) -> bool {
        matches!(self, TempoLink::Voice) || self == TempoLink::Follow(v)
    }
}

/// The ID pools, one per kind.
#[derive(Clone)]
pub struct Ids {
    pub(crate) voices: IdPool<VoiceId>,
    pub(crate) groups: IdPool<GroupId>,
    pub(crate) tempos: IdPool<TempoId>,
    pub(crate) procs: IdPool<ProcId>,
    pub(crate) tracks: IdPool<TrackId>,
    pub(crate) buffers: IdPool<BufferId>,
    pub(crate) tunings: IdPool<TuningId>,
}

impl Ids {
    fn new(limits: &Limits) -> Self {
        Self {
            voices: IdPool::new(limits.voices),
            groups: IdPool::new(limits.groups),
            tempos: IdPool::new(limits.tempos),
            procs: IdPool::new(limits.procs),
            tracks: IdPool::new(limits.tracks),
            // buffers have no limit but memory (REQ-095)
            buffers: IdPool::new(u32::MAX),
            tunings: IdPool::new(limits.tunings),
        }
    }
}

/// Keeps track of all entities' states.
#[derive(Clone)]
pub struct EngineState {
    pub(crate) limits: Limits,
    pub(crate) ids: Ids,
    pub(crate) tracks: HashMap<String, TrackRepr>,
    /// Buffers by name (RECb).
    pub(crate) buffers: BTreeMap<String, BufferRepr>,
    /// Tunings by name (TUNa).
    pub(crate) tunings: BTreeMap<TuningId, TuningRepr>,
    /// Slots the engine's buffer table has room for.
    pub(crate) buffer_cap: usize,
    /// Takes on their way to a track or a file (RECc).
    pub(crate) saves: BufSaves,
    pub(crate) voices: BTreeMap<VoiceId, VoiceRepr>,
    /// Top-level voices only; grouped ones are in their group's `member_names`.
    pub(crate) voice_names: HashMap<String, VoiceId>,
    /// The voice that is written by its name alone though it is in a group:
    /// one that is being copied (`copy_lines`).
    pub(crate) bare: Option<VoiceId>,
    pub(crate) groups: BTreeMap<GroupId, GroupRepr>,
    /// A group of each name. There may be others, in other groups
    /// (`lang::names::groups_named`).
    pub(crate) group_names: HashMap<String, GroupId>,
    /// The group that is being copied, and the path of the copy: what is in the
    /// group is written as if it were in the copy (`copy_group_lines`).
    pub(crate) copying: Option<(GroupId, String)>,
    /// Every live tempo.
    pub(crate) tempos: BTreeMap<TempoId, TempoRepr>,
    pub(crate) context_names: HashMap<String, TempoId>,
    pub(crate) procs: BTreeMap<ProcId, ProcRepr>,
    /// The random parameter values (RNDc): hidden processes, which have IDs
    /// from the same pool as `procs` but no name.
    pub(crate) rnds: BTreeMap<ProcId, RndRepr>,
    /// The seqs without a voice or group (`ProcOwner::Session`), by name.
    pub(crate) session_procs: BTreeMap<String, ProcId>,
    pub(crate) packets: BTreeMap<PacketId, PacketRepr>,
    /// The next packet ID; never reused.
    pub(crate) next_packet: u32,
    /// Scheduled lines sent to the engine so far (SCHED).
    pub(crate) sched_sent: u64,
    /// Scheduled lines the engine has retired, as it last reported.
    pub(crate) sched_fired: u64,
    /// The scheduled lines the engine may still hold, newest last, with what
    /// each names. The engine drops one when something it names is removed
    /// (W103), and reports each line it retires by number.
    pub(crate) waiting: Vec<WaitingLine>,
    /// Warnings raised while a statement lowered (W102), taken by
    /// `settle_warnings`.
    pub(crate) warnings: Vec<(Code, String)>,
    /// W110 texts for comps that lost their key in this removal, by the
    /// comp's owner: one whose owner goes in the same removal (`remove all`,
    /// a group with its members) is forgotten, and the rest become warnings
    /// in `settle_warnings`.
    pub(crate) key_gone: Vec<(FxOwner, u16, String)>,
    /// Effects removed since `settle_warnings` (their ids are reused, so a
    /// waiting line that names one is dropped).
    /// The last take number given to a buffer's `start`.
    pub(crate) next_take: u32,
    pub(crate) freed_fx: Vec<(FxOwner, u16)>,
    /// The same for waves: (voice, id) freed since `settle_warnings`.
    pub(crate) freed_waves: Vec<(VoiceId, u8)>,
    /// True while a statement that waits is lowered (PKb2): it may make and
    /// remove objects, and may name one that a waiting line makes.
    pub(crate) staging: bool,
    /// What waiting statements did, until their entries are numbered.
    pub(crate) stage_log: Vec<StageRec>,
    /// Voices and groups whose removal waits (PKb3): they still exist, for
    /// the engine and for a line typed now, under their old names. The
    /// names are out of the maps, so a line that waits sees them gone.
    pub(crate) limbo: Vec<Limbo>,
    /// A waiting statement ran since `pump` last looked at the shifters and
    /// at who is on which clock.
    pub(crate) line_ran: bool,
    /// What a line that ran moved though it shouldn't have (it was typed
    /// before that changed), from which clock to which: `settle_clocks` puts
    /// it back.
    pub(crate) dragged: Vec<(super::TempoTarget, TempoId, TempoId)>,
    /// The voices that lines that ran put in a group and on its clock: the
    /// engine may have them on another (`settle_clocks` says it again).
    pub(crate) joined: Vec<VoiceId>,
    /// Clocks that were somebody's private one: `settle_follow` lets them go.
    pub(crate) left_clocks: Vec<TempoId>,
    /// What a removal that waited took along or changed, which the line may not
    /// have known of: the engine is told once it has run (`told_removals`).
    took: Vec<Took>,
    /// What the engine is told the clock of once more (`settle_clocks`).
    pub(crate) unsure: Vec<super::TempoTarget>,
    /// The removals the statement being staged marked.
    stage_marks: Vec<AnyId>,
    /// While a later segment of a running script is lowered: the entries
    /// that script sent before it, which fire first (REQ-152).
    pub(crate) script_seqs: Vec<u64>,
    /// Texts the mirror has for the user, from events (a dropped line that
    /// had made or removed something); taken by `take_notes`.
    notes: Vec<String>,
    out_channels: usize,
    assets_dir: Option<PathBuf>,
    /// The audio folders the user named, in order, for `state`: there may be
    /// tracks from each.
    pub(crate) audio_dirs: Vec<PathBuf>,
    pub(crate) images_dir: Option<PathBuf>,
    pub(crate) vis: VisWorld,
    /// How rolled values were made.
    pub(crate) recipes: Recipes,
    /// What lines that ran did besides, for the processor to take.
    pub(crate) sides: Vec<Side>,
    /// The session as each `state` that waited found it, for `settle_sides`.
    pub(crate) shots: Vec<EngineState>,
    /// The same of the statement being staged.
    pub(crate) side_log: Vec<Side>,
    /// The entries whose end the timers want to know, and whether they ran,
    /// once they are over.
    pub(crate) timer_seqs: Vec<(u64, Option<bool>)>,
    /// A waiting line that isn't a timer's ran since `pump` last looked.
    pub(crate) others_ran: bool,
    /// Entries whose values were set since: the engine is to drop them.
    pub(crate) unschedule: Vec<u64>,
}

/// A scheduled entry in the mirror: its number (the place it has in the
/// line's tree, which the engine's `ScheduleFired` repeats), the entry it is
/// nested in, the text of the line, and the objects it names, with their
/// names as they were when it was scheduled. `watched` is for a `thenif`: the
/// names of what it checks (`kick.gain`, or `hat` for an object), in the order
/// of its watch list.
#[derive(Clone, Debug, PartialEq)]
pub struct WaitingLine {
    pub(crate) seq_no: u64,
    pub(crate) parent: Option<u64>,
    pub(crate) text: String,
    pub(crate) ids: Vec<(AnyId, String)>,
    pub(crate) watched: Vec<String>,
    /// The waves a waiting `fm=` of this line will take as modulators.
    pub(crate) fm_ids: Vec<AnyId>,
    /// What the statements this entry holds do to the mirror once it has run
    /// (PKb2, REQ-161); forgotten if it is dropped.
    pub(crate) staged: Vec<StageRec>,
    /// The `SetRef`s the entry carries (effect, what it will point at): the
    /// engine holds them once it has run (`FxRepr::held`).
    pub(crate) keys: Vec<(FxOwner, u16, Option<KeyTarget>)>,
    /// It is a timer's (`reroll … every`), or nested in one.
    pub(crate) timer: bool,
}

// every `SetRef` in `cmd`
fn key_sets(cmd: &Command, out: &mut Vec<(FxOwner, u16, Option<KeyTarget>)>) {
    match cmd {
        Command::Fx(a) => {
            if let FxOp::SetRef { target, .. } = a.op {
                let t = match target {
                    KeyRef::Voice { index } => Some(KeyTarget::Voice(VoiceId(index))),
                    KeyRef::Group { index } => Some(KeyTarget::Group(GroupId(index))),
                    KeyRef::None => None,
                };
                out.push((a.owner, a.id, t));
            }
        }
        Command::Batch(b) => b.cmds.iter().for_each(|c| key_sets(c, out)),
        _ => {}
    }
}

/// What a statement of a waiting line does to the mirror. What it makes is in
/// there from the start, but is pending (`is_pending`); the rest happens when
/// the line has run.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct StageRec {
    pub(crate) created: Vec<AnyId>,
    /// The packets it made: only the mirror knows those (REQ-163).
    packets: Vec<PacketId>,
    /// The voices, groups, seqs, lfos, envs, clocks and tunings whose removal
    /// the statement marked (PKb3): they stay in the mirror, nameable by a line
    /// typed now, until it runs.
    pub(crate) marked: Vec<AnyId>,
    /// What it does to groups, clocks and what runs (REQ-160).
    pub(crate) ops: Vec<PlaceOp>,
    /// What it changes in the objects that were there.
    pub(crate) edits: Edits,
    /// What a `reroll … over D` changes when its glide ends: a plain set typed
    /// meanwhile takes its place.
    pub(crate) late: bool,
}

/// A voice or group whose removal waits (PKb3): its name, and the group it
/// is a member of.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Limbo {
    pub(crate) id: AnyId,
    pub(crate) name: String,
    pub(crate) group: Option<GroupId>,
    /// A group that dissolves (its members stay) rather than goes with them.
    pub(crate) dissolve: bool,
    /// For a seq, lfo or env: whose it is.
    pub(crate) owner: Option<ProcOwner>,
    /// For a seq of a packet that waits for its removal: the packet, which
    /// goes with the last of them.
    pub(crate) packet: Option<PacketId>,
}

/// What `stage_begin` keeps for `stage_end`: the mirror (without its records),
/// the plan the statement is lowered against, and the lengths of the ID
/// journals.
pub(crate) struct StageMark {
    pools: [(usize, usize); 7],
    now: EngineState,
    plan: EngineState,
}

/// How many `Schedule`s `cmd` holds, itself included, nested ones too.
pub(crate) fn schedule_count(cmd: &Command) -> u64 {
    match cmd {
        Command::Schedule(a) => 1 + schedule_count(&a.cmd),
        Command::Batch(a) => a.cmds.iter().map(schedule_count).sum(),
        _ => 0,
    }
}

// "voice" or "group.voice"
#[cfg(test)]
fn split_voice(name: &str) -> CmdResult<(Option<&str>, &str)> {
    let mut parts = name.split('.');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(voice), None, _) => Ok((None, voice)),
        (Some(group), Some(voice), None) => Ok((Some(group), voice)),
        _ => Err(CmdErr::Formatting {
            err: "Too many delimiters for format group.voice".to_string(),
        }),
    }
}

#[cfg(test)]
fn no_voice(name: &str, group: Option<&str>) -> CmdErr {
    CmdErr::NoVoice {
        name: name.to_string(),
        group: group.map(str::to_string),
    }
}

fn no_item(ty: &str, name: &str) -> CmdErr {
    CmdErr::NoItem {
        ty: ty.to_string(),
        name: name.to_string(),
    }
}

// see `EngineState::took`
#[derive(Clone, Copy, Debug)]
enum Took {
    Proc(ProcId),
    Recv(ProcId),
    Clock(TempoId),
}

fn took_along(cmd: &Command, out: &mut Vec<Took>) {
    match cmd {
        Command::Batch(b) => b.cmds.iter().for_each(|c| took_along(c, out)),
        Command::ProcEdit(a) if a.op == super::ProcOp::Remove => out.push(Took::Proc(a.id)),
        Command::SeqRecv(a) => out.push(Took::Recv(a.id)),
        Command::TempoFree(a) => out.push(Took::Clock(a.id)),
        _ => {}
    }
}

impl EngineState {
    /// Tracks sorted by name, so `TrackId`s agree with `Conductor::prepare`;
    /// `Limits::default()`.
    pub fn new(files: Vec<AudioFile>, out_channels: usize) -> Self {
        Self::with_limits(files, out_channels, Limits::default())
    }

    /// Like `new`, with every ID pool sized by `limits`. The track limit is
    /// raised to the track count, as `Conductor::new` raises it.
    pub fn with_limits(files: Vec<AudioFile>, out_channels: usize, limits: Limits) -> Self {
        let mut limits = limits;
        limits.tracks = limits.tracks.max(files.len() as u32);
        let mut ids = Ids::new(&limits);

        let mut files = files;
        files.sort_by(|a, b| a.file_name.cmp(&b.file_name));
        let mut tracks = HashMap::with_capacity(files.len());
        for af in files {
            // the pool's limit is at least the track count
            let Some(id) = ids.tracks.alloc() else { break };
            let channels = af.num_channels;
            tracks.insert(
                af.file_name.clone(),
                TrackRepr::new(id, &af.file_name, channels, Arc::from(af.samples)),
            );
        }

        Self {
            limits,
            ids,
            tracks,
            buffers: BTreeMap::new(),
            tunings: BTreeMap::new(),
            buffer_cap: 0,
            saves: BufSaves::default(),
            voices: BTreeMap::new(),
            voice_names: HashMap::new(),
            bare: None,
            groups: BTreeMap::new(),
            group_names: HashMap::new(),
            copying: None,
            tempos: BTreeMap::new(),
            context_names: HashMap::new(),
            procs: BTreeMap::new(),
            rnds: BTreeMap::new(),
            session_procs: BTreeMap::new(),
            packets: BTreeMap::new(),
            next_packet: 0,
            sched_sent: 0,
            sched_fired: 0,
            waiting: Vec::new(),
            warnings: Vec::new(),
            key_gone: Vec::new(),
            next_take: 0,
            freed_fx: Vec::new(),
            freed_waves: Vec::new(),
            staging: false,
            stage_log: Vec::new(),
            limbo: Vec::new(),
            line_ran: false,
            dragged: Vec::new(),
            joined: Vec::new(),
            left_clocks: Vec::new(),
            took: Vec::new(),
            unsure: Vec::new(),
            stage_marks: Vec::new(),
            script_seqs: Vec::new(),
            notes: Vec::new(),
            out_channels,
            assets_dir: None,
            audio_dirs: Vec::new(),
            images_dir: None,
            vis: VisWorld::default(),
            recipes: Recipes::default(),
            sides: Vec::new(),
            shots: Vec::new(),
            side_log: Vec::new(),
            timer_seqs: Vec::new(),
            others_ran: false,
            unschedule: Vec::new(),
        }
    }

    /// Scheduled lines the engine may still hold: sent, not yet reported
    /// fired. The engine reports a running total, so a lost event only
    /// makes this too high until the next one; it is never too low, and the
    /// engine's table (`Limits::scheduled`) never overflows.
    pub fn scheduled_pending(&self) -> u64 {
        self.sched_sent.saturating_sub(self.sched_fired)
    }

    /// Whether the scheduled entry with this number may still be in the
    /// engine's table: sent, and not reported retired.
    pub(crate) fn is_waiting(&self, seq_no: u64) -> bool {
        self.waiting.iter().any(|w| w.seq_no == seq_no)
    }

    /// Takes the engine's report of a retired scheduled line: its number,
    /// and the running total of retired lines. The total makes good a lost
    /// report; the list of waiting lines then keeps what it can't be sure
    /// of (so it may warn about a line that already fired, but never misses
    /// one) until nothing is pending.
    ///
    /// `applied` is false for a line the engine dropped. What the line made
    /// in the mirror is then forgotten, and what it removed comes back
    /// (PKb2); a line that ran lets go of the IDs of what it removed.
    pub fn note_schedule_fired(&mut self, seq_no: u64, total: u64, applied: bool) {
        let rec = self
            .waiting
            .iter()
            .position(|w| w.seq_no == seq_no)
            .map(|i| self.waiting.remove(i));
        self.sched_fired = self.sched_fired.max(total).min(self.sched_sent);
        // nothing is left in the engine: what is still recorded ran, and the
        // report of it was lost. Those lines ran before the one reported (the
        // queue drops the newest report), so the engine holds theirs first.
        let lost = self.scheduled_pending() == 0;
        for (seq, ran) in &mut self.timer_seqs {
            if *seq == seq_no || (lost && ran.is_none()) {
                *ran = Some(applied || *seq != seq_no);
            }
        }
        let mut reported = Vec::new();
        if let Some(rec) = rec {
            if applied {
                reported = rec.keys;
                self.others_ran |= !rec.timer && !rec.staged.is_empty();
                for s in rec.staged {
                    self.finish_staged(&s);
                }
            } else {
                self.drop_record(rec);
            }
        }
        if lost {
            let recs = std::mem::take(&mut self.waiting);
            // the lines ran in the order of their waits, which the mirror
            // doesn't have: an effect two of them point somewhere has an
            // unknown reference
            for (i, rec) in recs.iter().enumerate() {
                for &(owner, id, _) in &rec.keys {
                    let again = recs[i + 1..]
                        .iter()
                        .any(|r| r.keys.iter().any(|k| k.0 == owner && k.1 == id));
                    let before = recs[..i]
                        .iter()
                        .any(|r| r.keys.iter().any(|k| k.0 == owner && k.1 == id));
                    if !again && !before {
                        continue;
                    }
                    if let Some((list, _)) = self.fx_list_mut(owner)
                        && let Some(f) = list.iter_mut().find(|f| f.id == id)
                    {
                        f.held_unknown = true;
                    }
                }
            }
            for rec in recs {
                self.hold_keys_unless_unknown(&rec.keys);
                for s in rec.staged {
                    self.finish_staged(&s);
                }
            }
        }
        self.hold_keys(&reported);
        // IDs freed by all this: lines that name them are dropped
        let warns = self.settle_warnings();
        for (code, msg) in warns {
            self.push_note(format!("{code} {msg}"));
        }
    }

    // as `hold_keys`, leaving an effect whose reference is unknown alone
    fn hold_keys_unless_unknown(&mut self, keys: &[(FxOwner, u16, Option<KeyTarget>)]) {
        let known: Vec<_> = keys
            .iter()
            .copied()
            .filter(|&(owner, id, _)| {
                !self
                    .fx_list(owner)
                    .iter()
                    .any(|f| f.id == id && f.held_unknown)
            })
            .collect();
        self.hold_keys(&known);
    }

    // the engine ran a line with these `SetRef`s: it holds them now
    fn hold_keys(&mut self, keys: &[(FxOwner, u16, Option<KeyTarget>)]) {
        for &(owner, id, target) in keys {
            // a target that is gone isn't held
            let there = match target {
                Some(KeyTarget::Voice(v)) => self.voices.contains_key(&v),
                Some(KeyTarget::Group(g)) => self.groups.contains_key(&g),
                None => true,
            };
            if !there {
                continue;
            }
            if let Some((list, _)) = self.fx_list_mut(owner)
                && let Some(f) = list.iter_mut().find(|f| f.id == id)
            {
                f.held = target;
                f.held_unknown = false;
                // (a line that gives the key it had by its plan changes nothing
                // there, but sends it)
                f.sidechain = target;
            }
        }
    }

    /// The texts the mirror has for the user since the last call: lines
    /// that were dropped after they made or removed something.
    pub fn take_notes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notes)
    }

    pub(super) fn push_note(&mut self, text: String) {
        if !self.notes.contains(&text) {
            self.notes.push(text);
        }
    }

    // a line the engine dropped, already out of `waiting`
    fn drop_record(&mut self, rec: WaitingLine) {
        // (a timer draws its round again, or says that it is over)
        if rec.timer {
            for s in rec.staged.into_iter().rev() {
                self.undo(s);
            }
            return;
        }
        let held: Vec<&str> = rec
            .ids
            .iter()
            .filter(|(id, _)| {
                self.in_limbo(*id) || matches!(id, AnyId::Voice(v) if self.goes_with_group(*v))
            })
            .map(|(_, name)| name.as_str())
            .collect();
        let held = held.join(", ");
        // due before the line that makes what it names
        let early: Vec<&str> = rec
            .ids
            .iter()
            .filter(|(id, _)| self.is_pending(*id))
            .map(|(_, name)| name.as_str())
            .collect();
        let early = early.join(", ");
        let mut effects = Vec::new();
        for s in rec.staged.into_iter().rev() {
            effects.extend(self.undo(s));
        }
        let code = Code::WaitingLineDropped;
        if !effects.is_empty() {
            let why = effects.join(", ");
            self.push_note(format!(
                "{code} the waiting line '{}' did not run: {why}",
                rec.text
            ));
        } else if !held.is_empty() && rec.watched.is_empty() {
            self.push_note(format!(
                "{code} the waiting line '{}' is dropped (it names {held})",
                rec.text
            ));
        } else if !early.is_empty() && rec.watched.is_empty() {
            self.push_note(format!(
                "{code} the waiting line '{}' is dropped ({early} didn't exist yet when it was due)",
                rec.text
            ));
        }
    }

    /// Whether `id` names an object that a waiting line will make but that
    /// the engine does not have yet. A statement typed now can't name it
    /// (E411); a waiting one may.
    /// The waiting line that will make wave `id` a modulator (`fm=`), if any:
    /// the wave can't be removed before it runs.
    pub(crate) fn waiting_fm_line(&self, id: AnyId) -> Option<&WaitingLine> {
        self.waiting.iter().find(|w| w.fm_ids.contains(&id))
    }

    pub(crate) fn is_pending(&self, id: AnyId) -> bool {
        self.stage_log.iter().any(|r| r.created.contains(&id))
            || self
                .waiting
                .iter()
                .any(|w| w.staged.iter().any(|r| r.created.contains(&id)))
    }

    /// The same for a packet, which has no `AnyId`.
    pub(crate) fn packet_pending(&self, pk: PacketId) -> bool {
        let made = |r: &StageRec| r.packets.contains(&pk);
        self.stage_log.iter().any(made) || self.waiting.iter().any(|w| w.staged.iter().any(made))
    }

    // ---- staged creation and removal (PKb2) ----

    /// Starts the record of a statement that waits, and lays the plans over the
    /// mirror: the statement is lowered against what the lines before it will
    /// leave.
    pub(crate) fn stage_begin(&mut self) -> StageMark {
        let now = self.without_records();
        self.lay_plans();
        let ids = &self.ids;
        StageMark {
            pools: [
                ids.voices.marks(),
                ids.groups.marks(),
                ids.tempos.marks(),
                ids.procs.marks(),
                ids.tracks.marks(),
                ids.buffers.marks(),
                ids.tunings.marks(),
            ],
            now,
            plan: self.without_records(),
        }
    }

    fn without_records(&mut self) -> EngineState {
        let waiting = std::mem::take(&mut self.waiting);
        let log = std::mem::take(&mut self.stage_log);
        let copy = self.clone();
        self.waiting = waiting;
        self.stage_log = log;
        copy
    }

    /// The statement failed: the mirror is as `stage_begin` found it.
    pub(crate) fn stage_abort(&mut self, mark: StageMark) {
        let waiting = std::mem::take(&mut self.waiting);
        let log = std::mem::take(&mut self.stage_log);
        *self = mark.now;
        self.waiting = waiting;
        self.stage_log = log;
    }

    /// Ends the record and takes the plans off again. What the statement did
    /// is filed until its entry is numbered; true if it did anything.
    pub(crate) fn stage_end(&mut self, mark: StageMark, cmds: &[Command]) -> bool {
        let StageMark { pools, now, plan } = mark;
        let ids = &mut self.ids;
        let mut freed: Vec<AnyId> = Vec::new();
        let mut made: Vec<AnyId> = Vec::new();
        let (f, a) = ids.voices.since(pools[0]);
        freed.extend(f.into_iter().map(AnyId::Voice));
        made.extend(a.into_iter().map(AnyId::Voice));
        let (f, a) = ids.groups.since(pools[1]);
        freed.extend(f.into_iter().map(AnyId::Group));
        made.extend(a.into_iter().map(AnyId::Group));
        let (f, a) = ids.tempos.since(pools[2]);
        freed.extend(f.into_iter().map(AnyId::Tempo));
        made.extend(a.into_iter().map(AnyId::Tempo));
        let (f, a) = ids.procs.since(pools[3]);
        freed.extend(f.into_iter().map(AnyId::Proc));
        made.extend(a.into_iter().map(AnyId::Proc));
        let (f, a) = ids.tracks.since(pools[4]);
        freed.extend(f.into_iter().map(AnyId::Track));
        made.extend(a.into_iter().map(AnyId::Track));
        let (f, a) = ids.buffers.since(pools[5]);
        freed.extend(f.into_iter().map(AnyId::Buffer));
        made.extend(a.into_iter().map(AnyId::Buffer));
        let (f, a) = ids.tunings.since(pools[6]);
        freed.extend(f.into_iter().map(AnyId::Tuning));
        made.extend(a.into_iter().map(AnyId::Tuning));
        // a removal only marks, and a clock a move leaves stays until the line
        // runs (`PlaceOp::Free`); buffers and tracks can't wait, which the
        // caller finds out next (E410)
        debug_assert!(
            (freed
                .iter()
                .filter(|i| !matches!(i, AnyId::Buffer(_) | AnyId::Track(_))))
            .all(|i| made.contains(i)),
            "a waiting statement removed {freed:?}"
        );

        // made and freed inside one statement is nothing
        let mut created: Vec<AnyId> = made
            .iter()
            .copied()
            .filter(|i| !freed.contains(i))
            .collect();
        for cmd in cmds {
            created_ids(cmd, &mut |id| {
                if matches!(id, AnyId::Fx { .. } | AnyId::Wave { .. }) && !created.contains(&id) {
                    created.push(id);
                }
            });
        }
        let marked = std::mem::take(&mut self.stage_marks);
        let mut ops = Vec::new();
        for cmd in cmds {
            place_ops(cmd, &marked, &mut ops);
        }
        let packets: Vec<PacketId> = self
            .packets
            .keys()
            .copied()
            .filter(|p| !now.packets.contains_key(p))
            .collect();
        let rec = StageRec {
            created,
            packets,
            marked,
            ops,
            edits: (self.edits_since(&plan))
                .and(self.take_vis_log(), std::mem::take(&mut self.side_log)),
            late: false,
        };
        // (`g in 3` changes the mirror only)
        let filed = !cmds.is_empty() || rec.edits.iter().next().is_some();
        self.lift_plans(&now);
        if filed {
            self.stage_log.push(rec);
        }
        filed
    }

    // the statement ran in the engine: its edits are in, the effects it made
    // are now the last of their chains (REQ-162), and what it marked goes for
    // real
    fn finish_staged(&mut self, rec: &StageRec) {
        let mut owners: Vec<FxOwner> = Vec::new();
        for id in &rec.created {
            if let AnyId::Fx { owner, .. } = *id
                && !owners.contains(&owner)
            {
                owners.push(owner);
            }
        }
        for owner in owners {
            if let Some((list, _)) = self.fx_list_mut(owner) {
                // stable: the others, then these, each in their own order
                list.sort_by_key(|f| rec.created.contains(&AnyId::Fx { owner, id: f.id }));
            }
        }
        self.replay_places(rec);
        self.merge_values(&rec.edits);
        if !rec.late {
            self.settle_late(rec);
        }
        self.line_ran = true;
        for id in &rec.marked {
            self.apply_removal(*id);
        }
        self.rebuild_names(Some(rec));
        self.settle_vis();
    }

    /// Ends a line's numbering: a record that no entry took belongs to nothing
    /// that waits, so it ran.
    pub(crate) fn stage_done(&mut self) {
        for rec in std::mem::take(&mut self.stage_log) {
            self.finish_staged(&rec);
        }
    }

    // Forgets what a dropped statement would have done, with the objects it
    // made. Answers what doesn't happen, for the message.
    fn undo(&mut self, rec: StageRec) -> Vec<String> {
        let mut said = Vec::new();
        // removals that waited are off
        for id in rec.marked.iter().rev() {
            let name = self.name_of(*id);
            if self.unmark(*id) {
                said.push(format!("{name} stays"));
            }
        }
        // the last made goes first
        for id in rec.created.iter().rev() {
            let name = self.name_of(*id);
            if self.forget_object(*id) {
                said.push(format!("{name} was not created"));
            }
        }
        for op in rec.edits.vis_ops() {
            if let VisOp::Make(_, name, _) = op
                && self.vis_named(name).is_none()
                && !self.name_is_anothers(name)
            {
                said.push(format!("{name} was not created"));
            }
        }
        for pk in &rec.packets {
            // (another waiting line may have put a seq in it)
            if self.packets.get(pk).is_some_and(|p| p.seqs.is_empty()) {
                self.packets.remove(pk);
            }
        }
        self.rebuild_names(Some(&rec));
        said
    }

    // The ID `id` belongs to a made object that will never exist.
    fn free_made(&mut self, id: AnyId) {
        let ids = &mut self.ids;
        match id {
            AnyId::Voice(v) => ids.voices.free(v),
            AnyId::Group(g) => ids.groups.free(g),
            AnyId::Tempo(t) => ids.tempos.free(t),
            AnyId::Proc(p) => ids.procs.free(p),
            AnyId::Track(t) => ids.tracks.free(t),
            AnyId::Buffer(b) => ids.buffers.free(b),
            AnyId::Tuning(t) => ids.tunings.free(t),
            AnyId::Fx { owner, id } => self.freed_fx.push((owner, id)),
            AnyId::Wave { voice, id } => self.freed_waves.push((voice, id)),
        }
    }

    // takes a made object out of the mirror and frees its ID; true if it
    // was there
    pub(crate) fn forget_object(&mut self, id: AnyId) -> bool {
        let there = match id {
            AnyId::Voice(v) => match self.voices.remove(&v) {
                None => false,
                Some(repr) => {
                    match repr.group.and_then(|g| self.groups.get_mut(&g)) {
                        Some(group) => {
                            group.member_names.remove(&repr.name);
                            group.members.retain(|m| *m != v);
                        }
                        None => {
                            if self.voice_names.get(&repr.name) == Some(&v) {
                                self.voice_names.remove(&repr.name);
                            }
                        }
                    }
                    self.drop_packets_of(ProcOwner::Voice(v));
                    // a pipe that named it stops naming it
                    self.strip_receivers(ProcOwner::Voice(v), &repr.name);
                    // a comp a dropped line pointed at it is left alone, silently
                    self.clear_sidechains(KeyTarget::Voice(v));
                    true
                }
            },
            AnyId::Tempo(t) => {
                let was = self.tempos.remove(&t).is_some();
                self.context_names.retain(|_, c| *c != t);
                was
            }
            AnyId::Proc(p) => match self.procs.remove(&p) {
                // a random value has no name, and no entry in `procs`
                None => self.rnds.remove(&p).is_some(),
                Some(repr) => {
                    if let Some(procs) = self.owner_procs_mut(repr.owner)
                        && procs.get(&repr.name) == Some(&p)
                    {
                        procs.remove(&repr.name);
                    }
                    if let Some(packet) = repr.packet.and_then(|k| self.packets.get_mut(&k)) {
                        packet.seqs.retain(|s| *s != p);
                    }
                    true
                }
            },
            AnyId::Fx { owner, id: fx } => {
                let was = self.fx_list_mut(owner).is_some_and(|(list, _)| {
                    let n = list.len();
                    list.retain(|f| f.id != fx);
                    list.len() < n
                });
                if was {
                    self.freed_fx.push((owner, fx));
                }
                return was;
            }
            AnyId::Wave { voice, id: wave } => {
                let was = self.voices.get_mut(&voice).is_some_and(|r| {
                    let n = r.waves.len();
                    r.waves.retain(|w| w.id != wave);
                    // whatever followed it follows nothing, as in the engine
                    for w in &mut r.waves {
                        w.fm &= !(1 << wave);
                    }
                    r.waves.len() < n
                });
                if was {
                    self.freed_waves.push((voice, wave));
                }
                return was;
            }
            AnyId::Group(g) => match self.groups.remove(&g) {
                None => false,
                Some(repr) => {
                    self.drop_group_name(&repr.name, g);
                    for p in repr.procs.values() {
                        if self.procs.remove(p).is_some() {
                            self.ids.procs.free(*p);
                        }
                    }
                    self.drop_rnds_of(ProcOwner::Group(g));
                    self.drop_packets_of(ProcOwner::Group(g));
                    let _ = self.strip_receivers(ProcOwner::Group(g), &repr.name);
                    self.clear_sidechains(KeyTarget::Group(g));
                    true
                }
            },
            // not staged
            AnyId::Track(_) | AnyId::Buffer(_) => false,
            AnyId::Tuning(t) => {
                let was = self.tunings.remove(&t).is_some();
                for g in self.groups.values_mut() {
                    if g.tuning == Some(t) {
                        g.tuning = None;
                    }
                }
                for v in self.voices.values_mut() {
                    if v.tuning == Some(t) {
                        v.tuning = None;
                    }
                }
                was
            }
        };
        self.limbo.retain(|l| l.id != id);
        if there {
            self.free_made(id);
        }
        there
    }

    // ---- removals that wait: voices and groups stay nameable (PKb3) ----

    /// Whether the removal of `id` (a voice or group) waits.
    pub(crate) fn in_limbo(&self, id: AnyId) -> bool {
        self.limbo.iter().any(|l| l.id == id)
    }

    /// Whether a statement that waits is lowered and an earlier waiting line
    /// of the same script (or this statement) marked `id` for removal: it
    /// goes before the line being lowered runs. That line may be in this
    /// submission, or an entry the running script sent before (its
    /// `script_seqs`). A mark from another script doesn't count; when that
    /// one runs is not known.
    pub(crate) fn marked_here(&self, id: AnyId) -> bool {
        self.staging
            && (self.stage_marks.contains(&id)
                || self.stage_log.iter().any(|r| r.marked.contains(&id))
                || self.waiting.iter().any(|w| {
                    self.script_seqs.contains(&w.seq_no)
                        && w.staged.iter().any(|r| r.marked.contains(&id))
                }))
    }

    /// Whether `voice` is gone by the time the line being lowered runs: an
    /// earlier waiting line of this script removes it, or its group (one
    /// that doesn't dissolve). Always false for a line typed now.
    pub(crate) fn gone_here(&self, voice: &VoiceRepr) -> bool {
        self.marked_here(AnyId::Voice(voice.id))
            || self
                .outward(voice.group)
                .any(|g| self.marked_here(AnyId::Group(g.id)) && self.hides_group(g.id))
    }

    /// The same for a process or random value's owner.
    pub(crate) fn owner_gone_here(&self, owner: ProcOwner) -> bool {
        match owner {
            ProcOwner::Voice(v) => self.voices.get(&v).is_some_and(|r| self.gone_here(r)),
            ProcOwner::Group(g) => self.marked_here(AnyId::Group(g)) && self.hides_group(g),
            ProcOwner::Session => false,
        }
    }

    /// Whether a line that waits can't see group `g`: its removal waits.
    pub(crate) fn hides_group(&self, g: GroupId) -> bool {
        self.staging
            && self
                .limbo
                .iter()
                .any(|l| l.id == AnyId::Group(g) && !l.dissolve)
    }

    /// Whether the line being lowered can name group `g`: one that waits not if an
    /// earlier line removes or dissolves it, one typed now not if it isn't made yet.
    pub(crate) fn sees_group(&self, g: GroupId) -> bool {
        match self.staging {
            true => !self.in_limbo(AnyId::Group(g)),
            false => !self.is_pending(AnyId::Group(g)),
        }
    }

    /// The outermost groups there are for the line being lowered: what a waiting
    /// line will make isn't there for one typed now.
    pub(crate) fn outermost_groups(&self) -> Vec<GroupId> {
        // (one whose outer group dissolves by then is one of them)
        let out = |r: &&GroupRepr| {
            let mut around = self.outward(r.parent);
            self.has_group(r.id) && !around.any(|o| self.sees_group(o.id))
        };
        self.groups.values().filter(out).map(|r| r.id).collect()
    }

    /// Whether group `g` is there for the line being lowered: it isn't if a group
    /// around it is removed by then.
    pub(crate) fn has_group(&self, g: GroupId) -> bool {
        self.sees_group(g) && !self.outward(Some(g)).any(|o| self.hides_group(o.id))
    }

    /// Whether a line that waits can see `voice`: its removal, and its
    /// group's, are not waiting. A line typed now sees every voice.
    pub(crate) fn sees_voice(&self, voice: &VoiceRepr) -> bool {
        !self.staging
            || !(self.in_limbo(AnyId::Voice(voice.id))
                || voice.group.is_some_and(|g| self.hides_group(g)))
    }

    /// The voice called `name` whose removal waits (in group `group`, or
    /// anywhere when `None`).
    pub(crate) fn limbo_voice(
        &self,
        name: &str,
        group: Option<Option<GroupId>>,
    ) -> Option<VoiceId> {
        self.limbo.iter().find_map(|l| match l.id {
            AnyId::Voice(v) if l.name == name && group.is_none_or(|g| g == l.group) => Some(v),
            _ => None,
        })
    }

    /// The clock called `name` whose removal waits.
    pub(crate) fn limbo_tempo(&self, name: &str) -> Option<TempoId> {
        self.limbo.iter().find_map(|l| match l.id {
            AnyId::Tempo(t) if l.name == name => Some(t),
            _ => None,
        })
    }

    /// The tuning called `name` whose removal waits.
    pub(crate) fn limbo_tuning(&self, name: &str) -> Option<TuningId> {
        self.limbo.iter().find_map(|l| match l.id {
            AnyId::Tuning(t) if l.name == name => Some(t),
            _ => None,
        })
    }

    /// Whether a line that waits can't see `id` (a seq, lfo, env or clock):
    /// its removal waits.
    pub(crate) fn hidden(&self, id: AnyId) -> bool {
        self.staging && self.in_limbo(id)
    }

    /// The seq, lfo or env `name` of `owner` as the line being lowered sees
    /// it: a line typed now sees one whose removal waits, a line that waits
    /// does not.
    pub(crate) fn proc_named(&self, owner: ProcOwner, name: &str) -> Option<ProcId> {
        if !self.staging
            && let Some(p) = self.limbo_proc(owner, name)
        {
            return Some(p);
        }
        let p = *self.owner_procs(owner)?.get(name)?;
        (!self.hidden(AnyId::Proc(p))).then_some(p)
    }

    /// The clock `name` as the line being lowered sees it.
    pub(crate) fn clock_named(&self, name: &str) -> Option<TempoId> {
        if !self.staging
            && let Some(t) = self.limbo_tempo(name)
        {
            return Some(t);
        }
        let t = *self.context_names.get(name)?;
        (!self.hidden(AnyId::Tempo(t))).then_some(t)
    }

    /// Whether a line that waits can't see the packet `pk`: every seq it
    /// has waits for its removal.
    pub(crate) fn hides_packet(&self, pk: PacketId) -> bool {
        self.staging && self.limbo.iter().any(|l| l.packet == Some(pk))
    }

    /// Removes a seq, lfo or env, or marks it for removal when a line that
    /// waits does it.
    pub(crate) fn remove_proc_view(&mut self, id: ProcId) -> Command {
        if self.staging {
            self.staged_removal(AnyId::Proc(id), false, |es| Ok(es.remove_proc(id)))
                .unwrap_or_else(|_| Command::Batch(BatchArgs { cmds: Vec::new() }))
        } else {
            self.remove_proc(id)
        }
    }

    /// The seq, lfo or env `name` of `owner` whose removal waits.
    pub(crate) fn limbo_proc(&self, owner: ProcOwner, name: &str) -> Option<ProcId> {
        self.limbo.iter().find_map(|l| match l.id {
            AnyId::Proc(p) if l.name == name && l.owner == Some(owner) => Some(p),
            _ => None,
        })
    }

    /// Runs `remove`, which takes `root` (a voice or group) and what goes
    /// with it out of the mirror and answers the commands that do the same in
    /// the engine, for a removal that waits: the mirror is put back as it
    /// was, except that `root` is marked. Its name is out of the maps (a line
    /// that waits sees it gone and may use the name), and it is removed for
    /// real when the line runs, or stays if the line is dropped.
    pub(crate) fn staged_removal<R>(
        &mut self,
        root: AnyId,
        dissolve: bool,
        remove: impl FnOnce(&mut Self) -> CmdResult<R>,
    ) -> CmdResult<R> {
        let saved = self.clone();
        let out = remove(self);
        *self = saved;
        if out.is_ok() {
            self.mark_limbo(root, dissolve);
        }
        out
    }

    fn mark_limbo(&mut self, root: AnyId, dissolve: bool) {
        let (name, group) = match root {
            AnyId::Voice(v) => {
                let Some(repr) = self.voices.get(&v) else {
                    return;
                };
                let (name, group) = (repr.name.clone(), repr.group);
                match group.and_then(|g| self.groups.get_mut(&g)) {
                    Some(g) => {
                        g.member_names.remove(&name);
                    }
                    None => {
                        if self.voice_names.get(&name) == Some(&v) {
                            self.voice_names.remove(&name);
                        }
                    }
                }
                (name, group)
            }
            AnyId::Group(g) => {
                let Some(repr) = self.groups.get(&g) else {
                    return;
                };
                let name = repr.name.clone();
                self.drop_group_name(&name, g);
                (name, None)
            }
            AnyId::Proc(p) => {
                let Some(repr) = self.procs.get(&p) else {
                    return;
                };
                let (name, owner) = (repr.name.clone(), repr.owner);
                self.limbo.push(Limbo {
                    id: root,
                    name,
                    group: None,
                    dissolve: false,
                    owner: Some(owner),
                    packet: None,
                });
                self.stage_marks.push(root);
                return;
            }
            AnyId::Tempo(t) => {
                // an unnamed clock is a voice's or seq's own: it goes with its owner
                let Some(name) = self
                    .context_names
                    .iter()
                    .find(|(_, id)| **id == t)
                    .map(|(n, _)| n.clone())
                else {
                    return;
                };
                self.limbo.push(Limbo {
                    id: root,
                    name,
                    group: None,
                    dissolve: false,
                    owner: None,
                    packet: None,
                });
                self.stage_marks.push(root);
                return;
            }
            AnyId::Tuning(t) => {
                let Some(name) = self.tuning_by_id(t).map(|r| r.name.clone()) else {
                    return;
                };
                self.limbo.push(Limbo {
                    id: root,
                    name,
                    group: None,
                    dissolve: false,
                    owner: None,
                    packet: None,
                });
                self.stage_marks.push(root);
                return;
            }
            _ => return,
        };
        self.limbo.push(Limbo {
            id: root,
            name,
            group,
            dissolve,
            owner: None,
            packet: None,
        });
        self.stage_marks.push(root);
    }

    // The removal of `id` is off: it takes its name back, or `name_` if
    // another object has it now. False if it was not waiting.
    fn unmark(&mut self, id: AnyId) -> bool {
        let Some(i) = self.limbo.iter().position(|l| l.id == id) else {
            return false;
        };
        let l = self.limbo.remove(i);
        match id {
            AnyId::Voice(v) => {
                if !self.voices.contains_key(&v) {
                    return false;
                }
                let group = l.group.filter(|g| self.groups.contains_key(g));
                let name = self.free_name(&l.name, group);
                match group.and_then(|g| self.groups.get_mut(&g)) {
                    Some(g) => {
                        g.member_names.insert(name.clone(), v);
                    }
                    None => {
                        self.voice_names.insert(name.clone(), v);
                    }
                }
                if let Some(r) = self.voices.get_mut(&v) {
                    r.name = name;
                }
                true
            }
            AnyId::Group(g) => {
                if !self.groups.contains_key(&g) {
                    return false;
                }
                // (another group may have the name, in another group)
                let parent = self.groups[&g].parent;
                let other = self.group_names.get(&l.name).copied();
                let apart = |o: GroupId| {
                    let there = self.groups.get(&o).and_then(|r| r.parent);
                    there.is_some() && parent.is_some() && there != parent
                };
                let name = match other.is_some_and(apart) {
                    true => l.name.clone(),
                    false => self.free_name(&l.name, None),
                };
                self.group_names.entry(name.clone()).or_insert(g);
                if let Some(r) = self.groups.get_mut(&g) {
                    r.name = name;
                }
                true
            }
            AnyId::Proc(p) => {
                let Some(owner) = l.owner else {
                    return false;
                };
                if !self.procs.contains_key(&p) {
                    return false;
                }
                // a new seq may have the name by now
                let mut name = l.name.clone();
                if let Some(procs) = self.owner_procs_mut(owner)
                    && procs.get(&name) != Some(&p)
                {
                    while procs.contains_key(&name) {
                        name.push('_');
                    }
                    procs.insert(name.clone(), p);
                }
                if let Some(r) = self.procs.get_mut(&p) {
                    r.name = name;
                }
                true
            }
            AnyId::Tuning(t) => {
                // another tuning may have taken the name by now
                let Some(name) = self.tunings.get(&t).map(|r| r.name.clone()) else {
                    return false;
                };
                let mut name = name;
                while self.tunings.values().any(|r| r.id != t && r.name == name)
                    || self.free_name(&name, None) != name
                {
                    name.push('_');
                }
                if let Some(r) = self.tunings.get_mut(&t) {
                    r.name = name;
                }
                true
            }
            AnyId::Tempo(t) => {
                if !self.tempos.contains_key(&t) {
                    return false;
                }
                if self.context_names.get(&l.name) != Some(&t) {
                    let name = self.free_name(&l.name, None);
                    self.context_names.insert(name, t);
                }
                true
            }
            _ => false,
        }
    }

    // The waiting removal of `id` ran in the engine: it goes from the mirror
    // too. Its warnings were said when the line was typed.
    /// What the engine has to do yet for the removals that waited and ran.
    pub(crate) fn told_removals(&mut self) -> Vec<Command> {
        let mut cmds = Vec::new();
        for t in std::mem::take(&mut self.took) {
            match t {
                Took::Proc(id) if !self.procs.contains_key(&id) => {
                    cmds.push(Command::ProcEdit(super::ProcEditArgs {
                        id,
                        op: super::ProcOp::Remove,
                    }));
                }
                Took::Recv(id) if !self.is_pending(AnyId::Proc(id)) => {
                    if let Some(p) = self.procs.get(&id) {
                        let recv = p.seq.recv.clone();
                        cmds.push(Command::SeqRecv(super::SeqRecvArgs { id, recv }));
                    }
                }
                Took::Clock(id) if !self.tempos.contains_key(&id) => {
                    cmds.push(Command::TempoFree(super::TempoFreeArgs {
                        id,
                        waits: false,
                    }));
                }
                Took::Proc(_) | Took::Recv(_) | Took::Clock(_) => {}
            }
        }
        cmds
    }

    pub(crate) fn apply_removal(&mut self, id: AnyId) {
        if !self.in_limbo(id) {
            return;
        }
        let warnings = std::mem::take(&mut self.warnings);
        let pending = std::mem::take(&mut self.key_gone);
        let dissolve = self.limbo.iter().any(|l| l.id == id && l.dissolve);
        let mut took = Vec::new();
        match id {
            AnyId::Voice(v) => {
                if let Ok(cmd) = self.unload_voice(v) {
                    took_along(&cmd, &mut took);
                }
            }
            AnyId::Group(g) if dissolve => {
                took_along(&super::group::dissolve_group_in(self, g), &mut took);
            }
            AnyId::Group(g) => {
                took_along(&super::group::remove_group_in(self, g), &mut took);
            }
            AnyId::Proc(p) => {
                let packet = self
                    .limbo
                    .iter()
                    .find(|l| l.id == id)
                    .and_then(|l| l.packet);
                let _ = self.remove_proc(p);
                if let Some(pk) = packet
                    && self.packets.get(&pk).is_some_and(|k| k.seqs.is_empty())
                {
                    self.packets.remove(&pk);
                }
            }
            AnyId::Tempo(t) => {
                self.tempos.remove(&t);
                self.context_names.retain(|_, c| *c != t);
                self.ids.tempos.free(t);
            }
            AnyId::Tuning(t) => self.drop_tuning(t),
            _ => {}
        }
        self.took.extend(took);
        self.limbo.retain(|l| l.id != id);
        // the removal's other warnings were said when its line was typed; a
        // comp losing its key is only known now
        self.warnings = warnings;
        for (_, _, msg) in std::mem::replace(&mut self.key_gone, pending) {
            self.push_note(format!("{} {msg}", Code::KeyGone));
        }
    }

    /// Removes a voice with what it owns, or marks it for removal when a
    /// line that waits does it (`unload_voice`).
    pub(crate) fn remove_voice(&mut self, voice: VoiceId) -> CmdResult<Command> {
        if self.staging {
            self.staged_removal(AnyId::Voice(voice), false, |es| es.unload_voice(voice))
        } else {
            self.unload_voice(voice)
        }
    }

    // `name`, or `name_` and so on if another voice has it
    pub(crate) fn free_name(&self, name: &str, group: Option<GroupId>) -> String {
        let mut name = name.to_string();
        loop {
            let taken = match group.and_then(|g| self.groups.get(&g)) {
                Some(g) => {
                    g.member_names.contains_key(&name) || self.voice_names.contains_key(&name)
                }
                None => {
                    // (one that isn't made yet gives this one its name)
                    let has = |g: &super::GroupRepr| {
                        let v = g.member_names.get(&name);
                        v.is_some_and(|v| !self.is_pending(AnyId::Voice(*v)))
                    };
                    self.groups.values().any(has)
                        || self.voice_names.contains_key(&name)
                        || self.context_names.contains_key(&name)
                        || self.group_names.contains_key(&name)
                }
            };
            if !taken {
                return name;
            }
            name.push('_');
        }
    }

    /// Records the scheduled entries of a line that is being sent. `cmd` is
    /// the line's command (a `Schedule`, a `Batch` of them, or any command
    /// that holds some). Every `Schedule` in the tree gets the next number,
    /// outermost first, and a record of what it names.
    ///
    /// Until then `seq_no` is how many of the filed statements the entry itself
    /// holds: they are filed in the order the entries come in.
    pub(crate) fn note_scheduled(&mut self, text: &str, cmd: &mut Command) {
        self.note_scheduled_in(text, cmd, None, self.sched_sent);
        self.stage_done();
    }

    /// The first `n` of the filed statements are in no entry: they ran.
    pub(crate) fn note_ran(&mut self, n: u64) {
        let n = (n as usize).min(self.stage_log.len());
        for rec in self.stage_log.drain(..n).collect::<Vec<_>>() {
            self.finish_staged(&rec);
        }
    }

    // `first` is the number of the first entry of what is being sent
    fn note_scheduled_in(
        &mut self,
        text: &str,
        cmd: &mut Command,
        parent: Option<u64>,
        first: u64,
    ) {
        match cmd {
            Command::Schedule(_) => {
                let seq_no = self.note_entry(text, cmd, parent, first);
                if let Command::Schedule(args) = cmd {
                    self.note_scheduled_in(text, &mut args.cmd, Some(seq_no), first);
                }
            }
            Command::Batch(args) => {
                for c in &mut args.cmds {
                    self.note_scheduled_in(text, c, parent, first);
                }
            }
            _ => {}
        }
    }

    /// Records the entries of a script segment sent early (PKb): `cmd` is
    /// its outer `Schedule` (due `AfterMark`), whose body is a `Batch` with
    /// one nested entry per line of the segment, in order; `texts` are those
    /// lines as written. Numbers like `note_scheduled`, but each line's
    /// records carry that line's text, so a dropped line is named. Returns
    /// the outer entry's number.
    pub(crate) fn note_segment(
        &mut self,
        wait_text: &str,
        texts: &[String],
        cmd: &mut Command,
    ) -> u64 {
        let seq_no = self.note_entry(wait_text, cmd, None, self.sched_sent);
        let Command::Schedule(args) = cmd else {
            return seq_no;
        };
        let Command::Batch(body) = &mut *args.cmd else {
            return seq_no;
        };
        let mut texts = texts.iter();
        for c in &mut body.cmds {
            let text = if matches!(c, Command::Schedule(_)) {
                texts.next().map_or(wait_text, String::as_str)
            } else {
                wait_text
            };
            self.note_scheduled_in(text, c, Some(seq_no), seq_no);
        }
        self.stage_done();
        seq_no
    }

    // the record of one `Schedule`: gives it the next number
    fn note_entry(
        &mut self,
        text: &str,
        cmd: &mut Command,
        parent: Option<u64>,
        first: u64,
    ) -> u64 {
        self.unwatch_removed(cmd, first);
        let mut found = Vec::new();
        let free = matches!(&*cmd, Command::Schedule(a)
            if super::holds_no_statement(&a.cmd));
        if free {
            // a head, tail or wait names only its clock, or what its `thenif`
            // watches: the statements nested in it have records of their own
            if let Command::Schedule(a) = &*cmd {
                match &a.when {
                    WhenSpec::At { tempo, .. }
                    | WhenSpec::After { tempo, .. }
                    | WhenSpec::AfterMark { tempo, .. } => found.push(AnyId::Tempo(*tempo)),
                    WhenSpec::AfterGlides { watch } => {
                        for w in watch.iter().flat_map(|w| w.iter()) {
                            glide_ids(w.glide, &mut |id| {
                                if !found.contains(&id) {
                                    found.push(id);
                                }
                            });
                        }
                    }
                }
            }
        } else {
            visit_ids(cmd, &mut |id| {
                if !found.contains(&id) {
                    found.push(id);
                }
            });
        }
        // a `thenif` watching a range glide is recorded under the random
        // value's owner, not the value: when the value is ended the engine
        // says which parameter was set (W105), and only the owner's going
        // drops the line here (W103)
        if let Command::Schedule(a) = &*cmd
            && let WhenSpec::AfterGlides { watch: Some(watch) } = &a.when
        {
            for w in watch.iter() {
                if let GlideRef::Proc {
                    id,
                    setting: ProcSetting::Rnd(owner),
                } = w.glide
                {
                    found.retain(|named| *named != AnyId::Proc(id));
                    let owner = match owner {
                        ProcOwner::Voice(v) => Some(AnyId::Voice(v)),
                        ProcOwner::Group(g) => Some(AnyId::Group(g)),
                        ProcOwner::Session => None,
                    };
                    found.extend(owner.filter(|o| !found.contains(o)));
                }
            }
        }
        let ids = found.into_iter().map(|id| (id, self.name_of(id))).collect();
        let Command::Schedule(args) = cmd else {
            return self.sched_sent;
        };
        let held = (args.seq_no as usize).min(self.stage_log.len());
        let staged = self.stage_log.drain(..held).collect();
        let mut keys = Vec::new();
        key_sets(&args.cmd, &mut keys);
        let mut fm_ids = Vec::new();
        fm_modulator_ids(&args.cmd, &mut fm_ids);
        let watch = match &args.when {
            WhenSpec::AfterGlides { watch: Some(w) } => &w[..],
            _ => &[],
        };
        let watched = watch.iter().map(|w| self.glide_name(w.glide)).collect();
        let seq_no = self.sched_sent;
        args.seq_no = seq_no;
        let nested = |p| self.waiting.iter().any(|w| w.seq_no == p && w.timer);
        let timer =
            args.script.is_some_and(|s| s >= super::TIMER_BASE) || parent.is_some_and(nested);
        self.waiting.push(WaitingLine {
            seq_no,
            parent,
            text: text.to_string(),
            ids,
            watched,
            fm_ids,
            staged,
            keys,
            timer,
        });
        self.sched_sent += 1;
        seq_no
    }

    // Takes out of a `thenif`'s watch the objects its line removes (with
    // whatever goes with them): gone from the mirror already, or marked by an
    // entry before this one, from number `first` on.
    fn unwatch_removed(&self, cmd: &mut Command, first: u64) {
        let Command::Schedule(args) = cmd else {
            return;
        };
        let WhenSpec::AfterGlides { watch } = &mut args.when else {
            return;
        };
        let Some(list) = watch.take() else {
            return;
        };
        let mut list = list.into_vec();
        // a voice or group whose removal waits is only marked: take those
        // out of a copy, to see what goes with them
        let marked: Vec<AnyId> = self
            .waiting
            .iter()
            .filter(|line| line.seq_no >= first)
            .flat_map(|line| &line.staged)
            .flat_map(|s| s.marked.iter().copied())
            .collect();
        let without = (!marked.is_empty()).then(|| {
            let mut copy = self.clone();
            copy.lay_plans();
            for id in marked {
                copy.apply_removal(id);
            }
            copy
        });
        let left = without.as_ref().unwrap_or(self);
        list.retain(|w| match w.glide {
            // a clock nobody named belongs to its object, which is watched:
            // moving that off it isn't a failure of the line
            GlideRef::Object(id @ AnyId::Tempo(t)) => {
                left.has_object(id)
                    && (left.context_names.values().any(|c| *c == t) || left.in_limbo(id))
            }
            GlideRef::Object(id) => left.has_object(id),
            _ => true,
        });
        *watch = (!list.is_empty()).then(|| list.into_boxed_slice());
    }

    // whether a waiting line removes `id`, itself or with the group or voice
    // it is part of
    fn is_going(&self, id: AnyId) -> bool {
        self.in_limbo(id)
            || match id {
                AnyId::Voice(v) => self.voices.get(&v).is_some_and(|r| {
                    let mut around = self.outward(r.group);
                    around.any(|g| self.in_limbo(AnyId::Group(g.id)))
                }),
                AnyId::Group(g) => {
                    let mut around = self.outward(Some(g));
                    around.any(|g| self.in_limbo(AnyId::Group(g.id)))
                }
                AnyId::Proc(p) => self.procs.get(&p).is_some_and(|r| match r.owner {
                    ProcOwner::Voice(v) => self.is_going(AnyId::Voice(v)),
                    ProcOwner::Group(g) => self.is_going(AnyId::Group(g)),
                    ProcOwner::Session => false,
                }),
                _ => false,
            }
    }

    pub(crate) fn has_object(&self, id: AnyId) -> bool {
        match id {
            AnyId::Voice(v) => self.voices.contains_key(&v),
            AnyId::Group(g) => self.groups.contains_key(&g),
            AnyId::Tempo(t) => self.tempos.contains_key(&t),
            AnyId::Proc(p) => self.procs.contains_key(&p),
            AnyId::Track(t) => self.tracks.values().any(|r| r.id == t),
            AnyId::Buffer(b) => self.buffers.values().any(|r| r.id == b),
            AnyId::Tuning(t) => self.tuning_by_id(t).is_some(),
            AnyId::Fx { owner, id } => self.fx_list(owner).iter().any(|f| f.id == id),
            AnyId::Wave { voice, id } => self.wave_list(voice).iter().any(|w| w.id == id),
        }
    }

    /// What a glide is called in a message: `kick.gain`, `drums.gain`.
    pub(crate) fn glide_name(&self, glide: GlideRef) -> String {
        match glide {
            GlideRef::Object(id) => self.name_of(id),
            GlideRef::Voice { voice, param } => {
                format!("{}.{}", self.name_of(AnyId::Voice(voice)), param.name())
            }
            GlideRef::Group(g) => format!("{}.gain", self.name_of(AnyId::Group(g))),
            GlideRef::Tempo(t) => format!("{}.rate", self.name_of(AnyId::Tempo(t))),
            GlideRef::Fx { owner, id, param } => {
                let owner_name = match owner {
                    FxOwner::Voice(v) => self.name_of(AnyId::Voice(v)),
                    FxOwner::Group(g) => self.name_of(AnyId::Group(g)),
                };
                let fx = self.name_of(AnyId::Fx { owner, id });
                let param = self
                    .fx_list(owner)
                    .iter()
                    .find(|f| f.id == id)
                    .and_then(|f| own_settings(f.kind.ty).get(usize::from(param)))
                    .map_or("?", |s| s.name);
                format!("{owner_name}.{fx}.{param}")
            }
            GlideRef::Wave { voice, id, param } => {
                let owner = self.name_of(AnyId::Voice(voice));
                let wave = self.name_of(AnyId::Wave { voice, id });
                let param = WaveParam::from_index(param).map_or("?", WaveParam::name);
                format!("{owner}.{wave}.{param}")
            }
            GlideRef::Proc { id, setting } => match setting {
                // a random value has no name: its parameter is what was set
                ProcSetting::Rnd(owner) => self.rnds.get(&id).map_or_else(
                    || "a random value".to_string(),
                    |r| self.owner_path(owner, &r.param),
                ),
                _ => {
                    let name = self.name_of(AnyId::Proc(id));
                    match setting.word() {
                        Some(word) => format!("{name}.{word}"),
                        None => name,
                    }
                }
            },
        }
    }

    /// The W105 text for a `thenif` entry the engine dropped (the engine
    /// reports `watch`: the index of the glide that was cut short, or of what
    /// is gone with `WATCH_GONE`, or `u16::MAX` for something unwatched).
    /// Asked before the entry's `ScheduleFired` is fed to the mirror.
    ///
    /// Empty when the mirror has no record of the entry: it dropped it
    /// itself, and said so then (W103).
    pub fn chain_dropped_text(&self, seq_no: u64, watch: u16) -> String {
        let tail = "the rest of the line was dropped";
        let Some(line) = self.waiting.iter().find(|w| w.seq_no == seq_no) else {
            return String::new();
        };
        let gone = watch & WATCH_GONE != 0;
        let name = |i: u16| line.watched.get(usize::from(i));
        // not made yet rather than gone
        let pending = |n: &str| {
            line.ids
                .iter()
                .any(|(id, name)| name == n && self.is_pending(*id))
        };
        let why = match name(watch & !WATCH_GONE) {
            // something its right side names, which it doesn't watch
            _ if watch == u16::MAX => {
                let names = |is: &dyn Fn(AnyId) -> bool| {
                    let found: Vec<&str> = line
                        .ids
                        .iter()
                        .filter(|(id, _)| is(*id))
                        .map(|(_, name)| name.as_str())
                        .collect();
                    found.join(", ")
                };
                let going = names(&|id| self.in_limbo(id));
                let unmade = names(&|id| self.is_pending(id));
                if !going.is_empty() {
                    format!("{going} is gone")
                } else if !unmade.is_empty() {
                    format!("{unmade} didn't exist yet when it was due")
                } else {
                    "an object it names is gone".to_string()
                }
            }
            Some(n) if gone && pending(n) => format!("{n} didn't exist yet when it was due"),
            // a glide whose object is being removed: name the object
            Some(n) if gone => {
                let object = line.ids.iter().find(|(id, name)| {
                    self.is_going(*id)
                        && n.strip_prefix(name.as_str())
                            .is_some_and(|rest| rest.starts_with('.'))
                });
                format!("{} is gone", object.map_or(n, |(_, name)| name))
            }
            Some(n) => format!("the glide on {n} was cut short"),
            None => "a glide was cut short".to_string(),
        };
        format!("{} thenif: {why}; {tail}", Code::ChainCutShort)
    }

    /// What the object `id` is called, for a message.
    pub(crate) fn name_of(&self, id: AnyId) -> String {
        let named = match id {
            AnyId::Voice(v) => self.display_name(v),
            AnyId::Group(g) => self.group_path(g),
            AnyId::Tempo(t) => self
                .context_names
                .iter()
                .find(|(_, id)| **id == t)
                .map(|(name, _)| name.clone())
                .or_else(|| match self.tempos.get(&t)?.owner {
                    TempoOwner::Voice(v) => self.display_name(v),
                    TempoOwner::Group(g) => self.group_path(g),
                    TempoOwner::Context => None,
                }),
            AnyId::Proc(p) => self.proc_path(p),
            AnyId::Fx { owner, id } => self
                .fx_list(owner)
                .iter()
                .find(|f| f.id == id)
                .map(|f| f.name.clone()),
            AnyId::Wave { voice, id } => self
                .wave_list(voice)
                .iter()
                .find(|w| w.id == id)
                .map(|w| w.name.clone()),
            AnyId::Track(t) => self
                .tracks
                .values()
                .find(|r| r.id == t)
                .map(|r| r.name.clone()),
            AnyId::Buffer(b) => self
                .buffers
                .values()
                .find(|r| r.id == b)
                .map(|r| r.name.clone()),
            AnyId::Tuning(t) => self.tuning_by_id(t).map(|r| r.name.clone()),
        };
        named.unwrap_or_else(|| match id {
            AnyId::Voice(v) => format!("voice #{}", v.0),
            AnyId::Group(g) => format!("group #{}", g.0),
            AnyId::Tempo(t) => format!("clock #{}", t.0),
            AnyId::Proc(p) => format!("seq #{}", p.0),
            AnyId::Track(t) => format!("track #{}", t.0),
            AnyId::Buffer(b) => format!("buffer #{}", b.0),
            AnyId::Tuning(t) => format!("tuning #{}", t.0),
            AnyId::Fx { id, .. } => format!("effect #{id}"),
            AnyId::Wave { id, .. } => format!("wave #{id}"),
        })
    }

    fn take_all_freed(&mut self) -> Vec<AnyId> {
        let ids = &mut self.ids;
        let mut freed: Vec<AnyId> = Vec::new();
        freed.extend(ids.voices.take_freed().into_iter().map(AnyId::Voice));
        freed.extend(ids.groups.take_freed().into_iter().map(AnyId::Group));
        freed.extend(ids.tempos.take_freed().into_iter().map(AnyId::Tempo));
        freed.extend(ids.procs.take_freed().into_iter().map(AnyId::Proc));
        freed.extend(ids.tracks.take_freed().into_iter().map(AnyId::Track));
        freed.extend(ids.buffers.take_freed().into_iter().map(AnyId::Buffer));
        freed.extend(ids.tunings.take_freed().into_iter().map(AnyId::Tuning));
        freed.extend(
            std::mem::take(&mut self.freed_fx)
                .into_iter()
                .map(|(owner, id)| AnyId::Fx { owner, id }),
        );
        freed.extend(
            std::mem::take(&mut self.freed_waves)
                .into_iter()
                .map(|(voice, id)| AnyId::Wave { voice, id }),
        );
        // a removal that waited for something that is gone has nothing to do
        self.limbo.retain(|l| !freed.contains(&l.id));
        freed
    }

    /// The warnings a statement raised: the pipes it emptied (W102), and a
    /// W103 for each waiting line that named something it removed. The
    /// engine drops those lines as it applies the removal, so the mirror
    /// forgets them here.
    pub(crate) fn settle_warnings(&mut self) -> Vec<(Code, String)> {
        let mut warns = std::mem::take(&mut self.warnings);
        // undoing what a dropped line did frees more IDs, which may drop
        // more lines
        loop {
            let more = self.settle_freed(&mut warns);
            if !more {
                break;
            }
        }
        // the comps that lost a key they held (W110)
        warns.extend(
            std::mem::take(&mut self.key_gone)
                .into_iter()
                .map(|(_, _, m)| (Code::KeyGone, m)),
        );
        warns
    }

    // one round of `settle_warnings`; true if undoing made more IDs free
    fn settle_freed(&mut self, warns: &mut Vec<(Code, String)>) -> bool {
        let freed = self.take_all_freed();
        if freed.is_empty() || self.waiting.is_empty() {
            return false;
        }
        let (dropped, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.waiting)
            .into_iter()
            .partition(|w| w.ids.iter().any(|(id, _)| freed.contains(id)));
        // what a dropped entry nested never arrives: forget those too, and
        // say nothing more about them
        let mut gone: Vec<u64> = dropped.iter().map(|w| w.seq_no).collect();
        let mut kept = kept;
        let mut nested = Vec::new();
        while let Some(i) = kept
            .iter()
            .position(|w| w.parent.is_some_and(|p| gone.contains(&p)))
        {
            let line = kept.remove(i);
            gone.push(line.seq_no);
            nested.push(line);
        }
        self.waiting = kept;
        let (roots, inner): (Vec<_>, Vec<_>) = dropped
            .into_iter()
            .partition(|w| w.parent.is_none_or(|p| !gone.contains(&p)));
        let mut again = false;
        for line in roots {
            let mut names: Vec<&str> = Vec::new();
            for (_, name) in line.ids.iter().filter(|(id, _)| freed.contains(id)) {
                if !names.contains(&name.as_str()) {
                    names.push(name);
                }
            }
            let mut said = format!(
                "the waiting line '{}' is dropped (it names {})",
                line.text,
                names.join(", ")
            );
            let mut effects = Vec::new();
            for s in line.staged.into_iter().rev() {
                effects.extend(self.undo(s));
            }
            if !effects.is_empty() {
                said.push_str(&format!("; {}", effects.join(", ")));
                again = true;
            }
            if !line.timer {
                warns.push((Code::WaitingLineDropped, said));
            }
        }
        // lines nested in a dropped one never arrive: what they made and
        // removed is undone too, silently
        for line in inner.into_iter().chain(nested) {
            for s in line.staged.into_iter().rev() {
                again |= !self.undo(s).is_empty();
            }
        }
        again
    }

    /// Output channels of the device.
    pub fn out_channels(&self) -> usize {
        self.out_channels
    }

    /// Where the tracks were loaded from, if known.
    pub fn assets_dir(&self) -> Option<&Path> {
        self.assets_dir.as_deref()
    }

    /// The same for a folder the user named.
    pub(crate) fn name_audio_dir(&mut self, dir: &Path) {
        let dir = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
        if self.audio_dirs.last() != Some(&dir) {
            self.audio_dirs.push(dir.clone());
        }
        self.assets_dir = Some(dir);
    }

    /// Records where the tracks were loaded from.
    pub fn set_assets_dir(&mut self, dir: Option<PathBuf>) {
        self.assets_dir = dir;
    }

    /// `drums`, or `verse.drums` if there is another group called `drums`.
    pub fn group_path(&self, g: GroupId) -> Option<String> {
        let r = self.groups.get(&g)?;
        let mut around = r.parent;
        let mut inside = false;
        if let Some((from, place)) = &self.copying {
            if *from == g {
                return Some(place.clone());
            }
            inside = self.is_within(g, *from);
        }
        if !inside {
            let waits = self.is_pending(AnyId::Group(g));
            let there = |id| self.sees_group(id) || waits && !self.staging;
            let mut others = self.groups.values().filter(|o| o.name == r.name);
            around = around.filter(|_| others.any(|o| o.id != g && there(o.id)));
        }
        Some(match around.and_then(|p| self.group_path(p)) {
            Some(p) => format!("{p}.{}", r.name),
            None => r.name.clone(),
        })
    }

    /// `g` isn't called `name` any more; another group may be.
    pub(crate) fn drop_group_name(&mut self, name: &str, g: GroupId) {
        if self.group_names.get(name) != Some(&g) {
            return;
        }
        self.group_names.remove(name);
        let mut others = self.groups.values().filter(|r| r.name == name && r.id != g);
        let other = others.find(|r| !self.in_limbo(AnyId::Group(r.id)));
        if let Some(o) = other.map(|r| r.id) {
            self.group_names.insert(name.to_string(), o);
        }
    }

    /// `kick` or `g.kick`.
    pub fn display_name(&self, voice: VoiceId) -> Option<String> {
        let v = self.voices.get(&voice)?;
        match v.group.and_then(|g| self.group_path(g)) {
            Some(g) if self.bare != Some(voice) => Some(format!("{g}.{}", v.name)),
            _ => Some(v.name.clone()),
        }
    }

    /// `kick`, or `drums.kick` if another group has a `kick` too.
    pub(crate) fn short_name(&self, voice: VoiceId) -> Option<String> {
        let v = self.voices.get(&voice)?;
        let other = |r: &VoiceRepr| r.name == v.name && r.id != voice;
        let from = self.copying.as_ref().map(|c| c.0);
        let copied = from.is_some_and(|f| v.group.is_some_and(|g| self.is_within(g, f)));
        match copied || self.voices.values().any(other) {
            true => self.display_name(voice),
            false => Some(v.name.clone()),
        }
    }

    pub(crate) fn track(&self, name: &str) -> CmdResult<&TrackRepr> {
        self.tracks.get(name).ok_or_else(|| no_item("track", name))
    }

    // The lookups by name below are the tests' (the language has `lang::names`).

    /// The Voice named "voice" or "group.voice".
    #[cfg(test)]
    pub(crate) fn voice_id(&self, name: &str) -> CmdResult<VoiceId> {
        match split_voice(name)? {
            (None, voice) => self
                .voice_names
                .get(voice)
                .copied()
                .ok_or_else(|| no_voice(voice, None)),
            (Some(group), voice) => {
                let g = self.group_id(group)?;
                self.groups
                    .get(&g)
                    .and_then(|g| g.member_names.get(voice))
                    .copied()
                    .ok_or_else(|| no_voice(voice, Some(group)))
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn group_id(&self, name: &str) -> CmdResult<GroupId> {
        self.group_names
            .get(name)
            .copied()
            .ok_or_else(|| no_item("Group", name))
    }

    /// The session's `main` clock, once `CmdProcessor::boot` has made it.
    pub(crate) fn main_id(&self) -> Option<TempoId> {
        self.context_names.get(MAIN).copied()
    }

    /// A TempoContext's tempo.
    #[cfg(test)]
    pub(crate) fn context_id(&self, name: &str) -> CmdResult<TempoId> {
        self.context_names
            .get(name)
            .copied()
            .ok_or_else(|| no_item("TempoContext", name))
    }

    /// Every object of `kind`, in ID order: every voice (top-level and
    /// grouped), every group, or every tempo context (REQ-006).
    pub fn all_ids(&self, kind: IdKind) -> Vec<Target> {
        match kind {
            IdKind::Voice => self
                .voices
                .values()
                .filter(|v| self.sees_voice(v))
                .map(|v| Target::Voice(v.id))
                .collect(),
            IdKind::Group => self
                .groups
                .keys()
                .filter(|g| !self.hides_group(**g))
                .map(|&g| Target::Group(g))
                .collect(),
            IdKind::Tempo => {
                let mut ids: Vec<TempoId> = self.context_names.values().copied().collect();
                ids.sort_unstable();
                ids.into_iter().map(Target::Tempo).collect()
            }
        }
    }

    /// Removes a voice (top-level or grouped) with its processes and owned
    /// tempos from the mirror and returns the Command that does the same in
    /// the engine (REQ-039 item 4).
    pub(crate) fn unload_voice(&mut self, voice: VoiceId) -> CmdResult<Command> {
        let display = self.display_name(voice).unwrap_or_default();
        // a comp on this voice goes with it: no W110 for it
        self.key_gone
            .retain(|(o, _, _)| *o != FxOwner::Voice(voice));
        let Some(removed) = self.voices.remove(&voice) else {
            return Err(no_item("Voice", &voice.0.to_string()));
        };

        self.limbo.retain(|l| l.id != AnyId::Voice(voice));
        match removed.group.and_then(|g| self.groups.get_mut(&g)) {
            Some(group) => {
                if group.member_names.get(&removed.name) == Some(&voice) {
                    group.member_names.remove(&removed.name);
                }
                group.members.retain(|m| *m != voice);
            }
            None => {
                // the name may be a new voice's by now
                if self.voice_names.get(&removed.name) == Some(&voice) {
                    self.voice_names.remove(&removed.name);
                }
            }
        }

        for proc in removed.procs.values() {
            self.procs.remove(proc);
            self.ids.procs.free(*proc);
        }
        self.drop_rnds_of(ProcOwner::Voice(voice));

        // its own tempo and its processes' own tempos
        let owned: Vec<TempoId> = self
            .tempos
            .values()
            .filter(|t| t.owner == TempoOwner::Voice(voice))
            .map(|t| t.id)
            .collect();
        for tempo in owned {
            self.tempos.remove(&tempo);
            self.ids.tempos.free(tempo);
        }

        self.ids.voices.free(voice);
        // (only a line that waits can name it still: on the clock it heard, if
        // that has a name)
        let heard = Some(removed.tempo).filter(|t| {
            let shared = |r: &super::TempoRepr| r.owner == TempoOwner::Context;
            self.tempos.get(t).is_some_and(shared) && self.main_id() != Some(*t)
        });
        self.forget_clock_of(super::follow::ClockOf::Voice(voice), heard);
        // a comp that listened to it goes back to its own input (W110)
        self.drop_key_refs(KeyTarget::Voice(voice), &display);
        self.drop_packets_of(ProcOwner::Voice(voice));
        // a pipe that named the voice stops naming it
        let mut cmds = self.strip_receivers(ProcOwner::Voice(voice), &removed.name);
        // a buffer that recorded it records the mix instead
        cmds.extend(self.orphan_buffers(BufSource::Voice(voice), &removed.name));
        if cmds.is_empty() {
            return Ok(Command::Unload(UnloadArgs { voice }));
        }
        cmds.push(Command::Unload(UnloadArgs { voice }));
        Ok(Command::Batch(BatchArgs { cmds }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_pool_allocates_up_to_limit() {
        let mut pool = IdPool::<VoiceId>::new(3);
        assert_eq!(pool.alloc(), Some(VoiceId(0)));
        assert_eq!(pool.alloc(), Some(VoiceId(1)));
        assert_eq!(pool.alloc(), Some(VoiceId(2)));
        assert_eq!(pool.alloc(), None);
        assert_eq!(pool.limit(), 3);
    }

    #[test]
    fn id_pool_reuses_freed_lifo() {
        let mut pool = IdPool::<GroupId>::new(4);
        let ids: Vec<GroupId> = (0..4).filter_map(|_| pool.alloc()).collect();
        pool.free(ids[1]);
        pool.free(ids[3]);
        assert_eq!(pool.alloc(), Some(GroupId(3)));
        assert_eq!(pool.alloc(), Some(GroupId(1)));
        assert_eq!(pool.alloc(), None);
    }

    use crate::audio_processing::commands::lang::Code;
    use crate::audio_processing::commands::testing::{lerr, loaded, ok, processor};

    #[test]
    fn all_ids_in_id_order() {
        let mut cp = loaded(&["a", "b", "c", "d"]);
        ok(&mut cp, "remove a");
        ok(&mut cp, "group g2 on 240b { d }");
        ok(&mut cp, "group g1 on 240b { b }");
        ok(&mut cp, "clock y 1b");
        ok(&mut cp, "clock x 1b");
        let es = &cp.engine_state;
        let ids = |kind| es.all_ids(kind);

        // c is top-level; b and d are grouped
        assert_eq!(
            ids(IdKind::Voice),
            [1, 2, 3].map(|v| Target::Voice(VoiceId(v)))
        );
        assert_eq!(
            ids(IdKind::Group),
            [0, 1].map(|g| Target::Group(GroupId(g)))
        );
        let (x, y) = (es.context_id("x").unwrap(), es.context_id("y").unwrap());
        assert!(y < x);
        assert_eq!(ids(IdKind::Tempo), vec![Target::Tempo(y), Target::Tempo(x)]);
        assert!(
            processor(&[])
                .engine_state
                .all_ids(IdKind::Voice)
                .is_empty()
        );
    }

    #[test]
    fn all_is_a_reserved_name() {
        let mut cp = loaded(&["a"]);
        for line in [
            "voice all from \"a\" on 1000ms",
            "group all on 240b { a }",
            "clock all 1b",
            "a { seq all 1 }",
        ] {
            let errs = lerr(&mut cp, line);
            assert!(
                errs.iter().any(|e| e.code == Code::ReservedWord),
                "{line}: {}",
                errs[0]
            );
        }
        assert_eq!(cp.engine_state.ids.groups.live(), 0);
        assert!(cp.engine_state.procs.is_empty());

        // a track called `all` imports as a track, but no voice takes the name
        let mut cp = processor(&["all"]);
        assert!(cp.engine_state.track("all").is_ok());
        let errs = lerr(&mut cp, "voice all from \"all\" on 1000ms");
        assert!(errs.iter().any(|e| e.code == Code::ReservedWord));
    }

    #[test]
    fn id_pool_live_count() {
        let mut pool = IdPool::<TrackId>::new(8);
        assert_eq!(pool.live(), 0);
        let a = pool.alloc().unwrap();
        let _b = pool.alloc().unwrap();
        assert_eq!(pool.live(), 2);
        pool.free(a);
        assert_eq!(pool.live(), 1);
        pool.alloc();
        assert_eq!(pool.live(), 2);
        assert_eq!(TrackId(5).index(), 5);
    }
}
