//! Completion criteria, and whether a net meets them
//! (`rules/nets-inside-nets.md` 25): what
//! [`NetBuilder::completion_criterion`] declares, [`Net::completed`] and the
//! key `completed` of a token that carries nets, whose ways it shares with
//! `quiescent` ([`net_keys`](crate::net_keys)).
//!
//! A criterion goes by the three counts of `rules/places.md` 4. `at_least` is met
//! by what is present alone, and `at_most` counts what is present, out and coming,
//! so a net is never told completed while a firing under way may still undo it.
//! What a firing may put is counted at a place without a capacity too, where no
//! room is reserved, from the firing itself ([`FromFiring`]); one that may put any
//! number leaves no `at_most` met.
//!
//! The counts come first, and the filter is asked only where they do not decide:
//! of the tokens present, oldest first, then of those that are out, and no
//! further than the criterion needs. A coming token cannot be shown to it, so
//! that counts as accepted.
//!
//! Two things are kept ([`KeptCompletion`]). The verdict of a net stands until
//! something in the net, or in a net inside it, changes. What a filter answered of
//! a token stands until a change reaches the criterion's place or a parameter that
//! the filter names, so that a change elsewhere in the net asks no filter again.

use std::any::Any;
use std::collections::HashMap;
use std::marker::PhantomData;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::error::{Panicked, PathStep};
use crate::filter::{Asked, Filter, FunctionId, Resolved, resolve};
use crate::filter_answers::Asking;
use crate::ids::{FiringId, PlaceHandle, PlaceId, PlaceRef, QuantityRef, TokenId, TransitionId};
use crate::keys::Keys;
use crate::nested::NestedVtable;
use crate::net::{Net, slot_of};
use crate::net_keys::{NetKey, NotJudged, Takes, Unjudged, Verdict};
use crate::place::{PlaceMeta, PlaceSlot};
use crate::quantity_place::{AnyAmount, Limit, LimitNumber};
use crate::transition::{Amount, Flight, TransitionSlot};

// ----- what a net declares -------------------------------------------------------

/// A completion criterion of a net, as
/// [`completion_criterion`](crate::NetBuilder::completion_criterion) declared it and
/// [`Net::completion_criteria`] lists it: what one place holds when the net has
/// reached its goal.
///
/// With the `serde` feature it is `Serialize`, each part by its name and only
/// where it is declared.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[non_exhaustive]
pub struct CompletionCriterion {
    /// The place, for a port of a subnet the place this net has for it.
    pub place: PlaceId,
    /// The least it holds: a number of tokens, or at a quantitative place an
    /// amount.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub at_least: Option<AnyAmount>,
    /// The most.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub at_most: Option<AnyAmount>,
    /// The filter of the tokens it counts; `None` where it counts each.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub filter: Option<Filter>,
}

// The amount of a real place is finite, and so equal to itself.
impl Eq for CompletionCriterion {}

impl CompletionCriterion {
    pub(crate) fn at(place: PlaceId) -> CompletionCriterion {
        CompletionCriterion {
            place,
            at_least: None,
            at_most: None,
            filter: None,
        }
    }
}

/// A place that a completion criterion may name: a
/// [`PlaceRef`] or a [`QuantityRef`], one of the
/// net's own places or a port of one of its subnets
/// ([`port_of`](crate::NetBuilder::port_of)).
///
/// Sealed: the two handles are the only implementations.
#[diagnostic::on_unimplemented(
    message = "a completion criterion names a place of tokens or a quantitative place, not `{Self}`",
    label = "names no place that holds tokens or an amount",
    note = "a subnet place holds no tokens of its own; name one of its ports, as `port_of` gives it"
)]
pub trait CriterionHandle: PlaceHandle + crate::sealed::PortHandleSealed {}

impl<T> CriterionHandle for PlaceRef<T> {}
impl<T> crate::sealed::HoldsTokensSealed for PlaceRef<T> {}
impl<Q: crate::quantity::Quantity> CriterionHandle for QuantityRef<Q> {}

/// A completion criterion being declared, with
/// [`completion_criterion`](crate::NetBuilder::completion_criterion): one of its
/// limits or both, and at a place of tokens a filter.
#[derive(Debug)]
pub struct CriterionBuilder<'b, H> {
    criterion: &'b mut CompletionCriterion,
    place: PhantomData<fn(H)>,
}

