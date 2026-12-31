//! Inner nets (PROTOCOL.md §12.1): where each one is in the marking, how a
//! request names one, and the records the owner keeps of the live ones.

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use petritype::{Does, Event, InputToken, Net, NetId, NetInTree, PlaceId, TokenId};

use super::events::changed_places;
use serde_json::Value;

use crate::protocol::{self, ErrorCode, PathStep};
use crate::translate::{self, Names};

use super::args::{Args, optional};
use super::lifted::Lifted;
use super::room::Room;
use super::roster::Roster;
use super::{Around, Inner, InnerAddress, Loaded, RpcError, Shape, placed};

/// One step down from a net to one of its inner nets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Level {
    /// A net a token carries: the nested place, the token in it, and which
    /// of the token's nets, by its position in `Nested::nets` (names need
    /// not be unique; positions are).
    Token {
        place: PlaceId,
        token: TokenId,
        index: usize,
    },
    /// The subnet of a subnet place.
    Subnet { place: PlaceId },
    /// A net a token carries that a firing in flight of this net took out
    /// of `place`: as [`Level::Token`], read where the place keeps the
    /// token until the firing ends. No path names it (PROTOCOL.md §12.3).
    Taken {
        place: PlaceId,
        token: TokenId,
        index: usize,
    },
}

/// An inner net found in the live marking: how to get there, its path as the
/// marking stands, its nested id and its name within its token.
#[derive(Debug, Clone)]
pub(super) struct Found {
    pub(super) levels: Vec<Level>,
    pub(super) path: Vec<PathStep>,
    pub(super) nested_id: NetId,
    pub(super) name: String,
}

/// The net a request names: the outer one, or an inner one.
pub(super) enum Target {
    Outer,
    Inner(Found),
}

/// What [`walk`] calls with each inner net: the levels down to it, the way
/// down to it, its name within its token, and the net. `Some` stops the
/// walk.
type Visit<'v, 'a, R> = dyn FnMut(&[Level], &[Way<'a>], &'a str, &'a Net) -> Option<R> + 'v;

/// `[place, token]` pairs of one net, as its events carry them.
pub(super) type Pairs = Vec<(PlaceId, TokenId)>;

/// One step of the way down to a net on a [`walk`], borrowed from the nets
/// it passes: what a [`PathStep`] is made of. A walk visits every inner net
/// and most visits keep no path, so a path is written out only for a visit
/// that keeps one ([`path_of`]).
#[derive(Debug, Clone, Copy)]
pub(super) enum Way<'a> {
    /// Into a net a token carries: the nested place's name, the token, and
    /// the net's name in it.
    Token {
        place: &'a str,
        token: TokenId,
        net: &'a str,
    },
    /// Into a subnet: its subnet place's name.
    Subnet { place: &'a str },
}

/// The path a way down spells (PROTOCOL.md §12.1).
pub(super) fn path_of(way: &[Way<'_>]) -> Vec<PathStep> {
    way.iter()
        .map(|step| match *step {
            Way::Token { place, token, net } => translate::step(place, token, net),
            Way::Subnet { place } => translate::subnet_step(place),
        })
        .collect()
}

/// Calls `visit` with every inner net below `net`, at every depth and in
/// driven places too, in walk order (places in declaration order, a
/// subnet place's subnet at its place's position, a nested place's tokens
/// oldest first, a token's nets in order, a net's own inner nets straight
/// after it), until `visit` answers `Some`. `levels` and `way` are the way
/// down to `net`, empty for the loaded net, and are left as they were.
///
/// A place a net has for a port of one of its subnet places is not walked:
/// the nets of a port's tokens are reached through the subnet (PROTOCOL.md
/// §12.1), whose own place the port is. A subnet's name, as `visit` is
/// given it, is its subnet place's.
fn walk<'a, R>(
    net: &'a Net,
    levels: &mut Vec<Level>,
    way: &mut Vec<Way<'a>>,
    visit: &mut Visit<'_, 'a, R>,
) -> Option<R> {
    for (place, info) in net.places() {
        if info.port_of.is_some() {
            continue;
        }
        if let Some(subnet) = net.subnet(place).filter(|_| info.subnet) {
            levels.push(Level::Subnet { place });
            way.push(Way::Subnet { place: info.name });
            let found =
                visit(levels, way, info.name, subnet).or_else(|| walk(subnet, levels, way, visit));
            way.pop();
            levels.pop();
            if found.is_some() {
                return found;
            }
            continue;
        }
        if !info.nested {
            continue;
        }
        for (token, _) in net.tokens(place) {
            let Some(nets) = net.nested(place, token) else {
                continue;
            };
            for (index, (name, inner)) in nets.into_iter().enumerate() {
                levels.push(Level::Token {
                    place,
                    token,
                    index,
                });
                way.push(Way::Token {
                    place: info.name,
                    token,
                    net: name,
                });
                let found =
                    visit(levels, way, name, inner).or_else(|| walk(inner, levels, way, visit));
                way.pop();
                levels.pop();
                if found.is_some() {
                    return found;
                }
            }
        }
    }
    None
}

/// Calls `visit` with every net held by a firing in flight that the marking
/// does not hold, below `net`, at any depth: each net a token taken by a
/// firing in flight carries, and every net inside it, as [`walk`] goes in
/// the marking. A token taken from a port is reached through its subnet,
/// as its path names it, the level staying with the net whose firing took
/// it.
fn walk_taken<'a, R>(
    net: &'a Net,
    levels: &mut Vec<Level>,
    way: &mut Vec<Way<'a>>,
    visit: &mut Visit<'_, 'a, R>,
) -> Option<R> {
    let found = walk(net, levels, way, &mut |levels, way, name, inner| {
        visit(levels, way, name, inner).or_else(|| {
            let (mut levels, mut way) = (levels.to_vec(), way.to_vec());
            taken_in(inner, &mut levels, &mut way, visit)
        })
    });
    found.or_else(|| taken_in(net, levels, way, visit))
}

/// [`walk_taken`]'s step: the nets of the tokens `net`'s own firings in
/// flight, reserved and between tries took, and every net inside each.
fn taken_in<'a, R>(
    net: &'a Net,
    levels: &mut Vec<Level>,
    way: &mut Vec<Way<'a>>,
    visit: &mut Visit<'_, 'a, R>,
) -> Option<R> {
    for token in tokens_taken(net) {
        let Some(nets) = net
            .taken_token(token.place, token.id)
            .and_then(|taken| taken.nested())
        else {
            continue;
        };
        let Some((_, info)) = net.places().find(|&(id, _)| id == token.place) else {
            continue;
        };
        for (index, (name, inner)) in nets.into_iter().enumerate() {
            levels.push(Level::Taken {
                place: token.place,
                token: token.id,
                index,
            });
            let through = info.port_of.and_then(|subnet| {
                net.places()
                    .find(|&(id, _)| id == subnet)
                    .map(|(_, subnet)| Way::Subnet { place: subnet.name })
            });
            let steps = usize::from(through.is_some()) + 1;
            way.extend(through);
            way.push(Way::Token {
                place: info.name,
                token: token.id,
                net: name,
            });
            let found =
                visit(levels, way, name, inner).or_else(|| walk_taken(inner, levels, way, visit));
            way.truncate(way.len() - steps);
            levels.pop();
            if found.is_some() {
                return found;
            }
        }
    }
    None
}

