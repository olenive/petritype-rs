//! What a net keeps between calls: per transition, the answer it last worked
//! out, worked out again only once a change that can reach it has marked it.
//!
//! An answer is whether the transition can launch and with which binding,
//! the binding that makes it enabled where that differs, the priority of
//! that binding and the enabling degree. Each is worked out when first
//! needed, by a choice or a reading, and kept until a change marks it:
//!
//! - a token arriving in, leaving or changing in a place, taken or read by
//!   a firing or free again, or a net it carries changing at any depth,
//!   marks the transitions with an arc of any kind on that place
//!   ([`Net::touch`]); through a window, the transitions on its port in the
//!   subnet too, and the subnet tells the net around of its own changes to
//!   its ports as it is lifted ([`Net::lift_ports`]);
//! - a parameter set marks the transitions whose guard, filter or priority
//!   names it;
//! - a switch, a launch and the end of a firing mark their own transition;
//! - a marking loaded, a net rebuilt, restored or duplicated starts with
//!   everything marked.
//!
//! The hold on a net, the capacity in threads, the refusal while an
//! abandoned function runs and the selector's turn are not part of an
//! answer: each is read at every choice.
//!
//! A reading takes `&self`, so the answers sit behind a lock: a reading that
//! works an answer out stores it there, and no designer's function is ever
//! called while the lock is held, so a function that panics leaves nothing
//! half-stored and the lock unpoisoned.

use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::clock::Instant;
use crate::deep::Busy;
use crate::error::{SelectionFailed, SelectionFault};
use crate::ids::{PlaceId, TransitionId};
use crate::net::Net;
use crate::priority::PriorityInfo;
use crate::search::{Found, handed, search, search_setting_aside};
use crate::transition::TransitionSlot;

/// One transition's answer, as far as it has been worked out.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Answer {
    /// The binding a launch would take now, when it can launch.
    pub(crate) launch: Option<Found>,
    /// The binding that makes it enabled, every token counted whether busy
    /// or not: worked out with the answer when it cannot launch, and when
    /// first asked when it can (`None` until then).
    pub(crate) enabling: Option<Option<Found>>,
    /// The priority of the launch binding, else of the enabling one, `None`
    /// inside for a transition with neither: `None` until first asked.
    pub(crate) priority: Option<Option<f64>>,
    /// Its enabling degree, `None` until first asked.
    pub(crate) degree: Option<u32>,
    /// Until when the answer holds, if not until a change marks it.
    pub(crate) until: Option<Instant>,
}

impl Answer {
    /// Whether the transition is enabled.
    pub(crate) fn enabled(&self) -> bool {
        self.launch.is_some() || matches!(self.enabling, Some(Some(_)))
    }

    /// The binding the priority is asked of: the launch binding, else the
    /// enabling one.
    fn binding(&self) -> Option<&Found> {
        self.launch
            .as_ref()
            .or(self.enabling.as_ref().and_then(Option::as_ref))
    }
}

/// Which part of an answer a caller needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    /// Whether it can launch and is enabled, and the launch binding.
    Bindings,
    /// The enabling binding too.
    Enabling,
    /// The priority too.
    Priority,
    /// The enabling degree too.
    Degree,
}

/// What a net keeps between calls, and what tells it which answers a change
/// reaches. In memory only: never saved, duplicated or copied.
pub(crate) struct Kept {
    /// Per transition, by declaration index, its answer: `None` while
    /// marked.
    answers: Mutex<Vec<Option<Answer>>>,
    /// Per place, by index, the transitions with an arc of any kind on it.
    on_place: Vec<Vec<TransitionId>>,
    /// Per parameter, by index, the transitions whose guard, filter or
    /// priority names it.
    on_param: Vec<Vec<TransitionId>>,
    /// The ports of this net a change of its own reached since the net
    /// around last lifted it.
    ports: Vec<PlaceId>,
    /// Whether every choice and reading checks what is kept against answers
    /// worked out afresh ([`Net::check_kept_answers`]).
    pub(crate) check: bool,
    /// The transitions that read external state, by index: asked again at
    /// every choice and every reading.
    external: Vec<usize>,
    /// This net's summary of itself and the nets inside it, `None` while
    /// marked ([`summary`](crate::summary)).
    summary: Mutex<Option<std::sync::Arc<crate::summary::Summary>>>,
    /// Its readiness, the part of the summary its answers decide, `None`
    /// while marked.
    readiness: Mutex<Option<std::sync::Arc<crate::summary::Summary>>>,
}

