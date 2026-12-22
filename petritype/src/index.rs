//! The key index: per key name, per value, the tokens that hold it (DESIGN
//! §8.3).
//!
//! What lets [`Net::query`] cost about what it finds. A filter that asks
//! keys for equality (`equal`, `one_of`, inside `all_of` too) asks the index
//! which tokens hold each one's values, starts from the one the fewest
//! tokens hold, and reads only those tokens; a scan of the
//! marking would read them all. [`Net::distinct_values`] reads the index
//! alone.
//!
//! # Keeping it right
//!
//! A token's key values are worked out once, as it lands, and kept beside
//! it in its place's queue ([`Queue::keys_at`](crate::place::Queue::keys_at))
//! and, while a firing holds it, in the place's keeping of it
//! ([`Taken`](crate::place::Taken)) (`rules/nets-and-tokens.md` 9). The
//! index is kept by those values, and every reader reads them there, so a
//! key function is asked once of a token as it stands:
//!
//! - a token **enters** a place through `insert_erased` (seeds, `put`,
//!   `extend`, `set_tokens`, the outputs of a firing, an import), its keys
//!   worked out first, and through a failed firing that puts back what it
//!   took, with the keys it was taken with;
//! - it **leaves** through a consuming arc at launch, `remove`, and the
//!   clearing `set_tokens` does, unindexed by the keys kept beside it;
//! - it **changes in place** through `replace`, whose new value's keys are
//!   worked out, the old ones read beside it;
//! - its inner nets change it, for a nested place whose key functions read
//!   them: `nested_scope`, and a firing or a reach into one of them. Where a
//!   net it carries changed, its keys are worked out again
//!   ([`stale_keys`], [`known_keys`]).
//!
//! A token's keys are worked out again once the call that changed its nets
//! is whole ([`Net::one_call`]), however many times it changed them, or by
//! the first read of them before that. Until then the token is in no
//! posting ([`stale_keys`]), and a search of the index reads it beside what
//! the postings hold ([`KeyIndex::all_in`]).
//!
//! A token whose keys could not be worked out again after such a change,
//! a key function panicking or giving a number that is not finite, rests
//! without keys (`rules/nets-and-tokens.md` 12): it keeps none, is in no
//! posting, and no use asks a key function of it, until a later change
//! works them out again.
//!
//! An import replaces every place and rebuilds the index from nothing. The
//! index is never saved: a marking carries values, and keys follow from
//! them.
//!
//! # Arcs with filters
//!
//! An input arc with a [filter](crate::TakeArc::filter) asks the index the one
//! question it was built to answer quickly: does this place hold a token the
//! filter accepts, and which is the first ([`first_match`])? For a filter
//! of equalities alone, the equality whose values the fewest tokens hold
//! gives the candidates, already in order of arrival, and the first of them that
//! the other equalities' postings also hold is the answer, found without
//! extracting a single key. A filter that asks more (an order, a designer's
//! function, whether a key is there) is asked of those candidates, or of
//! every token in queue order where it asks no equality. What the arc then
//! does goes through the same points as everything else: a token taken from
//! the middle of a place leaves it like one taken from the front.
//!
//! # Token order
//!
//! Each value's tokens are kept as `(PlaceId, Arrival)` in an ordered set, so
//! they come out in place order and, within a place, in the order the place
//! keeps them, which is the order they arrived in ([`Arrival`]), not that of
//! their ids, since a token passed on keeps its id. A posting finds its
//! token in the place by binary search on arrival.

use std::any::Any;
use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;

use crate::deep::Busy;
use crate::filter::{Filter, FilterOverAll, Query, Resolved, resolve};
use crate::ids::{PlaceId, TokenId};
use crate::keys::{KeyValue, Match, keys_at, match_of};
use crate::net::{Net, slot_of};
use crate::param::ParamSlot;
use crate::place::{Arrival, KeptKeys, PlaceMeta, PlaceSlot, Window};

/// One token's values, in its place's key order, `None` for a key it
/// lacks.
pub(crate) type KeyValues = Vec<Option<KeyValue>>;

/// The tokens holding one value of one key, in place order then order of
/// arrival.
type Postings = BTreeSet<(PlaceId, Arrival)>;

/// Every posting of one place.
fn within(place: PlaceId) -> std::ops::RangeInclusive<(PlaceId, Arrival)> {
    (place, Arrival(0))..=(place, Arrival(u64::MAX))
}

/// Per key name, per value, the tokens that hold it. See the module docs.
#[derive(Default)]
pub(crate) struct KeyIndex {
    /// Key name, then value, then the tokens. A value no token holds any more
    /// is removed, and so is a key with no values left, so every value here
    /// is held by at least one token.
    postings: HashMap<&'static str, HashMap<KeyValue, Postings>>,
}

impl KeyIndex {
    /// An empty index, for a net with no tokens yet.
    pub(crate) fn new() -> KeyIndex {
        KeyIndex::default()
    }

    /// Indexes a token that has just entered `place`, by its key values,
    /// worked out already or kept beside it. Nothing for a place without
    /// keys.
    pub(crate) fn enter_values(
        &mut self,
        meta: &PlaceMeta,
        place: PlaceId,
        arrival: Arrival,
        values: Option<&KeyValues>,
    ) {
        let (Some(keys), Some(values)) = (&meta.keys, values) else {
            return;
        };
        self.enter_values_of(keys.names.iter().copied(), values, place, arrival);
    }

    /// Unindexes a token that has left `place`, by the key values kept
    /// beside it: a token that rests without keys is in no posting, and no
    /// key function is asked as it leaves.
    pub(crate) fn left(
        &mut self,
        meta: &PlaceMeta,
        place: PlaceId,
        arrival: Arrival,
        before: Option<&KeyValues>,
    ) {
        let (Some(keys), Some(before)) = (&meta.keys, before) else {
            return;
        };
        self.leave_values(keys.names.iter().copied(), before, place, arrival);
    }

    /// The values of a token's keys worked out now, asking its place's key
    /// functions: what a fresh index is checked against. `None` for a place
    /// without keys.
    #[cfg(test)]
    pub(crate) fn worked_out(meta: &PlaceMeta, value: &dyn Any) -> Option<KeyValues> {
        meta.keys.as_ref().map(|keys| keys.values(value))
    }

    /// Reindexes a token whose key values were `before` and are now
    /// `after`: nothing where they are the same.
    pub(crate) fn changed(
        &mut self,
        meta: &PlaceMeta,
        place: PlaceId,
        arrival: Arrival,
        before: &KeyValues,
        after: &KeyValues,
    ) {
        let Some(keys) = &meta.keys else {
            return;
        };
        if after == before {
            return;
        }
        self.leave_values(keys.names.iter().copied(), before, place, arrival);
        self.enter_values_of(keys.names.iter().copied(), after, place, arrival);
    }

    /// Forgets everything: the start of an import, which refills every place.
    #[cfg(feature = "serde")]
    pub(crate) fn clear(&mut self) {
        self.postings.clear();
    }

