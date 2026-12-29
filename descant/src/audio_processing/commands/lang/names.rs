//! The session's one namespace (G1): clocks, voices (grouped or not) and
//! groups share it, across kinds (D3).

use super::ast::{Ident, Kind};
use super::errors::{Code, LangErr, Span};
use crate::audio_processing::commands::reprs::{
    BufferId, EngineState, GroupId, PacketId, ProcId, ProcOwner, TempoId, TuningId, VoiceId,
};
use crate::audio_processing::commands::{AnyId, FxOwner, VisId};
use crate::audio_processing::engine::FxKind;
use crate::audio_processing::engine::fx::spec;

/// The source word for the whole mix (`buffer b from=out`).
pub const OUT: &str = "out";

/// What a name stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Named {
    Clock(TempoId),
    Voice(VoiceId),
    Group(GroupId),
    /// A buffer (RECb).
    Buffer(BufferId),
    /// A tuning (TUNa).
    Tuning(TuningId),
    /// Pictures on the screen (VIS).
    Vis(VisId),
    /// A process of a voice or a group (`owner.name`).
    Seq(ProcId),
    /// An lfo of a voice or a group (`owner.name`).
    Lfo(ProcId),
    /// An env of a voice or a group (`owner.name`).
    Env(ProcId),
    /// A packet (`owner.name`, or a top-level name).
    Packet(PacketId),
    /// An effect of a voice (`voice.name`); `kind` is the language kind its
    /// type belongs to (`filter`, `drive`, …).
    Fx {
        owner: FxOwner,
        id: u16,
        kind: Kind,
    },
    /// A wave of a voice (`voice.name`), by its id within the voice.
    Wave {
        voice: VoiceId,
        id: u8,
    },
}

/// The language kind of an effect type: the four filter types are `filter`.
pub fn fx_language_kind(kind: FxKind) -> Kind {
    Kind::Fx(kind.ty)
}

impl Named {
    /// The kind of object this is.
    pub fn kind(self) -> Kind {
        match self {
            Named::Clock(_) => Kind::Clock,
            Named::Voice(_) => Kind::Voice,
            Named::Group(_) => Kind::Group,
            Named::Buffer(_) => Kind::Buffer,
            Named::Tuning(_) => Kind::Tuning,
            Named::Vis(_) => Kind::Vis,
            Named::Seq(_) => Kind::Seq,
            Named::Lfo(_) => Kind::Lfo,
            Named::Env(_) => Kind::Env,
            Named::Packet(_) => Kind::Packet,
            Named::Fx { kind, .. } => kind,
            Named::Wave { .. } => Kind::Wave,
        }
    }
}

/// The word for what `kind` is, for messages: "a voice".
pub fn article(kind: Kind) -> &'static str {
    match kind {
        Kind::Clock => "a clock",
        Kind::Voice => "a voice",
        Kind::Group => "a group",
        Kind::Track => "a track",
        Kind::Seq => "a seq",
        Kind::Packet => "a packet",
        Kind::Lfo => "an lfo",
        Kind::Env => "an env",
        Kind::Fx(t) => spec(t).article,
        Kind::Wave => "a wave",
        Kind::Buffer => "a buffer",
        Kind::Tuning => "a tuning",
        Kind::Vis => "a vis",
        Kind::Morph => "a morph",
    }
}

// a process by what it is: a seq, an lfo or an env
fn proc_named(es: &EngineState, p: ProcId) -> Named {
    match es.procs.get(&p) {
        Some(r) if r.lfo.is_some() => Named::Lfo(p),
        Some(r) if r.env.is_some() => Named::Env(p),
        _ => Named::Seq(p),
    }
}