impl<'b, H: CriterionHandle> CriterionBuilder<'b, H> {
    pub(crate) fn of(criterion: &'b mut CompletionCriterion) -> CriterionBuilder<'b, H> {
        CriterionBuilder {
            criterion,
            place: PhantomData,
        }
    }

    /// The place holds at least this many tokens, or at a quantitative place at
    /// least this amount: met by what is present alone.
    pub fn at_least(self, at_least: H::Number) -> Self {
        self.criterion.at_least = Some(any_amount(at_least));
        self
    }

    /// The place holds at most this many tokens, or this amount: what is present,
    /// what firings under way took and the most that they may still put there are
    /// counted together. `at_most(0)` says that the place is empty.
    pub fn at_most(self, at_most: H::Number) -> Self {
        self.criterion.at_most = Some(any_amount(at_most));
        self
    }

    /// Counts only the tokens that `filter` accepts, a filter of one token as an
    /// arc has it. What a firing under way may still put there counts as accepted,
    /// since no filter can be shown it yet.
    ///
    /// The filter answers from the token it is handed alone: a net in which
    /// nothing changes at the place does not ask it again.
    pub fn filter(self, filter: Filter) -> Self
    where
        H: crate::sealed::HoldsTokensSealed,
    {
        self.criterion.filter = Some(filter);
        self
    }
}

fn any_amount(number: impl LimitNumber) -> AnyAmount {
    match number.limit() {
        Limit::Tokens(count) => AnyAmount::Whole(count.into()),
        Limit::Whole(whole) => AnyAmount::Whole(whole),
        // As a place keeps a number, minus zero as zero.
        Limit::Real(real) => AnyAmount::Real(if real == 0.0 { 0.0 } else { real }),
    }
}

/// The place that a criterion names, in a message: `"Delivered"`, or `port "Hold" of
/// "Trailer"`.
pub(crate) fn on_place(name: &str, subnet: Option<&str>) -> String {
    match subnet {
        Some(subnet) => format!("port {name:?} of {subnet:?}"),
        None => format!("{name:?}"),
    }
}

// ----- what a net keeps ----------------------------------------------------------

/// What the filter of a criterion answered of one token.
#[derive(Debug, Clone)]
struct Answered {
    accepts: bool,
    /// The piece of work it holds for alone, where it rests on external state or
    /// on a function that failed.
    work: Option<u64>,
    /// Where the filter failed, or read a key that rests on a function that did
    /// and would answer otherwise were that key true, what failed.
    failure: Option<NotJudged>,
}

/// What a net that declares criteria keeps of them. In memory only.
#[derive(Debug)]
pub(crate) struct KeptCompletion {
    /// The verdict, `None` once something in the net has changed, with the piece of
    /// work it was given in.
    verdict: Option<(Verdict, u64)>,
    /// Beside the criteria, the place of each and the parameters that its filter
    /// names, by index, and what the filter answered of each token.
    each: Vec<(PlaceId, Vec<usize>, HashMap<TokenId, Answered>)>,
    /// What each firing of the net around has here at a port, as that net tells it
    /// ([`Net::tell_subnets`]).
    from_around: Vec<(FiringId, PlaceId, FromFiring)>,
}

/// The completion criteria of a net that declares any, and what it keeps of them: one
/// box, so that every other net pays one pointer for them.
#[derive(Debug)]
pub(crate) struct Completion {
    /// As the builder declared them, in the order declared. Part of the definition,
    /// never saved.
    pub(crate) criteria: Arc<[CompletionCriterion]>,
    kept: Mutex<KeptCompletion>,
}

impl Completion {
    pub(crate) fn of(
        criteria: Arc<[CompletionCriterion]>,
        params: &[crate::param::ParamSlot],
    ) -> Option<Box<Completion>> {
        let of_one = |criterion: &CompletionCriterion| {
            let named = criterion.filter.iter().flat_map(Filter::parameters);
            let named = named.filter_map(|name| crate::param::param_slot_index(params, name));
            (criterion.place, named.collect(), HashMap::new())
        };
        (!criteria.is_empty()).then(|| {
            let kept = Mutex::new(KeptCompletion {
                verdict: None,
                each: criteria.iter().map(of_one).collect(),
                from_around: Vec::new(),
            });
            Box::new(Completion { criteria, kept })
        })
    }

