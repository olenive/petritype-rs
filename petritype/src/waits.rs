//! What a net notes of its timed transitions: whether each is enabled,
//! since when, and when it is due.
//!
//! A change marks the answers it reaches ([`kept`](crate::kept)), and the
//! timed transitions among them are noted again, once the change is whole:
//! whether each is enabled, worked out from what the net keeps. A change of
//! one event (a firing reserved, launched, landed or failed, a token put or
//! taken, a switch, a parameter set) is whole as its event is counted, and
//! is noted before any observer hears it. A change of several is made
//! within [`one_change`](Net::one_change): the tokens one call puts or
//! takes, the firings one call cancels, and a transition function's
//! writes into a net its token carries; a landing is noted before its
//! `Landed` is told, and a load, once every net in it is set, before its
//! `Resynced`. A net is noted, too, as it is made or given a clock,
//! and before anything reads a wait outside a change. So a transition that
//! stops being enabled and is enabled again within one change keeps its
//! start, and a reading made in the middle of a change, an observer's,
//! tells what was last noted. A net with no timed transition notes nothing,
//! and a timed net notes only the timed transitions a change reached. A
//! timed transition that reads external state, asked again in each piece
//! of work, is noted again there as a wait is read, which the status of
//! another transition and a fire by name do only for those they ask.
//!
//! A wait's start is set to the clock's reading when it is noted enabled
//! with none, set again each time it is chosen to fire, and cleared when it
//! is noted not enabled. Its due instant is the timing's answer for the
//! start, kept until the start or a parameter the timing reads changes. A
//! timing that failed gave none, and is asked again, from the same start, as
//! the wait is read in a new piece of work.

use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::Arc;

use crate::clock::SystemTime;
use crate::error::{Panicked, SelectionFailed, SelectionFault};
use crate::ids::TransitionId;
use crate::kept::{Due, Wait};
use crate::net::Net;

/// Which pending timed transitions a noting notes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Noting {
    /// Every one: a reading outside a change.
    Reading,
    /// Those a change reached: once the change of an event is whole.
    Change,
    /// Every one but the others that read external state, left to be
    /// noted when next read: what the status of the transition at this
    /// index, or a fire of it by name, notes, asking nothing of those
    /// ([`wait_alone`](Net::wait_alone)).
    Alone(usize),
    /// Every one, asking no timing that failed again: the check of what the
    /// net keeps, which is no question of the call it is made in.
    Check,
}

/// Where a timed transition stands against the clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Gate {
    /// Not timed: time holds nothing back.
    Untimed,
    /// Due since this instant, the clock reading it or later.
    Due(SystemTime),
    /// Due at this instant, after the clock's reading.
    Later(SystemTime),
    /// Its timing failed.
    Failed,
    /// Not noted enabled: it has no wait.
    NotEnabled,
}

/// Where a timed transition with `wait` stands against the clock reading
/// `now`.
fn gate_of(wait: Option<Wait>, now: SystemTime) -> Gate {
    match wait {
        None => Gate::NotEnabled,
        Some(Wait {
            due: Some(Ok(due)), ..
        }) if due <= now => Gate::Due(due),
        Some(Wait {
            due: Some(Ok(due)), ..
        }) => Gate::Later(due),
        Some(_) => Gate::Failed,
    }
}

impl Net {
    /// Begins a change of this net of several events: nothing is noted
    /// until it [ends](Net::end_change), and a reading meanwhile tells what
    /// was last noted.
    pub(crate) fn begin_change(&mut self) {
        self.kept.changing += 1;
    }

    /// Ends a change [begun](Net::begin_change). Once the outermost ends,
    /// the change is whole: what it reached is noted, here and in each
    /// subnet it reached through a window.
    pub(crate) fn end_change(&mut self) {
        self.kept.changing -= 1;
        if self.kept.changing > 0 {
            return;
        }
        if *self.kept.subnets_to_note.get_mut() {
            for slot in &mut self.places {
                if let Some(subnet) = slot.subnet.as_deref_mut() {
                    subnet.net.kept.held_by_around = false;
                }
            }
        }
        self.note_changes();
    }