// The voice `name` in `group` (`None`: in no group). A line typed now sees one
// whose removal waits under its old name, before any other; a line that waits
// sees it gone (PKb3).
fn voice_in(es: &EngineState, group: Option<GroupId>, name: &str) -> Option<VoiceId> {
    if !es.staging
        && let Some(v) = es.limbo_voice(name, Some(group))
    {
        return Some(v);
    }
    let v = match group {
        Some(g) => *es.groups.get(&g)?.member_names.get(name)?,
        None => *es.voice_names.get(name)?,
    };
    // what a waiting line makes doesn't hide what is there
    if !es.staging
        && es.is_pending(AnyId::Voice(v))
        && let Some(there) = es.playing_voice(name, Some(group))
    {
        return Some(there);
    }
    Some(v)
}

/// The voices called `name`: the one in no group, or else one per group that
/// plays it (GROUPS), in the order of the groups. (Both are there only while
/// a line that puts one in a group is lowered: then it means that one.)
pub fn voices_named(es: &EngineState, name: &str) -> Vec<VoiceId> {
    let pending = |v: &VoiceId| !es.staging && es.is_pending(AnyId::Voice(*v));
    let top = voice_in(es, None, name);
    if let Some(v) = top
        && !pending(&v)
    {
        return vec![v];
    }
    let mut all: Vec<VoiceId> = (es.groups.keys())
        .filter(|g| !es.hides_group(**g))
        .filter_map(|g| voice_in(es, Some(*g), name))
        .collect();
    if all.iter().any(|v| !pending(v)) {
        all.retain(|v| !pending(v));
    } else if let Some(v) = top {
        return vec![v];
    }
    // one whose group went, but whose own removal waits still
    if all.is_empty() && !es.staging {
        all.extend(es.limbo_voice(name, None));
    }
    all
}

/// The one voice called `name`; an error if several groups have one.
fn voice_named(es: &EngineState, id: &Ident) -> Result<Option<VoiceId>, LangErr> {
    match voices_named(es, &id.name).as_slice() {
        [] => Ok(None),
        [v] => Ok(Some(*v)),
        several => {
            if !es.staging && es.is_pending(AnyId::Voice(several[0])) {
                return Err(not_yet(&id.name, id.span));
            }
            Err(ambiguous(es, id, several))
        }
    }
}

fn listed(names: Vec<String>, last: &str) -> String {
    match names.split_last() {
        Some((end, rest)) if !rest.is_empty() => format!("{} {last} {end}", rest.join(", ")),
        _ => names.concat(),
    }
}

// E304: only one can be meant, and `several` have the name
fn ambiguous(es: &EngineState, id: &Ident, several: &[VoiceId]) -> LangErr {
    let group = |v: &VoiceId| es.group_path(es.voices.get(v)?.group?);
    let groups = several.iter().filter_map(group);
    let paths = several.iter().filter_map(|v| es.display_name(*v));
    LangErr::new(
        Code::AmbiguousPath,
        id.span,
        format!(
            "'{}' is in {}: say {}",
            id.name,
            listed(groups.collect(), "and"),
            listed(paths.collect(), "or")
        ),
    )
}

// the same for a group, with what `path` says after it
fn ambiguous_group(es: &EngineState, id: &Ident, several: &[GroupId], rest: &[Ident]) -> LangErr {
    let around = |g: &GroupId| es.group_path(es.groups.get(g)?.parent?);
    let rest: String = rest.iter().map(|i| format!(".{}", i.name)).collect();
    let paths = several.iter().filter_map(|g| es.group_path(*g));
    let paths: Vec<String> = paths.map(|p| format!("{p}{rest}")).collect();
    LangErr::new(
        Code::AmbiguousPath,
        id.span,
        format!(
            "'{}' is in {}: say {}",
            id.name,
            listed(several.iter().filter_map(around).collect(), "and"),
            listed(paths, "or")
        ),
    )
}

// those of `ids` that the line being lowered sees: what a waiting line makes
// doesn't hide what is there
fn there(es: &EngineState, ids: impl Iterator<Item = GroupId>) -> Vec<GroupId> {
    let mut all: Vec<GroupId> = ids.collect();
    if es.staging || all.iter().any(|g| es.sees_group(*g)) {
        all.retain(|g| es.sees_group(*g));
    }
    all
}

