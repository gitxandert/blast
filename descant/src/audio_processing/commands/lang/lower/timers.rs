//! The timers of `reroll … every D`, and of a variable that rolls itself.
//!
//! A timer has a mark slot in the engine, like a script (`TIMER_BASE`). Each
//! round leaves a mark where it sounded, and an empty entry due shortly before
//! the next one. When that has fired, `pump` draws the round, from the values
//! and recipes as they are then, and sends it as an entry due on time: so
//! rounds don't drift, and a mirror that is a little late does no harm.

use std::path::PathBuf;

use super::super::errors::Code;
use super::reroll::{drawn_once, read_value};
use super::*;
use crate::audio_processing::commands::edits::Side;
use crate::audio_processing::commands::{
    CancelScriptArgs, CmdSender, MarkGlidesArgs, ScheduleArgs, SetMarkArgs, TIMER_BASE,
    TIMER_SLOTS, UnscheduleArgs,
};

/// How long before it sounds a round is drawn, in seconds.
const AHEAD: f64 = 0.5;

/// The most timers at once.
const MOST: usize = 16;

/// A `reroll` that repeats.
#[derive(Clone)]
pub(in super::super) struct Timer {
    slot: u8,
    /// What it names, sorted: the same names again replace it.
    key: Vec<String>,
    what: Reroll,
    /// The clock it counts on, and the beats from the last round to the next.
    tempo: TempoId,
    ticks: f64,
    /// The number of the last round's mark.
    mark: u32,
    /// The entry due before the next round, by number, once it has one.
    alarm: Option<u64>,
    /// That entry has fired: the next round is to be drawn.
    due: bool,
    /// The round that was drawn and hasn't sounded.
    round: Option<Round>,
    /// Every entry with its slot, by number.
    seqs: Vec<u64>,
    /// The line that made it has run.
    live: bool,
    /// The variable that rolls itself by it.
    own: Option<String>,
    /// The script that started it, by slot, while that runs.
    script: Option<u8>,
    /// What it has said: each round could say the same.
    said: Vec<String>,
}

// A round on its way: its entry, and where the timer was before it.
#[derive(Clone)]
struct Round {
    seq_no: u64,
    mark: u32,
    tempo: TempoId,
    ticks: f64,
    /// Something changed since it was drawn: the engine is to drop it, and it is
    /// drawn again.
    withdrawn: bool,
}

fn cancel(slot: u8) -> Command {
    Command::CancelScript(CancelScriptArgs {
        slot,
        stops: Vec::new(),
    })
}

impl Timer {
    pub(in super::super) fn has_slot(&self, slot: u8) -> bool {
        self.slot == slot
    }

    fn text(&self) -> String {
        let name = |n: &RerollName| match n {
            RerollName::Var(id) => id.name.clone(),
            RerollName::Path(p) => roll::path_text(p),
        };
        let r = &self.what;
        let mut words: Vec<String> = r.names.iter().map(name).collect();
        if let Some(every) = &r.every {
            words.push(format!("every {}", roll::value_text(every)));
        }
        if let Some(ClockRef::Path(by)) = &r.by {
            words.push(format!("by {}", roll::path_text(by)));
        }
        if let Some(over) = &r.over {
            words.push(format!("over {}", roll::value_text(&over.value)));
            if over.curve != Curve::Lin {
                words.push(over.curve.text());
            }
        }
        words.join(" ")
    }

    // the empty entry due before the round after `mark`
    fn alarm(&self, tick: f64) -> Command {
        Command::Schedule(ScheduleArgs {
            when: WhenSpec::AfterMark {
                slot: self.slot,
                seq: self.mark,
                tempo: self.tempo,
                ticks: (self.ticks - AHEAD / tick).max(0.0),
            },
            cmd: Box::new(Command::Batch(BatchArgs { cmds: Vec::new() })),
            seq_no: 0,
            script: Some(self.slot),
        })
    }
}

// calls `f` with every entry of a timer in the tree
fn timer_entries(cmd: &Command, f: &mut impl FnMut(u8, u64, &ScheduleArgs)) {
    match cmd {
        Command::Schedule(a) => {
            if let Some(slot) = a.script.filter(|s| *s >= TIMER_BASE) {
                f(slot, a.seq_no, a);
            }
            timer_entries(&a.cmd, f);
        }
        Command::Batch(b) => b.cmds.iter().for_each(|c| timer_entries(c, f)),
        _ => {}
    }
}