/// The tokens `net`'s own firings in flight, reserved and between tries took,
/// each with the place of `net` its arc took it from.
fn tokens_taken(net: &Net) -> impl Iterator<Item = InputToken> {
    let in_flight = net.firings_in_flight().into_iter();
    let reserved = net.firings_reserved().into_iter();
    let between_tries = net.firings_between_tries().into_iter();
    in_flight
        .flat_map(|firing| firing.tokens)
        .chain(reserved.flat_map(|firing| firing.tokens))
        .chain(between_tries.flat_map(|firing| firing.tokens))
        .filter(|token| token.does == Does::Take)
}

/// Calls `visit` with every inner net of the loaded net `outer`, as
/// [`walk`] does.
pub(super) fn walk_all<'a, R>(outer: &'a Net, visit: &mut Visit<'_, 'a, R>) -> Option<R> {
    walk(outer, &mut Vec::new(), &mut Vec::new(), visit)
}

/// Calls `visit` with every inner net of the loaded net `outer`, as
/// [`walk_all`] does, and with every net a firing in flight holds that the
/// marking does not ([`walk_taken`]).
pub(super) fn walk_all_held<'a, R>(outer: &'a Net, visit: &mut Visit<'_, 'a, R>) -> Option<R> {
    walk_taken(outer, &mut Vec::new(), &mut Vec::new(), visit)
}

/// The live inner net `id` below `outer`, as the library finds it by its id
/// ([`Net::net_in_tree`]): in the marking, or held by a firing that took its
/// token, whose levels lead there and whose path is the one its token would
/// have in its place, which no request resolves. `None` for `outer` itself.
fn find_live_net(outer: &Net, id: NetId) -> Option<(Found, &Net)> {
    let found = outer.net_in_tree(id)?;
    found_at(outer, levels_to(outer, &found)?)
}

/// [`find_live_net`], but for the net itself.
pub(super) fn find_live(outer: &Net, id: NetId) -> Option<Found> {
    find_live_net(outer, id).map(|(found, _)| found)
}

/// The levels that lead from `outer` to the net `found`, which the library
/// found in its tree.
fn levels_to(outer: &Net, found: &NetInTree<'_>) -> Option<Vec<Level>> {
    let mut levels = Vec::with_capacity(found.path.len());
    let mut at = outer;
    // The net around `at`, where `at` is the subnet of one of its places.
    let mut around: Option<(&Net, PlaceId)> = None;
    for (step, id) in found.path.iter().zip(&found.nested_ids) {
        match *step {
            petritype::PathStep::Subnet { place } => {
                levels.push(Level::Subnet { place });
                around = Some((at, place));
                at = at.subnet(place)?;
            }
            petritype::PathStep::Token { place, token, .. } => {
                let resting = at.nested(place, token);
                let taken = resting.is_none();
                let nets = resting.or_else(|| at.taken_token(place, token)?.nested())?;
                let (index, inner) = nets
                    .into_iter()
                    .map(|(_, inner)| inner)
                    .enumerate()
                    .find(|(_, inner)| inner.id() == *id)?;
                if taken {
                    // The level stays with the net whose firing took it.
                    let window = around.and_then(|(net, subnet)| taken_through(net, subnet, token));
                    if window.is_some() {
                        levels.pop();
                    }
                    levels.push(Level::Taken {
                        place: window.unwrap_or(place),
                        token,
                        index,
                    });
                } else {
                    levels.push(Level::Token {
                        place,
                        token,
                        index,
                    });
                }
                around = None;
                at = inner;
            }
            _ => return None,
        }
    }
    Some(levels)
}