/// The groups called `name`: the one in no group, or else one per group that
/// has it, in the order they were made. `verse.drums`, in one word, is what the
/// path of one of several is made into (`EngineState::group_path`).
pub fn groups_named(es: &EngineState, name: &str) -> Vec<GroupId> {
    if let Some((outer, name)) = name.rsplit_once('.') {
        let outer = groups_named(es, outer);
        let inside = |p: Option<GroupId>| p.is_some_and(|p| outer.contains(&p));
        let all = (es.groups.values()).filter(|r| r.name == name && inside(r.parent));
        return there(es, all.map(|r| r.id));
    }
    let all = es.groups.values().filter(|r| r.name == name);
    let all = there(es, all.map(|r| r.id));
    let alone = |g: &&GroupId| es.groups.get(g).is_some_and(|r| r.parent.is_none());
    match all.iter().find(alone) {
        Some(g) => vec![*g],
        None => all,
    }
}

// The groups that the first words of `path` name, and how many words those are:
// all of `harmony.stabs`, two of `harmony.stabs.s1`.
fn groups_at(es: &EngineState, path: &[Ident]) -> (Vec<GroupId>, usize) {
    let Some(first) = path.first() else {
        return (Vec::new(), 0);
    };
    let mut at = groups_named(es, &first.name);
    if at.is_empty() {
        return (at, 0);
    }
    let mut n = 1;
    while let Some(next) = path.get(n) {
        // (a voice or a process of the group comes first)
        let own = |g: GroupId| {
            voice_in(es, Some(g), &next.name).is_some()
                || es.proc_named(ProcOwner::Group(g), &next.name).is_some()
        };
        let inside = |p: Option<GroupId>| p.is_some_and(|p| at.contains(&p) && !own(p));
        let inner = (es.groups.values()).filter(|r| r.name == next.name && inside(r.parent));
        let inner = there(es, inner.map(|r| r.id));
        if inner.is_empty() {
            break;
        }
        at = inner;
        n += 1;
    }
    (at, n)
}

fn group_word(es: &EngineState, g: GroupId, span: Span) -> Ident {
    let name = es.group_path(g).unwrap_or_default();
    Ident { name, span }
}

/// `path` without the groups in front that aren't needed: `stabs.s1` for
/// `harmony.stabs.s1`, if `stabs` is only in `harmony`. If there are others,
/// `harmony.stabs` becomes one word. Of a path that names a group
/// (`harmony.stabs`) it leaves that.
pub fn shorten(es: &EngineState, path: &[Ident]) -> Vec<Ident> {
    let (at, n) = groups_at(es, path);
    let [g] = at.as_slice() else {
        return path.to_vec();
    };
    let group = group_word(es, *g, path[n - 1].span);
    std::iter::once(group)
        .chain(path[n..].iter().cloned())
        .collect()
}

/// `path`, or if it names a voice or a group that several groups have, one for
/// each: `drums.stab.lo` and `dub.stab.lo` for `stab.lo`. Those that have no
/// `lo` are left out, unless none has.
pub fn spread(es: &EngineState, path: &[Ident]) -> Vec<Vec<Ident>> {
    let those_with = |all: Vec<Vec<Ident>>| {
        let has = |p: &&Vec<Ident>| groups_at(es, p).0.len() < 2 && lookup(es, p).is_ok();
        let some: Vec<Vec<Ident>> = all.iter().filter(has).cloned().collect();
        if some.is_empty() { all } else { some }
    };
    let (groups, n) = groups_at(es, path);
    if groups.len() > 1 {
        let (at, rest) = (path[n - 1].span, &path[n..]);
        let one = |g: &GroupId| {
            // (`verse.drums` stays two words: `ungroup` takes it out of `verse`)
            let outer = es
                .groups
                .get(g)
                .and_then(|r| Some((r.parent?, r.name.clone())));
            let head = match outer {
                Some((p, name)) if n > 1 && rest.is_empty() => {
                    vec![group_word(es, p, at), Ident { name, span: at }]
                }
                _ => vec![group_word(es, *g, at)],
            };
            head.into_iter().chain(rest.iter().cloned()).collect()
        };
        let all: Vec<Vec<Ident>> = groups.iter().map(one).collect();
        return if rest.is_empty() {
            all
        } else {
            those_with(all)
        };
    }
    // (so does `harmony.stabs`)
    let short = shorten(es, path);
    let path = if short.len() > 1 { &short } else { path };
    let alone = || vec![path.to_vec()];
    let (first, more) = match path {
        [one] => (one, false),
        [first, _] => (first, true),
        _ => return alone(),
    };
    if clock_named(es, &first.name).is_some()
        || more && (!groups.is_empty() || es.vis_named(&first.name).is_some())
    {
        return alone();
    }
    let voices = voices_named(es, &first.name);
    if voices.len() < 2 {
        return alone();
    }
    let all: Vec<Vec<Ident>> = (voices.iter())
        .filter_map(|v| es.voices.get(v)?.group)
        .map(|g| {
            let group = group_word(es, g, first.span);
            std::iter::once(group).chain(path.iter().cloned()).collect()
        })
        .collect();
    if more { those_with(all) } else { all }
}

