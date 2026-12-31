//! A place's limits: its capacity, the most tokens it may hold, and its
//! minimum, the fewest a token may leave behind.
//!
//! What a place holds against its capacity is counted over every outcome of
//! the firings reserved or in flight: the tokens present, the tokens out
//! with a firing, which keep their room until it lands or fails, and the
//! room a firing reserved for the tokens it may produce there. A firing that
//! has tokens out of a place and room coming in it holds the larger of the
//! two there, not the sum, so a failed firing's tokens always fit back. The
//! place keeps the room beyond each firing's tokens out of it
//! ([`PlaceSlot::coming`]); the firing keeps what it reserved, to give back
//! as it lands or fails.
//!
//! A transition is enabled only if its firing fits: each place it produces
//! into that has a capacity has room for its arc's most, and each place it
//! takes from keeps its minimum. An arc that takes every token takes no more
//! than may leave and than its firing has room for. Only a transition with
//! such a place looks at any of this ([`TransitionSlot::limited`]), so a net
//! that declares no limit does no more work for them.
//!
//! An arc whose reach declares a most for what its transition function puts
//! in the nets its tokens carry takes only a token each of whose nets has
//! the room for it, at every such place with a capacity: the most less the
//! least the entry removes, never below 0. The firing reserves that room
//! when it takes the token, on its [`Hold`](crate::encapsulated::Hold), and
//! the place counts it as coming until the firing ends. A function's put
//! that would take a place over its capacity, its earlier writes there
//! counted, removals included, is refused as it is made; its removals meet
//! the minimum as its firing lands, on the whole of its writes there. An
//! arc whose reach removes takes only a token each of whose nets holds
//! there at least the least it removes, of tokens no firing of that net
//! reads ([`carried_lacking`]).

use std::any::Any;

use crate::arc::Count;
use crate::binding_function::{available_of, room_of};
use crate::error::{NetError, PathStep};
use crate::ids::{NetId, PlaceId, TokenId};
use crate::nested::NestedVtable;
use crate::net::{Net, slot_of};
use crate::place::{PlaceSlot, count_u32};
use crate::search::Chosen;
use crate::transition::{Amount, OutputRule, TransitionSlot};

/// What a place holds against its capacity, as [`Net::holding`](crate::Net::holding)
/// reads it.
///
/// `held` is `present + out + coming`. A place with no capacity has no
/// room, and nothing coming, since no room is reserved there.
///
/// With the `serde` feature it is `Serialize`, its fields by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[non_exhaustive]
pub struct Holding {
    /// The tokens in the place, a token being read included.
    pub present: u32,
    /// The tokens a firing reserved or in flight took from it, which keep
    /// their room until the firing lands, or fails and puts them back.
    pub out: u32,
    /// The room the firings reserved or in flight hold for the tokens they
    /// may produce here, beyond the tokens each of them has out of this
    /// place.
    pub coming: u32,
    /// What it holds against its capacity: `present + out + coming`.
    pub held: u32,
    /// Its capacity less what it holds, or `None` for a place with no
    /// capacity.
    pub room: Option<u32>,
}

/// Which of a place's limits held an arc back.
///
/// With the `serde` feature it is `Serialize` as `"minimum"` or `"room"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum Limit {
    /// The minimum of the place the arc takes from: no token may leave
    /// below it.
    Minimum,
    /// The room in a place an output arc that takes its number from the arc
    /// feeds.
    Room,
}

/// An arc that takes every token, which took fewer than its filter
/// accepted and its own [`at_most`](crate::ResetArc::at_most) allows, and why: what a firing's
/// [`Launched`](crate::Event::Launched) or [`Reserved`](crate::Event::Reserved),
/// and [`FiringInFlight`](crate::FiringInFlight) or
/// [`FiringReserved`](crate::FiringReserved), tell.
///
/// With the `serde` feature it is `Serialize`, its fields by name.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[non_exhaustive]
pub struct LeftBehind {
    /// The input arc's name.
    pub arc: String,
    /// How many tokens it left in its place for that limit: those its filter
    /// accepted, up to its own most, that it did not take.
    pub left: u32,
    /// The place whose limit it was: the arc's own for a minimum, the place
    /// it feeds for room, of the firing's own net unless `path` names
    /// another.
    pub place: PlaceId,
    /// Which limit.
    pub limit: Limit,
    /// The way to the net `place` is in, from the firing's own: empty for
    /// its own net; for a net a token it took carries, whose reach puts as
    /// many as the arc took, that token's place, its id and the net's name
    /// in it ([`PathStep::Token`]). With `serde`, written only when not
    /// empty.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Vec::is_empty"))]
    pub path: Vec<PathStep>,
    /// The place's name in its net.
    pub name: String,
    /// The net `place` is in when it is not the firing's own: the id of
    /// the net a token it took carries, which names that net while the
    /// token is out with the firing and after. `None` for its own net, and
    /// with `serde` then not written.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub net: Option<NetId>,
}

/// The room a firing reserved or in flight holds in one place for the
/// tokens it may produce there, beyond the tokens it has out of it: what
/// [`FiringInFlight::room_reserved`](crate::FiringInFlight::room_reserved)
/// lists, a place with a capacity at a time.
///
/// With the `serde` feature it is `Serialize`, its fields by name.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[non_exhaustive]
pub struct RoomReserved {
    /// The place, of the firing's own net unless `path` names another.
    pub place: PlaceId,
    /// The room.
    pub room: u32,
    /// The way to the net the place is in, from the firing's own: empty
    /// for its own net; for a net a token it took carries, room reserved
    /// for what the transition function puts there as its arc's
    /// [reach](crate::TakeArc::reaching) declares, the token's place, its
    /// id and the net's name in it ([`PathStep::Token`]). With `serde`,
    /// written only when not empty.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Vec::is_empty"))]
    pub path: Vec<PathStep>,
    /// The place's name in its net.
    pub name: String,
    /// The net the place is in when it is not the firing's own, as
    /// [`LeftBehind::net`] names it. `None` for its own net, and with
    /// `serde` then not written.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub net: Option<NetId>,
}