    /// What the net keeps, locked.
    pub(crate) fn kept(&self) -> MutexGuard<'_, KeptCompletion> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What the net keeps.
    pub(crate) fn kept_mut(&mut self) -> &mut KeptCompletion {
        self.kept.get_mut().unwrap_or_else(PoisonError::into_inner)
    }
}

impl KeptCompletion {
    /// Something in the net, or in a net inside it, changed.
    pub(crate) fn changed(&mut self) {
        self.verdict = None;
    }

    /// A change reached the tokens of `place`, or the nets they carry.
    pub(crate) fn place_changed(&mut self, place: PlaceId) {
        self.verdict = None;
        for (on, _, answered) in &mut self.each {
            if *on == place {
                answered.clear();
            }
        }
    }

    /// The parameter at `index` was set.
    pub(crate) fn param_changed(&mut self, index: usize) {
        self.verdict = None;
        for (_, named, answered) in &mut self.each {
            if named.contains(&index) {
                answered.clear();
            }
        }
    }

    /// Everything in the net was written at once.
    #[cfg(feature = "serde")]
    pub(crate) fn all_changed(&mut self) {
        self.verdict = None;
        for (_, _, answered) in &mut self.each {
            answered.clear();
        }
    }
}

// ----- what firings under way have of a place ------------------------------------

/// What one firing under way took from a place and may put there.
#[derive(Debug, Clone, Default)]
struct FromFiring {
    took: Vec<TokenId>,
    /// The most new tokens, or tokens from elsewhere, that it puts there; `None`
    /// for any number.
    brings: Option<u64>,
    /// The tokens it took there, along an arc without a reach, that an output arc passes
    /// on to the same place, each arc's with the most of them that it does.
    back: Vec<(Vec<TokenId>, u64)>,
}

impl FromFiring {
    /// What `flight`, a firing of `slot`, has of `place`, a place of its net.
    /// `None` where it neither took from there nor puts there.
    fn of(slot: &TransitionSlot, flight: &Flight, place: PlaceId) -> Option<FromFiring> {
        let taken = || flight.consumed.iter().zip(&flight.arcs);
        let by_arc = |arc: usize| taken().filter(move |(_, by)| **by == arc);
        let mut from = FromFiring {
            brings: Some(0),
            ..FromFiring::default()
        };
        let there = taken().filter(|((at, _), _)| *at == place);
        from.took.extend(there.map(|((_, token), _)| *token));
        let mut puts = false;
        for (rule, _) in slot
            .output_rules
            .iter()
            .zip(&slot.outputs)
            .filter(|(_, to)| **to == place)
        {
            puts = true;
            let most = rule.at_most.map(|most| match most {
                Amount::Number(most) => u64::from(most).saturating_mul(flight.times.unwrap_or(1)),
                Amount::Took(arc) => by_arc(arc).count() as u64,
            });
            // A token of an arc that reaches may come back changed, so it counts as another.
            let unchanged =
                |arc: &usize| slot.inputs[*arc].0 == place && slot.reaches[*arc].is_empty();
            let passes_back = rule.passes_on.filter(unchanged);
            match (passes_back, most) {
                (Some(arc), Some(most)) => {
                    let tokens = by_arc(arc).map(|((_, token), _)| *token).collect();
                    from.back.push((tokens, most));
                }
                _ => {
                    let all = from.brings.zip(most);
                    from.brings = all.map(|(brings, most)| brings.saturating_add(most));
                }
            }
        }
        (puts || !from.took.is_empty()).then_some(from)
    }

    /// How many tokens it may put there; `None` for any number.
    fn most(&self) -> Option<u64> {
        let back = self.back.iter().map(|(_, most)| *most);
        self.brings
            .map(|brings| back.fold(brings, u64::saturating_add))
    }
}

/// What the firings under way have of one place, beside the tokens present: the
/// tokens they took are those its slot keeps ([`PlaceSlot::taken`]).
#[derive(Debug, Default)]
struct UnderWay {
    firings: Vec<FromFiring>,
    /// The most that the firing which took the token carrying the net may put there
    /// by its reach, and the least that it removes; `None` for any number.
    reached: Option<(u64, u64)>,
}

impl UnderWay {
    /// How many tokens are coming, the filter aside: of each firing the most it may
    /// put less what it took there, never below 0. `None` for any number.
    fn coming(&self) -> Option<u64> {
        let (most, removes) = self.reached?;
        self.firings
            .iter()
            .map(|from| Some(from.most()?.saturating_sub(from.took.len() as u64)))
            .try_fold(most.saturating_sub(removes), |sum, coming| {
                Some(u64::saturating_add(sum, coming?))
            })
    }