    /// Adds one token to the postings of each of these values. A value no
    /// token held before is copied into the index.
    fn enter_values_of(
        &mut self,
        names: impl Iterator<Item = &'static str>,
        values: &[Option<KeyValue>],
        place: PlaceId,
        arrival: Arrival,
    ) {
        // A key the token lacks is in no posting.
        for (name, value) in names.zip(values) {
            let Some(value) = value else {
                continue;
            };
            let values = self.postings.entry(name).or_default();
            match values.get_mut(value) {
                Some(postings) => {
                    postings.insert((place, arrival));
                }
                None => {
                    values.insert(value.clone(), Postings::from([(place, arrival)]));
                }
            }
        }
    }

    /// Removes one token from the postings of each of these values.
    fn leave_values(
        &mut self,
        names: impl Iterator<Item = &'static str>,
        values: &[Option<KeyValue>],
        place: PlaceId,
        arrival: Arrival,
    ) {
        for (name, value) in names.zip(values) {
            let Some(value) = value else {
                continue;
            };
            let Entry::Occupied(mut values) = self.postings.entry(name) else {
                continue;
            };
            if let Some(postings) = values.get_mut().get_mut(value) {
                postings.remove(&(place, arrival));
                if postings.is_empty() {
                    values.get_mut().remove(value);
                }
            }
            if values.get().is_empty() {
                values.remove();
            }
        }
    }

    /// The first token of `place` in queue order that holds one of the
    /// values of every equality, with where it stands: [`first_resolved`]
    /// for a filter the index alone decides, once the place is known to
    /// declare keys.
    ///
    /// Asked of the postings alone. Per equality, the sets of the values it
    /// accepts; a key or an equality no token holds ends the question at
    /// once. The candidates are the tokens of this place holding the
    /// equality with the fewest tokens, walked in order of arrival per value
    /// until one is held by every other equality too; the earliest of those
    /// is the answer, and its position is found by binary search.
    fn first_in(
        &self,
        slot: &PlaceSlot,
        place: PlaceId,
        equalities: &[(&str, &[KeyValue])],
    ) -> Option<(usize, TokenId)> {
        // A token whose keys are to be worked out again is in no posting.
        if !slot.tokens.stale().is_empty() {
            return self.all_in(slot, place, equalities).next();
        }
        let held = self.held(equalities)?;
        let passes = |arrival: Arrival| passes(&held, place, arrival);
        let fewest = held
            .iter()
            .min_by_key(|sets| sets.iter().map(|postings| postings.len()).sum::<usize>())?;
        // A token the index names and the place does not hold is passed
        // over, and the next one asked: the answer is always a token that is
        // there.
        let (_, at) = fewest
            .iter()
            .filter_map(|postings| {
                postings
                    .range(within(place))
                    .map(|&(_, arrival)| arrival)
                    .filter(|&arrival| passes(arrival))
                    .find_map(|arrival| slot.tokens.find(arrival).map(|at| (arrival, at)))
            })
            .min_by_key(|&(arrival, _)| arrival)?;
        Some((at, slot.tokens[at].0))
    }

    /// Per equality, the postings of the values it accepts; `None` when a
    /// key or a whole equality is held by no token, which no token can then
    /// pass.
    fn held<'s>(&'s self, equalities: &[(&str, &[KeyValue])]) -> Option<Vec<Vec<&'s Postings>>> {
        let mut held: Vec<Vec<&Postings>> = Vec::with_capacity(equalities.len());
        for (key, accepted) in equalities {
            let values = self.postings.get(*key)?;
            let sets: Vec<&Postings> = accepted
                .iter()
                .filter_map(|value| values.get(value))
                .collect();
            if sets.is_empty() {
                return None;
            }
            held.push(sets);
        }
        Some(held)
    }

    /// Every token of `place` in queue order that holds one of the values
    /// of every equality, with where it stands: [`first_in`](KeyIndex::first_in)
    /// for them all, as the earlier arc of a `same_key` tries them, and the
    /// candidates of any filter with equalities in it.
    ///
    /// The candidates are the tokens of this place holding the equality
    /// with the fewest tokens, in order of arrival, each kept if every other
    /// equality holds it too and found by binary search. A token whose keys
    /// are to be worked out again is in no posting: it is a candidate too,
    /// its keys read as the walk comes to it. Lazy, so a firing that pairs
    /// its first candidate reads no further.
    fn all_in<'a>(
        &'a self,
        slot: &'a PlaceSlot,
        place: PlaceId,
        equalities: &[(&str, &[KeyValue])],
    ) -> Box<dyn Iterator<Item = (usize, TokenId)> + 'a> {
        let held = self.held(equalities).unwrap_or_default();
        let fewest = held
            .iter()
            .min_by_key(|sets| sets.iter().map(|postings| postings.len()).sum::<usize>());
        let mut arrivals: Vec<Arrival> = fewest
            .into_iter()
            .flatten()
            .flat_map(|postings| postings.range(within(place)).map(|&(_, arrival)| arrival))
            .collect();
        let stale = slot.tokens.stale();
        arrivals.extend(stale);
        // A value an equality names twice gives its tokens twice.
        arrivals.sort_unstable();
        arrivals.dedup();
        // What a token read here is asked, as the postings are.
        let asked: Vec<(String, Vec<KeyValue>)> = if stale.is_empty() {
            Vec::new()
        } else {
            equalities
                .iter()
                .map(|(key, accepted)| ((*key).to_owned(), accepted.to_vec()))
                .collect()
        };
        Box::new(
            arrivals
                .into_iter()
                .filter(move |&arrival| {
                    if !stale.contains(&arrival) {
                        return passes(&held, place, arrival);
                    }
                    slot.tokens.find(arrival).is_some_and(|at| {
                        asked.iter().all(|(key, accepted)| {
                            crate::keys::key_at(slot, at, key)
                                .is_some_and(|value| accepted.contains(&value))
                        })
                    })
                })
                // A token the index names and the place does not hold is
                // passed over, as in `first_in`.
                .filter_map(move |arrival| {
                    let at = slot.tokens.find(arrival)?;
                    Some((at, slot.tokens[at].0))
                }),
        )
    }

    /// The index a net with these places would have if it were built from
    /// nothing, every token's keys worked out afresh but for a token that
    /// rests without keys: what the incremental one is checked against.
    #[cfg(test)]
    pub(crate) fn rebuild(places: &[PlaceSlot]) -> KeyIndex {
        let mut index = KeyIndex::new();
        for (position, slot) in places.iter().enumerate() {
            let place = PlaceId(position as u32);
            for (at, (_, value)) in slot.tokens.iter().enumerate() {
                if slot.keys_at(at).is_none() {
                    continue;
                }
                let values = KeyIndex::worked_out(&slot.meta, &**value);
                index.enter_values(
                    &slot.meta,
                    place,
                    slot.tokens.arrival_at(at),
                    values.as_ref(),
                );
            }
        }
        index
    }

    /// Whether this index says what a fresh one would, the same postings,
    /// every place is in order of arrival, and every token's kept key
    /// values are its keys worked out afresh.
    #[cfg(test)]
    pub(crate) fn agrees_with(&self, places: &[PlaceSlot]) -> Result<(), String> {
        for (position, slot) in places.iter().enumerate() {
            for (at, (token, value)) in slot.tokens.iter().enumerate() {
                let fresh = KeyIndex::worked_out(&slot.meta, &**value);
                let kept = slot.keys_at(at);
                if kept.is_some() && kept != fresh.as_ref() {
                    return Err(format!(
                        "{token:?} in {:?} kept keys {kept:?}, worked out afresh {fresh:?}",
                        PlaceId(position as u32)
                    ));
                }
            }
        }
        let fresh = KeyIndex::rebuild(places);
        if self.postings != fresh.postings {
            return Err(format!(
                "postings differ:\n  kept:  {:?}\n  fresh: {:?}",
                self.postings, fresh.postings
            ));
        }
        if let Some(at) = places.iter().position(|slot| !slot.tokens.in_order()) {
            return Err(format!(
                "{:?} is out of order of arrival",
                PlaceId(at as u32)
            ));
        }
        Ok(())
    }
}

