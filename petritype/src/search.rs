//! The search for a binding: the tokens one firing of a transition takes,
//! reads or changes (the literature's binding).
//!
//! A transition is enabled exactly when a binding exists: a choice of
//! tokens for every input arc that the arcs' filters and the guard accept.
//! The inhibitor arcs are checked first and hand nothing. Then the arcs are
//! tried in declaration order, each arc's candidates oldest first, and the
//! first whole choice that passes is the binding, so that runs repeat:
//!
//! - an arc of one token: the tokens its filter accepts, oldest first;
//! - an arc with a weight n: its sets of n such tokens in order of age,
//!   the n oldest first, then the next set in lexicographic order of
//!   arrival;
//! - an arc of all: one candidate, every token its filter keeps (or what
//!   its filter over all returns) of those the other arcs on its place
//!   leave, which must meet its least; one that takes, the oldest of them,
//!   up to its own most ([`arc_limits`](crate::arc_limits)) and to what a
//!   place's limits let it take ([`limits`](crate::limits)).
//!
//! A transition with a place's limit to look at
//! ([`TransitionSlot::limited`]) has a binding only where every place an
//! arc of a number takes from keeps its minimum, checked before any arc
//! chooses or a function is asked (beside a binding function, where no arc
//! of all and none it decides takes there too), and where every place with
//! a capacity it produces into has room for its arcs' mosts. That depends
//! on which tokens are chosen only where an arc of all takes from such a
//! place, more or fewer by what the arcs beside it chose: it is judged
//! there as that arc chooses, and everywhere once a whole choice is found.
//! An arc whose reach declares a most passes over a token whose nets have
//! not the room for it, as over one its filter refuses; an arc of every
//! token that such a most follows chooses after the arc that reaches, and
//! takes no more than the room in the nets of the token it chose, and the
//! least that entry removes. Limits looked at or not, an arc whose reach
//! removes passes over a token whose nets hold too few tokens the
//! transition function may remove there, as over one its filter refuses.
//!
//! Arcs that share a place never choose one token twice: a token an earlier
//! arc chose is not a candidate for a later one, and when a later arc finds
//! none the search goes back and tries the earlier arc's next candidate.
//! An arc of all beside other arcs on its place chooses after them, a reset
//! arc before a survey arc, whatever the order declared. Of a `same_key`,
//! the arc declared later is looked up through the key index by the value
//! of the earlier arc's token, past the tokens other arcs chose. There is
//! no cap on the search.
//!
//! What a designer's guard names decides when it is asked, and the binding
//! found is the one a search of every whole choice would find first: a
//! guard that names parameters alone is asked once, before any arc chooses;
//! any other is asked as soon as the last arc it names has chosen. Arcs
//! that no shared place, no `same_key`, no one guard and no reach that puts
//! as many as another takes tie together choose apart, and an arc tied to
//! none, with no guard asking of it, takes its first candidate, through the
//! index where it can be asked.
//!
//! Busy tokens ([`Busy`]) are passed over, as if they were not in their
//! place, and a reset arc waits while one of the tokens it would take is
//! busy, judged once the arcs beside it on its place chose. Only when the search asks whether the transition can launch now
//! is anything busy: a token being read, for an arc that takes, so that a
//! taker passes over it for the oldest free token; a token whose nets
//! have a firing in flight, for an arc that takes or reads; and one whose
//! nets have a firing reserved, for an arc that takes and does not pass on
//! every token it takes. For whether the transition is enabled every token
//! is in its place.
//!
//! The check whether a transition can launch and the launch itself both
//! ask [`search_setting_aside`] the same question of the same marking, so
//! a launch fires the binding the check found.
//!
//! The enabling degree asks it again and again ([`search_setting_aside`]),
//! each time with the tokens the bindings found before it would take set
//! aside, as if already taken, and those they would read in use to an arc
//! that takes: what further launches would find.
//!
//! A transition that fires in batches ([`TransitionSlot::batch`]) asks it
//! again and again for one firing: each time with the tokens the times
//! before it take set aside and the room they need reserved, its read arcs
//! held to the tokens the first time read, a survey arc beside an arc that
//! takes reading what each time leaves, and its inhibitor arcs judged by
//! the first time alone, until it finds none or reaches its most. The
//! firing's binding is every time's together ([`batch_binding`]), and it
//! has one only where its least fit.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::RangeInclusive;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

use crate::amount_arcs::{Amounts, AmountsFit, AnyAmountArc, CountedAmounts, Moves, Moving};
use crate::arc::{ArcKind, Count};
use crate::aside::{Aside, Marked, Marks, Walk};
use crate::binding_function::GivenFor;
use crate::deep::Busy;
use crate::filter::{
    Asked, Filter, FilterFunction, FilterOverAll, FunctionId, Resolved, in_flight_inside, resolve,
};
use crate::filter_answers::{Asking, FilterAnswers};
use crate::guard::AskedInput;
use crate::ids::{PlaceId, TokenId};
use crate::index::{KeyIndex, matching};
use crate::keys::{KeyValue, key_at, keys_at};
use crate::net::{Net, arc_meta, arc_slot};
use crate::net_keys::{NetKey, Takes, Verdict};
use crate::param::{ParamSlot, param_slot};
use crate::place::PlaceSlot;
use crate::quantity_place::AnyAmount;
use crate::sealed::{Answered, BindingInput, GuardInput};
use crate::shared_answers::{Given, GivenPart, Part};
use crate::transition::{Batch, TransitionSlot};

/// What one input arc chose, by position in its place's queue (its port's,
/// for a window) as the marking stands before anything moves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Chosen {
    /// An inhibitor arc, which chooses nothing.
    Nothing,
    /// One token.
    One(usize, TokenId),
    /// A list of tokens, oldest first: an arc with a weight, or of all.
    Many(Vec<(usize, TokenId)>),
}

impl Chosen {
    /// The positions chosen, oldest first.
    pub(crate) fn positions(&self) -> Vec<usize> {
        match self {
            Chosen::Nothing => Vec::new(),
            Chosen::One(at, _) => vec![*at],
            Chosen::Many(list) => list.iter().map(|&(at, _)| at).collect(),
        }
    }

    fn holds(&self, position: usize) -> bool {
        match self {
            Chosen::Nothing => false,
            Chosen::One(at, _) => *at == position,
            Chosen::Many(list) => list.iter().any(|&(at, _)| at == position),
        }
    }
}

/// A binding: what each input arc chose, in arc order, an inhibitor arc's
/// [`Chosen::Nothing`] included, and what the firing moves at quantitative
/// places.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Found {
    chosen: Vec<Chosen>,
    /// What it does at quantitative places, where its transition's binding
    /// function gives an amount or a batch firing does the transition several
    /// times; `None` for any other, whose every firing does what its arcs declare.
    pub(crate) moves: Option<Moves>,
    /// How many times the firing does its transition: 1 for one that does not
    /// fire in batches.
    pub(crate) times: u64,
}

impl FromIterator<Chosen> for Found {
    fn from_iter<I: IntoIterator<Item = Chosen>>(chosen: I) -> Found {
        Found {
            chosen: chosen.into_iter().collect(),
            moves: None,
            times: 1,
        }
    }
}

impl std::ops::Deref for Found {
    type Target = Vec<Chosen>;

    fn deref(&self) -> &Vec<Chosen> {
        &self.chosen
    }
}

impl std::ops::DerefMut for Found {
    fn deref_mut(&mut self) -> &mut Vec<Chosen> {
        &mut self.chosen
    }
}

impl<'f> IntoIterator for &'f Found {
    type Item = &'f Chosen;
    type IntoIter = std::slice::Iter<'f, Chosen>;

    fn into_iter(self) -> Self::IntoIter {
        self.chosen.iter()
    }
}

/// One `same_key` as the search uses it, its arcs found by name when the
/// net was built: the later arc `arc` is looked up by the value the earlier
/// arc `from` has for `from_key`, which its own `key` must equal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Pin {
    /// The later arc of the pair, by its index among the input arcs.
    pub(crate) arc: usize,
    /// Its key.
    pub(crate) key: String,
    /// The earlier arc.
    pub(crate) from: usize,
    /// Its key.
    pub(crate) from_key: String,
}

/// What a transition's filters, filters over all and guards answered as
/// one working-out of it went, by what each was handed: every search of
/// the working-out reads them and asks only what no search before it
/// asked, so that each is asked once of the same tokens and its one answer
/// stands. They belong to the answer they were noted for
/// ([`Answer`](crate::kept::Answer)) and go with it: an answer is dropped
/// at any change that could change what they say. What another transition's
/// working-out, or an earlier one, asked of a filter in the same piece of
/// work is read beside them ([`filter_answers`](crate::filter_answers)),
/// and so is what was asked of a guard or a binding function
/// ([`shared_answers`](crate::shared_answers)).
#[derive(Debug, Clone, Default)]
pub(crate) struct Notes {
    /// Whether every function is asked, whatever it answered in the piece
    /// of work: for an answer worked out to check the one kept.
    afresh: bool,
    /// Per input arc, per position in its place (its port's, for a
    /// window): what its filter said of the token there.
    filtered: Vec<Vec<Option<bool>>>,
    /// Per input arc, the first position in its place of a token its filter
    /// refused for a firing in flight in a net the token carries alone
    /// ([`Filter::nothing_in_flight_inside`]).
    inside: Vec<Option<usize>>,
    /// Per input arc, the positions in its place of the tokens its filter
    /// refused, or, for an inhibitor arc, counts, for one of the library's keys,
    /// which key that is and why: the first of each reason.
    for_a_key: Vec<BTreeMap<(ForAKey, usize), NetKey>>,
    /// Whether a filter read a key of the library's that holds for the piece of
    /// work under way alone
    /// ([`Verdict::of_this_work`](crate::net_keys::Verdict)): then so
    /// do these.
    pub(crate) of_this_work: bool,
    /// Where one designer's filter stands twice among those of the arcs on
    /// one place ([`TransitionSlot::repeats_a_filter`]), what each said, by
    /// its place and the token's position there.
    of_one: HashMap<(FunctionId, PlaceId, usize), bool>,
    /// What each filter over all chose, by its place and the positions of
    /// the tokens it was handed: the positions chosen.
    chose: HashMap<(FunctionId, PlaceId, Vec<usize>), Vec<usize>>,
    /// What each guard said, by its index among the transition's guards
    /// and the positions each arc it names chose, each arc's after their
    /// count, and then the figures of each amount it names.
    said: HashMap<(usize, Vec<u64>), bool>,
    /// What the binding function answered, by what it was handed: the
    /// positions each arc it names chose or is handed as candidates, each
    /// after their count, and the figures of each level ([`Search::answered`]).
    bound: HashMap<Vec<u64>, Option<Bound>>,
    /// How many tokens its searches looked at, and passed over, one by one:
    /// what the tests count.
    #[cfg(test)]
    looks: u64,
}

/// What a binding function answered, judged on its own: the positions of the
/// tokens each arc it gives takes, in the order of its gives, and each amount
/// its transition's arcs name, in their order ([`Amounts::named`]).
///
/// [`Amounts::named`]: crate::amount_arcs::Amounts::named
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Bound {
    tokens: Vec<Vec<usize>>,
    amounts: Vec<AnyAmount>,
}

/// What the arcs a binding function decides take, each by its index with the
/// positions of its tokens, and the amounts it gives, as [`Bound`] has them.
type Decided = (Vec<(usize, Vec<usize>)>, Vec<AnyAmount>);

impl Notes {
    /// These, for an answer worked out to check the one kept: a function is
    /// asked wherever they do not hold what it says.
    pub(crate) fn afresh(mut self) -> Notes {
        self.afresh = true;
        self
    }

    /// Whether they say nothing: no filter, filter over all or guard was
    /// asked.
    pub(crate) fn is_empty(&self) -> bool {
        self.filtered.is_empty()
            && self.of_one.is_empty()
            && self.chose.is_empty()
            && self.said.is_empty()
            && self.bound.is_empty()
    }
}

/// Whether a firing of `transition` that takes the tokens `chosen`, by input arc,
/// and moves the `amounts`, fixed or given, would move nothing, and so is no
/// binding: it takes no token, no output arc carries tokens or leaves its amount
/// to the transition function, and each amount it moves is nothing at its place.
pub(crate) fn moves_nothing<'c>(
    places: &[PlaceSlot],
    transition: &TransitionSlot,
    chosen: impl IntoIterator<Item = Option<&'c Chosen>>,
    amounts: Moving<'_>,
) -> bool {
    let takes_a_token = chosen
        .into_iter()
        .zip(&transition.inputs)
        .any(|(chosen, (_, kind))| {
            kind.consumes() && chosen.is_some_and(|it| crate::limits::chosen_count(it) > 0)
        });
    let left = transition
        .amounts
        .as_deref()
        .is_some_and(Amounts::leaves_any);
    !takes_a_token && !left && transition.outputs.is_empty() && amounts.moves_nothing(places)
}

/// Notes in `noted`, per input arc, that the token at `at` was refused by the
/// arc at `arc`, if none before it was.
fn note_first(noted: &mut Vec<Option<usize>>, arc: usize, at: usize) {
    if noted.len() <= arc {
        noted.resize(arc + 1, None);
    }
    let first = noted[arc].get_or_insert(at);
    *first = at.min(*first);
}

/// Why a key of the library's is one that a filter refuses a token for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ForAKey {
    /// It is false because a designer's function failed in a net the token
    /// carries.
    NotJudged,
    /// It is absent, the nets the token carries declaring no completion criteria.
    Absent,
}

/// The first token on account of which `transition` has no binding, as the
/// searches `notes` keep asked the filters of its input arcs, for one of the
/// library's keys, and `why`: the arc, the first in the order declared, the token's
/// position in the arc's place, and the key. It is one that the filter refused for
/// that, where the arc is short of tokens ([`Search::short_for_a_key`]), or one that
/// an inhibitor arc counts for that, where the arc would be met without such tokens
/// ([`Search::closed_for_a_key`]). The filter is asked of the tokens that no
/// search came to, until that is known.
pub(crate) fn held_back_for_a_key(
    net: &Net,
    transition: &TransitionSlot,
    notes: &RefCell<Notes>,
    why: ForAKey,
) -> Option<(usize, usize, NetKey)> {
    let aside = Aside::default();
    let search = Search::new(net, transition, Busy::enabling(), &aside, false, notes);
    let mut inputs = transition.inputs.iter().enumerate();
    inputs.find_map(|(arc, (_, kind))| {
        let found = notes.borrow().for_a_key.get(arc)?.clone();
        let there: BTreeSet<usize> = found
            .keys()
            .filter(|(for_it, _)| *for_it == why)
            .map(|(_, at)| *at)
            .collect();
        let at = if kind.inhibits() {
            search.closed_for_a_key(arc, &there, why)
        } else {
            search.short_for_a_key(arc, &there)
        };
        at.map(|at| (arc, at, found[&(why, at)]))
    })
}

/// How many tokens an inhibitor arc of `kind` finds where it holds its
/// transition back.
fn closes_at(kind: ArcKind) -> usize {
    match kind.count {
        Count::One => 1,
        Count::Number(count) => count as usize,
        Count::All { at_least, .. } => at_least as usize,
    }
}

/// How many tokens the input arc at `arc` of `transition` needs for the least
/// that a firing does: of a batch firing, those of its least times, but where
/// the arc reads, which reads the same tokens each time.
fn tokens_needed(transition: &TransitionSlot, arc: usize) -> usize {
    let (_, kind) = transition.inputs[arc];
    match (kind.count, transition.batch) {
        (Count::Number(count), Some(batch)) if kind.consumes() => {
            let times = usize::try_from(batch.at_least).unwrap_or(usize::MAX);
            (count as usize).saturating_mul(times)
        }
        (Count::Number(count), _) => count as usize,
        (Count::One, _) => 1,
        (Count::All { at_least, .. }, _) => at_least as usize,
    }
}

/// The position of the token whose work inside the input arc at `arc` of
/// `transition` waits for, as the searches `notes` keep asked its filter, which
/// accepts only a token with nothing in flight inside: the first refused for
/// that alone, where it has accepted none. Where no search came to the arc, a
/// filter that asks no designer's function is asked now, up to the first
/// token it accepts; one that does tells nothing.
pub(crate) fn waits_inside(
    net: &Net,
    transition: &TransitionSlot,
    arc: usize,
    notes: &RefCell<Notes>,
) -> Option<usize> {
    let asked = |notes: &Notes| {
        let said = notes.filtered.get(arc);
        said.is_some_and(|said| said.iter().any(Option::is_some))
    };
    if !asked(&notes.borrow()) {
        if !transition.filters[arc].as_ref()?.is_standard() {
            return None;
        }
        let aside = Aside::default();
        let search = Search::new(net, transition, Busy::enabling(), &aside, false, notes);
        let (place, _) = transition.inputs[arc];
        search.tokens(arc, place, search.plain(arc)).next();
    }
    let notes = notes.borrow();
    let accepted = notes.filtered.get(arc)?.contains(&Some(true));
    notes.inside.get(arc).copied()?.filter(|_| !accepted)
}