/// Why a binding does not fit a place's limits: the first limit it breaks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Unfit {
    /// The binding function gave the input arc `arc` this many tokens, above
    /// its own most.
    AtMost {
        arc: usize,
        place: PlaceId,
        at_most: u32,
        taking: u32,
    },
    /// The place keeps its minimum: this many are present, and the firing
    /// would take this many. `arc` is the input arc whose limit it is.
    Keeps {
        arc: usize,
        place: PlaceId,
        minimum: u32,
        present: u32,
        taking: u32,
    },
    /// The place has this much room, and the firing needs more. `arc` is
    /// the output arc whose limit it is.
    NoRoom {
        arc: usize,
        place: PlaceId,
        room: u32,
        needs: u32,
    },
    /// The place `place`, named `name`, of the net `net` that the token
    /// `token` of `from` carries has this much room, and an entry of the
    /// reach of the input arc `arc`, which would take the token, needs
    /// more.
    NoRoomCarried {
        arc: usize,
        from: PlaceId,
        token: TokenId,
        net: NetId,
        place: PlaceId,
        name: String,
        room: u32,
        needs: u32,
    },
}

/// The room an entry of a reach, `reach` with what it puts `rule`, needs in
/// each net a token carries before the firing takes it: its most, a number
/// or as many as an arc of a number takes; where that follows an arc of
/// every token, the larger of its least and that arc's, the arc then taking
/// no more than the room and the least removed, so that a token with less
/// room gives no binding; each less the least the entry removes, never
/// below 0. `None` for an entry with no most, or one that states a removal
/// alone, which reserve nothing.
pub(crate) fn reach_needs(
    transition: &TransitionSlot,
    reach: &crate::Reach,
    rule: &OutputRule,
) -> Option<u32> {
    if !rule.reserves_room() {
        return None;
    }
    let takes = |arc: usize| match transition.inputs[arc].1.count {
        Count::All { at_least, .. } => (None, at_least),
        count => (count.weight(), count.weight().unwrap_or_default()),
    };
    let (most, follows) = match rule.at_most? {
        Amount::Number(most) => (Some(most), 0),
        Amount::Took(arc) => takes(arc),
    };
    // With no binding unless the arc of every token takes its own least
    // within the room, and the transition function its least.
    let most = most.unwrap_or_else(|| {
        follows.max(match rule.at_least {
            Amount::Number(least) => least,
            Amount::Took(arc) => takes(arc).1,
        })
    });
    Some(most.saturating_sub(reach.removes_least()))
}

/// Where a token, `value`, of a place whose tokens carry nets by `nested`,
/// holds in a net it carries, at a place an entry of the reach of the input
/// arc at `arc` removes from, fewer tokens the transition function may
/// remove than the least the entry removes: a token a firing of that net
/// reads may not be removed, and one a firing took is not there. A net
/// without the place lacks nothing, as it is asked for nothing.
pub(crate) fn carried_lacking(
    transition: &TransitionSlot,
    arc: usize,
    nested: NestedVtable,
    value: &dyn Any,
) -> bool {
    let Some(reaches) = transition.reaches.get(arc) else {
        return false;
    };
    if !reaches.iter().any(|reach| reach.removes_least() > 0) {
        return false;
    }
    (nested.nets)(value).into_iter().any(|(_, net)| {
        reaches.iter().any(|reach| {
            let least = reach.removes_least();
            if least == 0 {
                return false;
            }
            let Some(slot) = net
                .place_named(&reach.place)
                .and_then(|place| slot_of(&net.places, place))
            else {
                return false;
            };
            let free = slot
                .tokens
                .iter()
                .filter(|(_, token)| !crate::place::is_read(token))
                .count();
            count_u32(free) < least
        })
    })
}

/// Where a token, `value`, of a place whose tokens carry nets by `nested`,
/// lacks the room the reach of the input arc at `arc` needs in a net it
/// carries: the first such net and place, in the order of its nets and then
/// of the entries, with its name, its room and what is needed. `None` where
/// every place a most of the reach names has the room, a place with no
/// capacity always.
pub(crate) fn carried_unfit(
    transition: &TransitionSlot,
    arc: usize,
    nested: NestedVtable,
    value: &dyn Any,
) -> Option<(NetId, PlaceId, String, u32, u32)> {
    let rules = transition.reach_rules.get(arc)?;
    if !rules.iter().any(OutputRule::reserves_room) {
        return None;
    }
    let reaches = &transition.reaches[arc];
    for (_, net) in (nested.nets)(value) {
        for (reach, rule) in reaches.iter().zip(rules.iter()) {
            let Some(needs) = reach_needs(transition, reach, rule) else {
                continue;
            };
            let Some(place) = net.place_named(&reach.place) else {
                continue;
            };
            let Some(room) = net.holding(place).room else {
                continue;
            };
            if room < needs {
                return Some((net.id(), place, reach.place.clone(), room, needs));
            }
        }
    }
    None
}

/// Whether the arc of every token at `arc` takes no more than the room in a
/// net another arc takes, where an entry of that arc's reach puts as many
/// as it took: it chooses after that arc ([`reach_take_all_limit`]).
pub(crate) fn follows_reach(transition: &TransitionSlot, arc: usize) -> bool {
    transition.reach_room
        && transition.inputs[arc].1.takes_every()
        && reaches_following(transition, arc).next().is_some()
}

/// The input arcs of `transition` with an entry of their reach that puts as
/// many tokens as the arc at `arc` takes, in declaration order.
pub(crate) fn reaches_following(
    transition: &TransitionSlot,
    arc: usize,
) -> impl Iterator<Item = usize> + '_ {
    transition
        .reach_rules
        .iter()
        .enumerate()
        .filter(move |(_, rules)| {
            rules
                .iter()
                .any(|rule| rule.at_most == Some(Amount::Took(arc)))
        })
        .map(|(reaching, _)| reaching)
}

