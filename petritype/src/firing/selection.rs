//! Which transitions could fire, and which one does: the enabling check,
//! priority and firable, the selector, the tie-break and the choice a step
//! makes.

use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::amount_arcs::AmountHeld;
use crate::aside::Aside;
use crate::deep::{Busy, FiringInside};
use crate::error::{
    NetError, NotEnabledReason, Outranked, PathStep, SelectionFailed, SelectionFault, TokenUse,
};
use crate::ids::{NetId, PlaceId, TokenId, TransitionId};
use crate::kept::{Answer, Part, Wait};
use crate::limits::{Unfit, held_back};
use crate::net::{Net, arc_slot};
use crate::param::param_slot;
use crate::place::{PlaceSlot, is_read};
use crate::priority::Offered;
use crate::sealed::GuardInput;
use crate::search::{Found, moves_nothing, search_setting_aside, search_without_limits};
use crate::transition::{TransitionSlot, UnderWay};
use crate::waits::Gate;

use super::in_flight::Outranker;

/// How a net breaks a tie among the transitions it would offer a selector,
/// when it has none: the firable transitions that can launch now, which
/// share one [priority](crate::priority).
///
/// The choice shapes how a pipeline drains, and neither shape is more
/// correct than the other. Places are FIFO, so in a chain
/// `A -> First -> B -> Second -> C` with several tokens in `A`:
///
/// - [`FirstDeclared`](TieBreak::FirstDeclared) keeps choosing `First` while
///   `A` has anything in it, so the tokens move in **batches**: every one
///   through stage one before any reaches stage two.
/// - [`LastDeclared`](TieBreak::LastDeclared) prefers the stage furthest
///   along, so each token **flows** all the way through before the next one
///   enters.
/// - [`RoundRobin`](TieBreak::RoundRobin) takes the transitions in turn, so
///   the stages **alternate**, `First`, `Second`, `First`, `Second`, for as
///   long as both can fire.
///
/// It is a setting rather than a rule for that reason, part of the net's
/// definition and fixed when the net is built, as its selector is
/// ([`NetBuilder::tie_break`](crate::NetBuilder::tie_break)), so that what
/// a topology sends and a drawing shows stays true. The default is
/// `FirstDeclared`, which is the Python library's definition-order rule. A
/// net's [selector](crate::NetBuilder::selector) makes its own choice and
/// ignores it. With `serde` it is written in snake case,
/// `"first_declared"`, `"last_declared"` or `"round_robin"`, as a topology
/// carries it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize),
    serde(rename_all = "snake_case")
)]
#[non_exhaustive]
pub enum TieBreak {
    /// Ties go to the transition declared first: batch order.
    #[default]
    FirstDeclared,
    /// Ties go to the transition declared last: flow order.
    LastDeclared,
    /// Ties go to the first transition declared *after* the one the tie-break
    /// chose last, wrapping round to the first declared when none
    /// follows: turn order. Python petritype's
    /// `tie_break="round_robin"`.
    ///
    /// That last choice is the *cursor*, one per net, inner nets included.
    /// It moves whenever a choice of the tie-break is taken to be fired (by
    /// an unnamed [`fire`](Net::fire), each launch of a [`step`](Net::step),
    /// the drivers and the protocol runner) under any tie-break, though only
    /// this one reads it. A selector and a named `fire` neither read nor
    /// move it. With no cursor yet the
    /// first declared wins: in a fresh net, and in one restored from JSON
    /// or duplicated (`Net::duplicate`, with the `serde` feature), since the
    /// cursor is kept in memory only and a restored net starts its round
    /// afresh. A switched-off transition is not enabled, so it is never a
    /// candidate.
    RoundRobin,
}

/// Where one transition stands with respect to firing, as
/// [`Net::transition_statuses`] and [`Net::transition_status`] tell it to a
/// reader: everything about it, worked out once. A guard, filter, key,
/// binding or priority function that panics is caught there and told
/// ([`enabling_failed`](TransitionStatus::enabling_failed),
/// [`binding_failed`](TransitionStatus::binding_failed),
/// [`priority_failed`](TransitionStatus::priority_failed)), never let go
/// on.
///
/// ```
/// use petritype::{Lent, NetBuilder, ReadArc, TakeArc};
///
/// let mut b = NetBuilder::new();
/// let light = b.place::<u32>("Light");
/// let looks = b.place::<()>("Looks");
/// b.seed(light, [1]);
/// b.seed(looks, [()]);
/// let look = b.transition("Look", (TakeArc::new(looks).named("look"), ReadArc::new(light).named("light")), (), |_: Lent<()>, _: &u32| {}).id();
/// let change = b.transition("Change", (TakeArc::new(light).named("light"),), (), |_: Lent<u32>| {}).id();
/// let mut net = b.build()?;
///
/// let reading = net.fire(look)?.expect("named");
/// let status = net.transition_status(change).expect("a transition of the net");
/// assert!(status.enabled && status.waiting_for_free_token);
/// assert_eq!(status.enabling_degree, 0);
/// net.wait(&[reading])?;
/// let status = net.transition_status(change).expect("a transition of the net");
/// assert!(!status.waiting_for_free_token);
/// assert_eq!(status.enabling_degree, 1);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct TransitionStatus {
    /// Whether it is enabled, by the rules in [`Net::enabled`]; false for
    /// one whose guard, filters or key functions panicked before a binding
    /// was found ([`enabling_failed`](TransitionStatus::enabling_failed)).
    pub enabled: bool,
    /// Its enabling degree: how many more of its firings could start now,
    /// 0 where it is not enabled. The search for a binding a launch makes,
    /// oldest tokens first, made again with the tokens each binding found
    /// would take set aside, until none is left or its
    /// [auto-concurrency](crate::TransitionBuilder::auto_concurrency) less
    /// the firings in flight is reached; a transition that
    /// [fires in batches](crate::TransitionBuilder::batch) counts batch
    /// firings. Only tokens free now count: a token a firing in flight
    /// reads, or an abandoned function still holds, is passed over by an
    /// arc that takes, and one whose carried net has a firing in flight by
    /// an arc that takes or reads, but one that only passes its tokens on, of
    /// a transition of one try that does not wait for its launch. A guard, filter, key or binding function
    /// that panics as a later firing is searched for stops the count there:
    /// the firings counted before it, 1 or more, told
    /// [`enabling_failed`](TransitionStatus::enabling_failed) or
    /// [`binding_failed`](TransitionStatus::binding_failed).
    pub enabling_degree: u32,
    /// Whether it is enabled with an enabling degree of 0, waiting for a
    /// free token: every binding it has fits only tokens in use, as above,
    /// or, for an arc that takes, does not pass on every token it takes and
    /// does not [cancel what is reserved](crate::TakeArc::cancels_reserved),
    /// one whose carried net has a firing reserved. It can launch once such
    /// a firing lands, a reservation is cancelled, or such a function
    /// returns. Or what it takes at a quantitative place fits but for what
    /// other firings [read](crate::QuantityRef::read) there, until they end.
    pub waiting_for_free_token: bool,
    /// What a place's limit alone holds it back by, for a transition that
    /// is not enabled: a limit's reason, never one for its switch, its
    /// auto-concurrency or a shortage of tokens, which
    /// [`Net::why_held_back`] gives too.
    pub held_back: Option<NotEnabledReason>,
    /// The firing in flight inside a token that it waits for, where it has no
    /// binding and an arc of it that needs a token has the filter
    /// [`nothing_in_flight_inside`](crate::Filter::nothing_in_flight_inside),
    /// which has accepted none and refused one for the work inside it alone.
    /// `None` where another part of the filter is a designer's and the search
    /// for a binding did not come to the arc.
    pub waiting_for_work_inside: Option<crate::WorkInside>,
    /// Where it has no binding, the failure that makes the key `quiescent` or
    /// `completed` false of the first token that the filter of an arc of it refused
    /// for that, where the filter accepted fewer tokens than the arc needs, or that
    /// an inhibitor arc counts for that, where the arc would be met without such
    /// tokens. What failed is a guard, a filter or a binding function, as the nets
    /// the token carries were judged
    /// ([`Net::is_quiescent_deep`](crate::Net::is_quiescent_deep),
    /// [`Net::completed`](crate::Net::completed)). `None`
    /// where something else also keeps those nets from being so.
    ///
    /// Of an arc that a [`same_key`](crate::Guard::same_key) pairs, only the
    /// tokens that have one to pair with count as accepted. What the arcs with the
    /// same filter at one place need is counted together. Two filters of a function
    /// that captures something are the same where one is a clone of the other.
    pub failure_inside: Option<crate::FailureInside>,
    /// Where it has no binding, the first token that the filter of an arc of it
    /// refused, or that an inhibitor arc counts, as it lacks the key `completed`: the
    /// nets it carries declare no completion criteria
    /// ([`completion_criterion`](crate::NetBuilder::completion_criterion)). Judged
    /// as [`failure_inside`](Self::failure_inside) is.
    pub no_completion_criteria: Option<crate::WaitingToken>,
    /// The priority of the binding a launch would take, the oldest, or of
    /// a transition that waits for a free token the oldest counting the
    /// tokens in use; `None` for a transition with no binding, and for one
    /// whose guard or priority failed.
    pub priority: Option<f64>,
    /// Whether it is firable: enabled, and no transition of higher priority
    /// in its net firable or with a firing in flight.
    pub firable: bool,
    /// What holds it back by priority, as the
    /// [`Outranked`](crate::Outranked) refusal names it, for a transition
    /// that is enabled, not firable and below a firable transition or a
    /// firing in flight, a timed one not yet due, or whose timing failed,
    /// included.
    pub outranked_by: Option<Outranker>,
    /// Whether its guard or one of its filters panicked as its enabling was
    /// worked out: as its bindings were searched for, its enabling degree
    /// counted, or what a place's limit holds it back by looked for. Where
    /// no binding was found before the panic, the transition is told not
    /// enabled, at degree 0, not firable, with no priority, holding nothing
    /// back and held back by nothing, and nothing else is told of it; where
    /// the panic stopped the count of its enabling degree, it is told
    /// enabled, its degree the firings counted before the panic, and as for
    /// its binding in all else, firable, holding lower ones back and held
    /// back (`rules/enabling.md` 7). A key function that panics as the
    /// search reads a token's key is told so too.
    pub enabling_failed: bool,
    /// Whether its [binding function](crate::binding_function) failed as
    /// its enabling was worked out: it panicked, or answered a token it was
    /// not handed or one token twice. Such a transition is told as one whose
    /// guard failed is, at whichever stage, but with this in place of
    /// [`enabling_failed`](TransitionStatus::enabling_failed).
    pub binding_failed: bool,
    /// Whether its priority function failed, asked of the binding a launch
    /// would take: it answered what is not a finite number, or panicked.
    /// Such a transition is not firable, holds nothing back and is
    /// outranked by nothing.
    pub priority_failed: bool,
    /// For a [timed](crate::timing) transition that is enabled, since when:
    /// the clock's reading when it was noted enabled, or when it was last
    /// chosen to fire while it stayed enabled.
    pub enabled_since: Option<crate::SystemTime>,
    /// For a timed transition that is enabled, when it is due: its timing's
    /// answer for its start. It is firable from then, priority allowing.
    pub due: Option<crate::SystemTime>,
    /// Whether its timing failed: it is enabled, and its timing function
    /// failed, or a parameter its standard timing reads holds a value it
    /// cannot use. It is then not firable and holds nothing back, and tells
    /// its priority and what outranks it.
    pub timing_failed: bool,
}

impl TransitionStatus {
    /// The status of a transition whose guard, one of its filters or, where
    /// `binding`, its binding function failed as its enabling was worked
    /// out: that alone is told.
    fn failed_enabling(binding: bool) -> TransitionStatus {
        TransitionStatus {
            enabled: false,
            enabling_degree: 0,
            waiting_for_free_token: false,
            held_back: None,
            waiting_for_work_inside: None,
            failure_inside: None,
            no_completion_criteria: None,
            priority: None,
            firable: false,
            outranked_by: None,
            enabling_failed: !binding,
            binding_failed: binding,
            priority_failed: false,
            enabled_since: None,
            due: None,
            timing_failed: false,
        }
    }
}

/// Whether a transition is enabled, its enabling degree, what a place's
/// limit holds it back by, the work inside a token it waits for, and, where a
/// designer's function stopped the count of its enabling degree, whether it
/// was its binding function, as its status tells them.
type Described = (
    bool,
    u32,
    (
        Option<NotEnabledReason>,
        Option<crate::WorkInside>,
        Option<crate::FailureInside>,
        Option<crate::WaitingToken>,
    ),
    Option<bool>,
);

/// One transition as the choice sees it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Ranked {
    /// The priority of its binding, for a transition that is enabled.
    pub(crate) priority: Option<f64>,
    /// Whether it can launch now.
    pub(crate) launch: bool,
    /// For a timed transition that is due, its due instant: the choice
    /// offers the earliest due first.
    pub(crate) due: Option<crate::SystemTime>,
}

impl Ranked {
    /// A transition with no binding.
    const NONE: Ranked = Ranked {
        priority: None,
        launch: false,
        due: None,
    };
}

/// Every transition of a net as its choice sees it, and the highest
/// priority there is among them and its firings in flight.
#[derive(Debug)]
pub(crate) struct Ranking {
    /// By declaration index.
    pub(crate) each: Vec<Ranked>,
    /// The highest priority of an enabled transition or a firing in flight,
    /// `None` with neither.
    pub(crate) top: Option<f64>,
}

impl Ranking {
    /// Whether the transition at `index` is firable: enabled, at the top.
    pub(crate) fn is_firable(&self, index: usize) -> bool {
        self.each[index].priority.is_some() && self.each[index].priority == self.top
    }

    /// The firable transitions, in declaration order.
    pub(crate) fn firable(&self) -> Vec<TransitionId> {
        (0..self.each.len())
            .filter(|&index| self.is_firable(index))
            .map(|index| TransitionId::new(index as u32))
            .collect()
    }

    /// What a selector is offered: the firable transitions that can launch
    /// now, in declaration order, and of the timed ones among the firable,
    /// only those due earliest ([`due_first`]).
    pub(crate) fn offer(&self) -> Vec<TransitionId> {
        let firable: Vec<(TransitionId, bool, Option<crate::SystemTime>)> = (0..self.each.len())
            .filter(|&index| self.is_firable(index))
            .map(|index| {
                let ranked = &self.each[index];
                (TransitionId::new(index as u32), ranked.launch, ranked.due)
            })
            .collect();
        due_first(&firable)
    }
}

/// Of `firable`, each with whether it can launch and, for a timed one,
/// its due instant, those that can launch, in their order, a timed one
/// only where no other firable is due earlier: one that came due later is
/// never chosen before one that came due earlier.
pub(crate) fn due_first(
    firable: &[(TransitionId, bool, Option<crate::SystemTime>)],
) -> Vec<TransitionId> {
    let earliest = firable.iter().filter_map(|&(_, _, due)| due).min();
    firable
        .iter()
        .filter(|&&(_, launch, due)| launch && (due.is_none() || due == earliest))
        .map(|&(transition, _, _)| transition)
        .collect()
}