/// [`search_setting_aside`] with nothing set aside and no place's limits
/// looked at: whether a shortage of tokens alone holds the transition
/// back.
///
/// For a transition that fires in batches, a batch firing of its least
/// times, none fewer.
pub(crate) fn search_without_limits(
    net: &Net,
    transition: &TransitionSlot,
    busy: Busy,
    notes: &RefCell<Notes>,
) -> Option<Found> {
    match transition.batch {
        None => Search::new(net, transition, busy, &Aside::default(), false, notes).run(),
        Some(batch) => {
            let amounts = transition.amounts.as_deref();
            if amounts.is_some_and(|amounts| !amounts.least_is_met(&net.places, batch)) {
                return None;
            }
            let (asked, within) = ((net, transition, busy), (false, batch.at_least));
            batch_binding(asked, &mut Aside::default(), within, notes)
                .filter(|found| found.times >= batch.at_least)
        }
    }
}

/// The binding the transition fires with, or `None` when it has none (see
/// the module docs), with what `aside` sets aside passed over: the binding
/// a launch would find once the firings that chose those tokens had taken
/// them, reserved that room and read those tokens, or, with nothing set
/// aside, the binding it fires with now. An inhibitor arc does not count
/// the tokens taken either.
///
/// Nothing here is asked about the switch or a firing in flight: the
/// caller asks those first.
///
/// For a transition that fires in batches, the binding of a batch firing,
/// every time's together ([`batch_binding`]), where its least fit; the
/// tokens its times take are then left set aside, as whoever counts batch
/// firings sets them aside next.
pub(crate) fn search_setting_aside(
    net: &Net,
    transition: &TransitionSlot,
    busy: Busy,
    aside: &mut Aside,
    notes: &RefCell<Notes>,
) -> Option<Found> {
    match transition.batch {
        None => Search::new(net, transition, busy, aside, true, notes).run(),
        Some(batch) => {
            let asked = (net, transition, busy);
            let Some(amounts) = transition.amounts.as_deref() else {
                return batch_binding(asked, aside, (true, batch.most()), notes)
                    .filter(|found| found.times >= batch.at_least);
            };
            batch_of_amounts(asked, amounts, batch, aside, notes)
        }
    }
}

/// [`search_setting_aside`] for a transition that fires in batches and moves
/// `amounts`. How often its amounts fit is worked out first, from what stands at
/// their places ([`Amounts::most_times`]), and is then the most: no search is
/// made for it. Each amount is multiplied by the times found, once.
///
/// [`Amounts::most_times`]: crate::amount_arcs::Amounts::most_times
fn batch_of_amounts(
    asked: (&Net, &TransitionSlot, Busy),
    amounts: &Amounts,
    batch: Batch,
    aside: &mut Aside,
    notes: &RefCell<Notes>,
) -> Option<Found> {
    let (net, _, busy) = asked;
    let waits = !busy.passes_over_reads();
    let fit = |aside: &Aside, limit| {
        let counted = aside.amounts();
        amounts.most_times(&net.places, counted, waits, (limit, batch.at_least))
    };
    let most = fit(aside, batch.most());
    if most == 0 {
        return None;
    }
    // Where tokens allow fewer times than the amounts, fewer still may be what
    // fits at a place where rounding lets more fit and not so many.
    let before = amounts.rounds().then(|| aside.before_a_batch());
    let mut found = batch_binding(asked, aside, (true, most), notes)?;
    if let Some(before) = before
        && found.times < most
    {
        let times = fit(aside, found.times);
        if times < found.times {
            aside.put_back(before);
            if times == 0 {
                return None;
            }
            // The same tokens as before, up to those of the last time that fits.
            found = batch_binding(asked, aside, (true, times), notes)?;
        }
    }
    if found.times < batch.at_least {
        return None;
    }
    if found.times > 1 {
        found.moves = Some(amounts.of_times(found.times));
    }
    Some(found)
}

/// How many tokens the arc of every token at `arc` of `transition`, a
/// transition of `net`, would take beside what the others chose in `found`,
/// were it held to no limit: those its filter accepts, whose nets have what
/// its reach needs, that no other arc on its place chose. A stage of the
/// launch, which asks nothing `notes` hold.
pub(crate) fn accepted_beside(
    net: &Net,
    transition: &TransitionSlot,
    arc: usize,
    found: &Found,
    notes: &RefCell<Notes>,
) -> usize {
    let aside = Aside::default();
    let search = Search::new(net, transition, Busy::enabling(), &aside, true, notes);
    let (place, _) = transition.inputs[arc];
    let mut others: Vec<usize> = transition
        .inputs
        .iter()
        .zip(found)
        .enumerate()
        .filter(|&(other, ((on, _), _))| other != arc && *on == place)
        .flat_map(|(_, (_, chosen))| chosen.positions())
        .collect();
    others.sort_unstable();
    let slot = arc_slot(&net.places, place);
    search
        .free_matches(arc, place, None, &others, usize::MAX)
        .into_iter()
        .filter(|&(at, _)| slot.is_none_or(|slot| search.fits(arc, slot, at)))
        .count()
}

/// The binding of a batch firing of `transition`, a transition of `net`, with
/// its times: the search made again and again, for
/// a later time held to the first time's binding: each time with the tokens the
/// times before it take set aside and, where `limits`, the room they need
/// reserved, beside what `aside` sets aside already, up to `most` times;
/// the tokens stay set aside in it, the room does not. Where no arc takes a
/// token every time is a binding as the first is, and no search is made after
/// it: the times are `most`, or as many as the places it puts tokens into have
/// room for. What it does at quantitative places the caller judges and adds.
/// Each arc that takes a number takes the tokens of every time, the first
/// time's first; a read arc reads the first time's tokens, which every
/// later time is held to; a survey arc beside an arc that takes reads what
/// the last time leaves, listed by `rest` where no search listed it
/// ([`listed_last`]), and one alone the first time's; an inhibitor arc is
/// judged by the first time alone. `None` where not even one time fits. In a
/// count of batch firings, whose first is found already, a survey's tokens
/// are left out.
fn batch_binding(
    (net, transition, busy): (&Net, &TransitionSlot, Busy),
    aside: &mut Aside,
    (limits, most): (bool, u64),
    notes: &RefCell<Notes>,
) -> Option<Found> {
    let places = &net.places[..];
    let search = |aside: &Aside, first: Option<&Found>| {
        let search = Search::new(net, transition, busy, aside, limits, notes);
        search.held_to(first).run()
    };
    let one_of_several = aside.is_counting();
    let mut first = search(aside, None)?;
    if !transition.inputs.iter().any(|(_, kind)| kind.consumes()) {
        first.times = if limits && transition.limited {
            crate::limits::times_with_room(places, transition, aside.reserved(), most)
        } else {
            most
        };
        return Some(first);
    }
    let reserved = aside.reserved().to_vec();
    aside.counting();
    let mut whole = first.clone();
    let mut last = first.clone();
    let mut times = 1;
    while times < most {
        for (&(place, kind), chosen) in transition.inputs.iter().zip(&last) {
            if kind.consumes() {
                for at in chosen.positions() {
                    aside.taken.mark(place, at);
                }
            }
        }
        if limits && transition.limited {
            let counts: Vec<u32> = last.iter().map(crate::limits::chosen_count).collect();
            match crate::limits::reservation(places, transition, &counts, aside.reserved(), 1) {
                Ok(reserving) => aside.reserve(&reserving),
                Err(_) => break,
            }
        }
        let Some(next) = search(aside, Some(&first)) else {
            break;
        };
        for ((&(_, kind), into), chosen) in
            transition.inputs.iter().zip(whole.iter_mut()).zip(&next)
        {
            if kind.consumes() {
                let mut list = match std::mem::replace(into, Chosen::Nothing) {
                    Chosen::One(at, token) => vec![(at, token)],
                    Chosen::Many(list) => list,
                    Chosen::Nothing => Vec::new(),
                };
                match chosen {
                    Chosen::One(at, token) => list.push((*at, *token)),
                    Chosen::Many(more) => list.extend_from_slice(more),
                    Chosen::Nothing => {}
                }
                *into = Chosen::Many(list);
            }
        }
        last = next;
        times += 1;
    }
    aside.restore(reserved);
    // A survey arc beside an arc that takes reads what every time left.
    for (arc, chosen) in whole.iter_mut().enumerate() {
        if reads_the_rest_of_a_batch(transition, arc) {
            *chosen = if times > 1 && !one_of_several && listed_last(transition, arc) {
                Search::new(net, transition, busy, aside, limits, notes).left_by(arc, &last)
            } else {
                last[arc].clone()
            };
        }
    }
    // An arc that takes a list hands it whatever the times: one of a list
    // of 1 too.
    for ((_, kind), chosen) in transition.inputs.iter().zip(whole.iter_mut()) {
        if kind.consumes()
            && let Chosen::One(at, token) = *chosen
        {
            *chosen = Chosen::Many(vec![(at, token)]);
        }
    }
    whole.times = times;
    Some(whole)
}

/// Whether the arc at `arc` of `transition` is a survey arc whose tokens no
/// guard and no binding function is handed, and no filter over all chooses:
/// a search of a count needs to know only that there are enough of them, and
/// a batch firing's are listed once, as its times are counted.
fn listed_last(transition: &TransitionSlot, arc: usize) -> bool {
    let (_, kind) = transition.inputs[arc];
    kind.does == crate::arc::Does::Read
        && matches!(kind.count, Count::All { .. })
        && transition.binding.is_none()
        && !(transition.asked.iter()).any(|asked| asked.arcs().any(|named| named == arc))
        && (transition.filters[arc].as_ref()).is_none_or(|filter| filter.over_all().is_none())
}

/// The binding of the first time of the batch firing whose binding is
/// `found`, as a firing of one time would have it: each arc that takes a
/// number its first tokens; every other arc as it is. What a priority is
/// asked of. `found` itself for a transition that does not fire in
/// batches.
pub(crate) fn first_time(transition: &TransitionSlot, found: &Found) -> Found {
    if transition.batch.is_none() {
        return found.clone();
    }
    transition
        .inputs
        .iter()
        .zip(found)
        .map(
            |(&(_, kind), chosen)| match (kind.consumes(), kind.count, chosen) {
                (true, Count::Number(n), Chosen::Many(list)) => {
                    Chosen::Many(list.iter().take(n as usize).copied().collect())
                }
                _ => chosen.clone(),
            },
        )
        .collect()
}

/// Whether the arc at `arc` of `transition` is a survey arc of a batch
/// transition beside an arc that takes from its place: it reads what every
/// time leaves there, and its least limits the times.
fn reads_the_rest_of_a_batch(transition: &TransitionSlot, arc: usize) -> bool {
    let (place, kind) = transition.inputs[arc];
    transition.batch.is_some()
        && kind.does == crate::arc::Does::Read
        && matches!(kind.count, Count::All { .. })
        && transition
            .inputs
            .iter()
            .any(|&(other, kind)| other == place && kind.consumes())
}

/// Whether the reach of the arc at `arc` of `transition` removes a least of
/// 1 or more somewhere.
fn removal_matters(transition: &TransitionSlot, arc: usize) -> bool {
    transition.reach_removes
        && transition.reaches[arc]
            .iter()
            .any(|reach| reach.removes_least() > 0)
}

/// Whether the token `at` in `slot`, which the arc at `arc` of `transition`
/// would take, has in each net it carries the tokens the arc's reach
/// removes and, where `limited`, the room the reach needs. A token that
/// does not is passed over as one its filter refuses.
pub(crate) fn reach_fits(
    transition: &TransitionSlot,
    arc: usize,
    slot: &PlaceSlot,
    at: usize,
    limited: bool,
) -> bool {
    let (Some(nested), Some((_, value))) = (slot.meta.nested, slot.tokens.get(at)) else {
        return true;
    };
    if removal_matters(transition, arc)
        && crate::limits::carried_lacking(transition, arc, nested, &**value)
    {
        return false;
    }
    !(limited
        && transition.reach_room
        && crate::limits::carried_unfit(transition, arc, nested, &**value).is_some())
}

/// The search's inputs, together.
struct Search<'s> {
    net: &'s Net,
    places: &'s [PlaceSlot],
    params: &'s [ParamSlot],
    index: &'s KeyIndex,
    transition: &'s TransitionSlot,
    busy: Busy,
    /// What is passed over: see [`search_setting_aside`].
    aside: &'s Aside,
    /// Whether the places' limits are looked at, unless the search asks what
    /// holds the transition back.
    limits: bool,
    /// [`limits`](Search::limits), of a transition that has any on its places
    /// of tokens ([`TransitionSlot::limited`]).
    limited: bool,
    /// Whether the firing's amounts fit their quantitative places, beside
    /// those `aside` counts: they depend on no token, so this is judged once.
    /// A take that fits but for what other firings read does where the search
    /// is for whether the transition is enabled. Where one does not fit, a
    /// search that looks at the limits finds nothing, and one that asks what
    /// holds the transition back asks no guard of an amount that does not fit;
    /// where an arc is not met there is no binding.
    amounts_fit: AmountsFit,
    /// Per input arc, for an arc of every token that takes, the most it may
    /// take: its own `at_most`, whether or not the limits are looked at, or
    /// what a place's limit leaves it where that is less; `None` for no such
    /// bound and for every other arc. Empty where no arc has one.
    take_all: Vec<Option<u32>>,
    /// Per input arc, whether it is an arc of every token whose number an
    /// entry of another arc's reach follows, which chooses after that arc
    /// and takes no more than the room in its token's nets; empty where no
    /// arc is.
    follows: Vec<bool>,
    /// For a later time of a batch firing, the first time's binding: each
    /// read arc is held to the tokens it chose, and no inhibitor arc is
    /// judged again. `None` for every other search.
    first: Option<&'s Found>,
    /// The working notes of the transition's working-out, which this
    /// search reads and adds to.
    notes: &'s RefCell<Notes>,
    /// Per input arc, its filter with the parameters read, never pinned:
    /// what a token is asked of, read once a filter is first asked.
    plain: std::cell::OnceCell<Vec<Resolved<'s>>>,
    /// The pieces of work whose answers of the filters hold now, read once a
    /// designer's filter is first asked: `None` outside any, and for an
    /// answer worked out afresh.
    works: std::cell::OnceCell<Option<RangeInclusive<u64>>>,
    /// Each designer's filter this search asked of tokens, by the place
    /// they are in.
    asking: RefCell<Vec<(PlaceId, Asking<'s>)>>,
    /// Whether no choice at all would find room
    /// ([`note_whether_it_never_fits`](Search::note_whether_it_never_fits)).
    never_fits: Cell<bool>,
    /// What the firing does at quantitative places with the last answer of the
    /// binding function that gives an amount: that of the binding found, once
    /// one is.
    moves: RefCell<Option<Moves>>,
}