impl std::fmt::Debug for Kept {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Kept")
            .field("check", &self.check)
            .finish_non_exhaustive()
    }
}

impl Kept {
    /// What a net just built keeps: every answer marked, and who each place
    /// and each parameter reaches.
    pub(crate) fn new(
        places: usize,
        transitions: &[TransitionSlot],
        params: &[crate::param::ParamSlot],
    ) -> Kept {
        let mut on_place: Vec<Vec<TransitionId>> = vec![Vec::new(); places];
        let mut on_param: Vec<Vec<TransitionId>> = vec![Vec::new(); params.len()];
        for (index, slot) in transitions.iter().enumerate() {
            let transition = TransitionId(index as u32);
            for &(place, _) in &slot.inputs {
                let list = &mut on_place[place.0 as usize];
                if !list.contains(&transition) {
                    list.push(transition);
                }
            }
            for name in names_params(slot) {
                if let Some(at) = crate::param::param_slot_index(params, name) {
                    let list = &mut on_param[at];
                    if !list.contains(&transition) {
                        list.push(transition);
                    }
                }
            }
        }
        Kept {
            answers: Mutex::new(vec![None; transitions.len()]),
            on_place,
            on_param,
            ports: Vec::new(),
            check: cfg!(feature = "check-kept-answers"),
            external: transitions
                .iter()
                .enumerate()
                .filter(|(_, slot)| slot.external.is_some())
                .map(|(index, _)| index)
                .collect(),
            summary: Mutex::new(None),
            readiness: Mutex::new(None),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Vec<Option<Answer>>> {
        self.answers.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn answers_mut(&mut self) -> &mut Vec<Option<Answer>> {
        self.answers
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Marks every answer.
    #[cfg(feature = "serde")]
    pub(crate) fn mark_all(&mut self) {
        self.answers_mut()
            .iter_mut()
            .for_each(|answer| *answer = None);
        self.forget_summary();
    }

    /// Marks the answer of `transition`.
    pub(crate) fn mark(&mut self, transition: TransitionId) {
        if let Some(answer) = self.answers_mut().get_mut(transition.0 as usize) {
            *answer = None;
        }
        self.forget_summary();
    }

    /// Marks the summary: something in the net, or in a net inside it,
    /// changed.
    pub(crate) fn forget_summary(&mut self) {
        *self
            .summary
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner) = None;
        *self
            .readiness
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// The readiness kept, if one is.
    pub(crate) fn readiness(&self) -> Option<std::sync::Arc<crate::summary::Summary>> {
        self.readiness
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Keeps `readiness`, just worked out.
    pub(crate) fn keep_readiness(&self, readiness: std::sync::Arc<crate::summary::Summary>) {
        *self
            .readiness
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(readiness);
    }

    /// The summary kept, if one is.
    pub(crate) fn summary(&self) -> Option<std::sync::Arc<crate::summary::Summary>> {
        self.summary
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Keeps `summary`, just worked out.
    pub(crate) fn keep_summary(&self, summary: std::sync::Arc<crate::summary::Summary>) {
        *self.summary.lock().unwrap_or_else(PoisonError::into_inner) = Some(summary);
    }

    /// Whether a transition of this net reads external state.
    pub(crate) fn reads_external(&self) -> bool {
        !self.external.is_empty()
    }

    /// The earliest time a kept answer holds until.
    pub(crate) fn earliest_until(&self) -> Option<Instant> {
        self.lock()
            .iter()
            .flatten()
            .filter_map(|answer| answer.until)
            .min()
    }

    /// Marks the answers of the transitions with an arc on `place`.
    fn mark_on_place(&mut self, place: PlaceId) {
        let Kept {
            answers, on_place, ..
        } = self;
        let answers = answers.get_mut().unwrap_or_else(PoisonError::into_inner);
        if let Some(list) = on_place.get(place.0 as usize) {
            for transition in list {
                answers[transition.0 as usize] = None;
            }
        }
        // The place may hold nets: what they hold is summed up afresh.
        self.forget_summary();
    }

    /// Marks the answers of the transitions that name the parameter at
    /// `index`.
    pub(crate) fn mark_param(&mut self, index: usize) {
        let Kept {
            answers, on_param, ..
        } = self;
        let answers = answers.get_mut().unwrap_or_else(PoisonError::into_inner);
        if let Some(list) = on_param.get(index) {
            for transition in list {
                answers[transition.0 as usize] = None;
            }
        }
        self.forget_summary();
    }

    /// The ports a change of this net's own reached since the last call,
    /// emptied.
    pub(crate) fn take_ports(&mut self) -> Vec<PlaceId> {
        std::mem::take(&mut self.ports)
    }
}

/// The names of the parameters a transition's guard, filters or priority
/// read: the parameters whose change reaches its answer. A parameter only
/// its body is handed reaches no answer.
fn names_params(slot: &TransitionSlot) -> Vec<&str> {
    let asked = slot
        .asked
        .iter()
        .flat_map(|asked| asked.inputs.iter())
        .chain(&slot.priority_asked)
        .filter_map(|input| match input {
            crate::guard::AskedInput::Param(name) => Some(name.as_str()),
            crate::guard::AskedInput::Arc(_) => None,
        });
    let filtered = slot
        .filters
        .iter()
        .flatten()
        .flat_map(crate::filter::Filter::parameters);
    asked.chain(filtered).collect()
}

impl Net {
    // ----- marking --------------------------------------------------------

    /// Marks the answers a change to the tokens of `place` reaches, a place
    /// of this net's own or a window: the transitions with an arc on it,
    /// and through a window those on its port in the subnet as well.
    pub(crate) fn touch(&mut self, place: PlaceId) {
        self.kept.mark_on_place(place);
        let Some(window) = self
            .places
            .get(place.0 as usize)
            .and_then(|slot| slot.meta.window)
        else {
            self.note_port(place);
            return;
        };
        if let Some(subnet) = self.places[window.subnet.0 as usize].subnet.as_deref_mut() {
            // The net around made this change, and has marked its own side.
            subnet.net.kept.mark_on_place(window.port);
        }
    }

    /// Notes `place`, if it is one of this net's ports, for the net around
    /// to mark its window on it when it next lifts this net.
    fn note_port(&mut self, place: PlaceId) {
        if self
            .places
            .get(place.0 as usize)
            .is_some_and(|slot| slot.meta.port)
            && !self.kept.ports.contains(&place)
        {
            self.kept.ports.push(place);
        }
    }

    /// Marks the windows on the ports of the subnet at `place` that a change
    /// of the subnet's own reached: the subnet was just lifted.
    pub(crate) fn lift_ports(&mut self, place: PlaceId) {
        let Some(subnet) = self
            .places
            .get_mut(place.0 as usize)
            .and_then(|slot| slot.subnet.as_deref_mut())
        else {
            return;
        };
        let ports = subnet.net.kept.take_ports();
        for port in ports {
            let windows: Vec<PlaceId> = self
                .places
                .iter()
                .enumerate()
                .filter(|(_, slot)| {
                    slot.meta
                        .window
                        .is_some_and(|window| window.subnet == place && window.port == port)
                })
                .map(|(index, _)| PlaceId(index as u32))
                .collect();
            for window in windows {
                self.kept.mark_on_place(window);
            }
        }
    }

    /// Marks the answer of `transition`: its switch, or its own firings,
    /// changed.
    pub(crate) fn mark_transition(&mut self, transition: TransitionId) {
        self.kept.mark(transition);
    }

    /// Marks everything: the net's tokens, parameters or switches were
    /// written all at once.
    #[cfg(feature = "serde")]
    pub(crate) fn mark_all(&mut self) {
        self.kept.mark_all();
    }

    // ----- what is kept, read -----------------------------------------------

    /// `f` of the answer of the transition at `index`, with at least `part`
    /// worked out: the kept one, else worked out now and kept. A guard,
    /// filter, key or priority function that fails leaves the part it was
    /// asked for marked, and its failure goes on to the caller.
    pub(crate) fn answer<R>(
        &self,
        index: usize,
        part: Part,
        f: impl FnOnce(&Answer) -> R,
    ) -> Result<R, SelectionFailed> {
        let kept = {
            let answers = self.kept.lock();
            match answers[index].as_ref() {
                Some(answer) if self.holds(answer) => {
                    if has(answer, part) {
                        if self.kept.check {
                            let answer = answer.clone();
                            drop(answers);
                            self.check_answer(index, &answer);
                            return Ok(f(&answer));
                        }
                        return Ok(f(answer));
                    }
                    Some(answer.clone())
                }
                _ => None,
            }
        };
        let mut answer = match kept {
            Some(answer) => {
                if self.kept.check {
                    self.check_answer(index, &answer);
                }
                answer
            }
            None => self.bindings_now(index),
        };
        let fault = self.complete(index, &mut answer, part).err();
        if answer.until.is_some() {
            // The readiness's earliest time may be this answer's.
            *self
                .kept
                .readiness
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = None;
        }
        self.kept.lock()[index] = Some(answer.clone());
        match fault {
            Some(fault) => Err(fault),
            None => Ok(f(&answer)),
        }
    }

    /// Whether a kept answer still holds: its time has not run out.
    fn holds(&self, answer: &Answer) -> bool {
        answer.until.is_none_or(|until| Instant::now() < until)
    }

    /// Works out what `part` needs of `answer` beyond what it has.
    fn complete(
        &self,
        index: usize,
        answer: &mut Answer,
        part: Part,
    ) -> Result<(), SelectionFailed> {
        match part {
            Part::Bindings => {}
            Part::Enabling => {
                if answer.enabling.is_none() {
                    answer.enabling = Some(self.enabling_now(index));
                }
            }
            Part::Priority => {
                if answer.priority.is_none() {
                    answer.priority = Some(match answer.binding() {
                        Some(binding) => Some(self.priority_now(index, binding)?),
                        None => None,
                    });
                }
            }
            Part::Degree => {
                if answer.degree.is_none() {
                    answer.degree = Some(self.degree_now(index));
                }
            }
        }
        Ok(())
    }

    // ----- answers worked out afresh -----------------------------------------

    /// The bindings of the transition at `index` as the net stands: the one a
    /// launch would take, and when there is none, the one that makes it
    /// enabled.
    pub(crate) fn bindings_now(&self, index: usize) -> Answer {
        let slot = &self.transitions[index];
        let mut answer = Answer {
            launch: None,
            enabling: Some(None),
            priority: None,
            degree: None,
            until: None,
        };
        if !slot.switched_on || slot.room() == 0 {
            answer.priority = Some(None);
            return answer;
        }
        answer.launch = search(
            &self.places,
            &self.params,
            &self.index,
            slot,
            Busy::launching(),
        );
        answer.enabling = match answer.launch {
            Some(_) => None,
            None => Some(self.enabling_now(index)),
        };
        // An answer read from outside the net holds as long as it says.
        answer.until = slot
            .external
            .as_ref()
            .and_then(|external| external.recheck_every)
            .and_then(|every| Instant::now().checked_add(every));
        answer
    }

    /// The binding that makes the transition at `index` enabled, every token
    /// counted, busy or not.
    pub(crate) fn enabling_now(&self, index: usize) -> Option<Found> {
        let slot = &self.transitions[index];
        if !slot.switched_on || slot.room() == 0 {
            return None;
        }
        search(
            &self.places,
            &self.params,
            &self.index,
            slot,
            Busy::enabling(),
        )
    }

    /// The priority of `binding` for the transition at `index`: a number, or
    /// its function asked, refused when it is not finite.
    pub(crate) fn priority_now(
        &self,
        index: usize,
        binding: &Found,
    ) -> Result<f64, SelectionFailed> {
        let slot = &self.transitions[index];
        let priority = match &slot.priority {
            PriorityInfo::Number(number) => *number,
            PriorityInfo::Function(function) => function.ask(&handed(
                &self.places,
                &self.params,
                slot,
                &slot.priority_asked,
                |arc| binding.get(arc),
            )),
        };
        let transition = TransitionId(index as u32);
        let fault = if priority.is_nan() {
            SelectionFault::NanPriority {
                transition,
                name: slot.name.clone(),
            }
        } else if priority.is_infinite() {
            SelectionFault::InfinitePriority {
                transition,
                name: slot.name.clone(),
            }
        } else {
            return Ok(priority);
        };
        Err(SelectionFailed::new(fault))
    }

    /// The enabling degree of the transition at `index`: how many firings
    /// of it could launch at once, each with tokens of its own, the room its
    /// auto-concurrency leaves at most.
    pub(crate) fn degree_now(&self, index: usize) -> u32 {
        let slot = &self.transitions[index];
        if !slot.switched_on {
            return 0;
        }
        let room = slot.room();
        let mut aside: Vec<(PlaceId, usize)> = Vec::new();
        let mut degree = 0;
        while degree < room {
            let Some(found) = search_setting_aside(
                &self.places,
                &self.params,
                &self.index,
                slot,
                Busy::launching(),
                &aside,
            ) else {
                break;
            };
            degree += 1;
            if degree == room {
                break;
            }
            let before = aside.len();
            for (&(place, kind), chosen) in slot.inputs.iter().zip(&found) {
                if kind.consumes() {
                    aside.extend(chosen.positions().into_iter().map(|at| (place, at)));
                }
            }
            if aside.len() == before {
                // A binding that takes nothing is found again, as often as
                // there is room.
                return room;
            }
        }
        degree
    }

    /// What every choice and every reading does first: where the net checks
    /// what it keeps, the check, of this net and every net inside it.
    pub(crate) fn begin_need(&self) {
        self.forget_external();
        if self.kept.check {
            self.check_deep();
        }
    }

    /// Marks the answers of the transitions that read external state, to
    /// be asked again.
    pub(crate) fn forget_external(&self) {
        if !self.kept.external.is_empty() {
            let mut answers = self.kept.lock();
            for &index in &self.kept.external {
                answers[index] = None;
            }
        }
    }

    // ----- the check ----------------------------------------------------------

    /// Asks the net to check what it keeps, or stops it: while on, every
    /// choice and every reading works each answer it uses out afresh as
    /// well, compares the two, and panics naming the net, the transition and
    /// what differed. For tests: it finds a guard, filter or priority
    /// function that reads something the net does not hold. Off unless
    /// asked, and then it costs nothing.
    pub fn check_kept_answers(&mut self, on: bool) {
        self.kept.check = on;
    }

    /// Whether this net checks what it keeps
    /// ([`check_kept_answers`](Net::check_kept_answers)).
    pub fn checks_kept_answers(&self) -> bool {
        self.kept.check
    }

    /// Checks every answer this net keeps, and those of every net inside it
    /// at any depth, against answers worked out afresh.
    fn check_deep(&self) {
        let answers: Vec<Option<Answer>> = self.kept.lock().clone();
        for (index, answer) in answers.iter().enumerate() {
            if let Some(answer) = answer
                && self.holds(answer)
            {
                self.check_answer(index, answer);
            }
        }
        self.check_summary();
        self.each_net_at_rest(&mut |inner| inner.check_deep());
    }

    /// Calls `visit` with each net directly inside this one: a subnet, or a
    /// net a token in a place carries, but not one a firing has taken.
    pub(crate) fn each_net_at_rest(&self, visit: &mut dyn FnMut(&Net)) {
        if !self.holds_nets {
            return;
        }
        for slot in &self.places {
            if slot.meta.window.is_some() {
                continue;
            }
            if let Some(subnet) = &slot.subnet {
                visit(&subnet.net);
                continue;
            }
            let Some(nested) = slot.meta.nested else {
                continue;
            };
            for (_, value) in &slot.tokens {
                let value: &dyn std::any::Any = &**value;
                for (_, inner) in (nested.nets)(value) {
                    visit(inner);
                }
            }
        }
    }

    /// Compares the kept `answer` of the transition at `index` with one
    /// worked out afresh, part by part as far as the kept one goes, and
    /// panics where they differ.
    fn check_answer(&self, index: usize, answer: &Answer) {
        // Asked again at every choice and reading, and free to answer
        // otherwise each time.
        if self.transitions[index].external.is_some() {
            return;
        }
        let fresh = self.bindings_now(index);
        let differ = |what: &str, kept: &dyn std::fmt::Debug, fresh: &dyn std::fmt::Debug| {
            panic!(
                "the net {:?} kept an answer for its transition {:?} that no longer holds: \
                 {what} kept {kept:?}, worked out afresh {fresh:?}",
                self.id, self.transitions[index].name,
            )
        };
        if fresh.launch != answer.launch {
            differ("the launch binding", &answer.launch, &fresh.launch);
        }
        let today = {
            let slot = &self.transitions[index];
            slot.switched_on && slot.room() > 0 && {
                let enabled = self.enabling_now(index).is_some();
                enabled || (lists_may_differ(slot) && fresh.launch.is_some())
            }
        };
        if today != answer.enabled() {
            differ("enabled", &answer.enabled(), &today);
        }
        if let Some(enabling) = &answer.enabling {
            let now = self.enabling_now(index);
            if *enabling != now {
                differ("the enabling binding", enabling, &now);
            }
        }
        if let Some(priority) = answer.priority {
            let now = match answer.binding() {
                Some(binding) => match self.priority_now(index, binding) {
                    Ok(now) => Some(now),
                    Err(failed) => differ("the priority", &priority, &failed),
                },
                None => None,
            };
            if priority != now {
                differ("the priority", &priority, &now);
            }
        }
        if let Some(degree) = answer.degree {
            let now = self.degree_now(index);
            if degree != now {
                differ("the enabling degree", &degree, &now);
            }
        }
    }
}

/// Whether the arcs a launch would choose may differ from those that make
/// the transition enabled, beyond the tokens in use: a designer's guard or a
/// filter over all may answer otherwise for other tokens.
pub(crate) fn lists_may_differ(slot: &TransitionSlot) -> bool {
    !slot.asked.is_empty()
        || slot
            .filters
            .iter()
            .flatten()
            .any(|filter| filter.over_all().is_some())
}

/// Whether `answer` has what `part` needs.
fn has(answer: &Answer, part: Part) -> bool {
    match part {
        Part::Bindings => true,
        Part::Enabling => answer.enabling.is_some(),
        Part::Priority => answer.priority.is_some(),
        Part::Degree => answer.degree.is_some(),
    }
}