/// The most the arc of every token at `arc` may take for the entries of
/// other arcs' reaches whose number follows it: the least room, in the nets
/// of the token the arc that reaches chose, at each place such an entry
/// names that has a capacity, together with the least that entry removes
/// there, with the way to that net, the place, the net's id and the place's
/// name there. `chosen(other)` is
/// the position of the one token the arc at `other` chose in its place, if
/// it has chosen. `None` where no such room bounds it.
pub(crate) fn reach_take_all_limit(
    places: &[PlaceSlot],
    transition: &TransitionSlot,
    arc: usize,
    chosen: impl Fn(usize) -> Option<usize>,
) -> Option<(u32, PathStep, PlaceId, NetId, String)> {
    let mut limit: Option<(u32, PathStep, PlaceId, NetId, String)> = None;
    for (reaching, rules) in transition.reach_rules.iter().enumerate() {
        for (entry, rule) in rules.iter().enumerate() {
            if rule.at_most != Some(Amount::Took(arc)) {
                continue;
            }
            let Some(at) = chosen(reaching) else {
                continue;
            };
            let Some(slot) = slot_of(places, transition.inputs[reaching].0) else {
                continue;
            };
            let (Some(nested), Some((token, value))) = (slot.meta.nested, slot.tokens.get(at))
            else {
                continue;
            };
            let reach = &transition.reaches[reaching][entry];
            let name = &reach.place;
            for (inner, net) in (nested.nets)(&**value) {
                let Some(place) = net.place_named(name) else {
                    continue;
                };
                let Some(room) = net.holding(place).room else {
                    continue;
                };
                let room = room.saturating_add(reach.removes_least());
                if limit.as_ref().is_none_or(|(most, ..)| room < *most) {
                    let step = PathStep::Token {
                        place: transition.inputs[reaching].0,
                        token: *token,
                        net: inner.to_owned(),
                    };
                    limit = Some((room, step, place, net.id(), name.clone()));
                }
            }
        }
    }
    limit
}

/// Whether a transition has a limit to look at: a minimum on a place an arc
/// of it takes from, or a capacity on a place it produces into. Worked out
/// once, when the net is built.
pub(crate) fn concerns(places: &[PlaceSlot], transition: &TransitionSlot) -> bool {
    let meta = |place: PlaceId| &places[place.0 as usize].meta;
    transition
        .inputs
        .iter()
        .any(|&(place, kind)| kind.consumes() && meta(place).minimum > 0)
        || transition
            .outputs
            .iter()
            .any(|&place| meta(place).capacity.is_some())
}

/// The tokens present in `place` less those set aside at `aside`.
fn present(slot: &PlaceSlot, aside: usize) -> u32 {
    count_u32(slot.tokens.len().saturating_sub(aside))
}

/// The room left in `place`, less what `reserved` holds there already, or
/// `None` for a place with no capacity.
fn room(places: &[PlaceSlot], place: PlaceId, reserved: &[(PlaceId, u32)]) -> Option<u32> {
    let room = slot_of(places, place)?.room()?;
    let reserved: u32 = reserved
        .iter()
        .filter(|(at, _)| *at == place)
        .map(|(_, room)| *room)
        .sum();
    Some(room.saturating_sub(reserved))
}

/// Whether every place the arcs of `transition` take a fixed number from
/// keeps its minimum once they have, `times` times each for a batch firing:
/// the first that does not, in arc order. `aside` gives, by place, the
/// tokens set aside as already taken.
///
/// With a binding function, only a place that no other arc takes from is
/// judged, no arc of all and none the function decides: what they take
/// there is known once it has answered, and judged then
/// ([`minimum_kept_counting`]).
pub(crate) fn minimum_kept(
    places: &[PlaceSlot],
    transition: &TransitionSlot,
    aside: impl Fn(PlaceId) -> usize,
    times: u64,
) -> Result<(), Unfit> {
    // Whether what is taken from `place` is known only once a binding
    // function has answered.
    let settled_later = |place: PlaceId| {
        transition.binding.as_ref().is_some_and(|binding| {
            transition
                .inputs
                .iter()
                .enumerate()
                .any(|(arc, &(other, kind))| {
                    other == place
                        && kind.consumes()
                        && (kind.count.weight().is_none() || binding.decides.contains(&arc))
                })
        })
    };
    for (arc, &(place, kind)) in transition.inputs.iter().enumerate() {
        if kind.count.weight().is_none() {
            continue;
        }
        // Once per place, at its first arc that takes a fixed number.
        if !kind.consumes()
            || transition.inputs[..arc].iter().any(|&(other, kind)| {
                other == place && kind.consumes() && kind.count.weight().is_some()
            })
        {
            continue;
        }
        let Some(slot) = slot_of(places, place) else {
            continue;
        };
        let minimum = slot.meta.minimum;
        if minimum == 0 || settled_later(place) {
            continue;
        }
        let taking = of_times(fixed_taken(transition, place), times);
        let present = present(slot, aside(place));
        if present < minimum.saturating_add(taking) {
            return Err(Unfit::Keeps {
                arc,
                place,
                minimum,
                present,
                taking,
            });
        }
    }
    Ok(())
}