/// A choice made: the transition, and the priority its firing keeps.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Choice {
    pub(crate) transition: TransitionId,
    pub(crate) priority: f64,
}

/// What a step goes by, fixed as it starts.
pub(crate) struct StepMembers {
    /// The firable transitions, which share one priority, in declaration
    /// order; in a net of one priority, those of them that can launch.
    pub(crate) firable: Vec<TransitionId>,
    /// Those of them that could launch then, whenever each is due, and have not
    /// had their turn: the only ones that may launch in the step.
    pub(crate) members: Vec<TransitionId>,
    /// The timed ones of `firable` that have had no turn in the step, each with
    /// its due instant as the step started.
    timed: Vec<(TransitionId, crate::SystemTime)>,
    /// The step's priority, which each of its firings keeps.
    pub(crate) level: f64,
}

impl StepMembers {
    /// Notes that `transition` has had its turn in the step, and launches no
    /// more in it.
    pub(crate) fn had_turn(&mut self, transition: TransitionId) {
        self.members.retain(|&each| each != transition);
        self.timed.retain(|&(each, _)| each != transition);
    }
}

impl Net {
    // ----- the enabling check ---------------------------------------------

    /// Every transition that could fire right now, in declaration order.
    ///
    /// A transition is enabled when it is switched on (see
    /// [`switch_on`](Net::switch_on) / [`switch_off`](Net::switch_off)), has
    /// fewer firings in flight than its
    /// [auto-concurrency](crate::TransitionBuilder::auto_concurrency), and
    /// has a binding: a choice of tokens for every input arc that the arcs'
    /// filters and its [guard](crate::Guard) accept.
    ///
    /// - Every [`InhibitorArc`](crate::InhibitorArc) finds its place holding
    ///   fewer than its count of tokens its filter accepts, every token in
    ///   the place counted, one that another arc of this transition would
    ///   take included.
    /// - Every other arc has its tokens: one, or the number of its
    ///   [list](crate::TakeArc::list_of), that its filter accepts, or for an
    ///   arc of all ([`ResetArc`](crate::ResetArc),
    ///   [`SurveyArc`](crate::SurveyArc)) every such token, at least its
    ///   [least](crate::ResetArc::at_least), none included when it has
    ///   none. A [`ReadArc`](crate::ReadArc) consumes nothing but still
    ///   needs its token. Arcs that share a place never choose one token twice.
    /// - The guard, if there is one, says yes to the choice.
    ///
    /// A token a firing in flight reads, or one whose carried net has a
    /// firing in flight, is in its place and counts here, though a launch
    /// passes it over: a transition that fits only such tokens is enabled
    /// with an [enabling degree](TransitionStatus::enabling_degree) of 0 and
    /// cannot launch, and [`waiting`](Net::waiting) says why. One that can launch
    /// is enabled, also where only the tokens free to it let its guard
    /// pass.
    ///
    /// Of several bindings the first is chosen, arcs in declaration order,
    /// each arc's tokens oldest first, so that runs repeat; a launch fires
    /// that one. Arcs that share no place and are
    /// paired with no other choose through the key index alone when the
    /// transition has no designer's guard, as cheaply as one lookup.
    ///
    /// Read from what the net keeps of each transition, worked out again
    /// only where a change could reach it, and for a transition that reads
    /// external state in each piece of work: the list is always current.
    /// Filters and guards run as an answer is worked out, each asked once
    /// of the same tokens.
    ///
    /// ```
    /// # use petritype::{Lent, NetBuilder, TakeArc};
    /// # let mut b = NetBuilder::new();
    /// # let inbox = b.place::<u32>("Inbox");
    /// # b.port(inbox);
    /// # let out = b.place::<u32>("Out");
    /// let double = b
    ///     .transition("Double", (TakeArc::new(inbox).named("inbox"),), (out.named("out"),), |n: Lent<u32>| (*n * 2,))
    ///     .id();
    /// let mut net = b.build()?;
    ///
    /// assert!(net.enabled().is_empty(), "Inbox is empty");
    /// net.put(inbox, 21);
    /// assert_eq!(net.enabled(), [double]);
    /// # Ok::<(), petritype::BuildError>(())
    /// ```
    pub fn enabled(&self) -> Vec<TransitionId> {
        let _work = self.begin_need();
        (0..self.transitions.len())
            .filter(|&index| self.kept_enabled(index))
            .map(|index| TransitionId::of(self.family(), index))
            .collect()
    }