    /// How many tokens are coming that no filter can be shown. What a firing takes
    /// or removes makes up for none of them, since the filter may refuse that.
    fn unseen(&self) -> Option<u64> {
        let (most, _) = self.reached?;
        self.firings.iter().try_fold(most, |sum, from| {
            Some(u64::saturating_add(sum, from.brings?))
        })
    }
}

/// How many tokens a filter accepts, counted as the tokens that are out are shown
/// to it: of each firing the larger of what it took and what it may put.
struct Tally<'u> {
    firings: &'u [FromFiring],
    /// Of each firing, how many of the tokens it took are accepted, and of those
    /// each of its arcs passes back.
    accepted: Vec<(u64, Vec<u64>)>,
    /// The firing that took each token, and the arcs of it that pass it back.
    by: HashMap<TokenId, (usize, Vec<usize>)>,
    /// What all of them come to, tokens that no firing says it took among them.
    out: u64,
}

impl<'u> Tally<'u> {
    fn new(firings: &'u [FromFiring]) -> Tally<'u> {
        let mut by = HashMap::new();
        for (at, from) in firings.iter().enumerate() {
            for token in &from.took {
                let back = from.back.iter().enumerate();
                let back = back.filter(|(_, (tokens, _))| tokens.contains(token));
                by.insert(*token, (at, back.map(|(arc, _)| arc).collect()));
            }
        }
        let mut tally = Tally {
            accepted: firings
                .iter()
                .map(|from| (0, vec![0; from.back.len()]))
                .collect(),
            firings,
            by,
            out: 0,
        };
        tally.out = (0..firings.len()).map(|at| tally.of_firing(at)).sum();
        tally
    }

    fn of_firing(&self, at: usize) -> u64 {
        let (from, (took, back)) = (&self.firings[at], &self.accepted[at]);
        let back = from.back.iter().zip(back);
        let back = back.map(|((_, most), accepted)| *accepted.min(most));
        // One that may put any number has left the criterion unmet before.
        back.fold(from.brings.unwrap_or(0), u64::saturating_add)
            .max(*took)
    }

    /// The filter accepts `token`, which is out.
    fn accept(&mut self, token: TokenId) {
        let Some((at, arcs)) = self.by.get(&token).cloned() else {
            self.out += 1;
            return;
        };
        let before = self.of_firing(at);
        let (took, back) = &mut self.accepted[at];
        *took += 1;
        for arc in arcs {
            back[arc] += 1;
        }
        self.out = self.out - before + self.of_firing(at);
    }
}

// ----- the verdict ---------------------------------------------------------------

/// Whether a net that `value`, a token whose nets `nested` gives, carries declares
/// completion criteria.
pub(crate) fn any_criteria(nested: Option<NestedVtable>, value: &dyn Any) -> bool {
    nested.is_some_and(|nested| {
        let nets = (nested.nets)(value);
        nets.iter().any(|(_, net)| net.kept.completion.is_some())
    })
}

/// The key `completed` of `value`, a token of the place `meta` describes, `at` its
/// place: whether every net it carries that declares criteria meets them, absent
/// where none does.
pub(crate) fn completion_of(meta: &PlaceMeta, value: &dyn Any, at: (PlaceId, TokenId)) -> Verdict {
    if !any_criteria(meta.nested, value) {
        return Verdict::default();
    }
    let nets = meta.nested.map(|nested| (nested.nets)(value));
    let nets = nets.into_iter().flatten();
    let declaring = nets.filter(|(_, net)| net.kept.completion.is_some());
    Verdict::of_all(declaring.map(|(name, net)| net.completion().of_token(at, name)))
}

impl Net {
    /// Whether this net is completed (`rules/nets-inside-nets.md` 25): whether it
    /// meets every completion criterion that it
    /// [declares](crate::NetBuilder::completion_criterion). `None` for a net that
    /// declares none.
    ///
    /// An `at_least` is met by the tokens present, or the amount, alone. An
    /// `at_most` also counts what firings reserved, in flight or between tries took
    /// from the place, which goes back if they fail, and the most that they may
    /// still put there. So while such a firing may undo it, the net is not
    /// completed. A token that a firing only reads is still present, and an enabled
    /// transition changes no count.
    ///
    /// Completion does not last: a change by which a criterion is no longer met
    /// ends it. It stops nothing and refuses nothing. It says nothing of whether the
    /// net is [quiescent](Net::is_quiescent_deep), nor is it asked of the nets
    /// inside, unless the filter of a criterion reads one of their keys. A token that
    /// carries nets says the same of them by its key `completed`, which the filter of
    /// an arc and a query read ([`filter`](crate::filter)).
    ///
    /// False where the filter of a criterion panics and every other criterion is
    /// met. The panic goes no further.
    ///
    /// ```
    /// use petritype::{Lent, NetBuilder, TakeArc};
    ///
    /// let mut b = NetBuilder::new();
    /// let to_deliver = b.place::<u32>("To deliver");
    /// let delivered = b.place::<u32>("Delivered");
    /// b.seed(to_deliver, [1, 2]);
    /// let deliver = b
    ///     .transition(
    ///         "Deliver",
    ///         (TakeArc::new(to_deliver).named("parcel"),),
    ///         (delivered.named("parcel").passing_on("parcel"),),
    ///         |parcel: Lent<u32>| (parcel.pass_on(),),
    ///     )
    ///     .inline()
    ///     .id();
    /// b.completion_criterion(delivered).at_least(2);
    /// b.completion_criterion(to_deliver).at_most(0);
    /// let mut net = b.build()?;
    ///
    /// assert_eq!(net.completed(), Some(false));
    /// while net.fire(deliver).is_ok() {}
    /// assert_eq!(net.completed(), Some(true));
    /// # Ok::<(), petritype::BuildError>(())
    /// ```
    pub fn completed(&self) -> Option<bool> {
        self.kept.completion.as_deref()?;
        let _work = self.begin_need();
        self.completion().value
    }

