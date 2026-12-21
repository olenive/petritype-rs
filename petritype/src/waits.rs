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
//! takes, the firings one call cancels, a load, and a transition function's
//! writes into a net its token carries; a landing is noted before its
//! `Landed` is told. A net is noted, too, as it is made or given a clock,
//! and before anything reads a wait outside a change. So a transition that
//! stops being enabled and is enabled again within one change keeps its
//! start, and a reading made in the middle of a change, an observer's,
//! tells what was last noted. A net with no timed transition notes nothing,
//! and a timed net notes only the timed transitions a change reached.
//!
//! A wait's start is set to the clock's reading when it is noted enabled
//! with none, set again each time it is chosen to fire, and cleared when it
//! is noted not enabled. Its due instant is the timing's answer for the
//! start, kept until the start or a parameter the timing reads changes.

use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

use crate::clock::SystemTime;
use crate::ids::TransitionId;
use crate::kept::Wait;
use crate::net::Net;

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
        self.note_waits();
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
    /// here, as in a transition's status; a timing that panics fails.
    pub(crate) fn note_waits(&self) {
        self.note_waits_leaving(None);
    }

    /// [`note_waits`](Net::note_waits), but where `alone` names a timed
    /// transition, each other that reads external state is left to be noted
    /// when next read: what the status of that one transition notes
    /// ([`transition_status`](Net::transition_status)), which asks nothing
    /// of those.
    fn note_waits_leaving(&self, alone: Option<usize>) {
        if self.changing() {
            return;
        }
        let subnets = &self.kept.subnets_to_note;
        if subnets.load(std::sync::atomic::Ordering::Relaxed)
            && subnets.swap(false, std::sync::atomic::Ordering::Relaxed)
        {
            for slot in &self.places {
                if let Some(subnet) = &slot.subnet {
                    subnet.net.note_waits();
                }
            }
        }
        if !self.kept.any_timed() {
            return;
        }
        let pending = {
            let mut waits = self.kept.waits();
            let pending = std::mem::take(&mut waits.pending);
            match alone {
                None => pending,
                Some(alone) => {
                    let (left, noted): (Vec<usize>, Vec<usize>) =
                        pending.into_iter().partition(|&index| {
                            index != alone && self.transitions[index].external.is_some()
                        });
                    waits.pending = left;
                    noted
                }
            }
        };
        if pending.is_empty() {
            return;
        }
        let now = self.now();
        for index in pending {
            let enabled =
                catch_unwind(AssertUnwindSafe(|| self.kept_enabled(index))).unwrap_or(false);
            let wait = self.kept.waits().each[index];
            let noted = match (enabled, wait) {
                (false, _) => None,
                (true, Some(wait @ Wait { due: Some(_), .. })) => Some(wait),
                (true, wait) => {
                    let start = wait.map_or(now, |wait| wait.start);
                    Some(Wait {
                        start,
                        due: Some(self.due_from(index, start)),
                    })
                }
            };
            self.kept.waits().each[index] = noted;
        }
    }

    /// The due instant of the timed transition at `index` for `start`, or
    /// `Err` where its timing fails.
    fn due_from(&self, index: usize, start: SystemTime) -> Result<SystemTime, ()> {
        let Some(timing) = &self.transitions[index].timing else {
            return Err(());
        };
        catch_unwind(AssertUnwindSafe(|| timing.due(start, &self.params)))
            .ok()
            .flatten()
            .ok_or(())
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
        self.note_waits_leaving(Some(index));
        self.kept.waits().each[index]
    }

    /// The clock's reading, for a net with a timed transition, which its
    /// choice compares due instants with; `None` for one with none.
    pub(crate) fn timed_now(&self) -> Option<SystemTime> {
        self.kept.any_timed().then(|| self.now())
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
    /// `None` for an untimed transition.
    pub(crate) fn due_at(&self, index: usize) -> Option<SystemTime> {
        self.wait_of(index)?.due?.ok()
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
        if !waits.pending.contains(&index) {
            waits.pending.push(index);
        }
    }

    /// The earliest due instant of a timed transition of this net's own,
    /// with its index, the first declared among those due together: what
    /// is due here, read from what the net notes.
    pub(crate) fn earliest_wait(&self) -> Option<(SystemTime, usize)> {
        if !self.kept.any_timed() {
            return None;
        }
        self.note_waits();
        self.kept
            .waits()
            .each
            .iter()
            .enumerate()
            .filter_map(|(index, wait)| Some((wait.as_ref()?.due?.ok()?, index)))
            .min()
    }

    /// Since when this transition has been enabled, for a
    /// [timed](crate::timing) one: its start, the clock's reading when it
    /// was noted enabled, or when it was last chosen to fire while it
    /// stayed enabled. `None` for one not enabled, an untimed one and an
    /// unknown id.
    pub fn enabled_since(&self, transition: TransitionId) -> Option<SystemTime> {
        if transition.0 as usize >= self.transitions.len() {
            return None;
        }
        let _work = self.begin_need();
        Some(self.wait_of(transition.0 as usize)?.start)
    }

    /// When this transition is due, for a [timed](crate::timing) one that
    /// is enabled: its timing's answer for its
    /// [start](Net::enabled_since). It is firable from then, priority
    /// allowing. `None` for one not enabled, an untimed one, one whose
    /// timing failed and an unknown id.
    pub fn due(&self, transition: TransitionId) -> Option<SystemTime> {
        if transition.0 as usize >= self.transitions.len() {
            return None;
        }
        let _work = self.begin_need();
        self.wait_of(transition.0 as usize)?.due?.ok()
    }

    /// Whether the timing of this transition failed: it is enabled, and
    /// its timing function failed, or a parameter its standard timing
    /// reads holds a value it cannot use. It is then not firable, as a
    /// transition whose priority function fails is not.
    pub fn timing_failed(&self, transition: TransitionId) -> bool {
        if transition.0 as usize >= self.transitions.len() {
            return false;
        }
        let _work = self.begin_need();
        self.wait_of(transition.0 as usize)
            .is_some_and(|wait| matches!(wait.due, Some(Err(()))))
    }

    /// Panics where a timed transition is noted otherwise than it is: what
    /// a net that checks what it keeps asks too, outside a change.
    pub(crate) fn check_waits(&self) {
        if !self.kept.any_timed() || self.changing() {
            return;
        }
        self.note_waits();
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