impl<'s> Search<'s> {
    fn new(
        net: &'s Net,
        transition: &'s TransitionSlot,
        busy: Busy,
        aside: &'s Aside,
        limits: bool,
        notes: &'s RefCell<Notes>,
    ) -> Search<'s> {
        let places = &net.places[..];
        let mut search = Search {
            net,
            places,
            params: &net.params,
            index: &net.index,
            transition,
            busy,
            aside,
            limits,
            limited: limits && transition.limited,
            // A batch firing's are judged for all its times by who counts them.
            amounts_fit: (transition.amounts.as_deref())
                .filter(|_| transition.batch.is_none())
                .map_or(AmountsFit::Fit, |amounts| {
                    amounts
                        .as_declared()
                        .fit(places, aside.amounts(), !busy.passes_over_reads())
                }),
            take_all: Vec::new(),
            follows: Vec::new(),
            first: None,
            notes,
            plain: std::cell::OnceCell::new(),
            works: std::cell::OnceCell::new(),
            asking: RefCell::default(),
            never_fits: Cell::new(false),
            moves: RefCell::default(),
        };
        if search.limited || transition.capped {
            search.take_all = transition
                .inputs
                .iter()
                .enumerate()
                .map(|(arc, &(place, kind))| {
                    let of_places = (search.limited && kind.takes_every())
                        .then(|| {
                            crate::limits::take_all_limit(
                                places,
                                transition,
                                arc,
                                aside.taken.count(place),
                                aside.reserved(),
                            )
                        })
                        .flatten()
                        .map(|(most, _, _)| most);
                    fewer(kind.at_most(), of_places)
                })
                .collect();
        }
        if search.limited && transition.reach_room {
            search.follows = (0..transition.inputs.len())
                .map(|arc| crate::limits::follows_reach(transition, arc))
                .collect();
        }
        search
    }

    /// The search for a later time of a batch firing, whose first time's
    /// binding is `first`: or this search, for `None`.
    fn held_to(mut self, first: Option<&'s Found>) -> Search<'s> {
        self.first = first;
        self
    }

    /// Whether the arc at `arc` is an arc of every token that a reach's
    /// number follows.
    fn follows(&self, arc: usize) -> bool {
        self.follows.get(arc).copied().unwrap_or(false)
    }

    /// Whether a token `at` in `slot`, which the arc at `arc` would take,
    /// has in each net it carries the room the arc's reach needs, where
    /// limits are looked at, and the tokens it removes.
    fn fits(&self, arc: usize, slot: &PlaceSlot, at: usize) -> bool {
        reach_fits(self.transition, arc, slot, at, self.limited)
    }

    /// Whether which token the arc at `arc` takes depends on that token's
    /// nets: its reach declares a most for what it puts, where limits are
    /// looked at, or a least it removes.
    fn nets_matter(&self, arc: usize) -> bool {
        self.removal_matters(arc)
            || (self.limited
                && self.transition.reach_room
                && self.transition.reach_rules[arc]
                    .iter()
                    .any(crate::transition::OutputRule::reserves_room))
    }

    /// Whether the reach of the arc at `arc` removes a least of 1 or more
    /// somewhere.
    fn removal_matters(&self, arc: usize) -> bool {
        removal_matters(self.transition, arc)
    }

    /// Whether another arc that chooses tokens is on the place of the arc
    /// at `arc`.
    fn shared(&self, arc: usize) -> bool {
        self.transition.shared.contains(&arc)
    }

    /// Where the arc at `arc` chooses among the arcs on its place: 0 for an
    /// arc of a number or an arc alone on its place, then 1 for a reset arc
    /// and 2 for a survey arc beside others.
    fn rest_order(&self, arc: usize) -> u8 {
        let (_, kind) = self.transition.inputs[arc];
        match (self.shared(arc), kind.count, kind.consumes()) {
            (true, Count::All { .. }, true) => 1,
            (true, Count::All { .. }, false) => 2,
            _ => 0,
        }
    }

    /// The most the arc at `arc` may take, its own or a place's limit, for an
    /// arc of every token that takes; `None` for neither.
    fn take_all_limit(&self, arc: usize) -> Option<u32> {
        self.take_all.get(arc).copied().flatten()
    }

    /// Whether the place of the arc of every token at `arc` has room for
    /// what the firing puts back there, where the arc takes `count`: how
    /// many it takes depends on the tokens the other arcs chose, so a
    /// refusal sends the search back. Always so for an arc that reads, where
    /// no limit is looked at, and with a binding function, whose whole
    /// binding is judged once it has answered.
    fn own_place_fits(&self, arc: usize, count: usize) -> bool {
        !self.limited
            || self.transition.binding.is_some()
            || !self.transition.inputs[arc].1.takes_every()
            || crate::limits::own_place_fits(
                self.places,
                self.transition,
                arc,
                crate::place::count_u32(count),
                self.aside.reserved(),
            )
    }

    /// Notes where no choice of the arcs beside the arc of every token at
    /// `arc`, which the room in its place just refused, would find room, so
    /// that the search does not try each. The arc takes every token it
    /// would alone but those the others choose, so from all of them to that
    /// many fewer, and the room needed only grows, or only shrinks, with
    /// their number: where neither end fits, nothing between does. Not told
    /// of an arc another limit bounds, or one with a filter over all.
    fn note_whether_it_never_fits(&self, arc: usize, busy: Option<Busy>) {
        let (place, _) = self.transition.inputs[arc];
        let over_all = self.transition.filters[arc]
            .as_ref()
            .is_some_and(|filter| filter.over_all().is_some());
        let (false, Some(slot)) = (over_all, arc_slot(self.places, place)) else {
            return;
        };
        let alone = self
            .free_matches(arc, place, busy, &[], usize::MAX)
            .into_iter()
            .filter(|&(at, _)| self.fits(arc, slot, at))
            .count();
        let others: u32 = self
            .transition
            .inputs
            .iter()
            .filter(|&&(other, kind)| other == place && !kind.inhibits())
            .filter_map(|(_, kind)| kind.count.weight())
            .sum();
        let fewest = alone.saturating_sub(others as usize);
        let fits = |count| self.own_place_fits(arc, count);
        self.never_fits.set(!fits(alone) && !fits(fewest));
    }

    /// Whether the tokens of `place` carry nets.
    fn holds_nets(&self, place: PlaceId) -> bool {
        arc_meta(self.places, place).nested.is_some()
    }

    /// The filter of the arc at `arc`, its parameters read, never pinned.
    fn plain(&self, arc: usize) -> &Resolved<'s> {
        &self.plain.get_or_init(|| {
            self.transition
                .filters
                .iter()
                .zip(&self.transition.inputs)
                .map(|(filter, (place, _))| {
                    resolve(filter.as_ref(), self.params, self.holds_nets(*place))
                })
                .collect()
        })[arc]
    }

    /// Whether the filter of the arc at `arc` keeps the token at `at` of
    /// `slot`, its place (its port, for a window): asked once in the
    /// working-out, and read from its notes after.
    fn keeps(&self, arc: usize, slot: &PlaceSlot, at: usize) -> bool {
        let noted = self
            .notes
            .borrow()
            .filtered
            .get(arc)
            .and_then(|each| each.get(at).copied())
            .flatten();
        if let Some(kept) = noted {
            return kept;
        }
        let plain = self.plain(arc);
        // Each worked out once, however many parts of the filter read it.
        let mut read: Vec<(NetKey, Takes, Verdict)> = Vec::new();
        let mut for_a_key: Vec<(ForAKey, NetKey)> = Vec::new();
        let accepted = plain.accepts_by(
            &keys_at(slot, at),
            &mut Asked {
                function: &mut |function| self.accepted_by(function, arc, slot, at),
                net_key: &mut |key, takes| {
                    let (place, kind) = self.transition.inputs[arc];
                    let known = read
                        .iter()
                        .position(|(of, taken, _)| (*of, *taken) == (key, takes));
                    let known = known.unwrap_or_else(|| {
                        let (token, value) = &slot.tokens[at];
                        let verdict = key.read(&slot.meta, &**value, (place, *token), takes);
                        read.push((key, takes, verdict));
                        read.len() - 1
                    });
                    let verdict = &read[known].2;
                    let accepts = takes.takes(verdict.value);
                    let why = match (&verdict.failure, verdict.value) {
                        (Some(_), _) => Some(ForAKey::NotJudged),
                        (None, None) => Some(ForAKey::Absent),
                        (None, Some(_)) => None,
                    };
                    // What an inhibitor arc's filter accepts closes the arc.
                    for_a_key.extend(
                        why.filter(|_| accepts == kind.inhibits())
                            .map(|why| (why, key)),
                    );
                    accepts
                },
            },
        );
        let busy = accepted
            && plain.asks_inside()
            && in_flight_inside(slot.meta.nested, &*slot.tokens[at].1);
        let kept = accepted && !busy;
        let mut notes = self.notes.borrow_mut();
        notes.of_this_work |= read.iter().any(|(_, _, verdict)| verdict.of_this_work);
        if busy {
            note_first(&mut notes.inside, arc, at);
        }
        if !for_a_key.is_empty() && kept == self.transition.inputs[arc].1.inhibits() {
            if notes.for_a_key.len() <= arc {
                notes.for_a_key.resize(arc + 1, BTreeMap::new());
            }
            for (why, key) in for_a_key {
                notes.for_a_key[arc].entry((why, at)).or_insert(key);
            }
        }
        if notes.filtered.len() <= arc {
            notes
                .filtered
                .resize(self.transition.inputs.len().max(arc + 1), Vec::new());
        }
        let each = &mut notes.filtered[arc];
        if each.len() <= at {
            each.resize(slot.tokens.len().max(at + 1), None);
        }
        each[at] = Some(kept);
        kept
    }

    /// Whether `function`, a designer's filter the arc at `arc` carries,
    /// accepts the token at `at` of `slot`, its place: asked once of the
    /// token in a piece of work, whichever arcs and transitions carry it,
    /// and once in the working-out.
    fn accepted_by(
        &self,
        function: &FilterFunction,
        arc: usize,
        slot: &PlaceSlot,
        at: usize,
    ) -> bool {
        let (place, _) = self.transition.inputs[arc];
        let id = function.id();
        let shared = self.transition.repeats_a_filter;
        if shared && let Some(&said) = self.notes.borrow().of_one.get(&(id, place, at)) {
            return said;
        }
        let (token, value) = &slot.tokens[at];
        let mut asking = self.asking.borrow_mut();
        let asked = asking
            .iter()
            .position(|(on, asking)| *on == place && asking.function() == id)
            .unwrap_or_else(|| {
                let answers = self.answers(place);
                asking.push((place, Asking::new(id, answers, self.works())));
                asking.len() - 1
            });
        let said = asking[asked]
            .1
            .accepts(*token, || function.accepts(&**value));
        drop(asking);
        if shared {
            self.notes.borrow_mut().of_one.insert((id, place, at), said);
        }
        said
    }

    /// The answers kept with the net that holds the tokens of `place`.
    fn answers(&self, place: PlaceId) -> &'s FilterAnswers {
        &self.net.holder_of(place).0.kept.filter_answers
    }

    /// The pieces of work whose answers of the filters hold now.
    fn works(&self) -> Option<&RangeInclusive<u64>> {
        self.works
            .get_or_init(|| {
                (!self.notes.borrow().afresh)
                    .then(|| self.net.clock.works_under_way())
                    .flatten()
            })
            .as_ref()
    }

    /// The tokens of the arc at `arc`'s place that `resolved`, its filter
    /// perhaps pinned by a `same_key`, accepts, in queue order, lazily,
    /// each token asked of the filter through the notes ([`keeps`](Search::keeps)).
    fn tokens(
        &self,
        arc: usize,
        place: PlaceId,
        resolved: &Resolved<'_>,
    ) -> Box<dyn Iterator<Item = (usize, TokenId)> + '_> {
        let Some(slot) = arc_slot(self.places, place) else {
            return Box::new(std::iter::empty());
        };
        matching(self.places, self.index, place, resolved, move |at| {
            self.keeps(arc, slot, at)
        })
    }

    /// The tokens [`tokens`](Search::tokens) gives of the arc at `arc`, on
    /// the place whose slot is `slot`, for it to choose a number of. In a
    /// count of several searches, those no later one of them finds, set
    /// aside or refused by the arc's filter or by a guard asked of the token
    /// alone, are left out, each looked at
    /// once by them all ([`Walk`]); which tokens the filter is asked of, and
    /// when, is the same.
    fn looking<'a>(
        &'a self,
        arc: usize,
        slot: &'a PlaceSlot,
        resolved: &Resolved<'_>,
    ) -> Box<dyn Iterator<Item = (usize, TokenId)> + 'a> {
        let (place, kind) = self.transition.inputs[arc];
        let equalities = resolved.equalities();
        let every = resolved.is_everything() || equalities.is_empty() || slot.meta.keys.is_none();
        // The keys of a token whose nets changed are read as the search
        // comes to it, so no list is made of such a place's.
        let walk = (every || slot.tokens.stale().is_empty())
            .then(|| {
                self.aside.walk(arc, resolved.pinned(), || {
                    let listed = (!every).then(|| {
                        matching(self.places, self.index, place, resolved, |_| true)
                            .map(|(at, _)| at)
                            .collect::<Vec<usize>>()
                    });
                    self.looked(listed.as_ref().map_or(0, Vec::len));
                    Walk::of(listed)
                })
            })
            .flatten();
        let Some(walk) = walk else {
            return Box::new(
                self.tokens(arc, place, resolved)
                    .inspect(|_| self.looked(1)),
            );
        };
        let asks = !resolved.is_everything() && (every || !resolved.by_index());
        let aside = self.aside.taken.of(place);
        let read = self.aside.read.of(place).filter(|_| kind.consumes());
        let mut from = 0;
        Box::new(std::iter::from_fn(move || {
            loop {
                let number = walk.borrow_mut().from(from, |steps| self.looked(steps));
                let at = walk.borrow().position(number, slot.tokens.len())?;
                from = number + 1;
                self.looked(1);
                if (asks && !self.keeps(arc, slot, at))
                    || holds(aside, at)
                    || holds(read, at)
                    || self.aside.is_refused(arc, at)
                {
                    walk.borrow_mut().pass(number);
                    continue;
                }
                return Some((at, slot.tokens[at].0));
            }
        }))
    }

    /// The first of `for_it`, the positions of the tokens that the inhibitor
    /// arc at `arc` counts for one of the library's keys, where the arc finds its count and
    /// would not without them.
    fn closed_for_a_key(
        &self,
        arc: usize,
        for_it: &BTreeSet<usize>,
        why: ForAKey,
    ) -> Option<usize> {
        let first = *for_it.first()?;
        let (place, kind) = self.transition.inputs[arc];
        let closes = closes_at(kind);
        let mut accepted = self.tokens(arc, place, self.plain(arc));
        let (mut of_these, mut others) = (0, 0);
        while others < closes
            && let Some((at, _)) = accepted.next()
        {
            // The filter is asked as the tokens are come to, and notes more.
            let counted_for_it = self.notes.borrow().for_a_key[arc].contains_key(&(why, at));
            *(if counted_for_it {
                &mut of_these
            } else {
                &mut others
            }) += 1;
        }
        (others < closes && others + of_these >= closes).then_some(first)
    }

    /// The first of `for_it`, the positions of the tokens that the filter of the
    /// arc at `arc`, which takes or reads, refused for one of the library's keys, where the
    /// filter accepts fewer tokens than the arc needs, or than it needs together with
    /// the other arcs that have the same filter at its place: no token serves two.
    ///
    /// Of an arc that a `same_key` pairs, only the tokens with the key of one that
    /// the filter of the other arc accepts are counted, since no other is of use to
    /// it. The later arc of the pair was asked of those alone. Of the earlier one a
    /// token refused that has none to pair with is passed over, unless none of them
    /// has: then the other arc is short too, and this one is judged by itself.
    fn short_for_a_key(&self, arc: usize, for_it: &BTreeSet<usize>) -> Option<usize> {
        let first = *for_it.first()?;
        let (inputs, pins) = (&self.transition.inputs, &self.transition.pins);
        let (place, _) = inputs[arc];
        let needs = tokens_needed(self.transition, arc);
        let all_need = |alike: &mut dyn Iterator<Item = usize>| {
            alike.fold(0_usize, |sum, arc| {
                sum.saturating_add(tokens_needed(self.transition, arc))
            })
        };
        let together = all_need(&mut self.arcs_alike(arc));
        let short = |needs: usize| {
            let accepted = self.tokens(arc, place, self.plain(arc));
            accepted.take(needs).count() < needs
        };
        if let Some(Pin { from, .. }) = pins.iter().find(|pin| pin.arc == arc) {
            // Those looked up by the same keys of the same token.
            let looked_up = |arc: usize| {
                let of_arc = pins.iter().filter(move |pin| pin.arc == arc);
                of_arc.map(|pin| (pin.from, &pin.from_key, &pin.key))
            };
            let alike = self.arcs_alike(arc);
            let needs = all_need(&mut alike.filter(|&alike| looked_up(alike).eq(looked_up(arc))));
            let (other, kind) = inputs[*from];
            // Each time of a batch firing has a token of its own from an arc that
            // takes, and so a key of its own.
            let a_key_each_time = self.transition.batch.is_some() && kind.consumes();
            let mut found = BTreeSet::new();
            let mut offered = self.tokens(*from, other, self.plain(*from));
            let enough = offered.any(|(at, _)| {
                if !a_key_each_time {
                    found.clear();
                }
                found.extend(self.paired_with((*from, at), arc).take(needs));
                found.len() >= needs
            });
            return (!enough || together > needs && short(together)).then_some(first);
        }
        let later = || pins.iter().filter(|pin| pin.from == arc);
        let pairs =
            |at: usize| later().all(|pin| self.paired_with((arc, at), pin.arc).next().is_some());
        if later().next().is_some()
            && let Some(&refused) = for_it.iter().find(|&&at| pairs(at))
        {
            // How many there are with each key of an arc that reads, which has one
            // token for every time of a batch firing.
            let mut found: HashMap<Vec<Option<KeyValue>>, usize> = HashMap::new();
            let slot = arc_slot(self.places, place)?;
            let mut accepted = self.tokens(arc, place, self.plain(arc));
            let enough = accepted.any(|(at, _)| {
                if !pairs(at) {
                    return false;
                }
                let read = later().filter(|pin| !inputs[pin.arc].1.consumes());
                let key = read.map(|pin| key_at(slot, at, &pin.from_key)).collect();
                let count = found.entry(key).or_default();
                *count += 1;
                *count >= needs
            });
            return (!enough || together > needs && short(together)).then_some(refused);
        }
        short(together).then_some(first)
    }

    /// The arcs that take or read at the place of the arc at `arc` with the same
    /// filter ([`Filter::asks_the_same_as`]), that arc among them.
    fn arcs_alike(&self, arc: usize) -> impl Iterator<Item = usize> {
        let (inputs, filters) = (&self.transition.inputs, &self.transition.filters);
        let filter = filters[arc].as_ref();
        let same =
            move |other: &Filter| filter.is_some_and(|filter| filter.asks_the_same_as(other));
        (0..inputs.len())
            .filter(move |&other| inputs[other].0 == inputs[arc].0 && !inputs[other].1.inhibits())
            .filter(move |&other| other == arc || filters[other].as_ref().is_some_and(same))
    }

    /// The positions of the tokens that the filter of the arc at `other` accepts and
    /// that the `same_key`s between the two arcs pair with the token at `at` of the
    /// arc at `arc`, oldest first. No token pairs with itself, where both arcs are on
    /// one place.
    fn paired_with(
        &self,
        (arc, at): (usize, usize),
        other: usize,
    ) -> Box<dyn Iterator<Item = usize> + '_> {
        let ((place, _), (on, _)) = (self.transition.inputs[arc], self.transition.inputs[other]);
        let Some(slot) = arc_slot(self.places, place) else {
            return Box::new(std::iter::empty());
        };
        let filter = self.transition.filters[other].as_ref();
        let mut resolved = resolve(filter, self.params, self.holds_nets(on));
        for pin in &self.transition.pins {
            if (pin.from, pin.arc) == (arc, other) {
                resolved.pin(&pin.key, key_at(slot, at, &pin.from_key));
            } else if (pin.arc, pin.from) == (arc, other) {
                resolved.pin(&pin.from_key, key_at(slot, at, &pin.key));
            }
        }
        let found = self.tokens(other, on, &resolved).map(|(at, _)| at);
        Box::new(found.filter(move |&found| on != place || found != at))
    }

    /// What the survey arc at `arc` reads beside what the other arcs on its
    /// place chose in `found`.
    fn left_by(&self, arc: usize, found: &Found) -> Chosen {
        let (place, _) = self.transition.inputs[arc];
        let slot = arc_slot(self.places, place);
        let busy = self.busy.for_arc(self.transition, arc, slot);
        let inputs = self.transition.inputs.iter().zip(found).enumerate();
        let mut beside: Vec<usize> = inputs
            .filter(|&(other, ((on, _), _))| other != arc && *on == place)
            .flat_map(|(_, (_, chosen))| chosen.positions())
            .collect();
        beside.sort_unstable();
        Chosen::Many(self.free_matches(arc, place, busy, &beside, usize::MAX))
    }

    /// Up to `most` tokens of the arc at `arc`'s place, in queue order,
    /// that its filter accepts (every token, for an arc without one), that
    /// `busy` does not hold, that are not set aside and that do not stand at
    /// a position in `beside`, ascending, as `(position, token)`; for a
    /// filter over all, the tokens it chose from the free ones, oldest first.
    fn free_matches(
        &self,
        arc: usize,
        place: PlaceId,
        busy: Option<Busy>,
        beside: &[usize],
        most: usize,
    ) -> Vec<(usize, TokenId)> {
        if let Some(over_all) = self.transition.filters[arc]
            .as_ref()
            .and_then(Filter::over_all)
        {
            let mut chosen = self.chosen_over_all(over_all, place, busy, beside);
            chosen.truncate(most);
            return chosen;
        }
        let Some(slot) = arc_slot(self.places, place) else {
            return Vec::new();
        };
        let aside = self.aside.taken.of(place);
        self.tokens(arc, place, self.plain(arc))
            .inspect(|_| self.looked(1))
            .filter(|&(at, _)| !holds(aside, at) && beside.binary_search(&at).is_err())
            .filter(|&(at, _)| busy.is_none_or(|busy| !busy.holds(slot, at)))
            .take(most)
            .collect()
    }

    /// What `over_all`, the filter over all of an arc on `place`, chooses of
    /// the tokens there that `busy` does not hold, that are not set aside and
    /// that do not stand at a position in `beside`, ascending, handed to it
    /// oldest first, as `(position, token)` in queue order: asked once of the
    /// same tokens in a piece of work, whichever transitions carry it, and
    /// once in the working-out.
    ///
    /// # Panics
    ///
    /// When the filter returns a token it was not handed, or one twice, as
    /// [`FilterOverAll::choose`] says; and when it panics itself.
    fn chosen_over_all(
        &self,
        over_all: &FilterOverAll,
        place: PlaceId,
        busy: Option<Busy>,
        beside: &[usize],
    ) -> Vec<(usize, TokenId)> {
        let Some(slot) = arc_slot(self.places, place) else {
            return Vec::new();
        };
        let aside = self.aside.taken.of(place);
        let free: Vec<usize> = (0..slot.tokens.len())
            .filter(|&at| {
                !holds(aside, at)
                    && beside.binary_search(&at).is_err()
                    && busy.is_none_or(|busy| !busy.holds(slot, at))
            })
            .collect();
        let key = (over_all.id(), place, free);
        let noted = self.notes.borrow().chose.get(&key).cloned();
        let chosen = match noted {
            Some(chosen) => chosen,
            None => {
                let free = &key.2;
                let tokens = || free.iter().map(|&at| slot.tokens[at].0).collect();
                let ask = || {
                    let handed: Vec<&dyn Any> = free
                        .iter()
                        .map(|&at| &*slot.tokens[at].1 as &dyn Any)
                        .collect();
                    over_all.choose(&handed)
                };
                let chosen: Vec<usize> = self
                    .answers(place)
                    .chosen(key.0, tokens, self.works(), ask)
                    .into_iter()
                    .map(|chosen| free[chosen])
                    .collect();
                self.notes.borrow_mut().chose.insert(key, chosen.clone());
                chosen
            }
        };
        chosen
            .into_iter()
            .map(|at| (at, slot.tokens[at].0))
            .collect()
    }

    /// Whether `busy` holds a token the reset arc at `arc` would take (any
    /// token, for one with a filter over all, which cannot be asked about a
    /// token it is not handed): what holds the arc back, which waits for
    /// those and for no other.
    fn busy_match(&self, arc: usize, place: PlaceId, busy: Option<Busy>) -> bool {
        let (Some(busy), Some(slot)) = (busy, arc_slot(self.places, place)) else {
            return false;
        };
        self.would_take(arc, place, slot, |at| busy.holds(slot, at))
    }

    /// Whether the reset arc at `arc` would take a token at a position of
    /// `slot`, its place `place`, that `held` holds back: one its filter
    /// accepts whose nets have what its reach needs, or any token, for a
    /// filter over all.
    fn would_take(
        &self,
        arc: usize,
        place: PlaceId,
        slot: &PlaceSlot,
        held: impl Fn(usize) -> bool,
    ) -> bool {
        match self.transition.filters[arc].as_ref() {
            Some(filter) if filter.over_all().is_some() => (0..slot.tokens.len()).any(held),
            _ => {
                let nets_matter = self.nets_matter(arc);
                self.tokens(arc, place, self.plain(arc))
                    .any(|(at, _)| held(at) && (!nets_matter || self.fits(arc, slot, at)))
            }
        }
    }

    fn run(&self) -> Option<Found> {
        let transition = self.transition;
        // A place an arc takes a number from keeps its minimum: judged
        // before anything is asked, since it depends on how many tokens the
        // arcs take and not on which.
        if self.limited
            && crate::limits::minimum_kept(
                self.places,
                transition,
                |place| self.aside.taken.count(place),
                1,
            )
            .is_err()
        {
            return None;
        }
        match self.amounts_fit {
            AmountsFit::Fit => {}
            AmountsFit::NotMet => return None,
            AmountsFit::Short if self.limits => return None,
            AmountsFit::Short => {}
        }
        if transition.binding.is_some() {
            return self.run_deciding();
        }
        let arcs = transition.inputs.len();
        // The inhibitor arcs first: each counts every token there is that
        // its filter accepts, busy or not, and needs fewer than its count.
        // A batch firing's are judged by its first time alone.
        for (arc, &(place, kind)) in transition.inputs.iter().enumerate() {
            if !kind.inhibits() || self.first.is_some() {
                continue;
            }
            let needed = match kind.count {
                Count::One => 1,
                Count::Number(count) => count as usize,
                Count::All { at_least, .. } => at_least as usize,
            };
            let found = self.free_matches(arc, place, None, &[], needed);
            if found.len() >= needed {
                return None;
            }
        }
        // A reset arc takes every token its filter accepts, so it waits
        // while one of them is busy; one a limit bounds, one a reach's
        // number follows, or one beside other arcs on its place, waits as
        // it chooses them, while one of those it takes is busy, or, with a
        // filter over all, any token the other arcs leave.
        for (arc, &(place, kind)) in transition.inputs.iter().enumerate() {
            if kind.takes_every()
                && self.take_all_limit(arc).is_none()
                && !self.follows(arc)
                && !self.shared(arc)
                && self.busy_match(
                    arc,
                    place,
                    self.busy
                        .for_arc(transition, arc, arc_slot(self.places, place)),
                )
            {
                return None;
            }
        }

        let mut chosen: Vec<Option<Chosen>> = vec![None; arcs];
        for (arc, &(_, kind)) in transition.inputs.iter().enumerate() {
            if kind.inhibits() {
                chosen[arc] = Some(Chosen::Nothing);
            }
        }
        // A guard that names parameters alone is asked once, before any
        // arc chooses.
        for (at, asked) in transition.asked.iter().enumerate() {
            if asked.arcs().next().is_none() && !self.passes(at, &chosen, None) {
                return None;
            }
        }
        for group in self.groups() {
            // Each guard that names an arc of the group, by the place in
            // the group of the last arc it names: it is asked as soon as
            // that arc has chosen.
            let mut asked_at: Vec<Vec<usize>> = vec![Vec::new(); group.len()];
            for (guard, asked) in transition.asked.iter().enumerate() {
                let at = asked
                    .arcs()
                    .filter_map(|arc| group.iter().position(|&member| member == arc))
                    .max();
                if let Some(at) = at {
                    asked_at[at].push(guard);
                }
            }
            // An arc that nothing ties to another and no guard asks of has
            // the same candidates whatever the others chose: its first is
            // its choice, through the index where it can be asked.
            if let [arc] = group[..]
                && asked_at[0].is_empty()
            {
                chosen[arc] = Some(self.candidates(arc, &chosen, true).next()?);
                continue;
            }
            if !self.dfs(&group, 0, &mut chosen, &asked_at) {
                return None;
            }
        }
        let found: Found = chosen
            .into_iter()
            .map(|chosen| chosen.expect("the search chose for every arc"))
            .collect();
        // Each place with a capacity it produces into has room for its
        // arcs' mosts: the same for every binding by now, since what an arc
        // of every token takes is bounded, or judged, as it chooses.
        if self.limited {
            let counts: Vec<u32> = found.iter().map(crate::limits::chosen_count).collect();
            crate::limits::reservation(self.places, transition, &counts, self.aside.reserved(), 1)
                .ok()?;
        }
        Some(found)
    }

    /// The arcs that choose tokens, in groups whose choices bear on no
    /// other group's: two arcs on one place, two arcs a `same_key` pairs,
    /// the arcs one designer's guard names, and an arc of every token with
    /// each arc whose reach puts as many as it takes, are in one group. The
    /// groups in the order of their first arcs, each in declaration order,
    /// which puts the earlier arc of every `same_key` before the later one
    /// its token decides, but for an arc of all that depends on the others:
    /// one beside other arcs on its place has what they leave, so it chooses
    /// after them, a reset arc before a survey arc, and one a reach's number
    /// follows after the arcs that reach. Every other arc is a group of its
    /// own.
    fn groups(&self) -> Vec<Vec<usize>> {
        let transition = self.transition;
        let order: Vec<usize> = (0..transition.inputs.len())
            .filter(|&arc| !transition.inputs[arc].1.inhibits())
            .collect();
        // Each arc's group, by the first arc of it found; merged as ties
        // are read.
        let mut group: Vec<usize> = (0..transition.inputs.len()).collect();
        fn root(group: &mut [usize], mut arc: usize) -> usize {
            while group[arc] != arc {
                group[arc] = group[group[arc]];
                arc = group[arc];
            }
            arc
        }
        let mut join = |a: usize, b: usize| {
            let (a, b) = (root(&mut group, a), root(&mut group, b));
            group[a.max(b)] = a.min(b);
        };
        for &a in &transition.shared {
            for &b in &transition.shared {
                if a < b && transition.inputs[a].0 == transition.inputs[b].0 {
                    join(a, b);
                }
            }
        }
        for pin in &transition.pins {
            join(pin.arc, pin.from);
        }
        for asked in &transition.asked {
            let mut arcs = asked.arcs();
            if let Some(first) = arcs.next() {
                arcs.for_each(|arc| join(first, arc));
            }
        }
        for (arc, _) in self.follows.iter().enumerate().filter(|(_, f)| **f) {
            for reaching in crate::limits::reaches_following(transition, arc) {
                join(reaching, arc);
            }
        }
        let mut groups: Vec<(usize, Vec<usize>)> = Vec::new();
        for &arc in &order {
            let at = root(&mut group, arc);
            match groups.iter_mut().find(|(root, _)| *root == at) {
                Some((_, members)) => members.push(arc),
                None => groups.push((at, vec![arc])),
            }
        }
        let mut groups: Vec<Vec<usize>> = groups.into_iter().map(|(_, members)| members).collect();
        // An arc of all that depends on the others has one candidate given
        // theirs, so though it chooses after them, the choices of the rest
        // come in the same order, and the binding found is the one
        // declaration order would find.
        let follows = self.follows.iter().any(|&follows| follows);
        if follows || !transition.shared.is_empty() {
            for members in &mut groups {
                members.sort_by_key(|&arc| (self.rest_order(arc), self.follows(arc)));
            }
        }
        groups
    }

    /// Tries `group[depth..]` in turn, each arc's candidates oldest first,
    /// and asks each guard of `asked_at` at the depth of the last arc it
    /// names once that arc has chosen: true with the first choice every
    /// guard passes in `chosen`.
    fn dfs(
        &self,
        group: &[usize],
        depth: usize,
        chosen: &mut [Option<Chosen>],
        asked_at: &[Vec<usize>],
    ) -> bool {
        let Some(&arc) = group.get(depth) else {
            return true;
        };
        for candidate in self.candidates(arc, chosen, false) {
            chosen[arc] = Some(candidate);
            if self.all_pass(&asked_at[depth], arc, chosen)
                && self.dfs(group, depth + 1, chosen, asked_at)
            {
                return true;
            }
            if self.never_fits.get() {
                break;
            }
        }
        chosen[arc] = None;
        false
    }

    /// The candidates of one arc, given what the arcs before it chose:
    /// the first alone with `first`, else every one in the search's order.
    fn candidates(&self, arc: usize, chosen: &[Option<Chosen>], first: bool) -> Candidates<'_> {
        self.candidates_bounded(arc, chosen, first, self.take_all_limit(arc))
    }

    /// [`candidates`](Search::candidates), where `own_limit` is the most an
    /// arc of every token that takes may take, its own or a place's limit,
    /// `None` for neither.
    fn candidates_bounded(
        &self,
        arc: usize,
        chosen: &[Option<Chosen>],
        first: bool,
        own_limit: Option<u32>,
    ) -> Candidates<'_> {
        let transition = self.transition;
        let (place, kind) = transition.inputs[arc];
        let filter = transition.filters[arc].as_ref();
        let Some(slot) = arc_slot(self.places, place) else {
            return Candidates::none();
        };
        let busy = self.busy.for_arc(transition, arc, Some(slot));
        let aside = self.aside.taken.of(place);
        // A token a firing set aside reads is in use to an arc that takes.
        let read = self.aside.read.of(place).filter(|_| kind.consumes());
        let in_use =
            move |at: usize| holds(read, at) || busy.is_some_and(|busy| busy.holds(slot, at));
        let nets_matter = self.nets_matter(arc);
        // What the other arcs on its place chose: no token serves two arcs.
        let taken = self.chosen_beside(arc, chosen);
        // A later time of a batch firing reads what its first time read,
        // but for a survey arc beside an arc that takes, which reads what
        // each time leaves.
        let held = self
            .first
            .filter(|_| kind.does == crate::arc::Does::Read)
            .filter(|_| !reads_the_rest_of_a_batch(transition, arc))
            .map(|first| &first[arc]);
        if let Count::All { at_least, .. } = kind.count
            && self.aside.is_counting()
            && listed_last(transition, arc)
        {
            // What the first time read, or as many as it must read at least.
            let enough = held.is_some() || {
                let left = |at: usize| taken.binary_search(&at).is_err() && !in_use(at);
                let found = self.looking(arc, slot, self.plain(arc));
                let least = at_least as usize;
                found.filter(|&(at, _)| left(at)).take(least).count() == least
            };
            return Candidates::list(
                enough
                    .then(|| Chosen::Many(Vec::new()))
                    .into_iter()
                    .collect(),
            );
        }
        if let (Some(held), Count::All { .. }) = (held, kind.count) {
            self.looked(held.positions().len());
            return Candidates::list(vec![held.clone()]);
        }
        let n = match kind.count {
            Count::All { at_least, .. } => {
                // An arc of all has what the other arcs on its place leave.
                let left = |at: usize| !holds(aside, at) && taken.binary_search(&at).is_err();
                // The room in the nets of the token an arc that reaches
                // chose, where its reach puts as many as this arc takes.
                let reach = self
                    .follows(arc)
                    .then(|| {
                        crate::limits::reach_take_all_limit(self.places, transition, arc, |other| {
                            match chosen.get(other) {
                                Some(Some(Chosen::One(at, _))) => Some(*at),
                                _ => None,
                            }
                        })
                    })
                    .flatten()
                    .map(|(most, ..)| most);
                if let Some(limit) = fewer(own_limit, reach) {
                    // A filter over all is handed no token in use, so it
                    // waits while any token the other arcs leave is in use.
                    if filter.is_some_and(|filter| filter.over_all().is_some())
                        && (0..slot.tokens.len()).any(|at| left(at) && in_use(at))
                    {
                        return Candidates::none();
                    }
                    // The oldest it may take, in use or not: it waits while
                    // one of them is in use.
                    let mut some = self.free_matches(
                        arc,
                        place,
                        None,
                        &taken,
                        if nets_matter {
                            usize::MAX
                        } else {
                            limit as usize
                        },
                    );
                    if nets_matter {
                        some.retain(|&(at, _)| self.fits(arc, slot, at));
                        some.truncate(limit as usize);
                    }
                    if some.len() < at_least as usize
                        || some.iter().any(|&(at, _)| in_use(at))
                        || !self.own_place_fits(arc, some.len())
                    {
                        return Candidates::none();
                    }
                    return Candidates::list(vec![Chosen::Many(some)]);
                }
                // A reset arc alone on its place waited above for the
                // tokens it would take in use; one beside other arcs, or
                // one a reach's number follows whose token's nets hold no
                // limit, waits here, once they chose. A survey arc passes
                // them over.
                if kind.consumes()
                    && (self.shared(arc) || self.follows(arc))
                    && self.would_take(arc, place, slot, |at| left(at) && in_use(at))
                {
                    return Candidates::none();
                }
                let mut all = self.free_matches(arc, place, busy, &taken, usize::MAX);
                if nets_matter {
                    all.retain(|&(at, _)| self.fits(arc, slot, at));
                }
                if all.len() < at_least as usize {
                    return Candidates::none();
                }
                if !self.own_place_fits(arc, all.len()) {
                    self.note_whether_it_never_fits(arc, busy);
                    return Candidates::none();
                }
                return Candidates::list(vec![Chosen::Many(all)]);
            }
            Count::One => 1,
            Count::Number(n) => n as usize,
        };
        let mut resolved = resolve(filter, self.params, self.holds_nets(place));
        // The later arc of a `same_key` equals the earlier arc's value.
        for pin in transition.pins.iter().filter(|pin| pin.arc == arc) {
            let Some(Some(Chosen::One(at, _))) = chosen.get(pin.from) else {
                return Candidates::none();
            };
            let Some(from) = arc_slot(self.places, transition.inputs[pin.from].0) else {
                return Candidates::none();
            };
            resolved.pin(&pin.key, key_at(from, *at, &pin.from_key));
        }
        if first
            && n == 1
            && taken.is_empty()
            && aside.is_none()
            && read.is_none()
            && !nets_matter
            && held.is_none()
        {
            // A filter the index alone decides asks no designer's function.
            let found = if resolved.is_everything() || resolved.by_index() {
                crate::index::first_free_resolved(self.places, self.index, place, &resolved, busy)
            } else {
                self.tokens(arc, place, &resolved)
                    .find(|&(at, _)| busy.is_none_or(|busy| !busy.holds(slot, at)))
            };
            return Candidates::list(
                found
                    .map(|(at, token)| Chosen::One(at, token))
                    .into_iter()
                    .collect(),
            );
        }
        let free = self.looking(arc, slot, &resolved).filter(move |&(at, _)| {
            taken.binary_search(&at).is_err()
                && !holds(aside, at)
                && !in_use(at)
                && (!nets_matter || self.fits(arc, slot, at))
                && held.is_none_or(|held| held.holds(at))
        });
        // Lazily, so that a search that finds its binding among the first
        // tokens asks nothing about the others.
        if n == 1 {
            let free = free.map(|(at, token)| Chosen::One(at, token));
            return if first {
                Candidates::list(free.take(1).collect())
            } else {
                Candidates::lazy(Box::new(free))
            };
        }
        if first {
            return Candidates::sets(Box::new(free.take(n)), n);
        }
        Candidates::sets(Box::new(free), n)
    }

    // ----- a transition with a binding function --------------------------------

    /// The search of a transition with a binding function
    /// ([`binding_function`](crate::binding_function)), the minimums that no
    /// answer changes judged already ([`run`](Search::run)). The inhibitor
    /// arcs first, and a guard that names parameters alone; then the engine
    /// picks the tokens of the arcs of a number, takes and reads, in
    /// declaration order, each arc's tokens oldest first, with their
    /// filters, `same_key`s and the guards that name them alone, each guard
    /// asked as the last arc it names has chosen. Once a choice of them is
    /// whole, what follows it is settled ([`settled`](Search::settled)):
    /// where anything refuses, the engine's next choice is tried, every
    /// choice in order, and the binding is the first that every part
    /// accepts.
    fn run_deciding(&self) -> Option<Found> {
        let transition = self.transition;
        let binding = transition
            .binding
            .as_ref()
            .expect("the build checked a binding function");
        if !self.inhibitors_pass() {
            return None;
        }
        let mut chosen: Vec<Option<Chosen>> = vec![None; transition.inputs.len()];
        for (arc, &(_, kind)) in transition.inputs.iter().enumerate() {
            if kind.inhibits() {
                chosen[arc] = Some(Chosen::Nothing);
            }
        }
        // One that depends on an amount the binding function gives is asked once
        // it has.
        let amounts = transition.amounts.as_deref();
        let late = |asked: &crate::guard::Asked| {
            amounts.is_some_and(|amounts| asked.inputs.iter().any(|it| amounts.is_given_late(it)))
        };
        for (at, asked) in transition.asked.iter().enumerate() {
            if asked.arcs().next().is_none() && !late(asked) && !self.passes(at, &chosen, None) {
                return None;
            }
        }
        let engine: Vec<usize> = transition
            .inputs
            .iter()
            .enumerate()
            .filter(|&(arc, &(_, kind))| {
                !kind.inhibits() && kind.count.weight().is_some() && !binding.decides.contains(&arc)
            })
            .map(|(arc, _)| arc)
            .collect();
        // Each guard that names only arcs the engine picks is asked as the
        // last of them has chosen; every other one once the binding is
        // whole.
        let mut asked_at: Vec<Vec<usize>> = vec![Vec::new(); engine.len()];
        let mut after = Vec::new();
        for (guard, asked) in transition.asked.iter().enumerate() {
            if late(asked) {
                after.push(guard);
                continue;
            }
            if asked.arcs().next().is_none() {
                continue;
            }
            let at: Option<Vec<usize>> = asked
                .arcs()
                .map(|arc| engine.iter().position(|&member| member == arc))
                .collect();
            match at.and_then(|at| at.into_iter().max()) {
                Some(at) => asked_at[at].push(guard),
                None => after.push(guard),
            }
        }
        if !self.dfs_deciding(&engine, 0, &mut chosen, &asked_at, &after) {
            return None;
        }
        let chosen = chosen.into_iter();
        let mut found: Found = chosen
            .map(|chosen| chosen.expect("the search chose for every arc"))
            .collect();
        found.moves = self.moves.take();
        Some(found)
    }

    /// Whether each inhibitor arc finds fewer than its count: it counts
    /// every token there is that its filter accepts, busy or not.
    fn inhibitors_pass(&self) -> bool {
        self.transition
            .inputs
            .iter()
            .enumerate()
            .filter(|(_, (_, kind))| kind.inhibits())
            .all(|(arc, &(place, kind))| {
                let needed = closes_at(kind);
                self.free_matches(arc, place, None, &[], needed).len() < needed
            })
    }

    /// [`dfs`](Search::dfs) of the arcs the engine picks, `group`, settling
    /// what follows each whole choice of them: true with the first choice
    /// every part accepts in `chosen`.
    fn dfs_deciding(
        &self,
        group: &[usize],
        depth: usize,
        chosen: &mut [Option<Chosen>],
        asked_at: &[Vec<usize>],
        after: &[usize],
    ) -> bool {
        let Some(&arc) = group.get(depth) else {
            if self.settled(chosen, after) {
                return true;
            }
            // Nothing of what followed the engine's choice stands.
            for (arc, slot) in chosen.iter_mut().enumerate() {
                let kind = self.transition.inputs[arc].1;
                if !kind.inhibits() && !group.contains(&arc) {
                    *slot = None;
                }
            }
            return false;
        };
        for candidate in self.candidates(arc, chosen, false) {
            chosen[arc] = Some(candidate);
            if self.all_pass(&asked_at[depth], arc, chosen)
                && self.dfs_deciding(group, depth + 1, chosen, asked_at, after)
            {
                return true;
            }
        }
        chosen[arc] = None;
        false
    }

    /// What follows a whole choice of the arcs the engine picks, in
    /// `chosen`, in order: what the arcs the binding function decides take
    /// ([`decided`](Search::decided)), judged by each arc's own limits; each arc of all it leaves to the default takes what
    /// fits, its bound worked out again counting the answer, and each
    /// survey arc reads what is left; the whole binding judged against the
    /// places' limits; and the guards named in `after`, which name an arc
    /// the engine does not pick, asked. True with the binding in `chosen`
    /// where every part accepts it.
    fn settled(&self, chosen: &mut [Option<Chosen>], after: &[usize]) -> bool {
        let transition = self.transition;
        let Some(handed) = self.enough_to_decide(chosen) else {
            return false;
        };
        // Where a fixed amount does not fit, which only a search that looks at no
        // limit meets, that is what holds the transition back, whatever a function
        // that gives an amount, or is handed an arc of one, would answer: it is not
        // asked, and the arcs that depend on its answer have no tokens.
        if self.amounts_fit != AmountsFit::Fit && self.decides_by_amounts() {
            for (chosen, (_, kind)) in chosen.iter_mut().zip(&transition.inputs) {
                if chosen.is_none() && !kind.inhibits() {
                    *chosen = Some(Chosen::Many(Vec::new()));
                }
            }
            return true;
        }
        let Some((answer, gave)) = self.decided(chosen, &handed) else {
            return false;
        };
        let given = transition.amounts.as_deref().filter(|_| !gave.is_empty());
        if given.is_some_and(|amounts| amounts.below_a_least(self.places, &gave)) {
            return false;
        }
        for (arc, positions) in answer {
            let (place, kind) = transition.inputs[arc];
            let (at_least, at_most) = kind.limits();
            // Above its most the answer holds the transition back, which a
            // search that looks at no limit goes on to tell
            // ([`held_back`](crate::limits::held_back)).
            let above = at_most.is_some_and(|most| positions.len() > most as usize);
            if positions.len() < at_least as usize || (self.limits && above) {
                return false;
            }
            let Some(slot) = arc_slot(self.places, place) else {
                return false;
            };
            // An arc of one token hands it as it is.
            chosen[arc] = Some(match positions[..] {
                [at] if kind.gives_one() => Chosen::One(at, slot.tokens[at].0),
                _ => Chosen::Many(
                    positions
                        .into_iter()
                        .map(|at| (at, slot.tokens[at].0))
                        .collect(),
                ),
            });
        }
        // The takes known before an arc of all left to the default
        // chooses: the engine's and the function's.
        let known: Vec<Option<u32>> = chosen
            .iter()
            .map(|chosen| chosen.as_ref().map(crate::limits::chosen_count))
            .collect();
        let mut following: Vec<usize> = (0..transition.inputs.len())
            .filter(|&arc| chosen[arc].is_none() && transition.inputs[arc].1.consumes())
            .collect();
        following.extend(
            (0..transition.inputs.len())
                .filter(|&arc| chosen[arc].is_none() && !transition.inputs[arc].1.consumes()),
        );
        for arc in following {
            let (place, kind) = transition.inputs[arc];
            let limit = (self.limited && kind.takes_every())
                .then(|| {
                    crate::limits::take_all_limit_after(
                        self.places,
                        transition,
                        arc,
                        self.aside.taken.count(place),
                        self.aside.reserved(),
                        &known,
                    )
                })
                .flatten()
                .map(|(most, _, _)| most);
            let limit = fewer(kind.at_most(), limit);
            // A reset arc alone on its place, no limit bounding it, waits
            // while a token it would take is busy.
            if kind.takes_every()
                && limit.is_none()
                && !self.follows(arc)
                && !self.shared(arc)
                && self.busy_match(
                    arc,
                    place,
                    self.busy
                        .for_arc(transition, arc, arc_slot(self.places, place)),
                )
            {
                return false;
            }
            let Some(choice) = self.candidates_bounded(arc, chosen, false, limit).next() else {
                return false;
            };
            chosen[arc] = Some(choice);
        }
        if self.limited {
            let counts: Vec<u32> = chosen
                .iter()
                .map(|chosen| chosen.as_ref().map_or(0, crate::limits::chosen_count))
                .collect();
            if crate::limits::whole_binding_fits(
                self.places,
                transition,
                &counts,
                |place| self.aside.taken.count(place),
                self.aside.reserved(),
            )
            .is_err()
            {
                return false;
            }
        }
        let mut fit = AmountsFit::Fit;
        if let Some(amounts) = given {
            let moves = amounts.given_by_function(&gave);
            let chosen = chosen.iter().map(Option::as_ref);
            if moves_nothing(self.places, transition, chosen, amounts.of_a_firing(&moves)) {
                return false;
            }
            // Above a most of its own, or past what a place allows, it holds the
            // transition back, which a search that looks at no limit goes on to
            // tell.
            let waits = !self.busy.passes_over_reads();
            let counted = self.aside.amounts();
            fit = amounts.of_a_firing(&moves).fit(self.places, counted, waits);
            match fit {
                AmountsFit::Fit => {}
                AmountsFit::Short if !self.limits => {}
                AmountsFit::NotMet | AmountsFit::Short => return false,
            }
            self.moves.replace(Some(moves));
        }
        let gave = self.moves.borrow();
        let gave = gave.as_ref().map(|moves| (moves, fit));
        after.iter().all(|&guard| self.passes(guard, chosen, gave))
    }

    /// Whether the binding function gives an amount, or is handed an arc of one.
    fn decides_by_amounts(&self) -> bool {
        let amounts = self.transition.amounts.as_deref();
        let gives = amounts.is_some_and(|amounts| !amounts.named.is_empty());
        let inputs = self
            .transition
            .binding
            .iter()
            .flat_map(|binding| &binding.inputs);
        let of_amounts = |asked: &_| matches!(asked, crate::binding_function::Asked::Amount(_));
        gives || inputs.into_iter().any(of_amounts)
    }

    /// The candidates of each arc the binding function decides once the engine
    /// chose `chosen`, in declaration order, where each has enough; `None` for no
    /// binding.
    ///
    /// Each is handed its candidates ([`candidates_decided`](Search::candidates_decided)).
    /// Where an arc of a number has fewer than its number, or an arc of all
    /// fewer than its `at least`, no answer could be enough: the
    /// function is not asked and the choice has no binding, whether or not
    /// tokens in use would make up the number.
    fn enough_to_decide(&self, chosen: &[Option<Chosen>]) -> Option<Vec<Vec<(usize, TokenId)>>> {
        let transition = self.transition;
        let binding = transition
            .binding
            .as_ref()
            .expect("the build checked a binding function");
        let handed: Vec<Vec<(usize, TokenId)>> = binding
            .decides
            .iter()
            .map(|&arc| self.candidates_decided(arc, chosen))
            .collect();
        for (&arc, free) in binding.decides.iter().zip(&handed) {
            let short = match transition.inputs[arc].1.count {
                Count::All { at_least, .. } => free.len() < at_least as usize,
                Count::One => free.is_empty(),
                Count::Number(number) => free.len() < number as usize,
            };
            if short {
                return None;
            }
        }
        Some(handed)
    }

    /// What the arcs the binding function decides take once the engine
    /// chose `chosen`: for each, in declaration order, the positions of its
    /// tokens, oldest first, of its candidates, `handed`
    /// ([`enough_to_decide`](Search::enough_to_decide)); and the amounts it gives.
    /// `None` for no binding. A designer's function is asked
    /// ([`answered`](Search::answered)).
    fn decided(
        &self,
        chosen: &[Option<Chosen>],
        handed: &[Vec<(usize, TokenId)>],
    ) -> Option<Decided> {
        let binding = self
            .transition
            .binding
            .as_ref()
            .expect("the build checked a binding function");
        if let Some(standard) = &binding.standard {
            if let [GivenFor::Amount(_)] = binding.gives[..] {
                let amounts = self.transition.amounts.as_deref().expect(HAS_AMOUNTS);
                let counted = self.aside.amounts();
                let fits = amounts.as_much_as_fits(self.places, counted, self.limits)?;
                return Some((Vec::new(), vec![fits]));
            }
            let tokens = self.standard(standard, handed, chosen)?;
            return Some((tokens, Vec::new()));
        }
        let (mut tokens, amounts) = self.answered(chosen, handed)?;
        tokens.sort_unstable_by_key(|&(arc, _)| arc);
        Some((tokens, amounts))
    }

    /// What the standard binding function `standard` answers once the
    /// engine chose `chosen`: for each arc it decides, in declaration order,
    /// the positions of the tokens it takes, the oldest of its candidates,
    /// `handed` in declaration order; `None` where nothing can move. A token
    /// goes to one arc.
    ///
    /// What fits an arc is what the default would let it take
    /// ([`take_all_limit_after`](crate::limits::take_all_limit_after)),
    /// beside what the engine's arcs take, the takes given the arcs before
    /// it, the leasts of those it has not, and the `at least` of each arc of
    /// all left to the default; every candidate where the limits are not
    /// looked at; and in either case no more than the arc's own most.
    fn standard(
        &self,
        standard: &crate::binding_function::Standard,
        handed: &[Vec<(usize, TokenId)>],
        chosen: &[Option<Chosen>],
    ) -> Option<Vec<(usize, Vec<usize>)>> {
        use crate::binding_function::StandardKind;
        use crate::shares::Sharer;
        let transition = self.transition;
        let binding = transition
            .binding
            .as_ref()
            .expect("the build checked a binding function");
        let decides = &binding.decides;
        let at_least = |arc: usize| match transition.inputs[arc].1.count {
            Count::All { at_least, .. } => at_least,
            _ => 0,
        };
        // What each arc takes, where known: the engine's picks, and each arc
        // of all left to the default at its least.
        let mut known: Vec<Option<u32>> = chosen
            .iter()
            .map(|chosen| chosen.as_ref().map(crate::limits::chosen_count))
            .collect();
        for (arc, &(_, kind)) in transition.inputs.iter().enumerate() {
            if kind.takes_every() && !decides.contains(&arc) {
                known[arc] = Some(at_least(arc));
            }
        }
        let aside: Vec<usize> = decides
            .iter()
            .map(|&arc| self.aside.taken.count(transition.inputs[arc].0))
            .collect();
        // The most that fits an arc beside what each it decides takes.
        let fits = |at: usize, taking: &[usize]| -> Option<usize> {
            if !self.limited {
                return None;
            }
            let mut counts = known.clone();
            for (&arc, &count) in decides.iter().zip(taking) {
                counts[arc] = Some(crate::place::count_u32(count));
            }
            crate::limits::take_all_limit_after(
                self.places,
                transition,
                decides[at],
                aside[at],
                self.aside.reserved(),
                &counts,
            )
            .map(|(most, _, _)| most as usize)
        };
        let place_of = |at: usize| transition.inputs[decides[at]].0;
        let arcs: Vec<Sharer> = (0..decides.len())
            .map(|at| Sharer {
                place: (0..at)
                    .find(|&first| place_of(first) == place_of(at))
                    .unwrap_or(at),
                candidates: handed[at].len(),
                least: at_least(decides[at]) as usize,
                most: (transition.inputs[decides[at]].1.at_most())
                    .map_or(usize::MAX, |most| most as usize),
            })
            .collect();
        let candidate = |at: usize, n: usize| handed[at][n].0;
        let shares = if standard.kind == StandardKind::EvenShares {
            crate::shares::even_shares(&arcs, candidate, fits)
        } else {
            crate::shares::declaration_order(&arcs, candidate, fits)
        }?;
        // Each arc's are in the order of its candidates, oldest first.
        Some(decides.iter().copied().zip(shares).collect())
    }

    /// The free tokens the filter of the arc at `arc`, which the binding
    /// function decides, accepts, as `(position, token)` oldest first: none
    /// an arc the engine picks chose in `chosen`, none set aside, none in
    /// use to an arc that takes, whatever the search counts, and on an arc
    /// that reaches, none whose nets lack what its reach needs.
    fn candidates_decided(&self, arc: usize, chosen: &[Option<Chosen>]) -> Vec<(usize, TokenId)> {
        let transition = self.transition;
        let (place, _) = transition.inputs[arc];
        let Some(slot) = arc_slot(self.places, place) else {
            return Vec::new();
        };
        let busy = Busy::launching().for_arc(transition, arc, Some(slot));
        let aside = self.aside.taken.of(place);
        let read = self.aside.read.of(place);
        let taken = self.chosen_beside(arc, chosen);
        let nets_matter = self.nets_matter(arc);
        self.tokens(arc, place, self.plain(arc))
            .filter(|&(at, _)| {
                taken.binary_search(&at).is_err()
                    && !holds(aside, at)
                    && !holds(read, at)
                    && busy.is_none_or(|busy| !busy.holds(slot, at))
                    && (!nets_matter || self.fits(arc, slot, at))
            })
            .collect()
    }

    /// What the binding function answers once the engine chose `chosen`:
    /// for each arc it gives, in the order of its gives, the arc and the
    /// positions of the tokens it answered there, oldest first; `None`
    /// where it says nothing can move, or where a survey it reads is short
    /// of its least.
    ///
    /// It is handed what it names: each arc the engine picks as a guard is
    /// handed it, the candidates of each arc it decides, `handed` in
    /// declaration order, with its place's level
    /// ([`level`](crate::limits::level)), what a survey it names reads of
    /// what the engine's picks leave, the level of each output arc's place
    /// and each parameter's value. Asked once of what it is handed in the
    /// working-out, and read from its notes after; what it fails with, a
    /// panic or an answer it should not give ([`judged`](Search::judged)),
    /// goes on marked as its failure
    /// ([`Failed`](crate::binding_function::Failed)).
    fn answered(
        &self,
        chosen: &[Option<Chosen>],
        candidates: &[Vec<(usize, TokenId)>],
    ) -> Option<Decided> {
        use crate::binding_function::Asked;
        let binding = self
            .transition
            .binding
            .as_ref()
            .expect("the build checked a binding function");
        let Bound { tokens, amounts } = self.asked_of(chosen, candidates)?;
        let decided = binding.gives.iter().filter_map(|gives| match gives {
            GivenFor::Amount(_) => None,
            GivenFor::Tokens(asked) => match binding.inputs[*asked] {
                Asked::Decided(arc) => Some(arc),
                _ => unreachable!("the build checked it gives the arcs it decides"),
            },
        });
        Some((decided.zip(tokens).collect(), amounts))
    }

    /// [`answered`](Search::answered), each arc's positions in the order of
    /// its gives.
    fn asked_of(
        &self,
        chosen: &[Option<Chosen>],
        candidates: &[Vec<(usize, TokenId)>],
    ) -> Option<Bound> {
        use crate::binding_function::Asked;
        let transition = self.transition;
        let binding = transition
            .binding
            .as_ref()
            .expect("the build checked a binding function");
        let function = transition
            .binding_function
            .as_ref()
            .expect("the build checked a binding function");
        let level_of = |place: PlaceId| {
            let took = transition
                .inputs
                .iter()
                .zip(chosen)
                .filter(|((at, kind), _)| *at == place && kind.consumes())
                .filter_map(|(_, chosen)| chosen.as_ref())
                .map(crate::limits::chosen_count)
                .sum::<u32>();
            crate::limits::level(
                self.places,
                transition,
                place,
                took as usize,
                self.aside.taken.count(place),
                self.aside.reserved(),
            )
        };
        let mut key: Vec<u64> = Vec::new();
        let mut handed: Vec<Handing> = Vec::with_capacity(binding.inputs.len());
        // What it is handed for each arc of an amount it names, in the order it
        // asks for them.
        let mut amounts: Vec<AnyAmountArc> = Vec::new();
        let figures = |key: &mut Vec<u64>, level: &crate::Level<i64>| {
            let figure = |value: Option<i64>| value.map_or(u64::MAX, |value| value.unsigned_abs());
            key.extend([
                figure(Some(level.amount)),
                figure(Some(level.out)),
                figure(Some(level.coming)),
                figure(Some(level.minimum)),
                figure(level.capacity),
                figure(Some(level.available)),
                figure(level.room),
            ]);
        };
        let positions = |key: &mut Vec<u64>, chosen: &Chosen| {
            let at = chosen.positions();
            key.push(at.len() as u64);
            key.extend(at.into_iter().map(|at| at as u64));
        };
        for input in &binding.inputs {
            match input {
                Asked::Arc(arc) => {
                    let read = match &chosen[*arc] {
                        Some(read) => read.clone(),
                        // A survey reads what the engine's picks leave.
                        None => self.candidates(*arc, chosen, false).next()?,
                    };
                    positions(&mut key, &read);
                    handed.push((Some(read), None));
                }
                Asked::Decided(arc) => {
                    let at = binding
                        .decides
                        .iter()
                        .position(|decided| decided == arc)
                        .expect("an arc it asks for as candidates is one it decides");
                    let free = Chosen::Many(candidates[at].clone());
                    let level = level_of(transition.inputs[*arc].0);
                    positions(&mut key, &free);
                    figures(&mut key, &level);
                    handed.push((Some(free), Some(level)));
                }
                Asked::Level(output) => {
                    let level = level_of(transition.outputs[*output]);
                    figures(&mut key, &level);
                    handed.push((None, Some(level)));
                }
                Asked::Amount(arc) => {
                    let all = transition.amounts.as_deref().expect(HAS_AMOUNTS);
                    let arc = all
                        .as_declared()
                        .handed(self.places, *arc, self.aside.amounts());
                    key.extend(arc.figures());
                    amounts.push(arc);
                    handed.push((None, None));
                }
                Asked::Param(_) => handed.push((None, None)),
            }
        }
        if let Some(answer) = self.notes.borrow().bound.get(&key) {
            return answer.clone();
        }
        let token = |arc: usize, at: usize| -> &dyn Any {
            let slot = arc_slot(self.places, transition.inputs[arc].0)
                .expect("a chosen token's place is in the net");
            &*slot.tokens[at].1
        };
        let mut of_amounts = amounts.iter();
        let inputs: Vec<BindingInput<'_>> = binding
            .inputs
            .iter()
            .zip(&handed)
            .map(|(input, (tokens, level))| match (input, tokens, level) {
                (Asked::Arc(arc), Some(Chosen::One(at, _)), _)
                    if transition.inputs[*arc].1.gives_one() =>
                {
                    BindingInput::One(token(*arc, *at))
                }
                (Asked::Arc(arc) | Asked::Decided(arc), Some(chosen), _) => {
                    let tokens = chosen
                        .positions()
                        .into_iter()
                        .map(|at| token(*arc, at))
                        .collect();
                    match level {
                        Some(level) => {
                            let limits = transition.inputs[*arc].1.limits();
                            BindingInput::Candidates(tokens, *level, limits)
                        }
                        None => BindingInput::Many(tokens),
                    }
                }
                (Asked::Level(_), _, Some(level)) => BindingInput::One(level),
                (Asked::Amount(_), _, _) => {
                    BindingInput::One(of_amounts.next().expect(HANDED).as_any())
                }
                (Asked::Param(name), _, _) => BindingInput::One(
                    &*param_slot(self.params, name)
                        .expect("the build checked the net has the parameter")
                        .value,
                ),
                _ => unreachable!("each name hands what the build found it is"),
            })
            .collect();
        let asked = catch_unwind(AssertUnwindSafe(|| {
            self.given(function, (&handed, &amounts), &inputs)
                .map(|given| self.judged(&handed, given))
        }));
        let answer = match asked {
            Ok(answer) => answer,
            Err(payload) => resume_unwind(Box::new(crate::binding_function::Failed(payload))),
        };
        self.notes.borrow_mut().bound.insert(key, answer.clone());
        answer
    }

    /// What `function`, the binding function, gives of `inputs`, which hand
    /// it `handed`: each token it answered by its position among the
    /// candidates of the arc it answered it for. Asked once of what it is
    /// handed in a piece of work, whichever transitions are given it
    /// ([`shared_answers`](crate::shared_answers)).
    fn given(
        &self,
        function: &crate::BindingFunction,
        (handed, amounts): (&[Handing], &[AnyAmountArc]),
        inputs: &[BindingInput<'_>],
    ) -> Given {
        use crate::binding_function::Asked;
        let transition = self.transition;
        let binding = transition
            .binding
            .as_ref()
            .expect("the build checked a binding function");
        let id = function.id().expect("a designer's function is asked");
        let ask = || {
            let answer = function.ask(inputs)?;
            let given = answer.into_iter().zip(&binding.gives);
            Some(
                given
                    .map(|(answered, gives)| match (answered, gives) {
                        (Answered::Amount(amount), _) => GivenPart::Amount(amount),
                        (Answered::Tokens(answered), GivenFor::Tokens(asked)) => {
                            let BindingInput::Candidates(tokens, ..) = &inputs[*asked] else {
                                unreachable!("the build checked it gives the arcs it decides")
                            };
                            let tokens: Vec<*const ()> = tokens
                                .iter()
                                .map(|&token| std::ptr::from_ref(token).cast::<()>())
                                .collect();
                            GivenPart::Tokens(found_among(&tokens, &answered))
                        }
                        _ => unreachable!("the build checked what it gives for each name"),
                    })
                    .collect(),
            )
        };
        let question = || {
            let mut amounts = amounts.iter();
            let parts = binding
                .inputs
                .iter()
                .zip(handed)
                .flat_map(|(input, (tokens, level))| {
                    let tokens = match input {
                        Asked::Arc(arc) | Asked::Decided(arc) => {
                            Some(tokens_of(self.places, transition, *arc, tokens.as_ref()))
                        }
                        Asked::Param(name) => Some(Part::Param(name.clone())),
                        Asked::Amount(_) => {
                            let figures = amounts.next().expect(HANDED).figures();
                            Some(Part::Amount(Box::new(figures)))
                        }
                        Asked::Level(_) => None,
                    };
                    let limits = match input {
                        Asked::Decided(arc) => {
                            let (at_least, at_most) = transition.inputs[*arc].1.limits();
                            Some(Part::Limits(at_least, at_most))
                        }
                        _ => None,
                    };
                    let level = level.map(Part::Level);
                    tokens.into_iter().chain(level).chain(limits)
                });
            let gives = binding.gives.iter().map(|gives| match gives {
                GivenFor::Tokens(asked) => *asked,
                GivenFor::Amount(_) => usize::MAX,
            });
            (parts.collect(), gives.collect())
        };
        let shared = &self.net.kept.shared_answers;
        shared.once(id, self.works(), question, ask)
    }

    /// Where each token the binding function answered stands, `given`
    /// giving each by its position among the candidates `handed` for its
    /// arc, arc by arc in the order of its gives: in the same order,
    /// ascending in each arc; of an answer that is cut to its arcs' limits
    /// ([`cut_to_limits`](crate::BindingFunction::cut_to_limits)), each arc's
    /// first, up to its most, and each amount no more than the smallest most of
    /// the arcs that move it.
    ///
    /// # Panics
    ///
    /// Where it answered a token it was not handed for that arc, or one
    /// token twice, or one token for two arcs: its error, which goes on to
    /// the caller as its panic does.
    fn judged(&self, handed: &[Handing], given: Vec<GivenPart>) -> Bound {
        use crate::binding_function::Asked;
        let transition = self.transition;
        let binding = transition
            .binding
            .as_ref()
            .expect("the build checked a binding function");
        let said = || {
            format!(
                "the binding function {:?} of transition {:?}",
                transition
                    .binding_function
                    .as_ref()
                    .map_or("", |function| function.own_name()),
                transition.name
            )
        };
        let function = transition.binding_function.as_ref();
        let cuts = function.is_some_and(|function| function.cuts());
        let mut taken = Marks::default();
        let mut judged = Vec::with_capacity(given.len());
        let mut amounts = Vec::new();
        for (found, gives) in given.into_iter().zip(&binding.gives) {
            let (found, asked) = match (found, *gives) {
                (GivenPart::Tokens(found), GivenFor::Tokens(asked)) => (found, asked),
                (GivenPart::Amount(amount), GivenFor::Amount(named)) => {
                    amounts.push((named, self.judged_amount(said, named, amount)));
                    continue;
                }
                _ => unreachable!("the build checked what it gives for each name"),
            };
            let Asked::Decided(arc) = binding.inputs[asked] else {
                unreachable!("the build checked it gives the arcs it decides");
            };
            let place = transition.inputs[arc].0;
            let slot = arc_slot(self.places, place).expect("an arc's place is in the net");
            let free = handed[asked]
                .0
                .as_ref()
                .map(Chosen::positions)
                .unwrap_or_default();
            let mut positions = Vec::with_capacity(found.len());
            for at in found {
                let Some(at) = at.map(|at| free[at]) else {
                    panic!(
                        "{} answered for input arc {:?} a token it was not handed for that arc, \
                         or one token twice; it answers some of the tokens it was handed, each \
                         once",
                        said(),
                        transition.input_names[arc]
                    );
                };
                if !taken.mark(place, at) {
                    panic!(
                        "{} answered one token for two arcs on place {:?}; a token is taken along \
                         one arc",
                        said(),
                        slot.meta.name
                    );
                }
                positions.push(at);
            }
            if let Some(number) = transition.inputs[arc].1.count.weight()
                && positions.len() != number as usize
            {
                let answered = positions.len();
                panic!(
                    "{} answered {answered} token{} for input arc {:?}, which takes {number}; it \
                     answers exactly the arc's number of the tokens it was handed",
                    said(),
                    if answered == 1 { "" } else { "s" },
                    transition.input_names[arc]
                );
            }
            // Judged whole and then cut, in the order the function gave them.
            if cuts && let Some(most) = transition.inputs[arc].1.at_most() {
                positions.truncate(most as usize);
            }
            positions.sort_unstable();
            judged.push(positions);
        }
        amounts.sort_unstable_by_key(|&(named, _)| named);
        // The whole answer is judged first.
        if cuts && let Some(all) = transition.amounts.as_deref() {
            for (named, amount) in &mut amounts {
                if let Some(most) = all.smallest_most(*named) {
                    *amount = amount.smaller(most);
                }
            }
        }
        Bound {
            tokens: judged,
            amounts: amounts.into_iter().map(|(_, amount)| amount).collect(),
        }
    }

    /// `amount`, what the binding function answered for the amount at `named`
    /// among those its transition's arcs name, as their places keep it; `said`
    /// names the function.
    ///
    /// # Panics
    ///
    /// Where it is not finite, or below 0, as for a token it was not handed.
    fn judged_amount(
        &self,
        said: impl Fn() -> String,
        named: usize,
        amount: AnyAmount,
    ) -> AnyAmount {
        let amounts = self.transition.amounts.as_deref().expect(HAS_AMOUNTS);
        match amount.moved() {
            Ok(amount) => amount,
            Err(why) => panic!(
                "{}: the amount {:?} it answered is {amount}: {why}",
                said(),
                amounts.named[named].name
            ),
        }
    }

    /// The positions the other arcs on the place of the arc at `arc` chose,
    /// ascending: no token serves two arcs.
    fn chosen_beside(&self, arc: usize, chosen: &[Option<Chosen>]) -> Vec<usize> {
        let inputs = &self.transition.inputs;
        let mut beside: Vec<usize> = chosen
            .iter()
            .enumerate()
            .filter(|&(other, _)| other != arc && inputs[other].0 == inputs[arc].0)
            .filter_map(|(_, chosen)| chosen.as_ref())
            .flat_map(Chosen::positions)
            .collect();
        beside.sort_unstable();
        beside
    }

    /// Notes that `tokens` more were looked at, for the tests to count.
    #[cfg_attr(not(test), allow(unused_variables, clippy::unused_self))]
    fn looked(&self, tokens: usize) {
        #[cfg(test)]
        {
            self.notes.borrow_mut().looks += tokens as u64;
        }
    }

    /// Whether every guard of `asked`, asked in order as the arc at `arc` has
    /// chosen, passes. A token that one asked of it alone refused is refused
    /// to every search of a count, and passed over from there on, but where
    /// a guard that names another arc comes before, so that each guard is
    /// asked what it was.
    fn all_pass(&self, asked: &[usize], arc: usize, chosen: &[Option<Chosen>]) -> bool {
        let mut alone = true;
        for &guard in asked {
            // One that names an amount may answer otherwise in the next search
            // of a count, whose level is another.
            let asked = &self.transition.asked[guard];
            let of_the_arc = asked.arcs().all(|named| named == arc);
            alone = alone && of_the_arc && asked.amounts().next().is_none();
            if self.passes(guard, chosen, None) {
                continue;
            }
            if alone && let Some(Chosen::One(at, _)) = &chosen[arc] {
                self.aside.refuse(arc, *at);
            }
            return false;
        }
        true
    }

    /// Whether the designer's guard at `guard` among the transition's
    /// passes what the arcs it names chose and the parameters it names as
    /// they stand: asked once of the same tokens in the working-out, and
    /// read from its notes after.
    ///
    /// `gave` is what the firing does at quantitative places, with whether that
    /// fits, where its binding function has given an amount that the guard
    /// depends on.
    fn passes(
        &self,
        guard: usize,
        chosen: &[Option<Chosen>],
        gave: Option<(&Moves, AmountsFit)>,
    ) -> bool {
        let asked = &self.transition.asked[guard];
        if let (Some((moves, fit)), Some(amounts)) = (gave, self.transition.amounts.as_deref()) {
            // None is asked of an amount that does not fit.
            let moving = amounts.of_a_firing(moves);
            if fit != AmountsFit::Fit
                && !moving.fit_a_guard(self.places, &asked.inputs, self.aside.amounts())
            {
                return true;
            }
        } else if self.amounts_fit != AmountsFit::Fit
            && let Some(amounts) = self.transition.amounts.as_deref()
            && !asked.amounts().all(|arc| {
                amounts
                    .as_declared()
                    .fits_at(self.places, arc, self.aside.amounts())
            })
        {
            return true;
        }
        let mut positions = Vec::new();
        for arc in asked.arcs() {
            match &chosen[arc] {
                Some(Chosen::One(at, _)) => positions.extend([1, *at as u64]),
                Some(Chosen::Many(list)) => {
                    positions.push(list.len() as u64);
                    positions.extend(list.iter().map(|&(at, _)| at as u64));
                }
                _ => positions.push(0),
            }
        }
        // An amount is no token: its question is known by its figures, which
        // the firings counted before change.
        let amounts = amounts_handed(
            self.places,
            self.transition,
            &asked.inputs,
            self.aside.amounts(),
            gave.map(|(moves, _)| moves),
        );
        positions.extend(amounts.iter().flat_map(AnyAmountArc::figures));
        let key = (guard, positions);
        if let Some(&said) = self.notes.borrow().said.get(&key) {
            return said;
        }
        let chose = |arc: usize| chosen[arc].as_ref();
        let said = self.net.kept.shared_answers.once(
            asked.function.id(),
            self.works(),
            || {
                let inputs = &asked.inputs;
                let handed = question(self.places, self.transition, inputs, chose, &amounts);
                (handed, Vec::new())
            },
            || {
                asked.function.passes(&handed(
                    (self.places, self.params),
                    self.transition,
                    &asked.inputs,
                    chose,
                    &amounts,
                ))
            },
        );
        self.notes.borrow_mut().said.insert(key, said);
        said
    }
}