/// The most tokens the arc of every token at `arc` may take, and the place
/// and limit that set it, the minimum where the two give the same: no more
/// than leave its place's minimum once the firing's arcs of a number have
/// taken there, and no more than the room in each other place output arcs
/// that take their number from it feed, together with what the firing's
/// arcs of a number take from there, less what its other output arcs carry
/// there, shared among the arcs that follow it ([`fed`]). Its own place
/// needs no room: a firing holds the larger of what it took and what it may
/// produce. `None` for an arc no limit bounds. `aside` is the tokens set
/// aside in its place, `reserved` the room set aside, by place.
pub(crate) fn take_all_limit(
    places: &[PlaceSlot],
    transition: &TransitionSlot,
    arc: usize,
    aside: usize,
    reserved: &[(PlaceId, u32)],
) -> Option<(u32, PlaceId, Limit)> {
    let (own, _) = transition.inputs[arc];
    let mut limit: Option<(u32, PlaceId, Limit)> = None;
    let mut bound = |most: u32, place: PlaceId, why: Limit| {
        if limit.is_none_or(|(least, _, _)| most < least) {
            limit = Some((most, place, why));
        }
    };
    if let Some(slot) = slot_of(places, own)
        && slot.meta.minimum > 0
    {
        bound(
            present(slot, aside)
                .saturating_sub(slot.meta.minimum)
                .saturating_sub(fixed_taken(transition, own)),
            own,
            Limit::Minimum,
        );
    }
    for (first, &place) in transition.outputs.iter().enumerate() {
        if place == own || transition.outputs[..first].contains(&place) {
            continue;
        }
        let (along, beside) = fed(transition, arc, place);
        if along == 0 {
            continue;
        }
        let Some(room) = room(places, place, reserved) else {
            continue;
        };
        bound(
            room.saturating_add(fixed_taken(transition, place))
                .saturating_sub(beside)
                / along,
            place,
            Limit::Room,
        );
    }
    limit
}

/// How the arc of every token at `arc` feeds `place` through the output
/// arcs of `transition`: how many of those into `place` take their number
/// from it, and the most the others there carry together, each a fixed
/// number, as many as an arc of a number takes, or as many as another arc
/// of all at its least.
fn fed(transition: &TransitionSlot, arc: usize, place: PlaceId) -> (u32, u32) {
    let (mut along, mut beside) = (0u32, 0u32);
    for (rule, _) in transition
        .output_rules
        .iter()
        .zip(&transition.outputs)
        .filter(|&(_, &to)| to == place)
    {
        let most = match rule.at_most {
            Some(Amount::Took(other)) if other == arc => {
                along += 1;
                continue;
            }
            Some(Amount::Number(most)) => most,
            Some(Amount::Took(other)) => match transition.inputs[other].1.count {
                Count::All { at_least, .. } => at_least,
                count => count.weight().unwrap_or(1),
            },
            // A range with no most is refused at build at a place with a
            // capacity.
            None => 0,
        };
        beside = beside.saturating_add(most);
    }
    (along, beside)
}

/// Whether the place the arc of every token at `arc` takes from has the
/// room for what the output arcs of `transition` carry there, where the arc
/// takes `count`: their mosts in all less what the firing takes there. No
/// binding function, and so no other arc of every token that takes from
/// that place. One of another place whose number an output arc into this
/// one follows counts as taking none: its own bound ([`take_all_limit`])
/// leaves the room for what it takes. `reserved` is the room set aside, by
/// place.
pub(crate) fn own_place_fits(
    places: &[PlaceSlot],
    transition: &TransitionSlot,
    arc: usize,
    count: u32,
    reserved: &[(PlaceId, u32)],
) -> bool {
    let (own, _) = transition.inputs[arc];
    let Some(room) = room(places, own, reserved) else {
        return true;
    };
    let carried = transition
        .output_rules
        .iter()
        .zip(&transition.outputs)
        .filter(|&(_, &to)| to == own)
        .filter_map(|(rule, _)| rule.at_most)
        .map(|most| match most {
            Amount::Number(most) => most,
            Amount::Took(other) if other == arc => count,
            Amount::Took(other) => transition.inputs[other].1.count.weight().unwrap_or(0),
        })
        .fold(0u32, u32::saturating_add);
    let taken = fixed_taken(transition, own).saturating_add(count);
    carried.saturating_sub(taken) <= room
}

/// What the arcs of `transition` that take a fixed number take from `place`
/// together, for one time.
fn fixed_taken(transition: &TransitionSlot, place: PlaceId) -> u32 {
    transition
        .inputs
        .iter()
        .filter(|&&(other, kind)| other == place && kind.consumes())
        .map(|&(_, kind)| kind.count.weight().unwrap_or_default())
        .sum()
}

/// `times` times `number` tokens, the most a `u32` holds where that is more.
pub(crate) fn of_times(number: u32, times: u64) -> u32 {
    u32::try_from(u64::from(number).saturating_mul(times)).unwrap_or(u32::MAX)
}

/// How many tokens an arc chose.
pub(crate) fn chosen_count(chosen: &Chosen) -> u32 {
    match chosen {
        Chosen::Nothing => 0,
        Chosen::One(..) => 1,
        Chosen::Many(list) => count_u32(list.len()),
    }
}

/// The room a firing of `transition` with what each arc chose, `counts`,
/// reserves in each place with a capacity it produces into: the sum of the
/// mosts its arcs there may carry, each fixed number `times` times over for
/// a batch firing, beyond the tokens it takes from that place. Only the
/// places where that is more than none, in the order of their first output
/// arcs; or the first such place without the room, with `reserved` set
/// aside there, named by the first declared of its output arcs.
pub(crate) fn reservation(
    places: &[PlaceSlot],
    transition: &TransitionSlot,
    counts: &[u32],
    reserved: &[(PlaceId, u32)],
    times: u64,
) -> Result<Vec<(PlaceId, u32)>, Unfit> {
    let mut reserving = Vec::new();
    for (arc, &place) in transition.outputs.iter().enumerate() {
        // Once per place, at the first of its output arcs.
        if transition.outputs[..arc].contains(&place) {
            continue;
        }
        let Some(room) = room(places, place, reserved) else {
            continue;
        };
        // A range with no most is refused at build at a place with a
        // capacity.
        let most = transition
            .output_rules
            .iter()
            .zip(&transition.outputs)
            .filter(|&(_, &to)| to == place)
            .filter_map(|(rule, _)| rule.at_most)
            .map(|most| match most {
                Amount::Number(most) => of_times(most, times),
                Amount::Took(arc) => counts[arc],
            })
            .fold(0u32, u32::saturating_add);
        let taken: u32 = transition
            .inputs
            .iter()
            .zip(counts)
            .filter(|((other, kind), _)| *other == place && kind.consumes())
            .map(|(_, &count)| count)
            .sum();
        let needs = most.saturating_sub(taken);
        if needs > room {
            return Err(Unfit::NoRoom {
                arc,
                place,
                room,
                needs,
            });
        }
        if needs > 0 {
            reserving.push((place, needs));
        }
    }
    Ok(reserving)
}