    /// Why this transition is not [enabled](TransitionStatus::enabled): the
    /// reason a [`fire`](Net::fire) of it would give in its
    /// [`NetError::NotEnabled`], switched off, its auto-concurrency
    /// reached, no binding, or a place's limit, the place named; `None`
    /// for an enabled transition, and for an unknown id. It changes
    /// nothing, and asks the guards no more than the refusal would: what a
    /// viewer shows beside a transition that is held back.
    ///
    /// ```
    /// use petritype::{Lent, NetBuilder, NotEnabledReason, TakeArc};
    ///
    /// let mut b = NetBuilder::new();
    /// let inbox = b.place::<u32>("Inbox");
    /// let shelf = b.place::<u32>("Shelf");
    /// b.capacity(shelf, 1);
    /// b.seed(inbox, [1, 2]);
    /// b.seed(shelf, [0]);
    /// let stock = b
    ///     .transition("Stock", (TakeArc::new(inbox).named("item"),), (shelf.named("shelf").passing_on("item"),), |item: Lent<u32>| (item.pass_on(),))
    ///     .id();
    /// let net = b.build()?;
    /// assert!(matches!(
    ///     net.why_held_back(stock),
    ///     Some(NotEnabledReason::NoRoom { room: 0, needs: 1, .. })
    /// ));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn why_held_back(&self, transition: TransitionId) -> Option<NotEnabledReason> {
        let index = transition.0 as usize;
        if index >= self.transitions.len() {
            return None;
        }
        let _work = self.begin_need();
        if self.kept_enabled(index) {
            return None;
        }
        match self.not_enabled(transition) {
            NetError::NotEnabled { reason, .. } => Some(*reason),
            _ => unreachable!("a transition that is not enabled is refused as not enabled"),
        }
    }

    /// Every transition with a firing in flight, in declaration order, once
    /// however many of its firings are.
    ///
    /// A firing is in flight from its launch until a call of the net lands
    /// it or fails it ([`wait`](Net::wait), [`catch_up`](Net::catch_up),
    /// the next [`fire`](Net::fire) or [`step`](Net::step), or a run): this
    /// read, like every read, still lists a firing whose transition
    /// function has returned or whose time is up. A transition is in flight
    /// until its last firing in flight lands or fails. The list is what a
    /// visualiser highlights, and what a driver waits on before it decides
    /// that a net is quiescent: nothing is enabled and nothing is airborne.
    pub fn in_flight(&self) -> Vec<TransitionId> {
        self.transitions
            .iter()
            .enumerate()
            .filter(|(_, slot)| slot.in_flight())
            .map(|(index, _)| TransitionId::of(self.family(), index))
            .collect()
    }

    /// Whether a firing of this one transition is in flight, launched: a
    /// reserved one is not. An unknown id is not in flight.
    ///
    /// A transition with as many firings reserved, in flight or between
    /// tries as its [auto-concurrency](crate::TransitionBuilder::auto_concurrency) is
    /// never [enabled](Net::enabled), whatever its places hold and whatever
    /// its switch says; how many it has is its
    /// [counts](Net::transition_counts)' [`unended`](crate::Counts::unended).
    pub fn is_in_flight(&self, transition: TransitionId) -> bool {
        self.transitions
            .get(transition.0 as usize)
            .is_some_and(|slot| slot.in_flight())
    }

    /// Whether the transition at `index` is enabled, from what the net
    /// keeps.
    ///
    /// A transition that can launch is enabled too. Passing over the tokens
    /// in use only takes candidates away, so that follows from the first
    /// search, but for a survey arc, whose list leaves out a token whose
    /// nets have a firing in flight, and a filter over all, handed the
    /// tokens free to its arc: a designer's guard or such a filter may pass
    /// the shorter list and not the whole. So a transition that can launch
    /// is enabled, and only one that cannot is searched for with every token
    /// counted.
    pub(crate) fn kept_enabled(&self, index: usize) -> bool {
        self.answer(index, Part::Bindings, Answer::enabled)
            .expect("the bindings ask no priority")
    }

    /// Whether the transition at `index` can launch now, as
    /// [`launchable`](Net::launchable) says, from what the net keeps.
    pub(crate) fn kept_can_launch(&self, index: usize) -> bool {
        self.answer(index, Part::Bindings, |answer| answer.launch.is_some())
            .expect("the bindings ask no priority")
    }

    /// The binding a launch of the transition at `index` would take now, if
    /// it can launch, from what the net keeps.
    pub(crate) fn kept_launch(&self, index: usize) -> Option<Found> {
        self.answer(index, Part::Bindings, |answer| answer.launch.clone())
            .expect("the bindings ask no priority")
    }

    /// The binding that makes the transition at `index` enabled, every token
    /// counted whether busy or not, from what the net keeps.
    pub(crate) fn kept_enabling(&self, index: usize) -> Option<Found> {
        self.answer(index, Part::Enabling, |answer| {
            answer.enabling.clone().flatten()
        })
        .expect("the enabling binding asks no priority")
    }

    /// The enabling degree of the transition at `index`, from what the net
    /// keeps, and, where a designer's function stopped its count, whether
    /// it was its binding function ([`Stopped`](crate::kept::Stopped)).
    pub(crate) fn kept_degree(&self, index: usize) -> (u32, Option<bool>) {
        self.answer(index, Part::Degree, |answer| {
            (
                answer.degree.expect("the degree was worked out"),
                answer.stopped_by_binding(),
            )
        })
        .expect("the degree asks no priority")
    }

    /// Every transition that can launch now, in declaration order: what
    /// each choice of the net's own offers the selector, in an unnamed
    /// `fire`, a `step` and a run alike.
    ///
    /// A transition can launch now when it is [enabled](Net::enabled) and
    /// has a binding of tokens no firing in flight needs alone ([`Busy`]):
    /// every arc that takes passes over the tokens firings are reading,
    /// choosing the oldest free ones; every arc that takes or reads passes
    /// over a token whose carried net has a firing in flight, whoever
    /// launched it; and a reset arc has none of the tokens it would take so
    /// held. One that is enabled and cannot launch only waits for those
    /// firings to land ([`waiting`](Net::waiting) says which); nothing
    /// holds them back for it, and who goes first among those that can
    /// launch is the selector's choice.
    pub(crate) fn launchable(&self) -> Vec<TransitionId> {
        (0..self.transitions.len())
            .filter(|&index| self.kept_can_launch(index))
            .map(|index| TransitionId::of(self.family(), index))
            .collect()
    }

    // ----- priority and firable --------------------------------------------

    /// The priority of this transition now: that of the binding a launch
    /// would take, the oldest, or, for a transition that
    /// [waits for a free token](TransitionStatus::waiting_for_free_token),
    /// of the oldest binding counting the tokens in use, the one that makes
    /// it enabled. `Ok(None)` for a transition with no binding, one that is
    /// not [enabled](Net::enabled), and for an unknown id: it has no
    /// priority and holds nothing back.
    ///
    /// ```
    /// use petritype::{Launch, Lent, NetBuilder, Priority, TakeArc};
    ///
    /// let mut b = NetBuilder::new();
    /// let jobs = b.place::<u32>("Jobs");
    /// let done = b.place::<u32>("Done");
    /// b.seed(jobs, [3, 8]);
    /// let work = b
    ///     .transition("Work", (TakeArc::new(jobs).named("job"),), (done.named("done").passing_on("job"),), |n: Lent<u32>| (n.pass_on(),))
    ///     .priority(Priority::function("size", ("job",), |job: &u32| f64::from(*job)))
    ///     .id();
    /// let mut net = b.build()?;
    ///
    /// assert_eq!(net.priority_of(work)?, Some(3.0), "the oldest job");
    /// net.fire_with(None, Launch::WAIT)?;
    /// net.fire_with(None, Launch::WAIT)?;
    /// assert_eq!(net.priority_of(work)?, None, "no binding, no priority");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`SelectionFailed`] when its priority function answers `NaN`
    /// ([`SelectionFault::NanPriority`]) or an infinity
    /// ([`SelectionFault::InfinitePriority`]).
    pub fn priority_of(&self, transition: TransitionId) -> Result<Option<f64>, SelectionFailed> {
        if transition.0 as usize >= self.transitions.len() {
            return Ok(None);
        }
        let _work = self.begin_need();
        Ok(self.kept_ranked(transition.0 as usize)?.priority)
    }

    /// Every firable transition, in declaration order: each
    /// [enabled](Net::enabled) with no transition of higher
    /// [priority](crate::priority) in this net firable or with a firing in
    /// flight, whose priority is the one worked out at its launch. A
    /// transition that waits for a free token is firable too, and holds
    /// lower ones back, though it cannot launch until a token is free. They
    /// share one priority. One transition's is its
    /// [status](Net::transition_status)'s `firable`.
    ///
    /// # Errors
    ///
    /// [`SelectionFailed`] for the first enabled transition, in declaration
    /// order, whose priority function answers what is not a finite number,
    /// or whose timing failed: which transitions are firable needs every
    /// priority. A [status](Net::transition_status) reads on.
    pub fn firable(&self) -> Result<Vec<TransitionId>, SelectionFailed> {
        let _work = self.begin_need();
        Ok(self
            .ranking()?
            .firable()
            .into_iter()
            .map(|transition| TransitionId::of(self.family(), transition.0 as usize))
            .collect())
    }

    /// Where every transition stands, in declaration order, as a reader
    /// such as a viewer or a runner tells it: its priority and whether
    /// it is firable.
    ///
    /// Where [`firable`](Net::firable) fails, this reads on, and no
    /// designer's function that fails makes it fail: a transition whose
    /// guard or filters panic, at any stage of the working-out, is told
    /// [`enabling_failed`](TransitionStatus::enabling_failed), not enabled
    /// where no binding was found before the panic; one whose priority
    /// function answers what is not a finite number, or panics,
    /// [`priority_failed`](TransitionStatus::priority_failed); one whose
    /// timing failed, `timing_failed`. Each of those is told not firable,
    /// and holds nothing back in this reading. The panic is caught here and
    /// goes no further: it is kept for the piece of work, so that a choice
    /// in it fails with the same words without asking again. One that
    /// stopped the count of an enabling degree, a binding found, is told
    /// beside the transition enabled for that binding, which a choice takes
    /// asking nothing.
    ///
    /// Each also says whether it is enabled, its enabling degree, whether
    /// it waits for a free token, what a place's limit holds it back by,
    /// what outranks it, whether its priority function failed and a timed
    /// one's wait, from the same answers: one piece of work, in which each
    /// designer's function is asked once of the same tokens.
    /// [`transition_status`](Net::transition_status) gives one transition's.
    pub fn transition_statuses(&self) -> Vec<TransitionStatus> {
        let _work = self.begin_need();
        let now = self.timed_now();
        let stood: Vec<(Ranked, Option<f64>, bool, bool)> = (0..self.transitions.len())
            .map(|index| self.stands(index, now, false))
            .collect();
        let described: Vec<(Option<Described>, Option<Wait>)> = (0..self.transitions.len())
            .map(|index| (self.described(index), self.wait_of(index)))
            .collect();
        // One whose search for a binding failed has none, and holds nothing
        // back; one whose enabling degree's count failed holds back as its
        // binding does.
        let ranking = self.ranked_all(stood.iter().map(|stood| stood.0).collect());
        let outranker = self.outranker(&ranking);
        stood
            .into_iter()
            .zip(described)
            .enumerate()
            .map(
                |(index, ((_, priority, priority_failed, timing_failed), described))| {
                    let (Some((enabled, enabling_degree, why, stopped)), wait) = described else {
                        return TransitionStatus::failed_enabling(self.binding_failed(index));
                    };
                    // By the priority it is told, so that a timed transition not
                    // yet due is held back as it will be once due, and one whose
                    // timing failed as it will be once that answers.
                    let outranked = !ranking.is_firable(index)
                        && priority
                            .zip(ranking.top)
                            .is_some_and(|(own, top)| own < top);
                    TransitionStatus {
                        enabled,
                        enabling_degree,
                        waiting_for_free_token: enabled && enabling_degree == 0,
                        held_back: why.0,
                        waiting_for_work_inside: why.1,
                        failure_inside: why.2,
                        no_completion_criteria: why.3,
                        priority,
                        firable: ranking.is_firable(index),
                        outranked_by: outranker.filter(|_| outranked),
                        enabling_failed: stopped == Some(false),
                        binding_failed: stopped == Some(true),
                        priority_failed,
                        enabled_since: wait.map(|wait| wait.start),
                        due: wait.and_then(|wait| wait.due?.ok()),
                        timing_failed,
                    }
                },
            )
            .collect()
    }

    /// The status of one transition now: its entry in
    /// [`transition_statuses`](Net::transition_statuses), worked out in a
    /// piece of work of its own, in which its own designer's functions are
    /// asked once and a panic among them is caught and told as there.
    /// `None` for an unknown id.
    ///
    /// Whether it is firable, and what outranks it, turn on the rest of the
    /// net, so of the other transitions it asks only those whose priority
    /// could be above its own: none where it has no priority, being not
    /// enabled or its guard, filters or priority having failed;
    /// else each whose priority is a function, then of those that declare a
    /// higher number, highest first, each until the highest firable one is
    /// known. Of those it asks for a binding and its priority, never its
    /// enabling degree, which holds nothing back, and of the
    /// [timed](crate::timing) ones that read external state it notes only
    /// those it asks.
    ///
    /// ```
    /// use petritype::{Lent, NetBuilder, TakeArc};
    ///
    /// let mut b = NetBuilder::new();
    /// let jobs = b.place::<u32>("Jobs");
    /// b.seed(jobs, [1]);
    /// let low = b.transition("Low", (TakeArc::new(jobs).named("job"),), (), |_: Lent<u32>| ()).id();
    /// let high = b
    ///     .transition("High", (TakeArc::new(jobs).named("job"),), (), |_: Lent<u32>| ())
    ///     .priority(1.0)
    ///     .id();
    /// let net = b.build()?;
    ///
    /// let status = net.transition_status(low).expect("a transition of the net");
    /// assert!(status.enabled && !status.firable);
    /// assert_eq!(status.outranked_by.map(|by| by.transition), Some(high));
    /// # Ok::<(), petritype::BuildError>(())
    /// ```
    pub fn transition_status(&self, transition: TransitionId) -> Option<TransitionStatus> {
        let index = transition.0 as usize;
        if index >= self.transitions.len() {
            return None;
        }
        let _work = self.begin_need();
        let now = self.timed_now();
        let (ranked, priority, priority_failed, timing_failed) = self.stands(index, now, true);
        let Some((enabled, enabling_degree, why, stopped)) = self.described(index) else {
            // Noted as any reading notes it, though no wait is told.
            self.wait_alone(index);
            return Some(TransitionStatus::failed_enabling(
                self.binding_failed(index),
            ));
        };
        let (firable, outranked_by) = match priority {
            None => (false, None),
            Some(own) => {
                // Each timed one that reads external state is noted alone
                // ([`wait_alone`](Net::wait_alone)).
                let Ok(mut each) = self.ranked_above(index, own, |other| {
                    Ok::<_, std::convert::Infallible>(self.stands(other, now, true).0)
                });
                each[index] = ranked;
                let ranking = self.ranked_all(each);
                // As in the listing, by the priority it is told.
                let outranked =
                    !ranking.is_firable(index) && ranking.top.is_some_and(|top| own < top);
                (
                    ranking.is_firable(index),
                    self.outranker(&ranking).filter(|_| outranked),
                )
            }
        };
        let wait = self.wait_alone(index);
        Some(TransitionStatus {
            enabled,
            enabling_degree,
            waiting_for_free_token: enabled && enabling_degree == 0,
            held_back: why.0,
            waiting_for_work_inside: why.1,
            failure_inside: why.2,
            no_completion_criteria: why.3,
            priority,
            firable,
            outranked_by,
            enabling_failed: stopped == Some(false),
            binding_failed: stopped == Some(true),
            priority_failed,
            enabled_since: wait.map(|wait| wait.start),
            due: wait.and_then(|wait| wait.due?.ok()),
            timing_failed,
        })
    }

    /// Whether the transition at `index` is firable and able to launch as
    /// far as its tokens go: asked first, and of the others only those whose
    /// priority could be above its own ([`ranked_above`](Net::ranked_above)),
    /// none where it could not launch anyway.
    ///
    /// # Errors
    ///
    /// A priority that is not finite or a timing that failed, of a
    /// transition asked.
    pub(super) fn may_launch_now(&self, index: usize) -> Result<bool, SelectionFailed> {
        let now = self.timed_now();
        Ok(self.ranked_gated(index, now, true)?.launch && self.is_firable_at(index, now)?)
    }

    /// Every transition as the choice sees it, each asked by `ask`, but for
    /// the transitions that cannot hold the one at `index`, of priority
    /// `own`, back, nor change what outranks it, which are left unasked with
    /// no binding, that one among them: what the status of one transition,
    /// whether it waits for a thread and a fire by name ask of the others.
    /// Asked: each whose priority is a function; then, of those that declare
    /// a number above `own`, highest first and in declaration order among
    /// equals, each until one at or above it is known, but one with a
    /// transition asked before it in declaration order at that height. None
    /// is asked its enabling degree, which holds nothing back.
    ///
    /// # Errors
    ///
    /// The first that `ask` answers.
    fn ranked_above<E>(
        &self,
        index: usize,
        own: f64,
        mut ask: impl FnMut(usize) -> Result<Ranked, E>,
    ) -> Result<Vec<Ranked>, E> {
        let mut each = vec![Ranked::NONE; self.transitions.len()];
        let mut declared: Vec<(f64, usize)> = Vec::new();
        for (other, slot) in self.transitions.iter().enumerate() {
            if other == index {
                continue;
            }
            match slot.priority.number() {
                None => each[other] = ask(other)?,
                Some(number) if number > own => declared.push((number, other)),
                Some(_) => {}
            }
        }
        // Highest first: the sort is stable, so equals keep declaration order.
        declared.sort_by(|one, other| other.0.total_cmp(&one.0));
        let flights = self.flights_top();
        for (number, other) in declared {
            let level = each
                .iter()
                .filter_map(|ranked| ranked.priority)
                .chain(flights)
                .reduce(f64::max);
            if let Some(level) = level {
                if number < level {
                    break;
                }
                if number == level
                    && each[..other]
                        .iter()
                        .any(|ranked| ranked.priority == Some(level))
                {
                    continue;
                }
            }
            each[other] = ask(other)?;
        }
        Ok(each)
    }

    /// Whether the transition at `index` is enabled, its enabling degree,
    /// what a place's limit holds it back by, the work inside a token it waits
    /// for, and whether a designer's function stopped the count of its degree, from what the net keeps,
    /// each worked out here if not yet; `None` where a guard, filter, key or
    /// binding function panicked as its bindings or what a place's limit
    /// holds it back by were worked out, now or earlier in the piece of
    /// work, the panic caught here.
    fn described(&self, index: usize) -> Option<Described> {
        catch_unwind(AssertUnwindSafe(|| {
            let enabled = self.kept_enabled(index);
            let (degree, stopped) = self.kept_degree(index);
            let why = if enabled {
                (None, None, None, None)
            } else {
                let held_back = self
                    .answer(index, Part::HeldBack, |answer| {
                        answer.held_back.clone().flatten().map(|reason| *reason)
                    })
                    .expect("what holds it back asks no priority");
                let (failure, absent) = match held_back {
                    None => (
                        self.failure_inside(index),
                        self.no_completion_criteria(index),
                    ),
                    Some(_) => (None, None),
                };
                let work = self.work_inside(index).map(|(work, _)| work);
                (held_back, work, failure, absent)
            };
            (enabled, degree, why, stopped)
        }))
        .ok()
    }

    /// The transition at `index` as the choice sees it, from what the net
    /// keeps, and whether its priority function failed: a guard, filter or
    /// key function that panics leaves it with no binding, and a priority
    /// function that answers what is not a finite number, or panics, with
    /// no priority, the panic caught here.
    ///
    /// With it, the priority a reader is told, which a timed transition not
    /// yet due has, and one whose timing failed, though each holds nothing
    /// back; and whether its timing failed. Where `alone`, its wait is read
    /// as [`wait_alone`](Net::wait_alone) reads it.
    fn stands(
        &self,
        index: usize,
        now: Option<crate::SystemTime>,
        alone: bool,
    ) -> (Ranked, Option<f64>, bool, bool) {
        let enabled = catch_unwind(AssertUnwindSafe(|| {
            self.answer(index, Part::Bindings, crate::kept::Answer::enabled)
        }));
        if !matches!(enabled, Ok(Ok(true))) {
            return (Ranked::NONE, None, false, false);
        }
        let ranked = match catch_unwind(AssertUnwindSafe(|| self.kept_ranked(index))) {
            Ok(Ok(ranked)) => ranked,
            _ => return (Ranked::NONE, None, true, false),
        };
        let gate = |now| {
            if alone {
                self.gate_alone(index, now)
            } else {
                self.gate(index, now)
            }
        };
        match now.map(gate) {
            None | Some(Gate::Untimed) => (ranked, ranked.priority, false, false),
            Some(Gate::Due(due)) => (
                Ranked {
                    due: Some(due),
                    ..ranked
                },
                ranked.priority,
                false,
                false,
            ),
            Some(Gate::Later(_) | Gate::NotEnabled) => {
                (Ranked::NONE, ranked.priority, false, false)
            }
            Some(Gate::Failed) => (Ranked::NONE, ranked.priority, false, true),
        }
    }

    /// The one priority every transition of this net has, a number, when
    /// they all have the same: then every enabled transition is firable,
    /// and none outranks another, so the choice needs no priority asked.
    pub(crate) fn uniform_priority(&self) -> Option<f64> {
        // A timed transition is firable only once due, so a net with one
        // asks the choice in full.
        if self.kept.any_timed() {
            return None;
        }
        let mut numbers = self.transitions.iter().map(|slot| slot.priority.number());
        let first = numbers.next().unwrap_or(Some(0.0))?;
        numbers.all(|number| number == Some(first)).then_some(first)
    }

    /// Every transition as the choice sees it, each priority asked of its
    /// binding, and the top among them and the firings in flight.
    ///
    /// # Errors
    ///
    /// The first priority, in declaration order, that is not finite.
    pub(crate) fn ranking(&self) -> Result<Ranking, SelectionFailed> {
        self.ranking_at(self.timed_now())
    }

    /// [`ranking`](Net::ranking), what is due judged by `now`, the
    /// [`timed_now`](Net::timed_now) its caller read and judges by as well.
    ///
    /// # Errors
    ///
    /// As `ranking`'s.
    pub(crate) fn ranking_at(
        &self,
        now: Option<crate::SystemTime>,
    ) -> Result<Ranking, SelectionFailed> {
        let each = (0..self.transitions.len())
            .map(|index| self.ranked_in_time(index, now))
            .collect::<Result<Vec<Ranked>, SelectionFailed>>()?;
        Ok(self.ranked_all(each))
    }

    /// The transition at `index` as the choice sees it
    /// ([`kept_ranked`](Net::kept_ranked)), on a clock reading `now` for a
    /// net with a timed transition: one enabled and not yet due has no
    /// priority, and holds nothing back, and one due carries its due
    /// instant.
    ///
    /// # Errors
    ///
    /// Its priority that is not finite, and then its timing that failed.
    pub(crate) fn ranked_in_time(
        &self,
        index: usize,
        now: Option<crate::SystemTime>,
    ) -> Result<Ranked, SelectionFailed> {
        self.ranked_gated(index, now, false)
    }

    /// [`ranked_in_time`](Net::ranked_in_time), where `alone` its wait read
    /// as [`wait_alone`](Net::wait_alone) reads it, each other timed
    /// transition that reads external state left to be noted when next
    /// read.
    ///
    /// # Errors
    ///
    /// As `ranked_in_time`'s.
    fn ranked_gated(
        &self,
        index: usize,
        now: Option<crate::SystemTime>,
        alone: bool,
    ) -> Result<Ranked, SelectionFailed> {
        let ranked = self.kept_ranked(index)?;
        let Some(now) = now.filter(|_| ranked.priority.is_some()) else {
            return Ok(ranked);
        };
        let gate = if alone {
            self.gate_alone(index, now)
        } else {
            self.gate(index, now)
        };
        match gate {
            Gate::Untimed => Ok(ranked),
            Gate::Due(due) => Ok(Ranked {
                due: Some(due),
                ..ranked
            }),
            Gate::Later(_) | Gate::NotEnabled => Ok(Ranked::NONE),
            Gate::Failed => Err(self.timing_failed(index)),
        }
    }

    /// `each` with the top priority found among them and the firings in
    /// flight. A reserved firing holds nothing back until its launch, nor
    /// one between tries until its next.
    fn ranked_all(&self, each: Vec<Ranked>) -> Ranking {
        let top = each
            .iter()
            .filter_map(|ranked| ranked.priority)
            .chain(self.flights_top())
            .reduce(f64::max);
        Ranking { each, top }
    }

    /// The highest priority of a firing in flight, `None` with none. A
    /// reserved firing holds nothing back until its launch, nor one between
    /// tries until its next.
    fn flights_top(&self) -> Option<f64> {
        self.transitions
            .iter()
            .flat_map(|slot| {
                slot.flights
                    .iter()
                    .filter(|flight| !flight.is_waiting())
                    .map(|flight| flight.priority)
            })
            .reduce(f64::max)
    }

    /// The transition at `index` as the choice sees it, from what the net
    /// keeps: the priority of the binding a launch would take, else of the
    /// one that makes it enabled, and whether it can launch.
    pub(crate) fn kept_ranked(&self, index: usize) -> Result<Ranked, SelectionFailed> {
        self.answer(index, Part::Priority, |answer| Ranked {
            priority: answer.priority.expect("the priority was worked out"),
            launch: answer.launch.is_some(),
            due: None,
        })
    }

    /// Whether `transition` may launch now when it is named, in
    /// [`fire`](Net::fire) and a press: the
    /// priority its firing keeps, or the refusal. Not enabled, then not
    /// due ([`NotDue`](crate::NotDue)), then [outranked](Outranked), then
    /// unable to launch for tokens in use.
    ///
    /// It asks the transition named, and of the others only those whose
    /// priority could be above its own ([`ranked_above`](Net::ranked_above)),
    /// as the status of one transition does, so that a designer's function
    /// that fails elsewhere ends it only where it could outrank the one
    /// named; of the [timed](crate::timing) ones that read external state
    /// it notes only those it asks.
    pub(crate) fn may_launch(&self, transition: TransitionId) -> Result<f64, NetError> {
        let index = transition.0 as usize;
        if !self.knows(transition) {
            return Err(NetError::UnknownTransition { transition });
        }
        let _work = self.begin_need();
        let not_enabled = || self.not_enabled(transition);
        if let Some(priority) = self.uniform_priority() {
            if !self.kept_enabled(index) {
                return Err(not_enabled());
            }
            if !self.kept_can_launch(index) {
                return Err(self.cannot_launch(transition));
            }
            return Ok(priority);
        }
        let now = self.timed_now();
        let ranked = self.ranked_gated(index, now, true)?;
        let Some(priority) = ranked.priority else {
            if let Some(now) = now
                && let Gate::Later(due) = self.gate_alone(index, now)
            {
                return Err(NetError::NotDue(crate::error::NotDue {
                    net: self.id,
                    transition,
                    name: self.transitions[index].name.clone(),
                    due,
                    now,
                }));
            }
            return Err(not_enabled());
        };
        let mut each =
            self.ranked_above(index, priority, |other| self.ranked_gated(other, now, true))?;
        each[index] = ranked;
        let ranking = self.ranked_all(each);
        if !ranking.is_firable(index) {
            return Err(NetError::Outranked(self.outranked(transition, &ranking)));
        }
        if !ranked.launch {
            return Err(self.cannot_launch(transition));
        }
        Ok(priority)
    }

    /// Why an enabled `transition` is not firable, as the Python library
    /// names it: the first firable transition in declaration order, at
    /// the top of `ranking`; where none is firable, the transition of the
    /// earliest launched firing in flight there.
    fn outranked(&self, transition: TransitionId, ranking: &Ranking) -> Outranked {
        let by = self
            .outranker(ranking)
            .expect("an enabled transition that is not firable is below the top");
        Outranked {
            transition,
            name: self.transitions[transition.0 as usize].name.clone(),
            by_name: self.transitions[by.transition.0 as usize].name.clone(),
            outranked_by: by,
        }
    }

    /// What outranks the transition at `index`, enabled and due by `now`: `None`
    /// where nothing does, and where the net cannot rank its transitions.
    pub(crate) fn outranker_at(&self, index: usize, now: crate::SystemTime) -> Option<Outranker> {
        let ranking = self.ranking_at(Some(now)).ok()?;
        let priority = ranking.each[index].priority?;
        ranking.top.filter(|&top| priority < top)?;
        self.outranker(&ranking)
    }

    /// What holds back every enabled transition of `ranking` below its top,
    /// the same for each: the first firable transition in declaration
    /// order; where none is firable, the earliest launched firing in flight
    /// at the top. `None` with nothing enabled and nothing in flight.
    fn outranker(&self, ranking: &Ranking) -> Option<Outranker> {
        let top = ranking.top?;
        let firable = (0..self.transitions.len()).find(|&index| ranking.is_firable(index));
        if let Some(index) = firable {
            return Some(Outranker {
                transition: TransitionId::of(self.family(), index),
                priority: top,
                firing: None,
            });
        }
        self.transitions
            .iter()
            .enumerate()
            .flat_map(|(index, slot)| {
                slot.flights
                    .iter()
                    .filter(|flight| !flight.is_waiting() && flight.priority == top)
                    .map(move |flight| (flight.id, index))
            })
            .min_by_key(|&(id, _)| id.0)
            .map(|(firing, index)| Outranker {
                transition: TransitionId::of(self.family(), index),
                priority: top,
                firing: Some(firing),
            })
    }

    /// The nets of tokens this net holds still now: while a firable
    /// transition waits for a token an input arc of it needs free, a take,
    /// a reset, a read or a survey alike, whose nets have a firing in
    /// flight, at any depth, but for an arc that moves such a token
    /// ([`TransitionSlot::moves`]), the nets of every token its oldest binding
    /// counting tokens in use would take or read (for a survey, every token
    /// it would read), and of every token a reset arc's filter over all
    /// would be handed, busy or free ([`looked_at`]). The concurrent driver
    /// launches nothing new in them, at any depth; an outranked transition
    /// holds nothing. A transition for which `held` is true, one that held
    /// before and has not been offered to the selector since, holds on while
    /// it is firable: its tokens free, where it waits for a thread or for a
    /// timed transition due earlier; or while it waits, on an arc that takes,
    /// for one of those tokens that a launched firing reads, one between tries
    /// among them, or an abandoned function keeps
    /// ([`kept_past_reservations`](Net::kept_past_reservations)), or for an
    /// amount that a launched firing reads. So a hold ends once the
    /// transition has been offered, is no longer firable, or waits only for
    /// firings that are reserved, or that are between tries in a net it holds,
    /// which launches no try while it is held still. Each net comes with the
    /// transition that holds it.
    ///
    /// It asks only the transitions with an arc at a place of nets
    /// ([`waits_for_nets`](Net::waits_for_nets)), in declaration order, and
    /// stops at the first failure. Of each it asks its bindings; then, only
    /// where it waits so, its priority and its timing; and then, of the
    /// others, those that could outrank it
    /// ([`ranked_above`](Net::ranked_above)), as a fire by name asks them.
    /// Where the net checks what it keeps, what this gives is compared with
    /// what every transition asked in turn gives.
    ///
    /// # Errors
    ///
    /// A priority or a timing that fails, of a transition asked. A panic of
    /// a function goes on.
    pub(crate) fn holding_nets(
        &self,
        held: impl Fn(TransitionId) -> bool,
    ) -> Result<Vec<(TransitionId, NetId)>, SelectionFailed> {
        let mut holding = Vec::new();
        let uniform = self.uniform_priority().is_some();
        let now = self.timed_now();
        for &index in &*self.waits_for_nets {
            if !self.kept_enabled(index) {
                continue;
            }
            let Some(nets) = self.held_for(index, &held) else {
                continue;
            };
            if uniform || self.is_firable_at(index, now)? {
                let transition = TransitionId::of(self.family(), index);
                holding.extend(nets.into_iter().map(|net| (transition, net)));
            }
        }
        if self.kept.check {
            self.check_holding(&holding, &held);
        }
        Ok(holding)
    }

    /// Whether the transition at `index` is firable, what is due judged by
    /// `now`: its own priority and timing asked first, and then, where it has
    /// a priority, those that could outrank it
    /// ([`ranked_above`](Net::ranked_above)).
    ///
    /// # Errors
    ///
    /// The first priority that is not finite or timing that failed.
    fn is_firable_at(
        &self,
        index: usize,
        now: Option<crate::SystemTime>,
    ) -> Result<bool, SelectionFailed> {
        let ranked = self.ranked_gated(index, now, true)?;
        let Some(own) = ranked.priority else {
            return Ok(false);
        };
        let mut each =
            self.ranked_above(index, own, |other| self.ranked_gated(other, now, true))?;
        each[index] = ranked;
        Ok(self.ranked_all(each).is_firable(index))
    }

    /// Compares `holding`, what [`holding_nets`](Net::holding_nets) found, with
    /// what every firable transition asked in turn holds, and panics where they
    /// differ. A function that fails for a transition `holding` did not ask
    /// leaves nothing to compare.
    pub(crate) fn check_holding(
        &self,
        holding: &[(TransitionId, NetId)],
        held: &dyn Fn(TransitionId) -> bool,
    ) {
        let all = catch_unwind(AssertUnwindSafe(|| {
            let ranking = self.ranking().ok()?;
            let firable = (0..self.transitions.len()).filter(|&index| ranking.is_firable(index));
            let found = firable.flat_map(|index| {
                let transition = TransitionId::of(self.family(), index);
                let nets = self.held_for(index, held).unwrap_or_default();
                nets.into_iter().map(move |net| (transition, net))
            });
            Some(found.collect::<Vec<_>>())
        }));
        if let Ok(Some(all)) = all {
            assert_eq!(holding, all, "what the net {:?} holds still", self.id);
        }
    }

    /// The nets the transition at `index`, enabled, would hold still were it
    /// firable ([`holding_nets`](Net::holding_nets)); `None` where it waits for
    /// nothing that has it hold any.
    fn held_for(&self, index: usize, held: &dyn Fn(TransitionId) -> bool) -> Option<Vec<NetId>> {
        let slot = &self.transitions[index];
        let before = held(TransitionId::of(self.family(), index));
        // Its tokens free, it waits for none in use, so that it begins no
        // hold, and one it has goes on until it is offered.
        let free = self.kept_can_launch(index);
        if free && !before {
            return None;
        }
        let binding = self.kept_enabling(index)?;
        let looked = || {
            slot.inputs
                .iter()
                .enumerate()
                .filter(|(_, (_, kind))| !kind.inhibits())
                .filter_map(|(arc, &(place, kind))| {
                    let holder = arc_slot(&self.places, place)?;
                    let positions = looked_at(slot, &binding, arc, holder);
                    Some((arc, (place, kind, holder, positions)))
                })
        };
        let waits =
            free || looked().any(|(arc, (_, _, holder, positions))| {
                holder.meta.nested.is_some()
                    && !slot.moves(arc)
                    && positions
                        .into_iter()
                        .any(|at| Busy::nets().holds(holder, at))
            }) || before
                && looked().any(|(_, (place, kind, holder, positions))| {
                    kind.consumes()
                        && positions.into_iter().any(|at| {
                            holder.tokens.get(at).is_some_and(|(token, value)| {
                                is_read(value) && self.kept_past_reservations(place, *token)
                            })
                        })
                })
                || before
                    && (self.waits_for_a_launched_read(slot)
                        || self.is_kept_past_reservations_from_a_subnet(index));
        if !waits {
            return None;
        }
        let mut nets = Vec::new();
        for (_, (_, _, holder, positions)) in looked() {
            let Some(nested) = holder.meta.nested else {
                continue;
            };
            for at in positions {
                let Some((_, value)) = holder.tokens.get(at) else {
                    continue;
                };
                for (_, net) in (nested.nets)(&**value) {
                    if !nets.contains(&net.id) {
                        nets.push(net.id);
                    }
                }
            }
        }
        Some(nets)
    }

    /// Why a transition that is enabled cannot launch now, naming the first
    /// firing that holds a token of its binding, arcs in declaration order,
    /// each arc's tokens oldest first: one that reads a token an arc of it
    /// would take ([`NetError::TokensBeingRead`]), or one in the net a token
    /// it would take or read carries ([`NetError::CarrierBusy`]): in flight,
    /// or else, for an arc that takes and does not pass on every token it
    /// takes, reserved or between tries. A reset arc whose filter is handed the tokens is
    /// judged by every token the arcs of a number on its place leave, those
    /// it would take first. A token is named only where no free token would
    /// do ([`token_in_use`](Net::token_in_use)). Where none of those is in
    /// use, the first amount it would take that fits but for what other
    /// firings read there ([`NetError::AmountBeingRead`]); else, as where a
    /// filter over all answers otherwise once a busy carrier is left out, the
    /// first token at one of its places whose nets have such a firing; where
    /// none is, which no state reaches, it is told as not enabled.
    pub(crate) fn cannot_launch(&self, transition: TransitionId) -> NetError {
        let name = self.transitions[transition.0 as usize].name.clone();
        match self.token_in_use(transition) {
            Some(Held::Read(place, token, takes)) => {
                // A firing that reads it, or whose abandoned function or loan
                // keeps it, here or, at a port, in the subnet.
                let found = self.token_holder(place, token);
                let path = found
                    .as_ref()
                    .and_then(|found| found.holder.path.clone())
                    .unwrap_or_default();
                NetError::TokensBeingRead {
                    transition,
                    name,
                    reader: found
                        .as_ref()
                        .map(|found| (found.holder.transition, found.holder.name.as_str().into())),
                    firing: found.as_ref().map(|found| found.holder.firing),
                    abandoned: found.as_ref().and_then(|found| found.abandoned),
                    loan: found.as_ref().is_some_and(|found| found.loan),
                    between_tries: found.as_ref().is_some_and(|found| found.between_tries),
                    names: self.way_names(&path),
                    path,
                    takes,
                }
            }
            Some(Held::Inside {
                inside,
                place,
                carrier,
                carrier_id,
                token_use,
            }) => NetError::CarrierBusy {
                transition,
                name,
                names: Box::new(crate::error::CarrierNames::new(
                    self.place_name(place),
                    (inside.net, inside.net_name),
                    // Named where the firing is in a net inside it.
                    (inside.path.len() > 1).then_some((carrier_id, carrier)),
                )),
                net: inside.net,
                busy: inside.transition,
                busy_name: inside.name,
                path: inside.path,
                token_use,
                reserved: inside.under_way == UnderWay::Reserved,
                between_tries: inside.under_way == UnderWay::BetweenTries,
            },
            Some(Held::Subnet(waits)) => NetError::SubnetInUse(waits),
            Some(Held::Amount(held)) => {
                let slot = &self.transitions[transition.0 as usize];
                let waits = Some((transition, name.into()));
                let reads = self.reads_most(held.place);
                let between_tries = reads.as_ref().is_some_and(|reads| reads.between_tries);
                let read_by = reads.map(|reads| reads.for_a_refusal(waits));
                NetError::AmountBeingRead {
                    place: held.place,
                    name: self.place_name(held.place),
                    amount: held.asked,
                    present: held.present,
                    reading: held.reading,
                    read_by: Box::new(read_by.unwrap_or_default()),
                    between_tries,
                    why: held.words(slot, between_tries).into(),
                    also: Box::default(),
                }
            }
            // Nothing at its places is in use. No state reaches this: one
            // working-out finds a transition enabled and unable to launch
            // only where a token it could use is in use, or an amount it would
            // take is being read.
            None => self.not_enabled(transition),
        }
    }

    /// The first token of `transition`'s binding a launch passes over for
    /// a firing that holds it, as [`cannot_launch`](Net::cannot_launch)
    /// names it, and why: a token being read, with whether the transition
    /// would take it, or one whose nets have a firing in flight, reserved or
    /// between tries; or, where none of those is in use, the first amount being
    /// read that it would take; or else the first in use among the other
    /// tokens of those arcs' places. `None` where none is.
    ///
    /// The oldest binding counting the tokens in use may have one where a
    /// free token would do as well. Where something else is in the way too,
    /// a token in use along another arc or an amount being read, the binding
    /// told of has none of those ([`with_free_tokens`](Net::with_free_tokens)).
    pub(crate) fn token_in_use(&self, transition: TransitionId) -> Option<Held> {
        let index = transition.0 as usize;
        let slot = &self.transitions[index];
        let oldest = self.kept_enabling(index)?;
        // Of a batch firing, what its least takes.
        let amount = || {
            let amounts = slot.amounts.as_deref()?;
            let least = amounts.of_times(slot.batch.map_or(1, |batch| batch.at_least));
            amounts.of_a_firing(&least).being_read(&self.places)
        };
        let subnet = || {
            let kept = self.subnet_in_use(transition)?;
            Some(Held::Subnet(Box::new(kept)))
        };
        let mut used = self.arcs_in_use(index, &oldest);
        if used.len() > 1 || !used.is_empty() && (amount().is_some() || subnet().is_some()) {
            used = self.with_free_tokens(index, used);
        }
        if let Some((_, held)) = used.into_iter().next() {
            return Some(held);
        }
        amount().map(Held::Amount).or_else(subnet).or_else(|| {
            self.arcs_with_tokens(slot).find_map(|(arc, holder)| {
                let tokens = (0..holder.tokens.len()).map(|at| (at, Role::AtPlace));
                self.first_token_in_use(index, arc, holder, tokens)
            })
        })
    }

    /// Whether `slot` would take an amount of which a launched firing, not one
    /// reserved, reads so much that the take waits for it: of a batch firing, what
    /// its least takes. One between tries is of this net or of a subnet of it,
    /// neither of which its hold keeps from the next try.
    fn waits_for_a_launched_read(&self, slot: &TransitionSlot) -> bool {
        slot.amounts.as_deref().is_some_and(|amounts| {
            let least = amounts.of_times(slot.batch.map_or(1, |batch| batch.at_least));
            let launched = |place, by| {
                let found = self.flight_holding_at(place, by);
                found.is_some_and(|flight| !flight.is_reserved())
            };
            (amounts.of_a_firing(&least)).waits_for_reads_of(&self.places, &launched)
        })
    }

    /// Each arc of `slot` that takes or reads, by index, in declaration
    /// order, with its place.
    fn arcs_with_tokens<'a>(
        &'a self,
        slot: &'a TransitionSlot,
    ) -> impl Iterator<Item = (usize, &'a PlaceSlot)> {
        slot.inputs
            .iter()
            .enumerate()
            .filter(|(_, (_, kind))| !kind.inhibits())
            .filter_map(|(arc, &(place, _))| Some((arc, arc_slot(&self.places, place)?)))
    }

    /// The arcs of `slot` that have a token in use in the binding `found`,
    /// by index, in declaration order, each with the first of its tokens that
    /// is: those it chose, then those its filter over all would be handed.
    fn arcs_in_use(&self, index: usize, found: &Found) -> Vec<(usize, Held)> {
        let slot = &self.transitions[index];
        self.arcs_with_tokens(slot)
            .filter_map(|(arc, holder)| {
                let taken = found[arc].positions();
                // Its filter over all is handed no token in use, so it
                // cannot say it would not take one.
                let handed: Vec<usize> = looked_at(slot, found, arc, holder)
                    .into_iter()
                    .filter(|at| !taken.contains(at))
                    .collect();
                let tokens = taken
                    .iter()
                    .map(|&at| (at, Role::Chosen))
                    .chain(handed.into_iter().map(|at| (at, Role::Handed)));
                Some((arc, self.first_token_in_use(index, arc, holder, tokens)?))
            })
            .collect()
    }

    /// The [`arcs_in_use`](Net::arcs_in_use) of a binding of the transition
    /// at `index` whose first arc with a token in use has none free that
    /// would do, found from `used`, those of its oldest binding counting the
    /// tokens in use: each arc in declaration order that has
    /// one is given free tokens alone, as the arcs before it are, until no
    /// binding is found. At most one search for each such arc, made only as
    /// what holds a launch back is told; what the guards and the filters
    /// answered before stands ([`with_notes`](Net::with_notes)). A search in
    /// which a designer's function panics finds nothing, and the token in use
    /// is named: the function was asked only to say more.
    fn with_free_tokens(&self, index: usize, mut used: Vec<(usize, Held)>) -> Vec<(usize, Held)> {
        let slot = &self.transitions[index];
        let mut next = 0;
        while let Some(at) = used.iter().position(|&(arc, _)| arc >= next) {
            let arc = used[at].0;
            let search = AssertUnwindSafe(|| {
                self.with_notes(index, |notes| {
                    let mut aside = Aside::reserving(&self.held_room());
                    search_setting_aside(self, slot, Busy::free_up_to(arc), &mut aside, notes)
                })
            });
            let Ok(Some(found)) = catch_unwind(search) else {
                // This arc needs a token in use, and those before it none.
                break;
            };
            used = self.arcs_in_use(index, &found);
            next = arc + 1;
        }
        used
    }

    /// The first of `tokens`, positions in `holder`, the place of the input
    /// arc at `arc` of `slot`, each with what it is to the transition, that
    /// is in use to that arc ([`cannot_launch`](Net::cannot_launch)): being read,
    /// to an arc that takes a token of its binding or one its filter would
    /// be handed; carrying a net with a firing in flight, at any depth, to an
    /// arc that does not move such a token ([`TransitionSlot::moves`]); or,
    /// to an arc that takes and neither passes on every token it takes nor
    /// cancels what is reserved, one with a firing reserved or between tries.
    fn first_token_in_use(
        &self,
        index: usize,
        arc: usize,
        holder: &PlaceSlot,
        tokens: impl IntoIterator<Item = (usize, Role)>,
    ) -> Option<Held> {
        let slot = &self.transitions[index];
        let (place, kind) = slot.inputs[arc];
        // An arc that takes waits for a reservation too, unless it is whole
        // or cancels what is reserved.
        let through = slot.whole.get(arc).copied().unwrap_or(false)
            || slot.cancels_reserved.get(arc).copied().unwrap_or(false);
        let over_reserved = kind.consumes() && !through;
        tokens
            .into_iter()
            .filter_map(|(at, role)| Some((holder.tokens.get(at)?, role)))
            .find_map(|((token, value), role)| {
                if kind.consumes() && role != Role::AtPlace && is_read(value) {
                    return Some(Held::Read(place, *token, role == Role::Chosen));
                }
                let nested = holder.meta.nested.filter(|_| !slot.moves(arc))?;
                let nets = (nested.nets)(&**value);
                let in_flight = nets
                    .iter()
                    .find_map(|(net, inner)| Some((*net, *inner, inner.first_in_flight_deep()?)));
                let waiting_inside = || {
                    nets.iter()
                        .find_map(|(net, inner)| Some((*net, *inner, inner.first_waiting_deep()?)))
                };
                let busy = in_flight.or_else(|| over_reserved.then(waiting_inside).flatten());
                let (net, carrier, mut inside) = busy?;
                if self.places[place.0 as usize].meta.subnet {
                    inside.path.insert(0, PathStep::Subnet { place });
                    let subnet = (carrier.id(), carrier.display_name());
                    let transition = TransitionId::of(self.family(), index);
                    let waits = self.waits_for_work_in_a_subnet(transition, place, inside, subnet);
                    return Some(Held::Subnet(Box::new(waits)));
                }
                let step = PathStep::Token {
                    place,
                    token: *token,
                    net: net.to_owned(),
                };
                inside.path.insert(0, step);
                Some(Held::Inside {
                    inside,
                    place,
                    carrier: carrier.display_name(),
                    carrier_id: carrier.id(),
                    token_use: match role {
                        Role::Chosen if kind.consumes() => TokenUse::Take,
                        Role::Chosen => TokenUse::Read,
                        Role::Handed => TokenUse::Handed,
                        Role::AtPlace => TokenUse::AtPlace,
                    },
                })
            })
    }

    /// The refusal of `transition`, which is not enabled, with why: the
    /// first of switched off, its auto-concurrency reached, a place's limit,
    /// the work inside a token it waits for, and no binding.
    pub(crate) fn not_enabled(&self, transition: TransitionId) -> NetError {
        let slot = &self.transitions[transition.0 as usize];
        let reason = if !slot.switched_on {
            NotEnabledReason::SwitchedOff { firing: None }
        } else if slot.room() == 0 {
            NotEnabledReason::AutoConcurrencyReached {
                auto_concurrency: slot.auto_concurrency,
            }
        } else {
            self.answer(transition.0 as usize, Part::HeldBack, |answer| {
                answer.held_back.clone().flatten().map(|reason| *reason)
            })
            .expect("what holds it back asks no priority")
            .unwrap_or_else(|| {
                let work = self.work_inside(transition.0 as usize);
                let reason = work.map_or(NotEnabledReason::NoBinding, |(work, why)| {
                    NotEnabledReason::WorkInside {
                        work: Box::new(work),
                        why: why.into(),
                    }
                });
                let reason = match self.failure_inside(transition.0 as usize) {
                    None => reason,
                    Some(failure) => NotEnabledReason::FailureInside {
                        reason: Box::new(reason),
                        failure: Box::new(failure),
                    },
                };
                match self.no_completion_criteria(transition.0 as usize) {
                    None => reason,
                    Some(token) => NotEnabledReason::NoCompletionCriteria {
                        reason: Box::new(reason),
                        token: Box::new(token),
                    },
                }
            })
        };
        NetError::NotEnabled {
            transition,
            name: slot.name.clone(),
            reason: Box::new(reason),
        }
    }

    /// The limit that holds `slot` back, where a binding would fire were none
    /// looked at; `None` where a shortage of tokens holds it back, or nothing
    /// does. An arc's own most, which its binding function's answer is above,
    /// is told before a place's. Of a place of tokens and an amount that both hold
    /// it back one is told: a minimum before room, the arcs of tokens first,
    /// and the room in a net a token carries last. A stage of its working-out,
    /// which asks nothing `notes` hold.
    pub(crate) fn held_back_by_limits(
        &self,
        slot: &TransitionSlot,
        notes: &std::cell::RefCell<crate::search::Notes>,
    ) -> Option<NotEnabledReason> {
        let Some(amounts) = slot.amounts.as_deref() else {
            return self.held_back_by_tokens(slot, notes);
        };
        // What its binding function gives is known once a binding is found, and
        // its notes hold the answer.
        let found = if amounts.named.is_empty() {
            None
        } else {
            Some(search_without_limits(self, slot, Busy::enabling(), notes)?)
        };
        let moves = found.as_ref().and_then(|found| found.moves.as_ref());
        let short = match slot.batch {
            Some(batch) => amounts.batch_held_back(&self.places, batch),
            None => amounts
                .of_a_firing(moves.unwrap_or(amounts.moves()))
                .held_back(&self.places),
        };
        let Some(short) = short else {
            return self.held_back_by_tokens(slot, notes);
        };
        if found.is_none() {
            let found = search_without_limits(self, slot, Busy::enabling(), notes)?;
            if moves_nothing(
                &self.places,
                slot,
                found.iter().map(Some),
                amounts.as_declared(),
            ) {
                return None;
            }
        }
        let order = |reason: &NotEnabledReason| match reason {
            NotEnabledReason::AtMost { .. } | NotEnabledReason::AmountAtMost { .. } => 0,
            NotEnabledReason::KeepsMinimum { .. } => 1,
            NotEnabledReason::AmountKeepsMinimum { .. } | NotEnabledReason::AmountRead { .. } => 2,
            NotEnabledReason::NoRoom { .. } => 3,
            NotEnabledReason::NoRoomForAmount { .. } => 4,
            _ => 5,
        };
        let of_tokens = self.held_back_by_tokens(slot, notes);
        of_tokens.into_iter().chain([short]).min_by_key(order)
    }

    /// [`held_back_by_limits`](Net::held_back_by_limits), by the arcs' own
    /// limits and those of places of tokens.
    fn held_back_by_tokens(
        &self,
        slot: &TransitionSlot,
        notes: &std::cell::RefCell<crate::search::Notes>,
    ) -> Option<NotEnabledReason> {
        // A designer's answer may be above an arc's own most where no place has
        // a limit.
        let judged = slot.capped && slot.binding.is_some();
        if !slot.limited && !judged {
            return None;
        }
        let found = search_without_limits(self, slot, Busy::enabling(), notes)?;
        let input = |arc: usize| slot.input_names[arc].clone();
        Some(
            match held_back(&self.places, slot, &found, &self.held_room(), found.times)? {
                Unfit::AtMost {
                    arc,
                    place,
                    at_most,
                    taking,
                } => NotEnabledReason::AtMost {
                    arc: input(arc),
                    place,
                    name: self.place_name(place),
                    at_most,
                    taking,
                },
                Unfit::Keeps {
                    arc,
                    place,
                    minimum,
                    present,
                    taking,
                } => NotEnabledReason::KeepsMinimum {
                    arc: input(arc),
                    place,
                    name: self.place_name(place),
                    minimum,
                    present,
                    taking,
                },
                Unfit::NoRoom {
                    arc,
                    place,
                    room,
                    needs,
                } => NotEnabledReason::NoRoom {
                    arc: slot.output_names[arc].clone(),
                    place,
                    name: self.place_name(place),
                    room,
                    needs,
                },
                Unfit::NoRoomCarried {
                    arc,
                    from,
                    token,
                    net,
                    place,
                    name,
                    room,
                    needs,
                } => NotEnabledReason::NoRoomInCarriedNet {
                    arc: input(arc),
                    from,
                    from_name: self.place_name(from),
                    token,
                    net,
                    net_name: self
                        .nested(from, token)
                        .and_then(|nets| {
                            nets.into_iter()
                                .find(|(_, inner)| inner.id() == net)
                                .map(|(_, inner)| inner.display_name())
                        })
                        .unwrap_or_else(|| format!("{net:?}")),
                    place,
                    name,
                    room,
                    needs,
                },
            },
        )
    }

    /// Of this net's own [timed](crate::timing) transitions enabled and due
    /// at `at`, the index of the one its choice comes to first once the
    /// clock reads `at`: of those of the highest priority, in declaration
    /// order, the tie-break's ([`TieBreak`]). A selector is not asked.
    /// `None` where none is due then.
    pub(crate) fn timed_first_at(&self, at: crate::SystemTime) -> Option<usize> {
        let now = self.timed_now()?;
        let due: Vec<(usize, Option<f64>)> = (0..self.transitions.len())
            .filter(|&index| {
                // Due already where the clock has moved on since `at` was read.
                matches!(self.gate(index, now), Gate::Later(due) | Gate::Due(due) if due == at)
            })
            .map(|index| {
                let priority = self
                    .kept_ranked(index)
                    .ok()
                    .and_then(|ranked| ranked.priority);
                (index, priority)
            })
            .collect();
        let top = due
            .iter()
            .filter_map(|&(_, priority)| priority)
            .reduce(f64::max);
        let offered: Vec<TransitionId> = due
            .iter()
            .filter(|&&(_, priority)| priority == top)
            .map(|&(index, _)| TransitionId::new(index as u32))
            .collect();
        let first = *offered.first()?;
        Some(tie_broken(self, first, &offered).0 as usize)
    }

    // ----- selection ------------------------------------------------------

    /// The net's own choice of one firing, taken to be fired, among
    /// `offered`, what it is [`offered`](Net::offered) at `priority`: the
    /// selector's answer, or the tie-break's, which moves the [round
    /// robin](TieBreak::RoundRobin)'s cursor. `Ok(None)` when nothing is
    /// offered.
    ///
    /// # Errors
    ///
    /// A choice that cannot be made: a selector that declined or answered
    /// with a transition it was not offered. Nothing moves, the cursor
    /// included.
    pub(crate) fn choose_among(
        &mut self,
        offered: &[TransitionId],
        priority: f64,
    ) -> Result<Option<Choice>, SelectionFailed> {
        // Selection reads the net and nothing more, so it ends before the
        // cursor is written, and a failed one writes nothing.
        let Some(transition) = self.select_from(offered)? else {
            return Ok(None);
        };
        self.count_choice(transition);
        Ok(Some(Choice {
            transition,
            priority,
        }))
    }

    /// What a step launching several firings together may launch, fixed as
    /// it starts ([`StepMembers`]). `None` when nothing is firable, or, in a
    /// net of one priority, when nothing can launch.
    pub(crate) fn step_members(&self) -> Result<Option<StepMembers>, SelectionFailed> {
        let _work = self.begin_need();
        if let Some(level) = self.uniform_priority() {
            let members = self.launchable();
            return Ok((!members.is_empty()).then(|| StepMembers {
                firable: members.clone(),
                members,
                timed: Vec::new(),
                level,
            }));
        }
        let ranking = self.ranking()?;
        let firable = ranking.firable();
        let (Some(level), false) = (ranking.top, firable.is_empty()) else {
            return Ok(None);
        };
        let (mut members, mut timed) = (Vec::new(), Vec::new());
        for &transition in &firable {
            let ranked = ranking.each[transition.0 as usize];
            if ranked.launch {
                members.push(transition);
            }
            timed.extend(ranked.due.map(|due| (transition, due)));
        }
        Ok(Some(StepMembers {
            firable,
            members,
            timed,
            level,
        }))
    }

    /// Of the members of `step`, those that can launch now at the step's
    /// priority, in declaration order: what the selector is offered after
    /// each launch of the step. A priority is asked of these alone, and of a
    /// timed transition that is due before one of them: it cannot launch, and
    /// keeps that one off the offer while it is firable at the step's priority.
    pub(crate) fn step_offer(
        &self,
        step: &StepMembers,
        can_start: &dyn Fn(TransitionId) -> bool,
    ) -> Result<Vec<TransitionId>, SelectionFailed> {
        let can_launch = |transition: TransitionId| {
            can_start(transition) && self.kept_can_launch(transition.0 as usize)
        };
        let members = step.members.iter().copied();
        if self.uniform_priority().is_some() {
            return Ok(members.filter(|&each| can_launch(each)).collect());
        }
        let now = self.timed_now();
        let at_level = |transition: TransitionId| {
            let ranked = self.ranked_in_time(transition.0 as usize, now)?;
            Ok((ranked.priority == Some(step.level)).then_some(ranked.due))
        };
        let mut able = Vec::new();
        for transition in members.filter(|&each| can_launch(each)) {
            if let Some(due) = at_level(transition)? {
                able.push((transition, due));
            }
        }
        let mut earliest = able.iter().filter_map(|&(_, due)| due).min();
        // One not due before `earliest` as the step started is not due before
        // it now: a start set again since then makes it due later still.
        for &(transition, due) in &step.timed {
            if earliest.is_some_and(|earliest| due < earliest)
                && !able.iter().any(|&(each, _)| each == transition)
                && let Some(due) = at_level(transition)?
            {
                earliest = earliest.min(due);
            }
        }
        able.retain(|&(_, due)| due.is_none() || due == earliest);
        Ok(able.into_iter().map(|(transition, _)| transition).collect())
    }

    /// The choice of one launch of a step that launches several, among
    /// `offered` ([`step_offer`](Net::step_offer)): the selector's, or the
    /// tie-break's. Nothing moves; [`count_choice`](Net::count_choice)
    /// moves the cursor once the choice is launched.
    pub(crate) fn select_among(
        &self,
        offered: &[TransitionId],
    ) -> Result<Option<TransitionId>, SelectionFailed> {
        self.select_from(offered)
    }

    /// A choice taken to be fired: the [round robin](TieBreak::RoundRobin)'s
    /// cursor moves to it when the tie-break made it, under any tie-break. A
    /// selector's choice moves nothing.
    pub(crate) fn count_choice(&mut self, chosen: TransitionId) {
        if self.selector.is_none() {
            self.last_pick = Some(chosen);
        }
    }

    /// How the net breaks ties, as it was built
    /// ([`NetBuilder::tie_break`](crate::NetBuilder::tie_break)). A net with
    /// a [selector](crate::NetBuilder::selector) does not use it.
    pub fn tie_break(&self) -> TieBreak {
        self.tie_break
    }

    /// The name of the net's selector, as it was built
    /// ([`NetBuilder::selector`](crate::NetBuilder::selector)), `None` for a
    /// net without one, which breaks ties by its
    /// [`tie_break`](Net::tie_break).
    pub fn selector_name(&self) -> Option<&str> {
        self.selector.as_ref().map(crate::priority::Selector::name)
    }

    /// The net's own choice now, without taking it: what an unnamed
    /// [`fire`](Net::fire) would launch here, with the thread limit left out.
    /// Nothing moves, not even the round robin's cursor.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "the library's own tests ask it")
    )]
    pub(crate) fn select(&self) -> Result<Option<TransitionId>, SelectionFailed> {
        let (offered, _) = self.offered(&|_, _| true)?;
        self.select_from(&offered)
    }

    /// What the choice is offered now: the firable transitions that can
    /// launch and whose transition function `can_start`, in declaration
    /// order, and the priority they share. An error for a priority that is
    /// not a finite number.
    pub(crate) fn offered(
        &self,
        can_start: &dyn Fn(&Net, TransitionId) -> bool,
    ) -> Result<(Vec<TransitionId>, f64), SelectionFailed> {
        let _work = self.begin_need();
        let (offered, priority) = match self.uniform_priority() {
            Some(priority) => (self.launchable(), priority),
            None => {
                let ranking = self.ranking()?;
                let Some(top) = ranking.top else {
                    return Ok((Vec::new(), 0.0));
                };
                (ranking.offer(), top)
            }
        };
        let offered = offered
            .into_iter()
            .filter(|&transition| can_start(self, transition))
            .collect();
        Ok((offered, priority))
    }

    /// The choice itself, written once: the selector, asked once of the same
    /// transitions and parameters within a piece of work, or the tie-break,
    /// over the transitions offered, and the check that the answer is one
    /// of them.
    fn select_from(
        &self,
        offered: &[TransitionId],
    ) -> Result<Option<TransitionId>, SelectionFailed> {
        let Some(&first) = offered.first() else {
            return Ok(None);
        };
        let Some(selector) = &self.selector else {
            return Ok(Some(tie_broken(self, first, offered)));
        };
        let answer = self.kept.shared_answers.once(
            selector.id(),
            self.clock.works_under_way().as_ref(),
            || {
                let params = selector
                    .asks()
                    .iter()
                    .cloned()
                    .map(crate::shared_answers::Part::Param);
                let offered = crate::shared_answers::Part::Offered(offered.to_vec());
                (std::iter::once(offered).chain(params).collect(), Vec::new())
            },
            || self.ask_selector(selector, offered),
        );
        let named = || {
            offered
                .iter()
                .map(|&transition| (transition, self.transition_name(transition)))
                .collect()
        };
        match answer {
            Some(chosen) if offered.contains(&chosen) => Ok(Some(chosen)),
            Some(chosen) => Err(SelectionFailed::new(SelectionFault::NotOffered {
                chosen,
                name: self
                    .transitions
                    .get(chosen.0 as usize)
                    .map(|slot| slot.name.clone()),
                offered: named(),
            })),
            None => Err(SelectionFailed::new(SelectionFault::Declined {
                offered: named(),
            })),
        }
    }

    /// What `selector` answers, handed the transitions offered and the
    /// parameters it asks for.
    fn ask_selector(
        &self,
        selector: &crate::priority::Selector,
        offered: &[TransitionId],
    ) -> Option<TransitionId> {
        let listed: Vec<Offered<'_>> = offered
            .iter()
            .map(|&transition| Offered {
                transition,
                name: &self.transitions[transition.0 as usize].name,
            })
            .collect();
        let inputs: Vec<GuardInput<'_>> = selector
            .asks()
            .iter()
            .map(|name| {
                GuardInput::One(
                    &*param_slot(&self.params, name)
                        .expect("the build checked the net has the parameter")
                        .value,
                )
            })
            .collect();
        selector.choose(&listed, &inputs)
    }
}