/// The fewer of two bounds, each `None` for none.
pub(crate) fn fewer(one: Option<u32>, other: Option<u32>) -> Option<u32> {
    match (one, other) {
        (Some(one), Some(other)) => Some(one.min(other)),
        (one, other) => one.or(other),
    }
}

/// Why a transition whose function asks for an arc of an amount has amounts.
const HAS_AMOUNTS: &str = "the build found the arc among the transition's arcs of amounts";

/// Why [`amounts_handed`] has what each arc of an amount hands.
const HANDED: &str = "an amount is made for each arc of one that is asked for";

/// What a function that names `asked` is handed for each arc of `transition`
/// of an amount, in the order it asks for them, with the firings
/// `counted` before it in the enabling degree. Only where the firing's amounts
/// fit. `moves` is what the firing does there where its binding function gave an
/// amount.
pub(crate) fn amounts_handed(
    places: &[PlaceSlot],
    transition: &TransitionSlot,
    asked: &[AskedInput],
    counted: &CountedAmounts,
    moves: Option<&Moves>,
) -> Vec<AnyAmountArc> {
    let Some(amounts) = transition.amounts.as_deref() else {
        return Vec::new();
    };
    let amounts = amounts.of_a_firing(moves.unwrap_or(amounts.moves()));
    asked
        .iter()
        .filter_map(|input| match input {
            AskedInput::Amount(index) => Some(amounts.handed(places, *index, counted)),
            AskedInput::Given(named) => Some(AnyAmountArc::Given(amounts.given_as(*named))),
            AskedInput::Arc(_) | AskedInput::Param(_) => None,
        })
        .collect()
}