/// The place of `net` through which a firing of its own took `token` from a
/// port of the subnet at `subnet`; `None` where none did.
fn taken_through(net: &Net, subnet: PlaceId, token: TokenId) -> Option<PlaceId> {
    let of_subnet = |place: PlaceId| {
        net.places()
            .any(|(id, info)| id == place && info.port_of == Some(subnet))
    };
    tokens_taken(net)
        .find(|taken| taken.id == token && of_subnet(taken.place))
        .map(|taken| taken.place)
}

/// The net each step of `path`, as [`Found`] gives it, leads to from
/// `outer`, in order, as far as the way leads: a step through a token a
/// firing holds is followed where the place keeps it.
pub(super) fn along_path<'a>(outer: &'a Net, path: &[PathStep]) -> Vec<&'a Net> {
    let mut nets = Vec::with_capacity(path.len());
    let mut at = outer;
    for step in path {
        let next = match step {
            PathStep::Token { place, token, net } => at
                .place_named(place)
                .zip(translate::token_id(token))
                .and_then(|(place, token)| {
                    step_into(
                        at,
                        &petritype::PathStep::Token {
                            place,
                            token,
                            net: net.clone(),
                        },
                    )
                }),
            PathStep::Subnet { place } => at.place_named(place).and_then(|place| at.subnet(place)),
        };
        let Some(next) = next else {
            break;
        };
        nets.push(next);
        at = next;
    }
    nets
}

/// The inner net `id` below `outer` in the marking, at any depth: one that a
/// firing took with its token is not there ([`find_live`]).
pub(super) fn find(outer: &Net, id: NetId) -> Option<(Found, &Net)> {
    let taken = |level: &Level| matches!(level, Level::Taken { .. });
    find_live_net(outer, id).filter(|(found, _)| !found.levels.iter().any(taken))
}

/// The first inner net below `outer` in the marking, in walk order, that
/// `wanted` picks.
pub(super) fn find_first(outer: &Net, wanted: impl Fn(&Net) -> bool) -> Option<(Found, &Net)> {
    walk_all(outer, &mut |levels, way, name, net| {
        wanted(net).then(|| {
            let found = Found {
                levels: levels.to_vec(),
                path: path_of(way),
                nested_id: net.id(),
                name: name.to_owned(),
            };
            (found, net)
        })
    })
}

/// The live inner net `id` below `outer`, as [`find`] finds it: by
/// `last_path`, the path its record last found it at, while that still
/// leads to it, and otherwise by a walk. Both give the same net, levels and
/// path: a net is in one place at a time, and a path names the places of a
/// net's own, never a place for a port ([`Net::place_named`]), as a walk
/// goes. The first costs a step per level, where a walk passes every net
/// before it.
pub(super) fn locate<'a>(
    outer: &'a Net,
    id: NetId,
    last_path: Option<&[PathStep]>,
) -> Option<(Found, &'a Net)> {
    at_path(outer, id, last_path).or_else(|| find(outer, id))
}

/// [`locate`], a net that is not where `last_path` leads looked for where
/// `roster` last saw it before any walk: what a net that moved costs is a
/// step per level too.
pub(super) fn locate_moved<'a>(
    outer: &'a Net,
    id: NetId,
    last_path: Option<&[PathStep]>,
    roster: &Roster,
) -> Option<(Found, &'a Net)> {
    at_path(outer, id, last_path)
        .or_else(|| {
            found_at(outer, roster.levels_to(id)?).filter(|(found, _)| found.nested_id == id)
        })
        .or_else(|| find(outer, id))
}

/// The inner net `id`, if `path` leads to it from `outer`.
fn at_path<'a>(outer: &'a Net, id: NetId, path: Option<&[PathStep]>) -> Option<(Found, &'a Net)> {
    resolve_path(outer, path?)
        .ok()?
        .filter(|(found, _)| found.nested_id == id)
}

/// The inner net `levels` lead to from `outer`, with its path and its name, as a
/// walk that came to it would give them. `None` if they lead nowhere.
pub(super) fn found_at(outer: &Net, levels: Vec<Level>) -> Option<(Found, &Net)> {
    let mut net = outer;
    let mut way = Vec::with_capacity(levels.len());
    for level in &levels {
        let (Level::Token { place, .. } | Level::Subnet { place } | Level::Taken { place, .. }) =
            *level;
        let named = |wanted: PlaceId| net.places().find(|&(id, _)| id == wanted);
        let (_, info) = named(place)?;
        match *level {
            Level::Token { token, index, .. } | Level::Taken { token, index, .. } => {
                let nets = match level {
                    Level::Taken { .. } => net.taken_token(place, token)?.nested()?,
                    _ => net.nested(place, token)?,
                };
                let (name, inner) = nets.into_iter().nth(index)?;
                // A token taken from a port is reached through its subnet.
                let through = info.port_of.and_then(named);
                way.extend(through.map(|(_, subnet)| Way::Subnet { place: subnet.name }));
                way.push(Way::Token {
                    place: info.name,
                    token,
                    net: name,
                });
                net = inner;
            }
            Level::Subnet { .. } => {
                way.push(Way::Subnet { place: info.name });
                net = net.subnet(place)?;
            }
        }
    }
    let name = match way.last()? {
        Way::Token { net, .. } => *net,
        Way::Subnet { place } => *place,
    };
    let found = Found {
        path: path_of(&way),
        nested_id: net.id(),
        name: name.to_owned(),
        levels,
    };
    Some((found, net))
}

