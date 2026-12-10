//! The core's ids and read API turned into the protocol's names and shapes,
//! and a request's filter turned into the core's.

use std::collections::HashMap;
use std::fmt;

use petritype::control::{ControlKind, Node};
use petritype::{
    ArcInfo, Does, Filter, FiringInFlight, InputToken, Net, PlaceId, PlacedToken, Query, Stepping,
    TokenId, Topology, TransitionId,
};
use serde_json::Value;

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

/// A token's wire label: its `Debug`, cut. Empty for a token that is gone.
pub(crate) fn label(net: &Net, place: PlaceId, token: TokenId) -> String {
    net.debug(place, token).map(cut).unwrap_or_default()
}

/// A token's wire fill (PROTOCOL.md §5.3): `#rrggbb` when its place has
/// a style that gives it a fill, `None` otherwise, or for a token that is
/// gone.
pub(crate) fn fill(net: &Net, place: PlaceId, token: TokenId) -> Option<String> {
    net.style(place, token)?.fill.map(|rgb| rgb.to_string())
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
}

impl Names {
    pub(crate) fn new(topology: &Topology) -> Names {
        Names {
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

    pub(crate) fn transition(&self, transition: TransitionId) -> String {
        self.transitions
            .get(&transition)
            .cloned()
            .unwrap_or_else(|| transition.to_string())
    }

    /// `[place, id]` pairs, a window's place as the pair.
    pub(crate) fn pairs(
        &self,
        tokens: &[(PlaceId, TokenId)],
    ) -> Vec<(protocol::PlaceName, String)> {
        tokens
            .iter()
            .map(|&(place, token)| (self.place_name(place), token.to_string()))
            .collect()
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
    /// and its id.
    pub(crate) fn in_flight(
        &self,
        transition: TransitionId,
        firings: &[FiringInFlight],
        entry: impl Fn(&InputToken) -> Option<protocol::Token>,
    ) -> Vec<protocol::InFlightFiring> {
        firings
            .iter()
            .filter(|each| each.transition == transition)
            .map(|each| protocol::InFlightFiring {
                firing: each.firing.get(),
                launched_at: crate::time::iso8601(each.launched_at),
                tokens: each
                    .tokens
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
                    .collect(),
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

    /// A `landed`'s `produced` (PROTOCOL.md §7.1), labelled, filled and
    /// keyed from `net` when it can be read, and with `""` and no fill or
    /// keys when it cannot (an inner net whose token a body holds).
    pub(crate) fn produced(
        &self,
        net: Option<&Net>,
        transition: TransitionId,
        tokens: &[PlacedToken],
    ) -> Vec<protocol::Produced> {
        tokens
            .iter()
            .map(|token| {
                let (place, port) = self.split(token.place);
                let (at, id) = (token.place, token.id);
                protocol::Produced {
                    arc: self.output_arc(transition, token.arc),
                    place,
                    port,
                    id: id.to_string(),
                    label: net.map_or_else(String::new, |net| label(net, at, id)),
                    fill: net.and_then(|net| fill(net, at, id)),
                    keys: net.and_then(|net| keys(net, at, id)),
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
            FilterError::Refused(message) => f.write_str(message),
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
    net.check_query(&query)
        .map_err(|refused| FilterError::Refused(refused.to_string()))?;
    Ok(Some(query))
}

/// A request's filter as the core's: the standard functions only. A
/// designer's function is one the runner does not have, and a filter over
/// all has no meaning in a query: each [`FilterError::Shape`] (§13.2).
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
/// its name and its ends alone, since a body's result is given per output
/// arc by name; `detail: {params}`; and no `hints`.
///
/// `net` is the net `topology` was taken from. A subnet place of it
/// (PROTOCOL.md §12.7) is written with its subnet's template as its
/// `type_name` (or `""`) and its ports as the subnet's own topology has
/// them, read from the subnet; the places the net has for those ports are
/// not listed on their own, and an arc on one names the subnet place and
/// the port. Every net marks its own ports `port: true`, the loaded net
/// and a net a token carries as well as a subnet (§5.1, since 2026-11-23;
/// until then only a subnet's did, and `subnet` said which). An input arc
/// carries the ports it says it reaches as `reaches`.
///
/// The net's own groups are `groups`, in declared order, and each place,
/// subnet place and transition in one carries its `group`, each written
/// only when set (§5.1). A port listed in a subnet place's `ports` carries
/// none: its group is the subnet's, shown in the subnet's own topology.
/// Every net's topology is written from its own core topology, so an inner
/// net shows its own groups and none of the net around it.
pub(crate) fn topology(net: &Net, topology: &Topology, names: &Names) -> protocol::Topology {
    let place = |p: &petritype::TopologyPlace, port: bool| protocol::Place {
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
    };
    protocol::Topology {
        places: topology
            .places
            .iter()
            .filter(|p| p.port_of.is_none())
            .map(|p| match net.subnet(p.id).filter(|_| p.subnet) {
                None => place(p, p.port),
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
                                ..place(port, false)
                            })
                            .collect(),
                    ),
                    keys: Vec::new(),
                    style: None,
                    ..place(p, false)
                },
            })
            .collect(),
        transitions: topology
            .transitions
            .iter()
            .map(|t| protocol::Transition {
                name: t.name.clone(),
                detail: protocol::TransitionDetail {
                    params: t.params.iter().map(|p| (*p).to_owned()).collect(),
                },
                auto_concurrency: t.auto_concurrency,
                per_thread: t.per_thread,
                priority: protocol::Priority::of(&t.priority),
                inline: t.inline,
                real_time_limit: t.real_time_limit.as_secs_f64(),
                group: t.group.clone(),
                guard: t.guard.as_ref().map(protocol::Guard::of),
                reads_external_state: t
                    .reads_external_state
                    .as_ref()
                    .map(protocol::ExternalState::of),
            })
            .collect(),
        // In the core's order, which a reader may rely on (PROTOCOL.md §5.1):
        // a transition's consuming arcs in the order `consumed` names their tokens.
        arcs: topology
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
                } => input_arc(
                    name,
                    *place,
                    *transition,
                    *kind,
                    filter.as_ref(),
                    reaches,
                    names,
                ),
                ArcInfo::Output {
                    name,
                    transition,
                    place,
                } => Some(protocol::TopologyArc {
                    name: name.clone(),
                    place: names.split(*place).0,
                    port: names.split(*place).1,
                    transition: names.transition(*transition),
                    direction: protocol::Direction::Out,
                    does: None,
                    count: None,
                    at_least: None,
                    filter: None,
                    reaches: Vec::new(),
                }),
                // A kind of arc this runner does not know yet: left out, as
                // a reader of the protocol would skip it.
                _ => None,
            })
            .collect(),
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
        V::Text(text) => Some(Value::String(text.clone())),
        _ => None,
    }
}

/// A `press`'s `value` as the core's (PROTOCOL.md §6): absent (or `null`)
/// is no value, a boolean, a number or a string is itself, and the core
/// checks it against the control's kind. An array or an object can be no
/// control's value.
pub(crate) fn press_value(value: Option<&Value>) -> Result<petritype::control::Value, String> {
    use petritype::control::Value as V;
    Ok(match value {
        None => V::None,
        Some(Value::Bool(on)) => V::Bool(*on),
        Some(Value::Number(n)) => V::Number(n.as_f64().ok_or("the value is not a number")?),
        Some(Value::String(text)) => V::Text(text.clone()),
        Some(_) => return Err("a control's value is a boolean, a number or a string".to_owned()),
    })
}

/// An input arc as its definition declares it (PROTOCOL.md §5.1): its
/// name, what it does, its count, `at_least` exactly for a count of
/// `"all"`, its filter as declared (§13.5) with its places by name, and the
/// ports it reaches. `None` for an arc that does what this runner does not
/// know, which is left out, as a reader of the protocol would skip it.
fn input_arc(
    name: &str,
    place: PlaceId,
    transition: TransitionId,
    kind: petritype::ArcKind,
    filter: Option<&Filter>,
    reaches: &[String],
    names: &Names,
) -> Option<protocol::TopologyArc> {
    use petritype::{Count, Does};
    let does = match kind.does {
        Does::Take => protocol::Does::Take,
        Does::Read => protocol::Does::Read,
        Does::Inhibit => protocol::Does::Inhibit,
        _ => return None,
    };
    let (count, at_least) = match kind.count {
        Count::Number(count) => (protocol::Count::Number(count), None),
        Count::All { at_least } => (protocol::Count::All, Some(at_least)),
    };
    let (place, port) = names.split(place);
    Some(protocol::TopologyArc {
        name: name.to_owned(),
        place,
        port,
        transition: names.transition(transition),
        direction: protocol::Direction::In,
        does: Some(does),
        count: Some(count),
        at_least,
        filter: filter.map(filter_to_wire),
        reaches: reaches.to_vec(),
    })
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
    held: Holders<'_>,
) -> Vec<protocol::Token> {
    net.tokens(place)
        .skip(offset)
        .take(limit)
        .map(|(token, _)| entry(net, path, place, place_name, token, held))
        .collect()
}

/// One token entry (PROTOCOL.md §5.3): its id, label, fill, keys, nets,
/// and the firings that hold it, as `held` reads them.
pub(crate) fn entry(
    net: &Net,
    path: &[PathStep],
    place: PlaceId,
    place_name: &str,
    token: TokenId,
    held: Holders<'_>,
) -> protocol::Token {
    protocol::Token {
        id: token.to_string(),
        label: label(net, place, token),
        fill: fill(net, place, token),
        keys: keys(net, place, token),
        nets: nets(net, path, place, place_name, token),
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
) -> Option<protocol::Token> {
    let taken = net.taken_token(place, token)?;
    Some(protocol::Token {
        id: token.to_string(),
        label: cut(taken.debug()),
        fill: taken
            .style()
            .and_then(|style| style.fill)
            .map(|rgb| rgb.to_string()),
        keys: taken.keys().map(|keys| {
            protocol::Keys(
                keys.iter()
                    .map(|(name, value)| (name.to_owned(), value.clone()))
                    .collect(),
            )
        }),
        nets: inner_nets(path, place_name, token, taken.nested().unwrap_or_default()),
        held_by: Vec::new(),
    })
}

/// The `nets` of a token entry (PROTOCOL.md §12.2): each net the token
/// holds, in the token's order, with its nested id, its path as of now, its
/// template and how many tokens it holds ([`own_count`]). Empty for a token
/// of a place that is not nested.
pub(crate) fn nets(
    net: &Net,
    path: &[PathStep],
    place: PlaceId,
    place_name: &str,
    token: TokenId,
) -> Vec<protocol::InnerNet> {
    inner_nets(
        path,
        place_name,
        token,
        net.nested(place, token).unwrap_or_default(),
    )
}

/// The `nets` of a token entry, from the nets it carries.
fn inner_nets(
    path: &[PathStep],
    place_name: &str,
    token: TokenId,
    nets: Vec<(&str, &Net)>,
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
    /// declares: what it does, its count, its least exactly for a count of
    /// all, 0 included, and its filter; an output with its name and its
    /// ends alone, though its body returns a tuple.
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
                input("take", "Take", json!({"does": "take", "count": 1})),
                input(
                    "take_some",
                    "Take Some",
                    json!({"does": "take", "count": 1, "filter": some})
                ),
                input(
                    "reset",
                    "Reset",
                    json!({"does": "take", "count": "all", "at_least": 0})
                ),
                input(
                    "reset_one",
                    "Reset One",
                    json!({"does": "take", "count": "all", "at_least": 1})
                ),
                input("read", "Read", json!({"does": "read", "count": 1})),
                input(
                    "read_some",
                    "Read Some",
                    json!({"does": "read", "count": 1, "filter": some})
                ),
                input(
                    "survey",
                    "Survey",
                    json!({"does": "read", "count": "all", "at_least": 0})
                ),
                json!({"name": "out", "place": "Out", "transition": "All",
                       "direction": "out"}),
                json!({"name": "spare", "place": "Spare", "transition": "All",
                       "direction": "out"}),
            ]
        );
    }

    /// A weight is a `count` above 1, a least any number, a reset or a
    /// survey arc's filter is written as any arc's, and an inhibitor arc
    /// goes out with `"does": "inhibit"`, its count and its filter, and no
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
                TakeArc::new(p[0]).count(2).named("pair"),
                ReadArc::new(p[1]).filter(some()).count(3).named("three"),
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
                input("pair", "Take", json!({"does": "take", "count": 2})),
                input(
                    "three",
                    "Read",
                    json!({"does": "read", "count": 3, "filter": some})
                ),
                input(
                    "reset",
                    "Reset",
                    json!({"does": "take", "count": "all", "at_least": 4, "filter": some})
                ),
                input(
                    "survey",
                    "Survey",
                    json!({"does": "read", "count": "all", "at_least": 2})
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
            (plain.named("row"),),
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

    /// A body wired by name goes on the wire as a tuple's does: one output
    /// arc per field, named for it, in field order, with the place the field
    /// is wired to and nothing else; and each field's token lands there.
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
            SplitArcs { small, big },
            |n: Lent<u32>| Split {
                big: (*n > 9).then_some(*n),
                small: (*n <= 9).then_some(*n),
            },
        );
        let mut net = b.build().unwrap();
        let (arcs, _) = wire(&net);
        let out = |name: &str, place: &str| json!({"name": name, "place": place, "transition": "Split", "direction": "out"});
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