/// What [`handed`] hands a function that names `asked`, as a question that
/// two transitions may ask alike ([`shared_answers`](crate::shared_answers)).
pub(crate) fn question<'c>(
    places: &[PlaceSlot],
    transition: &TransitionSlot,
    asked: &[AskedInput],
    chosen: impl Fn(usize) -> Option<&'c Chosen>,
    amounts: &[AnyAmountArc],
) -> Vec<Part> {
    let mut amounts = amounts.iter();
    asked
        .iter()
        .map(|input| match input {
            AskedInput::Arc(arc) => tokens_of(places, transition, *arc, chosen(*arc)),
            AskedInput::Amount(_) | AskedInput::Given(_) => {
                Part::Amount(Box::new(amounts.next().expect(HANDED).figures()))
            }
            AskedInput::Param(name) => Part::Param(name.clone()),
        })
        .collect()
}

/// The tokens the arc at `arc` of `transition` chose, `chosen`, as a
/// question names them.
fn tokens_of(
    places: &[PlaceSlot],
    transition: &TransitionSlot,
    arc: usize,
    chosen: Option<&Chosen>,
) -> Part {
    let (place, _) = transition.inputs[arc];
    let window = places[place.0 as usize].meta.window;
    let tokens = match chosen {
        Some(Chosen::One(_, token)) => vec![*token],
        Some(Chosen::Many(list)) => list.iter().map(|&(_, token)| token).collect(),
        _ => Vec::new(),
    };
    Part::Tokens(window.map(|window| window.subnet), tokens)
}