/// The net around the net `levels` lead to from `outer`, when the last
/// level is into a subnet; `None` for the loaded net and for a net a token
/// carries.
pub(super) fn around_of(outer: &Net, levels: &[Level]) -> Option<Around> {
    let (last, above) = levels.split_last()?;
    if !matches!(last, Level::Subnet { .. }) {
        return None;
    }
    Some(if above.is_empty() {
        Around::Loaded
    } else {
        Around::Inner(descend(outer, above)?.id())
    })
}

/// The address of the net an inner transition function is about to run in,
/// as the core's unnamed `fire` tells of it: the path and the nested id its
/// firing's answer and log entry will carry, the places named as
/// [`lifted_path`](Loaded::lifted_path) names them, from `names`, the
/// loaded net's, and the records `inner` keeps of the nets on the way.
/// `steps` and `nested_ids` are the firing's way down. `None` for a level
/// of a kind this runner does not know, and for the loaded net's own.
pub(super) fn inner_address(
    names: &Names,
    inner: &HashMap<NetId, Inner>,
    steps: &[petritype::PathStep],
    nested_ids: &[NetId],
) -> Option<InnerAddress> {
    let mut path = Vec::with_capacity(steps.len());
    for (depth, step) in steps.iter().enumerate() {
        let place_name = |place: PlaceId| match depth {
            0 => names.place(place),
            _ => inner
                .get(&nested_ids[depth - 1])
                .map_or_else(|| place.to_string(), |above| above.names.place(place)),
        };
        path.push(match step {
            petritype::PathStep::Token { place, token, net } => {
                translate::step(&place_name(*place), *token, net)
            }
            petritype::PathStep::Subnet { place } => translate::subnet_step(&place_name(*place)),
            _ => return None,
        });
    }
    Some(InnerAddress {
        path,
        nested_id: nested_ids.last()?.to_string(),
    })
}

/// The inner net a request's path names (PROTOCOL.md §12.1), resolved one
/// step at a time from the loaded net down, or `None` for the empty path,
/// which names the loaded net. The error names the step that failed by its
/// index from 0.
fn resolve_path<'a>(
    outer: &'a Net,
    steps: &[PathStep],
) -> Result<Option<(Found, &'a Net)>, String> {
    if steps.is_empty() {
        return Ok(None);
    }
    let mut net = outer;
    let mut levels = Vec::with_capacity(steps.len());
    let mut name = "";
    for (index, step) in steps.iter().enumerate() {
        let (level, below, below_name) =
            descend_step(net, step).map_err(|why| format!("step {index} of the path: {why}"))?;
        levels.push(level);
        net = below;
        name = below_name;
    }
    let found = Found {
        levels,
        path: steps.to_vec(),
        nested_id: net.id(),
        name: name.to_owned(),
    };
    Ok(Some((found, net)))
}

/// One step of a path down from `net` (PROTOCOL.md §12.1): the level it
/// takes, the net it reaches and that net's name (in its token, or for a
/// subnet its subnet place's), or why it names no live net. Names are
/// compared exactly as given, and a token id only in its canonical form.
fn descend_step<'a, 's>(
    net: &'a Net,
    step: &'s PathStep,
) -> Result<(Level, &'a Net, &'s str), String> {
    match step {
        PathStep::Token {
            place: place_name,
            token,
            net: wanted,
        } => {
            let (place, info) = net
                .place_named(place_name)
                .and_then(|place| net.places().find(|&(id, _)| id == place))
                .ok_or_else(|| format!("no place named {place_name:?}"))?;
            if info.subnet {
                return Err(format!(
                    "place {place_name:?} is a subnet place, whose step names the place alone"
                ));
            }
            if !info.nested {
                return Err(format!("place {place_name:?} holds no nets"));
            }
            let nets = translate::token_id(token)
                .and_then(|id| Some((id, net.nested(place, id)?)))
                .ok_or_else(|| format!("no token {token:?} in {place_name:?}"));
            let (token_id, nets) = nets?;
            let index = nets
                .iter()
                .position(|(name, _)| name == wanted)
                .ok_or_else(|| {
                    format!("token {token:?} in {place_name:?} holds no net named {wanted:?}")
                })?;
            let level = Level::Token {
                place,
                token: token_id,
                index,
            };
            Ok((level, nets[index].1, wanted))
        }
        PathStep::Subnet { place: place_name } => {
            let place = net
                .place_named(place_name)
                .ok_or_else(|| format!("no place named {place_name:?}"))?;
            let subnet = net
                .subnet(place)
                .ok_or_else(|| format!("place {place_name:?} is not a subnet place"))?;
            Ok((Level::Subnet { place }, subnet, place_name))
        }
    }
}

/// The net `levels` lead to from `net`, as the marking stands.
pub(super) fn descend<'a>(net: &'a Net, levels: &[Level]) -> Option<&'a Net> {
    levels.iter().try_fold(net, |here, level| match *level {
        Level::Token {
            place,
            token,
            index,
        } => here
            .nested(place, token)?
            .into_iter()
            .nth(index)
            .map(|(_, inner)| inner),
        Level::Subnet { place } => here.subnet(place),
        Level::Taken {
            place,
            token,
            index,
        } => here
            .taken_token(place, token)?
            .nested()?
            .into_iter()
            .nth(index)
            .map(|(_, inner)| inner),
    })
}