    /// `change`, a change of this net of several events, made whole: begun,
    /// made and ended, a panic of it going on once the change is ended.
    pub(crate) fn one_change<R>(&mut self, change: impl FnOnce(&mut Net) -> R) -> R {
        self.begin_change();
        let made = catch_unwind(AssertUnwindSafe(|| change(&mut *self)));
        self.end_change();
        made.unwrap_or_else(|panic| resume_unwind(panic))
    }

    /// Whether a change is not yet whole: one of this net's own, or one of
    /// the net around that reached it through a window.
    fn changing(&self) -> bool {
        self.kept.changing > 0 || self.kept.held_by_around
    }

    /// Notes whether each timed transition a change reached is enabled:
    /// one noted enabled with no start starts now, one noted not enabled
    /// loses its start, and each whose due instant is not worked out has
    /// it worked out. Nothing while a change is not yet whole. A guard,
    /// filter or key function that panics leaves the transition not enabled
    /// here, as in a transition's status; a timing that panics fails, and is
    /// asked again here in a new piece of work.
    pub(crate) fn note_waits(&self) {
        self.note_as(Noting::Reading);
    }

    /// [`note_waits`](Net::note_waits) once the change of an event is whole:
    /// each timed transition that reads external state and that only a new
    /// piece of work reached is left to be noted when next read, so that an
    /// event asks nothing of a transition its change did not reach.
    ///
    /// A net a scope lent beside others tells them then what is ahead in it
    /// ([`tell_ahead`](Net::tell_ahead)).
    pub(crate) fn note_changes(&self) {
        self.note_as(Noting::Change);
        if self.lent_by.is_some() && !self.changing() {
            // In a call, what that is by name is told once the call ends.
            self.tell_ahead(!self.in_one_call());
        }
    }

    /// Notes what a change reached and is not yet noted, as
    /// [`note_changes`](Net::note_changes) does, telling no one.
    pub(crate) fn note_own_changes(&self) {
        self.note_as(Noting::Change);
    }

    /// The timed transitions pending, noted as `noting` says, the others
    /// left pending.
    fn note_as(&self, noting: Noting) {
        if self.changing() {
            return;
        }
        let subnets = &self.kept.subnets_to_note;
        if subnets.load(std::sync::atomic::Ordering::Relaxed)
            && subnets.swap(false, std::sync::atomic::Ordering::Relaxed)
        {
            for slot in &self.places {
                if let Some(subnet) = &slot.subnet {
                    match noting {
                        Noting::Change => subnet.net.note_changes(),
                        Noting::Reading | Noting::Alone(_) => subnet.net.note_waits(),
                        Noting::Check => subnet.net.note_as(noting),
                    }
                }
            }
        }
        if !self.kept.any_timed() {
            return;
        }
        let pending = {
            let mut waits = self.kept.waits();
            if matches!(noting, Noting::Reading | Noting::Alone(_))
                && !waits.failed.is_empty()
                && let Some(works) = self.clock.works_under_way()
            {
                waits.ask_failed_again(&works, |index| match noting {
                    Noting::Alone(alone) => index == alone,
                    _ => true,
                });
            }
            let (left, noted): (Vec<_>, Vec<_>) = std::mem::take(&mut waits.pending)
                .into_iter()
                .partition(|&(index, changed)| match noting {
                    Noting::Reading | Noting::Check => false,
                    Noting::Change => !changed,
                    Noting::Alone(alone) => {
                        index != alone && self.transitions[index].external.is_some()
                    }
                });
            waits.pending = left;
            noted
        };
        if pending.is_empty() {
            return;
        }
        let now = self.now();
        // Those whose timing fails here: outside a piece of work, the
        // failure stands for this noting alone.
        let mut failed_here = Vec::new();
        for (index, _) in pending {
            let enabled =
                catch_unwind(AssertUnwindSafe(|| self.kept_enabled(index))).unwrap_or(false);
            let wait = self.kept.waits().each[index];
            let noted = match (enabled, wait) {
                (false, _) => None,
                (true, Some(wait @ Wait { due: Some(_), .. })) => Some(wait),
                (true, wait) => {
                    let start = wait.map_or(now, |wait| wait.start);
                    let (due, panic) = self
                        .answered_to_another(index, start, &failed_here)
                        .unwrap_or_else(|| match self.due_from(index, start) {
                            Ok(due) => (Ok(due), None),
                            Err(panic) => (Err(self.clock.work_under_way()), panic),
                        });
                    if due.is_err() {
                        failed_here.push(index);
                    }
                    let mut waits = self.kept.waits();
                    waits.panics[index] = panic;
                    if due.is_err() && !waits.failed.contains(&index) {
                        waits.failed.push(index);
                    }
                    drop(waits);
                    Some(Wait {
                        start,
                        due: Some(due),
                    })
                }
            };
            self.kept.waits().each[index] = noted;
        }
    }

