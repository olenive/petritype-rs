//! The core's ids and read API turned into the protocol's names and shapes,
//! and a request's filter turned into the core's.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};

use petritype::control::{ControlKind, Node};
use petritype::{
    ArcInfo, BindingBound, Does, Filter, FiringInFlight, FiringReserved, InputToken, Net, NetError,
    NetId, NotEnabledReason, PlaceId, PlacedToken, Query, Stepping, TokenId, Topology,
    TransitionId,
};
use serde_json::Value;

use crate::amounts;
use crate::protocol::{self, PathStep};

/// The protocol's cap on a label, in characters (PROTOCOL.md §5.3).
pub(crate) const LABEL_LIMIT: usize = 1000;

/// `text` cut so that it fits [`LABEL_LIMIT`] characters *including* the
/// `"..."` appended when anything was cut (PROTOCOL.md §5.3: the cap counts
/// the marker). On a character boundary. Whatever the net's own
/// `label_limit`: the wire's cap is the protocol's, not the author's.
pub(crate) fn cut(text: String) -> String {
    const MARKER: &str = "...";
    if text.chars().count() <= LABEL_LIMIT {
        return text;
    }
    let keep = LABEL_LIMIT - MARKER.chars().count();
    let end = text.char_indices().nth(keep).map_or(text.len(), |(i, _)| i);
    let mut text = text;
    text.truncate(end);
    text.push_str(MARKER);
    text
}

/// What a token's own code gives, or `None` where it panics: a token is told
/// all the same, as the Python runner tells one, and no request, landing or
/// turn ends the runner over it.
fn asked<R>(code: impl FnOnce() -> R) -> Option<R> {
    catch_unwind(AssertUnwindSafe(code)).ok()
}

/// A token as text: its `Debug`, or, where that panics, its place's type
/// between angle brackets. `None` for a token that is gone.
pub(crate) fn text(net: &Net, place: PlaceId, token: TokenId) -> Option<String> {
    asked(|| net.debug(place, token)).unwrap_or_else(|| Some(type_text(net, place)))
}

/// What stands for a token of `place` of `net` whose `Debug` panics.
fn type_text(net: &Net, place: PlaceId) -> String {
    let held = net.places().find(|&(id, _)| id == place);
    format!("<{}>", held.map_or("token", |(_, info)| info.type_name))
}

/// A token's JSON form; `None` for one that has none now, whose place cannot
/// write it or whose `Serialize` fails or panics, and for one that is gone.
pub(crate) fn json(net: &Net, place: PlaceId, token: TokenId) -> Option<serde_json::Value> {
    asked(|| net.json(place, token))??.ok()
}

/// A token's wire label: its [`text`], cut. Empty for a token that is gone.
pub(crate) fn label(net: &Net, place: PlaceId, token: TokenId) -> String {
    text(net, place, token).map(cut).unwrap_or_default()
}

/// A token's wire fill (PROTOCOL.md §5.3): `#rrggbb` when its place has
/// a style that gives it a fill, `None` otherwise, where the style function
/// panics, or for a token that is gone.
pub(crate) fn fill(net: &Net, place: PlaceId, token: TokenId) -> Option<String> {
    let style = asked(|| net.style(place, token))??;
    style.fill.map(|rgb| rgb.to_string())
}

/// A token as a `landed`, an `added` or a `mutated` tells it (PROTOCOL.md
/// §7.1): its [`label`], its [`fill`] and its [`keys`].
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct AsPlaced {
    pub(crate) label: String,
    pub(crate) fill: Option<String>,
    pub(crate) keys: Option<protocol::Keys>,
}

/// The token `token` of `place` in `net` as a line tells it, read now;
/// `None` for a token that is not there.
pub(crate) fn as_placed(net: &Net, place: PlaceId, token: TokenId) -> Option<AsPlaced> {
    Some(AsPlaced {
        label: text(net, place, token).map(cut)?,
        fill: fill(net, place, token),
        keys: keys(net, place, token),
    })
}

/// The name tables of one generation, taken from its [`Topology`] once.
/// Empty by default: every id then prints as its number.
///
/// A place the net has for a port of one of its subnet places, a *window*
/// (DESIGN §6.7), is named by the pair of the subnet place and the port
/// (PROTOCOL.md §12.7): [`place_name`](Names::place_name) and
/// [`split`](Names::split) give the pair, and [`place`](Names::place) the
/// port's own name alone.
#[derive(Debug, Default)]
pub(crate) struct Names {
    places: HashMap<PlaceId, String>,
    /// Each window's subnet place, by the window.
    windows: HashMap<PlaceId, PlaceId>,
    transitions: HashMap<TransitionId, String>,
    /// Each transition's input and output arcs' names, in declaration
    /// order.
    arcs: HashMap<TransitionId, (Vec<String>, Vec<String>)>,
    /// The places that declare a capacity, a window its port's: only these
    /// tell what they hold beyond the tokens present (PROTOCOL.md §5.3).
    capacities: HashSet<PlaceId>,
    /// The transitions an arc of which touches a limit: one that takes from
    /// a place with a minimum, one that declares a most of its own, one into a
    /// place with a capacity, or one
    /// whose reach declares a most for what its transition function puts,
    /// which an entry that states a removal alone does not. Only these can
    /// be held back by a limit (§5.2).
    limited: HashSet<TransitionId>,
}

impl Names {
    pub(crate) fn new(topology: &Topology) -> Names {
        let capacities: HashSet<PlaceId> = topology
            .places
            .iter()
            .filter(|p| p.capacity.is_some())
            .map(|p| p.id)
            .collect();
        let minimums: HashSet<PlaceId> = topology
            .places
            .iter()
            .filter(|p| p.minimum > 0)
            .map(|p| p.id)
            .collect();
        let capped = |kind: &petritype::ArcKind| {
            use petritype::Count;
            matches!(
                kind.count,
                Count::All {
                    at_most: Some(_),
                    ..
                }
            )
        };
        let limited = topology
            .transitions
            .iter()
            .filter(|t| {
                t.inputs
                    .iter()
                    .any(|(at, kind)| kind.consumes() && minimums.contains(at) || capped(kind))
                    || t.outputs.iter().any(|at| capacities.contains(at))
                    || t.reaches
                        .iter()
                        .flatten()
                        .any(|entry| entry.count.is_some() && entry.allows(1).1 != Some(0))
            })
            .map(|t| t.id)
            .collect();
        Names {
            capacities,
            limited,
            places: topology
                .places
                .iter()
                .map(|p| (p.id, p.name.clone()))
                .collect(),
            windows: topology
                .places
                .iter()
                .filter_map(|p| Some((p.id, p.port_of?)))
                .collect(),
            transitions: topology
                .transitions
                .iter()
                .map(|t| (t.id, t.name.clone()))
                .collect(),
            arcs: topology
                .transitions
                .iter()
                .map(|t| (t.id, (t.input_names.clone(), t.output_names.clone())))
                .collect(),
        }
    }

    /// A place's own name; a window's is its port's.
    pub(crate) fn place(&self, place: PlaceId) -> String {
        self.places
            .get(&place)
            .cloned()
            .unwrap_or_else(|| place.to_string())
    }

    /// The subnet place a window is for, or `None` for a place of the
    /// net's own.
    pub(crate) fn window(&self, place: PlaceId) -> Option<PlaceId> {
        self.windows.get(&place).copied()
    }

    /// A place as a position names it (PROTOCOL.md §7.1, §8): its name, or
    /// `{"place", "port"}` for a window.
    pub(crate) fn place_name(&self, place: PlaceId) -> protocol::PlaceName {
        match self.window(place) {
            None => protocol::PlaceName::Place(self.place(place)),
            Some(subnet) => protocol::PlaceName::Port {
                place: self.place(subnet),
                port: self.place(place),
            },
        }
    }

    /// A place as an object names it (PROTOCOL.md §7.1, §12.7): `place`,
    /// and `port` beside it for a window.
    pub(crate) fn split(&self, place: PlaceId) -> (String, Option<String>) {
        self.place_name(place).split()
    }

    /// Whether `place` declares a capacity, a window its port's.
    pub(crate) fn has_capacity(&self, place: PlaceId) -> bool {
        self.capacities.contains(&place)
    }

    /// Whether an arc of `transition` touches a limit, so that a limit may
    /// hold it back.
    pub(crate) fn is_limited(&self, transition: TransitionId) -> bool {
        self.limited.contains(&transition)
    }

    /// A place a firing holds room in or a limit names, as the wire names
    /// it (PROTOCOL.md §5.2): one of this net's as an arc names its place,
    /// `(place, port, None)`; one of a net a token carries by the place's
    /// name there and that net's nested id.
    fn limit_place(
        &self,
        place: PlaceId,
        name: &str,
        net: Option<petritype::NetId>,
    ) -> (String, Option<String>, Option<String>) {
        match net {
            None => {
                let (place, port) = self.split(place);
                (place, port, None)
            }
            Some(net) => (name.to_owned(), None, Some(net.to_string())),
        }
    }

    /// A firing's `room_reserved` (PROTOCOL.md §5.2, §7.1), in the order
    /// the library lists it.
    pub(crate) fn room_reserved(
        &self,
        room: &[petritype::RoomReserved],
    ) -> Vec<protocol::RoomReserved> {
        room.iter()
            .map(|each| {
                let (place, port, nested_id) = self.limit_place(each.place, &each.name, each.net);
                protocol::RoomReserved {
                    place,
                    port,
                    nested_id,
                    room: each.room,
                }
            })
            .collect()
    }

    /// A firing's `left_behind` (PROTOCOL.md §5.2, §7.1), in arc order.
    pub(crate) fn left_behind(&self, left: &[petritype::LeftBehind]) -> Vec<protocol::LeftBehind> {
        left.iter()
            .map(|each| {
                let (place, port, nested_id) = self.limit_place(each.place, &each.name, each.net);
                protocol::LeftBehind {
                    arc: each.arc.clone(),
                    left: each.left,
                    place,
                    port,
                    nested_id,
                    limit: limit(each.limit),
                }
            })
            .collect()
    }