/// The net one step of the core's way down leads to from `net`: a subnet
/// place's subnet, or the net of that name a token carries, where the
/// place keeps it or a firing took it, as the core steps.
pub(super) fn step_into<'a>(net: &'a Net, step: &petritype::PathStep) -> Option<&'a Net> {
    match step {
        petritype::PathStep::Token {
            place,
            token,
            net: named,
            ..
        } => net
            .nested(*place, *token)
            .or_else(|| net.taken_token(*place, *token)?.nested())
            .and_then(|nets| {
                nets.into_iter()
                    .find(|(name, _)| name == named)
                    .map(|(_, inner)| inner)
            }),
        petritype::PathStep::Subnet { place } => net.subnet(*place),
        _ => None,
    }
}

/// The net each step of the core's way down `steps` leads to from `net`
/// ([`step_into`]), in order, as far as the way leads.
pub(super) fn along<'a>(net: &'a Net, steps: &[petritype::PathStep]) -> Vec<&'a Net> {
    let mut nets = Vec::with_capacity(steps.len());
    let mut at = net;
    for step in steps {
        let Some(next) = step_into(at, step) else {
            break;
        };
        nets.push(next);
        at = next;
    }
    nets
}

/// Calls `f` with the net `levels` lead to, mutably, through
/// `Net::nested_scope` or `Net::subnet_scope` at every level, so that what
/// `f` did there is lifted level by level into the outer log as each scope
/// closes. `None` if the levels lead nowhere, into a subnet held still
/// while a firing on one of its ports is in flight, or into a token a
/// firing in flight reads, whose nets are held still until it lands.
pub(super) fn descend_mut<R>(
    net: &mut Net,
    levels: &[Level],
    f: impl FnOnce(&mut Net) -> R,
) -> Option<R> {
    let Some((level, rest)) = levels.split_first() else {
        return Some(f(net));
    };
    match *level {
        Level::Token {
            place,
            token,
            index,
        } => net
            .nested_scope(place, token, |nets| {
                let (_, inner) = nets.get_mut(index)?;
                descend_mut(inner, rest, f)
            })
            .ok()
            .flatten(),
        Level::Subnet { place } => net
            .subnet_scope(place, |subnet| descend_mut(subnet, rest, f))
            .ok()
            .flatten(),
        // A token a firing holds is its transition function's until it
        // lands.
        Level::Taken { .. } => None,
    }
}

impl Loaded {
    /// A record for every inner net the marking holds that has none, its
    /// enabled set taken silently: what `load` and `reset` start from, and
    /// what an `inject` adds, the nets inside the token it brought, which
    /// the owner sees from then on as it saw those the marking held at
    /// `load`. Records already kept stay as they are.
    ///
    /// The roster is brought level with the marking, for
    /// [`prune`](Loaded::prune) once the change has been told: one look
    /// serves both, since telling a change reads the marking and changes
    /// none of it. Only the tokens the change reached are looked at
    /// ([`Roster::look`]).
    pub(super) fn know_new(&mut self) {
        // A flat net holds no inner net, now or ever.
        if self.holding.is_empty() {
            return;
        }
        // As the observer met each net that came; one that it did not is of a
        // marking that was loaded, whose tokens are told by no event.
        let mut arrived = placed::look(&self.watched).arrived();
        let (mut under_way, mut unmet) = (Vec::new(), Vec::new());
        let (outer, room) = (&self.net, &Room::of(&self.net));
        let records = &mut self.inner;
        self.roster.look(outer, &mut |way, around, net| {
            if let Entry::Vacant(vacant) = records.entry(net.id()) {
                let shape = if let Some(came) = arrived.remove(&net.id()) {
                    let each = came.under_way.into_iter();
                    under_way.extend(each.map(|each| (net.id(), each)));
                    *came.shape
                } else {
                    unmet.push(net.id());
                    Shape::of(net)
                };
                let (path, room) = (path_of(way), Some(room));
                vacant.insert(Inner::shaped(Some(shape), Some(net), path, room, around));
            }
        });
        if !unmet.is_empty() {
            placed::look(&self.watched).knows(unmet);
        }
        self.meet(arrived, under_way);
    }

    /// The net a request's `path` or `nested_id` names (PROTOCOL.md §12.1):
    /// both is `invalid_params`, and neither names the outer net, as the
    /// empty path does. A path of the wrong shape is `invalid_params`, read before
    /// anything is resolved ([`protocol::parse_path`]); a path or an id that
    /// names no live inner net is `unknown_net`, a path's message naming the
    /// step that failed. A `nested_id` also names a net a token taken by a
    /// firing in flight carries (§12.3); a path through such a token names
    /// none, since a path names a net as the marking stands.
    pub(super) fn resolve(&self, args: &Args) -> Result<Target, RpcError> {
        let path = optional(args, "path");
        let nested_id = optional(args, "nested_id");
        match (path, nested_id) {
            (None, None) => Ok(Target::Outer),
            (Some(_), Some(_)) => Err(RpcError::new(
                ErrorCode::InvalidParams,
                "give a path or a nested_id, not both",
            )),
            (Some(path), None) => {
                let steps = protocol::parse_path(path)
                    .map_err(|message| RpcError::new(ErrorCode::InvalidParams, message))?;
                resolve_path(&self.net, &steps)
                    .map(|found| found.map_or(Target::Outer, |(found, _)| Target::Inner(found)))
                    .map_err(|message| RpcError::new(ErrorCode::UnknownNet, message))
            }
            (None, Some(Value::String(wanted))) => {
                // Only the spelling `Display` gives names a net, so `"07"` and
                // `"+7"` name none (PROTOCOL.md §12.1).
                let number = wanted
                    .parse::<u64>()
                    .ok()
                    .filter(|number| number.to_string() == *wanted);
                number
                    .and_then(|number| find_live(&self.net, NetId::new(number)))
                    .map(Target::Inner)
                    .ok_or_else(|| {
                        RpcError::new(
                            ErrorCode::UnknownNet,
                            format!("no live inner net has the nested id {wanted:?}"),
                        )
                    })
            }
            (None, Some(_)) => Err(RpcError::new(
                ErrorCode::InvalidParams,
                "\"nested_id\" must be a string",
            )),
        }
    }