/// The first token of `place`, in queue order, that `filter` accepts, its
/// parameters read from `params`, with its position in the place: the
/// token an arc with a filter takes or hands over (DESIGN §8.3). `None`
/// when there is none, or no such place.
pub(crate) fn first_match(
    places: &[PlaceSlot],
    params: &[ParamSlot],
    index: &KeyIndex,
    place: PlaceId,
    filter: &Filter,
) -> Option<(usize, TokenId)> {
    first_resolved(places, index, place, &filter.resolve_in(params))
}

/// [`first_match`] for a filter already resolved against the net's
/// parameters, and perhaps [pinned](Resolved::pin) to another arc's token:
/// what the later arc of a `same_key` asks for each token tried. A filter
/// that asks keys
/// for equality alone costs one lookup; any other reads the place, from its
/// candidates when it has equalities.
pub(crate) fn first_resolved(
    places: &[PlaceSlot],
    index: &KeyIndex,
    place: PlaceId,
    resolved: &Resolved<'_>,
) -> Option<(usize, TokenId)> {
    let slot = places.get(place.0 as usize)?;
    if let Some(window) = slot.meta.window {
        return first_in_port(places, window, resolved);
    }
    if resolved.is_everything() {
        return slot.tokens.front().map(|(token, _)| (0, *token));
    }
    if resolved.by_index() && slot.meta.keys.is_some() {
        return index.first_in(slot, place, &resolved.equalities());
    }
    all_resolved(places, index, place, resolved).next()
}

/// Up to `most` tokens of `place` in queue order that `filter` accepts
/// (every token, for an arc without one), that `busy` does not hold and
/// that do not stand at a position in `aside`, as `(position, token)`: the
/// tokens an arc of several chooses, oldest first, and the tokens a least
/// or an inhibitor arc counts. For a filter over all, the tokens it chose
/// from the free ones, oldest first. Positions are as [`first_resolved`]
/// gives them, a window's in its port.
#[allow(clippy::too_many_arguments)]
pub(crate) fn free_matches(
    places: &[PlaceSlot],
    params: &[ParamSlot],
    index: &KeyIndex,
    place: PlaceId,
    filter: Option<&Filter>,
    busy: Option<Busy>,
    aside: &[usize],
    most: usize,
) -> Vec<(usize, TokenId)> {
    if let Some(over_all) = filter.and_then(Filter::over_all) {
        let mut chosen = over_all_matches(places, place, over_all, busy, aside);
        chosen.truncate(most);
        return chosen;
    }
    let resolved = resolve(filter, params);
    let slot = slot_of(places, place);
    all_resolved(places, index, place, &resolved)
        .filter(|&(at, _)| !aside.contains(&at))
        .filter(|&(at, _)| match (busy, slot) {
            (Some(busy), Some(slot)) => !busy.holds(slot, at),
            _ => true,
        })
        .take(most)
        .collect()
}

/// The tokens a filter over all chooses from the tokens of `place` that
/// `busy` does not hold and that do not stand at a position in `aside`,
/// handed to it oldest first, as `(position, token)` in queue order
/// whatever order it returned them in.
///
/// # Panics
///
/// When the filter returns a token it was not handed, or one twice, as
/// [`FilterOverAll::choose`] says; and when it panics itself.
fn over_all_matches(
    places: &[PlaceSlot],
    place: PlaceId,
    over_all: &FilterOverAll,
    busy: Option<Busy>,
    aside: &[usize],
) -> Vec<(usize, TokenId)> {
    let Some(slot) = slot_of(places, place) else {
        return Vec::new();
    };
    let free: Vec<usize> = (0..slot.tokens.len())
        .filter(|&at| !aside.contains(&at) && busy.is_none_or(|busy| !busy.holds(slot, at)))
        .collect();
    let handed: Vec<&dyn Any> = free
        .iter()
        .map(|&at| &*slot.tokens[at].1 as &dyn Any)
        .collect();
    over_all
        .choose(&handed)
        .into_iter()
        .map(|chosen| {
            let at = free[chosen];
            (at, slot.tokens[at].0)
        })
        .collect()
}

/// [`first_resolved`] for an arc that passes over busy tokens: the first
/// match, and when `busy` holds it, the first of the others in queue order
/// that it does not.
pub(crate) fn first_free_resolved(
    places: &[PlaceSlot],
    index: &KeyIndex,
    place: PlaceId,
    resolved: &Resolved<'_>,
    busy: Option<Busy>,
) -> Option<(usize, TokenId)> {
    let found = first_resolved(places, index, place, resolved)?;
    let Some(busy) = busy else {
        return Some(found);
    };
    let slot = slot_of(places, place)?;
    if !busy.holds(slot, found.0) {
        return Some(found);
    }
    all_resolved(places, index, place, resolved).find(|&(at, _)| !busy.holds(slot, at))
}

/// [`first_resolved`] for a window. Its tokens are its port's, indexed by
/// the subnet, so the question is the subnet's, about the port, the filter
/// resolved with this net's parameters, since it is this net's. Kept out of
/// line, so that a net without subnet places asks as it always has.
#[cold]
fn first_in_port(
    places: &[PlaceSlot],
    window: Window,
    resolved: &Resolved<'_>,
) -> Option<(usize, TokenId)> {
    let subnet = &places.get(window.subnet.0 as usize)?.subnet.as_deref()?.net;
    first_resolved(&subnet.places, &subnet.index, window.port, resolved)
}