    /// A transition's `held_back` (PROTOCOL.md §5.2): the limit `reason`
    /// names, or `None` for a reason that is no limit, and for one an amount meets,
    /// which has numbers ([`amounts::held_back`]).
    pub(crate) fn held_back(&self, reason: &NotEnabledReason) -> Option<protocol::HeldBack> {
        let (limit, arc, (place, port, nested_id)) = match reason {
            NotEnabledReason::AtMost {
                arc, place, name, ..
            } => (
                protocol::Limit::AtMost,
                arc,
                self.limit_place(*place, name, None),
            ),
            NotEnabledReason::KeepsMinimum {
                arc, place, name, ..
            } => (
                protocol::Limit::Minimum,
                arc,
                self.limit_place(*place, name, None),
            ),
            NotEnabledReason::NoRoom {
                arc, place, name, ..
            } => (
                protocol::Limit::Room,
                arc,
                self.limit_place(*place, name, None),
            ),
            NotEnabledReason::NoRoomInCarriedNet {
                arc,
                net,
                place,
                name,
                ..
            } => (
                protocol::Limit::Room,
                arc,
                self.limit_place(*place, name, Some(*net)),
            ),
            _ => return None,
        };
        Some(protocol::HeldBack {
            limit,
            arc: arc.clone(),
            place,
            port,
            nested_id,
            asked: None,
            had: None,
            also: Vec::new(),
        })
    }

    pub(crate) fn transition(&self, transition: TransitionId) -> String {
        self.transitions
            .get(&transition)
            .cloned()
            .unwrap_or_else(|| transition.to_string())
    }

    /// A log entry's `consumed` for a firing that landed (PROTOCOL.md §8):
    /// the tokens `transition`'s firing took, as its reservation or launch
    /// told them, each by its input arc.
    pub(crate) fn log_taken(
        &self,
        transition: TransitionId,
        tokens: &[InputToken],
    ) -> Vec<protocol::LogToken> {
        tokens
            .iter()
            .map(|token| {
                self.log_token(self.input_arc(transition, token.arc), token.place, token.id)
            })
            .collect()
    }

    /// A log entry's `consumed` for a firing that failed: what it put back,
    /// which is what it took, each by its input arc.
    pub(crate) fn log_put_back(
        &self,
        transition: TransitionId,
        tokens: &[PlacedToken],
    ) -> Vec<protocol::LogToken> {
        tokens
            .iter()
            .map(|token| {
                self.log_token(self.input_arc(transition, token.arc), token.place, token.id)
            })
            .collect()
    }

    /// A log entry's `produced`: the tokens `transition`'s firing placed,
    /// each by its output arc.
    pub(crate) fn log_produced(
        &self,
        transition: TransitionId,
        tokens: &[PlacedToken],
    ) -> Vec<protocol::LogToken> {
        tokens
            .iter()
            .map(|token| {
                self.log_token(
                    self.output_arc(transition, token.arc),
                    token.place,
                    token.id,
                )
            })
            .collect()
    }

    /// One token of a log entry, by `arc`, where it is: `place`, and `port`
    /// beside it for a window (§12.7).
    fn log_token(&self, arc: String, place: PlaceId, id: TokenId) -> protocol::LogToken {
        let (place, port) = self.split(place);
        protocol::LogToken {
            arc,
            place,
            port,
            id: id.to_string(),
        }
    }

    /// The name of `transition`'s input arc at `arc`, or the number when
    /// the tables do not have it.
    pub(crate) fn input_arc(&self, transition: TransitionId, arc: usize) -> String {
        self.arcs
            .get(&transition)
            .and_then(|(inputs, _)| inputs.get(arc).cloned())
            .unwrap_or_else(|| arc.to_string())
    }

    /// The name of `transition`'s output arc at `arc`, as
    /// [`input_arc`](Names::input_arc).
    pub(crate) fn output_arc(&self, transition: TransitionId, arc: usize) -> String {
        self.arcs
            .get(&transition)
            .and_then(|(_, outputs)| outputs.get(arc).cloned())
            .unwrap_or_else(|| arc.to_string())
    }

    /// A `launched`'s `tokens` (PROTOCOL.md §7.1).
    pub(crate) fn firing_tokens(
        &self,
        transition: TransitionId,
        tokens: &[InputToken],
    ) -> Vec<protocol::FiringToken> {
        tokens
            .iter()
            .map(|token| {
                let (place, port) = self.split(token.place);
                protocol::FiringToken {
                    arc: self.input_arc(transition, token.arc),
                    place,
                    port,
                    id: token.id.to_string(),
                    does: match token.does {
                        Does::Read => protocol::Does::Read,
                        _ => protocol::Does::Take,
                    },
                }
            })
            .collect()
    }

    /// A transition's firings in flight, as its state lists them
    /// (PROTOCOL.md §5.2): each firing's id, its launch and its tokens, each
    /// with its arc, its place and what the arc does, as a `launched` names
    /// them, and its token entry, `entry` giving it from the token's place
    /// and its id; and what it moves and reads at quantitative places of `net`, its
    /// net.
    pub(crate) fn in_flight(
        &self,
        transition: TransitionId,
        firings: &[FiringInFlight],
        (net, entry): (&Net, impl Fn(&InputToken) -> Option<protocol::Token>),
    ) -> Vec<protocol::InFlightFiring> {
        firings
            .iter()
            .filter(|each| each.transition == transition)
            .map(|each| protocol::InFlightFiring {
                firing: each.firing.get(),
                launched_at: crate::time::iso8601(each.launched_at),
                due_at: each.due_at.map(crate::time::iso8601),
                deadline_at: each.deadline_at.map(crate::time::iso8601),
                tokens: self.held_tokens(transition, &each.tokens, &entry),
                room_reserved: self.room_reserved(&each.room_reserved),
                left_behind: self.left_behind(&each.left_behind),
                times: each.times,
                try_number: (each.try_number > 1).then_some(each.try_number),
                next_try_at: None,
                cancel_asked: each.cancel_asked,
                amounts: amounts::under_way(net, self, transition, each.firing),
            })
            .collect()
    }

    /// A transition's firings between tries, as its state lists them
    /// (PROTOCOL.md §5.2): shaped as [`in_flight`](Names::in_flight)'s,
    /// with the tries made so far and when the next is due.
    pub(crate) fn between_tries(
        &self,
        transition: TransitionId,
        firings: &[petritype::FiringBetweenTries],
        (net, entry): (&Net, impl Fn(&InputToken) -> Option<protocol::Token>),
    ) -> Vec<protocol::InFlightFiring> {
        firings
            .iter()
            .filter(|each| each.transition == transition)
            .map(|each| protocol::InFlightFiring {
                firing: each.firing.get(),
                launched_at: crate::time::iso8601(each.launched_at),
                due_at: each.due_at.map(crate::time::iso8601),
                deadline_at: each.deadline_at.map(crate::time::iso8601),
                tokens: self.held_tokens(transition, &each.tokens, &entry),
                room_reserved: self.room_reserved(&each.room_reserved),
                left_behind: self.left_behind(&each.left_behind),
                times: each.times,
                try_number: Some(each.try_number),
                next_try_at: Some(crate::time::iso8601(each.next_try_at)),
                cancel_asked: each.cancel_asked,
                amounts: amounts::under_way(net, self, transition, each.firing),
            })
            .collect()
    }

    /// A transition's firings reserved, as its state lists them
    /// (PROTOCOL.md §5.2): shaped as [`in_flight`](Names::in_flight)'s,
    /// with the time each was reserved.
    pub(crate) fn reserved(
        &self,
        transition: TransitionId,
        firings: &[FiringReserved],
        (net, entry): (&Net, impl Fn(&InputToken) -> Option<protocol::Token>),
    ) -> Vec<protocol::ReservedFiring> {
        firings
            .iter()
            .filter(|each| each.transition == transition)
            .map(|each| protocol::ReservedFiring {
                firing: each.firing.get(),
                reserved_at: crate::time::iso8601(each.reserved_at),
                due_at: each.due_at.map(crate::time::iso8601),
                tokens: self.held_tokens(transition, &each.tokens, &entry),
                room_reserved: self.room_reserved(&each.room_reserved),
                left_behind: self.left_behind(&each.left_behind),
                times: each.times,
                cancel_asked: each.cancel_asked,
                amounts: amounts::under_way(net, self, transition, each.firing),
            })
            .collect()
    }

    /// The tokens a firing of `transition` holds, as its state lists them:
    /// each with its arc, its place and what the arc does, and its token
    /// entry, `entry` giving it, or leaving out a token it hides.
    fn held_tokens(
        &self,
        transition: TransitionId,
        tokens: &[InputToken],
        entry: &impl Fn(&InputToken) -> Option<protocol::Token>,
    ) -> Vec<protocol::InFlightToken> {
        tokens
            .iter()
            .filter_map(|token| {
                let entry = entry(token)?;
                let (place, port) = self.split(token.place);
                Some(protocol::InFlightToken {
                    arc: self.input_arc(transition, token.arc),
                    place,
                    port,
                    does: match token.does {
                        Does::Read => protocol::Does::Read,
                        _ => protocol::Does::Take,
                    },
                    token: entry,
                })
            })
            .collect()
    }

    /// A `failed`'s `put_back` (PROTOCOL.md §7.1).
    pub(crate) fn put_back(
        &self,
        transition: TransitionId,
        tokens: &[PlacedToken],
    ) -> Vec<protocol::PutBack> {
        tokens
            .iter()
            .map(|token| {
                let (place, port) = self.split(token.place);
                protocol::PutBack {
                    arc: self.input_arc(transition, token.arc),
                    place,
                    port,
                    id: token.id.to_string(),
                }
            })
            .collect()
    }