/// What a designer's function of a transition's inputs is handed, one per
/// name it asks for, `asked`: each arc's tokens as `chosen` says the arc
/// chose them, each arc of an amount as `amounts` has it, and each
/// parameter's value as it stands. A guard's, asked as the search goes, and a
/// priority's, asked of a binding found.
pub(crate) fn handed<'a, 'c>(
    (places, params): (&'a [PlaceSlot], &'a [ParamSlot]),
    transition: &TransitionSlot,
    asked: &[AskedInput],
    chosen: impl Fn(usize) -> Option<&'c Chosen>,
    amounts: &'a [AnyAmountArc],
) -> Vec<GuardInput<'a>> {
    let mut amounts = amounts.iter();
    let token = |arc: usize, at: usize| -> &'a dyn Any {
        let slot = arc_slot(places, transition.inputs[arc].0)
            .expect("a chosen token's place is in the net");
        &*slot.tokens[at].1
    };
    asked
        .iter()
        .map(|input| match input {
            AskedInput::Arc(arc) => match chosen(*arc) {
                // An arc of one token hands it as it is, and an arc that
                // declares a list of 1 hands it in a list, as each hands the
                // transition function.
                Some(Chosen::One(at, _)) if transition.inputs[*arc].1.gives_one() => {
                    GuardInput::One(token(*arc, *at))
                }
                Some(Chosen::One(at, _)) => GuardInput::Many(vec![token(*arc, *at)]),
                Some(Chosen::Many(list)) => {
                    GuardInput::Many(list.iter().map(|&(at, _)| token(*arc, at)).collect())
                }
                _ => unreachable!("a function is asked once every arc it names chose"),
            },
            AskedInput::Amount(_) | AskedInput::Given(_) => {
                GuardInput::One(amounts.next().expect(HANDED).as_any())
            }
            AskedInput::Param(name) => GuardInput::One(
                &*param_slot(params, name)
                    .expect("the build checked the net has the parameter")
                    .value,
            ),
        })
        .collect()
}