    /// What the designer's timing of the transition at `index` answered for
    /// `start` to another transition given it, whose wait has that start, so
    /// that it is asked once for both: the due instant, which stands, or the
    /// failure, with its panic's message, where it failed in the piece of
    /// work under way or for one of `failed_here`.
    fn answered_to_another(
        &self,
        index: usize,
        start: SystemTime,
        failed_here: &[usize],
    ) -> Option<(Due, Option<Arc<str>>)> {
        let same = self.kept.same_timing(index);
        if same.is_empty() {
            return None;
        }
        let waits = self.kept.waits();
        same.iter().find_map(|&other| {
            let wait = waits.each.get(other).copied().flatten()?;
            if wait.start != start {
                return None;
            }
            let due = wait.due?;
            let stands = match due {
                Ok(_) => true,
                Err(_) if failed_here.contains(&other) => true,
                Err(work) => {
                    let works = self.clock.works_under_way();
                    work.is_some_and(|work| works.is_some_and(|works| works.contains(&work)))
                }
            };
            stands.then(|| (due, waits.panics[other].clone()))
        })
    }

    /// The due instant of the timed transition at `index` for `start`, or
    /// `Err` where its timing fails, with the panic's message where its
    /// function panicked.
    fn due_from(&self, index: usize, start: SystemTime) -> Result<SystemTime, Option<Arc<str>>> {
        let Some(timing) = &self.transitions[index].timing else {
            return Err(None);
        };
        match catch_unwind(AssertUnwindSafe(|| timing.due(start, &self.params))) {
            Ok(due) => due.ok_or(None),
            Err(payload) => Err(Some(Panicked::from_payload(payload).message.into())),
        }
    }

    /// Why the timing of the transition at `index` failed, as the choice
    /// that met [`Gate::Failed`] tells it.
    pub(crate) fn timing_failed(&self, index: usize) -> SelectionFailed {
        let fault = SelectionFault::TimingFailed {
            transition: TransitionId::of(self.family(), index),
            name: self.transitions[index].name.clone(),
        };
        SelectionFailed::of_timing(fault, self.kept.waits().panics[index].clone())
    }

    /// The wait of the transition at `index`, noted afresh first outside a
    /// change, and as last noted within one: `None` for one not timed or
    /// not enabled.
    pub(crate) fn wait_of(&self, index: usize) -> Option<Wait> {
        if !self.kept.is_timed(index) {
            return None;
        }
        self.note_waits();
        self.kept.waits().each[index]
    }

    /// The wait of the transition at `index`, as [`wait_of`](Net::wait_of)
    /// reads it, but leaving each other timed transition that reads
    /// external state to be noted when next read.
    pub(crate) fn wait_alone(&self, index: usize) -> Option<Wait> {
        if !self.kept.is_timed(index) {
            return None;
        }
        self.note_as(Noting::Alone(index));
        self.kept.waits().each[index]
    }

