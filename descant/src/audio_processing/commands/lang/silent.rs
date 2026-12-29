//! W113: a voice in a group that isn't playing makes no sound when it is
//! started. Judged at the end of what was entered (a line, a whole script),
//! since the group may start on a later line.
//!
//! The mirror says what plays now, so what a script does after a `wait` isn't
//! in it yet: `Silent` has what such lines did to groups and their members.

use std::collections::HashMap;

use super::ast::{ActionTargets, ActionWord, Stmt, Target};
use super::errors::{Code, LangErr, Span};
use super::names::{Named, lookup, spread};
use super::script::shown;
use crate::audio_processing::commands::{CmdProcessor, GroupId, Target as Eng, VoiceId};

/// The voices that are silent so far, and what lines that aren't in the
/// mirror yet did.
#[derive(Clone, Default)]
pub(in crate::audio_processing::commands) struct Silent {
    starts: Vec<SilentStart>,
    /// Whether each group plays.
    ran: HashMap<GroupId, bool>,
    /// The group each voice is in; none if it left or was removed.
    member: HashMap<VoiceId, Option<GroupId>>,
    /// The same for the groups.
    nested: HashMap<GroupId, Option<GroupId>>,
    /// What the line being lowered did, until it is known to run in its
    /// turn (not `at`, `after`, `then`).
    moves: Vec<Move>,
}

#[derive(Clone)]
enum Move {
    Plays(GroupId, bool),
    Member(VoiceId, Option<GroupId>),
    Nested(GroupId, Option<GroupId>),
}

impl Silent {
    /// What was done so far runs in its turn.
    pub(super) fn keep_moves(&mut self) {
        for m in self.moves.drain(..) {
            match m {
                Move::Plays(g, plays) => {
                    self.ran.insert(g, plays);
                }
                Move::Member(v, group) => {
                    self.member.insert(v, group);
                }
                Move::Nested(g, group) => {
                    self.nested.insert(g, group);
                }
            }
        }
    }

    /// The line waits: what it did hasn't happened yet.
    pub(super) fn forget_moves(&mut self) {
        self.moves.clear();
    }
}

/// A voice that was started and is silent so far, in each group it is in, or
/// a group in another.
#[derive(Clone)]
struct SilentStart {
    of: Vec<Eng>,
    /// The line that started it, and its file if it is in one.
    span: Span,
    file: Option<String>,
}

impl CmdProcessor {
    /// `word` on `target`, in a line the mirror doesn't show yet.
    pub(in crate::audio_processing::commands) fn silent_moved(
        &mut self,
        word: ActionWord,
        target: Eng,
    ) {
        if let Eng::Group(g) = target
            && self.engine_state.staging
        {
            let plays = matches!(word, ActionWord::Start | ActionWord::Resume);
            // what is in it starts and stops with it, but only holds
            let all = match word {
                ActionWord::Start | ActionWord::Stop => self.engine_state.groups_in(g),
                _ => vec![g],
            };
            let moves = all.into_iter().map(|g| Move::Plays(g, plays));
            self.silent.moves.extend(moves);
        }
    }

    /// `voice` is in `group` now, or in none (it left or was removed), by a
    /// line the mirror doesn't show yet.
    pub(in crate::audio_processing::commands) fn silent_member(
        &mut self,
        voice: VoiceId,
        group: Option<GroupId>,
    ) {
        if self.engine_state.staging {
            self.silent.moves.push(Move::Member(voice, group));
        }
    }

    /// The same for a group.
    pub(in crate::audio_processing::commands) fn silent_nested(
        &mut self,
        inner: GroupId,
        group: Option<GroupId>,
    ) {
        if self.engine_state.staging {
            self.silent.moves.push(Move::Nested(inner, group));
        }
    }

    /// `group` goes, with or without what is in it.
    pub(in crate::audio_processing::commands) fn silent_members_leave(&mut self, group: GroupId) {
        let Some(r) = self.engine_state.groups.get(&group) else {
            return;
        };
        let (members, next) = (r.members.clone(), r.parent);
        for v in members {
            self.silent_member(v, next);
        }
        for g in self.engine_state.inner_groups(group) {
            self.silent_nested(g, next);
        }
    }

    /// Notes the voices and groups `stmt` starts by name whose group isn't
    /// playing.
    pub(super) fn note_silent_starts(&mut self, stmt: &Stmt, span: Span) {
        self.silent.keep_moves();
        let Stmt::Action(a) = stmt else { return };
        let ActionTargets::List(list) = &a.targets else {
            return;
        };
        if !matches!(a.word.0, ActionWord::Start | ActionWord::Resume) {
            return;
        }
        for t in list {
            let Target::Path(path) = t else { continue };
            let es = &self.engine_state;
            let of: Vec<Eng> = (spread(es, path).iter())
                .filter_map(|p| match lookup(es, p) {
                    Ok(Named::Voice(v)) => Some(Eng::Voice(v)),
                    Ok(Named::Group(g)) => Some(Eng::Group(g)),
                    _ => None,
                })
                .collect();
            if of.is_empty()
                || of.iter().any(|t| self.silent_group(*t).is_none())
                || self.silent.starts.iter().any(|s| s.of == of)
            {
                continue;
            }
            self.silent.starts.push(SilentStart {
                of,
                span,
                file: self.src_stack.last().map(|p| shown(p)),
            });
        }
    }

    // the group that keeps `target` silent, by name: the outermost one that
    // isn't playing, since starting it starts what is in it
    fn silent_group(&self, target: Eng) -> Option<&str> {
        let es = &self.engine_state;
        let around = |g: GroupId| {
            let now = es.groups.get(&g)?.parent;
            self.silent.nested.get(&g).copied().unwrap_or(now)
        };
        let first = match target {
            Eng::Voice(v) => {
                let now = es.voices.get(&v)?.group;
                self.silent.member.get(&v).copied().unwrap_or(now)
            }
            Eng::Group(g) => around(g),
            Eng::Tempo(_) => None,
        };
        std::iter::successors(first, |g| around(*g))
            .take(es.groups.len())
            .filter_map(|g| es.groups.get(&g))
            .filter(|g| !self.silent.ran.get(&g.id).unwrap_or(&g.active))
            .last()
            .map(|g| g.name.as_str())
    }

    /// Forgets the voices that are heard after all, or gone.
    pub(super) fn settle_silent_starts(&mut self) {
        let mut starts = std::mem::take(&mut self.silent.starts);
        // (heard in one of them is heard)
        starts.retain(|s| s.of.iter().all(|t| self.silent_group(*t).is_some()));
        self.silent.starts = starts;
    }

    /// The warnings for those that are left, which are then forgotten.
    pub(super) fn silent_warnings(&mut self) -> Vec<LangErr> {
        let starts = std::mem::take(&mut self.silent.starts);
        starts
            .iter()
            .filter_map(|s| {
                let groups: Option<Vec<&str>> =
                    s.of.iter().map(|t| self.silent_group(*t)).collect();
                let mut groups = groups?;
                groups.dedup();
                let group = groups.join(" or ");
                let es = &self.engine_state;
                let name = match s.of.first()? {
                    Eng::Voice(v) => &es.voices.get(v)?.name,
                    Eng::Group(g) => &es.groups.get(g)?.name,
                    Eng::Tempo(_) => return None,
                };
                let warn = LangErr::new(
                    Code::SilentStart,
                    s.span,
                    format!("'{name}' is silent until its group plays: start {group}"),
                );
                Some(match &s.file {
                    Some(f) => warn.in_file(f),
                    None => warn,
                })
            })
            .collect()
    }
}