/// The most times, up to `most`, for which what the output arcs of the batch
/// transition `transition` put into places of tokens fits there, with `reserved`
/// set aside, where no arc of it takes a token: each time needs as much room
/// as any other, so that is one division for each place.
pub(crate) fn times_with_room(
    places: &[PlaceSlot],
    transition: &TransitionSlot,
    reserved: &[(PlaceId, u32)],
    most: u64,
) -> u64 {
    let counts = vec![0; transition.inputs.len()];
    let each = reservation(places, transition, &counts, reserved, 1);
    let each = each.expect("one time was found to fit");
    let fit = each.into_iter().filter_map(|(place, needs)| {
        let room = room(places, place, reserved)?;
        Some(u64::from(room / needs))
    });
    fit.fold(most, u64::min)
}

impl Net {
    /// What a place holds against its capacity: the tokens present, out
    /// with a firing reserved or in flight, and coming, for which such a
    /// firing reserved room; their sum; and the room left under its
    /// capacity, `None` for a place with none. A port is one place, counted
    /// once whichever net looks at it. In a net a token carries, the room a
    /// firing that took the token reserved for its transition function's
    /// puts is coming, while the firing lasts. An unknown place holds
    /// nothing.
    ///
    /// ```
    /// use petritype::{Lent, NetBuilder, TakeArc};
    ///
    /// let mut b = NetBuilder::new();
    /// let inbox = b.place::<u32>("Inbox");
    /// let shelf = b.place::<u32>("Shelf");
    /// b.capacity(shelf, 2);
    /// b.seed(inbox, [1, 2]);
    /// let stock = b.transition("Stock", (TakeArc::new(inbox).named("item"),), (shelf.named("shelf").passing_on("item"),), |item: Lent<u32>| (item.pass_on(),))
    ///     .waits_for_launch()
    ///     .id();
    /// let mut net = b.build()?;
    ///
    /// let _reserved = net.fire(stock)?.expect("reserved");
    /// let shelf_now = net.holding(shelf.id());
    /// assert_eq!((shelf_now.present, shelf_now.coming, shelf_now.room), (0, 1, Some(1)));
    /// assert_eq!(net.holding(inbox.id()).out, 1);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn holding(&self, place: PlaceId) -> Holding {
        let mut holding =
            slot_of(&self.places, place).map_or_else(Holding::default, PlaceSlot::holding);
        // A net a transition function holds: the room its firing reserved
        // for the function's puts is coming.
        let reserved = self.reserved_by_holder(place);
        if reserved > 0 {
            holding.coming = holding.coming.saturating_add(reserved);
            holding.held = holding.held.saturating_add(reserved);
            holding.room = holding.room.map(|room| room.saturating_sub(reserved));
        }
        holding
    }

    /// Refuses a write that adds `adding` tokens to `place` once `leaving`
    /// of those present have left, should it take the place over its
    /// capacity: [`NetError::PlaceFull`].
    pub(crate) fn check_room(
        &self,
        place: PlaceId,
        adding: usize,
        leaving: usize,
    ) -> Result<(), NetError> {
        self.check_room_after(place, (0, 0), adding, leaving)
    }

    /// [`check_room`](Net::check_room) for a write of a transition function
    /// that `put` and `removed` as many there before: the place counts what
    /// it put as held and what it removed as gone, though all of it lands
    /// with the firing, so that the refusal speaks of this write alone.
    pub(crate) fn check_room_after(
        &self,
        place: PlaceId,
        (put, removed): (usize, usize),
        adding: usize,
        leaving: usize,
    ) -> Result<(), NetError> {
        // The place's own declaration first, a window's its port's: a place
        // with no capacity costs one look.
        if self
            .places
            .get(place.0 as usize)
            .is_none_or(|slot| slot.meta.capacity.is_none())
        {
            return Ok(());
        }
        let Some(slot) = slot_of(&self.places, place) else {
            return Ok(());
        };
        let Some(capacity) = slot.meta.capacity else {
            return Ok(());
        };
        let holding = slot.holding();
        let adding = count_u32(adding).saturating_sub(count_u32(leaving));
        let after = |count: u32| {
            count
                .saturating_add(count_u32(put))
                .saturating_sub(count_u32(removed))
        };
        let held = after(holding.held);
        if adding > 0 && held.saturating_add(adding) > capacity {
            return Err(NetError::PlaceFull {
                place,
                name: self.place_name(place),
                capacity,
                held,
                present: after(holding.present),
                adding,
                also: Box::default(),
            });
        }
        Ok(())
    }

    /// Refuses a write that takes `leaving` tokens from those present in
    /// `place` and adds `adding`, should it leave fewer than before and
    /// fewer than the place's minimum: [`NetError::BelowMinimum`].
    pub(crate) fn check_minimum(
        &self,
        place: PlaceId,
        leaving: usize,
        adding: usize,
    ) -> Result<(), NetError> {
        if self
            .places
            .get(place.0 as usize)
            .is_none_or(|slot| slot.meta.minimum == 0)
        {
            return Ok(());
        }
        let Some(slot) = slot_of(&self.places, place) else {
            return Ok(());
        };
        let minimum = slot.meta.minimum;
        let present = slot.tokens.len();
        let left = (present + adding).saturating_sub(leaving);
        if left < present && left < minimum as usize {
            return Err(NetError::BelowMinimum {
                place,
                name: self.place_name(place),
                minimum,
                present: count_u32(present),
                left: count_u32(left),
                landing: None,
                also: Box::default(),
            });
        }
        Ok(())
    }

    /// Holds `room` for a firing from its first moment, each place's
    /// answers marked.
    pub(crate) fn reserve_room(&mut self, room: &[(PlaceId, u32)]) {
        for &(place, room) in room {
            self.change_coming(place, |coming| coming.saturating_add(room));
        }
    }

    /// Gives back the room a firing held, as it lands or fails.
    pub(crate) fn release_room(&mut self, room: &[(PlaceId, u32)]) {
        for &(place, room) in room {
            self.change_coming(place, |coming| {
                debug_assert!(coming >= room, "a place holds the room a firing reserved");
                coming.saturating_sub(room)
            });
        }
    }

    /// Changes the room that firings reserved in `place`, its answers marked.
    fn change_coming(&mut self, place: PlaceId, change: impl FnOnce(u32) -> u32) {
        let slot = slot_of(&self.places, place).expect("a place of this net");
        slot.coming
            .store(change(slot.coming()), std::sync::atomic::Ordering::Relaxed);
        self.touch(place);
    }

    /// Marks the places with a capacity among `consumed`, whose tokens out
    /// with a firing that landed are let go of: what they hold is less.
    pub(crate) fn touch_out(&mut self, consumed: &[(PlaceId, TokenId)]) {
        let mut touched: Vec<PlaceId> = Vec::new();
        for &(place, _) in consumed {
            if !touched.contains(&place)
                && slot_of(&self.places, place).is_some_and(|slot| slot.meta.capacity.is_some())
            {
                touched.push(place);
                self.touch(place);
            }
        }
    }
}

