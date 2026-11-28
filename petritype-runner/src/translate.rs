//! The core's ids and read API turned into the protocol's names and shapes,
//! and a request's filter turned into the core's.

use std::collections::HashMap;
use std::fmt;

use petritype::control::{ControlKind, Node};
use petritype::{
    Clause, EdgeInfo, Filter, Net, PlaceId, Stepping, TokenId, Topology, TransitionId,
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

/// A token's wire colour (PROTOCOL.md §5.3): `#rrggbb` when its place has
/// a style that gives it a colour, `None` otherwise, or for a token that is
/// gone.
pub(crate) fn color(net: &Net, place: PlaceId, token: TokenId) -> Option<String> {
    net.style(place, token)?.colour.map(|rgb| rgb.to_string())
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

    /// `produced` entries, labelled from the live net, each with its keys
    /// where its place declares some (PROTOCOL.md §7.1).
    pub(crate) fn produced(
        &self,
        net: &Net,
        tokens: &[(PlaceId, TokenId)],
    ) -> Vec<protocol::Produced> {
        tokens
            .iter()
            .map(|&(place, token)| protocol::Produced {
                place: self.place_name(place),
                id: token.to_string(),
                label: label(net, place, token),
                color: color(net, place, token),
                keys: keys(net, place, token),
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
/// its place declares keys, in declaration order; `None` for a place that
/// declares none, or a token that is gone.
pub(crate) fn keys(net: &Net, place: PlaceId, token: TokenId) -> Option<protocol::Keys> {
    net.keys(place, token)
        .filter(|keys| !keys.is_empty())
        .map(|keys| {
            protocol::Keys(
                keys.iter()
                    .map(|(name, value)| (name.to_owned(), value.clone()))
                    .collect(),
            )
        })
}

/// A filter of the core's, places by id, as the wire writes it, places by
/// name (§13.2): what a keyed edge carries in the topology (§13.5), a
/// `{key, param}` clause as declared, and a `{key, input}` clause with its
/// source named as an edge names its place, `{place, port?, key}`.
pub(crate) fn filter_to_wire(filter: &Filter, names: &Names) -> protocol::Filter {
    protocol::Filter {
        clauses: filter
            .clauses
            .iter()
            .filter_map(|clause| match clause {
                Clause::In { key, values } => Some(protocol::Clause::In {
                    key: key.clone(),
                    values: values.clone(),
                }),
                Clause::IsParam { key, param } => Some(protocol::Clause::IsParam {
                    key: key.clone(),
                    param: param.clone(),
                }),
                Clause::IsInput { key, input } => {
                    let (place, port) = names.split(input.place);
                    Some(protocol::Clause::IsInput {
                        key: key.clone(),
                        input: protocol::InputKey {
                            place,
                            port,
                            key: input.key.clone(),
                        },
                    })
                }
                // A kind of clause this runner does not know yet: left out,
                // as an unknown kind of edge is.
                _ => None,
            })
            .collect(),
        places: filter.places.as_ref().map(|places| {
            places
                .iter()
                .map(|&place| names.place_name(place))
                .collect()
        }),
        prefix: filter.prefix.clone(),
    }
}

/// Why a request's filter could not be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FilterError {
    /// Not a filter's shape (PROTOCOL.md §13.2): `invalid_params`.
    Shape(String),
    /// `places` names a place the net does not have: `unknown_place`.
    UnknownPlace(String),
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
            FilterError::UnknownPort { place, port } => {
                write!(f, "no subnet place {place:?} with a port {port:?}")
            }
        }
    }
}

/// A request's filter as the core's, for `net`: the shape read strictly
/// ([`protocol::Filter::parse`]) and each place name turned into the id of
/// that place of `net`.
pub(crate) fn filter(value: &Value, net: &Net) -> Result<Filter, FilterError> {
    let wire = protocol::Filter::parse(value).map_err(FilterError::Shape)?;
    filter_from_wire(&wire, net)
}

/// A wire filter's places, by name or by pair, turned into `net`'s ids. A
/// `{key, input}` clause has no meaning outside a firing, so a request's
/// filter that holds one is [`FilterError::Shape`] (§13.2), as
/// [`protocol::Filter::parse`] already says of one it reads.
pub(crate) fn filter_from_wire(wire: &protocol::Filter, net: &Net) -> Result<Filter, FilterError> {
    let places = wire
        .places
        .as_ref()
        .map(|names| place_ids(names, net))
        .transpose()?;
    let clauses = wire
        .clauses
        .iter()
        .map(|clause| match clause {
            protocol::Clause::In { key, values } => Ok(Clause::In {
                key: key.clone(),
                values: values.clone(),
            }),
            protocol::Clause::IsParam { key, param } => Ok(Clause::IsParam {
                key: key.clone(),
                param: param.clone(),
            }),
            protocol::Clause::IsInput { .. } => Err(FilterError::Shape(
                "a clause with \"input\" chooses by another input of a firing, so it has no \
                 meaning in a request"
                    .to_owned(),
            )),
            protocol::Clause::Other(_) => Err(FilterError::Shape(
                "a clause is {\"key\", \"values\"} or {\"key\", \"param\"}".to_owned(),
            )),
        })
        .collect::<Result<_, _>>()?;
    Ok(Filter {
        clauses,
        places,
        prefix: wire.prefix.clone(),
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
/// when true and `stepping` for every place that holds nets, the default
/// rule included (§12.3), edges with a direction, `kind` on inputs,
/// `slot` only for a transition with more than one output that returns
/// them by position, `detail: {params, detachable}`, and no `hints`.
///
/// A routed or distributing body has no slots to speak of: its outputs find
/// their places by type or by name, and the declared order is the author's
/// only. Python petritype writes `slot` from a return edge's `return_index`,
/// which an output distribution function's edges do not have, so the two
/// runtimes draw `transit`'s `Arrive` alike.
///
/// `net` is the net `topology` was taken from. A subnet place of it
/// (PROTOCOL.md §12.7) is written with its subnet's template as its
/// `type_name` (or `""`) and its ports as the subnet's own topology has
/// them, read from the subnet; the places the net has for those ports are
/// not listed on their own, and an edge on one names the subnet place and
/// the port. Every net marks its own ports `port: true`, the loaded net
/// and a net a token carries as well as a subnet (§5.1, since 2026-11-23;
/// until then only a subnet's did, and `subnet` said which). An input edge
/// carries the ports it says it reaches as `reaches`.
///
/// The net's own groups are `groups`, in declared order, and each place,
/// subnet place and transition in one carries its `group`, each written
/// only when set (§5.1). A port listed in a subnet place's `ports` carries
/// none: its group is the subnet's, shown in the subnet's own topology.
/// Every net's topology is written from its own core topology, so an inner
/// net shows its own groups and none of the net around it.
pub(crate) fn topology(net: &Net, topology: &Topology, names: &Names) -> protocol::Topology {
    let slotted: HashMap<TransitionId, bool> = topology
        .transitions
        .iter()
        .map(|t| (t.id, t.positional && t.outputs.len() > 1))
        .collect();
    let place = |p: &petritype::TopologyPlace, port: bool| protocol::Place {
        name: p.name.clone(),
        type_name: p.type_name.to_owned(),
        serializable: Some(p.serializable),
        nested: p.nested,
        subnet: false,
        ports: None,
        port,
        stepping: p.stepping.and_then(stepping),
        key_names: p.key_names.iter().map(|name| (*name).to_owned()).collect(),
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
                    key_names: Vec::new(),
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
                    detachable: t.detachable,
                },
                group: t.group.clone(),
            })
            .collect(),
        // In the core's order, which a reader may rely on (PROTOCOL.md §5.1):
        // a transition's consuming edges in the order `consumed` names their tokens.
        edges: topology
            .edges
            .iter()
            .filter_map(|edge| match edge {
                EdgeInfo::Input {
                    place,
                    transition,
                    kind,
                    filter,
                    reaches,
                    ..
                } => Some(protocol::Edge {
                    place: names.split(*place).0,
                    port: names.split(*place).1,
                    transition: names.transition(*transition),
                    direction: protocol::Direction::In,
                    kind: edge_kind(*kind),
                    // A keyed edge's filter as declared (§13.5), its places
                    // by name.
                    filter: filter.as_ref().map(|filter| filter_to_wire(filter, names)),
                    reaches: reaches.clone(),
                    slot: None,
                }),
                EdgeInfo::Output {
                    transition,
                    place,
                    slot,
                } => Some(protocol::Edge {
                    place: names.split(*place).0,
                    port: names.split(*place).1,
                    transition: names.transition(*transition),
                    direction: protocol::Direction::Out,
                    kind: None,
                    filter: None,
                    reaches: Vec::new(),
                    slot: slotted
                        .get(transition)
                        .copied()
                        .unwrap_or(false)
                        .then_some(*slot),
                }),
                // A kind of edge this runner does not know yet: left out, as
                // a reader of the protocol would skip it.
                _ => None,
            })
            .collect(),
        groups: topology.groups.clone(),
        // From the net, not its topology: see `controls`.
        controls: Vec::new(),
        // The definition's declaration: a net is closed unless it shows
        // this, and then takes tokens from outside only at its ports
        // (§5.1).
        open: net.is_open(),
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

/// The wire's name for an input edge's kind, or `None` for a kind this
/// runner does not know, which goes out without `kind` and is drawn as a
/// plain edge (PROTOCOL.md §5.1).
fn edge_kind(kind: petritype::EdgeKind) -> Option<protocol::EdgeKind> {
    match kind {
        petritype::EdgeKind::Take => Some(protocol::EdgeKind::Take),
        petritype::EdgeKind::TakeAll => Some(protocol::EdgeKind::TakeAll),
        petritype::EdgeKind::Snapshot => Some(protocol::EdgeKind::Snapshot),
        petritype::EdgeKind::Mutate => Some(protocol::EdgeKind::Mutate),
        petritype::EdgeKind::TakeWhere => Some(protocol::EdgeKind::TakeWhere),
        petritype::EdgeKind::MutateWhere => Some(protocol::EdgeKind::MutateWhere),
        petritype::EdgeKind::Drain => Some(protocol::EdgeKind::Drain),
        petritype::EdgeKind::Survey => Some(protocol::EdgeKind::Survey),
        petritype::EdgeKind::Read => Some(protocol::EdgeKind::Read),
        petritype::EdgeKind::ReadWhere => Some(protocol::EdgeKind::ReadWhere),
        petritype::EdgeKind::ReadAll => Some(protocol::EdgeKind::ReadAll),
        _ => None,
    }
}

/// Up to `limit` tokens of `place` from `offset`, oldest first, as wire
/// tokens, each with its keys and the nets it holds. `path` is the path of
/// `net` itself (empty for the loaded net), which the paths in `nets`
/// extend; `place_name` is the place's.
pub(crate) fn tokens(
    net: &Net,
    path: &[PathStep],
    place: PlaceId,
    place_name: &str,
    offset: usize,
    limit: usize,
) -> Vec<protocol::Token> {
    net.tokens(place)
        .skip(offset)
        .take(limit)
        .map(|(token, _)| entry(net, path, place, place_name, token))
        .collect()
}

/// One token entry (PROTOCOL.md §5.3): its id, label, colour, keys and
/// nets.
pub(crate) fn entry(
    net: &Net,
    path: &[PathStep],
    place: PlaceId,
    place_name: &str,
    token: TokenId,
) -> protocol::Token {
    protocol::Token {
        id: token.to_string(),
        label: label(net, place, token),
        color: color(net, place, token),
        keys: keys(net, place, token),
        nets: nets(net, path, place, place_name, token),
    }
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
    net.nested(place, token)
        .unwrap_or_default()
        .into_iter()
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

    /// A body bound by name returns its outputs in field order, which the
    /// core reports as positional and the wire carries as `slot`, as for a
    /// tuple (DESIGN §4.5): nothing here knows the struct was there.
    #[test]
    fn a_named_return_writes_its_slots_in_field_order() {
        #[derive(petritype::Outputs)]
        struct Split {
            big: Option<u32>,
            small: Option<u32>,
        }

        let mut b = petritype::NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let big = b.place::<u32>("Big");
        let small = b.place::<u32>("Small");
        b.transition(
            "Split",
            (petritype::TakeEdge(inbox),),
            SplitEdges { small, big },
            |n: u32| Split {
                big: (n > 9).then_some(n),
                small: (n <= 9).then_some(n),
            },
        );
        let net = b.build().unwrap();
        let core = net.topology();
        let wire = topology(&net, &core, &Names::new(&core));
        let slots: Vec<(&str, Option<usize>)> = wire
            .edges
            .iter()
            .filter(|edge| edge.direction == protocol::Direction::Out)
            .map(|edge| (edge.place.as_str(), edge.slot))
            .collect();
        assert_eq!(slots, [("Big", Some(0)), ("Small", Some(1))]);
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