/// Every token of `place` that `resolved` accepts, in queue order, with
/// where each stands: the candidates a source with a filter of its own
/// offers, or, for no filter, every token. A window's are its port's, asked
/// of its subnet's index. A filter with equalities in it is asked of the
/// candidates the index gives for them, and, unless the index alone
/// decides, of each candidate's keys and value; any other is asked of every
/// token. Nothing for no such place.
pub(crate) fn all_resolved<'a>(
    places: &'a [PlaceSlot],
    index: &'a KeyIndex,
    place: PlaceId,
    resolved: &'a Resolved<'_>,
) -> Box<dyn Iterator<Item = (usize, TokenId)> + 'a> {
    let Some(slot) = places.get(place.0 as usize) else {
        return Box::new(std::iter::empty());
    };
    if let Some(window) = slot.meta.window {
        let Some(subnet) = places
            .get(window.subnet.0 as usize)
            .and_then(|holder| holder.subnet.as_deref())
        else {
            return Box::new(std::iter::empty());
        };
        let subnet = &subnet.net;
        return all_resolved(&subnet.places, &subnet.index, window.port, resolved);
    }
    let every = slot
        .tokens
        .iter()
        .enumerate()
        .map(|(at, (token, _))| (at, *token));
    if resolved.is_everything() {
        return Box::new(every);
    }
    let accepts = move |at: usize| resolved.accepts(&keys_at(slot, at), &*slot.tokens[at].1);
    let equalities = resolved.equalities();
    if equalities.is_empty() || slot.meta.keys.is_none() {
        return Box::new(every.filter(move |&(at, _)| accepts(at)));
    }
    let candidates = index.all_in(slot, place, &equalities);
    if resolved.by_index() {
        return candidates;
    }
    Box::new(candidates.filter(move |&(at, _)| accepts(at)))
}

/// The tokens of `place` that `resolved` accepts, in queue order, with
/// where each stands, as [`all_resolved`] gives them, but asking
/// `accepts`, by the token's position, wherever that would ask the filter
/// of a token itself: what a search asks, reading what the working-out of
/// its transition noted. Lazy, so the search reads no further than it
/// needs. The iterator does not borrow `resolved`.
pub(crate) fn matching<'a>(
    places: &'a [PlaceSlot],
    index: &'a KeyIndex,
    place: PlaceId,
    resolved: &Resolved<'_>,
    accepts: impl Fn(usize) -> bool + 'a,
) -> Box<dyn Iterator<Item = (usize, TokenId)> + 'a> {
    let Some(slot) = places.get(place.0 as usize) else {
        return Box::new(std::iter::empty());
    };
    if let Some(window) = slot.meta.window {
        let Some(subnet) = places
            .get(window.subnet.0 as usize)
            .and_then(|holder| holder.subnet.as_deref())
        else {
            return Box::new(std::iter::empty());
        };
        let subnet = &subnet.net;
        return matching(
            &subnet.places,
            &subnet.index,
            window.port,
            resolved,
            accepts,
        );
    }
    let every = slot
        .tokens
        .iter()
        .enumerate()
        .map(|(at, (token, _))| (at, *token));
    if resolved.is_everything() {
        return Box::new(every);
    }
    let equalities = resolved.equalities();
    if equalities.is_empty() || slot.meta.keys.is_none() {
        return Box::new(every.filter(move |&(at, _)| accepts(at)));
    }
    let candidates = index.all_in(slot, place, &equalities);
    if resolved.by_index() {
        return candidates;
    }
    Box::new(candidates.filter(move |&(at, _)| accepts(at)))
}

/// Whether the token of `place` that arrived at `arrival` is held by some
/// set of every equality: the postings alone decide, no key is extracted.
fn passes(held: &[Vec<&Postings>], place: PlaceId, arrival: Arrival) -> bool {
    held.iter().all(|sets| {
        sets.iter()
            .any(|postings| postings.contains(&(place, arrival)))
    })
}

/// [`first_match`] by reading the place front to back and asking the
/// filter of each token, its keys worked out afresh: what the indexed
/// answer is checked against.
#[cfg(test)]
pub(crate) fn first_match_scan(
    places: &[PlaceSlot],
    params: &[ParamSlot],
    place: PlaceId,
    filter: &Filter,
) -> Option<(usize, TokenId)> {
    let slot = slot_of(places, place)?;
    let resolved = filter.resolve_in(params);
    let fresh = |value: &dyn Any| {
        slot.meta
            .keys
            .as_ref()
            .map_or_else(crate::keys::Keys::default, |keys| keys.keys(value))
    };
    slot.tokens
        .iter()
        .position(|(_, value)| resolved.accepts(&fresh(&**value), &**value))
        .map(|at| (at, slot.tokens[at].0))
}

/// Marks the keys of the token at `at` of `slot` to be worked out again, a
/// net it carries having changed (`rules/nets-and-tokens.md` 9), and takes
/// the token out of `index`, where it was under `place`, the place's id in
/// `net`, the net that holds it. Nothing for a place that declares no keys.
///
/// Whether it did, with the failure a read met since the keys were last to
/// be worked out, if one did and it is not told yet: the caller keeps both
/// for the end of its call ([`Net::keys_changed`]).
pub(crate) fn stale_keys(
    slot: &mut PlaceSlot,
    index: &mut KeyIndex,
    net: crate::ids::NetId,
    place: PlaceId,
    at: usize,
) -> (bool, Option<crate::KeyRefused>) {
    if slot.meta.keys.is_none() {
        return (false, None);
    }
    let arrival = slot.tokens.arrival_at(at);
    let before = slot.tokens.set_keys(at, KeptKeys::stale(net, place));
    index.left(&slot.meta, place, arrival, before.indexed());
    (true, before.untold_failure())
}

/// Keeps the keys of the token that arrived at `arrival` in `slot`, which a
/// read or the end of a call worked out again, as known, and indexes the
/// token by them in `index`, under `place`, the place's id in the net that
/// holds it. One whose keys failed rests without keys, in no posting. No key
/// function is asked: keys no read has worked out stay to be worked out.
fn known_keys(slot: &mut PlaceSlot, index: &mut KeyIndex, place: PlaceId, arrival: Arrival) {
    let Some(at) = slot.tokens.find(arrival) else {
        return;
    };
    let Some(worked) = slot.tokens.kept_at(at).and_then(KeptKeys::settled) else {
        return;
    };
    index.enter_values(&slot.meta, place, arrival, worked.as_ref());
    slot.tokens.set_keys(at, KeptKeys::Known(worked));
}

/// How many values each key has, never the values or the tokens: a net's
/// `Debug` does not print its marking in bulk.
impl fmt::Debug for KeyIndex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let values: BTreeMap<&str, usize> = self
            .postings
            .iter()
            .map(|(name, values)| (*name, values.len()))
            .collect();
        f.debug_struct("KeyIndex").field("values", &values).finish()
    }
}

impl Net {
    /// Keeps as known, and indexes, every key of this net's own tokens that
    /// was worked out again since a net its token carries changed
    /// ([`known_keys`]).
    pub(crate) fn index_worked_out(&mut self) {
        for (position, slot) in self.places.iter_mut().enumerate() {
            let arrivals: Vec<Arrival> = slot.tokens.stale().iter().copied().collect();
            for arrival in arrivals {
                known_keys(slot, &mut self.index, PlaceId(position as u32), arrival);
            }
        }
    }

