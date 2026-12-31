//! What a net waits for, as the wire carries it (PROTOCOL.md §5 `waiting`):
//! the library's answer, [`petritype::Waiting`], its paths from the loaded
//! net down, each with the nested id of the net it leads to, instants as
//! the wire writes them and token ids as strings. Its words name a net as
//! a request addresses it (PROTOCOL.md §3), where the library's name one
//! by its template or its id. Where the library cannot name a holder, a
//! firing of the net around a subnet that holds one of its port's tokens,
//! the subnet the net asked or one below it, the runner names it from that
//! net, as a field and in the words; and it finds from the loaded net the
//! firing that has the thread a net inside waits for, and names the net of
//! one that holds the net asked, or a net around it, where something is
//! due, enabled or reserved there.

use petritype::{Net, NetId, PlaceId};

use crate::errors::{Named, WireNet, renamed};
use crate::protocol::{self, PathStep, WaitingDue, WaitingHolderState, WaitingKind, WaitingUse};
use crate::time::iso8601;
use crate::translate;

use super::address::{along, step_into};

/// For a subnet, the net around it and the place that net has for each of
/// the subnet's ports, as `(port, window)` pairs.
pub(super) type Around<'a> = Option<(&'a Net, &'a [(PlaceId, PlaceId)])>;

/// The net around a subnet, its place for each of the subnet's ports as
/// `(port, window)` pairs, and its address from the loaded net.
type Windowed<'a> = (&'a Net, Vec<(PlaceId, PlaceId)>, Address);

/// The net of a firing that holds the net asked, or a net around it, which
/// no way down from the net asked leads to: its address from the loaded net,
/// and its name in the library's words and on the wire.
pub(super) struct HolderAround {
    address: Address,
    named: Named,
}