    /// The nets `levels` lead through, the loaded net first and the one they
    /// lead to last.
    pub(super) fn way(&self, levels: &[Level]) -> Option<Vec<&Net>> {
        let mut way = vec![&self.net];
        for level in levels {
            way.push(descend(way.last()?, std::slice::from_ref(level))?);
        }
        Some(way)
    }

    /// Makes sure the net `found` names has a record, its enabled set
    /// taken silently: whoever named it reads it in the same answer.
    pub(super) fn know(&mut self, found: &Found) {
        let net = descend(&self.net, &found.levels);
        match self.inner.get_mut(&found.nested_id) {
            Some(inner) => {
                if let Some(net) = net {
                    inner.see(net);
                }
                inner.last_path.clone_from(&found.path);
            }
            None => {
                let around = around_of(&self.net, &found.levels);
                let room = Room::of(&self.net);
                let record = Inner::new(net, found.path.clone(), Some(&room), around);
                self.keep_record(found.nested_id, record);
            }
        }
    }

    /// [`know_new`](Loaded::know_new), when `events`, a batch drained from
    /// the net's log, may have brought an inner net into the marking or
    /// taken one out of it ([`moves_nets`](Loaded::moves_nets)), and whether
    /// they may; when they cannot have, the records stand as they are.
    ///
    /// For a change whose every change of a token is in `events`: one the
    /// owner made itself, a step, a landing, an inject or a control's
    /// command. The host program's may have drained events of its own, so it
    /// is followed by a look whatever its events are.
    pub(super) fn know_new_after(&mut self, events: &[Event]) -> bool {
        let moved = self.moves_nets(events) || placed::look(&self.watched).has_arrived();
        if moved {
            self.know_new();
        }
        moved
    }

    /// Whether `events` may have brought an inner net into the marking or
    /// taken one out of it, at any depth: one of them took, put, added,
    /// removed or changed a token of a place that holds nets
    /// ([`holding`](super::holding)), in the net it happened in; or it is an
    /// import, or an event this runner does not know; or it happened in an
    /// inner net with no record yet. A firing inside an inner net that moves
    /// plain tokens, the commonest change of a nested net, moves no net.
    fn moves_nets(&self, events: &[Event]) -> bool {
        events.iter().any(|event| {
            let (holding, event) = match Lifted::of(event) {
                None => (&self.holding, event),
                Some(lifted) => match self.inner.get(&lifted.nested_id()) {
                    Some(record) if record.topology.is_some() => (&record.holding, lifted.event),
                    _ => return true,
                },
            };
            match event {
                Event::Added { .. }
                | Event::Removed { .. }
                | Event::Mutated { .. }
                | Event::Reserved { .. }
                | Event::Launched { .. }
                | Event::Landed { .. }
                | Event::Failed { .. } => changed_places(event)
                    .iter()
                    .any(|place| holding.contains(place)),
                Event::AmountAdded { .. }
                | Event::AmountRemoved { .. }
                | Event::Switched { .. }
                | Event::ParamChanged { .. } => false,
                _ => true,
            }
        })
    }

    /// Whether no firing of the tree holds a token: none reserved, in
    /// flight or between tries, in the loaded net or a net inside it. While
    /// one does, the nets its tokens carry keep their records and stamps,
    /// which a walk of the marking does not come to.
    pub(super) fn holds_no_token(&self) -> bool {
        let summary = self.net.in_flight_summary();
        self.flights.is_empty()
            && summary.reserved == 0
            && summary.in_flight == 0
            && summary.between_tries == 0
    }