    /// The completion criteria the net declares, in the order declared; empty for a
    /// net that declares none.
    pub fn completion_criteria(&self) -> &[CompletionCriterion] {
        let completion = self.kept.completion.as_deref();
        completion.map_or(&[], |completion| &completion.criteria)
    }

    /// The same, shared with a copy of the net.
    pub(crate) fn declared_criteria(&self) -> Arc<[CompletionCriterion]> {
        match self.kept.completion.as_deref() {
            Some(completion) => Arc::clone(&completion.criteria),
            None => Arc::new([]),
        }
    }

    /// The verdict of this net, which declares criteria: the kept one, or else each
    /// criterion in the order declared.
    pub(crate) fn completion(&self) -> Verdict {
        if let Some(copied) = &self.copied_completion {
            return Verdict::of(*copied);
        }
        let Some(kept) = self.kept.completion.as_deref() else {
            return Verdict::of(true);
        };
        // A firing that took the token carrying this net, or that lets go of it,
        // changes what is coming here with no change of this net.
        let keeps = self.holder().is_none();
        let holds =
            |(verdict, work): &(Verdict, u64)| !verdict.of_this_work || self.clock.holds(*work);
        let known = kept.kept().verdict.clone().filter(holds);
        let verdict = match known.filter(|_| keeps) {
            Some((verdict, _)) => verdict,
            None => {
                let verdict = self.judge_criteria(false);
                if keeps {
                    kept.kept().verdict = Some((verdict.clone(), self.clock.work()));
                }
                verdict
            }
        };
        if self.kept.check && !verdict.of_this_work {
            let fresh = self.judge_criteria(true);
            assert!(
                fresh.value == verdict.value,
                "the net {:?} kept whether it is completed, and that no longer holds: kept \
                 {:?}, worked out afresh {:?}",
                self.id,
                verdict.value,
                fresh.value,
            );
        }
        verdict
    }

    /// The verdict of the criteria, worked out now, and with `afresh` from nothing
    /// that their filters answered before.
    fn judge_criteria(&self, afresh: bool) -> Verdict {
        let each = self.completion_criteria().iter().enumerate();
        Verdict::of_all(each.map(|(at, criterion)| self.judge_criterion(at, criterion, afresh)))
    }