impl CmdProcessor {
    // the timers as the line being lowered finds them: one that waits comes
    // after what other such lines start and stop
    fn timers_there(&self) -> Vec<Timer> {
        let timers = &self.runner.timers;
        if !self.engine_state.staging {
            return timers.iter().filter(|t| t.live).cloned().collect();
        }
        let mut gone = Vec::new();
        for side in self.engine_state.planned_sides() {
            match side {
                Side::TimerStop(slot) => gone.push(*slot),
                Side::TimerStart(slot) => gone.retain(|s| s != slot),
                Side::Var(..) | Side::Let(..) | Side::State(..) => {}
            }
        }
        (timers.iter().filter(|t| !gone.contains(&t.slot)))
            .cloned()
            .collect()
    }

    // the same, each with the names a `reroll` has for it now: a voice may be in
    // more groups than when it started
    fn timers_now(&mut self) -> Vec<Timer> {
        let mut there = self.timers_there();
        self.with_plans_if_staging(|me, vars| {
            for t in &mut there {
                if let Ok(key) = me.reroll_key(&t.what, vars) {
                    t.key = key;
                }
            }
        });
        there
    }

    /// Starts a timer whose first round is part of this statement. `due` is its
    /// clock and the beats to the next one, `own` the variable it is of.
    pub(super) fn start_timer(
        &mut self,
        r: &Reroll,
        key: Vec<String>,
        due: (TempoId, f64),
        own: Option<String>,
        out: &mut Out,
    ) -> Res<()> {
        let there = self.timers_now();
        let (old, others): (Vec<Timer>, Vec<Timer>) = there.into_iter().partition(|t| t.key == key);
        let slot = (TIMER_BASE..TIMER_BASE + TIMER_SLOTS).find(|s| self.runner.slot_is_free(*s));
        let (Some(slot), true) = (slot, others.len() < MOST) else {
            return Err(LangErr::new(
                Code::LimitReached,
                r.span,
                format!("too many rerolls that repeat ({MOST})"),
            )
            .with_hint("end one: reroll stop NAME")
            .into());
        };
        let (tempo, ticks) = due;
        let timer = Timer {
            slot,
            key,
            what: r.clone(),
            tempo,
            ticks,
            mark: 0,
            alarm: None,
            due: false,
            round: None,
            seqs: Vec::new(),
            live: false,
            own,
            script: self.runner.current_slot(),
            said: Vec::new(),
        };
        let tick = self.with_plans_if_staging(|me, _| me.tick_of(tempo));
        let alarm = timer.alarm(tick.unwrap_or(1.0));
        self.runner.timers.push(timer);
        let staging = self.engine_state.staging;
        self.as_statement(out, |me, out| {
            for t in &old {
                out.push(cancel(t.slot));
                me.engine_state.side_do(Side::TimerStop(t.slot));
            }
            out.push(Command::SetMark(SetMarkArgs {
                slot,
                seq: 0,
                tempo,
            }));
            match staging {
                true => out.push(alarm),
                false => out.late.push((alarm, Vec::new())),
            }
            me.engine_state.side_do(Side::TimerStart(slot));
            Ok(())
        })
    }

    /// `reroll stop`, `reroll stop x`.
    pub(super) fn lower_reroll_stop(&mut self, r: &Reroll, out: &mut Out) -> Res<()> {
        let there = self.timers_now();
        let ends = if r.names.is_empty() {
            there
        } else {
            let key = self.with_plans_if_staging(|me, vars| me.reroll_key(r, vars))?;
            there.into_iter().filter(|t| t.key == key).collect()
        };
        if ends.is_empty() {
            if r.names.is_empty() {
                let text = "no reroll repeats, so there is none to stop";
                out.warns
                    .push(LangErr::new(Code::ChangesNothing, r.span, text));
                return Ok(());
            }
            return Err(wrong_type(r.span, "no reroll with these names repeats").into());
        }
        self.stop_timers(&ends, out)
    }

    pub(super) fn stop_timers(&mut self, ends: &[Timer], out: &mut Out) -> Res<()> {
        self.as_statement(out, |me, out| {
            for t in ends {
                out.push(cancel(t.slot));
                me.engine_state.side_do(Side::TimerStop(t.slot));
            }
            Ok(())
        })
    }