    /// A `landed`'s `produced` (PROTOCOL.md §7.1), each token labelled,
    /// filled and keyed as `read` gives it, and with `""` and no fill or
    /// keys where `read` gives nothing.
    pub(crate) fn produced(
        &self,
        transition: TransitionId,
        tokens: &[PlacedToken],
        mut read: impl FnMut(PlaceId, TokenId) -> Option<AsPlaced>,
    ) -> Vec<protocol::Produced> {
        tokens
            .iter()
            .map(|token| {
                let (place, port) = self.split(token.place);
                let told = read(token.place, token.id);
                let (label, fill, keys) = told.map_or((String::new(), None, None), |told| {
                    (told.label, told.fill, told.keys)
                });
                protocol::Produced {
                    arc: self.output_arc(transition, token.arc),
                    place,
                    port,
                    id: token.id.to_string(),
                    label,
                    fill,
                    keys,
                }
            })
            .collect()
    }
}

/// The place `net` has for the port `port` of its subnet place `subnet`,
/// its window, if it has that subnet place and the subnet that port.
pub(crate) fn window_of(net: &Net, subnet: PlaceId, port: &str) -> Option<PlaceId> {
    net.places()
        .find(|(_, info)| info.port_of == Some(subnet) && info.name == port)
        .map(|(id, _)| id)
}

/// How many tokens a net holds in its own places (PROTOCOL.md §12.2,
/// §12.7): its ports included, the places it has for the ports of its
/// subnet places not, since those tokens are the subnets', and a subnet
/// place holds none of its own. What `nets[].count` and a subnet's `count`
/// are.
pub(crate) fn own_count(net: &Net) -> usize {
    net.places()
        .filter(|(_, info)| info.port_of.is_none() && !info.subnet)
        .map(|(_, info)| info.count)
        .sum()
}

/// A token's keys as the wire carries them (PROTOCOL.md §13.1): `Some` when
/// its place declares keys, in declaration order, a key the token lacks
/// left off; `None` for a place that declares none, or a token that is
/// gone.
pub(crate) fn keys(net: &Net, place: PlaceId, token: TokenId) -> Option<protocol::Keys> {
    net.keys(place, token).map(|keys| {
        protocol::Keys(
            keys.iter()
                .map(|(name, value)| (name.to_owned(), value.clone()))
                .collect(),
        )
    })
}

/// A filter of the core's as the wire writes it (§13.2): what an arc
/// carries in the topology (§13.5), a parameter it names as declared, and
/// a designer's filter by its name.
pub(crate) fn filter_to_wire(filter: &Filter) -> protocol::Filter {
    match filter {
        Filter::Compare {
            key,
            comparison,
            operand,
        } => protocol::Filter::Compare {
            comparison: *comparison,
            key: key.clone(),
            operand: operand.clone(),
        },
        Filter::OneOf { key, values } => protocol::Filter::OneOf {
            key: key.clone(),
            values: values.clone(),
        },
        Filter::AllOf { filters } => protocol::Filter::AllOf {
            filters: filters.iter().map(filter_to_wire).collect(),
        },
        Filter::Absent { key } => protocol::Filter::Absent { key: key.clone() },
        Filter::Present { key } => protocol::Filter::Present { key: key.clone() },
        Filter::NothingInFlightInside => protocol::Filter::NothingInFlightInside,
        Filter::OverAll(over_all) => protocol::Filter::Function {
            name: over_all.name().to_owned(),
            over_all: true,
        },
        // A designer's filter, and a kind of filter this runner does not
        // know yet, by its name.
        other => protocol::Filter::Function {
            name: other.name().to_owned(),
            over_all: false,
        },
    }
}

/// Why a request's filter, or the places or prefix beside it, could not be
/// used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FilterError {
    /// Not a filter's shape (PROTOCOL.md §13.2), or a filter a request
    /// cannot carry: a function the runner does not have, a filter over
    /// all. `invalid_params`.
    Shape(String),
    /// `places` names a place the net does not have: `unknown_place`.
    UnknownPlace(String),
    /// The filter asks what cannot be asked of a place the query covers
    /// (§13.2), such as equality on a key that is a number with a fraction:
    /// `invalid_params`.
    Refused(String),
    /// The request asks for the tokens of a quantitative place by name, which
    /// holds a number and none (§13.3): `quantitative_place`.
    QuantitativePlace(String),
    /// `places` names a port its subnet place does not have, or a port
    /// beside a place that is no subnet place (PROTOCOL.md §12.7):
    /// `unknown_place`.
    UnknownPort {
        /// The place named as the port's subnet place.
        place: String,
        /// The port named.
        port: String,
    },
}

impl fmt::Display for FilterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FilterError::Shape(message) => f.write_str(message),
            FilterError::UnknownPlace(name) => write!(f, "no place named {name:?}"),
            FilterError::Refused(message) | FilterError::QuantitativePlace(message) => {
                f.write_str(message)
            }
            FilterError::UnknownPort { place, port } => {
                write!(f, "no subnet place {place:?} with a port {port:?}")
            }
        }
    }
}

/// A request's query as the core's, for `net` (§13.3, §13.4): its
/// `filter`, read strictly ([`protocol::Filter::parse`]) and of the
/// standard functions alone, and the `places` and `prefix` beside it, each
/// place name turned into the id of that place of `net`. `None` when the
/// request gives none of the three. Refused when the filter asks what
/// cannot be asked of a place the query covers ([`Net::check_query`]), so
/// that a `query` reads nothing and a `set_filter` keeps nothing.
pub(crate) fn query(
    filter: Option<&Value>,
    places: Option<&Value>,
    prefix: Option<&Value>,
    net: &Net,
) -> Result<Option<Query>, FilterError> {
    if filter.is_none() && places.is_none() && prefix.is_none() {
        return Ok(None);
    }
    let filter = filter
        .map(|value| {
            let wire = protocol::Filter::parse(value).map_err(FilterError::Shape)?;
            filter_from_wire(&wire)
        })
        .transpose()?;
    let places = match places {
        None => None,
        Some(Value::Array(places)) => {
            let names = places
                .iter()
                .map(protocol::PlaceName::parse)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|why| FilterError::Shape(format!("in \"places\", {why}")))?;
            Some(place_ids(&names, net)?)
        }
        Some(_) => {
            return Err(FilterError::Shape(
                "\"places\" is a list of places".to_owned(),
            ));
        }
    };
    let prefix = match prefix {
        None => None,
        Some(Value::String(prefix)) => Some(prefix.clone()),
        Some(_) => return Err(FilterError::Shape("\"prefix\" is a string".to_owned())),
    };
    let query = Query {
        filter,
        places,
        prefix,
    };
    check_query(net, &query)?;
    net.check_viewer_filter(&query)
        .map_err(|refused| FilterError::Refused(refused.to_string()))?;
    Ok(Some(query))
}

/// Refuses `query` where `net` would ([`Net::check_query`]).
fn check_query(net: &Net, query: &Query) -> Result<(), FilterError> {
    net.check_query(query).map_err(|refused| match refused {
        NetError::QuantitativePlace { .. } => {
            FilterError::QuantitativePlace(refused.message_naming(None, None))
        }
        refused => FilterError::Refused(refused.to_string()),
    })
}

/// Refuses a request for the tokens of `places` of `net` where one of them is a
/// quantitative place, the first (§13.3).
pub(crate) fn check_hold_tokens(net: &Net, places: &[PlaceId]) -> Result<(), FilterError> {
    let named = Query {
        places: Some(places.to_vec()),
        ..Query::new()
    };
    check_query(net, &named)
}

/// A request's filter as the core's: the standard functions only. A
/// designer's function is one the runner does not have, a filter over
/// all has no meaning in a query, and nothing in flight inside is asked by an
/// arc alone: each [`FilterError::Shape`] (§13.2).
pub(crate) fn filter_from_wire(wire: &protocol::Filter) -> Result<Filter, FilterError> {
    Ok(match wire {
        protocol::Filter::Compare {
            comparison,
            key,
            operand,
        } => Filter::Compare {
            key: key.clone(),
            comparison: *comparison,
            operand: operand.clone(),
        },
        protocol::Filter::OneOf { key, values } => Filter::one_of(key.clone(), values.clone()),
        protocol::Filter::AllOf { filters } => Filter::all_of(
            filters
                .iter()
                .map(filter_from_wire)
                .collect::<Result<Vec<_>, _>>()?,
        ),
        protocol::Filter::Absent { key } => Filter::absent(key.clone()),
        protocol::Filter::Present { key } => Filter::present(key.clone()),
        protocol::Filter::NothingInFlightInside => {
            return Err(FilterError::Shape(format!(
                "{:?} is an arc's filter; a query and a connection's filter do not take it",
                wire.function()
            )));
        }
        protocol::Filter::Function {
            name,
            over_all: true,
        } => {
            return Err(FilterError::Shape(format!(
                "filter {name:?} is over all the tokens of an arc, which has no meaning in a \
                 request"
            )));
        }
        protocol::Filter::Function { name, .. } => {
            return Err(FilterError::Shape(format!(
                "no filter function named {name:?}: a request carries the standard filters only"
            )));
        }
    })
}

/// Places named by name or by pair turned into `net`'s ids, a port into the
/// place `net` has for it; the first that names no place is
/// [`FilterError::UnknownPlace`] or [`FilterError::UnknownPort`]. A subnet
/// place named alone is a place of the net, which holds no tokens.
pub(crate) fn place_ids(
    names: &[protocol::PlaceName],
    net: &Net,
) -> Result<Vec<PlaceId>, FilterError> {
    names.iter().map(|name| place_id(name, net)).collect()
}

/// One place named by name or by pair, as `net`'s id.
pub(crate) fn place_id(name: &protocol::PlaceName, net: &Net) -> Result<PlaceId, FilterError> {
    match name {
        protocol::PlaceName::Place(name) => net
            .place_named(name)
            .ok_or_else(|| FilterError::UnknownPlace(name.clone())),
        protocol::PlaceName::Port { place, port } => net
            .place_named(place)
            .and_then(|subnet| window_of(net, subnet, port))
            .ok_or_else(|| FilterError::UnknownPort {
                place: place.clone(),
                port: port.clone(),
            }),
    }
}