    /// Whether the criterion at `position`, `criterion`, is met.
    fn judge_criterion(
        &self,
        position: usize,
        criterion: &CompletionCriterion,
        afresh: bool,
    ) -> Verdict {
        let place = criterion.place;
        let Some(slot) = slot_of(&self.places, place) else {
            return Verdict::of(false);
        };
        if let Some(quantity) = &slot.quantity {
            return Verdict::of(quantity.meets(criterion.at_least, criterion.at_most));
        }
        let number = |limit: AnyAmount| match limit {
            AnyAmount::Whole(count) => u64::try_from(count).unwrap_or(0),
            AnyAmount::Real(_) => unreachable!("a place of tokens is counted in whole numbers"),
        };
        let least = criterion.at_least.map_or(0, number);
        let most = criterion.at_most.map(number);
        let present = slot.tokens.len() as u64;
        if present < least {
            return Verdict::of(false);
        }
        let Some(most) = most else {
            let Some(filter) = &criterion.filter else {
                return Verdict::of(true);
            };
            let mut asking = Showing::new(self, (position, place, slot), filter, afresh);
            let mut left = present;
            for at in 0..slot.tokens.len() {
                if asking.sure >= least {
                    break;
                }
                if asking.sure + asking.doubtful + left < least {
                    return asking.verdict(false, false);
                }
                asking.show_present(at);
                left -= 1;
            }
            let (met, may_be) = (asking.sure >= least, asking.sure + asking.doubtful >= least);
            return asking.verdict(met, may_be);
        };
        let under_way = self.under_way_at(place);
        let Some(coming) = under_way.coming() else {
            return Verdict::of(false);
        };
        let all = (present + slot.taken.len() as u64).saturating_add(coming);
        // The filter accepts no more tokens than there can be.
        let few = all <= most;
        let Some(filter) = criterion.filter.as_ref().filter(|_| least > 0 || !few) else {
            return Verdict::of(few);
        };
        let Some(unseen) = under_way.unseen().filter(|unseen| *unseen <= most) else {
            return Verdict::of(false);
        };
        let mut asking = Showing::new(self, (position, place, slot), filter, afresh);
        let mut left = present;
        for at in 0..slot.tokens.len() {
            let enough = asking.sure + asking.doubtful + left >= least;
            if !enough || (!few && asking.sure.saturating_add(unseen) > most) {
                return asking.verdict(false, false);
            }
            asking.show_present(at);
            left -= 1;
        }
        // Counted twice: without the tokens in doubt, and with them.
        let (sure, doubtful) = (asking.sure, asking.doubtful);
        let reached = under_way.reached.map_or(0, |(most, _)| most);
        let mut at_best = Tally::new(&under_way.firings);
        let mut at_worst = Tally::new(&under_way.firings);
        for taken in &slot.taken {
            if !few && (sure + reached).saturating_add(at_best.out) > most {
                break;
            }
            let answer = asking.show_out(taken);
            if answer != Some(false) {
                at_worst.accept(taken.token);
            }
            if answer == Some(true) {
                at_best.accept(taken.token);
            }
        }
        let best = (sure + reached).saturating_add(at_best.out);
        let worst = (sure + doubtful + reached).saturating_add(at_worst.out);
        // Of the tokens present that are in doubt, `at_least` needs so many.
        let needed = least.saturating_sub(sure);
        let met = needed == 0 && (few || worst <= most);
        let may_be = needed <= doubtful && (few || best.saturating_add(needed) <= most);
        asking.verdict(met, may_be)
    }

    /// What the firings under way have of `place`, a place of this net's own or one
    /// it has for a port, whose own net's firings are among them.
    fn under_way_at(&self, place: PlaceId) -> UnderWay {
        let (holder, port) = self.holder_of(place);
        let mut firings: Vec<FromFiring> = holder.firings_at(port).collect();
        if std::ptr::eq(holder, self) {
            if let Some(kept) = self.kept.completion.as_deref() {
                let kept = kept.kept();
                let here = kept.from_around.iter().filter(|(_, at, _)| *at == place);
                firings.extend(here.map(|(_, _, from)| from.clone()));
            }
        } else {
            firings.extend(self.firings_at(place));
        }
        // A reach names a place of the net's own, never a port of a subnet.
        let reached = if self.places[place.0 as usize].meta.window.is_some() {
            Some((0, 0))
        } else {
            self.reached_from_around(&self.places[place.0 as usize].meta.name)
        };
        UnderWay { firings, reached }
    }

    /// What each firing of this net's own that is under way has of `place`.
    fn firings_at(&self, place: PlaceId) -> impl Iterator<Item = FromFiring> + '_ {
        self.transitions.iter().flat_map(move |slot| {
            let flights = slot.flights.iter();
            flights.filter_map(move |flight| FromFiring::of(slot, flight, place))
        })
    }

    /// The most that the firing which took the token carrying this net may put at
    /// the place called `name`, and the least that it removes there; `None` for any
    /// number.
    fn reached_from_around(&self, name: &str) -> Option<(u64, u64)> {
        let held = self.held_by_arc();
        let entry = held.and_then(|(hold, arc)| hold.may_put(arc, name));
        entry.map_or(Some((0, 0)), |(most, removes)| {
            Some((u64::from(most?), removes.into()))
        })
    }