impl HolderAround {
    /// The net `id` of the tree of `outer`, the loaded net, `loaded` its id
    /// and the name `load` gave it: `None` for one that is not there.
    pub(super) fn find(outer: &Net, id: NetId, loaded: (NetId, &'static str)) -> Option<Self> {
        if outer.id() == id {
            return Some(HolderAround {
                address: (None, None),
                named: Named::in_tree(outer, loaded),
            });
        }
        let found = super::address::find_live(outer, id)?;
        let net = *super::address::along_path(outer, &found.path).last()?;
        Some(HolderAround {
            named: Named::in_tree(net, loaded),
            address: (Some(found.path), Some(id.to_string())),
        })
    }
}

/// `found`, what the net `asked` waits for, as the wire carries it,
/// `prefix` the path from the loaded net to `asked`, empty for the loaded
/// net itself, `around` the net around `asked` where it is a subnet, and
/// `loaded` the loaded net's id and the name `load` gave it.
pub(super) fn wire(
    asked: &Net,
    prefix: &[PathStep],
    around: Around<'_>,
    loaded: (NetId, &'static str),
    found: &petritype::Waiting,
) -> protocol::Waiting {
    wire_held(asked, prefix, around, loaded, (found, None))
}

/// [`wire`], `whose` the net of the firing that holds the net something is
/// due in, or `asked` itself, where that is around `asked`.
pub(super) fn wire_held(
    asked: &Net,
    prefix: &[PathStep],
    around: Around<'_>,
    loaded: (NetId, &'static str),
    (found, whose): (&petritype::Waiting, Option<&HolderAround>),
) -> protocol::Waiting {
    let way = |steps: &[petritype::PathStep]| way(asked, prefix, steps);
    let named = |net: &Net| Named::in_tree(net, loaded);
    // The firing that holds a net, which `words` name by its net, and the
    // words with that net named as a request addresses it.
    let of_the_net = |held: &petritype::WaitingHolder, words: &str| {
        let (holder, named) = match whose {
            Some(HolderAround { address, named }) => {
                (holder(held, &|_| address.clone()), Some(named))
            }
            None => (holder(held, &way), None),
        };
        let inside = || named_at(asked, held.path.as_deref()?, loaded);
        let words = match named.cloned().or_else(inside) {
            Some(named) => renamed(words, &[("of ", named)]),
            None => words.to_owned(),
        };
        (holder, words)
    };
    let (path, nested_id) = way(found.path());
    let mut said = protocol::Waiting {
        kind: WaitingKind::Launch,
        words: found.words().to_owned(),
        firing: None,
        transition: None,
        path,
        nested_id,
        at: None,
        what: None,
        switched_off: None,
        clock: None,
        token: None,
        amount: None,
        token_use: None,
        holder: None,
    };
    match found {
        petritype::Waiting::Launch(launch) => {
            said.firing = Some(launch.firing.get());
            said.transition = Some(launch.name.clone());
            said.clock = launch.clock.as_ref().map(|clock| {
                let clock = petritype::Waiting::Clock(clock.clone());
                Box::new(wire_held(asked, prefix, around, loaded, (&clock, whose)))
            });
        }
        petritype::Waiting::Thread(thread) => {
            said.kind = WaitingKind::Thread;
            said.firing = thread.firing.map(|firing| firing.get());
            said.transition = Some(thread.name.clone());
            said.holder = Some(holder(&thread.holder, &|_| (None, None)));
        }
        petritype::Waiting::Clock(clock) => {
            said.kind = WaitingKind::Clock;
            said.firing = clock.what.firing().map(|firing| firing.get());
            said.transition = Some(clock.name.clone());
            said.at = Some(iso8601(clock.at));
            said.what = Some(due(clock.what));
            said.switched_off = Some(clock.switched_off);
            if let Some(held) = &clock.holder {
                let (holder, words) = of_the_net(held, &said.words);
                (said.holder, said.words) = (Some(holder), words);
            }
        }
        petritype::Waiting::Switch(switch) => {
            said.kind = WaitingKind::Switch;
            said.firing = Some(switch.firing.get());
            said.transition = Some(switch.name.clone());
        }
        petritype::Waiting::FreeToken(free) => {
            said.kind = WaitingKind::FreeToken;
            said.transition = Some(free.name.clone());
            said.token = free.token.as_ref().map(token);
            said.amount = free.amount.as_ref().map(amount);
            said.token_use = Some(token_use(free.token_use));
            said.holder = match &free.holder {
                Some(holder) => {
                    let nets: Vec<(&str, Named)> = holder_nets(asked, free.path.len(), holder)
                        .into_iter()
                        .map(|(lead, net)| (lead, named(net)))
                        .collect();
                    said.words = renamed(&said.words, &nets);
                    Some(self::holder(holder, &way))
                }
                None => around_of(asked, prefix, around, &free.path).and_then(
                    |(net, windows, address)| {
                        let token = free.token.as_ref()?;
                        let holder = around_holder((net, &windows), address, token)?;
                        let named = named(net);
                        said.words =
                            around_words(&said.words, free.token_use, (net, named.wire()), &holder);
                        Some(holder)
                    },
                ),
            };
        }
        petritype::Waiting::Held(held) => {
            said.kind = WaitingKind::Held;
            said.token = held.token.as_ref().map(token);
            if held.token.is_some() {
                said.holder = Some(holder(&held.holder, &way));
            } else {
                // The net asked is itself held, by a firing around it.
                let (holder, words) = of_the_net(&held.holder, &said.words);
                (said.holder, said.words) = (Some(holder), words);
            }
        }
        _ => {}
    }
    said
}

fn due(what: petritype::DueKind) -> WaitingDue {
    match what {
        petritype::DueKind::Recheck => WaitingDue::Recheck,
        petritype::DueKind::Deadline(_) => WaitingDue::Deadline,
        petritype::DueKind::Try(_) => WaitingDue::Try,
        _ => WaitingDue::Fire,
    }
}

fn token_use(token_use: petritype::TokenUse) -> WaitingUse {
    match token_use {
        petritype::TokenUse::Read => WaitingUse::Read,
        petritype::TokenUse::Handed => WaitingUse::Handed,
        petritype::TokenUse::AtPlace => WaitingUse::AtPlace,
        petritype::TokenUse::Change => WaitingUse::Change,
        _ => WaitingUse::Take,
    }
}

/// `reason`, why a run ended, as the wire carries it.
pub(super) fn end_reason(reason: petritype::EndReason) -> protocol::EndReason {
    match reason {
        petritype::EndReason::InstantReached => protocol::EndReason::InstantReached,
        petritype::EndReason::Stopped => protocol::EndReason::Stopped,
        petritype::EndReason::LaunchLimitReached => protocol::EndReason::LaunchLimitReached,
        petritype::EndReason::Waiting => protocol::EndReason::Waiting,
        petritype::EndReason::HorizonReached => protocol::EndReason::HorizonReached,
        _ => protocol::EndReason::AtRest,
    }
}

/// `found`, one thing that a run of `outer`, the loaded net, waited for as it
/// stopped, as the wire carries it (PROTOCOL.md §6.3), `loaded` the net's id and
/// the name `load` gave it.
pub(super) fn waited_for(
    outer: &Net,
    loaded: (NetId, &'static str),
    found: &petritype::WaitedFor,
) -> protocol::WaitedFor {
    use protocol::WaitedForKind as Kind;
    let (path, nested_id) = way(outer, &[], &found.path);
    let mut words = found.words.clone();
    // The firings that the words name are of these nets.
    let mut nets: Vec<(&str, Named)> = Vec::new();
    for by in &found.held_back_by {
        match by {
            petritype::HeldBackBy::HeldNet { holder, .. }
                if found.kind != petritype::WaitedForKind::FreeToken =>
            {
                let path = holder.path.as_deref().unwrap_or_default();
                nets.extend(named_at(outer, path, loaded).map(|named| ("of ", named)));
            }
            petritype::HeldBackBy::Token {
                holder: Some(holder),
                ..
            } if found.kind == petritype::WaitedForKind::FreeToken => {
                let of = holder_nets(outer, found.path.len(), holder).into_iter();
                nets.extend(of.map(|(lead, net)| (lead, Named::in_tree(net, loaded))));
            }
            _ => {}
        }
    }
    if !nets.is_empty() {
        words = renamed(&words, &nets);
    }
    let held: Vec<protocol::HeldBackBy> = found
        .held_back_by
        .iter()
        .map(|by| held_back_by(outer, &found.path, by))
        .collect();
    protocol::WaitedFor {
        kind: match found.kind {
            petritype::WaitedForKind::Launch => Kind::Launch,
            petritype::WaitedForKind::Thread => Kind::Thread,
            petritype::WaitedForKind::Switch => Kind::Switch,
            petritype::WaitedForKind::FreeToken => Kind::FreeToken,
            petritype::WaitedForKind::Held => Kind::Held,
            petritype::WaitedForKind::AbandonedFunction => Kind::AbandonedFunction,
            petritype::WaitedForKind::InFlight => Kind::InFlight,
            _ => Kind::Clock,
        },
        words,
        path,
        nested_id,
        transition: found.name.clone(),
        firing: found.firing.map(petritype::FiringId::get),
        at: found.at.map(iso8601),
        what: found.what.map(due),
        held_back_by: (!held.is_empty()).then_some(held),
    }
}

/// `by`, what holds back something in the net `path` leads to from `outer`, the
/// loaded net, as the wire carries it.
fn held_back_by(
    outer: &Net,
    path: &[petritype::PathStep],
    by: &petritype::HeldBackBy,
) -> protocol::HeldBackBy {
    use petritype::HeldBackBy as By;
    use protocol::HeldBackByKind as Kind;
    let holder =
        |held: &petritype::WaitingHolder| Some(holder(held, &|way| self::way(outer, &[], way)));
    let mut said = protocol::HeldBackBy {
        kind: Kind::SwitchedOff,
        holder: None,
        next_try_at: None,
        why: None,
        outranked_by: None,
        token: None,
        amount: None,
        token_use: None,
    };
    match by {
        By::HeldNet {
            holder: held,
            next_try_at,
            ..
        } => {
            said.kind = Kind::HeldNet;
            said.holder = holder(held);
            said.next_try_at = next_try_at.map(iso8601);
        }
        By::Token {
            holder: held,
            next_try_at,
            token,
            amount,
            token_use,
            ..
        } => {
            said.kind = Kind::Token;
            said.holder = held.as_ref().and_then(holder);
            said.next_try_at = next_try_at.map(iso8601);
            said.token = token.as_ref().map(self::token);
            said.amount = amount.as_ref().map(self::amount);
            said.token_use = Some(self::token_use(*token_use));
        }
        By::Thread { holder: held, .. } => {
            said.kind = Kind::Thread;
            said.holder = holder(held);
        }
        By::NotFiredHere { why, .. } => {
            said.kind = Kind::NotFiredHere;
            said.why = Some(match why {
                petritype::NotFiredHere::Driven => protocol::NotFiredHere::Driven,
                petritype::NotFiredHere::HeldStill => protocol::NotFiredHere::HeldStill,
                _ => protocol::NotFiredHere::Around,
            });
        }
        By::Outranked { outranker, .. } => {
            said.kind = Kind::Outranked;
            let net = along(outer, path).last().copied().unwrap_or(outer);
            let mut transitions = net.transitions();
            let named = transitions.find(|(id, _)| *id == outranker.transition);
            said.outranked_by = named.map(|(_, transition)| protocol::OutrankedBy {
                transition: transition.name.to_owned(),
                priority: outranker.priority,
                firing: outranker.firing.map(petritype::FiringId::get),
            });
        }
        By::AbandonedFunction { holder: held, .. } => {
            said.kind = Kind::AbandonedFunction;
            said.holder = holder(held);
        }
        _ => {}
    }
    said
}

/// `said`, what a net inside `outer`, the loaded net, waits for, as [`wire`]
/// made it: where that is a thread, with the first firing that has one, in
/// the order the tree is walked from the loaded net down, each net's in the
/// order launched, its path and nested id, and its net named in the words as
/// a request addresses it (PROTOCOL.md §5). The library names the same
/// firing, from a net that no way leads from to it.
pub(super) fn with_thread_holder(
    mut said: protocol::Waiting,
    outer: &Net,
    loaded: (NetId, &'static str),
) -> protocol::Waiting {
    if said.kind != WaitingKind::Thread {
        return said;
    }
    let found = match on_a_thread(outer) {
        Some(has) => Some((outer, (None, None), has)),
        None => super::address::find_first(outer, |net| on_a_thread(net).is_some()).and_then(
            |(found, net)| {
                let address = (Some(found.path), Some(found.nested_id.to_string()));
                Some((net, address, on_a_thread(net)?))
            },
        ),
    };
    let Some((net, (path, nested_id), (firing, transition, cancel_asked))) = found else {
        return said;
    };
    let whose = format!(
        "firing {firing} of transition {transition:?} of {}",
        Named::in_tree(net, loaded).wire()
    );
    if let Some((what, rest)) = said.words.split_once(WAITS)
        && let Some((_, rest)) = rest.split_once(HAS)
    {
        said.words = format!("{what}{WAITS}{whose}{HAS}{rest}");
    }
    said.holder = Some(protocol::WaitingHolder {
        firing: Some(firing),
        transition,
        path,
        nested_id,
        state: WaitingHolderState::InFlight,
        cancel_asked,
    });
    said
}

/// `work`, what a transition of `asked` waits for along an arc whose filter
/// asks for nothing in flight inside, as the wire carries it, `prefix` the
/// path from the loaded net to `asked` (PROTOCOL.md §5.2).
pub(super) fn work_inside(
    asked: &Net,
    prefix: &[PathStep],
    work: &petritype::WorkInside,
) -> protocol::WorkInside {
    protocol::WorkInside {
        arc: work.arc.clone(),
        token: token(&work.token),
        holder: holder(&work.holder, &|steps| way(asked, prefix, steps)),
    }
}

/// `failure`, why the filter of an arc of a transition of `asked` refused a
/// token for one of the library's keys, as the wire carries it, `prefix` the path
/// from the loaded net to `asked` (PROTOCOL.md §5.2).
pub(super) fn failure_inside(
    asked: &Net,
    prefix: &[PathStep],
    failure: &petritype::FailureInside,
) -> protocol::FailureInside {
    let protocol::WaitingToken { place, port, id } = token(&failure.token);
    let (path, nested_id) = way(asked, prefix, &failure.path);
    let (transition, criterion) = match &failure.what {
        petritype::Unjudged::Transition { name, .. } => (Some(name.clone()), None),
        petritype::Unjudged::Criterion { name, subnet, .. } => {
            let (place, port) = match subnet {
                Some(subnet) => (subnet.clone(), Some(name.clone())),
                None => (name.clone(), None),
            };
            (None, Some(protocol::CriterionPlace { place, port }))
        }
        // What a later core cannot judge, which a reader knows by neither.
        _ => (None, None),
    };
    protocol::FailureInside {
        key: failure.key.to_owned(),
        place,
        port,
        token: id,
        path,
        nested_id,
        transition,
        criterion,
        error_type: "panic".to_owned(),
        message: failure.error.message.clone(),
    }
}

/// The net `path` leads down to from `asked`, that net for an empty one, as
/// the library and the wire name it.
fn named_at(
    asked: &Net,
    path: &[petritype::PathStep],
    loaded: (NetId, &'static str),
) -> Option<Named> {
    let nets = along(asked, path);
    let net = match path {
        [] => asked,
        _ if nets.len() == path.len() => nets.last()?,
        _ => return None,
    };
    Some(Named::in_tree(net, loaded))
}

/// What the library's words say before the firing that has a thread, and
/// after its net.
const WAITS: &str = " waits for a thread: ";
const HAS: &str = " has one, until it lands";

/// The first firing of `net`'s own in flight on a thread, in the order
/// launched, by its id and its transition's name, with whether its cancel
/// was asked.
fn on_a_thread(net: &Net) -> Option<(u64, String, bool)> {
    net.firings_in_flight().into_iter().find_map(|each| {
        let (_, info) = net.transitions().find(|(id, _)| *id == each.transition)?;
        (info.runs == petritype::Runs::Thread)
            .then(|| (each.firing.get(), info.name.to_owned(), each.cancel_asked))
    })
}

/// A path from the loaded net and the nested id of the net it leads to,
/// neither for the loaded net.
pub(super) type Address = (Option<Vec<PathStep>>, Option<String>);

/// A token, by its place, a port's by its pair, and its id as a string.
pub(super) fn token(token: &petritype::WaitingToken) -> protocol::WaitingToken {
    let (place, port) = match &token.subnet {
        Some(subnet) => (subnet.clone(), Some(token.name.clone())),
        None => (token.name.clone(), None),
    };
    protocol::WaitingToken {
        place,
        port,
        id: token.id.map(|id| id.to_string()),
    }
}

/// An amount, by its place, a port's by its pair.
fn amount(amount: &petritype::WaitingAmount) -> protocol::WaitingAmount {
    let (place, port) = match &amount.subnet {
        Some(subnet) => (subnet.clone(), Some(amount.name.clone())),
        None => (amount.name.clone(), None),
    };
    protocol::WaitingAmount {
        place,
        port,
        amount: amount.amount,
    }
}

/// The firing that holds a token, its path by `way`, handed an empty one
/// where no way down leads to its net.
fn holder(
    holder: &petritype::WaitingHolder,
    way: &dyn Fn(&[petritype::PathStep]) -> Address,
) -> protocol::WaitingHolder {
    let (path, nested_id) = way(holder.path.as_deref().unwrap_or_default());
    protocol::WaitingHolder {
        firing: Some(holder.firing.get()),
        transition: holder.name.clone(),
        path,
        nested_id,
        state: match holder.state {
            petritype::HolderState::Keeps => WaitingHolderState::Keeps,
            petritype::HolderState::InFlight => WaitingHolderState::InFlight,
            petritype::HolderState::Reserved => WaitingHolderState::Reserved,
            petritype::HolderState::BetweenTries => WaitingHolderState::BetweenTries,
            _ => WaitingHolderState::Reads,
        },
        cancel_asked: holder.cancel_asked,
    }
}

/// The net around the net that waits for a free token where the library
/// names no holder, which it cannot see from that net: for a wait in a
/// subnet below `asked`, the net the wait's `path` leads to less its last
/// step, a step into a subnet place; for a wait in `asked`, itself a
/// subnet, `around`. With that net's place for each of the subnet's ports,
/// as `(port, window)` pairs, and its address from the loaded net, `prefix`
/// being the path to `asked`. `None` for a wait in a net no window reaches:
/// a net a token carries, or `asked` with no net around it.
fn around_of<'a>(
    asked: &'a Net,
    prefix: &[PathStep],
    around: Around<'a>,
    path: &[petritype::PathStep],
) -> Option<Windowed<'a>> {
    match path.split_last() {
        None => {
            let (net, windows) = around?;
            // The subnet's path less its last step, with the nested id of
            // the net around; neither for the loaded net.
            let address = match prefix.split_last() {
                Some((_, above)) if !above.is_empty() => {
                    (Some(above.to_vec()), Some(net.id().to_string()))
                }
                _ => (None, None),
            };
            Some((net, windows.to_vec(), address))
        }
        Some((petritype::PathStep::Subnet { place: seat }, above)) => {
            let nets = along(asked, above);
            if nets.len() != above.len() {
                return None;
            }
            let net = nets.last().copied().unwrap_or(asked);
            let subnet = net.subnet(*seat)?;
            let windows = net
                .places()
                .filter(|(_, info)| info.port_of == Some(*seat))
                .filter_map(|(window, info)| Some((subnet.place_named(info.name)?, window)))
                .collect();
            Some((net, windows, way(asked, prefix, above)))
        }
        Some(_) => None,
    }
}

/// The firing of the net around a subnet, `net` with its windows, that
/// holds `token`, at one of the subnet's ports, which the library asked of
/// the subnet, or of a net above it, cannot see: the first
/// [`Net::token_held_by`] names there, the oldest launched, as the Python
/// library names it. It reads the token while its firing is reserved, in
/// flight or between tries, and its abandoned function keeps it where there is
/// one. Its
/// path and nested id are `address`, that of the net around.
fn around_holder(
    (net, windows): (&Net, &[(PlaceId, PlaceId)]),
    (path, nested_id): Address,
    token: &petritype::WaitingToken,
) -> Option<protocol::WaitingHolder> {
    let &(_, window) = windows.iter().find(|&&(port, _)| port == token.place)?;
    let holder = net
        .token_held_by(window, token.id?)
        .into_iter()
        .find(|holder| holder.net == net.id())?;
    // One between tries may read it beside the abandoned function of its last
    // try, which is told first.
    let its_function = net
        .abandoned()
        .iter()
        .any(|each| each.net == net.id() && each.firing == holder.firing);
    let reads = holder.reserved
        || (holder.between_tries && !its_function)
        || net
            .firings_in_flight()
            .iter()
            .any(|each| each.firing == holder.firing);
    let transition = net
        .transitions()
        .find(|(id, _)| *id == holder.transition)
        .map_or_else(
            || holder.transition.to_string(),
            |(_, info)| info.name.to_owned(),
        );
    Some(protocol::WaitingHolder {
        firing: Some(holder.firing.get()),
        transition,
        path,
        nested_id,
        state: if reads {
            WaitingHolderState::Reads
        } else {
            WaitingHolderState::Keeps
        },
        cancel_asked: holder.cancel_asked,
    })
}

/// What the library's words call a firing of the net around a subnet,
/// which it cannot see.
const AROUND: &str = "a firing of a net around this one";

/// How the library's words end why a transition waits for a token a
/// firing reads.
const LANDED: &str = "Fire it again once that firing has landed";

/// Until when they say that a firing around reads it.
const READS_UNTIL: &str = "until it lands,";

/// How they end it for one an abandoned function keeps, which its filter
/// over all would be handed.
const RETURNED: &str = "Fire it again once the function has returned";

/// Why a transition that would take a token an abandoned function keeps
/// waits, in the library's words, which it does not export: a unit test
/// holds them to the library's.
const KEPT_WHY: &str = "a firing that ran out of time, passed its deadline or was cancelled \
                        keeps every token it was handed in use, those put back included, while \
                        its function, abandoned, has not returned. Make the change once the \
                        function has returned";

/// The nets the library's words for a token in use that `holder` holds, which
/// a transition of a net `here` steps below `asked` waits for, name by the library's name for each, as they name them, each
/// with the words just before it: where the holder is a firing in flight,
/// reserved or between tries in a net the token carries, that net, ` in net "NetId(9)"`,
/// and where it is deeper, the net the token carries,
/// `, a net inside net "Ship"`; where it reads the token across a port, the
/// subnet, ` of net "Desk"`. None where the holder is in the net of the
/// transition that waits, or where no path leads to its net.
fn holder_nets<'a>(
    asked: &'a Net,
    here: usize,
    holder: &petritype::WaitingHolder,
) -> Vec<(&'static str, &'a Net)> {
    let Some(path) = holder.path.as_deref() else {
        return Vec::new();
    };
    let nets = along(asked, path);
    if nets.len() != path.len() || nets.len() <= here {
        return Vec::new();
    }
    match holder.state {
        petritype::HolderState::InFlight
        | petritype::HolderState::Reserved
        | petritype::HolderState::BetweenTries => inside_nets(&path[here..], &nets[here..]),
        _ => vec![("of ", nets[here])],
    }
}

/// The nets the library's words name of a firing in a net a token carries,
/// `path` the way down to it from the net the token is asked of and `nets`
/// those on the way: its own, and where it is deeper, the net the token
/// carries.
fn inside_nets<'a>(path: &[petritype::PathStep], nets: &[&'a Net]) -> Vec<(&'static str, &'a Net)> {
    let Some(&busy) = nets.last() else {
        return Vec::new();
    };
    // The net the token carries is the one its token's step leads
    // to, after a step into a subnet where the token is at a port.
    let carrier = path
        .iter()
        .position(|step| matches!(step, petritype::PathStep::Token { .. }))
        .map(|at| nets[at])
        .filter(|carrier| carrier.id() != busy.id());
    std::iter::once(("in ", busy))
        .chain(carrier.map(|carrier| ("inside ", carrier)))
        .collect()
}

/// [`inside_nets`] of the firing a transition of `asked` waits for, the work
/// inside a token. None where its path leads to no net.
pub(super) fn work_nets<'a>(
    asked: &'a Net,
    work: &petritype::WorkInside,
) -> Vec<(&'static str, &'a Net)> {
    let path = work.holder.path.as_deref().unwrap_or_default();
    let nets = along(asked, path);
    if nets.len() != path.len() {
        return Vec::new();
    }
    inside_nets(path, &nets)
}