/// `lookup` for a name in what `owner` holds (a pipe, a sidechain): there its
/// own name is itself, and one of a group's members is that member.
pub fn lookup_from(es: &EngineState, owner: ProcOwner, path: &[Ident]) -> Result<Named, LangErr> {
    if let [one] = path
        && clock_named(es, &one.name).is_none()
    {
        if let Some(v) = own_voice(es, owner, &one.name) {
            return Ok(Named::Voice(v));
        }
        if let ProcOwner::Group(g) = owner
            && es.groups.get(&g).is_some_and(|r| r.name == one.name)
        {
            return Ok(Named::Group(g));
        }
    }
    lookup(es, path)
}

/// The voice that `name` means in what `owner` holds before any other.
pub fn own_voice(es: &EngineState, owner: ProcOwner, name: &str) -> Option<VoiceId> {
    match owner {
        ProcOwner::Voice(v) => (es.voices.get(&v)?.name == name).then_some(v),
        ProcOwner::Group(g) => {
            voice_in(es, Some(g), name).filter(|v| es.staging || !es.is_pending(AnyId::Voice(*v)))
        }
        ProcOwner::Session => None,
    }
}

/// The member `name` of `group`.
pub fn member_named(es: &EngineState, group: GroupId, name: &str) -> Option<VoiceId> {
    voice_in(es, Some(group), name)
}

/// The one group that `id` names, with what the path says after it; an error if
/// several groups have one.
fn group_named(es: &EngineState, id: &Ident, rest: &[Ident]) -> Result<Option<GroupId>, LangErr> {
    match groups_named(es, &id.name).as_slice() {
        [] => Ok(None),
        [g] => Ok(Some(*g)),
        several => {
            if !es.staging && es.is_pending(AnyId::Group(several[0])) {
                return Err(not_yet(&id.name, id.span));
            }
            Err(ambiguous_group(es, id, several, rest))
        }
    }
}

fn clock_named(es: &EngineState, name: &str) -> Option<TempoId> {
    es.clock_named(name)
}

fn packet_named(es: &EngineState, owner: ProcOwner, name: &str) -> Option<PacketId> {
    es.packet_of(owner, name).filter(|pk| !es.hides_packet(*pk))
}

/// Every name in the session: clocks, voices (grouped or not) and groups.
pub fn all_names(es: &EngineState) -> Vec<&str> {
    let mut names: Vec<&str> = es.context_names.keys().map(String::as_str).collect();
    names.extend(es.voices.values().map(|v| v.name.as_str()));
    names.extend(es.group_names.keys().map(String::as_str));
    names.extend(es.buffers.keys().map(String::as_str));
    names.extend(
        es.tunings
            .values()
            .map(|t| t.name.as_str())
            .filter(|n| es.tuning_named(n).is_some()),
    );
    names.extend(es.vis_list().iter().map(|v| v.name.as_str()));
    names.extend(es.session_procs.keys().map(String::as_str));
    names.extend(
        es.packets
            .values()
            .filter(|p| p.owner == ProcOwner::Session)
            .map(|p| p.name.as_str()),
    );
    names.sort_unstable();
    names.dedup();
    names
}