    /// Tells the subnets whose criteria name a port what the firing `firing` of
    /// `transition`, under way from now on, has there.
    pub(crate) fn tell_subnets(&mut self, transition: TransitionId, firing: FiringId) {
        let slot = &self.transitions[transition.0 as usize];
        if !slot.tells_subnets {
            return;
        }
        let Some(flight) = slot.flight(firing) else {
            return;
        };
        let mut told = Vec::new();
        for (index, place) in self.places.iter().enumerate() {
            let Some(window) = place.meta.window else {
                continue;
            };
            let at = PlaceId(index as u32);
            told.extend(FromFiring::of(slot, flight, at).map(|from| (window, from)));
        }
        for (window, from) in told {
            if let Some(mut kept) = self.subnet_completion(window.subnet) {
                kept.changed();
                kept.from_around.push((firing, window.port, from));
            }
        }
    }

    /// Tells the same subnets that the firing has ended, or that its try has.
    pub(crate) fn tell_subnets_of_the_end(&mut self, transition: TransitionId, firing: FiringId) {
        if !self.transitions[transition.0 as usize].tells_subnets {
            return;
        }
        for index in 0..self.places.len() {
            let place = PlaceId(index as u32);
            if let Some(mut kept) = self.subnet_completion(place) {
                kept.changed();
                kept.from_around.retain(|(by, _, _)| *by != firing);
            }
        }
    }

    /// What the subnet at `place`, if one is there, keeps of its criteria.
    fn subnet_completion(&self, place: PlaceId) -> Option<MutexGuard<'_, KeptCompletion>> {
        let completion = self.subnet(place)?.kept.completion.as_deref()?;
        Some(completion.kept())
    }

    /// The criterion at `place` as what could not be judged, with `error`.
    fn criterion_not_judged(&self, place: PlaceId, error: Panicked) -> NotJudged {
        let meta = &self.places[place.0 as usize].meta;
        let subnet = meta.window.map(|window| self.place_name(window.subnet));
        NotJudged {
            path: Vec::new(),
            net: self.id,
            what: Unjudged::Criterion {
                place,
                name: meta.name.clone(),
                subnet,
            },
            error,
        }
    }
}

/// The filter of one criterion as the tokens of its place are shown to it.
struct Showing<'n> {
    net: &'n Net,
    /// The net that holds the tokens: for a port the subnet.
    holder: &'n Net,
    position: usize,
    place: PlaceId,
    slot: &'n PlaceSlot,
    resolved: Resolved<'n>,
    afresh: bool,
    works: Option<std::ops::RangeInclusive<u64>>,
    /// How many of the tokens present it accepts, and of how many a failure leaves
    /// that in doubt.
    sure: u64,
    doubtful: u64,
    of_this_work: bool,
    failure: Option<NotJudged>,
}

impl<'n> Showing<'n> {
    fn new(
        net: &'n Net,
        (position, place, slot): (usize, PlaceId, &'n PlaceSlot),
        filter: &'n Filter,
        afresh: bool,
    ) -> Showing<'n> {
        Showing {
            net,
            holder: net.holder_of(place).0,
            position,
            place,
            slot,
            resolved: resolve(Some(filter), &net.params, slot.meta.nested.is_some()),
            afresh,
            works: net.clock.works_under_way().filter(|_| !afresh),
            sure: 0,
            doubtful: 0,
            of_this_work: false,
            failure: None,
        }
    }

    /// Shows it the token at `at` of the tokens present.
    fn show_present(&mut self, at: usize) {
        let (token, value) = &self.slot.tokens[at];
        let keys = || crate::keys::keys_at(self.slot, at);
        match self.show(*token, &**value, keys, true) {
            Some(true) => self.sure += 1,
            Some(false) => {}
            None => self.doubtful += 1,
        }
    }

    /// Shows it a token that is out.
    fn show_out(&mut self, taken: &crate::place::Taken) -> Option<bool> {
        let meta = &self.slot.meta;
        let keys = || {
            let keys = meta.keys.as_ref().zip(taken.read_keys(meta));
            keys.map_or_else(Keys::default, |(keys, values)| keys.keys_of(values))
        };
        self.show(taken.token, &*taken.value, keys, false)
    }