    /// The timer of a variable that rolls itself.
    pub(super) fn own_timers(&self, name: &str) -> Vec<Timer> {
        let own = |t: &Timer| t.own.as_deref() == Some(name);
        self.timers_there().into_iter().filter(own).collect()
    }

    /// Does what lines that ran did besides changing objects.
    pub(in super::super) fn settle_sides(&mut self) {
        let mut shots = std::mem::take(&mut self.engine_state.shots).into_iter();
        for side in std::mem::take(&mut self.engine_state.sides) {
            match side {
                Side::State(path, to, then) => {
                    let Some(shot) = shots.next() else { continue };
                    let now = std::mem::replace(&mut self.engine_state, shot);
                    // (a plain `let` counts from when its line is read)
                    let vars = self.vars.rolled_since(*then);
                    let vars = std::mem::replace(&mut self.vars, vars);
                    self.late_state(path.as_deref(), to);
                    self.vars = vars;
                    self.engine_state = now;
                }
                Side::Var(name, by, value) => self.vars.change(&name, &by, value),
                Side::Let(name, value, recipe) => self.vars.set(&name, value, recipe),
                Side::TimerStart(slot) => {
                    let mut timers = self.runner.timers.iter_mut();
                    let Some(t) = timers.find(|t| t.slot == slot) else {
                        continue;
                    };
                    t.live = true;
                    // one that was started while this one's line waited
                    let key = t.key.clone();
                    let same = |t: &&Timer| t.live && t.slot != slot && t.key == key;
                    let old: Vec<u8> = (self.runner.timers.iter().filter(same))
                        .map(|t| t.slot)
                        .collect();
                    for old in old {
                        self.forget_timer(old);
                        self.runner.cancels.push(old);
                    }
                }
                Side::TimerStop(slot) => self.forget_timer(slot),
            }
        }
    }

    // A `state` whose line has run: what it prints waits for `pump`.
    fn late_state(&mut self, path: Option<&[Ident]>, to: Option<(PathBuf, Span)>) {
        let said = match (self.state_answer(path, to.is_none()), to) {
            (Err(Errs(es)), _) => es.iter().map(ToString::to_string).collect(),
            (Ok(text), None) => vec![text],
            (Ok(text), Some((path, span))) => {
                let (mut said, failed) = self.perform_writes(vec![Write { path, text, span }]);
                said.extend(failed.iter().map(ToString::to_string));
                said
            }
        };
        self.runner.said.extend(said);
    }

    // It is over: its slot is taken until its entries are gone, and its
    // variable is one that a roll made once.
    fn forget_timer(&mut self, slot: u8) {
        let Some(i) = self.runner.timers.iter().position(|t| t.slot == slot) else {
            return;
        };
        let t = self.runner.timers.remove(i);
        self.runner.hold_slot(t.slot, t.seqs);
        if let Some(name) = &t.own
            && let Some(Ok(v)) = self.vars.recipe(name).map(read_value)
        {
            self.vars.set_recipe(name, roll::value_text(&drawn_once(v)));
        }
    }

    /// The numbers the entries of timers got, now that `cmd` is numbered.
    pub(in super::super) fn note_timers(&mut self, cmd: &Command) {
        let timers = &mut self.runner.timers;
        let watched = &mut self.engine_state.timer_seqs;
        timer_entries(cmd, &mut |slot, seq_no, args| {
            let Some(t) = timers.iter_mut().find(|t| t.slot == slot) else {
                return;
            };
            t.seqs.push(seq_no);
            if let WhenSpec::AfterMark { seq, .. } = &args.when {
                watched.push((seq_no, None));
                if let Some(round) = t.round.as_mut().filter(|r| r.mark == *seq) {
                    round.seq_no = seq_no;
                }
            }
            if let (WhenSpec::AfterMark { seq, .. }, Command::Batch(b)) = (&args.when, &*args.cmd)
                && *seq == t.mark
                && b.cmds.is_empty()
            {
                t.alarm = Some(seq_no);
            }
        });
    }

    /// The timers of the script in `slot`, which its `end` ends with it.
    pub(in super::super) fn timers_of_script(&self, slot: u8) -> Vec<u8> {
        let timers = self.runner.timers.iter();
        let own = timers.filter(|t| t.script == Some(slot));
        own.map(|t| t.slot).collect()
    }