/// The first limit that holds `transition` back, which `found`, a binding
/// found with no limit looked at, would fire: a place an arc takes a number
/// from that keeps its minimum, in arc order; then an arc of every token
/// whose least the limits hold it below; then a place it produces into
/// without the room, in output order; then a net a token it would take
/// carries without the room its arc's reach needs, in arc order. `None`
/// where none does. The room at `reserved`, by place, is taken already.
/// `found` is a batch firing of `times` times for a transition that fires
/// in batches, its numbers judged for the whole firing.
pub(crate) fn held_back(
    places: &[PlaceSlot],
    transition: &TransitionSlot,
    found: &[Chosen],
    reserved: &[(PlaceId, u32)],
    times: u64,
) -> Option<Unfit> {
    if transition.binding.is_some() {
        return held_back_deciding(places, transition, found, reserved);
    }
    if let Err(unfit) = minimum_kept(places, transition, |_| 0, times) {
        return Some(unfit);
    }
    let mut counts: Vec<u32> = found.iter().map(chosen_count).collect();
    for (arc, &(own, kind)) in transition.inputs.iter().enumerate() {
        let (true, Count::All { at_least, .. }) = (kind.takes_every(), kind.count) else {
            continue;
        };
        let Some((most, place, limit)) = take_all_limit(places, transition, arc, 0, reserved)
        else {
            continue;
        };
        counts[arc] = counts[arc].min(most);
        if most >= at_least {
            continue;
        }
        let slot = slot_of(places, place)?;
        return Some(match limit {
            Limit::Minimum => Unfit::Keeps {
                arc,
                place: own,
                minimum: slot.meta.minimum,
                present: count_u32(slot.tokens.len()),
                taking: at_least.saturating_add(fixed_taken(transition, own)),
            },
            Limit::Room => {
                // The room the place's output arcs need with its least,
                // beyond what the arcs of a fixed number take there, named
                // by the first declared of them.
                let (along, beside) = fed(transition, arc, place);
                let output = transition.outputs.iter().position(|&to| to == place)?;
                Unfit::NoRoom {
                    arc: output,
                    place,
                    room: room(places, place, reserved).unwrap_or(0),
                    needs: at_least
                        .saturating_mul(along)
                        .saturating_add(beside)
                        .saturating_sub(fixed_taken(transition, place)),
                }
            }
        });
    }
    if let Err(unfit) = reservation(places, transition, &counts, reserved, times) {
        return Some(unfit);
    }
    // Then the room the reach of each arc that takes needs in the nets of
    // the tokens it would take.
    if !transition.reach_room {
        return None;
    }
    for (arc, chosen) in found.iter().enumerate() {
        let (from, _) = transition.inputs[arc];
        let Some(slot) = slot_of(places, from) else {
            continue;
        };
        let Some(nested) = slot.meta.nested else {
            continue;
        };
        let tokens = match chosen {
            Chosen::Nothing => continue,
            Chosen::One(at, token) => vec![(*at, *token)],
            Chosen::Many(list) => list.clone(),
        };
        for (at, token) in tokens {
            if let Some((net, place, name, room, needs)) =
                carried_unfit(transition, arc, nested, &*slot.tokens[at].1)
            {
                return Some(Unfit::NoRoomCarried {
                    arc,
                    from,
                    token,
                    net,
                    place,
                    name,
                    room,
                    needs,
                });
            }
        }
    }
    None
}

// ----- a transition with a binding function -----------------------------------