/// `words`, the library's for a free token at a port of a subnet that
/// `holder`, a firing of `net`, the net around, holds, naming that firing
/// as the library names one it sees across a port, by its transition and
/// its net, here as the wire names it, `wire` (`firing 1 of transition
/// "Glance" of net "office"`), as the Python runner does: one that reads
/// the token reads it until it lands, or, between tries, until it lands, fails
/// for good or is cancelled; an abandoned function was handed it
/// until it returns, its firing reading it too where that is between tries, and
/// why the transition waits is why it waits for such a function. Words not of that form are handed back as they are.
fn around_words(
    words: &str,
    token_use: petritype::TokenUse,
    (net, wire): (&Net, &WireNet),
    holder: &protocol::WaitingHolder,
) -> String {
    let Some(firing) = holder.firing else {
        return words.to_owned();
    };
    let who = format!(
        "firing {firing} of transition {:?} of {wire}",
        holder.transition
    );
    let abandoned = net
        .abandoned()
        .into_iter()
        .find(|each| each.net == net.id() && each.firing.get() == firing);
    let between = net
        .firings_between_tries()
        .iter()
        .any(|each| each.firing.get() == firing);
    let Some(abandoned) = abandoned.filter(|_| holder.state == WaitingHolderState::Keeps) else {
        if between {
            return words
                .replacen(AROUND, &format!("{who}, between tries,"), 1)
                .replacen(
                    READS_UNTIL,
                    "until it lands, fails for good or is cancelled,",
                    1,
                )
                .replacen(LANDED, "Fire it again once that firing has ended", 1);
        }
        return words.replacen(AROUND, &who, 1);
    };
    let what = match token_use {
        petritype::TokenUse::Handed => "a token its filter would be handed",
        _ => "a token it would take",
    };
    let reads = format!("{AROUND} reads {what}, until it lands, and ");
    let Some(start) = words.find(&reads) else {
        return words.to_owned();
    };
    let why = start + reads.len();
    let Some(landed) = words[why..].find(LANDED).map(|at| why + at) else {
        return words.to_owned();
    };
    let why = match token_use {
        petritype::TokenUse::Handed => format!("{}{RETURNED}", &words[why..landed]),
        _ => KEPT_WHY.to_owned(),
    };
    let (and_reads, and_ended) = match between {
        true => (
            ", and the firing, between tries, reads it, until it lands, fails for good or is \
             cancelled",
            " and that firing has ended",
        ),
        false => ("", ""),
    };
    let how = match abandoned.kind {
        petritype::FailureKind::TimedOut => "ran out of time",
        petritype::FailureKind::DeadlinePassed => "passed its deadline",
        _ => "was cancelled",
    };
    format!(
        "{}the function of {who}, abandoned when its firing {how}, was handed {what}, until it \
         returns{and_reads}, and {why}{and_ended}{}",
        &words[..start],
        &words[landed + LANDED.len()..]
    )
}