/// Whether `marked` holds the position `at`; `None` holds none.
fn holds(marked: Option<&Marked>, at: usize) -> bool {
    marked.is_some_and(|marked| marked.holds(at))
}

/// What one name hands a binding function, before it is lent: an arc's
/// tokens by position, and a level.
type Handing = (Option<Chosen>, Option<crate::Level<i64>>);

/// Where each token a binding function answered for an arc, by its address
/// in `answered`, stands among those of the arc's candidates, `tokens`, as
/// [`Given`] says. Each token rests in an allocation of its own, one of a
/// type of no size too, so its address tells it from every other.
fn found_among<A: Copy + Ord>(tokens: &[A], answered: &[A]) -> Vec<Option<usize>> {
    let mut by_address: Vec<(A, usize)> = tokens.iter().copied().zip(0..).collect();
    by_address.sort_unstable();
    let mut used = vec![false; tokens.len()];
    answered
        .iter()
        .map(|wanted| {
            let found = by_address.binary_search_by(|(address, _)| address.cmp(wanted));
            let at = by_address[found.ok()?].1;
            (!std::mem::replace(&mut used[at], true)).then_some(at)
        })
        .collect()
}

/// The candidates of one arc, in the search's order: a list, a stream of
/// single tokens, or the sets of `n` of a stream of tokens in
/// lexicographic order of arrival, each made only as the search asks for
/// it, since there may be very many, and so that the filter is asked of a
/// token only once the search comes to it.
struct Candidates<'a> {
    list: std::vec::IntoIter<Chosen>,
    lazy: Option<Box<dyn Iterator<Item = Chosen> + 'a>>,
    sets: Option<Sets<'a>>,
}

/// The sets of `n` positions of a stream of tokens, in lexicographic
/// order, the stream read only as far as the next set needs.
struct Sets<'a> {
    source: Box<dyn Iterator<Item = (usize, TokenId)> + 'a>,
    /// The tokens read from the stream so far.
    tokens: Vec<(usize, TokenId)>,
    n: usize,
    /// The last set made, by index into `tokens`; `None` before the first.
    last: Option<Vec<usize>>,
    /// Whether every set was made.
    done: bool,
}

impl Sets<'_> {
    /// Whether `tokens` holds at least `len` tokens, reading on as needed.
    fn has(&mut self, len: usize) -> bool {
        while self.tokens.len() < len {
            match self.source.next() {
                Some(token) => self.tokens.push(token),
                None => return false,
            }
        }
        true
    }
}