    /// Whether it accepts the token, `None` where that is in doubt: what it answered
    /// before, while that holds, or what it answers now. `rests` says whether the
    /// token is in the place, so that a way leads down into its nets.
    fn show(
        &mut self,
        token: TokenId,
        value: &dyn Any,
        keys: impl FnOnce() -> Keys,
        rests: bool,
    ) -> Option<bool> {
        let kept = self.net.kept.completion.as_deref().filter(|_| !self.afresh);
        let known = kept.and_then(|kept| {
            let answered = kept.kept().each[self.position].2.get(&token).cloned();
            answered.filter(|answered| answered.work.is_none_or(|work| self.net.clock.holds(work)))
        });
        let answered = known.unwrap_or_else(|| {
            let answered = self.ask(token, value, &keys(), rests);
            if let Some(kept) = kept {
                let answers = &mut kept.kept().each[self.position].2;
                answers.insert(token, answered.clone());
            }
            answered
        });
        self.of_this_work |= answered.work.is_some();
        let sure = answered.failure.is_none();
        if let Some(failure) = answered.failure {
            self.failure.get_or_insert(failure);
        }
        sure.then_some(answered.accepts)
    }

    /// [`show`](Showing::show), by asking.
    ///
    /// Where a key of the library's that the filter reads is false for a function
    /// that failed, the filter is judged with that key true as well: only where that
    /// changes what it says does the answer rest on the failure.
    fn ask(&self, token: TokenId, value: &dyn Any, keys: &Keys, rests: bool) -> Answered {
        let (meta, port) = (&self.slot.meta, self.net.holder_of(self.place).1);
        // What each part of the filter was told, once however often it is judged.
        let mut said: Vec<(FunctionId, bool)> = Vec::new();
        let mut read: Vec<(NetKey, Takes, Verdict)> = Vec::new();
        let mut accepts = |doubted: bool| {
            catch_unwind(AssertUnwindSafe(|| {
                self.resolved.accepts_by(
                    keys,
                    &mut Asked {
                        function: &mut |function| {
                            let id = function.id();
                            if let Some((_, said)) = said.iter().find(|(of, _)| *of == id) {
                                return *said;
                            }
                            let answers = &self.holder.kept.filter_answers;
                            let mut asking = Asking::new(id, answers, self.works.as_ref());
                            let accepts = asking.accepts(token, || function.accepts(value));
                            said.push((id, accepts));
                            accepts
                        },
                        net_key: &mut |key, takes| {
                            let known = read
                                .iter()
                                .position(|(of, taken, _)| (*of, *taken) == (key, takes));
                            let at = known.unwrap_or_else(|| {
                                let verdict = key.read(meta, value, (port, token), takes);
                                read.push((key, takes, verdict));
                                read.len() - 1
                            });
                            let verdict = &read[at].2;
                            let doubted = doubted && verdict.failure.is_some();
                            takes.takes(if doubted { Some(true) } else { verdict.value })
                        },
                    },
                )
            }))
        };
        let work = Some(self.net.clock.work());
        let found = match accepts(false) {
            Ok(found) => found,
            Err(payload) => {
                let error = crate::kept::panicked(payload);
                return Answered {
                    accepts: false,
                    work,
                    failure: Some(self.net.criterion_not_judged(self.place, error)),
                };
            }
        };
        // A failure as it is judged again is hidden by the first.
        let otherwise = accepts(true).ok() != Some(found);
        let of_this_work = read.iter().any(|(_, _, verdict)| verdict.of_this_work);
        let failure = read.into_iter().find_map(|(_, _, verdict)| verdict.failure);
        let failure = failure.filter(|_| otherwise).map(|mut failure| {
            if !rests {
                return self.net.criterion_not_judged(self.place, failure.error);
            }
            if let Some(window) = self.net.places[self.place.0 as usize].meta.window {
                let place = window.subnet;
                failure.path.insert(0, PathStep::Subnet { place });
            }
            failure
        });
        Answered {
            accepts: found,
            work: work.filter(|_| of_this_work),
            failure,
        }
    }

    /// The verdict of a criterion that is `met` whatever the calls that failed would
    /// have answered, or else `may_be`, had they answered so.
    fn verdict(self, met: bool, may_be: bool) -> Verdict {
        let in_doubt = !met && may_be;
        Verdict {
            value: Some(met),
            of_this_work: self.of_this_work || in_doubt,
            failure: self.failure.filter(|_| in_doubt),
        }
    }
}