    /// The clock's reading, for a net with a timed transition, which its
    /// choice compares due instants with, no later than the instant a run
    /// that goes was given ([`due_by`](crate::clock::SharedClock::due_by));
    /// `None` for one with none.
    pub(crate) fn timed_now(&self) -> Option<SystemTime> {
        self.kept.any_timed().then(|| self.now_for_what_is_due())
    }

    /// The instant what is due in this net is judged by: the clock's
    /// reading, and no later than the instant a run that goes was given.
    pub(crate) fn now_for_what_is_due(&self) -> SystemTime {
        let clock = self.clock.shared();
        clock.due_by(clock.now())
    }

    /// Where the transition at `index` stands against the clock reading
    /// `now`.
    pub(crate) fn gate(&self, index: usize, now: SystemTime) -> Gate {
        if !self.kept.is_timed(index) {
            return Gate::Untimed;
        }
        gate_of(self.wait_of(index), now)
    }

    /// [`gate`](Net::gate), the wait read as
    /// [`wait_alone`](Net::wait_alone) reads it.
    pub(crate) fn gate_alone(&self, index: usize, now: SystemTime) -> Gate {
        if !self.kept.is_timed(index) {
            return Gate::Untimed;
        }
        gate_of(self.wait_alone(index), now)
    }

    /// The due instant the transition at `index` would be chosen for now:
    /// `None` for an untimed transition. Its wait is read alone
    /// ([`wait_alone`](Net::wait_alone)): a launch, by name or of a choice,
    /// notes again no other timed transition that reads external state.
    pub(crate) fn due_at(&self, index: usize) -> Option<SystemTime> {
        self.wait_alone(index)?.due?.ok()
    }

    /// The transition at `index` was chosen to fire: its start is set again,
    /// noted afresh with the event of the choice, from the reading then, if
    /// it is still enabled.
    pub(crate) fn chosen(&mut self, index: usize) {
        if !self.kept.is_timed(index) {
            return;
        }
        let waits = self.kept.waits_mut();
        waits.each[index] = None;
        waits.pend_changed(index);
    }

    /// The earliest due instant of a timed transition of this net's own,
    /// with its index, the first declared among those due together: what
    /// is due here, read from what the net notes.
    pub(crate) fn earliest_wait(&self) -> Option<(SystemTime, usize)> {
        self.over_waits(|each| each.min())
    }

    /// What `read` makes of the due instant of each timed transition of this
    /// net's own that is enabled, with its index, in declaration order.
    pub(crate) fn over_waits<T>(
        &self,
        read: impl FnOnce(&mut dyn Iterator<Item = (SystemTime, usize)>) -> T,
    ) -> T {
        if !self.kept.any_timed() {
            return read(&mut std::iter::empty());
        }
        self.note_waits();
        read(
            &mut self
                .kept
                .waits()
                .each
                .iter()
                .enumerate()
                .filter_map(|(index, wait)| Some((wait.as_ref()?.due?.ok()?, index))),
        )
    }

    /// Panics where a timed transition is noted otherwise than it is: what
    /// a net that checks what it keeps asks too, outside a change.
    pub(crate) fn check_waits(&self) {
        if !self.kept.any_timed() || self.changing() {
            return;
        }
        self.note_as(Noting::Check);
        for index in 0..self.transitions.len() {
            if !self.kept.is_timed(index) {
                continue;
            }
            let noted = self.kept.waits().each[index].is_some();
            let enabled = catch_unwind(AssertUnwindSafe(|| self.bindings_now(index)))
                .is_ok_and(|answer| answer.enabled());
            if noted != enabled && self.transitions[index].external.is_none() {
                panic!(
                    "the net {:?} noted its timed transition {:?} {} enabled, and it is {}",
                    self.id,
                    self.transitions[index].name,
                    if noted { "as" } else { "as not" },
                    if enabled { "enabled" } else { "not enabled" },
                );
            }
        }
    }
}