impl<'a> Candidates<'a> {
    fn none() -> Candidates<'a> {
        Candidates::list(Vec::new())
    }

    fn list(list: Vec<Chosen>) -> Candidates<'a> {
        Candidates {
            list: list.into_iter(),
            lazy: None,
            sets: None,
        }
    }

    fn lazy(lazy: Box<dyn Iterator<Item = Chosen> + 'a>) -> Candidates<'a> {
        Candidates {
            list: Vec::new().into_iter(),
            lazy: Some(lazy),
            sets: None,
        }
    }

    fn sets(source: Box<dyn Iterator<Item = (usize, TokenId)> + 'a>, n: usize) -> Candidates<'a> {
        Candidates {
            list: Vec::new().into_iter(),
            lazy: None,
            sets: Some(Sets {
                source,
                tokens: Vec::new(),
                n,
                last: None,
                done: false,
            }),
        }
    }
}

impl Iterator for Candidates<'_> {
    type Item = Chosen;

    fn next(&mut self) -> Option<Chosen> {
        if let Some(lazy) = &mut self.lazy {
            return lazy.next();
        }
        let Some(sets) = &mut self.sets else {
            return self.list.next();
        };
        if sets.done {
            return None;
        }
        let n = sets.n;
        let next = match sets.last.take() {
            None => sets.has(n).then(|| (0..n).collect::<Vec<usize>>()),
            // The last index that can move on does, and those after it
            // follow it: index `i` moves where the stream holds a token for
            // its move and for each that follows.
            Some(last) => (0..n).rev().find_map(|i| {
                sets.has(last[i] + n - i + 1).then(|| {
                    let mut next = last.clone();
                    next[i] += 1;
                    for j in i + 1..n {
                        next[j] = next[j - 1] + 1;
                    }
                    next
                })
            }),
        };
        let Some(set) = next else {
            sets.done = true;
            return None;
        };
        let chosen = Chosen::Many(set.iter().map(|&at| sets.tokens[at]).collect());
        sets.last = Some(set);
        Some(chosen)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token(n: u64) -> (usize, TokenId) {
        (n as usize, TokenId(n))
    }

    #[test]
    fn the_sets_of_a_weight_come_in_lexicographic_order_of_arrival() {
        let sets: Vec<Vec<usize>> = Candidates::sets(Box::new((0..4).map(token)), 2)
            .map(|chosen| chosen.positions())
            .collect();
        assert_eq!(
            sets,
            [[0, 1], [0, 2], [0, 3], [1, 2], [1, 3], [2, 3]],
            "the two oldest first"
        );
        assert_eq!(Candidates::sets(Box::new((0..1).map(token)), 2).count(), 0);
        assert_eq!(Candidates::sets(Box::new((0..3).map(token)), 3).count(), 1);
    }

    // ----- how much a count looks at -------------------------------------------

    use crate::{Filter, Guard, Lent, NetBuilder, PlaceRef, ReadArc, SurveyArc, TakeArc};

    /// A place holding the numbers below `tokens`, with the key `n`, the
    /// number itself, and `one`, 1 for every token.
    fn stock(b: &mut NetBuilder, name: &str, tokens: u32) -> PlaceRef<u32> {
        let place = b.place::<u32>(name);
        b.key(place, "n", |token: &u32| i64::from(*token));
        b.key(place, "one", |_: &u32| 1_i64);
        b.seed(place, 0..tokens);
        place
    }

    /// `T`, of an auto-concurrency of `tokens`, taking one of as many tokens
    /// its arc's `filter` and its `guard` accept.
    fn degree(tokens: u32, filter: Option<Filter>, guard: Option<Guard>) -> Net {
        let mut b = NetBuilder::new();
        let s = stock(&mut b, "S", tokens);
        let arc = match filter {
            Some(filter) => TakeArc::new(s).filter(filter),
            None => TakeArc::new(s),
        };
        let mut t = b.transition("T", (arc.named("x"),), (), |_: Lent<u32>| ());
        t.inline().auto_concurrency(tokens);
        if let Some(guard) = guard {
            t.guard(guard);
        }
        b.build().expect("the net builds")
    }

    /// `T`, a batch transition of any number of times, or of `most` with an
    /// auto-concurrency of `tokens`, taking one token each time.
    fn batch(tokens: u32, filter: Option<Filter>, guard: Option<Guard>, most: Option<u32>) -> Net {
        let mut b = NetBuilder::new();
        let s = stock(&mut b, "S", tokens);
        let arc = match filter {
            Some(filter) => TakeArc::new(s).list_of(1).filter(filter),
            None => TakeArc::new(s).list_of(1),
        };
        let mut t = b.transition("T", (arc.named("x"),), (), |_: Vec<Lent<u32>>| ());
        t.inline().batch();
        if let Some(most) = most {
            t.batch_at_most(most.into()).auto_concurrency(tokens);
        }
        if let Some(guard) = guard {
            t.guard(guard);
        }
        b.build().expect("the net builds")
    }

    /// `T`, pairing a token of `S` with one of `R` by the key `key` of each,
    /// in one batch firing or as many firings.
    fn pairs(tokens: u32, key: &str, in_a_batch: bool) -> Net {
        let mut b = NetBuilder::new();
        let s = stock(&mut b, "S", tokens);
        let r = stock(&mut b, "R", tokens);
        let guard = Guard::same_key(("x", key), ("y", key));
        if in_a_batch {
            b.transition(
                "T",
                (
                    TakeArc::new(s).list_of(1).named("x"),
                    TakeArc::new(r).list_of(1).named("y"),
                ),
                (),
                |_: Vec<Lent<u32>>, _: Vec<Lent<u32>>| (),
            )
            .inline()
            .batch()
            .guard(guard);
        } else {
            b.transition(
                "T",
                (TakeArc::new(s).named("x"), TakeArc::new(r).named("y")),
                (),
                |_: Lent<u32>, _: Lent<u32>| (),
            )
            .inline()
            .auto_concurrency(tokens)
            .guard(guard);
        }
        b.build().expect("the net builds")
    }

    /// `T`, a batch transition of any number of times, or of `most` with an
    /// auto-concurrency of `tokens`, that takes one token of `S` each time
    /// and reads, through a survey arc with `filter`, the `rest` of them, or
    /// as many in `R`.
    fn surveyed(tokens: u32, filter: Option<Filter>, rest: bool, most: Option<u32>) -> Net {
        let mut b = NetBuilder::new();
        let s = stock(&mut b, "S", tokens);
        let r = stock(&mut b, "R", tokens);
        let survey = SurveyArc::new(if rest { s } else { r });
        let survey = match filter {
            Some(filter) => survey.filter(filter),
            None => survey,
        };
        let arcs = (TakeArc::new(s).list_of(1).named("x"), survey.named("rest"));
        let mut t = b.transition("T", arcs, (), |_: Vec<Lent<u32>>, _: Vec<&u32>| ());
        t.inline().batch();
        if let Some(most) = most {
            t.batch_at_most(most.into()).auto_concurrency(tokens);
        }
        b.build().expect("the net builds")
    }

    /// The enabling degree of the net's one transition and the times of the
    /// firing it would launch, and how many tokens the searches that count
    /// them looked at.
    fn counted(net: &Net) -> ((u32, u64), u64) {
        let slot = &net.transitions[0];
        let notes = RefCell::default();
        let launch =
            search_setting_aside(net, slot, Busy::launching(), &mut Aside::default(), &notes)
                .expect("it can launch");
        let (degree, fault) = net.degree_now(0, Some(&launch), &notes);
        assert!(fault.is_none(), "nothing fails");
        let looks = notes.borrow().looks;
        ((degree, launch.times), looks)
    }

    /// How many tokens the searches looked at that `token_in_use` made to
    /// tell what `Load` waits for: it takes a slip and a van, which its guard
    /// is asked of, and `reads` names the tokens other firings read.
    fn looked_at_to_tell(slips: &[u32], reads: &[(&str, u32)]) -> (u64, String) {
        let mut b = NetBuilder::new();
        let places = [("Slips", slips), ("Vans", &[1])].map(|(name, tokens)| {
            let place = b.place::<u32>(name);
            b.seed(place, tokens.iter().copied());
            place
        });
        for &(name, token) in reads {
            let at = places[usize::from(name == "Vans")];
            let read = ReadArc::new(at).filter(Filter::function(
                format!("is_{token}"),
                move |each: &u32| *each == token,
            ));
            b.transition(
                format!("Read {name}"),
                (read.named("one"),),
                (),
                |_: &u32| (),
            )
            .waits_for_launch();
        }
        let (slip, van) = (
            TakeArc::new(places[0]).named("slip"),
            TakeArc::new(places[1]).named("van"),
        );
        let both = Guard::function("both", ("slip", "van"), |_: &u32, _: &u32| true);
        let load = b
            .transition("Load", (slip, van), (), |_: Lent<u32>, _: Lent<u32>| ())
            .guard(both)
            .id();
        let mut net = b.build().expect("it builds");
        for &(name, _) in reads {
            let reader = net
                .transition_named(&format!("Read {name}"))
                .expect("a reader");
            net.fire(reader).expect("it can launch");
        }
        let index = load.0 as usize;
        let looks = |net: &Net| net.with_notes(index, |notes| notes.borrow().looks);
        assert!(net.kept_enabling(index).is_some());
        let before = looks(&net);
        let held = net.token_in_use(load).expect("it waits for a token");
        let crate::firing::Held::Read(place, ..) = held else {
            panic!("it waits for a token that is read")
        };
        (looks(&net) - before, net.place_name(place))
    }

    /// A transition that waits for one token and nothing else is searched
    /// for no further: the launch found no binding with that arc's free
    /// tokens. Where several are in use the search stops at the first arc
    /// no free token would do for.
    #[test]
    fn what_a_transition_waits_for_is_searched_for_no_further_than_it_must() {
        assert_eq!(
            looked_at_to_tell(&[1], &[("Slips", 1)]),
            (0, "Slips".to_owned())
        );
        // The slip in use, and no van is looked at.
        let both = [("Slips", 1), ("Vans", 1)];
        assert_eq!(looked_at_to_tell(&[1], &both), (1, "Slips".to_owned()));
        // The two slips and the van; then the two slips and the van again.
        assert_eq!(looked_at_to_tell(&[1, 2], &both), (6, "Vans".to_owned()));
    }

    /// An arc of every token with a most looks at no more tokens than that:
    /// what stands beyond it costs a search nothing.
    #[test]
    fn a_most_bounds_what_a_search_looks_at() {
        let looked = |most: Option<u32>| {
            let mut b = NetBuilder::new();
            let shelf = stock(&mut b, "Shelf", 1000);
            let mut cases = crate::ResetArc::new(shelf);
            if let Some(most) = most {
                cases = cases.at_most(most);
            }
            b.transition("Load", (cases.named("cases"),), (), |_: Vec<Lent<u32>>| ());
            let net = b.build().expect("it builds");
            counted(&net).1
        };
        assert_eq!((looked(None), looked(Some(5))), (1000, 5));
    }

    /// Working out how many times a batch firing does its transition, and an
    /// enabling degree, sets each firing's tokens aside and searches again:
    /// what was set aside, or a filter or a guard refused, is not gone
    /// through again at each search, nor what a survey would read listed at
    /// each, so twice the tokens is about twice the looks and not
    /// four or eight times as many.
    #[test]
    fn a_count_passes_over_what_it_set_aside_once() {
        type Case = (&'static str, fn(u32) -> Net, fn(u32) -> (u32, u32));
        fn lawful() -> Option<Filter> {
            Some(Filter::function("lawful", |_: &u32| true))
        }
        fn younger_half(n: u32) -> Guard {
            Guard::function("the younger half", ("x",), move |x: &u32| 2 * x >= n)
        }
        let cases: [Case; 27] = [
            (
                "a degree, a guard that refuses the older half",
                |n| degree(n, None, Some(younger_half(n))),
                |n| (n / 2, 1),
            ),
            (
                "a degree, a guard that refuses every second token",
                |n| {
                    let odd = Guard::function("odd", ("x",), |x: &u32| x % 2 == 1);
                    degree(n, None, Some(odd))
                },
                |n| (n / 2, 1),
            ),
            (
                "a batch, a guard that refuses the older half",
                |n| {
                    let younger = move |x: &[&u32]| 2 * x[0] >= n;
                    let guard = Guard::function("the younger half", ("x",), younger);
                    batch(n, None, Some(guard), None)
                },
                |n| (1, n / 2),
            ),
            (
                "a batch, a survey of what is left",
                |n| surveyed(n, None, true, None),
                |n| (1, n),
            ),
            (
                "a batch, a survey with a filter",
                |n| surveyed(n, lawful(), true, None),
                |n| (1, n),
            ),
            (
                "a batch, a survey of another place",
                |n| surveyed(n, None, false, None),
                |n| (1, n),
            ),
            (
                "a degree of batches, a survey of another place",
                |n| surveyed(n, None, false, Some(2)),
                |n| (n / 2, 2),
            ),
            (
                "a batch, a survey with a filter of another place",
                |n| surveyed(n, lawful(), false, None),
                |n| (1, n),
            ),
            (
                "a degree, a survey of another place",
                |n| {
                    let mut b = NetBuilder::new();
                    let s = stock(&mut b, "S", n);
                    let r = stock(&mut b, "R", n);
                    let arcs = (TakeArc::new(s).named("x"), SurveyArc::new(r).named("rest"));
                    b.transition("T", arcs, (), |_: Lent<u32>, _: Vec<&u32>| ())
                        .inline()
                        .auto_concurrency(n);
                    b.build().expect("the net builds")
                },
                |n| (n, 1),
            ),
            ("a batch", |n| batch(n, None, None, None), |n| (1, n)),
            (
                "a batch, a filter",
                |n| batch(n, lawful(), None, None),
                |n| (1, n),
            ),
            (
                "a batch, a guard",
                |n| {
                    let guard = Guard::function("lawful", ("x",), |_: &[&u32]| true);
                    batch(n, None, Some(guard), None)
                },
                |n| (1, n),
            ),
            (
                "a batch, pairs by a key",
                |n| pairs(n, "n", true),
                |n| (1, n),
            ),
            (
                "a batch, pairs by one value",
                |n| pairs(n, "one", true),
                |n| (1, n),
            ),
            (
                "a batch with a read arc",
                |n| {
                    let mut b = NetBuilder::new();
                    let s = stock(&mut b, "S", n);
                    let r = stock(&mut b, "R", 1);
                    b.transition(
                        "T",
                        (
                            TakeArc::new(s).list_of(1).named("x"),
                            ReadArc::new(r).named("y"),
                        ),
                        (),
                        |_: Vec<Lent<u32>>, _: &u32| (),
                    )
                    .inline()
                    .batch();
                    b.build().expect("the net builds")
                },
                |n| (1, n),
            ),
            ("a degree", |n| degree(n, None, None), |n| (n, 1)),
            (
                "a degree, a filter",
                |n| degree(n, lawful(), None),
                |n| (n, 1),
            ),
            (
                "a degree, a filter the index decides",
                |n| degree(n, Some(Filter::equal("one", 1)), None),
                |n| (n, 1),
            ),
            (
                "a degree, a filter that refuses every second token",
                |n| degree(n, Some(Filter::function("odd", |x: &u32| x % 2 == 1)), None),
                |n| (n / 2, 1),
            ),
            (
                "a degree, a guard",
                |n| {
                    let guard = Guard::function("lawful", ("x",), |_: &u32| true);
                    degree(n, None, Some(guard))
                },
                |n| (n, 1),
            ),
            (
                "a degree, the oldest token never taken",
                |n| {
                    let guard = Guard::function("not_the_oldest", ("x",), |x: &u32| *x > 0);
                    degree(n, None, Some(guard))
                },
                |n| (n - 1, 1),
            ),
            (
                "a degree, two arcs on one place",
                |n| {
                    let mut b = NetBuilder::new();
                    let s = stock(&mut b, "S", n);
                    b.transition(
                        "T",
                        (TakeArc::new(s).named("x"), TakeArc::new(s).named("y")),
                        (),
                        |_: Lent<u32>, _: Lent<u32>| (),
                    )
                    .inline()
                    .auto_concurrency(n);
                    b.build().expect("the net builds")
                },
                |n| (n / 2, 1),
            ),
            (
                "a degree, pairs by a key",
                |n| pairs(n, "n", false),
                |n| (n, 1),
            ),
            (
                "a degree, pairs by one value",
                |n| pairs(n, "one", false),
                |n| (n, 1),
            ),
            (
                "a degree of batches",
                |n| batch(n, None, None, Some(2)),
                |n| (n / 2, 2),
            ),
            (
                // Each batch firing's room is set aside once for them all.
                "a degree of batches, into a place with a capacity",
                |n| {
                    let mut b = NetBuilder::new();
                    let s = stock(&mut b, "S", n);
                    let out = b.place::<u32>("Out");
                    b.capacity(out, n);
                    b.transition(
                        "T",
                        (TakeArc::new(s).list_of(1).named("x"),),
                        (out.named("y").passing_on("x"),),
                        |x: Vec<Lent<u32>>| (x.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
                    )
                    .inline()
                    .batch()
                    .batch_at_most(2)
                    .auto_concurrency(n);
                    b.build().expect("the net builds")
                },
                |n| (n / 2, 2),
            ),
            (
                "a degree, into a place with a capacity",
                |n| {
                    let mut b = NetBuilder::new();
                    let s = stock(&mut b, "S", n);
                    let out = b.place::<u32>("Out");
                    b.capacity(out, n);
                    b.transition(
                        "T",
                        (TakeArc::new(s).named("x"),),
                        (out.named("y"),),
                        |x: Lent<u32>| (*x,),
                    )
                    .inline()
                    .auto_concurrency(n);
                    b.build().expect("the net builds")
                },
                |n| (n, 1),
            ),
        ];
        let mut grown = Vec::new();
        let whole = |(degree, times): (u32, u32)| (degree, u64::from(times));
        for (case, net, expected) in cases {
            let (answer, once) = counted(&net(150));
            assert_eq!(answer, whole(expected(150)), "{case}");
            let (answer, twice) = counted(&net(300));
            assert_eq!(answer, whole(expected(300)), "{case}");
            assert!(once >= 75, "{case}: looks are counted, {once}");
            if 2 * twice > 5 * once {
                grown.push(format!("{case}: {once} looks at 150, {twice} at 300"));
            }
        }
        assert!(grown.is_empty(), "{grown:#?}");
    }

    /// An address that counts how often it is compared.
    #[derive(Clone, Copy)]
    struct Compared<'a>(usize, &'a Cell<usize>);

    impl PartialEq for Compared<'_> {
        fn eq(&self, other: &Self) -> bool {
            self.cmp(other).is_eq()
        }
    }

    impl Eq for Compared<'_> {}

    impl PartialOrd for Compared<'_> {
        fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
            Some(self.cmp(other))
        }
    }

    impl Ord for Compared<'_> {
        fn cmp(&self, other: &Self) -> std::cmp::Ordering {
            self.1.set(self.1.get() + 1);
            self.0.cmp(&other.0)
        }
    }

    /// Each token a binding function answers is found by its address, not
    /// by comparing it with every token it was handed: in whatever order it
    /// answers, twice the tokens take not much more than twice as long. One
    /// it was not handed, or answered before, is found nowhere.
    #[test]
    fn what_a_binding_function_answers_is_found_by_address() {
        assert_eq!(
            found_among(&[30, 10, 20], &[20, 30, 20, 40, 10]),
            [Some(2), Some(0), None, None, Some(1)]
        );
        let compared = |tokens: usize| {
            let compared = Cell::new(0);
            // Addresses in no order, and answered newest first.
            let handed: Vec<Compared> = (0..tokens)
                .map(|n| Compared(n * 7919 % 10007, &compared))
                .collect();
            let answered: Vec<Compared> = handed.iter().rev().copied().collect();
            let found = found_among(&handed, &answered);
            assert!(found.into_iter().eq((0..tokens).rev().map(Some)));
            compared.get()
        };
        let (once, twice) = (compared(500), compared(1000));
        assert!(2 * twice <= 5 * once, "{once}, then {twice}");
    }
}