/// The tokens of `holder`, the place of the input arc at `arc` of `slot`,
/// by position, oldest first, whose use bears on that arc in the binding
/// `found`: those it chose; or, for a reset arc whose filter is handed the
/// tokens ([`FilterOverAll`](crate::filter::FilterOverAll)), which cannot be
/// asked of a token it is not handed, every token the arcs of a number on
/// its place leave, a survey arc there reading only what it leaves.
fn looked_at(slot: &TransitionSlot, found: &Found, arc: usize, holder: &PlaceSlot) -> Vec<usize> {
    let (place, kind) = slot.inputs[arc];
    let over_all = kind.takes_every()
        && slot.filters[arc]
            .as_ref()
            .is_some_and(|filter| filter.over_all().is_some());
    if !over_all {
        return found[arc].positions();
    }
    let others: Vec<usize> = slot
        .inputs
        .iter()
        .zip(found)
        .enumerate()
        .filter(|&(other, ((at, kind), _))| {
            other != arc && *at == place && !matches!(kind.count, crate::arc::Count::All { .. })
        })
        .flat_map(|(_, (_, chosen))| chosen.positions())
        .collect();
    (0..holder.tokens.len())
        .filter(|at| !others.contains(at))
        .collect()
}

/// What a token a transition cannot launch for is to it: one its binding
/// chose, one its reset arc's filter over all would be handed, or another
/// at one of its places.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Chosen,
    Handed,
    AtPlace,
}