    /// The script in `slot` is over. After an `end` its timers are, too;
    /// otherwise they go on by themselves.
    pub(in super::super) fn leave_timers(&mut self, slot: u8, ended: bool) {
        for of_script in self.timers_of_script(slot) {
            if ended {
                self.forget_timer(of_script);
            } else if let Some(t) = (self.runner.timers.iter_mut()).find(|t| t.slot == of_script) {
                t.script = None;
            }
        }
    }

    /// `# reroll: every 300s over 60s; x every 8b`.
    pub(in super::super) fn describe_timers(&self) -> Option<String> {
        let live = self.runner.timers.iter().filter(|t| t.live);
        let texts: Vec<String> = live.map(Timer::text).collect();
        (!texts.is_empty()).then(|| format!("# reroll: {}", texts.join("; ")))
    }

    /// Whether nothing waits but timers, which go on for ever.
    pub fn only_timers_wait(&self) -> bool {
        !self.runner.timers.is_empty()
            && self.scripts_idle()
            && self.engine_state.only_rerolls_wait()
    }

    /// The rounds that were drawn before a change are drawn again: the engine
    /// drops them, if they haven't sounded by then.
    pub(super) fn withdraw_rounds(&mut self, out: &mut Out) {
        for seq_no in self.withdraw() {
            out.push(Command::Unschedule(UnscheduleArgs { seq_no }));
        }
    }

    fn withdraw(&mut self) -> Vec<u64> {
        let rounds = self.runner.timers.iter_mut();
        let rounds = rounds.filter_map(|t| t.round.as_mut());
        let mut out = Vec::new();
        for r in rounds.filter(|r| !r.withdrawn) {
            r.withdrawn = true;
            out.push(r.seq_no);
        }
        out
    }

    // what became of the entries of timers
    fn settle_rounds(&mut self, over: &mut Vec<u8>) {
        let es = &mut self.engine_state;
        let ended: Vec<(u64, bool)> = (es.timer_seqs.iter())
            .filter_map(|(seq, ran)| Some((*seq, (*ran)?)))
            .collect();
        es.timer_seqs.retain(|(_, ran)| ran.is_none());
        for (seq, ran) in ended {
            for t in &mut self.runner.timers {
                if let Some(round) = t.round.take_if(|r| r.seq_no == seq) {
                    match (ran, round.withdrawn) {
                        (true, _) => {}
                        (false, true) => {
                            (t.mark, t.tempo, t.ticks) = (round.mark, round.tempo, round.ticks);
                            (t.alarm, t.due) = (None, true);
                        }
                        (false, false) => over.push(t.slot),
                    }
                } else if t.alarm == Some(seq) && t.round.is_none() {
                    // (one nested in a round goes with it)
                    match ran {
                        true => (t.alarm, t.due) = (None, true),
                        false => over.push(t.slot),
                    }
                }
            }
        }
    }

    /// Draws the rounds that are due soon (`pump`).
    pub(in super::super) fn advance_timers(
        &mut self,
        queue: &mut CmdSender,
        texts: &mut Vec<String>,
    ) {
        let mut over = Vec::new();
        self.settle_rounds(&mut over);
        for slot in over {
            let t = self.runner.timers.iter().find(|t| t.slot == slot);
            if let Some(t) = t.filter(|t| t.live) {
                texts.push(match self.engine_state.tempos.contains_key(&t.tempo) {
                    true => format!("reroll {} has ended", t.text()),
                    false => format!(
                        "reroll {} has ended: the clock it counts on was removed",
                        t.text()
                    ),
                });
            }
            self.forget_timer(slot);
            self.runner.cancels.push(slot);
        }
        // a line that waited ran: what was drawn before it is out of date
        if std::mem::take(&mut self.engine_state.others_ran) {
            let rounds = self.withdraw();
            self.engine_state.unschedule.extend(rounds);
        }
        while !queue.is_full()
            && let Some(seq_no) = self.engine_state.unschedule.pop()
        {
            let _ = queue.try_push(Command::Unschedule(UnscheduleArgs { seq_no }));
        }
        while !queue.is_full()
            && let Some(slot) = self.runner.cancels.pop()
        {
            let _ = queue.try_push(cancel(slot));
        }
        let due: Vec<u8> = (self.runner.timers.iter().filter(|t| t.due))
            .map(|t| t.slot)
            .collect();
        for slot in due {
            if queue.is_full() {
                return;
            }
            let Some(i) = self.runner.timers.iter().position(|t| t.slot == slot) else {
                continue;
            };
            let es = &self.engine_state;
            self.runner.timers[i].seqs.retain(|s| es.is_waiting(*s));
            let tempo = self.runner.timers[i].tempo;
            let round = if self.engine_state.tempos.contains_key(&tempo) {
                self.timer_round(i, texts)
            } else {
                Err("the clock it counts on was removed".to_string())
            };
            // (can't fail: there was room)
            match round {
                Ok(Some(cmd)) => {
                    let _ = queue.try_push(cmd);
                }
                Ok(None) => {}
                Err(why) => {
                    let text = self.runner.timers[i].text();
                    texts.push(format!("reroll {text} has ended: {why}"));
                    self.forget_timer(slot);
                    let _ = queue.try_push(cancel(slot));
                }
            }
        }
    }