    /// Drops the records of inner nets whose nested ids no longer resolve:
    /// a firing consumed their token and did not put it back. Those are the
    /// nets [`know_new`](Loaded::know_new), called with the marking as it is
    /// now, found gone. Called when a firing lands and after an inner
    /// firing, never while a firing holds a token
    /// ([`holds_no_token`](Loaded::holds_no_token)), so that a vehicle in
    /// transit keeps its record and stamp.
    pub(super) fn prune(&mut self) {
        let gone = self.roster.gone();
        if gone.is_empty() {
            return;
        }
        let mut watched = placed::look(&self.watched);
        for id in gone {
            self.inner.remove(&id);
            self.touched.remove(id);
            watched.forgets(id);
        }
        drop(watched);
        let roster = &self.roster;
        self.inner_flights.retain(|(id, _), _| roster.holds(*id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use petritype::{Lent, NetBuilder, TakeArc};

    /// A `Yard` of bare nets, each with a `Todo -Work-> Done`, and a second
    /// level: a `Crate` place of bare nets inside each, whose `Straw` is
    /// its port.
    /// A yard of two workers, each with a crate of straw, the yard and the
    /// workers declared exposed: an encapsulated net shields the nets inside it, and
    /// these tests reach the crates from outside.
    fn yard() -> (Net, Vec<NetId>) {
        fn worker(todo: u32) -> Net {
            let mut b = NetBuilder::new();
            let pending = b.place::<u32>("Todo");
            let done = b.place::<u32>("Done");
            b.seed(pending, 0..todo);
            b.transition(
                "Work",
                (TakeArc::new(pending).named("pending"),),
                (done.named("done").passing_on("pending"),),
                |n: Lent<u32>| (n.pass_on(),),
            );
            let inside = b.place_nested::<Net>("Crate");
            let mut c = NetBuilder::new();
            let straw = c.place::<u32>("Straw");
            c.port(straw);
            b.seed(inside, [c.build().unwrap()]);
            b.exposed();
            b.build().unwrap()
        }
        let mut b = NetBuilder::new();
        let yard = b.place_nested::<Net>("Yard");
        b.seed(yard, [worker(1), worker(2)]);
        b.exposed();
        let net = b.build().unwrap();
        let mut ids = Vec::new();
        walk_all(&net, &mut |_, _, _, n| {
            ids.push(n.id());
            None::<()>
        });
        (net, ids)
    }

    /// The steps of a path, each `(place, token, net)`.
    fn steps(levels: &[(&str, &str, &str)]) -> Vec<PathStep> {
        levels
            .iter()
            .map(|&(place, token, net)| PathStep::Token {
                place: place.into(),
                token: token.into(),
                net: net.into(),
            })
            .collect()
    }

    #[test]
    fn the_walk_goes_down_before_it_goes_on() {
        let (net, ids) = yard();
        assert_eq!(ids.len(), 4, "two workers, a crate in each");
        let mut paths = Vec::new();
        walk_all(&net, &mut |_, way, _, _| {
            paths.push(path_of(way));
            None::<()>
        });
        assert_eq!(
            paths,
            [
                steps(&[("Yard", "0", "")]),
                // The crate is seeded after the work, so it has the next id.
                steps(&[("Yard", "0", ""), ("Crate", "1", "")]),
                steps(&[("Yard", "1", "")]),
                steps(&[("Yard", "1", ""), ("Crate", "2", "")]),
            ]
        );
    }

    /// A net that a firing holds is found by its id where a walk of the
    /// tokens that firings took comes to it: in a token taken from a place, from
    /// a port by the net around it and by the subnet's own firing, and inside
    /// such a net. The level of a token taken stays with the net whose firing
    /// took it, and the path goes through the subnet all the same. A walk of
    /// the marking alone finds none of them, and no search finds the net
    /// asked.
    #[test]
    fn a_net_that_a_firing_holds_is_found_as_a_walk_comes_to_it() {
        /// A net whose `Take` takes the oldest bin at `Berth`, waiting for its
        /// launch, each bin with a lid inside it.
        fn harbour() -> NetBuilder {
            let bin = || {
                let mut b = NetBuilder::new();
                let lids = b.place_nested::<Net>("Lids");
                b.seed(lids, [NetBuilder::new().build().unwrap()]);
                b.build().unwrap()
            };
            let mut b = NetBuilder::new();
            b.exposed();
            let berth = b.place_nested::<Net>("Berth");
            b.port(berth);
            b.seed(berth, [bin(), bin(), bin()]);
            let take = (TakeArc::new(berth).named("bin"),);
            b.transition("Take", take, (), |_: Lent<Net>| ())
                .inline()
                .waits_for_launch();
            b
        }
        let mut b = harbour();
        let inside = b.subnet_place("Inside", harbour().build().unwrap());
        let theirs = b.port_of::<Net>(inside, "Berth");
        b.transition(
            "Take theirs",
            (TakeArc::new(theirs).named("bin"),),
            (),
            |_: Lent<Net>| (),
        )
        .inline()
        .waits_for_launch();
        let mut net = b.build().unwrap();
        net.subnet_scope(inside.id(), |inside| {
            let take = inside.transition_named("Take").unwrap();
            inside.fire(take).unwrap().expect("reserved");
        })
        .unwrap();
        for name in ["Take", "Take theirs"] {
            let take = net.transition_named(name).unwrap();
            net.fire(take).unwrap().expect("reserved");
        }

        type Walked = (Vec<Level>, Vec<PathStep>, String);
        let mut walked: HashMap<NetId, Walked> = HashMap::new();
        walk_all_held(&net, &mut |levels, way, name, inner| {
            let found = (levels.to_vec(), path_of(way), name.to_owned());
            walked.entry(inner.id()).or_insert(found);
            None::<()>
        });
        assert_eq!(walked.len(), 13, "a subnet, six bins and a lid in each");
        let held = |levels: &[Level]| {
            levels
                .iter()
                .any(|level| matches!(level, Level::Taken { .. }))
        };
        assert_eq!(
            walked.values().filter(|(levels, ..)| held(levels)).count(),
            6
        );
        for (id, walked) in &walked {
            let found = find_live(&net, *id).expect("the walk came to it");
            assert_eq!(found.nested_id, *id);
            assert_eq!(&(found.levels, found.path, found.name), walked);
            let located = locate(&net, *id, None).map(|(found, inner)| (found.levels, inner.id()));
            let rests = (!held(&walked.0)).then(|| (walked.0.clone(), *id));
            assert_eq!(located, rests);
        }
        assert!(find_live(&net, net.id()).is_none());
        assert!(locate(&net, net.id(), None).is_none());
    }

    /// A net is found by the path it was last seen at as a walk finds it:
    /// the same levels, path and name, by a path that still leads to it
    /// (the cheap way), and by a walk when the path leads to another net or
    /// to none, or names the place for a port, as an event lifted through
    /// it does.
    #[test]
    fn a_net_is_located_by_its_last_path_as_a_walk_finds_it() {
        let (mut net, ids) = yard();
        let walked = |net: &Net, id: NetId| {
            let (found, inner) = find_first(net, |inner| inner.id() == id).unwrap();
            (found.levels, found.path, found.name, inner.id())
        };
        let located = |net: &Net, id: NetId, path: &[PathStep]| {
            let (found, inner) = locate(net, id, Some(path)).unwrap();
            (found.levels, found.path, found.name, inner.id())
        };
        let crate_2 = steps(&[("Yard", "1", ""), ("Crate", "2", "")]);
        assert_eq!(located(&net, ids[3], &crate_2), walked(&net, ids[3]));
        assert_eq!(
            located(&net, ids[3], &steps(&[("Yard", "0", "")])),
            walked(&net, ids[3]),
            "a path to another net"
        );
        assert_eq!(
            located(&net, ids[3], &steps(&[("Yard", "7", "")])),
            walked(&net, ids[3]),
            "a path to no net"
        );
        // The first worker gone, the path to its crate leads nowhere, and
        // neither the path nor a walk finds the crate.
        let yard = net.place_named("Yard").unwrap();
        let (first, _) = net.tokens(yard).next().unwrap();
        net.remove(yard, first).unwrap();
        let crate_1 = steps(&[("Yard", "0", ""), ("Crate", "1", "")]);
        assert!(locate(&net, ids[1], Some(&crate_1)).is_none(), "gone");
        assert_eq!(located(&net, ids[3], &crate_1), walked(&net, ids[3]));

        // A bin in a port, which a walk reaches through its subnet and a
        // path through the place for the port names too.
        let mut b = NetBuilder::new();
        let berth = b.place_nested::<Net>("Berth");
        b.port(berth);
        b.seed(berth, [NetBuilder::new().build().unwrap()]);
        let dock = b.build().unwrap();
        let mut b = NetBuilder::new();
        let at = b.subnet_place("Dock", dock);
        b.port_of::<Net>(at, "Berth");
        let harbour = b.build().unwrap();
        let mut bins = Vec::new();
        walk_all(&harbour, &mut |_, _, _, inner| {
            bins.push(inner.id());
            None::<()>
        });
        let bin = bins[1];
        // An event lifted through the place for the port names the bin by
        // that place, which a path does not name.
        let through_the_window = steps(&[("Berth", "0", "")]);
        assert!(resolve_path(&harbour, &through_the_window).is_err());
        let (levels, path, ..) = located(&harbour, bin, &through_the_window);
        assert_eq!(
            path,
            [
                PathStep::Subnet {
                    place: "Dock".into()
                },
                steps(&[("Berth", "0", "")]).remove(0),
            ],
            "as the walk goes, through the subnet"
        );
        assert_eq!(levels, walked(&harbour, bin).0);
    }

    #[test]
    fn a_path_resolves_step_by_step_and_names_the_step_that_failed() {
        let (net, ids) = yard();
        let (found, inner) = resolve_path(&net, &steps(&[("Yard", "1", ""), ("Crate", "2", "")]))
            .unwrap()
            .unwrap();
        assert_eq!(found.nested_id, ids[3]);
        assert_eq!(inner.id(), ids[3]);
        assert_eq!(found.levels.len(), 2);
        assert_eq!(found.name, "", "a bare net is unnamed");
        assert!(
            resolve_path(&net, &[]).unwrap().is_none(),
            "the empty path is the loaded net"
        );
        for (path, says) in [
            (
                steps(&[("Lot", "0", "")]),
                "step 0 of the path: no place named \"Lot\"",
            ),
            (
                steps(&[("Yard", "9", "")]),
                "step 0 of the path: no token \"9\" in \"Yard\"",
            ),
            (steps(&[("Yard", "00", "")]), "no token \"00\""),
            (
                steps(&[("Yard", "0", "cabin")]),
                "holds no net named \"cabin\"",
            ),
            (
                steps(&[("Yard", "0", ""), ("Crate", "7", "")]),
                "step 1 of the path: no token \"7\" in \"Crate\"",
            ),
            (
                steps(&[("Yard", "0", ""), ("Todo", "0", "")]),
                "step 1 of the path: place \"Todo\" holds no nets",
            ),
            (
                vec![PathStep::Subnet {
                    place: "Yard".into(),
                }],
                "step 0 of the path: place \"Yard\" is not a subnet place",
            ),
        ] {
            let error = resolve_path(&net, &path).err().unwrap();
            assert!(error.contains(says), "{path:?}: {error}");
        }
    }

    #[test]
    fn descending_mutably_lifts_at_every_level() {
        let (mut net, ids) = yard();
        // As the runner asks of the net it loads.
        net.record_events(true);
        let (found, _) = find(&net, ids[1]).unwrap();
        let added = descend_mut(&mut net, &found.levels, |crate_net| {
            let straw = crate_net.place_ref::<u32>("Straw").unwrap();
            crate_net.put(straw, 7)
        })
        .unwrap();
        let events: Vec<Event> = net.drain_events().collect();
        assert_eq!(events.len(), 1);
        let lifted = Lifted::of(&events[0]).unwrap();
        assert_eq!(lifted.chain(), [ids[0], ids[1]]);
        assert!(matches!(lifted.event, Event::Added { token, .. } if *token == added));
        assert!(lifted.live(&net).is_some_and(|n| n.id() == ids[1]));
    }
}