/// The level of `place` a binding function of `transition` is handed
/// ([`Level`](crate::Level)), as the arcs the engine picks leave it:
/// `took` is what they take from it, gone from what is present; `aside` the
/// tokens set aside there for an earlier firing in the enabling degree,
/// which are out; and `reserved` the room set aside, by place, which is
/// coming, as the room a firing of a net around reserved here is. At a
/// place with a capacity the room the transition's output arcs of a fixed
/// number reserve there is coming too ([`fixed_mosts`]); at one without,
/// nothing is. `out` counts what firings reserved, in flight or between
/// tries took from the place. No figure is below 0, and `reading` and the two
/// tolerances are none.
pub(crate) fn level(
    places: &[PlaceSlot],
    transition: &TransitionSlot,
    place: PlaceId,
    took: usize,
    aside: usize,
    reserved: &[(PlaceId, u32)],
) -> crate::Level<i64> {
    let Some(slot) = slot_of(places, place) else {
        return crate::Level {
            amount: 0,
            out: 0,
            coming: 0,
            minimum: 0,
            capacity: None,
            available: 0,
            room: None,
            reading: None,
            absolute_tolerance: None,
            relative_tolerance: None,
        };
    };
    let whole = |count: usize| i64::try_from(count).unwrap_or(i64::MAX);
    let amount = whole(slot.tokens.len())
        .saturating_sub(whole(aside))
        .saturating_sub(whole(took))
        .max(0);
    let out = whole(slot.taken.len()).saturating_add(whole(aside));
    let minimum = i64::from(slot.meta.minimum);
    let capacity = slot.meta.capacity.map(i64::from);
    let coming = if capacity.is_some() {
        let held: u32 = reserved
            .iter()
            .filter(|(at, _)| *at == place)
            .map(|(_, room)| *room)
            .sum();
        i64::from(slot.coming())
            .saturating_add(i64::from(held))
            .saturating_add(i64::from(fixed_mosts(transition, place)))
    } else {
        0
    };
    let level = crate::Level {
        amount,
        out,
        coming,
        minimum,
        capacity,
        available: available_of(amount, minimum, None),
        room: room_of(amount, out, coming, capacity),
        // The candidates beside it leave out the tokens in use.
        reading: None,
        // Whole numbers of tokens are compared exactly.
        absolute_tolerance: None,
        relative_tolerance: None,
    };
    // What `LevelBuilder::build` refuses is no level a place has.
    debug_assert_eq!(level.contradictions(), [], "{level:?}");
    level
}

/// The sum of the mosts of `transition`'s output arcs into `place` whose
/// number is fixed: a number, or as many as an arc of a number takes. An
/// arc whose number follows an arc of all is not counted: that arc's take
/// is not known before the binding function answers.
fn fixed_mosts(transition: &TransitionSlot, place: PlaceId) -> u32 {
    transition
        .output_rules
        .iter()
        .zip(&transition.outputs)
        .filter(|&(_, &to)| to == place)
        .filter_map(|(rule, _)| match rule.at_most? {
            Amount::Number(most) => Some(most),
            Amount::Took(arc) => transition.inputs[arc].1.count.weight(),
        })
        .fold(0u32, u32::saturating_add)
}

/// [`take_all_limit`] of an arc of all a binding function leaves to the
/// default, worked out once the other arcs chose: `counts` gives, per input
/// arc, how many it takes where that is known, an arc the engine picks or
/// one the function decides, its answer counted as an arc of a number's
/// take; `None` for an arc of all left to the default, counted at its
/// least. What such an arc takes counts as taken from its place, and an
/// output arc whose number follows it as what it took.
pub(crate) fn take_all_limit_after(
    places: &[PlaceSlot],
    transition: &TransitionSlot,
    arc: usize,
    aside: usize,
    reserved: &[(PlaceId, u32)],
    counts: &[Option<u32>],
) -> Option<(u32, PlaceId, Limit)> {
    let (own, _) = transition.inputs[arc];
    // What the other arcs whose take is known take from `place`.
    let taken_at = |place: PlaceId| -> u32 {
        transition
            .inputs
            .iter()
            .zip(counts)
            .enumerate()
            .filter(|&(other, ((at, kind), _))| other != arc && *at == place && kind.consumes())
            .map(|(_, (_, count))| count.unwrap_or(0))
            .fold(0u32, u32::saturating_add)
    };
    let mut limit: Option<(u32, PlaceId, Limit)> = None;
    let mut bound = |most: u32, place: PlaceId, why: Limit| {
        if limit.is_none_or(|(least, _, _)| most < least) {
            limit = Some((most, place, why));
        }
    };
    if let Some(slot) = slot_of(places, own)
        && slot.meta.minimum > 0
    {
        bound(
            present(slot, aside)
                .saturating_sub(slot.meta.minimum)
                .saturating_sub(taken_at(own)),
            own,
            Limit::Minimum,
        );
    }
    for (first, &place) in transition.outputs.iter().enumerate() {
        if place == own || transition.outputs[..first].contains(&place) {
            continue;
        }
        let (mut along, mut beside) = (0u32, 0u32);
        for (rule, _) in transition
            .output_rules
            .iter()
            .zip(&transition.outputs)
            .filter(|&(_, &to)| to == place)
        {
            let most = match rule.at_most {
                Some(Amount::Took(other)) if other == arc => {
                    along += 1;
                    continue;
                }
                Some(Amount::Number(most)) => most,
                Some(Amount::Took(other)) => {
                    match (counts[other], transition.inputs[other].1.count) {
                        (Some(count), _) => count,
                        (None, Count::All { at_least, .. }) => at_least,
                        (None, count) => count.weight().unwrap_or(1),
                    }
                }
                None => 0,
            };
            beside = beside.saturating_add(most);
        }
        if along == 0 {
            continue;
        }
        let Some(room) = room(places, place, reserved) else {
            continue;
        };
        bound(
            room.saturating_add(taken_at(place)).saturating_sub(beside) / along,
            place,
            Limit::Room,
        );
    }
    limit
}

/// Whether a firing of `transition` with a binding function, whose arcs
/// take `counts`, fits its places' limits: each place it takes from keeps
/// its minimum ([`minimum_kept_counting`]); then each place with a capacity
/// it produces into has the room ([`reservation`]). `aside` gives, by
/// place, the tokens set aside, and `reserved` the room set aside. The
/// room it reserves, or the first limit it breaks.
pub(crate) fn whole_binding_fits(
    places: &[PlaceSlot],
    transition: &TransitionSlot,
    counts: &[u32],
    aside: impl Fn(PlaceId) -> usize,
    reserved: &[(PlaceId, u32)],
) -> Result<Vec<(PlaceId, u32)>, Unfit> {
    minimum_kept_counting(places, transition, counts, aside)?;
    reservation(places, transition, counts, reserved, 1)
}