/// What `path` names: one segment searches clocks, voices and groups; two
/// segments are `group.voice` (which must agree with the voice's group,
/// E304), `group.process` or `voice.process`; three are `group.voice.process`.
/// The groups around the first may be written in front (`shorten`).
pub fn lookup(es: &EngineState, path: &[Ident]) -> Result<Named, LangErr> {
    let path = &shorten(es, path)[..];
    // of several groups the one that has it
    let (groups, n) = groups_at(es, path);
    if groups.len() > 1 && n < path.len() {
        let found = spread(es, path);
        let single = |p: &Vec<Ident>| groups_at(es, p).0.len() < 2;
        return match found.as_slice() {
            [one] if single(one) => lookup(es, one),
            [first, ..] => {
                if single(first) {
                    lookup(es, first)?;
                }
                Err(ambiguous_group(es, &path[n - 1], &groups, &path[n..]))
            }
            [] => Err(unknown(es, &path[0])),
        };
    }
    if groups.len() > 1 && n > 1 {
        return Err(ambiguous_group(es, &path[n - 1], &groups, &[]));
    }
    let named = lookup_any(es, path)?;
    // a line that waits may name what another waiting line makes; one typed
    // now may not
    if !es.staging && es.is_pending(any_id(named)) {
        // nor may it hide the vis that has the name until then
        if let [one] = path
            && let Some(v) = es.vis_named(&one.name)
        {
            return Ok(Named::Vis(v.id));
        }
        // a voice that plays may have the name still
        let there = match path {
            [one] => es.playing_voice(&one.name, None),
            [first, second] => (groups_named(es, &first.name).first())
                .and_then(|g| es.playing_voice(&second.name, Some(Some(*g)))),
            _ => None,
        };
        if let Some(v) = there {
            return Ok(Named::Voice(v));
        }
        let span = path
            .first()
            .zip(path.last())
            .map(|(a, b)| a.span.to(b.span))
            .unwrap_or_default();
        let text: Vec<&str> = path.iter().map(|i| i.name.as_str()).collect();
        return Err(not_yet(&text.join("."), span));
    }
    Ok(named)
}

// whether nothing there is has the name
fn unknown_yet(es: &EngineState, id: &Ident) -> bool {
    !all_names(es).contains(&id.name.as_str())
}

/// `sky.morph`: the vis whose morph `path` names.
pub fn morph_of(es: &EngineState, path: &[Ident]) -> Option<VisId> {
    match path {
        [vis, morph] if morph.name == "morph" => es.vis_named(&vis.name).map(|v| v.id),
        _ => None,
    }
}

/// Whether `id` is a name that only a waiting line's vis will have. It gives
/// way to one typed now.
pub fn only_vis_waits(es: &EngineState, id: &Ident) -> bool {
    lookup_any(es, std::slice::from_ref(id)).is_err_and(|e| e.code == Code::NotCreatedYet)
}

fn not_yet(name: &str, span: Span) -> LangErr {
    LangErr::new(
        Code::NotCreatedYet,
        span,
        format!("'{name}' doesn't exist yet (a waiting line creates it)"),
    )
    .with_hint("name it in a line that waits too, or wait for it")
}

/// The ID a name stands for.
pub fn any_id(named: Named) -> AnyId {
    match named {
        Named::Clock(t) => AnyId::Tempo(t),
        Named::Voice(v) => AnyId::Voice(v),
        Named::Group(g) => AnyId::Group(g),
        Named::Buffer(b) => AnyId::Buffer(b),
        Named::Tuning(t) => AnyId::Tuning(t),
        Named::Seq(p) | Named::Lfo(p) | Named::Env(p) => AnyId::Proc(p),
        // packets and vis objects live in the mirror only
        Named::Packet(_) | Named::Vis(_) => AnyId::Tempo(TempoId(u32::MAX)),
        Named::Fx { owner, id, .. } => AnyId::Fx { owner, id },
        Named::Wave { voice, id } => AnyId::Wave { voice, id },
    }
}