/// What holds a token a transition cannot launch for: a firing that reads
/// it, with whether the arc would take it rather than hand it its filter,
/// or a firing in flight, reserved or between tries in a net it carries, with the place,
/// the name of the net the token carries and what the transition would do
/// with it.
/// A token a launch passes over for a firing that holds it
/// ([`Net::token_in_use`]).
pub(crate) enum Held {
    /// The token of this place, read by a firing, which the transition
    /// would take (`true`) or its filter over all be handed (`false`).
    Read(PlaceId, TokenId, bool),
    /// A token whose nets have a firing in flight, reserved or between tries.
    Inside {
        /// That firing, and the way down to its net from the transition's,
        /// the token's step first.
        inside: FiringInside,
        /// The token's place, as the transition names it.
        place: PlaceId,
        /// The name of the net the token carries.
        carrier: String,
        /// Its id.
        carrier_id: NetId,
        /// What the transition would do with the token.
        token_use: TokenUse,
    },
    /// An amount the transition would take, which fits but for what other
    /// firings read at its place.
    Amount(AmountHeld),
    /// A subnet that it or another firing reads whole.
    Subnet(Box<crate::SubnetInUse>),
}

/// The tie-break's choice among `offered`, in declaration order, `first`
/// its first: the first declared, the last declared, or the first declared
/// after the [round robin](TieBreak::RoundRobin)'s cursor, else the first.
///
/// A [`TransitionId`] is a declaration index, so "declared after" is a
/// comparison of ids.
fn tie_broken(net: &Net, first: TransitionId, offered: &[TransitionId]) -> TransitionId {
    match net.tie_break {
        TieBreak::FirstDeclared => first,
        TieBreak::LastDeclared => offered.last().copied().unwrap_or(first),
        TieBreak::RoundRobin => net
            .last_pick
            .and_then(|cursor| {
                offered
                    .iter()
                    .copied()
                    .find(|transition| transition.0 > cursor.0)
            })
            .unwrap_or(first),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arc::TakeArc;
    use crate::priority::Selector;
    use crate::test_support::Waiting;
    use crate::{Lent, NetBuilder};

    /// A chain `A -> First -> B -> Second -> C` holding three tokens, with
    /// both transitions at the default priority.
    fn pipeline(tie_break: Option<TieBreak>) -> (Net, TransitionId, TransitionId) {
        let mut b = NetBuilder::new();
        let a = b.place::<u32>("A");
        let mid = b.place::<u32>("B");
        let c = b.place::<u32>("C");
        b.seed(a, [1, 2, 3]);
        let first = b
            .transition(
                "First",
                (TakeArc::new(a).named("a"),),
                (mid.named("mid").passing_on("a"),),
                |n: Lent<u32>| (n.pass_on(),),
            )
            .id();
        let second = b
            .transition(
                "Second",
                (TakeArc::new(mid).named("mid"),),
                (c.named("c").passing_on("mid"),),
                |n: Lent<u32>| (n.pass_on(),),
            )
            .id();
        if let Some(tie_break) = tie_break {
            b.tie_break(tie_break);
        }
        (b.build().expect("a two-stage pipeline"), first, second)
    }

    /// Every firing `step` makes until the net is quiescent, in order.
    fn run_order(net: &mut Net) -> Vec<TransitionId> {
        std::iter::from_fn(|| net.step_one().expect("nothing fails")).collect()
    }

    #[test]
    fn the_default_tie_break_drains_a_pipeline_in_batches() {
        let (mut net, first, second) = pipeline(None);
        assert_eq!(net.tie_break(), TieBreak::FirstDeclared);
        assert_eq!(
            run_order(&mut net),
            [first, first, first, second, second, second],
            "every token through stage one before any reaches stage two"
        );
    }

    #[test]
    fn last_declared_lets_each_token_flow_through() {
        let (mut net, first, second) = pipeline(Some(TieBreak::LastDeclared));
        assert_eq!(net.tie_break(), TieBreak::LastDeclared);
        assert_eq!(
            run_order(&mut net),
            [first, second, first, second, first, second],
            "one token all the way through before the next enters"
        );

        // Fixed when the net is built: with the same marking, the net built
        // with it prefers Second where the default prefers First; and a tie
        // is only a tie between equal priorities.
        let (mut batch, first, _) = pipeline(None);
        let (mut flow, _, second) = pipeline(Some(TieBreak::LastDeclared));
        batch.step_one().expect("First fires");
        flow.step_one().expect("First fires");
        assert_eq!(batch.select().unwrap(), Some(first));
        assert_eq!(flow.select().unwrap(), Some(second));
        assert_eq!(flow.topology().tie_break, TieBreak::LastDeclared);
        let (mut net, first, _) = pipeline(Some(TieBreak::LastDeclared));
        net.step_one().expect("First fires");
        net.transitions[first.0 as usize].priority = crate::PriorityInfo::Number(1.0);
        // Written behind the net's back, as no program can: marked by hand.
        net.mark_transition(first);
        assert_eq!(
            net.select().unwrap(),
            Some(first),
            "priority beats the tie-break"
        );
    }

    #[test]
    fn a_selector_ignores_the_tie_break() {
        let mut b = NetBuilder::new();
        let a = b.place::<u32>("A");
        let out = b.place::<u32>("Out");
        b.seed(a, [1]);
        let take = |n: Lent<u32>| (n.pass_on(),);
        let first = b
            .transition(
                "First",
                (TakeArc::new(a).named("a"),),
                (out.named("out").passing_on("a"),),
                take,
            )
            .id();
        b.transition(
            "Second",
            (TakeArc::new(a).named("a"),),
            (out.named("out").passing_on("a"),),
            take,
        );
        b.tie_break(TieBreak::LastDeclared);
        b.selector(Selector::function("first", (), |offered: &[Offered]| {
            offered.first().map(|offered| offered.transition)
        }));
        let net = b.build().expect("a net with a selector");
        assert_eq!(
            net.select().unwrap(),
            Some(first),
            "the selector's own rule"
        );
    }

    /// The nets of a firable transition's tokens it waits for are held
    /// still, whatever its arc does with the token, a take, a read or a
    /// survey; an outranked transition holds nothing.
    #[test]
    fn a_firable_transition_holds_the_nets_of_the_tokens_it_waits_for_still() {
        use crate::arc::{ReadArc, SurveyArc};

        let a_ship = || {
            let mut inner = NetBuilder::new();
            let sea = inner.place::<u32>("Sea");
            inner.seed(sea, [1]);
            let sail = inner
                .transition(
                    "Sail",
                    (TakeArc::new(sea).named("sea"),),
                    (sea.named("sea").passing_on("sea"),),
                    |n: Lent<u32>| (n.pass_on(),),
                )
                .id();
            (inner.build().expect("a ship"), sail)
        };
        let (ship, sail) = a_ship();
        let ship_id = ship.id();
        let (moored, _) = a_ship();
        let moored_id = moored.id();

        let mut b = NetBuilder::new();
        let harbour = b.place_nested::<Net>("Harbour");
        let alarms = b.place::<u32>("Alarms");
        b.seed(harbour, [ship]);
        b.seed(alarms, [1]);
        let unload = b
            .transition(
                "Unload",
                (TakeArc::new(harbour).named("ship"),),
                (),
                |_: Lent<Net>| (),
            )
            .id();
        let watch = b
            .transition(
                "Watch",
                (ReadArc::new(harbour).named("ship"),),
                (),
                |_: &Net| (),
            )
            .id();
        let count = b
            .transition(
                "Count",
                (SurveyArc::new(harbour).at_least(1).named("ships"),),
                (),
                |_: Vec<&Net>| (),
            )
            .id();
        let alarm = b
            .transition(
                "Alarm",
                (TakeArc::new(alarms).named("alarm"),),
                (),
                |_: Lent<u32>| (),
            )
            .priority(1.0)
            .id();
        let mut net = b.build().expect("a harbour");
        // The ship gets under way in the harbour: a net with a firing in
        // flight comes under no other clock, so it cannot be seeded so.
        let (token, _) = net.tokens(harbour.id()).next().expect("the ship");
        let _sailing = net
            .nested_scope(harbour.id(), token, |nets| {
                nets[0].1.launch_by_hand(sail).expect("under way")
            })
            .expect("a nested place");
        let none = |_: TransitionId| false;

        assert!(
            net.transition_status(unload)
                .unwrap()
                .waiting_for_free_token
        );
        assert_eq!(
            net.holding_nets(none).unwrap(),
            [],
            "Unload is outranked by Alarm"
        );
        net.switch_off(alarm).unwrap();
        net.switch_off(watch).unwrap();
        net.switch_off(count).unwrap();
        assert_eq!(
            net.holding_nets(none).unwrap(),
            [(unload, ship_id)],
            "firable, a taker holds its ship"
        );
        net.switch_off(unload).unwrap();
        net.switch_on(watch).unwrap();
        assert!(net.transition_status(watch).unwrap().waiting_for_free_token);
        assert_eq!(
            net.holding_nets(none).unwrap(),
            [(watch, ship_id)],
            "a reader holds it as well"
        );
        net.switch_off(watch).unwrap();
        net.switch_on(count).unwrap();
        assert!(net.transition_status(count).unwrap().waiting_for_free_token);
        assert_eq!(
            net.holding_nets(none).unwrap(),
            [(count, ship_id)],
            "and a survey of the place"
        );
        net.switch_off(count).unwrap();
        assert_eq!(
            net.holding_nets(none).unwrap(),
            [],
            "nothing waits, nothing is held"
        );

        // Its token free, a transition begins no hold, and one that held and has
        // not been offered since holds on.
        let mut b = NetBuilder::new();
        let harbour = b.place_nested::<Net>("Harbour");
        b.seed(harbour, [moored]);
        let unload = b
            .transition(
                "Unload",
                (TakeArc::new(harbour).named("ship"),),
                (),
                |_: Lent<Net>| (),
            )
            .id();
        let net = b.build().expect("a harbour at rest");
        assert!(
            !net.transition_status(unload)
                .unwrap()
                .waiting_for_free_token
        );
        assert_eq!(
            net.holding_nets(none).unwrap(),
            [],
            "free, it waits for nothing"
        );
        assert_eq!(
            net.holding_nets(|transition| transition == unload).unwrap(),
            [(unload, moored_id)],
            "held on"
        );
    }

    /// The build says which transitions may hold a net still, and a net of
    /// which none may never works it out: those with an arc that takes or
    /// reads at a place whose tokens carry nets, a port of a subnet among
    /// them. A duplicate has the same.
    #[test]
    fn the_build_says_which_transitions_wait_for_the_nets_of_tokens() {
        use crate::arc::{InhibitorArc, ReadArc};

        let berth = || {
            let mut b = NetBuilder::new();
            let quay = b.place_nested::<Net>("Quay");
            let crates = b.place::<u32>("Crates");
            b.port(quay);
            b.port(crates);
            b.build().expect("a berth")
        };
        let mut b = NetBuilder::new();
        let desk = b.subnet_place("Desk", berth());
        let (quay, crates) = (
            b.port_of::<Net>(desk, "Quay"),
            b.port_of::<u32>(desk, "Crates"),
        );
        let yard = b.place_nested::<Net>("Yard");
        b.transition(
            "Stack",
            (TakeArc::new(crates).named("n"),),
            (),
            |_: Lent<u32>| {},
        );
        b.transition(
            "Crush",
            (TakeArc::new(yard).named("car"),),
            (),
            |_: Lent<Net>| {},
        );
        b.transition("Rest", (), (), || {})
            .inhibitor(InhibitorArc::new(yard).named("none"));
        b.transition(
            "Look",
            (ReadArc::new(quay).named("ship"),),
            (),
            |_: &Net| {},
        );
        let net = b.build().expect("a yard");
        assert_eq!(*net.waits_for_nets, [1, 3]);

        let mut b = NetBuilder::new();
        let desk = b.subnet_place("Desk", berth());
        let crates = b.port_of::<u32>(desk, "Crates");
        b.transition(
            "Stack",
            (TakeArc::new(crates).named("n"),),
            (),
            |_: Lent<u32>| {},
        );
        let net = b.build().expect("a net with a subnet");
        assert!(net.holds_nets, "it holds one");
        assert!(net.waits_for_nets.is_empty(), "and waits for none");
    }

    /// The seats of a step that a limit of one launch ends.
    struct OneLaunch(Option<crate::firing::Firing>);

    impl crate::firing::Seats for OneLaunch {
        fn can_start(&self, _: &Net, _: TransitionId) -> bool {
            true
        }

        fn seat(
            &mut self,
            net: &Net,
            transition: TransitionId,
        ) -> Result<Option<crate::firing::Seat>, crate::firing::Unseated> {
            net.seat_for(transition).map(Some)
        }

        fn more(&mut self) -> crate::firing::More {
            match self.0 {
                Some(_) => crate::firing::More::Ends,
                None => crate::firing::More::Goes,
            }
        }

        fn launched(&mut self, _: &Net, firing: crate::firing::Firing) {
            self.0 = Some(firing);
        }

        fn reserved(&mut self, _: &Net, _: crate::firing::Firing) {}

        fn tried(&mut self, _: &Net, _: crate::firing::Firing) {}
    }

    /// Case C of the scrapyard, repeated: step after step, each ended by a limit
    /// of one launch, `Weigh`'s, `Crush` holds the busy car still, and takes it
    /// once its function has returned. The step of a round is asked for here with
    /// its limit, since a run that its limit ends lands first what is in flight.
    #[test]
    fn case_c_repeated_steps_each_ended_by_a_limit_of_one_launch_hold_the_car_until_crush_takes_it()
    {
        let mut car = NetBuilder::new();
        let radio = car.place::<u32>("Radio");
        let oil = car.place::<u32>("Oil");
        car.seed(radio, [1]);
        car.seed(oil, [1]);
        let remove = car
            .transition(
                "Remove radio",
                (TakeArc::new(radio).named("radio"),),
                (),
                |_: Lent<u32>| {},
            )
            .id();
        car.transition(
            "Drain oil",
            (TakeArc::new(oil).named("oil"),),
            (),
            |_: Lent<u32>| {},
        )
        .inline();
        let car = car.build().expect("a car");
        let id = car.id();
        let mut b = NetBuilder::new();
        let loads = b.place::<u32>("Loads");
        let yard = b.place_nested::<Net>("Yard");
        b.seed(loads, [1, 2]);
        b.seed(yard, [car]);
        let weigh = b
            .transition(
                "Weigh",
                (TakeArc::new(loads).named("load"),),
                (),
                |_: Lent<u32>| {},
            )
            .inline()
            .id();
        let crush = b
            .transition(
                "Crush",
                (TakeArc::new(yard).named("car"),),
                (),
                |_: Lent<Net>| {},
            )
            .inline()
            .id();
        let mut net = b.build().expect("a yard");
        let token = net.tokens(yard.id()).next().expect("the car").0;
        let removing = net
            .nested_scope(yard.id(), token, |nets| {
                nets[0]
                    .1
                    .launch_by_hand(remove)
                    .expect("the radio is there")
            })
            .expect("a nested place");
        let limited = |net: &mut Net| {
            let mut seats = OneLaunch(None);
            net.maximal_step(&mut seats).expect("no failure");
            let launched = seats.0.expect("one launch");
            net.land_alone(launched.id());
            launched.transition()
        };
        for _ in 0..2 {
            assert_eq!(limited(&mut net), weigh);
            assert_eq!(net.holds, [(crush, id)]);
        }
        net.nested_scope(yard.id(), token, |nets| {
            nets[0]
                .1
                .land_handed_alone(removing.run())
                .expect("it lands");
        })
        .expect("a nested place");
        assert_eq!(net.holds, [(crush, id)], "nothing has offered Crush yet");
        assert_eq!(limited(&mut net), crush);
        assert_eq!(net.holds, []);
        assert_eq!(net.count(yard.id()), 0);
    }

    /// A fire whose launch falls to a net inside works that net's holds out after
    /// the launch, as a fire of it does: `Crush` takes the idle car, or reserves
    /// a firing with it, and then waits for the busy one.
    #[test]
    fn a_fire_that_launches_inside_works_out_what_the_net_inside_holds() {
        for waits_for_launch in [false, true] {
            let car = |radios: u32| {
                let mut b = NetBuilder::new();
                let radio = b.place::<u32>("Radio");
                b.seed(radio, 0..radios);
                let arc = (TakeArc::new(radio).named("radio"),);
                b.transition("Remove radio", arc, (), |_: Lent<u32>| {})
                    .waits_for_launch();
                b.build().expect("a car")
            };
            let busy = car(1);
            let id = busy.id();
            let mut b = NetBuilder::new();
            let cars = b.place_nested::<Net>("Cars");
            b.seed(cars, [car(0), busy]);
            let arc = (TakeArc::new(cars).named("car"),);
            let mut crush = b.transition("Crush", arc, (), |_: Lent<Net>| {});
            crush.auto_concurrency(2).inline();
            if waits_for_launch {
                crush.waits_for_launch();
            }
            let crush = crush.id();
            let mut depot = NetBuilder::new();
            let yards = depot.place_nested::<Net>("Yards");
            depot.seed(yards, [b.build().expect("a yard")]);
            let mut net = depot.build().expect("a depot");
            let yard = net.tokens(yards.id()).next().expect("the yard").0;
            let _removing = net
                .nested_scope(yards.id(), yard, |nets| {
                    let yard = &mut *nets[0].1;
                    let busy = yard.tokens(cars.id()).last().expect("the busy car").0;
                    yard.nested_scope(cars.id(), busy, |nets| {
                        let car = &mut *nets[0].1;
                        let remove = car.transition_named("Remove radio").expect("its job");
                        car.launch_by_hand(remove).expect("the radio is there")
                    })
                    .expect("a nested place")
                })
                .expect("a nested place");
            let fired = net.fire(None).unwrap().expect("Crush can fire");
            assert_eq!(
                (fired.path().len(), fired.is_reserved()),
                (1, waits_for_launch)
            );
            let held = &net.nested(yards.id(), yard).expect("the yard")[0].1.holds;
            assert_eq!(*held, [(crush, id)], "{waits_for_launch}");
        }
    }

    /// A fire whose launch falls to a net inside fails where the check after that
    /// launch does, the firing landed and told with the way down, and it was that
    /// net's turn: the next fire goes on with the net after it.
    #[test]
    fn a_fire_that_fails_as_it_looks_at_what_a_net_inside_holds_was_that_net_s_turn() {
        let mut car = NetBuilder::new();
        let radio = car.place::<u32>("Radio");
        car.seed(radio, [1]);
        let arc = (TakeArc::new(radio).named("radio"),);
        car.transition("Remove radio", arc, (), |_: Lent<u32>| {})
            .waits_for_launch();
        let mut b = NetBuilder::new();
        let cars = b.place_nested::<Net>("Cars");
        let operators = b.place::<u32>("Operators");
        b.seed(cars, [car.build().expect("a car")]);
        b.seed(operators, [1, 2]);
        let arc = (TakeArc::new(operators).named("operator"),);
        b.transition("Lunch", arc, (), |_: Lent<u32>| {}).inline();
        let arcs = (
            TakeArc::new(cars).named("car"),
            TakeArc::new(operators).named("operator"),
        );
        let crush = b
            .transition("Crush", arcs, (), |_: Lent<Net>, _: Lent<u32>| {})
            .priority(crate::Priority::function(
                "first",
                ("operator",),
                |operator: &u32| if *operator == 1 { 0.0 } else { f64::NAN },
            ))
            .id();
        let mut other = NetBuilder::new();
        let loads = other.place::<u32>("Loads");
        other.seed(loads, [1]);
        let arc = (TakeArc::new(loads).named("load"),);
        other
            .transition("Weigh", arc, (), |_: Lent<u32>| {})
            .inline();
        let mut depot = NetBuilder::new();
        let yards = depot.place_nested::<Net>("Yards");
        depot.seed(
            yards,
            [b.build().expect("a yard"), other.build().expect("another")],
        );
        let mut net = depot.build().expect("a depot");
        let yard = net.tokens(yards.id()).next().expect("the yard").0;
        let removing = net
            .nested_scope(yards.id(), yard, |nets| {
                let yard = &mut *nets[0].1;
                let busy = yard.tokens(cars.id()).next().expect("the car").0;
                yard.nested_scope(cars.id(), busy, |nets| {
                    let car = &mut *nets[0].1;
                    let remove = car.transition_named("Remove radio").expect("its job");
                    car.launch_by_hand(remove).expect("the radio is there")
                })
                .expect("a nested place")
            })
            .expect("a nested place");

        let failed = net.fire(None).expect_err("Crush has no priority");
        let crate::NetError::SelectionFailed(failed) = failed else {
            panic!("{failed}")
        };
        assert_eq!(failed.path.len(), 1);
        let first = &net.nested(yards.id(), yard).expect("the yard")[0].1;
        assert_eq!(first.counts().landed, 1, "Lunch");
        assert_eq!(first.count(operators.id()), 1);
        assert_eq!(first.holds.len(), 1, "by the first offer");
        assert_eq!(first.holds[0].0, crush);
        let next = net.fire(None).unwrap().expect("Weigh can fire");
        let first = &net.nested(yards.id(), yard).expect("the yard")[0].1;
        assert_ne!(next.net(), first.id());
        drop(removing);
    }

    /// The end of a step looks for what to hold still only where the first offer
    /// found that there could be something: a hold that stood, or a firing in
    /// flight in a net inside. No launch of the net's own brings either.
    #[test]
    fn a_step_s_first_offer_says_whether_its_end_has_holds_to_look_at() {
        let mut car = NetBuilder::new();
        let radio = car.place::<u32>("Radio");
        car.seed(radio, [1]);
        let arc = (TakeArc::new(radio).named("radio"),);
        let remove = car
            .transition("Remove radio", arc, (), |_: Lent<u32>| {})
            .id();
        let mut b = NetBuilder::new();
        let yard = b.place_nested::<Net>("Yard");
        b.seed(yard, [car.build().expect("a car")]);
        let arc = (TakeArc::new(yard).named("car"),);
        let crush = b.transition("Crush", arc, (), |_: Lent<Net>| {}).id();
        let mut net = b.build().expect("a yard");
        assert!(!net.update_holds(&[]), "an idle car");
        let token = net.tokens(yard.id()).next().expect("the car").0;
        let in_the_car = |net: &mut Net, act: &mut dyn FnMut(&mut Net)| {
            net.nested_scope(yard.id(), token, |nets| act(&mut *nets[0].1))
                .expect("a nested place");
        };
        let mut removing = None;
        in_the_car(&mut net, &mut |car| {
            removing = Some(car.launch_by_hand(remove).expect("the radio is there"));
        });
        assert!(net.update_holds(&[]), "a busy car");
        assert_eq!(net.holds.len(), 1);
        in_the_car(&mut net, &mut |car| {
            let done = removing.take().expect("under way").run();
            car.land_handed_alone(done).expect("it lands");
        });
        assert!(net.update_holds(&[]), "a hold that stood");
        assert_eq!(net.holds.len(), 1, "Crush is not offered");
        assert!(net.update_holds(&[crush]), "the same, as it is offered");
        assert_eq!(net.holds, []);
        assert!(!net.update_holds(&[]), "none stood");

        let mut b = NetBuilder::new();
        let loads = b.place::<u32>("Loads");
        b.seed(loads, [1]);
        let arc = (TakeArc::new(loads).named("load"),);
        b.transition("Weigh", arc, (), |_: Lent<u32>| {});
        let mut net = b.build().expect("a flat net");
        assert!(!net.update_holds(&[]), "no place of nets");
    }

    /// A transition that waits as a step begins is no part of the step, and its
    /// hold is judged as the step ends: `Clear`, which takes every car, holds
    /// them all while one is busy, and can launch once `Tow` has moved that one.
    /// It has not been offered then, so it holds the other car on until the next
    /// step, in which it launches; also where `Look` reads that car in the same
    /// step.
    #[test]
    fn the_hold_of_a_transition_that_waits_as_a_step_begins_is_judged_as_the_step_ends() {
        use crate::arc::{ReadArc, ResetArc};

        let a_car = || {
            let mut b = NetBuilder::new();
            let radio = b.place::<u32>("Radio");
            b.seed(radio, [1]);
            let remove = b
                .transition(
                    "Remove radio",
                    (TakeArc::new(radio).named("radio"),),
                    (),
                    |_: Lent<u32>| {},
                )
                .id();
            (b.build().expect("a car"), remove)
        };
        let level = || crate::Priority::function("level", ("car",), |_: &Net| 0.0);
        for looks in [true, false] {
            let ((busy, remove), (idle, _)) = (a_car(), a_car());
            let ids = [busy.id(), idle.id()];
            let mut b = NetBuilder::new();
            let yard = b.place_nested::<Net>("Yard");
            let street = b.place_nested::<Net>("Street");
            let tickets = b.place::<u32>("Tickets");
            b.seed(yard, [busy, idle]);
            b.seed(tickets, [1]);
            b.transition(
                "Tow",
                (
                    TakeArc::new(tickets).named("ticket"),
                    TakeArc::new(yard).named("car"),
                ),
                (street.named("towed").passing_on("car"),),
                |_: Lent<u32>, car: Lent<Net>| (car.pass_on(),),
            )
            .inline();
            let look = b
                .transition("Look", (ReadArc::new(yard).named("car"),), (), |_: &Net| {})
                .inline()
                .priority(level())
                .id();
            let clear = b
                .transition(
                    "Clear",
                    (ResetArc::new(yard).at_least(1).named("cars"),),
                    (),
                    |_: Vec<Lent<Net>>| {},
                )
                .inline()
                .id();
            let mut net = b.build().expect("a yard");
            let token = net.tokens(yard.id()).next().expect("the busy car").0;
            let _removing = net
                .nested_scope(yard.id(), token, |nets| {
                    nets[0]
                        .1
                        .launch_by_hand(remove)
                        .expect("the radio is there")
                })
                .expect("a nested place");
            net.switch_off(look).unwrap();
            net.update_holds(&[]);
            assert_eq!(
                net.holds,
                ids.map(|id| (clear, id)),
                "it waits for the busy one"
            );
            if looks {
                net.switch_on(look).unwrap();
            }
            let launched = net.step().unwrap();
            assert_eq!(launched.len(), if looks { 2 } else { 1 }, "Tow, and Look");
            assert_eq!(net.holds, [(clear, ids[1])], "{looks}");
            if !looks {
                assert_eq!(net.step().unwrap()[0].transition(), clear);
                assert_eq!(net.holds, []);
            }
        }
    }

    /// A transition that held before and was not offered holds on while it
    /// waits, on an arc that takes, for a token a launched firing reads or
    /// an abandoned function keeps, and lets go where only a firing
    /// reserved reads it: `Eat` takes the yard's carrier and the bay's
    /// token, which `Look` reads.
    #[test]
    fn a_hold_goes_on_for_a_token_a_launched_firing_reads_or_an_abandoned_function_keeps() {
        use std::sync::{Arc, Barrier};

        use crate::{Launch, ReadArc};

        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        enum Reader {
            Launched,
            Abandoned,
            Reserved,
        }
        for reader in [Reader::Launched, Reader::Abandoned, Reader::Reserved] {
            let (started, gate) = (Arc::new(Barrier::new(2)), Arc::new(Barrier::new(2)));
            let (starts, held) = (Arc::clone(&started), Arc::clone(&gate));
            let mut inner = NetBuilder::new();
            inner.place::<u32>("Cargo");
            let carried = inner.build().expect("a carried net");
            let carried_id = carried.id();
            let mut b = NetBuilder::new();
            let yard = b.place_nested::<Net>("Yard");
            let bay = b.place::<u32>("Bay");
            b.seed(yard, [carried]);
            b.seed(bay, [1]);
            let eat = b
                .transition(
                    "Eat",
                    (TakeArc::new(yard).named("m"), TakeArc::new(bay).named("n")),
                    (),
                    |_: Lent<Net>, _: Lent<u32>| (),
                )
                .id();
            let mut look = b.transition(
                "Look",
                (ReadArc::new(bay).named("n"),),
                (),
                move |_: &u32| {
                    starts.wait();
                    held.wait();
                },
            );
            if reader == Reader::Reserved {
                look.waits_for_launch();
            }
            let look = look.id();
            let mut net = b.build().expect("a yard");
            let firing = net.fire_with(look, Launch::default()).unwrap().unwrap();
            if reader != Reader::Reserved {
                started.wait();
            }
            if reader == Reader::Abandoned {
                net.cancel_in_flight();
                assert_eq!(net.abandoned().len(), 1, "{reader:?}");
            }
            assert!(
                net.transition_status(eat).unwrap().waiting_for_free_token,
                "{reader:?}"
            );
            let before = |transition: TransitionId| transition == eat;
            let expected = if reader == Reader::Reserved {
                vec![]
            } else {
                vec![(eat, carried_id)]
            };
            assert_eq!(net.holding_nets(before).unwrap(), expected, "{reader:?}");
            assert_eq!(
                net.holding_nets(|_| false).unwrap(),
                [],
                "{reader:?}: offered, or never held"
            );
            if reader != Reader::Reserved {
                gate.wait();
            }
            drop(firing);
        }
    }

    /// The refusal for a token an abandoned function keeps names that
    /// firing by its number, why its function was abandoned, and why the
    /// transition waits, as what the net waits for does: `Look`, cancelled, or
    /// out of time and between tries, keeps the token `Change` would take, until
    /// its function returns, and between tries until the firing ends too. A
    /// named fire meets the abandoned function first.
    #[test]
    fn a_refusal_for_a_token_an_abandoned_function_keeps_says_so() {
        use std::sync::{Arc, Barrier};
        use std::time::{Duration, SystemTime};

        use crate::event::FailureKind;
        use crate::{Clock, Launch, ManualTime, ReadArc, Timing};

        for tried_again in [false, true] {
            let hand = ManualTime::new(SystemTime::UNIX_EPOCH);
            let (started, gate) = (Arc::new(Barrier::new(2)), Arc::new(Barrier::new(2)));
            let (starts, held) = (Arc::clone(&started), Arc::clone(&gate));
            let mut b = NetBuilder::new();
            b.clock(Clock::simulated(SystemTime::UNIX_EPOCH).source(hand.clone()));
            let bay = b.place::<u32>("Bay");
            b.seed(bay, [1]);
            let change = b
                .transition(
                    "Change",
                    (TakeArc::new(bay).named("n"),),
                    (),
                    |_: Lent<u32>| (),
                )
                .id();
            let mut look = b.transition(
                "Look",
                (ReadArc::new(bay).named("n"),),
                (),
                move |_: &u32| {
                    starts.wait();
                    held.wait();
                },
            );
            if tried_again {
                look.tries(2)
                    .real_time_limit(Duration::from_secs(1))
                    .wait_between_tries(Timing::after(Duration::from_secs(60)));
            }
            let look = look.id();
            let mut net = b.build().expect("a bay");
            let firing = net.fire_with(look, Launch::default()).unwrap().unwrap();
            started.wait();
            let (kind, how) = if tried_again {
                hand.move_on(Duration::from_secs(2));
                net.catch_up().unwrap();
                (FailureKind::TimedOut, "ran out of time")
            } else {
                net.cancel_in_flight();
                (FailureKind::Cancelled, "was cancelled")
            };
            assert_eq!(net.abandoned().len(), 1);

            let refused = net.cannot_launch(change);
            assert!(
                matches!(
                    &refused,
                    NetError::TokensBeingRead {
                        reader: Some((reader, _)),
                        firing: Some(id),
                        abandoned: Some(why),
                        between_tries,
                        takes: true,
                        ..
                    } if (*reader, *id, *why) == (look, firing.id(), kind)
                        && *between_tries == tried_again
                ),
                "{refused:?}"
            );
            let (reads, ended) = if tried_again {
                (
                    ", and the firing, between tries, reads it, until it lands, fails for good \
                     or is cancelled",
                    " and that firing has ended",
                )
            } else {
                ("", "")
            };
            assert_eq!(
                refused.to_string(),
                format!(
                    "transition \"Change\" waits for a free token: the function of firing {} of \
                     transition \"Look\", abandoned when its firing {how}, was handed a token it \
                     would take, until it returns{reads}, and a firing that ran out of time, \
                     passed its deadline or was cancelled keeps every token it was handed in \
                     use, those put back included, while its function, abandoned, has not \
                     returned. Make the change once the function has returned{ended}",
                    firing.id()
                )
            );
            assert!(matches!(
                net.fire(change),
                Err(NetError::FunctionStillRunning(_))
            ));
            gate.wait();
        }
    }

    /// [`Net::select`] asks the net's selector, so a rule that no caller
    /// could copy (here a round-robin with state of its own, and a parameter
    /// it reads) is what it reports, one choice per firing.
    #[test]
    fn select_honours_the_selector_and_is_none_when_quiescent() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let turn = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&turn);
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let out = b.place::<u32>("Out");
        b.seed(inbox, [1, 2, 3, 4]);
        b.param("stride", 1_usize);
        let first = b
            .transition(
                "First",
                (TakeArc::new(inbox).named("inbox"),),
                (out.named("out").passing_on("inbox"),),
                |n: Lent<u32>| (n.pass_on(),),
            )
            .id();
        let second = b
            .transition(
                "Second",
                (TakeArc::new(inbox).named("inbox"),),
                (out.named("out").passing_on("inbox"),),
                |n: Lent<u32>| (n.pass_on(),),
            )
            .id();
        b.selector(Selector::function(
            "in_turn",
            ("stride",),
            move |offered: &[Offered], stride: &usize| {
                let i = counter.load(Ordering::SeqCst) * stride;
                offered
                    .get(i % offered.len())
                    .map(|offered| offered.transition)
            },
        ));
        let mut net = b.build().expect("a two-transition net");

        let mut chosen = Vec::new();
        while let Some(next) = net.select().unwrap() {
            assert_eq!(
                net.select().unwrap(),
                Some(next),
                "asking twice changes nothing"
            );
            net.fire_and_wait(next)
                .expect("the selector chose a firable one");
            turn.fetch_add(1, Ordering::SeqCst);
            chosen.push(next);
        }
        assert_eq!(chosen, [first, second, first, second], "round-robin");
        assert_eq!(net.count(out.id()), 4);
        assert_eq!(net.select().unwrap(), None, "quiescent");
    }
}