/// The path from the loaded net to the net `steps` lead to from `asked`,
/// `prefix` the path to `asked`, with that net's nested id; neither for the
/// loaded net. A step through a token a firing took is followed where the
/// place keeps it. Where a step leads to no net, as no live marking would,
/// the path stops there and has no nested id.
pub(super) fn way(asked: &Net, prefix: &[PathStep], steps: &[petritype::PathStep]) -> Address {
    let mut path = prefix.to_vec();
    let mut at = Some(asked);
    for step in steps {
        let Some(net) = at else {
            break;
        };
        let name = place_name(net, step.place());
        match step {
            petritype::PathStep::Token {
                token, net: named, ..
            } => path.push(translate::step(&name, *token, named)),
            petritype::PathStep::Subnet { .. } => path.push(translate::subnet_step(&name)),
            _ => {}
        }
        at = step_into(net, step);
    }
    if path.is_empty() {
        return (None, None);
    }
    (Some(path), at.map(|net| net.id().to_string()))
}

/// The name of `place` in `net`.
fn place_name(net: &Net, place: PlaceId) -> String {
    net.places()
        .find(|(id, _)| *id == place)
        .map_or_else(|| place.to_string(), |(_, info)| info.name.to_owned())
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::mpsc::{self, Sender};

    use petritype::{ExternalState, Guard, Lent, Net, NetBuilder, PlaceId, ReadArc, TakeArc};
    use serde_json::{Value, json};

    use super::wire;
    use crate::protocol::PathStep;

    /// The name `load` gave the loaded net, here.
    const LOADED: &str = "office";

    /// What the loaded net `net` waits for, on the wire.
    fn said(net: &Net) -> Value {
        let found = net.waiting().expect("the net waits");
        serde_json::to_value(wire(net, &[], None, (net.id(), LOADED), &found)).unwrap()
    }

    /// A transition function that waits until the test sends, and the
    /// sender that lets it go.
    fn held() -> (Sender<()>, impl Fn() + Send + Sync + 'static) {
        let (go, wait) = mpsc::channel::<()>();
        let wait = Mutex::new(wait);
        (go, move || {
            let _ = wait.lock().unwrap().recv();
        })
    }

    /// A ship of the net's `Yard`, whose `Inspect` reads its hold and is in
    /// flight, and `Unload`, which would take it or, where `reads`, read it.
    fn harbour(reads: bool) -> (Net, Sender<()>) {
        let (go, wait) = held();
        let mut ship = NetBuilder::new();
        let hold = ship.place::<u32>("Hold");
        ship.seed(hold, [1]);
        let inspect = ship
            .transition(
                "Inspect",
                (ReadArc::new(hold).named("hold"),),
                (),
                move |_: &u32| wait(),
            )
            .id();
        let mut b = NetBuilder::new();
        let yard = b.place_nested::<Net>("Yard");
        b.seed(yard, [ship.build().unwrap()]);
        if reads {
            b.transition(
                "Count",
                (ReadArc::new(yard).named("ship"),),
                (),
                |_: &Net| {},
            );
        } else {
            b.transition(
                "Unload",
                (TakeArc::new(yard).named("ship"),),
                (),
                |_: Lent<Net>| {},
            );
        }
        let mut net = b.build().unwrap();
        let carrier = net.tokens(yard.id()).next().unwrap().0;
        net.nested_scope(yard.id(), carrier, |nets| {
            nets[0].1.fire(inspect).unwrap().expect("named");
        })
        .unwrap();
        (net, go)
    }

    /// A holder in flight in the net a token carries is told by its path
    /// from the loaded net and that net's nested id; a token read is told
    /// so.
    #[test]
    fn a_holder_inside_is_told_by_its_path_and_nested_id() {
        for reads in [false, true] {
            let (net, go) = harbour(reads);
            let yard = net.place_named("Yard").unwrap();
            let carrier = net.tokens(yard).next().unwrap().0;
            let ship = net.nested(yard, carrier).unwrap()[0].1.id();
            let waiting = said(&net);
            assert_eq!(waiting["kind"], "free_token");
            assert_eq!(waiting["use"], if reads { "read" } else { "take" });
            assert_eq!(
                waiting["token"],
                json!({"place": "Yard", "id": carrier.to_string()})
            );
            assert_eq!(
                waiting["holder"],
                json!({
                    "firing": 1,
                    "transition": "Inspect",
                    "path": [{"place": "Yard", "token": carrier.to_string(), "net": ""}],
                    "nested_id": ship.to_string(),
                    "state": "in_flight",
                })
            );
            go.send(()).unwrap();
        }
    }

    /// A token at a port of a subnet place, read in the subnet, is told by
    /// the port's pair, and its holder by the subnet's path and nested id.
    #[test]
    fn a_token_at_a_port_is_told_by_its_pair() {
        let (go, wait) = held();
        let mut desk = NetBuilder::new();
        let inbox = desk.place::<u32>("Inbox");
        desk.port(inbox);
        desk.seed(inbox, [1]);
        let peek = desk
            .transition(
                "Peek",
                (ReadArc::new(inbox).named("inbox"),),
                (),
                move |_: &u32| wait(),
            )
            .id();
        let mut b = NetBuilder::new();
        let desk = b.subnet_place("Desk", desk.build().unwrap());
        let window = b.port_of::<u32>(desk, "Inbox");
        b.transition(
            "Grab",
            (TakeArc::new(window).named("letter"),),
            (),
            |_: Lent<u32>| {},
        );
        let mut net = b.build().unwrap();
        net.subnet_scope(desk.id(), |desk| desk.fire(peek).unwrap().expect("named"))
            .unwrap();
        let letter = net.tokens(window.id()).next().unwrap().0;
        let subnet = net.subnet(desk.id()).unwrap().id();
        let waiting = said(&net);
        assert_eq!(
            waiting["token"],
            json!({"place": "Desk", "port": "Inbox", "id": letter.to_string()})
        );
        assert_eq!(
            waiting["holder"],
            json!({
                "firing": 1,
                "transition": "Peek",
                "path": [{"place": "Desk"}],
                "nested_id": subnet.to_string(),
                "state": "reads",
            })
        );
        go.send(()).unwrap();
    }

    /// `Desk`, a subnet whose port `Inbox` holds a letter its `File` would
    /// take, beside `Glance`, which reads the letter through the port and
    /// runs `glance`; the place the net has for the port.
    fn office(glance: impl Fn() + Send + Sync + 'static) -> (NetBuilder, PlaceId, PlaceId) {
        let mut desk = NetBuilder::new();
        let inbox = desk.place::<u32>("Inbox");
        desk.port(inbox);
        desk.seed(inbox, [1]);
        desk.transition(
            "File",
            (TakeArc::new(inbox).named("letter"),),
            (),
            |_: Lent<u32>| {},
        )
        .inline();
        let mut b = NetBuilder::new();
        let desk = b.subnet_place("Desk", desk.build().unwrap());
        let window = b.port_of::<u32>(desk, "Inbox");
        b.transition(
            "Glance",
            (ReadArc::new(window).named("letter"),),
            (),
            move |_: &u32| glance(),
        );
        (b, desk.id(), window.id())
    }

    /// What the subnet at `seat` of `around` waits for, on the wire, its
    /// path `prefix`, the holder named from `around`, in the tree of the
    /// loaded net `loaded`.
    fn said_inside(
        around: &Net,
        seat: PlaceId,
        window: PlaceId,
        prefix: &[PathStep],
        loaded: petritype::NetId,
    ) -> Value {
        let desk = around.subnet(seat).unwrap();
        let windows = [(desk.place_named("Inbox").unwrap(), window)];
        let found = desk.waiting().expect("File waits for the letter");
        let around = Some((around, windows.as_slice()));
        serde_json::to_value(wire(desk, prefix, around, (loaded, LOADED), &found)).unwrap()
    }

    /// A holder in a net around a subnet, itself a net inside, is told by
    /// the subnet's path less its last step and that net's nested id, and
    /// named in the words by its nested id.
    #[test]
    fn a_holder_in_the_net_around_a_subnet_is_told_by_that_net_s_path() {
        let (go, wait) = held();
        let (floor, seat, window) = office(wait);
        let floor = floor.build().unwrap();
        let glance = floor.transition_named("Glance").unwrap();
        let mut b = NetBuilder::new();
        let level = b.subnet_place("Floor", floor);
        let mut net = b.build().unwrap();
        net.subnet_scope(level.id(), |floor| {
            floor.fire(glance).unwrap().expect("named")
        })
        .unwrap();
        let floor = net.subnet(level.id()).unwrap();
        let prefix = [
            PathStep::Subnet {
                place: "Floor".to_owned(),
            },
            PathStep::Subnet {
                place: "Desk".to_owned(),
            },
        ];
        let waiting = said_inside(floor, seat, window, &prefix, net.id());
        assert_eq!(
            waiting["holder"],
            json!({
                "firing": 1,
                "transition": "Glance",
                "path": [{"place": "Floor"}],
                "nested_id": floor.id().to_string(),
                "state": "reads",
            })
        );
        assert_eq!(
            waiting["words"],
            format!(
                "transition \"File\" waits for a free token: firing 1 of transition \"Glance\" of \
                 the net with nested_id {} reads a token it would take, until it lands, and a \
                 firing that takes a token needs it alone, and one being read is held, shared, \
                 until its firing lands. Fire it again once that firing has landed",
                floor.id()
            )
        );
        go.send(()).unwrap();
    }

    /// One between tries that reads the token is said to be so, and until when
    /// it holds it.
    #[test]
    fn a_holder_around_a_subnet_that_is_between_tries_is_said_to_be_so() {
        let mut desk = NetBuilder::new();
        let inbox = desk.place::<u32>("Inbox");
        desk.port(inbox);
        desk.seed(inbox, [1]);
        let take = (TakeArc::new(inbox).named("x"),);
        desk.transition("File", take, (), |_: Lent<u32>| {});
        let mut b = NetBuilder::new();
        let seat = b.subnet_place("Desk", desk.build().unwrap());
        let window = b.port_of::<u32>(seat, "Inbox");
        let read = (ReadArc::new(window).named("x"),);
        b.transition("Glance", read, (), |_: &u32| {
            Err::<(), _>(std::io::Error::other("declined"))
        })
        .inline()
        .tries(2)
        .wait_between_tries(petritype::Timing::after(std::time::Duration::from_secs(60)));
        let mut net = b.build().unwrap();
        let glance = net.transition_named("Glance").unwrap();
        net.fire(glance).unwrap().expect("named");
        let prefix = [PathStep::Subnet {
            place: "Desk".to_owned(),
        }];
        let waiting = said_inside(&net, seat.id(), window.id(), &prefix, net.id());
        assert_eq!(
            waiting["words"],
            format!(
                "transition \"File\" waits for a free token: firing 1 of transition \"Glance\" of \
                 net {LOADED:?}, between tries, reads a token it would take, until it lands, fails \
                 for good or is cancelled, and a firing that takes a token needs it alone, and one \
                 being read is held, shared, until its firing lands. Fire it again once that firing \
                 has ended"
            )
        );
    }

    /// A token at the port of a subnet below the net asked, that a function
    /// of the net around that subnet keeps, abandoned as its firing was
    /// cancelled, is told with that firing as its holder, though the
    /// library, which finds the wait in the subnet, does not name it: asked
    /// of the loaded net, around the subnet; and of the loaded net two
    /// levels up, the function then of the net between, which is asked as
    /// well. Each words name the firing and its net. A firing in flight
    /// that reads the token holds the subnet still, so that no net above it
    /// finds the wait there.
    #[test]
    fn a_holder_around_a_subnet_below_the_net_asked_is_told() {
        let kept = |net: &str, rest: &str| {
            format!(
                "transition \"File\" waits for a free token: the function of firing 1 of \
                 transition \"Glance\" of {net}, abandoned when its firing was cancelled, was \
                 handed a token it would take, until it returns, and a firing that ran out of \
                 time, passed its deadline or was cancelled keeps every token it was handed in \
                 use, those put back included, while its function, abandoned, has not returned. \
                 Make the change once the function has returned{rest}"
            )
        };
        let in_desk = " (in the net of the subnet place \"Desk\")";
        // Glance's function: it tells it has begun, and waits to be let go.
        let begun = || {
            let (go, wait) = held();
            let (started, arrived) = mpsc::channel::<()>();
            let started = Mutex::new(started);
            let glance = move || {
                let _ = started.lock().unwrap().send(());
                wait();
            };
            (go, arrived, glance)
        };

        // The loaded net is the net around the subnet.
        let (go, arrived, glance) = begun();
        let (b, seat, _) = office(glance);
        let mut net = b.build().unwrap();
        let glance = net.transition_named("Glance").unwrap();
        net.fire(glance).unwrap().expect("named");
        arrived.recv().unwrap();
        net.cancel_in_flight();
        net.switch_off(glance).unwrap();
        let desk = net.subnet(seat).unwrap().id();
        let waiting = said(&net);
        assert_eq!(
            (&waiting["kind"], &waiting["path"], &waiting["nested_id"]),
            (
                &json!("free_token"),
                &json!([{"place": "Desk"}]),
                &json!(desk.to_string())
            )
        );
        assert_eq!(
            waiting["holder"],
            json!({"firing": 1, "transition": "Glance", "state": "keeps"})
        );
        assert_eq!(waiting["words"], kept("net \"office\"", in_desk));
        go.send(()).unwrap();

        // The loaded net two levels up.
        let (go, arrived, glance) = begun();
        let (floor, _, _) = office(glance);
        let floor = floor.build().unwrap();
        let glance = floor.transition_named("Glance").unwrap();
        let mut b = NetBuilder::new();
        let level = b.subnet_place("Floor", floor);
        let mut net = b.build().unwrap();
        net.subnet_scope(level.id(), |floor| {
            floor.fire(glance).unwrap().expect("named")
        })
        .unwrap();
        arrived.recv().unwrap();
        net.cancel_in_flight();
        net.subnet_scope(level.id(), |floor| floor.switch_off(glance).unwrap())
            .unwrap();
        let floor = net.subnet(level.id()).unwrap();
        let holder = json!({
            "firing": 1,
            "transition": "Glance",
            "path": [{"place": "Floor"}],
            "nested_id": floor.id().to_string(),
            "state": "keeps",
        });
        let named = format!("the net with nested_id {}", floor.id());
        let waiting = said(&net);
        assert_eq!(
            (&waiting["path"], &waiting["holder"]),
            (&json!([{"place": "Floor"}, {"place": "Desk"}]), &holder),
            "asked of the loaded net"
        );
        assert_eq!(
            waiting["words"],
            kept(
                &named,
                &format!("{in_desk} (in the net of the subnet place \"Floor\")")
            )
        );
        let found = floor.waiting().expect("File waits for the letter");
        let windows: [(PlaceId, PlaceId); 0] = [];
        let floor_step = PathStep::Subnet {
            place: "Floor".to_owned(),
        };
        let waiting = serde_json::to_value(wire(
            floor,
            std::slice::from_ref(&floor_step),
            Some((&net, windows.as_slice())),
            (net.id(), LOADED),
            &found,
        ))
        .unwrap();
        assert_eq!(
            (&waiting["path"], &waiting["holder"]),
            (&json!([{"place": "Floor"}, {"place": "Desk"}]), &holder),
            "asked of the net between"
        );
        assert_eq!(waiting["words"], kept(&named, in_desk));
        go.send(()).unwrap();
    }

    /// A function of the net around, abandoned as its firing was cancelled,
    /// that keeps the port's token is told as keeping it, its net, the
    /// loaded net, named by the name `load` gave it.
    #[test]
    fn a_function_abandoned_in_the_net_around_is_told_as_keeping_the_token() {
        let (go, wait) = held();
        let (started, arrived) = mpsc::channel::<()>();
        let started = Mutex::new(started);
        let (b, seat, window) = office(move || {
            let _ = started.lock().unwrap().send(());
            wait();
        });
        let mut net = b.build().unwrap();
        let glance = net.transition_named("Glance").unwrap();
        net.fire(glance).unwrap().expect("named");
        arrived.recv().unwrap();
        net.cancel_in_flight();
        let prefix = [PathStep::Subnet {
            place: "Desk".to_owned(),
        }];
        let waiting = said_inside(&net, seat, window, &prefix, net.id());
        assert_eq!(
            waiting["holder"],
            json!({"firing": 1, "transition": "Glance", "state": "keeps"})
        );
        assert_eq!(
            waiting["words"],
            "transition \"File\" waits for a free token: the function of firing 1 of transition \
             \"Glance\" of net \"office\", abandoned when its firing was cancelled, was handed a \
             token it would take, until it returns, and a firing that ran out of time, passed its \
             deadline or was cancelled keeps every token it was handed in use, those put back \
             included, while its function, abandoned, has not returned. Make the change once the \
             function has returned"
        );
        go.send(()).unwrap();
    }

    /// How a firing of `Glance` holds the letter `File` waits for, in
    /// [`desk_and_glance`].
    #[derive(Debug, Clone, Copy)]
    enum Holds {
        /// In flight, reading it.
        Reads,
        /// Its function abandoned as its firing was cancelled.
        Cancelled,
        /// Its function abandoned at its real-time limit.
        TimedOut,
        /// Its function abandoned at its net-time deadline.
        DeadlinePassed,
        /// Its function abandoned at its real-time limit, and the firing between
        /// tries.
        BetweenTries,
    }

    /// `File`, and `Glance`, which takes a ticket of its own, reads a
    /// letter, waits until let go and has a real-time limit of a second and
    /// a net-time deadline of a minute, on a clock that stands still, whose
    /// real time `hand` moves: in the net around `Desk` where
    /// `around`, reading the letter through the port, and else in one net.
    /// `File` takes the letter in `Inbox`, or, where `handed`, its reset
    /// arc's filter over all would be handed the letter `Glance` reads. `Glance`
    /// has another try, ten minutes on, where it is to go `between_tries`. The net, `Desk` and the place the net has for its port where `around`,
    /// and what lets `Glance`'s function go.
    fn desk_and_glance(
        around: bool,
        handed: bool,
        between_tries: bool,
        hand: &petritype::ManualTime,
    ) -> (Net, Option<(PlaceId, PlaceId)>, [Sender<()>; 2]) {
        let (go, wait) = held();
        let (started, arrived) = mpsc::channel::<()>();
        let started = Mutex::new(started);
        let file = |b: &mut NetBuilder, inbox: petritype::PlaceRef<u32>| {
            if handed {
                b.transition(
                    "File",
                    (petritype::ResetArc::new(inbox)
                        .filter_all("odd", |letters: &[&u32]| {
                            letters.iter().copied().filter(|n| *n % 2 == 1).collect()
                        })
                        .named("rest"),),
                    (),
                    |_: Vec<Lent<u32>>| {},
                );
            } else {
                b.transition(
                    "File",
                    (TakeArc::new(inbox).named("letter"),),
                    (),
                    |_: Lent<u32>| {},
                );
            }
        };
        let letters: &[u32] = if handed { &[1, 2, 3] } else { &[1] };
        let mut b = NetBuilder::new();
        b.clock(petritype::Clock::simulated(std::time::UNIX_EPOCH).source(hand.clone()));
        let (letter, seat) = if around {
            let mut desk = NetBuilder::new();
            let inbox = desk.place::<u32>("Inbox");
            desk.port(inbox);
            desk.seed(inbox, letters.iter().copied());
            file(&mut desk, inbox);
            let desk = b.subnet_place("Desk", desk.build().unwrap());
            (b.port_of::<u32>(desk, "Inbox"), Some(desk.id()))
        } else {
            let inbox = b.place::<u32>("Inbox");
            b.seed(inbox, letters.iter().copied());
            file(&mut b, inbox);
            (inbox, None)
        };
        let tickets = b.place::<()>("Tickets");
        b.seed(tickets, [()]);
        let mut glance = b.transition(
            "Glance",
            (
                TakeArc::new(tickets).named("ticket"),
                ReadArc::new(letter)
                    .filter(petritype::Filter::function("two", move |n: &u32| {
                        !handed || *n == 2
                    }))
                    .named("letter"),
            ),
            (),
            move |_: Lent<()>, _: &u32| {
                let _ = started.lock().unwrap().send(());
                wait();
            },
        );
        glance.real_time_limit(std::time::Duration::from_secs(1));
        if between_tries {
            let wait = petritype::Timing::after(std::time::Duration::from_secs(600));
            glance.tries(2).wait_between_tries(wait);
        } else {
            let minute = std::time::Duration::from_secs(60);
            glance.net_time_deadline(petritype::Timing::after(minute));
        }
        // While `Stew` is in flight the net waits for no instant of the clock, not
        // for that of `Glance`'s next try. It ends as the second sender is dropped.
        let (left, stays) = held();
        let pots = b.place::<()>("Pots");
        b.seed(pots, [()]);
        let pot = (TakeArc::new(pots).named("pot"),);
        b.transition("Stew", pot, (), move |_: Lent<()>| stays());
        let mut net = b.build().unwrap();
        let named = |name: &str| net.transition_named(name).unwrap();
        let (glance, stew) = (named("Glance"), named("Stew"));
        if between_tries {
            net.fire(stew).unwrap().expect("named");
        } else {
            net.switch_off(stew).unwrap();
        }
        net.fire(glance).unwrap().expect("named");
        arrived.recv().unwrap();
        (net, seat.map(|seat| (seat, letter.id())), [go, left])
    }

    /// The words the runner gives a holder in the net around a subnet are
    /// the library's for a holder in the net of the token, the net named
    /// after its transition, as the library names a holder across a port,
    /// here the loaded net by its name: for a firing that reads the token,
    /// and for an abandoned function that keeps it, as it was let go of and
    /// whatever the transition would do with the token.
    #[test]
    fn a_holder_in_the_net_around_is_said_as_the_library_says_one_it_sees() {
        let cases = [
            (Holds::Reads, false),
            (Holds::Cancelled, false),
            (Holds::Cancelled, true),
            (Holds::TimedOut, false),
            (Holds::DeadlinePassed, false),
            (Holds::BetweenTries, false),
            (Holds::BetweenTries, true),
        ];
        for (holds, handed) in cases {
            let mut words = Vec::new();
            for around in [true, false] {
                let hand = petritype::ManualTime::new(std::time::UNIX_EPOCH);
                let between = matches!(holds, Holds::BetweenTries);
                let (mut net, seat, [go, _stew]) = desk_and_glance(around, handed, between, &hand);
                let glance = net.transition_named("Glance").unwrap();
                match holds {
                    Holds::Reads => {}
                    Holds::Cancelled => {
                        net.cancel_in_flight();
                    }
                    Holds::TimedOut | Holds::BetweenTries => {
                        hand.move_on(std::time::Duration::from_secs(2));
                        net.catch_up().unwrap();
                    }
                    Holds::DeadlinePassed => {
                        net.advance().unwrap();
                        net.catch_up().unwrap();
                    }
                }
                let kind = match holds {
                    Holds::Reads => None,
                    Holds::Cancelled => Some(petritype::FailureKind::Cancelled),
                    Holds::TimedOut | Holds::BetweenTries => Some(petritype::FailureKind::TimedOut),
                    Holds::DeadlinePassed => Some(petritype::FailureKind::DeadlinePassed),
                };
                let abandoned: Vec<_> = net.abandoned().iter().map(|each| each.kind).collect();
                assert_eq!(abandoned, Vec::from_iter(kind), "{holds:?}");
                if kind.is_some() && !between {
                    // Its ticket back, so that nothing can launch.
                    net.switch_off(glance).unwrap();
                }
                words.push(match seat {
                    Some((seat, window)) => {
                        let prefix = [PathStep::Subnet {
                            place: "Desk".to_owned(),
                        }];
                        let said =
                            said_inside(&net, seat, window, &prefix, net.id())["words"].clone();
                        let of = " of net \"office\"";
                        let said = said.as_str().unwrap();
                        assert!(said.contains(of), "{holds:?}: {said}");
                        said.replacen(of, "", 1)
                    }
                    None => net.waiting().expect("File waits").words().to_owned(),
                });
                go.send(()).unwrap();
            }
            assert_eq!(words[0], words[1], "{holds:?}, handed {handed}");
        }
    }

    /// What a net inside waits for, asked of that net, runs its path from
    /// the loaded net: the path to the net asked, then the library's.
    #[test]
    fn a_path_runs_from_the_loaded_net() {
        let mut inner = NetBuilder::new();
        let sky = inner.place::<u32>("Sky");
        inner.seed(sky, [1]);
        inner
            .transition(
                "Look",
                (TakeArc::new(sky).named("sky"),),
                (),
                |_: Lent<u32>| {},
            )
            .inline()
            .guard(Guard::function("clear", ("sky",), |_: &u32| false))
            .reads_external_state(
                ExternalState::new().recheck_every(std::time::Duration::from_secs(5)),
            );
        let mut slow = NetBuilder::new();
        let tills = slow.place_nested::<Net>("Tills");
        slow.seed(tills, [inner.build().unwrap()]);
        let q = slow.place::<u32>("Q");
        slow.seed(q, [1]);
        slow.transition("Slow", (TakeArc::new(q).named("q"),), (), |_: Lent<u32>| {})
            .inline()
            .timing(petritype::Timing::after(std::time::Duration::from_secs(20)));
        let mut b = NetBuilder::new();
        b.clock(petritype::Clock::simulated(
            std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_893_456_000),
        ));
        let desk = b.subnet_place("Desk", slow.build().unwrap());
        let net = b.build().unwrap();
        let subnet = net.subnet(desk.id()).unwrap();
        let till = subnet.tokens(tills.id()).next().unwrap().0;
        let look = subnet.nested(tills.id(), till).unwrap()[0].1.id();
        let found = subnet.waiting().expect("Look is asked again");
        let prefix = [PathStep::Subnet {
            place: "Desk".to_owned(),
        }];
        let waiting =
            serde_json::to_value(wire(subnet, &prefix, None, (net.id(), LOADED), &found)).unwrap();
        assert_eq!(waiting["what"], "recheck");
        assert_eq!(
            waiting["path"],
            json!([{"place": "Desk"}, {"place": "Tills", "token": till.to_string(), "net": ""}])
        );
        assert_eq!(waiting["nested_id"], look.to_string());

        // A net inside that waits itself: its path is the one to it.
        let mut slow = NetBuilder::new();
        let q = slow.place::<u32>("Q");
        slow.seed(q, [1]);
        slow.transition("Slow", (TakeArc::new(q).named("q"),), (), |_: Lent<u32>| {})
            .inline()
            .timing(petritype::Timing::after(std::time::Duration::from_secs(20)));
        let mut b = NetBuilder::new();
        let desk = b.subnet_place("Desk", slow.build().unwrap());
        let net = b.build().unwrap();
        let subnet = net.subnet(desk.id()).unwrap();
        let found = subnet.waiting().expect("Slow is due later");
        let own =
            serde_json::to_value(wire(subnet, &prefix, None, (net.id(), LOADED), &found)).unwrap();
        assert_eq!(own["path"], json!([{"place": "Desk"}]));
        assert_eq!(own["nested_id"], subnet.id().to_string());
    }

    /// A function abandoned that keeps a token is told as its holder's
    /// state.
    #[test]
    fn keeps_is_told_by_its_name() {
        let (go, wait) = held();
        let (started, arrived) = mpsc::channel::<()>();
        let started = Mutex::new(started);
        let mut b = NetBuilder::new();
        let light = b.place::<u32>("Light");
        b.seed(light, [1]);
        let look = b
            .transition(
                "Look",
                (ReadArc::new(light).named("light"),),
                (),
                move |_: &u32| {
                    let _ = started.lock().unwrap().send(());
                    wait();
                },
            )
            .id();
        b.transition(
            "Change",
            (TakeArc::new(light).named("light"),),
            (),
            |_: Lent<u32>| {},
        );
        let mut net = b.build().unwrap();
        net.fire(look).unwrap().expect("named");
        arrived.recv().unwrap();
        net.cancel_in_flight();
        net.switch_off(look).unwrap();
        assert_eq!(said(&net)["holder"]["state"], "keeps");
        go.send(()).unwrap();
    }
}