fn lookup_any(es: &EngineState, path: &[Ident]) -> Result<Named, LangErr> {
    match path {
        [one] => {
            let name = one.name.as_str();
            if let Some(t) = clock_named(es, name) {
                Ok(Named::Clock(t))
            } else if let Some(v) = voice_named(es, one)? {
                Ok(Named::Voice(v))
            } else if let Some(g) = group_named(es, one, &[])? {
                Ok(Named::Group(g))
            } else if let Some(b) = es.buffers.get(name) {
                Ok(Named::Buffer(b.id))
            } else if let Some(t) = es.tuning_named(name) {
                Ok(Named::Tuning(t))
            } else if let Some(v) = es.vis_named(name) {
                Ok(Named::Vis(v.id))
            } else if let Some(p) = es.proc_named(ProcOwner::Session, name) {
                Ok(Named::Seq(p))
            } else if let Some(p) = packet_named(es, ProcOwner::Session, name) {
                Ok(Named::Packet(p))
            } else if !es.staging && es.vis_waits(name) {
                Err(not_yet(name, one.span))
            } else {
                Err(unknown(es, one))
            }
        }
        [first, second]
            if es.vis_named(&first.name).is_some()
                || (!es.staging && es.vis_waits(&first.name) && unknown_yet(es, first)) =>
        {
            let at = first.span.to(second.span);
            Err(if es.vis_named(&first.name).is_none() {
                not_yet(&first.name, first.span)
            } else {
                LangErr::new(
                    Code::UnknownName,
                    at,
                    format!("a vis has no part '{}'", second.name),
                )
            })
        }
        [first, second] => {
            let Some(g) = group_named(es, first, std::slice::from_ref(second))? else {
                if clock_named(es, &first.name).is_some() {
                    return Err(LangErr::new(
                        Code::AmbiguousPath,
                        first.span,
                        format!("'{}' is a clock, not a group", first.name),
                    ));
                }
                if !voices_named(es, &first.name).is_empty() {
                    // `voice.name` is a process path, unless the second part
                    // is a voice
                    if !voices_named(es, &second.name).is_empty() {
                        return Err(LangErr::new(
                            Code::AmbiguousPath,
                            first.span,
                            format!("'{}' is a voice, not a group", first.name),
                        ));
                    }
                    if let Some(v) = voice_named(es, first)? {
                        return process_of(es, v, first, second);
                    }
                }
                let groups = es.group_names.keys().map(String::as_str);
                return Err(LangErr::new(
                    Code::UnknownName,
                    first.span,
                    format!("unknown group '{}'", first.name),
                )
                .with_suggestion(&first.name, groups));
            };
            let members = &es.groups[&g].member_names;
            if let Some(v) = member_named(es, g, &second.name) {
                return Ok(Named::Voice(v));
            }
            // `group.name` is a seq of the group, if it has one by that name
            if let Some(p) = es.proc_named(ProcOwner::Group(g), &second.name) {
                return Ok(proc_named(es, p));
            }
            if let Some(p) = packet_named(es, ProcOwner::Group(g), &second.name) {
                return Ok(Named::Packet(p));
            }
            // or an effect on the group's mix
            if let Some(f) = es.groups[&g].fx.iter().find(|f| f.name == second.name) {
                return Ok(Named::Fx {
                    owner: FxOwner::Group(g),
                    id: f.id,
                    kind: fx_language_kind(f.kind),
                });
            }
            if !voices_named(es, &second.name).is_empty() {
                return Err(LangErr::new(
                    Code::AmbiguousPath,
                    second.span,
                    format!("'{}' is not in group '{}'", second.name, first.name),
                ));
            }
            let known = members
                .keys()
                .chain(es.groups[&g].procs.keys())
                .chain(es.groups[&g].fx.iter().map(|f| &f.name));
            Err(LangErr::new(
                Code::UnknownName,
                second.span,
                format!("unknown name '{}' in group '{}'", second.name, first.name),
            )
            .with_suggestion(&second.name, known.map(String::as_str)))
        }
        [group, voice, process] => match lookup_any(es, &[group.clone(), voice.clone()])? {
            Named::Voice(v) => process_of(es, v, voice, process),
            _ => Err(LangErr::new(
                Code::AmbiguousPath,
                voice.span,
                format!("'{}.{}' is not a voice", group.name, voice.name),
            )),
        },
        _ => {
            let span = path
                .first()
                .zip(path.last())
                .map(|(a, b)| a.span.to(b.span))
                .unwrap_or_default();
            Err(LangErr::new(
                Code::WrongType,
                span,
                "a path is at most group.voice.name (and the groups around the first)",
            ))
        }
    }
}