/// Whether each place `transition`'s arcs take `counts` from keeps its
/// minimum once everything the firing takes there has left: the first that
/// does not, in arc order, named by the first arc that takes there.
/// `aside` gives, by place, the tokens set aside.
fn minimum_kept_counting(
    places: &[PlaceSlot],
    transition: &TransitionSlot,
    counts: &[u32],
    aside: impl Fn(PlaceId) -> usize,
) -> Result<(), Unfit> {
    for (arc, &(place, kind)) in transition.inputs.iter().enumerate() {
        // Once per place, at its first arc that takes something.
        if !kind.consumes()
            || counts[arc] == 0
            || transition.inputs[..arc]
                .iter()
                .zip(counts)
                .any(|(&(other, kind), &count)| other == place && kind.consumes() && count > 0)
        {
            continue;
        }
        let Some(slot) = slot_of(places, place) else {
            continue;
        };
        let minimum = slot.meta.minimum;
        if minimum == 0 {
            continue;
        }
        let taking = transition
            .inputs
            .iter()
            .zip(counts)
            .filter(|((other, kind), _)| *other == place && kind.consumes())
            .map(|(_, &count)| count)
            .fold(0u32, u32::saturating_add);
        let present = present(slot, aside(place));
        if present < minimum.saturating_add(taking) {
            return Err(Unfit::Keeps {
                arc,
                place,
                minimum,
                present,
                taking,
            });
        }
    }
    Ok(())
}

/// [`held_back`] for a transition with a binding function: the first limit
/// that holds it back, which `found`, a binding found with no limit looked
/// at, its function's answer in it, would fire. An arc given more than its own
/// most, in the order declared; then a place an arc takes a
/// number from, or one its function decides, that keeps its minimum, in
/// arc order; then an arc of all left to the default whose least the
/// limits hold it below, its bound worked out once the other arcs chose
/// ([`take_all_limit_after`]); then a place it produces into without the
/// room, in output order. `None` where none does. A standard binding
/// function takes what fits, so only its leasts can fail to: each arc it
/// decides counts at its least, `as_much_as_fits`'s read from `params`.
fn held_back_deciding(
    places: &[PlaceSlot],
    transition: &TransitionSlot,
    found: &[Chosen],
    reserved: &[(PlaceId, u32)],
) -> Option<Unfit> {
    let binding = transition.binding.as_ref()?;
    let decides = &binding.decides[..];
    let mut counts: Vec<u32> = found.iter().map(chosen_count).collect();
    if binding.standard.is_some() {
        for &arc in decides {
            if let Count::All { at_least, .. } = transition.inputs[arc].1.count {
                counts[arc] = at_least;
            }
        }
    }
    // An answer above an arc's own most, which no change of the places would
    // let go, before any place's limit.
    for &arc in decides {
        let (place, kind) = transition.inputs[arc];
        if let Some(at_most) = kind.at_most()
            && counts[arc] > at_most
        {
            return Some(Unfit::AtMost {
                arc,
                place,
                at_most,
                taking: counts[arc],
            });
        }
    }
    // The takes known before the arcs of all left to the default choose.
    let known: Vec<Option<u32>> = transition
        .inputs
        .iter()
        .zip(&counts)
        .enumerate()
        .map(|(arc, ((_, kind), &count))| {
            (kind.count.weight().is_some() || decides.contains(&arc)).then_some(count)
        })
        .collect();
    let fixed: Vec<u32> = known.iter().map(|count| count.unwrap_or(0)).collect();
    if let Err(unfit) = minimum_kept_counting(places, transition, &fixed, |_| 0) {
        return Some(unfit);
    }
    for (arc, &(own, kind)) in transition.inputs.iter().enumerate() {
        let (true, Count::All { at_least, .. }) = (kind.takes_every(), kind.count) else {
            continue;
        };
        if decides.contains(&arc) {
            continue;
        }
        let Some((most, place, limit)) =
            take_all_limit_after(places, transition, arc, 0, reserved, &known)
        else {
            continue;
        };
        counts[arc] = counts[arc].min(most);
        if most >= at_least {
            continue;
        }
        let slot = slot_of(places, place)?;
        return Some(match limit {
            Limit::Minimum => Unfit::Keeps {
                arc,
                place: own,
                minimum: slot.meta.minimum,
                present: count_u32(slot.tokens.len()),
                taking: at_least.saturating_add(fixed_taken(transition, own)),
            },
            Limit::Room => {
                let output = transition.outputs.iter().position(|&to| to == place)?;
                let needs = transition
                    .output_rules
                    .iter()
                    .zip(&transition.outputs)
                    .filter(|&(_, &to)| to == place)
                    .filter_map(|(rule, _)| rule.at_most)
                    .map(|most| match most {
                        Amount::Number(most) => most,
                        Amount::Took(other) if other == arc => at_least,
                        Amount::Took(other) => {
                            known[other].unwrap_or(match transition.inputs[other].1.count {
                                Count::All { at_least, .. } => at_least,
                                count => count.weight().unwrap_or(1),
                            })
                        }
                    })
                    .fold(0u32, u32::saturating_add);
                let taken: u32 = transition
                    .inputs
                    .iter()
                    .zip(&known)
                    .filter(|((at, kind), _)| *at == place && kind.consumes())
                    .map(|(_, count)| count.unwrap_or(0))
                    .sum();
                Unfit::NoRoom {
                    arc: output,
                    place,
                    room: room(places, place, reserved).unwrap_or(0),
                    needs: needs.saturating_sub(taken),
                }
            }
        });
    }
    reservation(places, transition, &counts, reserved, 1).err()
}

#[cfg(test)]
mod tests {
    use super::of_times;

    #[test]
    fn a_number_of_tokens_times_over_stops_at_the_most_that_is_counted() {
        assert_eq!(of_times(3, 4), 12);
        assert_eq!(of_times(2, 1 << 31), u32::MAX);
        assert_eq!(of_times(2, u64::MAX), u32::MAX);
    }
}