    /// [`Net::query`] once the query is known to be one it answers: from
    /// the index where the filter has equalities, by reading the covered
    /// places otherwise.
    pub(crate) fn query_indexed(&self, query: &Query) -> Vec<Match> {
        let mut found = Vec::new();
        self.visit_matches(query, |slot, place, at| {
            let (token, value) = &slot.tokens[at];
            let keys = keys_at(slot, at);
            found.push(match_of(
                slot,
                place,
                *token,
                &**value,
                keys,
                self.label_limit,
            ));
        });
        found
    }

    /// [`Net::query_ids`] once the query is known to be one it answers: the
    /// same tokens as [`query_indexed`](Net::query_indexed), with nothing
    /// rendered.
    pub(crate) fn query_ids_indexed(&self, query: &Query) -> Vec<(PlaceId, TokenId)> {
        let mut found = Vec::new();
        self.visit_matches(query, |slot, place, at| {
            found.push((place, slot.tokens[at].0));
        });
        found
    }

    /// Calls `found` with each token `query` keeps, in place order then
    /// token order: its place's slot (its port's, for a window), the place,
    /// and where the token stands in the slot. A place the filter does not
    /// take part in ([`Filter::takes_part`]) contributes nothing.
    fn visit_matches(&self, query: &Query, mut found: impl FnMut(&PlaceSlot, PlaceId, usize)) {
        let resolved = resolve(query.filter.as_ref(), &self.params);
        for (position, own) in self.places.iter().enumerate() {
            let place = PlaceId(position as u32);
            if !query.covers(place, &own.meta.name)
                || query
                    .filter
                    .as_ref()
                    .is_some_and(|filter| !filter.takes_part(&own.meta))
            {
                continue;
            }
            // A window's tokens are its port's.
            let Some(slot) = slot_of(&self.places, place) else {
                continue;
            };
            for (at, _) in all_resolved(&self.places, &self.index, place, &resolved) {
                found(slot, place, at);
            }
        }
    }

    /// [`Net::distinct_values`], from the index: each value's first token in
    /// the places asked about, ordered by place and then by where it stands
    /// in its place.
    pub(crate) fn distinct_indexed(&self, key: &str, only: Option<&[PlaceId]>) -> Vec<KeyValue> {
        // A token whose keys are to be worked out again is in no posting:
        // each place is read.
        let unindexed = (0..self.places.len()).any(|at| {
            slot_of(&self.places, PlaceId(at as u32))
                .is_some_and(|slot| !slot.tokens.stale().is_empty())
        });
        if unindexed {
            return crate::keys::distinct_scan(&self.places, key, only);
        }
        // The places to look in, in place order, or every place.
        let only: Option<Vec<PlaceId>> = only.map(|only| {
            let mut only = only.to_vec();
            only.sort_unstable();
            only.dedup();
            only
        });
        let values = self.index.postings.get(key);
        let mut firsts: Vec<((PlaceId, u64), &KeyValue)> =
            Vec::with_capacity(values.map_or(0, HashMap::len));
        // Each window's values, from its subnet's index about the port,
        // first: a value may then be found in this net's places too, and
        // only its earliest place counts.
        let mut windows = false;
        for (position, slot) in self.places.iter().enumerate() {
            let Some(window) = slot.meta.window else {
                continue;
            };
            let place = PlaceId(position as u32);
            if only
                .as_ref()
                .is_some_and(|only| only.binary_search(&place).is_err())
            {
                continue;
            }
            let Some(subnet) = self.places[window.subnet.0 as usize].subnet.as_deref() else {
                continue;
            };
            let Some(held) = subnet.net.index.postings.get(key) else {
                continue;
            };
            for (value, postings) in held {
                let rank = subnet.net.earliest(postings, window.port);
                if rank != u64::MAX {
                    firsts.push(((place, rank), value));
                    windows = true;
                }
            }
        }
        for (value, postings) in values.into_iter().flatten() {
            let first = match &only {
                None => postings
                    .first()
                    .map(|&(place, _)| (place, self.earliest(postings, place))),
                Some(only) => only.iter().find_map(|&place| {
                    let rank = self.earliest(postings, place);
                    (rank != u64::MAX).then_some((place, rank))
                }),
            };
            if let Some(first) = first {
                firsts.push((first, value));
            }
        }
        firsts.sort_unstable_by_key(|(first, _)| *first);
        if !windows {
            return firsts.into_iter().map(|(_, value)| value.clone()).collect();
        }
        let mut seen: HashSet<&KeyValue> = HashSet::with_capacity(firsts.len());
        firsts
            .into_iter()
            .filter(|(_, value)| seen.insert(*value))
            .map(|(_, value)| value.clone())
            .collect()
    }

    /// Where the first of these tokens stands in `place`, as a number that
    /// orders the tokens of that one place: its arrival; `u64::MAX` if none
    /// is there.
    fn earliest(&self, postings: &Postings, place: PlaceId) -> u64 {
        postings
            .range(within(place))
            .next()
            .map_or(u64::MAX, |(_, arrival)| arrival.0)
    }

    /// Whether the index agrees with one built afresh from the marking.
    #[cfg(test)]
    pub(crate) fn index_agrees(&self) -> Result<(), String> {
        self.index.agrees_with(&self.places)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::{distinct_scan, query_scan};
    use crate::test_support::Waiting;
    use crate::{Command, KeyValue, Lent, NetBuilder, PlaceRef, ResetArc, TakeArc};

    #[derive(Debug, Clone, PartialEq)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    struct Animal {
        name: String,
        class: String,
        legs: i64,
    }

    fn animal(name: &str, class: &str, legs: i64) -> Animal {
        Animal {
            name: name.to_owned(),
            class: class.to_owned(),
            legs,
        }
    }

    #[derive(Debug)]
    struct Broken;