    // The next round of timer `i`, drawn now. `None`: there is no room, so try
    // again. `Err` says why it is over.
    fn timer_round(
        &mut self,
        i: usize,
        texts: &mut Vec<String>,
    ) -> Result<Option<Command>, String> {
        let before = (self.engine_state.clone(), self.vars.clone());
        let mut timer = self.runner.timers[i].clone();
        let mut out = Out::default();
        let next = match self.reroll_round(&timer.what, &mut out) {
            Ok(next) => next,
            Err(Errs(es)) => {
                (self.engine_state, self.vars) = before;
                return Err(es.first().map_or_else(String::new, |e| e.message.clone()));
            }
        };
        // (what `every` counts on may have been given another clock)
        let (tempo, ticks) = next.unwrap_or((timer.tempo, timer.ticks));
        let mut body = vec![Command::MarkGlides(MarkGlidesArgs {})];
        for (cmds, filed) in out.take_statements(&mut self.engine_state) {
            let when = WhenSpec::AfterGlides { watch: None };
            let mut entry = Chain::schedule(when, cmds, filed);
            // (they go with the round, before what else is due: `next_due`)
            if let Command::Schedule(a) = &mut entry {
                a.script = Some(timer.slot);
            }
            body.push(entry);
        }
        let lines = vec![format!("reroll {}", timer.text()); body.len()];
        body.push(Command::SetMark(SetMarkArgs {
            slot: timer.slot,
            seq: timer.mark + 1,
            tempo,
        }));
        let when = WhenSpec::AfterMark {
            slot: timer.slot,
            seq: timer.mark,
            tempo: timer.tempo,
            ticks: timer.ticks,
        };
        timer.round = Some(Round {
            seq_no: 0,
            mark: timer.mark,
            tempo: timer.tempo,
            ticks: timer.ticks,
            withdrawn: false,
        });
        timer.due = false;
        (timer.mark, timer.tempo, timer.ticks) = (timer.mark + 1, tempo, ticks);
        body.push(timer.alarm(self.tick_of(tempo).unwrap_or(1.0)));
        let mut cmd = Command::Schedule(ScheduleArgs {
            when,
            cmd: Box::new(Command::Batch(BatchArgs { cmds: body })),
            seq_no: 0,
            script: Some(timer.slot),
        });
        let limit = u64::from(self.engine_state.limits.scheduled);
        if self.engine_state.scheduled_pending() + schedule_count(&cmd) > limit {
            (self.engine_state, self.vars) = before;
            return Ok(None);
        }
        for w in &out.warns {
            let text = w.to_string();
            if !timer.said.contains(&text) {
                texts.push(text.clone());
                timer.said.push(text);
            }
        }
        let name = format!("reroll {}", timer.text());
        self.engine_state.note_segment(&name, &lines, &mut cmd);
        self.runner.timers[i] = timer;
        self.note_timers(&cmd);
        // in place before `pitch=` moves
        let mut cmds: Vec<Command> = self.owed_shifters().into_iter().map(|(_, c)| c).collect();
        cmds.push(cmd);
        Ok(Some(match cmds.len() {
            1 => cmds.remove(0),
            _ => Command::Batch(BatchArgs { cmds }),
        }))
    }
}