/// The topology keyed by names (PROTOCOL.md §5.1): places with `nested`
/// when true, `stepping` for every place that holds nets, the default rule
/// included (§12.3), and `keys` with their kinds when they declare some;
/// arcs as their definitions declare them ([`input_arc`]), an output arc by
/// its name and its ends alone, since a transition function's result is
/// given per output arc by name; `detail: {params}`; and no `hints`.
///
/// `net` is the net `topology` was taken from. A subnet place of it
/// (PROTOCOL.md §12.7) is written with its subnet's template as its
/// `type_name` (or `""`) and its ports as the subnet's own topology has
/// them, read from the subnet; the places the net has for those ports are
/// not listed on their own, and an arc on one names the subnet place and
/// the port. Every net marks its own ports `port: true`, the loaded net
/// and a net a token carries as well as a subnet (§5.1). An input arc
/// carries the places it says its function changes in the nets its tokens
/// carry as `reaches`, and every arc what it declares it carries. A place
/// carries its `capacity` and its `minimum` where it declares them, a port
/// listed under its subnet place too. A transition with a binding function
/// carries it as `binding_function`, its members as declared, and each
/// input arc it decides `chosen_by: "binding_function"` (§5.1, §13.5).
///
/// The net's own groups are `groups`, in declared order, and each place,
/// subnet place and transition in one carries its `group`, each written
/// only when set (§5.1). A port listed in a subnet place's `ports` carries
/// none: its group is the subnet's, shown in the subnet's own topology.
/// Every net's topology is written from its own core topology, so an inner
/// net shows its own groups and none of the net around it.
pub(crate) fn topology(net: &Net, topology: &Topology, names: &Names) -> protocol::Topology {
    let place = |held_in: &Net, p: &petritype::TopologyPlace, port: bool| {
        if let Some(quantity) = amounts::declared(held_in, p.id) {
            return protocol::Place::of_an_amount(p.name.clone(), quantity, port, p.group.clone());
        }
        protocol::Place {
            name: p.name.clone(),
            type_name: p.type_name.to_owned(),
            serializable: Some(p.serializable),
            nested: p.nested,
            subnet: false,
            ports: None,
            port,
            stepping: p.stepping.and_then(stepping),
            keys: p
                .keys
                .iter()
                .map(|key| protocol::Key {
                    name: key.name.to_owned(),
                    kind: key_kind(key.kind),
                    optional: key.optional,
                })
                .collect(),
            style: p.style.and_then(place_style),
            group: p.group.clone(),
            capacity: p.capacity,
            minimum: (p.minimum > 0).then_some(p.minimum),
            quantity: None,
        }
    };
    // Each transition's timing and net-time deadline, as the net declares
    // them, and its tries, as it resolves them (§5.1).
    let timings: Vec<(Option<protocol::Timing>, Option<protocol::Timing>)> = net
        .transitions()
        .map(|(_, info)| {
            (
                info.timing.map(protocol::Timing::of),
                info.net_time_deadline.map(protocol::Timing::of),
            )
        })
        .collect();
    let tries: Vec<(u32, bool, Option<protocol::Timing>)> = net
        .transitions()
        .map(|(_, info)| {
            (
                info.tries,
                info.switched_off_when_failed,
                info.wait_between_tries.map(protocol::Timing::of),
            )
        })
        .collect();
    // Each transition's binding function, as the net declares it, and the
    // names of the input arcs it decides (§5.1, §13.5).
    let bindings: Vec<(Option<protocol::BindingFunction>, Vec<&str>)> = net
        .transitions()
        .map(|(_, info)| {
            (
                info.binding_function
                    .map(|function| protocol::BindingFunction::of(function, info.input_names)),
                info.input_names
                    .iter()
                    .zip(info.chosen_by_binding_function)
                    .filter(|(_, chosen)| **chosen)
                    .map(|(name, _)| name.as_str())
                    .collect(),
            )
        })
        .collect();
    // The limits of each input arc, as the net declares them.
    let declared: Vec<Vec<(&str, Limits<'_>)>> = net
        .transitions()
        .map(|(_, info)| {
            let limits = info.at_least.iter().zip(info.at_most);
            let limits = limits.map(|(least, most)| (least.as_ref(), most.as_ref()));
            (info.input_names.iter().map(String::as_str))
                .zip(limits)
                .collect()
        })
        .collect();
    let limits = |transition: TransitionId, arc: &str| {
        let arcs = declared.get(transition.index() as usize);
        let found = arcs.and_then(|arcs| arcs.iter().find(|(name, _)| *name == arc));
        found.map_or((None, None), |(_, limits)| *limits)
    };
    let chosen = |transition: TransitionId, arc: &str| {
        bindings
            .get(transition.index() as usize)
            .is_some_and(|(_, decided)| decided.contains(&arc))
    };
    protocol::Topology {
        places: topology
            .places
            .iter()
            .filter(|p| p.port_of.is_none())
            .map(|p| match net.subnet(p.id).filter(|_| p.subnet) {
                None => place(net, p, p.port),
                Some(inside) => protocol::Place {
                    type_name: inside.template().unwrap_or_default().to_owned(),
                    serializable: None,
                    subnet: true,
                    ports: Some(
                        inside
                            .topology()
                            .places
                            .iter()
                            .filter(|port| port.port)
                            .map(|port| protocol::Place {
                                group: None,
                                ..place(inside, port, false)
                            })
                            .collect(),
                    ),
                    keys: Vec::new(),
                    style: None,
                    ..place(net, p, false)
                },
            })
            .collect(),
        transitions: topology
            .transitions
            .iter()
            .map(|t| protocol::Transition {
                name: t.name.clone(),
                // With no transition function there is none to describe or to
                // time.
                detail: has_function(t).then(|| protocol::TransitionDetail {
                    params: t.params.iter().map(|p| (*p).to_owned()).collect(),
                }),
                auto_concurrency: t.auto_concurrency,
                batch_at_least: t.batch.map(|batch| batch.at_least),
                batch_at_most: t
                    .batch
                    .map(|batch| protocol::BatchAtMost::of(batch.at_most)),
                per_thread: t.per_thread,
                priority: protocol::Priority::of(&t.priority),
                runs: t.runs,
                waits_for_launch: t.waits_for_launch,
                real_time_limit: has_function(t).then_some(t.real_time_limit.as_secs_f64()),
                group: t.group.clone(),
                binding_function: bindings
                    .get(t.id.index() as usize)
                    .and_then(|(function, _)| function.clone()),
                guard: t.guard.as_ref().map(protocol::Guard::of),
                placement_function: t.placement_function.as_ref().map(|name| {
                    protocol::PlacementFunction {
                        function: name.clone(),
                    }
                }),
                reads_external_state: t
                    .reads_external_state
                    .as_ref()
                    .map(protocol::ExternalState::of),
                timing: timings
                    .get(t.id.index() as usize)
                    .and_then(|(timing, _)| timing.clone()),
                net_time_deadline: timings
                    .get(t.id.index() as usize)
                    .and_then(|(_, deadline)| deadline.clone()),
                tries: tries.get(t.id.index() as usize).map_or(1, |each| each.0),
                switched_off_when_failed: tries
                    .get(t.id.index() as usize)
                    .is_some_and(|each| each.1),
                wait_between_tries: tries
                    .get(t.id.index() as usize)
                    .and_then(|each| each.2.clone()),
            })
            .collect(),
        // In the core's order, which a reader may rely on (PROTOCOL.md §5.1):
        // a transition's consuming arcs in the order `consumed` names their tokens.
        // Those of amounts stand among them.
        arcs: amounts::with_arcs(
            net,
            names,
            topology
                .arcs
                .iter()
                .filter_map(|arc| match arc {
                    ArcInfo::Input {
                        name,
                        place,
                        transition,
                        kind,
                        filter,
                        reaches,
                        cancels_reserved,
                    } => input_arc(
                        name,
                        *place,
                        *transition,
                        *kind,
                        (
                            filter.as_ref(),
                            reaches,
                            *cancels_reserved,
                            chosen(*transition, name),
                        ),
                        limits(*transition, name),
                        names,
                    ),
                    // What an output arc declares: its count or its range, and
                    // the input arc it passes on. A count this runner does not
                    // know leaves the arc out, as a reader would skip it.
                    ArcInfo::Output {
                        name,
                        transition,
                        place,
                        count,
                        passes_on,
                    } => {
                        let (count, at_least, at_most) = produced(count)?;
                        let at_least = at_least.map(BindingBound::Number);
                        let (place, port) = names.split(*place);
                        Some(protocol::TopologyArc {
                            name: name.clone(),
                            place,
                            port,
                            transition: names.transition(*transition),
                            direction: protocol::Direction::Out,
                            does: None,
                            list_of: None,
                            count,
                            at_least,
                            at_most,
                            passes_on: passes_on.clone(),
                            filter: None,
                            reaches: Vec::new(),
                            cancels_reserved: None,
                            chosen_by: None,
                            amount: None,
                        })
                    }
                    // A kind of arc this runner does not know yet: left out, as
                    // a reader of the protocol would skip it.
                    _ => None,
                })
                .collect(),
        ),
        groups: topology.groups.clone(),
        // From the net, not its topology: see `controls`.
        controls: Vec::new(),
        // The definition's declaration: a net is encapsulated unless it shows
        // this, and then takes tokens from outside only at its ports
        // (§5.1).
        exposed: net.is_exposed(),
        // How the net settles a conflict, fixed when it was built: its own,
        // for a net inside a net as for the net loaded.
        tie_break: protocol::TieBreak::of(topology.tie_break),
        selector: topology.selector.clone(),
    }
}

/// Whether `transition` has a transition function: one with none only moves
/// amounts.
fn has_function(transition: &petritype::TopologyTransition) -> bool {
    transition.runs != petritype::Runs::None
}

/// A place's limit by its protocol word (PROTOCOL.md §5.2): a limit this
/// runner does not know goes by the core's own word for it.
fn limit(limit: petritype::Limit) -> protocol::Limit {
    match limit {
        petritype::Limit::Minimum => protocol::Limit::Minimum,
        petritype::Limit::Room => protocol::Limit::Room,
        other => protocol::Limit::Other(
            serde_json::to_value(other)
                .ok()
                .and_then(|word| word.as_str().map(str::to_owned))
                .unwrap_or_else(|| format!("{other:?}")),
        ),
    }
}

/// A stepping rule by its protocol name (PROTOCOL.md §12.3), or `None` for a
/// rule this runner does not know, which goes out as none.
fn stepping(rule: Stepping) -> Option<protocol::Stepping> {
    match rule {
        Stepping::InnerFirst => Some(protocol::Stepping::InnerFirst),
        Stepping::TakeTurns => Some(protocol::Stepping::TakeTurns),
        Stepping::OuterFirst => Some(protocol::Stepping::OuterFirst),
        Stepping::Passive => Some(protocol::Stepping::Passive),
        _ => None,
    }
}

/// A place style as the wire writes it (PROTOCOL.md §5.1), or `None` for a
/// fill this runner does not know, which goes out as no style.
fn place_style(style: petritype::style::PlaceStyle) -> Option<protocol::PlaceStyle> {
    match style.fill {
        petritype::style::Fill::Token => Some(protocol::PlaceStyle {
            fill: protocol::Fill::Token,
        }),
        _ => None,
    }
}

/// The controls `net` declares, in declaration order, as the topology
/// carries them (PROTOCOL.md §5.1): the node by name, `action` and `config`
/// only when there are some, `config.value` only for a control with an
/// initial value, and the kind's own settings beside it.
pub(crate) fn controls(net: &Net, names: &Names) -> Vec<protocol::Control> {
    net.controls()
        .iter()
        .map(|control| {
            let mut config = protocol::ControlConfig {
                value: control.initial().and_then(control_value),
                ..protocol::ControlConfig::default()
            };
            match control.kind() {
                ControlKind::Slider { start, stop, step } => {
                    config.start = Some(*start);
                    config.stop = Some(*stop);
                    config.step = Some(*step);
                }
                ControlKind::Select { options } => config.options = Some(options.clone()),
                ControlKind::Text { placeholder } => config.placeholder.clone_from(placeholder),
                _ => {}
            }
            protocol::Control {
                name: control.name().to_owned(),
                label: control.label().to_owned(),
                kind: control.kind().name().to_owned(),
                node: control.node().map(|node| match node {
                    Node::Place(place) => names.place(place),
                    Node::Transition(transition) => names.transition(transition),
                }),
                action: control.action().map(|action| action.name().to_owned()),
                config: (!config.is_empty()).then_some(config),
            }
        })
        .collect()
}

/// A control's value as JSON: `None` for no value (a button's), and for a
/// number JSON cannot hold.
fn control_value(value: &petritype::control::Value) -> Option<Value> {
    use petritype::control::Value as V;
    match value {
        V::Bool(on) => Some(Value::Bool(*on)),
        V::Number(n) => serde_json::Number::from_f64(*n).map(Value::Number),
        V::Whole(n) => Some(Value::from(*n)),
        V::Text(text) => Some(Value::String(text.clone())),
        _ => None,
    }
}

/// A `press`'s `value` as the core's (PROTOCOL.md §6): absent (or `null`)
/// is no value, a boolean, a number or a string is itself, and the core
/// checks it against the control's kind. An array or an object can be no
/// control's value.
pub(crate) fn press_value(value: Option<&Value>) -> Result<petritype::control::Value, String> {
    value_of(value, "a control's value")
}

/// A `launch`'s `value` as the core's (PROTOCOL.md §6.3): absent (or
/// `null`) is none, and a boolean, a number or a string is itself. An
/// array or an object is no launch value. JSON spells no number that is
/// not finite.
pub(crate) fn launch_value(value: Option<&Value>) -> Result<petritype::control::Value, String> {
    value_of(value, "a launch value")
}

/// [`press_value`] and [`launch_value`], `what` naming the value in a
/// refusal.
fn value_of(value: Option<&Value>, what: &str) -> Result<petritype::control::Value, String> {
    use petritype::control::Value as V;
    Ok(match value {
        None => V::None,
        Some(Value::Bool(on)) => V::Bool(*on),
        Some(Value::Number(n)) => match n.as_i64() {
            Some(whole) => V::whole(whole),
            None => V::Number(n.as_f64().ok_or("the value is not a number")?),
        },
        Some(Value::String(text)) => V::Text(text.clone()),
        Some(_) => return Err(format!("{what} is a boolean, a number or a string")),
    })
}

/// The value a launch handed a transition function, as a `launched` carries
/// it (PROTOCOL.md §7.1): `None`, and so no `launch_value`, for none, and
/// for a number JSON cannot hold, which no launch hands.
pub(crate) fn launch_value_out(value: &petritype::control::Value) -> Option<protocol::LaunchValue> {
    use petritype::control::Value as V;
    match value {
        V::Bool(on) => Some(protocol::LaunchValue::Bool(*on)),
        V::Number(n) if n.is_finite() => Some(protocol::LaunchValue::Number(*n)),
        V::Whole(n) => Some(protocol::LaunchValue::Whole(*n)),
        V::Text(text) => Some(protocol::LaunchValue::Text(text.clone())),
        _ => None,
    }
}

/// The limits an input arc declares, its least and its most.
type Limits<'a> = (Option<&'a BindingBound>, Option<&'a BindingBound>);

/// An input arc as its definition declares it (PROTOCOL.md §5.1): its
/// name, what it does, its `list_of` where an arc that takes or reads
/// declares one and none for an arc of one token, an inhibitor arc's
/// `count`, `at_least` exactly for a `list_of` of `"all"`, its filter as
/// declared (§13.5) with its places by name, the entries of its reach,
/// `cancels_reserved` where it declares it, and `chosen_by` where its
/// transition's binding function decides it (`chosen`). `None` for an arc
/// that does what this runner does not know, which is left out, as a
/// reader of the protocol would skip it.
fn input_arc(
    name: &str,
    place: PlaceId,
    transition: TransitionId,
    kind: petritype::ArcKind,
    (filter, reaches, cancels_reserved, chosen): (Option<&Filter>, &[petritype::Reach], bool, bool),
    (at_least, at_most): Limits<'_>,
    names: &Names,
) -> Option<protocol::TopologyArc> {
    use petritype::{Count, Does};
    let does = match kind.does {
        Does::Take => protocol::Does::Take,
        Does::Read => protocol::Does::Read,
        Does::Inhibit => protocol::Does::Inhibit,
        _ => return None,
    };
    let (list_of, count) = match (kind.does, kind.count) {
        (_, Count::One) => (None, None),
        (Does::Inhibit, Count::Number(count)) => (None, Some(protocol::Count::Number(count))),
        (_, Count::Number(count)) => (Some(protocol::ListOf::Number(count)), None),
        (_, Count::All { .. }) => (Some(protocol::ListOf::All), None),
    };
    let (place, port) = names.split(place);
    Some(protocol::TopologyArc {
        name: name.to_owned(),
        place,
        port,
        transition: names.transition(transition),
        direction: protocol::Direction::In,
        does: Some(does),
        list_of,
        count,
        at_least: at_least.cloned(),
        at_most: at_most.map(|most| match most {
            BindingBound::Number(most) => protocol::AtMost::Number(*most),
            BindingBound::Parameter(name) => protocol::AtMost::Parameter(name.clone()),
        }),
        passes_on: None,
        filter: filter.map(filter_to_wire),
        reaches: reaches.iter().map(reach).collect(),
        cancels_reserved: cancels_reserved.then_some(true),
        chosen_by: chosen.then(|| "binding_function".to_owned()),
        amount: None,
    })
}

/// What an output arc or a reach entry declares it carries, in the wire's
/// words (PROTOCOL.md §5.1): `count` for an exact number, as many as an
/// input arc took included, or `at_least` and `at_most` for a range. `None`
/// for a count this runner does not know.
fn produced(
    count: &petritype::OutputCount,
) -> Option<(
    Option<protocol::Count>,
    Option<u32>,
    Option<protocol::AtMost>,
)> {
    use petritype::{AtMost, OutputCount};
    Some(match count {
        OutputCount::Exactly(count) => (Some(protocol::Count::Number(*count)), None, None),
        OutputCount::AsManyAs(arc) => (Some(protocol::Count::AsManyAs(arc.clone())), None, None),
        OutputCount::Range { at_least, at_most } => (
            None,
            Some(*at_least),
            Some(match at_most {
                AtMost::Number(most) => protocol::AtMost::Number(*most),
                AtMost::Any => protocol::AtMost::Any,
                AtMost::AsManyAs(arc) => protocol::AtMost::AsManyAs(arc.clone()),
                _ => return None,
            }),
        ),
        _ => return None,
    })
}

/// A reach entry as the wire writes it (PROTOCOL.md §5.1): its place, what
/// it declares the transition function puts there and passes on, and what
/// it states the function removes there. An entry whose count or removal
/// this runner does not know is written without it.
fn reach(entry: &petritype::Reach) -> protocol::Reach {
    let (count, at_least, at_most) = entry.count.as_ref().and_then(produced).unwrap_or_default();
    let (removes, removes_at_least, removes_at_most) = match entry.removes {
        Some(petritype::Removal::Exactly(count)) => (Some(count), None, None),
        Some(petritype::Removal::Range { at_least, at_most }) => (
            None,
            Some(at_least),
            Some(at_most.map_or(protocol::AtMost::Any, protocol::AtMost::Number)),
        ),
        _ => (None, None, None),
    };
    protocol::Reach {
        place: entry.place.clone(),
        count,
        at_least,
        at_most,
        passes_on: entry.passes_on.clone(),
        removes,
        removes_at_least,
        removes_at_most,
    }
}

/// A key's kind by its protocol word.
fn key_kind(kind: petritype::KeyKind) -> protocol::KeyKind {
    match kind {
        petritype::KeyKind::Str => protocol::KeyKind::String,
        petritype::KeyKind::Int => protocol::KeyKind::Whole,
        petritype::KeyKind::Bool => protocol::KeyKind::Boolean,
        petritype::KeyKind::Float => protocol::KeyKind::Real,
    }
}

/// The firings that hold each token of a place, by its id, as a token
/// entry's `held_by` names them (PROTOCOL.md §5.3).
pub(crate) type Holders<'a> = &'a dyn Fn(TokenId) -> Vec<protocol::Holder>;

/// The `marking_stamp` each net inside the loaded one stands at, by its id
/// (PROTOCOL.md §12.2).
pub(crate) type Stamps<'a> = &'a dyn Fn(NetId) -> u64;

/// Up to `limit` tokens of `place` from `offset`, oldest first, as wire
/// tokens, each with its keys and the nets it holds. `path` is the path of
/// `net` itself (empty for the loaded net), which the paths in `nets`
/// extend; `place_name` is the place's.
pub(crate) fn tokens(
    net: &Net,
    path: &[PathStep],
    place: PlaceId,
    place_name: &str,
    (offset, limit): (usize, usize),
    (held, stamps): (Holders<'_>, Stamps<'_>),
) -> Vec<protocol::Token> {
    net.tokens(place)
        .skip(offset)
        .take(limit)
        .map(|(token, _)| entry(net, path, place, place_name, token, (held, stamps)))
        .collect()
}

/// One token entry (PROTOCOL.md §5.3): its id, label, fill, keys, nets,
/// and the firings that hold it, as `held` reads them; each net with its
/// stamp, as `stamps` reads it.
pub(crate) fn entry(
    net: &Net,
    path: &[PathStep],
    place: PlaceId,
    place_name: &str,
    token: TokenId,
    (held, stamps): (Holders<'_>, Stamps<'_>),
) -> protocol::Token {
    protocol::Token {
        id: token.to_string(),
        label: label(net, place, token),
        fill: fill(net, place, token),
        keys: keys(net, place, token),
        nets: nets(net, path, place, place_name, token, stamps),
        held_by: held(token),
    }
}

/// The entry of a token a firing in flight took from `place` of `net`,
/// read where the place keeps it (PROTOCOL.md §5.2): as [`entry`] gives a
/// token in its place, its nets' paths naming the place it was taken from,
/// which no request resolves while it is taken. `None` when no firing in
/// flight took it.
pub(crate) fn taken_entry(
    net: &Net,
    path: &[PathStep],
    place: PlaceId,
    place_name: &str,
    token: TokenId,
    stamps: Stamps<'_>,
) -> Option<protocol::Token> {
    let taken = net.taken_token(place, token)?;
    Some(protocol::Token {
        id: token.to_string(),
        label: cut(asked(|| taken.debug()).unwrap_or_else(|| type_text(net, place))),
        fill: asked(|| taken.style())
            .flatten()
            .and_then(|style| style.fill)
            .map(|rgb| rgb.to_string()),
        keys: taken.keys().map(|keys| {
            protocol::Keys(
                keys.iter()
                    .map(|(name, value)| (name.to_owned(), value.clone()))
                    .collect(),
            )
        }),
        nets: inner_nets(
            path,
            place_name,
            token,
            taken.nested().unwrap_or_default(),
            stamps,
        ),
        held_by: Vec::new(),
    })
}

/// The `nets` of a token entry (PROTOCOL.md §12.2): each net the token
/// holds, in the token's order, with its nested id, its path as of now, its
/// template, the stamp it stands at, as `stamps` reads it, and how many
/// tokens it holds ([`own_count`]). Empty for a token of a place that is not
/// nested.
pub(crate) fn nets(
    net: &Net,
    path: &[PathStep],
    place: PlaceId,
    place_name: &str,
    token: TokenId,
    stamps: Stamps<'_>,
) -> Vec<protocol::InnerNet> {
    inner_nets(
        path,
        place_name,
        token,
        net.nested(place, token).unwrap_or_default(),
        stamps,
    )
}

/// The `nets` of a token entry, from the nets it carries.
fn inner_nets(
    path: &[PathStep],
    place_name: &str,
    token: TokenId,
    nets: Vec<(&str, &Net)>,
    stamps: Stamps<'_>,
) -> Vec<protocol::InnerNet> {
    nets.into_iter()
        .map(|(name, inner)| protocol::InnerNet {
            name: name.to_owned(),
            nested_id: inner.id().to_string(),
            path: path
                .iter()
                .cloned()
                .chain([step(place_name, token, name)])
                .collect(),
            template: inner.template().map(str::to_owned),
            marking_stamp: stamps(inner.id()),
            count: own_count(inner),
        })
        .collect()
}

/// The step down to the subnet of the subnet place named `place_name`
/// (PROTOCOL.md §12.1): `{place}`.
pub(crate) fn subnet_step(place_name: &str) -> PathStep {
    PathStep::Subnet {
        place: place_name.to_owned(),
    }
}

/// The step down to the net named `net` in the token `token` of the place
/// named `place_name` (PROTOCOL.md §12.1): `{place, token, net}`, the names
/// taken whole, and `net` empty for a token that is itself a net.
pub(crate) fn step(place_name: &str, token: TokenId, net: &str) -> PathStep {
    PathStep::Token {
        place: place_name.to_owned(),
        token: token.to_string(),
        net: net.to_owned(),
    }
}

/// A token id as a path step or a request spells it, in its one canonical
/// form, the decimal the runner writes (PROTOCOL.md §2): `"01"` and `"+1"`
/// name no token.
pub(crate) fn token_id(text: &str) -> Option<TokenId> {
    text.parse::<TokenId>()
        .ok()
        .filter(|id| id.to_string() == text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use petritype::Lent;

    /// The wire of every arc of `net`'s topology, and of its places.
    fn wire(net: &Net) -> (Vec<Value>, Vec<Value>) {
        let core = net.topology();
        let wire = protocol::to_value(topology(net, &core, &Names::new(&core)));
        (
            wire["arcs"].as_array().unwrap().clone(),
            wire["places"].as_array().unwrap().clone(),
        )
    }

    /// Each arc goes on the wire with its name and what its definition
    /// declares: what it does, no `list_of` for an arc of one token, a
    /// `list_of` of all with its least, 0 included, and its filter; an
    /// output that declares nothing with its name, its ends and a count of
    /// 1, though its transition function returns a tuple.
    #[test]
    fn every_arc_goes_on_the_wire_as_it_is_declared() {
        use petritype::{Filter, NetBuilder, ReadArc, ResetArc, SurveyArc, TakeArc};
        use serde_json::json;
        let mut b = NetBuilder::new();
        let names = [
            "Take",
            "Take Some",
            "Reset",
            "Reset One",
            "Read",
            "Read Some",
            "Survey",
            "Out",
            "Spare",
        ];
        let p: Vec<_> = names.iter().map(|&name| b.place::<u32>(name)).collect();
        for &keyed in &[p[1], p[5]] {
            b.key(keyed, "n", |n: &u32| *n);
        }
        let some = || Filter::equal("n", 3);
        b.transition(
            "All",
            (
                TakeArc::new(p[0]).named("take"),
                TakeArc::new(p[1]).filter(some()).named("take_some"),
                ResetArc::new(p[2]).named("reset"),
                ResetArc::new(p[3]).at_least(1).named("reset_one"),
                ReadArc::new(p[4]).named("read"),
                ReadArc::new(p[5]).filter(some()).named("read_some"),
                SurveyArc::new(p[6]).named("survey"),
            ),
            (p[7].named("out"), p[8].named("spare")),
            |a: Lent<u32>,
             _: Lent<u32>,
             _: Vec<Lent<u32>>,
             _: Vec<Lent<u32>>,
             _: &u32,
             _: &u32,
             _: Vec<&u32>| (*a, *a),
        );
        let net = b.build().unwrap();
        let (arcs, _) = wire(&net);
        let input = |name: &str, place: &str, rest: Value| {
            let mut arc = json!({"name": name, "place": place, "transition": "All",
                                 "direction": "in"});
            arc.as_object_mut()
                .unwrap()
                .extend(rest.as_object().unwrap().clone());
            arc
        };
        let some = json!({"function": "equal", "key": "n", "value": 3});
        assert_eq!(
            arcs,
            [
                input("take", "Take", json!({"does": "take"})),
                input(
                    "take_some",
                    "Take Some",
                    json!({"does": "take", "filter": some})
                ),
                input(
                    "reset",
                    "Reset",
                    json!({"does": "take", "list_of": "all", "at_least": 0})
                ),
                input(
                    "reset_one",
                    "Reset One",
                    json!({"does": "take", "list_of": "all", "at_least": 1})
                ),
                input("read", "Read", json!({"does": "read"})),
                input(
                    "read_some",
                    "Read Some",
                    json!({"does": "read", "filter": some})
                ),
                input(
                    "survey",
                    "Survey",
                    json!({"does": "read", "list_of": "all", "at_least": 0})
                ),
                json!({"name": "out", "place": "Out", "transition": "All",
                       "direction": "out", "count": 1}),
                json!({"name": "spare", "place": "Spare", "transition": "All",
                       "direction": "out", "count": 1}),
            ]
        );
    }

    /// A take or a read arc that declares a list of 1 goes on the wire with
    /// `"list_of": 1`, filtered or not, and the arc that declares none with
    /// neither `list_of` nor `count`; the rest of the two topologies is
    /// alike.
    #[test]
    fn a_list_of_1_goes_on_the_wire_told_from_the_arc_without_one() {
        use petritype::{Filter, NetBuilder, ReadArc, TakeArc};
        use serde_json::json;
        let wire_of = |listed: bool| {
            let mut b = NetBuilder::new();
            let take = b.place::<u32>("Take");
            let read = b.place::<u32>("Read");
            let out = b.place::<u32>("Out");
            b.key(read, "n", |n: &u32| *n);
            let some = || Filter::equal("n", 3);
            if listed {
                b.transition(
                    "T",
                    (
                        TakeArc::new(take).list_of(1).named("take"),
                        ReadArc::new(read).filter(some()).list_of(1).named("read"),
                    ),
                    (out.named("out"),),
                    |a: Vec<Lent<u32>>, _: Vec<&u32>| (*a[0],),
                );
            } else {
                b.transition(
                    "T",
                    (
                        TakeArc::new(take).named("take"),
                        ReadArc::new(read).filter(some()).named("read"),
                    ),
                    (out.named("out"),),
                    |a: Lent<u32>, _: &u32| (*a,),
                );
            }
            wire(&b.build().unwrap())
        };
        let ((listed, listed_places), (plain, plain_places)) = (wire_of(true), wire_of(false));
        assert_eq!(listed_places, plain_places);
        let some = json!({"function": "equal", "key": "n", "value": 3});
        let input = |name: &str, place: &str, rest: Value| {
            let mut arc = json!({"name": name, "place": place, "transition": "T",
                                 "direction": "in"});
            arc.as_object_mut()
                .unwrap()
                .extend(rest.as_object().unwrap().clone());
            arc
        };
        assert_eq!(
            listed[..2],
            [
                input("take", "Take", json!({"does": "take", "list_of": 1})),
                input(
                    "read",
                    "Read",
                    json!({"does": "read", "list_of": 1, "filter": some})
                ),
            ]
        );
        assert_eq!(
            plain[..2],
            [
                input("take", "Take", json!({"does": "take"})),
                input("read", "Read", json!({"does": "read", "filter": some})),
            ]
        );
        assert_eq!(listed[2..], plain[2..], "the output arc alike");
    }

    /// An output arc goes on the wire with what it declares: an exact
    /// count, as many as an input arc took, or a range to a number, to any
    /// or to as many as an input arc took, and `passes_on` exactly where it
    /// passes tokens on; a reach entry likewise, with what it removes, a
    /// removal alone among them, and a name alone by its place alone; and a
    /// place with its capacity
    /// and its minimum where it declares them, a port under its subnet
    /// place too.
    #[test]
    fn what_an_output_arc_a_reach_and_a_place_declare_goes_on_the_wire() {
        use petritype::{NetBuilder, Reach, ResetArc, TakeArc};
        use serde_json::json;
        let mut inner = NetBuilder::new();
        let hatch = inner.place::<u32>("Hatch");
        inner.port(hatch);
        inner.capacity(hatch, 2);
        inner.minimum(hatch, 1);
        let mut b = NetBuilder::new();
        let kiln = b.subnet_place("Kiln", inner.build().unwrap());
        let fired = b.port_of::<u32>(kiln, "Hatch");
        let inbox = b.place::<u32>("Inbox");
        let shelf = b.place::<u32>("Shelf");
        let bin = b.place::<u32>("Bin");
        let log = b.place::<u32>("Log");
        let pile = b.place::<u32>("Pile");
        let buses = b.place_nested::<Net>("Buses");
        let gone = b.place_nested::<Net>("Gone");
        b.capacity(shelf, 4);
        b.minimum(inbox, 1);
        b.capacity(inbox, 9);
        b.transition(
            "Sort",
            (
                TakeArc::new(inbox).named("n"),
                ResetArc::new(pile).named("all"),
            ),
            (
                shelf.named("kept").passing_on("n"),
                bin.named("waste").count(2),
                log.named("notes").at_least(1).at_most_any(),
                pile.named("again").at_most_as_many_as("all"),
                fired.named("fired").at_most(1),
            ),
            |n: Lent<u32>, _: Vec<Lent<u32>>| {
                (
                    n.pass_on(),
                    vec![0, 0],
                    vec![1],
                    Vec::<u32>::new(),
                    None::<u32>,
                )
            },
        );
        b.transition(
            "Board",
            (
                TakeArc::new(inbox).named("rider"),
                TakeArc::new(buses)
                    .reaching([
                        Reach::new("Seats").passing_on("rider"),
                        Reach::new("Door").removes(1),
                        Reach::new("Notes").at_least(1),
                        Reach::new("Log").count(2).removes_at_most(3),
                        "Spare".into(),
                    ])
                    .named("bus"),
            ),
            (gone.named("bus").passing_on("bus"),),
            |_: Lent<u32>, bus: Lent<Net>| (bus.pass_on(),),
        );
        let net = b.build().unwrap();
        let (arcs, places) = wire(&net);
        let out = |name: &str, place: &str, rest: Value| {
            let mut arc = json!({"name": name, "place": place, "transition": "Sort",
                                 "direction": "out"});
            arc.as_object_mut()
                .unwrap()
                .extend(rest.as_object().unwrap().clone());
            arc
        };
        assert_eq!(
            arcs[2..7],
            [
                out(
                    "kept",
                    "Shelf",
                    json!({"count": {"as_many_as": "n"}, "passes_on": "n"})
                ),
                out("waste", "Bin", json!({"count": 2})),
                out("notes", "Log", json!({"at_least": 1, "at_most": "any"})),
                out(
                    "again",
                    "Pile",
                    json!({"at_least": 0, "at_most": {"as_many_as": "all"}})
                ),
                out(
                    "fired",
                    "Kiln",
                    json!({"port": "Hatch", "at_least": 0, "at_most": 1})
                ),
            ]
        );
        assert_eq!(
            arcs[8]["reaches"],
            json!([
                {"place": "Seats", "count": {"as_many_as": "rider"}, "passes_on": "rider"},
                {"place": "Door", "removes": 1},
                {"place": "Notes", "at_least": 1, "at_most": "any"},
                {"place": "Log", "count": 2, "removes_at_least": 0, "removes_at_most": 3},
                {"place": "Spare"},
            ])
        );
        let place = |name: &str| {
            places
                .iter()
                .find(|place| place["name"] == name)
                .unwrap()
                .clone()
        };
        assert_eq!(
            (
                place("Inbox")["capacity"].clone(),
                place("Inbox")["minimum"].clone()
            ),
            (json!(9), json!(1))
        );
        assert_eq!(place("Shelf")["capacity"], json!(4));
        assert!(
            place("Shelf").get("minimum").is_none(),
            "a minimum of 0 is not written"
        );
        assert!(place("Bin").get("capacity").is_none() && place("Bin").get("minimum").is_none());
        let kiln = place("Kiln");
        assert!(
            kiln.get("capacity").is_none(),
            "a subnet place declares none"
        );
        assert_eq!(
            (
                kiln["ports"][0]["capacity"].clone(),
                kiln["ports"][0]["minimum"].clone()
            ),
            (json!(2), json!(1)),
            "a port carries its own"
        );
    }

    /// Only a place that declares a capacity is asked what it holds, and
    /// only a transition an arc of which touches a limit why it is held
    /// back: one that takes from a place with a minimum, one into a place
    /// with a capacity, a window's its port's, or one whose reach declares
    /// a most other than 0. A net without limits asks neither.
    #[test]
    fn only_what_touches_a_limit_is_asked_about_it() {
        use petritype::{NetBuilder, Reach, ReadArc, ResetArc, TakeArc};
        let mut inner = NetBuilder::new();
        let hatch = inner.place::<u32>("Hatch");
        inner.port(hatch);
        inner.capacity(hatch, 1);
        let mut b = NetBuilder::new();
        let kiln = b.subnet_place("Kiln", inner.build().unwrap());
        let window = b.port_of::<u32>(kiln, "Hatch");
        let plain = b.place::<u32>("Plain");
        let float = b.place::<u32>("Float");
        let shelf = b.place::<u32>("Shelf");
        let buses = b.place_nested::<Net>("Buses");
        b.minimum(float, 1);
        b.capacity(shelf, 2);
        let mover = |b: &mut NetBuilder, name: &str, from, to: petritype::PlaceRef<u32>| {
            b.transition(
                name,
                (TakeArc::new(from).named("n"),),
                (to.named("out").passing_on("n"),),
                |n: Lent<u32>| (n.pass_on(),),
            )
            .id()
        };
        let free = mover(&mut b, "Free", plain, plain);
        let reads = b
            .transition("Reads", (ReadArc::new(float).named("n"),), (), |_: &u32| {})
            .id();
        let takes = mover(&mut b, "Takes", float, plain);
        let fills = mover(&mut b, "Fills", plain, shelf);
        let ports = mover(&mut b, "Ports", plain, window);
        let sweeps = b
            .transition(
                "Sweeps",
                (ResetArc::new(float).named("all"),),
                (),
                |_: Vec<Lent<u32>>| {},
            )
            .id();
        let capped = b
            .transition(
                "Capped",
                (ResetArc::new(plain).at_most(2).named("some"),),
                (),
                |_: Vec<Lent<u32>>| {},
            )
            .id();
        let mut reach = |name: &str, entry: Reach| {
            b.transition(
                name,
                (TakeArc::new(buses).reaching([entry]).named("bus"),),
                (buses.named("bus").passing_on("bus"),),
                |bus: Lent<Net>| (bus.pass_on(),),
            )
            .id()
        };
        let names_only = reach("Names", Reach::new("Seats"));
        let none = reach("None", Reach::new("Seats").removes(1));
        let most = reach("Most", Reach::new("Seats").at_most(2));
        let net = b.build().unwrap();
        let names = Names::new(&net.topology());
        let limited: Vec<bool> = [
            free, reads, takes, fills, ports, sweeps, capped, names_only, none, most,
        ]
        .into_iter()
        .map(|t| names.is_limited(t))
        .collect();
        assert_eq!(
            limited,
            [
                false, false, true, true, true, true, true, false, false, true
            ]
        );
        let capacities: Vec<bool> = [plain.id(), float.id(), shelf.id(), window.id()]
            .into_iter()
            .map(|p| names.has_capacity(p))
            .collect();
        assert_eq!(capacities, [false, false, true, true]);
    }

    /// A list is a `list_of`, a least any number, a reset or a survey
    /// arc's filter is written as any arc's, and an inhibitor arc goes out
    /// with `"does": "inhibit"`, its count and its filter, and no
    /// `at_least` or `reaches`; on a port it names its subnet place and the
    /// port, as any arc does.
    #[test]
    fn inhibitor_arcs_weights_and_leasts_go_on_the_wire() {
        use petritype::{Filter, InhibitorArc, NetBuilder, ReadArc, ResetArc, SurveyArc, TakeArc};
        use serde_json::json;
        let mut inner = NetBuilder::new();
        let lobby = inner.place::<u32>("Lobby");
        inner.port(lobby);
        let inner = inner.build().unwrap();
        let mut b = NetBuilder::new();
        let level = b.subnet_place("Level", inner);
        let lobby = b.port_of::<u32>(level, "Lobby");
        let p: Vec<_> = ["Take", "Read", "Reset", "Survey", "Alarms"]
            .iter()
            .map(|&name| b.place::<u32>(name))
            .collect();
        for &keyed in &p {
            b.key(keyed, "n", |n: &u32| *n);
        }
        let some = || Filter::equal("n", 3);
        b.transition(
            "New",
            (
                TakeArc::new(p[0]).list_of(2).named("pair"),
                ReadArc::new(p[1]).filter(some()).list_of(3).named("three"),
                ResetArc::new(p[2])
                    .filter(some())
                    .at_least(4)
                    .named("reset"),
                SurveyArc::new(p[3]).at_least(2).named("survey"),
            ),
            (),
            |_: Vec<Lent<u32>>, _: Vec<&u32>, _: Vec<Lent<u32>>, _: Vec<&u32>| {},
        )
        .inhibitor(
            InhibitorArc::new(p[4])
                .filter(some())
                .count(2)
                .named("calm"),
        )
        .inhibitor(InhibitorArc::new(lobby).named("empty_lobby"));
        let net = b.build().unwrap();
        let (arcs, _) = wire(&net);
        let input = |name: &str, place: &str, rest: Value| {
            let mut arc = json!({"name": name, "place": place, "transition": "New",
                                 "direction": "in"});
            arc.as_object_mut()
                .unwrap()
                .extend(rest.as_object().unwrap().clone());
            arc
        };
        let some = json!({"function": "equal", "key": "n", "value": 3});
        assert_eq!(
            arcs,
            [
                input("pair", "Take", json!({"does": "take", "list_of": 2})),
                input(
                    "three",
                    "Read",
                    json!({"does": "read", "list_of": 3, "filter": some})
                ),
                input(
                    "reset",
                    "Reset",
                    json!({"does": "take", "list_of": "all", "at_least": 4, "filter": some})
                ),
                input(
                    "survey",
                    "Survey",
                    json!({"does": "read", "list_of": "all", "at_least": 2})
                ),
                input(
                    "calm",
                    "Alarms",
                    json!({"does": "inhibit", "count": 2, "filter": some})
                ),
                input(
                    "empty_lobby",
                    "Level",
                    json!({"port": "Lobby", "does": "inhibit", "count": 1})
                ),
            ]
        );
    }

    /// A place lists its keys with their kinds in declared order, by the
    /// four words, a port listed under its subnet place too, and a place
    /// that declares none has no `keys`.
    #[test]
    fn a_place_lists_its_keys_with_their_kinds() {
        use petritype::{NetBuilder, TakeArc};
        use serde_json::json;
        type Row = (String, i64, bool, f64);
        let mut inner = NetBuilder::new();
        let bay = inner.place::<Row>("Bay");
        inner.key(bay, "width", |row: &Row| row.3);
        inner.key(bay, "label", |row: &Row| row.0.clone());
        inner.port(bay);
        let mut b = NetBuilder::new();
        let rows = b.place::<Row>("Rows");
        let plain = b.place::<Row>("Plain");
        b.key(rows, "label", |row: &Row| row.0.clone());
        b.key(rows, "table", |row: &Row| row.1);
        b.key(rows, "booked", |row: &Row| row.2);
        b.key(rows, "width", |row: &Row| row.3);
        b.subnet_place("Yard", inner.build().unwrap());
        b.transition(
            "Copy",
            (TakeArc::new(rows).named("row"),),
            (plain.named("row").passing_on("row"),),
            |row: Lent<Row>| (row.pass_on(),),
        );
        let net = b.build().unwrap();
        let (_, places) = wire(&net);
        assert_eq!(
            places[0]["keys"],
            json!([{"name": "label", "kind": "string"}, {"name": "table", "kind": "whole"},
                   {"name": "booked", "kind": "boolean"}, {"name": "width", "kind": "real"}])
        );
        assert!(places[1].get("keys").is_none(), "Plain declares none");
        assert!(places[1].get("key_names").is_none());
        assert_eq!(
            places[2]["ports"][0]["keys"],
            json!([{"name": "width", "kind": "real"}, {"name": "label", "kind": "string"}])
        );
    }

    /// A transition's declaration that it reads external state goes on the
    /// wire as the net keeps it: nothing for one that declares none, `{}`
    /// for the declaration alone, `recheck_every` in seconds and `what`
    /// when stated.
    #[test]
    fn what_a_transition_reads_beyond_the_net_goes_on_the_wire() {
        use petritype::{ExternalState, NetBuilder, ReadArc};
        use serde_json::json;
        use std::time::Duration;
        let mut b = NetBuilder::new();
        let ready = b.place::<u32>("Ready");
        let declared = [
            None,
            Some(ExternalState::new()),
            Some(
                ExternalState::new()
                    .what("the clock")
                    .recheck_every(Duration::from_secs(1)),
            ),
        ];
        for (name, external) in ["Plain", "Marked", "Tick"].iter().zip(declared) {
            let mut transition = b.transition(
                *name,
                (ReadArc::new(ready).named("ready"),),
                (),
                |_: &u32| (),
            );
            if let Some(external) = external {
                transition.reads_external_state(external);
            }
        }
        let net = b.build().unwrap();
        let core = net.topology();
        let wire = protocol::to_value(topology(&net, &core, &Names::new(&core)));
        let written: Vec<Option<Value>> = wire["transitions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t.get("reads_external_state").cloned())
            .collect();
        assert_eq!(
            written,
            [
                None,
                Some(json!({})),
                Some(json!({"recheck_every": 1.0, "what": "the clock"})),
            ]
        );
    }

    #[test]
    fn a_step_takes_every_name_whole() {
        let token: TokenId = "17".parse().unwrap();
        assert_eq!(
            step("Depot/North", token, "#cabin"),
            PathStep::Token {
                place: "Depot/North".into(),
                token: "17".into(),
                net: "#cabin".into()
            }
        );
        assert_eq!(
            protocol::to_value(step("Yard", token, "")),
            serde_json::json!({"place": "Yard", "token": "17", "net": ""}),
            "a token that is a net holds one net, named with the empty string"
        );
    }

    #[test]
    fn only_the_canonical_decimal_names_a_token() {
        assert_eq!(token_id("17"), "17".parse().ok());
        assert_eq!(token_id("0"), "0".parse().ok());
        for text in ["01", "+1", "", " 1", "1.0", "#1", "-1"] {
            assert_eq!(token_id(text), None, "{text:?}");
        }
    }

    #[test]
    fn a_short_label_is_untouched() {
        assert_eq!(cut("abc".into()), "abc");
        let exact = "x".repeat(LABEL_LIMIT);
        assert_eq!(cut(exact.clone()), exact);
    }

    #[test]
    fn a_long_label_is_cut_to_1000_characters_including_the_ellipsis() {
        let long = "y".repeat(LABEL_LIMIT + 1);
        let short = cut(long);
        assert_eq!(short.chars().count(), LABEL_LIMIT);
        assert!(short.ends_with("y..."));
        // Exactly at the cap nothing is cut.
        let exact = cut("y".repeat(LABEL_LIMIT));
        assert_eq!(exact.chars().count(), LABEL_LIMIT);
        assert!(!exact.ends_with("..."));
    }

    /// A transition function wired by name goes on the wire as a tuple's
    /// does: one output arc per field, named for it, in field order, with
    /// the place the field is wired to and what the arc declares; and each
    /// field's token lands there.
    #[test]
    fn a_named_return_writes_its_arcs_by_field_name() {
        use serde_json::json;
        #[derive(petritype::Outputs)]
        struct Split {
            big: Option<u32>,
            small: Option<u32>,
        }

        let mut b = petritype::NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let big = b.place::<u32>("Big");
        let small = b.place::<u32>("Small");
        b.seed(inbox, [12, 3]);
        b.transition(
            "Split",
            (petritype::TakeArc::new(inbox).named("inbox"),),
            SplitArcs {
                small: petritype::OutputArc::new(small).at_most(1),
                big: petritype::OutputArc::new(big).at_most(1),
            },
            |n: Lent<u32>| Split {
                big: (*n > 9).then_some(*n),
                small: (*n <= 9).then_some(*n),
            },
        );
        let mut net = b.build().unwrap();
        let (arcs, _) = wire(&net);
        let out = |name: &str, place: &str| {
            json!({"name": name, "place": place, "transition": "Split", "direction": "out",
                   "at_least": 0, "at_most": 1})
        };
        assert_eq!(arcs[1..], [out("big", "Big"), out("small", "Small")]);
        for _ in 0..2 {
            let firing = net
                .fire_with(None, petritype::Launch::WAIT)
                .unwrap()
                .unwrap();
            assert!(firing.outcome().is_some_and(petritype::Outcome::landed));
        }
        let held = |place: petritype::PlaceId| -> Vec<u32> {
            net.tokens(place)
                .map(|(_, token)| *token.downcast_ref::<u32>().unwrap())
                .collect()
        };
        assert_eq!((held(big.id()), held(small.id())), (vec![12], vec![3]));
    }

    #[test]
    fn the_cut_is_on_a_character_boundary() {
        // Two bytes per character: a byte-based cut would split one.
        let long = "é".repeat(LABEL_LIMIT + 5);
        let cut = cut(long);
        assert_eq!(cut.chars().count(), LABEL_LIMIT);
        assert_eq!(cut.chars().filter(|c| *c == 'é').count(), LABEL_LIMIT - 3);
    }
}