// the process or effect `name` of voice `v`
fn process_of(es: &EngineState, v: VoiceId, owner: &Ident, name: &Ident) -> Result<Named, LangErr> {
    let repr = &es.voices[&v];
    let procs = &repr.procs;
    es.proc_named(ProcOwner::Voice(v), &name.name)
        .map(|p| proc_named(es, p))
        .or_else(|| packet_named(es, ProcOwner::Voice(v), &name.name).map(Named::Packet))
        .or_else(|| {
            repr.fx
                .iter()
                .find(|f| f.name == name.name)
                .map(|f| Named::Fx {
                    owner: FxOwner::Voice(v),
                    id: f.id,
                    kind: fx_language_kind(f.kind),
                })
        })
        .or_else(|| {
            repr.waves
                .iter()
                .find(|w| w.name == name.name)
                .map(|w| Named::Wave { voice: v, id: w.id })
        })
        .ok_or_else(|| {
            let known = procs
                .keys()
                .map(String::as_str)
                .chain(repr.fx.iter().map(|f| f.name.as_str()))
                .chain(repr.waves.iter().map(|w| w.name.as_str()));
            LangErr::new(
                Code::UnknownName,
                name.span,
                format!("'{}' has no process '{}'", owner.name, name.name),
            )
            .with_suggestion(&name.name, known)
        })
}

fn unknown(es: &EngineState, id: &Ident) -> LangErr {
    LangErr::new(
        Code::UnknownName,
        id.span,
        format!("unknown name '{}'", id.name),
    )
    .with_suggestion(&id.name, all_names(es))
}

/// A name for a new object: not `all`, and not taken by any kind (D3).
pub fn check_new(es: &EngineState, id: &Ident) -> Result<(), LangErr> {
    if id.name == OUT {
        return Err(LangErr::new(
            Code::ReservedWord,
            id.span,
            format!(
                "'{}' is reserved: it is the whole mix (buffer from=out)",
                id.name
            ),
        ));
    }
    if id.name == crate::audio_processing::commands::RESERVED_ALL {
        return Err(LangErr::new(
            Code::ReservedWord,
            id.span,
            format!("'{}' is reserved", id.name),
        ));
    }
    let found = match lookup(es, std::slice::from_ref(id)) {
        // (a voice or a group in several groups)
        Err(e) if e.code == Code::AmbiguousPath => {
            Ok(match voices_named(es, &id.name).is_empty() {
                true => Kind::Group,
                false => Kind::Voice,
            })
        }
        found => found.map(Named::kind),
    };
    match found {
        Ok(kind) => Err(LangErr::new(
            Code::KindClash,
            id.span,
            format!("'{}' is already {}", id.name, article(kind)),
        )),
        Err(_) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_processing::commands::lang::errors::Span;

    fn id(name: &str) -> Ident {
        Ident {
            name: name.to_string(),
            span: Span::default(),
        }
    }

    #[test]
    fn unknown_name_suggests() {
        let mut es = EngineState::new(Vec::new(), 2);
        es.context_names.insert("main".into(), TempoId(0));
        let err = lookup(&es, &[id("mian")]).unwrap_err();
        assert_eq!(err.code, Code::UnknownName);
        assert_eq!(err.suggestion.as_deref(), Some("did you mean 'main'?"));
    }
}