    impl std::fmt::Display for Broken {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("broken")
        }
    }

    impl std::error::Error for Broken {}

    fn declare_keys(b: &mut NetBuilder, place: PlaceRef<Animal>) {
        b.key(place, "name", |a: &Animal| a.name.clone());
        b.key(place, "class", |a: &Animal| a.class.clone());
        b.key(place, "legs", |a: &Animal| a.legs);
    }

    /// `Field` and `Barn` declare keys, `Pen` does not; transitions that
    /// take one, take every token, rename (a new token back in its place, so a key
    /// changes) and fail, and keyed ones that take a bird, shear a mammal
    /// (changing a key) and fail on a bird, restoring it.
    struct Farm {
        net: Net,
        field: PlaceRef<Animal>,
        barn: PlaceRef<Animal>,
        pen: PlaceRef<Animal>,
    }

    fn farm() -> Farm {
        let mut b = NetBuilder::new();
        let field = b.place::<Animal>("Field");
        let barn = b.place::<Animal>("Barn");
        let pen = b.place::<Animal>("Pen");
        declare_keys(&mut b, field);
        declare_keys(&mut b, barn);
        #[cfg(feature = "serde")]
        for place in [field, barn, pen] {
            b.serializable(place);
        }
        b.seed(
            field,
            [
                animal("Hen", "Bird", 2),
                animal("Cow", "Mammal", 4),
                animal("Duck", "Bird", 2),
            ],
        );
        b.seed(barn, [animal("Cat", "Mammal", 4)]);
        b.seed(pen, [animal("Pig", "Mammal", 4)]);
        // The tests write every place from outside, by every method.
        b.exposed();
        b.transition(
            "Move",
            (TakeArc::new(field).named("field"),),
            (barn.named("barn").passing_on("field"),),
            |a: Lent<Animal>| (a.pass_on(),),
        );
        b.transition(
            "Herd",
            (ResetArc::new(field).at_least(1).named("field"),),
            (pen.named("pen").passing_on("field"),),
            |all: Vec<Lent<Animal>>| (all.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
        );
        b.transition(
            "Rename",
            (TakeArc::new(barn).named("barn"),),
            (barn.named("barn"),),
            |a: Lent<Animal>| {
                let mut a = (*a).clone();
                a.name.push('!');
                a.legs += 1;
                (a,)
            },
        );
        b.transition(
            "Fail",
            (TakeArc::new(barn).named("barn"),),
            (field.named("field"),),
            |_: Lent<Animal>| -> Result<(Animal,), Broken> { Err(Broken) },
        );
        b.transition(
            "Pick",
            (TakeArc::new(field)
                .filter(Filter::equal("class", "Bird"))
                .named("field"),),
            (barn.named("barn").passing_on("field"),),
            |a: Lent<Animal>| (a.pass_on(),),
        );
        b.transition(
            "Shear",
            (TakeArc::new(barn)
                .filter(Filter::equal("class", "Mammal"))
                .named("barn"),),
            (barn.named("barn"),),
            |a: Lent<Animal>| {
                let mut a = (*a).clone();
                a.name.push('~');
                a.legs -= 1;
                (a,)
            },
        );
        b.transition(
            "Drop a bird",
            (TakeArc::new(barn)
                .filter(Filter::equal("class", "Bird"))
                .named("barn"),),
            (field.named("field"),),
            |_: Lent<Animal>| -> Result<(Animal,), Broken> { Err(Broken) },
        );
        let mut net = b.build().expect("the farm builds");
        // Every transition fires only when a test fires it by name.
        let all: Vec<_> = net.transitions().map(|(id, _)| id).collect();
        for transition in all {
            net.switch_off(transition).unwrap();
        }
        Farm {
            net,
            field,
            barn,
            pen,
        }
    }

    fn fire(net: &mut Net, name: &str) -> Result<(), crate::NetError> {
        let transition = net.transition_named(name).expect("a transition");
        net.switch_on(transition)?;
        let fired = net.fire_and_wait(transition);
        net.switch_off(transition)?;
        fired
    }

    /// The index agrees with one built afresh, and the indexed answers with
    /// the scanning ones, for a spread of filters and every key.
    fn check(net: &Net) {
        net.index_agrees().unwrap();
        let places: Vec<PlaceId> = net.places().map(|(id, _)| id).collect();
        let mut queries = vec![
            Query::new(),
            Query::from(Filter::equal("class", "Nothing")),
            Query::from(Filter::equal("nope", "Bird")),
            Query::from(Filter::one_of("legs", [2, 4])),
            Query::from(Filter::one_of(
                "legs",
                [KeyValue::Int(2), KeyValue::Str("4".into())],
            )),
            Query::from(Filter::one_of("class", ["Bird", "Bird"])),
            Query::from(Filter::equal("class", "Mammal")).with_prefix("B"),
            Query::new().with_prefix("P"),
            Query::from(Filter::not_equal("class", "Bird")),
            Query::from(Filter::greater_than("legs", 2)),
            Query::from(Filter::all_of([
                Filter::equal("class", "Mammal"),
                Filter::at_most("legs", 4),
            ])),
            Query::from(Filter::present("name")),
            Query::from(Filter::absent("name")),
            Query::from(Filter::function("short", |a: &Animal| a.name.len() <= 3)),
        ];
        for key in ["name", "class", "legs"] {
            for value in distinct_scan(&net.places, key, None) {
                queries.push(Query::from(Filter::equal(key, value.clone())));
                queries.push(
                    Query::from(Filter::all_of([
                        Filter::equal(key, value.clone()),
                        Filter::one_of("class", ["Bird", "Mammal"]),
                    ]))
                    .in_places(places[..2].iter().copied()),
                );
            }
        }
        for query in &queries {
            let scanned = query_scan(&net.places, &net.params, net.label_limit, query);
            assert_eq!(
                net.query(query).map_err(|refused| refused.to_string()),
                scanned.map_err(|refused| refused.to_string()),
                "{query:?}"
            );
            // What an arc with a filter would choose, from the index and by reading
            // the place front to back.
            let Some(filter) = &query.filter else {
                continue;
            };
            for &place in &places {
                assert_eq!(
                    first_match(&net.places, &net.params, &net.index, place, filter),
                    first_match_scan(&net.places, &net.params, place, filter),
                    "{filter:?} in {place:?}"
                );
            }
        }
        for key in ["name", "class", "legs", "nope"] {
            assert_eq!(
                net.distinct_values(key, None),
                distinct_scan(&net.places, key, None),
                "{key}"
            );
            for place in &places {
                let only = [*place];
                assert_eq!(
                    net.distinct_values(key, Some(&only)),
                    distinct_scan(&net.places, key, Some(&only)),
                    "{key} in {place:?}"
                );
            }
        }
    }

    #[test]
    fn the_index_follows_every_kind_of_change() {
        let Farm {
            mut net,
            field,
            barn,
            pen,
        } = farm();
        check(&net);

        let fox = net.put(field, animal("Fox", "Mammal", 4));
        check(&net);
        net.extend(barn, [animal("Owl", "Bird", 2), animal("Bee", "Insect", 6)]);
        check(&net);
        net.replace(field, fox, animal("Vixen", "Mammal", 3))
            .unwrap();
        check(&net);
        net.remove(field.id(), fox).unwrap();
        check(&net);
        net.set_tokens(barn, [animal("Rat", "Mammal", 4)]);
        check(&net);
        net.set_tokens(pen, [animal("Goat", "Mammal", 4)]);
        check(&net);

        fire(&mut net, "Move").unwrap();
        check(&net);
        fire(&mut net, "Rename").unwrap();
        check(&net);
        fire(&mut net, "Herd").unwrap();
        check(&net);
        assert_eq!(net.count(field.id()), 0);
        fire(&mut net, "Fail").expect_err("the function fails, the token goes back");
        check(&net);

        net.apply(Command::put(field, animal("Elk", "Mammal", 4)))
            .unwrap();
        check(&net);

        // Launched and landed in separate calls.
        let rename = net.transition_named("Rename").unwrap();
        net.switch_on(rename).unwrap();
        let firing = net.launch_by_hand(rename).unwrap();
        check(&net);
        net.land(firing.run()).unwrap();
        check(&net);
    }

    /// The arcs with filters move tokens through the same points as the plain
    /// ones: a token taken from the middle leaves the index, one sheared
    /// comes back new and is indexed again, and one a failed firing took
    /// goes back where it stood, in order of arrival, and into the index.
    #[test]
    fn the_index_follows_the_keyed_arcs() {
        let Farm {
            mut net,
            field,
            barn,
            ..
        } = farm();
        net.set_tokens(
            field,
            [
                animal("Cow", "Mammal", 4),
                animal("Hen", "Bird", 2),
                animal("Ram", "Mammal", 4),
                animal("Duck", "Bird", 2),
            ],
        );
        check(&net);

        fire(&mut net, "Shear").unwrap();
        check(&net);
        fire(&mut net, "Pick").unwrap();
        check(&net);
        let names: Vec<String> = net
            .query(&Query::new().in_places([field.id()]))
            .unwrap()
            .into_iter()
            .map(|found| found.keys.get("name").unwrap().to_string())
            .collect();
        assert_eq!(names, ["Cow", "Ram", "Duck"], "the hen, from between them");

        fire(&mut net, "Pick").unwrap();
        check(&net);

        // The barn holds Cat~ (sheared), Hen, Duck; a failing pick of a bird
        // puts the hen back behind the cat, where it stood.
        let before: Vec<TokenId> = net.tokens(barn.id()).map(|(token, _)| token).collect();
        fire(&mut net, "Drop a bird").expect_err("the function fails, the hen goes back");
        check(&net);
        let after: Vec<TokenId> = net.tokens(barn.id()).map(|(token, _)| token).collect();
        assert_eq!(after, before, "the hen is where it was, with its id");
        let birds = Filter::equal("class", "Bird");
        assert_eq!(
            first_match(&net.places, &net.params, &net.index, barn.id(), &birds),
            Some((1, before[1])),
            "the hen, second in the queue and found by the index"
        );
        fire(&mut net, "Shear").unwrap();
        check(&net);
    }

    /// Two failing firings of one place land in the opposite order to the
    /// one they launched in, behind a token put in meanwhile: each token
    /// goes back where it stood, so the place stays in order of arrival,
    /// and a query and a distinct read it in that order.
    #[test]
    fn tokens_put_back_out_of_order_stand_where_they_stood() {
        let mut b = NetBuilder::new();
        let field = b.place::<Animal>("Field");
        let out = b.place::<Animal>("Out");
        declare_keys(&mut b, field);
        b.port(field);
        b.seed(
            field,
            [animal("Hen", "Bird", 2), animal("Cow", "Mammal", 4)],
        );
        let failing = |_: Lent<Animal>| -> Result<(Animal,), Broken> { Err(Broken) };
        let first = b
            .transition(
                "First",
                (TakeArc::new(field).named("field"),),
                (out.named("out"),),
                failing,
            )
            .id();
        let second = b
            .transition(
                "Second",
                (TakeArc::new(field).named("field"),),
                (out.named("out"),),
                failing,
            )
            .id();
        let mut net = b.build().unwrap();
        let hen_first = net.launch_by_hand(first).unwrap();
        let cow_second = net.launch_by_hand(second).unwrap();
        check(&net);
        net.put(field, animal("Owl", "Bird", 2));
        check(&net);
        net.land(hen_first.run()).unwrap_err();
        check(&net);
        net.land(cow_second.run()).unwrap_err();
        check(&net);

        let order: Vec<String> = net
            .query(&Query::from(Filter::one_of("class", ["Bird", "Mammal"])))
            .unwrap()
            .into_iter()
            .map(|found| found.keys.get("name").unwrap().to_string())
            .collect();
        assert_eq!(
            order,
            ["Hen", "Cow", "Owl"],
            "where each stood, in order of arrival"
        );
        assert_eq!(
            net.distinct_values("class", None),
            [KeyValue::from("Bird"), KeyValue::from("Mammal")]
        );
    }

    /// A key that reads a nested token's inner net changes when the inner
    /// net fires, or when `nested_scope` writes to it.
    #[test]
    fn a_key_that_reads_an_inner_net_follows_it() {
        let mut inner = NetBuilder::new();
        let todo = inner.place::<u32>("Todo");
        inner.port(todo);
        inner.seed(todo, [1, 2]);
        inner.transition(
            "Done",
            (TakeArc::new(todo).named("todo"),),
            (),
            |_: Lent<u32>| {},
        );
        let inner = inner.build().unwrap();

        let mut b = NetBuilder::new();
        let desk = b.place_nested::<Net>("Desk");
        b.key(desk, "todo", move |net: &Net| net.count(todo.id()) as i64);
        b.seed(desk, [inner]);
        // Exposed, so that the program may reach the desk's net through
        // `nested_scope`: an encapsulated net shields the nets inside it.
        b.exposed();
        let mut net = b.build().unwrap();
        let todo_is = |net: &Net, n: i64| {
            net.query(&Query::from(Filter::equal("todo", KeyValue::Int(n))))
                .unwrap()
                .len()
        };
        net.index_agrees().unwrap();
        assert_eq!(todo_is(&net, 2), 1);

        net.fire_choice_and_wait()
            .unwrap()
            .expect("the inner net fires");
        net.index_agrees().unwrap();
        assert_eq!((todo_is(&net, 2), todo_is(&net, 1)), (0, 1));

        let (token, _) = net.tokens(desk.id()).next().unwrap();
        net.nested_scope(desk.id(), token, |nets| nets[0].1.put(todo, 9))
            .expect("a desk");
        net.index_agrees().unwrap();
        assert_eq!(todo_is(&net, 2), 1);
    }

    /// Many nested tokens keyed by what a deep step leaves alone (the inner
    /// net's id) and by what it changes (how much is left to do): after
    /// every inner firing, in whichever token, and after a `nested_scope`
    /// that changes nothing or changes the key, the index is what one built
    /// afresh would be. A deep step finds the token's old entry under a key
    /// it changed by looking through that key's values, and leaves a key it
    /// did not change as it is.
    #[test]
    fn many_nested_tokens_stay_indexed_under_the_keys_a_step_changes_and_leaves() {
        let mut todo = None;
        let mut worker = |n: u32| {
            let mut inner = NetBuilder::new();
            let place = inner.place::<u32>("Todo");
            inner.port(place);
            inner.seed(place, 0..n);
            inner.transition(
                "Done",
                (TakeArc::new(place).named("place"),),
                (),
                |_: Lent<u32>| {},
            );
            todo = Some(place);
            inner.build().unwrap()
        };
        let workers: Vec<Net> = (0..6).map(&mut worker).collect();
        let todo = todo.unwrap();

        let mut b = NetBuilder::new();
        let desk = b.place_nested::<Net>("Desk");
        b.key(desk, "net", move |net: &Net| net.id().get() as i64);
        b.key(desk, "todo", move |net: &Net| net.count(todo.id()) as i64);
        b.seed(desk, workers);
        b.stepping(desk, crate::Stepping::TakeTurns);
        b.exposed();
        let mut net = b.build().unwrap();
        net.index_agrees().unwrap();

        let mut steps = 0;
        while net.fire_choice_and_wait().unwrap().is_some() {
            steps += 1;
            net.index_agrees().unwrap();
        }
        assert_eq!(steps, (0..6).sum::<u32>(), "every todo done");
        assert_eq!(
            net.distinct_values("todo", None),
            [KeyValue::Int(0)],
            "every worker under 0, and under nothing else"
        );

        let tokens: Vec<TokenId> = net.tokens(desk.id()).map(|(token, _)| token).collect();
        net.nested_scope(desk.id(), tokens[2], |nets| nets[0].1.count(todo.id()))
            .expect("a desk");
        net.index_agrees().unwrap();
        net.nested_scope(desk.id(), tokens[4], |nets| {
            let inner = &mut nets[0].1;
            let todo = inner.place_ref::<u32>("Todo").unwrap();
            inner.put(todo, 9)
        })
        .expect("a desk");
        net.index_agrees().unwrap();
        let busy = Filter::equal("todo", 1);
        assert_eq!(
            net.query_ids(&Query::from(busy.clone())).unwrap(),
            [(desk.id(), tokens[4])]
        );
    }

    /// A port's tokens are indexed by its subnet, under the port's id
    /// there, and the outer net's index holds nothing for them. Both stay
    /// right as tokens cross the border, change in the port, come back from
    /// a failed firing and arrive from outside, and the outer net's queries
    /// read the port as a scan of it would.
    #[test]
    fn the_index_of_a_port_is_its_subnets_and_both_stay_right() {
        let mut b = NetBuilder::new();
        let field = b.place::<Animal>("Field");
        let barn = b.place::<Animal>("Barn");
        declare_keys(&mut b, field);
        declare_keys(&mut b, barn);
        b.port(field);
        b.seed(
            field,
            [animal("Hen", "Bird", 2), animal("Cow", "Mammal", 4)],
        );
        b.transition(
            "Graze",
            (TakeArc::new(field)
                .filter(Filter::equal("class", "Mammal"))
                .named("field"),),
            (barn.named("barn").passing_on("field"),),
            |a: Lent<Animal>| (a.pass_on(),),
        );
        let level = b.build().expect("a level");

        let mut b = NetBuilder::new();
        let pen = b.place::<Animal>("Pen");
        declare_keys(&mut b, pen);
        let farm = b.subnet_place("Farm", level);
        let w_field = b.port_of::<Animal>(farm, "Field");
        // The test writes the window from outside, which an exposed farm lets
        // through to the level's port.
        b.exposed();
        b.seed(pen, [animal("Duck", "Bird", 2), animal("Ram", "Mammal", 4)]);
        b.transition(
            "Let In",
            (TakeArc::new(pen).named("pen"),),
            (w_field.named("w_field").passing_on("pen"),),
            |a: Lent<Animal>| (a.pass_on(),),
        );
        let birds = Filter::equal("class", "Bird");
        b.transition(
            "Pick",
            (TakeArc::new(w_field).filter(birds.clone()).named("w_field"),),
            (pen.named("pen").passing_on("w_field"),),
            |a: Lent<Animal>| (a.pass_on(),),
        );
        b.transition(
            "Shear",
            (TakeArc::new(w_field)
                .filter(Filter::equal("class", "Mammal"))
                .named("w_field"),),
            (w_field.named("w_field"),),
            |a: Lent<Animal>| {
                let mut a = (*a).clone();
                a.name.push('~');
                a.legs -= 1;
                (a,)
            },
        );
        b.transition(
            "Drop a bird",
            (TakeArc::new(w_field).filter(birds).named("w_field"),),
            (pen.named("pen"),),
            |_: Lent<Animal>| -> Result<(Animal,), Broken> { Err(Broken) },
        );
        let mut net = b.build().expect("a farm around a field");
        let all: Vec<_> = net.transitions().map(|(id, _)| id).collect();
        for transition in all {
            net.switch_off(transition).unwrap();
        }
        let both = |net: &Net| {
            check(net);
            net.subnet(farm.id()).unwrap().index_agrees().unwrap();
        };
        both(&net);

        fire(&mut net, "Let In").unwrap();
        both(&net);
        fire(&mut net, "Pick").unwrap();
        both(&net);
        fire(&mut net, "Shear").unwrap();
        both(&net);
        fire(&mut net, "Drop a bird").expect_err("fails, the hen goes back");
        both(&net);
        let fox = net.put(w_field, animal("Fox", "Mammal", 4));
        both(&net);
        net.replace(w_field, fox, animal("Vixen", "Mammal", 3))
            .unwrap();
        both(&net);
        net.subnet_scope(farm.id(), |level| level.step_one().unwrap())
            .unwrap()
            .expect("Graze takes a mammal into the barn");
        both(&net);
        net.remove(w_field.id(), fox).unwrap();
        both(&net);
        let pick = net.transition_named("Pick").unwrap();
        net.switch_on(pick).unwrap();
        let firing = net.launch_by_hand(pick).unwrap();
        both(&net);
        net.land(firing.run()).unwrap();
        both(&net);
        net.set_tokens(w_field, [animal("Yak", "Mammal", 4)]);
        both(&net);
        assert!(
            net.index.postings.values().all(|values| values
                .values()
                .all(|postings| postings.iter().all(|(place, _)| *place == pen.id()))),
            "the outer index holds the pen alone"
        );
    }

    #[cfg(feature = "serde")]
    #[test]
    fn an_import_rebuilds_the_index() {
        let Farm { mut net, .. } = farm();
        let marking: crate::Marking = serde_json::from_value(serde_json::json!({
            "Field": [{"name": "Yak", "class": "Mammal", "legs": 4}],
            "Barn": [{"name": "Emu", "class": "Bird", "legs": 2},
                     {"name": "Yak", "class": "Mammal", "legs": 4}],
        }))
        .unwrap();
        net.import_marking(&marking).unwrap();
        check(&net);
        assert_eq!(
            net.distinct_values("name", None),
            [KeyValue::from("Yak"), KeyValue::from("Emu")]
        );
    }

    /// A token the index names and the place does not hold is passed over
    /// for the next one, where the lookup stopped at it and found nothing.
    #[test]
    fn the_first_match_passes_over_a_token_the_place_does_not_hold() {
        let Farm { mut net, field, .. } = farm();
        let birds = Filter::equal("class", "Bird");
        let first =
            |net: &Net| first_match(&net.places, &net.params, &net.index, field.id(), &birds);
        let ids: Vec<TokenId> = net.tokens(field.id()).map(|(token, _)| token).collect();
        let (hen, duck) = (ids[0], ids[2]);
        assert_eq!(first(&net), Some((0, hen)));
        // The hen goes behind the index's back: it is named there still, the
        // oldest bird, and the place holds the cow and the duck.
        net.places[field.id().0 as usize].tokens.remove(0);
        assert_eq!(first(&net), Some((1, duck)), "the duck, which is there");
    }
}
