//! A net's shape keyed by names: its places, transitions, arcs, groups
//! and controls.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Filter, Guard};

/// The net's shape keyed by names (PROTOCOL.md §5.1). No `hints`: nothing in
/// the core produces positions.
///
/// Read, it refuses a topology that leaves out a field the protocol always
/// sends, naming the field (since 2026-12-07): its `tie_break`; a
/// transition's `inline`, `real_time_limit`, `auto_concurrency`,
/// `per_thread` and `priority`; a place's `serializable`, but on a subnet
/// place, and `stepping` on a place that holds nets; a subnet place's
/// `ports`; an input arc's `does` and `count`, and its `at_least` where its
/// count is `"all"`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Topology {
    /// Every place, in id order.
    #[serde(deserialize_with = "places_in_full")]
    pub places: Vec<Place>,
    /// Every transition, in declaration order.
    pub transitions: Vec<Transition>,
    /// Every arc, transition by transition, inputs then outputs.
    #[serde(deserialize_with = "arcs_in_full")]
    pub arcs: Vec<TopologyArc>,
    /// The net's own groups, in declared order (§5.1); written only when
    /// there are some. An inner net's topology carries its own groups and
    /// none of the net around it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<String>,
    /// The controls the net declares, in declaration order (§5.1); written
    /// only when there are some.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub controls: Vec<Control>,
    /// Whether the net's definition declares it exposed (§5.1, since
    /// 2026-11-23): `exposed: true`, written only then. A net without `exposed`
    /// is encapsulated: from outside it, tokens are written only at the places it
    /// shows as `port`, and an `inject` anywhere else is `encapsulated_net`, so a
    /// net that shows no port takes nothing from outside, and nor does any
    /// net inside it, at a port or not. (Until 2026-11-28 in this runner, a
    /// net that showed no port was exposed too, and an encapsulated net shielded
    /// nothing inside it.)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exposed: bool,
    /// How the net breaks ties among the transitions it would offer a
    /// selector (§5.1, since 2026-12-07): always written, and a topology
    /// that leaves it out is refused. Fixed when the net is built. A net
    /// inside a net carries its own.
    pub tie_break: TieBreak,
    /// The name of the net's selector (§5.1, since 2026-12-07); written only
    /// for a net with one, which then does not use its tie-break.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selector: Option<String>,
}

/// A [`Topology`]'s `tie_break` (§5.1): how a net with no selector breaks a
/// tie among the transitions it would offer one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TieBreak {
    /// The transition declared first.
    #[default]
    FirstDeclared,
    /// The transition declared last.
    LastDeclared,
    /// The first declared after the one the tie-break chose last.
    RoundRobin,
}

impl TieBreak {
    /// The wire form of a net's tie-break.
    pub fn of(tie_break: petritype::TieBreak) -> TieBreak {
        match tie_break {
            petritype::TieBreak::LastDeclared => TieBreak::LastDeclared,
            petritype::TieBreak::RoundRobin => TieBreak::RoundRobin,
            // `FirstDeclared`, and a tie-break a later core adds, which a
            // reader of this version knows by no other name.
            _ => TieBreak::FirstDeclared,
        }
    }
}

/// A control in [`Topology`]: a widget a viewer renders, which `press`
/// names (§5.1, §6).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Control {
    /// Unique within the net; what `press` names.
    pub name: String,
    /// What the viewer shows.
    pub label: String,
    /// `"button"`, `"toggle"`, `"slider"`, `"select"` or `"text"`: the
    /// widget, and the value a press carries.
    pub kind: String,
    /// The place or transition the control acts on, by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    /// `"inject"`, `"fire"` or `"switch"`: what a press does, for the
    /// viewer's lighting rule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    /// The kind's settings; omitted when it has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<ControlConfig>,
}

/// A [`Control`]'s `config`: what its kind needs, each field written only
/// when it has one.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ControlConfig {
    /// The initial value, for the kinds that have one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    /// A select's choices.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<String>>,
    /// A slider's smallest value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<f64>,
    /// A slider's largest value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop: Option<f64>,
    /// A slider's increment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<f64>,
    /// A text box's hint while empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
}

impl ControlConfig {
    /// Whether nothing is set, in which case a control has no `config`.
    pub fn is_empty(&self) -> bool {
        *self == ControlConfig::default()
    }
}

/// A place in [`Topology`].
///
/// A subnet place (PROTOCOL.md §12.7) is `{name, type_name, subnet: true,
/// ports, stepping, group?}`: its `type_name` the template that built its
/// subnet, or `""`, and `ports` its subnet's port places in the subnet's
/// declaration order, each as the subnet's own topology has it but without
/// `port` and `group`. It is not serializable, holding no tokens of its
/// own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    /// Unique within the net.
    pub name: String,
    /// The Rust type name of its tokens, for display; for a subnet place,
    /// its subnet's template, or `""`.
    pub type_name: String,
    /// Whether its tokens have a JSON form. Not written for a subnet place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub serializable: Option<bool>,
    /// Whether its tokens may hold nets of their own (§12.2); written only
    /// when true.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub nested: bool,
    /// Whether it is a subnet place (§12.7); written only when true.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub subnet: bool,
    /// A subnet place's ports (§12.7); written for a subnet place alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ports: Option<Vec<Place>>,
    /// Whether the place is one of the net's ports, where it takes tokens
    /// from outside (§5.1, §12.7), in the net's own topology, whichever net
    /// it is: the loaded net, a net a token carries or a subnet (since
    /// 2026-11-23; until then only a subnet's topology showed it). Written
    /// only when true, so never on a port listed in a subnet place's
    /// `ports`, a list that holds ports alone.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub port: bool,
    /// The rule by which deep stepping fires the nets the place holds
    /// (§5.1, §12.3): written exactly for a place that holds nets, the
    /// default rule included.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stepping: Option<Stepping>,
    /// The keys the place derives from its tokens, each with its kind, in
    /// declaration order (§13.1); written only when there are some.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<Key>,
    /// How the place itself is drawn (§5.1); written only when it has a
    /// style.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<PlaceStyle>,
    /// The name of the group the place is in, one of [`Topology::groups`]
    /// (§5.1); written only for a place in a group, and never for a port
    /// listed in its subnet place's `ports`, whose group is the subnet's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

impl Place {
    /// The first field the protocol always sends for a place like this one
    /// that it lacks, the ports' included (§5.1, §12.7): `serializable` on
    /// any place but a subnet place, `stepping` on one that holds nets, and
    /// `ports` on a subnet place.
    fn lacks(&self) -> Option<String> {
        let missing = |field: &str| {
            Some(format!(
                "missing field `{field}` on place {:?}, which the protocol always sends there",
                self.name
            ))
        };
        if self.subnet && self.ports.is_none() {
            return missing("ports");
        }
        if !self.subnet && self.serializable.is_none() {
            return missing("serializable");
        }
        if (self.subnet || self.nested) && self.stepping.is_none() {
            return missing("stepping");
        }
        self.ports.iter().flatten().find_map(Place::lacks)
    }
}

/// [`Topology::places`] read, refused where a place lacks a field the
/// protocol always sends for it ([`Place::lacks`]).
fn places_in_full<'de, D: serde::Deserializer<'de>>(reader: D) -> Result<Vec<Place>, D::Error> {
    let places = Vec::<Place>::deserialize(reader)?;
    match places.iter().find_map(Place::lacks) {
        Some(why) => Err(serde::de::Error::custom(why)),
        None => Ok(places),
    }
}

/// A key a [`Place`] declares: `{"name": "table", "kind": "whole"}`, with
/// `"optional": true` for a key a token may lack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Key {
    /// Unique among the place's keys.
    pub name: String,
    /// What kind of value it is.
    pub kind: KeyKind,
    /// Whether a token may lack it; written only when true.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
}

/// What kind of value a [`Key`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyKind {
    /// `"string"`.
    String,
    /// `"whole"`: a whole number.
    Whole,
    /// `"boolean"`: true or false.
    Boolean,
    /// `"real"`: a number with a fraction, compared by order only.
    Real,
}

/// A [`Place`]'s `stepping` (PROTOCOL.md §12.3): when the nets in the place
/// fire, measured against the net around them, by the protocol's four
/// names. The core's rule is `petritype::Stepping`, and the runner writes it
/// as this.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stepping {
    /// `"inner_first"`, the default: the nets fire until they are at rest
    /// before the net around them fires.
    InnerFirst,
    /// `"take_turns"`: the net around them and each net here fire in turn.
    TakeTurns,
    /// `"outer_first"`: the nets fire only when the net around them and its
    /// turn-takers have nothing to fire.
    OuterFirst,
    /// `"passive"`: deep stepping never enters the place; the program or a
    /// body steps its nets.
    Passive,
}

/// A [`Place`]'s `style`: `{"fill": "token"}`, a rule the viewer
/// evaluates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaceStyle {
    /// How the place is filled.
    pub fill: Fill,
}

/// How a [`PlaceStyle`] fills its place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fill {
    /// With the fill of the one token it holds, while it holds exactly
    /// one that has a fill.
    Token,
}

/// A transition in [`Topology`]. Its `auto_concurrency`, `per_thread`,
/// `priority`, `inline` and `real_time_limit` are always written, and a
/// topology that leaves one out is refused, naming it (since 2026-12-07).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Transition {
    /// Unique within the net.
    pub name: String,
    /// Rust's introspection: the parameter type names. Optional in the
    /// contract, a free object no reader depends on, so one left out, or
    /// another runtime's, reads as empty (since 2026-12-07; until then
    /// required).
    #[serde(default)]
    pub detail: TransitionDetail,
    /// The most of its firings that may be in flight at once, at least 1
    /// (§5.1, since 2026-12-07).
    pub auto_concurrency: u32,
    /// How many of its bodies share one of a run's threads, at least 1
    /// (§5.1, since 2026-12-07).
    pub per_thread: u32,
    /// Its priority (§5.1, since 2026-12-07): a number, 0 for one that
    /// declares none, or its priority function's name.
    pub priority: Priority,
    /// Whether its body runs on the thread that runs its firing rather
    /// than on one of its own (§5.1, since 2026-12-06).
    pub inline: bool,
    /// The seconds of real time one of its firings may take, its own or its
    /// net's (§5.1, §6.3, since 2026-12-06).
    pub real_time_limit: f64,
    /// The name of the group the transition is in, one of
    /// [`Topology::groups`] (§5.1); written only for a transition in a
    /// group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// The transition's guard (§5.1, §13.5); written only for a
    /// transition with one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guard: Option<Guard>,
    /// What one of its functions reads that the net does not hold (§5.1);
    /// written only for a transition that declares it, `{}` for the
    /// declaration alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reads_external_state: Option<ExternalState>,
}

/// A [`Transition`]'s `reads_external_state` (§5.1): its declaration that
/// its guard, a filter or its priority reads something the net does not
/// hold, a clock for one. Each part is written only when stated, so the
/// declaration alone is `{}`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ExternalState {
    /// How many seconds an answer holds before a run waiting with nothing
    /// to do asks again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recheck_every: Option<f64>,
    /// What is read, in a few words, for a drawing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub what: Option<String>,
}

impl ExternalState {
    /// The wire form of a transition's declaration as the net keeps it.
    pub fn of(external: &petritype::ExternalState) -> ExternalState {
        ExternalState {
            recheck_every: external
                .recheck_every
                .as_ref()
                .map(std::time::Duration::as_secs_f64),
            what: external.what.clone(),
        }
    }
}

/// A [`Transition`]'s `priority` (§5.1): a number, or the name of its
/// priority function as a string.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Priority {
    /// A number, the priority of every binding.
    Number(f64),
    /// The name of a designer's priority function.
    Function(String),
}

impl Default for Priority {
    fn default() -> Priority {
        Priority::Number(0.0)
    }
}

impl Priority {
    /// The wire form of a transition's priority as the net keeps it.
    pub fn of(info: &petritype::PriorityInfo) -> Priority {
        match info.function() {
            Some(function) => Priority::Function(function.name().to_owned()),
            None => Priority::Number(info.number().unwrap_or(0.0)),
        }
    }
}

/// The Rust runtime's `detail` object. A key it does not name, such as
/// the `detachable` an earlier runner wrote or a Python runner's
/// `signature`, is passed over.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransitionDetail {
    /// The type names of the transition's `Param<T>` inputs; none when
    /// left out (since 2026-12-07; until then required).
    #[serde(default)]
    pub params: Vec<String>,
}

/// An arc in [`Topology`], with the fields its definition declares. An
/// input arc is `{name, place, port?, transition, direction: "in", does,
/// count, at_least?, filter?, reaches?}`, an output arc `{name, place,
/// port?, transition, direction: "out"}`: a body gives its result per
/// output arc, by name.
///
/// An arc on a port place of one of the net's subnet places names the
/// subnet place as `place` and the port as `port` (§12.7). A reader keys an
/// arc by its transition, its direction and its name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TopologyArc {
    /// Unique among its transition's arcs of the same direction.
    pub name: String,
    /// The place end, or the subnet place of a port.
    pub place: String,
    /// The port of the subnet place `place`, for an arc on a port place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<String>,
    /// The transition end.
    pub transition: String,
    /// `"in"` (place to transition) or `"out"`.
    pub direction: Direction,
    /// What an input arc does with its tokens; written for every input
    /// arc.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub does: Option<Does>,
    /// How many tokens an input arc takes or reads, or, for an inhibitor
    /// arc, how many hold its transition back; written for every input arc.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<Count>,
    /// How many tokens must be present for an input arc of every token,
    /// 0 included; written exactly when `count` is `"all"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_least: Option<u32>,
    /// The filter an input arc chooses its tokens with, as declared
    /// (§13.5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<Filter>,
    /// The ports of its tokens' nets an input arc says its body reaches,
    /// as declared (§5.1); written only when there are some.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reaches: Vec<String>,
}

impl TopologyArc {
    /// The first field the protocol always sends for an arc like this one
    /// that it lacks (§5.1): an input arc's `does` and `count`, and its
    /// `at_least` where its count is `"all"`.
    fn lacks(&self) -> Option<String> {
        let missing = |field: &str| {
            Some(format!(
                "missing field `{field}` on input arc {:?} of transition {:?}, which the \
                 protocol always sends there",
                self.name, self.transition
            ))
        };
        if self.direction != Direction::In {
            return None;
        }
        match (&self.does, self.count, self.at_least) {
            (None, ..) => missing("does"),
            (_, None, _) => missing("count"),
            (_, Some(Count::All), None) => missing("at_least"),
            _ => None,
        }
    }
}

/// [`Topology::arcs`] read, refused where an arc lacks a field the protocol
/// always sends for it ([`TopologyArc::lacks`]).
fn arcs_in_full<'de, D: serde::Deserializer<'de>>(reader: D) -> Result<Vec<TopologyArc>, D::Error> {
    let arcs = Vec::<TopologyArc>::deserialize(reader)?;
    match arcs.iter().find_map(TopologyArc::lacks) {
        Some(why) => Err(serde::de::Error::custom(why)),
        None => Ok(arcs),
    }
}

/// Which way an [`TopologyArc`] points.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    /// Place to transition.
    In,
    /// Transition to place.
    Out,
}

/// What an input [`TopologyArc`] does with its tokens.
///
/// Read tolerantly: a word this version does not know is kept as
/// [`Other`](Does::Other), as written, and the rest of the topology is
/// read; a reader draws such an arc as a plain arc (PROTOCOL.md §5.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Does {
    /// Takes its tokens out of the place.
    Take,
    /// Lends its tokens where they lie, to look at.
    Read,
    /// Hands the body nothing, and enables its transition only while its
    /// place holds fewer than its `count` of tokens its filter accepts.
    Inhibit,
    /// A word this version does not know, written back unchanged.
    #[serde(untagged)]
    Other(String),
}

/// How many tokens an input [`TopologyArc`] takes or reads: a number, or
/// `"all"`, every token the place holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Count {
    /// A number of tokens, the arc weight.
    Number(u32),
    /// `"all"`: every token, of which the arc's `at_least` must be present.
    All,
}

impl Serialize for Count {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Count::Number(count) => serializer.serialize_u32(*count),
            Count::All => serializer.serialize_str("all"),
        }
    }
}

impl<'de> Deserialize<'de> for Count {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Count, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Written {
            Number(u32),
            Word(String),
        }
        match Written::deserialize(deserializer)? {
            Written::Number(count) => Ok(Count::Number(count)),
            Written::Word(word) if word == "all" => Ok(Count::All),
            Written::Word(word) => Err(serde::de::Error::custom(format!(
                "a count is a number or \"all\", not {word:?}"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    use crate::protocol::to_value;

    #[test]
    fn a_place_style_and_the_controls_have_the_wire_shape() {
        let place = Place {
            name: "Light".into(),
            type_name: "Colour".into(),
            serializable: Some(true),
            nested: false,
            subnet: false,
            ports: None,
            port: false,
            stepping: None,
            keys: Vec::new(),
            style: Some(PlaceStyle { fill: Fill::Token }),
            group: None,
        };
        assert_eq!(
            to_value(&place),
            json!({"name": "Light", "type_name": "Colour", "serializable": true,
                   "style": {"fill": "token"}})
        );
        let change = Control {
            name: "change".into(),
            label: "Change".into(),
            kind: "button".into(),
            node: None,
            action: None,
            config: None,
        };
        assert_eq!(
            to_value(&change),
            json!({"name": "change", "label": "Change", "kind": "button"}),
            "node, action and config only when there are some"
        );
        let car = Control {
            node: Some("Waiting".into()),
            action: Some("inject".into()),
            kind: "text".into(),
            config: Some(ControlConfig {
                placeholder: Some("name".into()),
                ..ControlConfig::default()
            }),
            ..change.clone()
        };
        assert_eq!(
            to_value(&car),
            json!({"name": "change", "label": "Change", "kind": "text", "node": "Waiting",
                   "action": "inject", "config": {"placeholder": "name"}})
        );
        let topology = Topology {
            places: vec![place],
            transitions: Vec::new(),
            arcs: Vec::new(),
            groups: Vec::new(),
            controls: Vec::new(),
            exposed: false,
            tie_break: TieBreak::FirstDeclared,
            selector: None,
        };
        assert!(
            to_value(&topology).get("controls").is_none(),
            "a net without controls writes none"
        );
        let back: Topology = serde_json::from_value(to_value(Topology {
            controls: vec![car.clone()],
            ..topology
        }))
        .unwrap();
        assert_eq!(back.controls, [car]);
        assert!(ControlConfig::default().is_empty());
    }

    /// A transition's `detail` holds its parameters' type names alone, and
    /// a topology an earlier runner wrote, whose `detail` also said
    /// `detachable`, is still read.
    #[test]
    fn a_detail_holds_the_params_and_an_earlier_detachable_is_passed_over() {
        let weigh = Transition {
            name: "Weigh".into(),
            detail: TransitionDetail {
                params: vec!["f64".into()],
            },
            auto_concurrency: 1,
            per_thread: 1,
            priority: Priority::Number(0.0),
            inline: false,
            real_time_limit: 300.0,
            group: None,
            guard: None,
            reads_external_state: None,
        };
        assert_eq!(
            to_value(&weigh),
            json!({"name": "Weigh", "detail": {"params": ["f64"]}, "auto_concurrency": 1,
                   "per_thread": 1, "priority": 0.0, "inline": false, "real_time_limit": 300.0})
        );
        for detachable in [true, false] {
            let earlier = json!({"name": "Weigh", "detail": {"params": ["f64"], "detachable": detachable},
                                 "auto_concurrency": 1, "per_thread": 1, "priority": 0.0,
                                 "inline": false, "real_time_limit": 300.0});
            let read: Transition = serde_json::from_value(earlier).unwrap();
            assert_eq!(read, weigh, "detachable {detachable} is passed over");
        }
    }

    /// A transition that declares it reads external state says so: nothing
    /// for one that declares none, `{}` for the declaration alone, and
    /// `recheck_every` in seconds and `what` each when stated. Each shape
    /// reads back as it was written.
    #[test]
    fn reads_external_state_is_written_only_when_declared_with_each_part_when_stated() {
        let tick = Transition {
            name: "Tick".into(),
            detail: TransitionDetail { params: Vec::new() },
            auto_concurrency: 1,
            per_thread: 1,
            priority: Priority::Number(0.0),
            inline: false,
            real_time_limit: 300.0,
            group: None,
            guard: None,
            reads_external_state: None,
        };
        let plain = json!({"name": "Tick", "detail": {"params": []}, "auto_concurrency": 1,
                           "per_thread": 1, "priority": 0.0, "inline": false,
                           "real_time_limit": 300.0});
        let with = |external: Value| {
            let mut value = plain.clone();
            value["reads_external_state"] = external;
            value
        };
        for (external, written) in [
            (None, plain.clone()),
            (Some(ExternalState::default()), with(json!({}))),
            (
                Some(ExternalState {
                    recheck_every: Some(1.5),
                    what: Some("the clock".into()),
                }),
                with(json!({"recheck_every": 1.5, "what": "the clock"})),
            ),
        ] {
            let marked = Transition {
                reads_external_state: external,
                ..tick.clone()
            };
            assert_eq!(to_value(&marked), written);
            let back: Transition = serde_json::from_value(written).unwrap();
            assert_eq!(back, marked);
        }
        let clock = petritype::ExternalState::new()
            .what("the clock")
            .recheck_every(std::time::Duration::from_millis(250));
        assert_eq!(
            ExternalState::of(&clock),
            ExternalState {
                recheck_every: Some(0.25),
                what: Some("the clock".into()),
            }
        );
        assert_eq!(
            ExternalState::of(&petritype::ExternalState::new()),
            ExternalState::default()
        );
    }

    /// Auto-concurrency is written on every transition, and a topology
    /// that leaves it out is refused, naming it (since 2026-12-07).
    #[test]
    fn auto_concurrency_is_always_written_and_refused_when_left_out() {
        let cook = Transition {
            name: "Cook".into(),
            detail: TransitionDetail { params: Vec::new() },
            auto_concurrency: 3,
            per_thread: 1,
            priority: Priority::Number(0.0),
            inline: false,
            real_time_limit: 300.0,
            group: None,
            guard: None,
            reads_external_state: None,
        };
        assert_eq!(to_value(&cook)["auto_concurrency"], json!(3));
        refused_without::<Transition>(to_value(&cook), "auto_concurrency");
    }

    /// `per_thread` is written on every transition, and a topology that
    /// leaves it out is refused, naming it (since 2026-12-07).
    #[test]
    fn per_thread_is_always_written_and_refused_when_left_out() {
        let fetch = Transition {
            name: "Fetch".into(),
            detail: TransitionDetail { params: Vec::new() },
            auto_concurrency: 20,
            per_thread: 10,
            priority: Priority::Number(0.0),
            inline: false,
            real_time_limit: 300.0,
            group: None,
            guard: None,
            reads_external_state: None,
        };
        let value = to_value(&fetch);
        assert_eq!(value["per_thread"], json!(10));
        let back: Transition = serde_json::from_value(value).unwrap();
        assert_eq!(back, fetch);
        refused_without::<Transition>(to_value(&fetch), "per_thread");
    }

    /// A net's tie-break is written on every topology, in snake case, and a
    /// topology that leaves it out is refused, naming it (since
    /// 2026-12-07); its selector's name only where it has one.
    #[test]
    fn the_tie_break_is_always_written_and_the_selector_only_where_there_is_one() {
        let plain = Topology {
            places: Vec::new(),
            transitions: Vec::new(),
            arcs: Vec::new(),
            groups: Vec::new(),
            controls: Vec::new(),
            exposed: false,
            tie_break: TieBreak::FirstDeclared,
            selector: None,
        };
        assert_eq!(
            to_value(&plain),
            json!({"places": [], "transitions": [], "arcs": [], "tie_break": "first_declared"})
        );
        for (tie_break, written) in [
            (TieBreak::LastDeclared, "last_declared"),
            (TieBreak::RoundRobin, "round_robin"),
        ] {
            let tied = Topology {
                tie_break,
                ..plain.clone()
            };
            assert_eq!(to_value(&tied)["tie_break"], json!(written));
            let back: Topology = serde_json::from_value(to_value(&tied)).unwrap();
            assert_eq!(back, tied);
        }
        let chosen = Topology {
            selector: Some("prefer_reject".into()),
            ..plain.clone()
        };
        let value = to_value(&chosen);
        assert_eq!(value["selector"], json!("prefer_reject"));
        assert_eq!(value["tie_break"], json!("first_declared"));
        let back: Topology = serde_json::from_value(value).unwrap();
        assert_eq!(back, chosen);
        refused_without::<Topology>(to_value(&plain), "tie_break");
        let unchosen: Topology = serde_json::from_value(to_value(&plain)).unwrap();
        assert_eq!(unchosen, plain, "a net without a selector leaves it out");
        assert_eq!(
            [
                petritype::TieBreak::FirstDeclared,
                petritype::TieBreak::LastDeclared,
                petritype::TieBreak::RoundRobin,
            ]
            .map(TieBreak::of),
            [
                TieBreak::FirstDeclared,
                TieBreak::LastDeclared,
                TieBreak::RoundRobin,
            ]
        );
    }

    /// A priority is written on every transition, a number or a function's
    /// name, and a topology that leaves it out is refused, naming it (since
    /// 2026-12-07).
    #[test]
    fn a_priority_is_always_written_as_a_number_or_a_name_and_refused_when_left_out() {
        let urgent = Transition {
            name: "Urgent".into(),
            detail: TransitionDetail { params: Vec::new() },
            auto_concurrency: 1,
            per_thread: 1,
            priority: Priority::Number(5.0),
            inline: false,
            real_time_limit: 300.0,
            group: None,
            guard: None,
            reads_external_state: None,
        };
        assert_eq!(to_value(&urgent)["priority"], json!(5.0));
        let ranked = Transition {
            priority: Priority::Function("urgency".into()),
            ..urgent.clone()
        };
        let value = to_value(&ranked);
        assert_eq!(value["priority"], json!("urgency"));
        let back: Transition = serde_json::from_value(value).unwrap();
        assert_eq!(back, ranked);
        refused_without::<Transition>(to_value(&urgent), "priority");
    }

    /// Reads `value` without `field`, which must be refused, naming it.
    fn refused_without<T: serde::de::DeserializeOwned + std::fmt::Debug>(
        mut value: Value,
        field: &str,
    ) {
        value
            .as_object_mut()
            .unwrap()
            .remove(field)
            .unwrap_or_else(|| panic!("{field} was written"));
        let refusal = serde_json::from_value::<T>(value).unwrap_err().to_string();
        assert!(
            refusal.contains(&format!("missing field `{field}`")),
            "{refusal}"
        );
    }

    /// `inline` and `real_time_limit`, which the protocol always sends, are
    /// refused when left out, naming each.
    #[test]
    fn a_transition_without_inline_or_its_real_time_limit_is_refused() {
        let plain = to_value(&Transition {
            name: "Plain".into(),
            detail: TransitionDetail { params: Vec::new() },
            auto_concurrency: 1,
            per_thread: 1,
            priority: Priority::Number(0.0),
            inline: true,
            real_time_limit: 300.0,
            group: None,
            guard: None,
            reads_external_state: None,
        });
        for field in ["inline", "real_time_limit"] {
            refused_without::<Transition>(plain.clone(), field);
        }
    }

    #[test]
    fn a_group_is_written_only_when_set() {
        let sorted = Place {
            name: "Sorted".into(),
            type_name: "String".into(),
            serializable: Some(true),
            nested: false,
            subnet: false,
            ports: None,
            port: false,
            stepping: None,
            keys: Vec::new(),
            style: None,
            group: Some("Sorting".into()),
        };
        let sort = Transition {
            name: "Sort".into(),
            detail: TransitionDetail { params: Vec::new() },
            auto_concurrency: 1,
            per_thread: 1,
            priority: Priority::Number(0.0),
            inline: true,
            real_time_limit: 0.05,
            group: Some("Sorting".into()),
            guard: None,
            reads_external_state: None,
        };
        let topology = Topology {
            places: vec![sorted.clone()],
            transitions: vec![sort.clone()],
            arcs: Vec::new(),
            groups: vec!["Sorting".into(), "Packing".into()],
            controls: Vec::new(),
            exposed: false,
            tie_break: TieBreak::FirstDeclared,
            selector: None,
        };
        let value = to_value(&topology);
        assert_eq!(
            value,
            json!({"places": [{"name": "Sorted", "type_name": "String", "serializable": true,
                               "group": "Sorting"}],
                   "transitions": [{"name": "Sort", "detail": {"params": []},
                                    "auto_concurrency": 1, "per_thread": 1, "priority": 0.0,
                                    "inline": true, "real_time_limit": 0.05, "group": "Sorting"}],
                   "arcs": [], "groups": ["Sorting", "Packing"],
                   "tie_break": "first_declared"})
        );
        let back: Topology = serde_json::from_value(value).unwrap();
        assert_eq!(back, topology);

        let plain = Topology {
            places: vec![Place {
                group: None,
                ..sorted
            }],
            transitions: vec![Transition {
                group: None,
                ..sort
            }],
            groups: Vec::new(),
            ..topology
        };
        let value = to_value(&plain);
        assert!(value.get("groups").is_none(), "a net with no groups");
        assert!(value["places"][0].get("group").is_none());
        assert!(value["transitions"][0].get("group").is_none());
        let back: Topology = serde_json::from_value(value).unwrap();
        assert_eq!(back, plain, "a reader takes a topology without them");
    }

    /// An arc's `reaches` is read and written back, and a field this
    /// version does not know is passed over while the rest is read. A
    /// reach on an arc that does not take is read as it stands (since
    /// 2026-12-05 the libraries refuse one when a net is built), and
    /// `"mutate"` and `"snapshot"`, which no arc says since then, are words
    /// this version does not know, kept and written back unchanged.
    #[test]
    fn an_arc_reads_its_reaches_and_passes_over_a_field_it_does_not_know() {
        let value = json!({"name": "field", "place": "Field", "transition": "Hand Over",
                           "direction": "in", "does": "mutate", "count": 1,
                           "reaches": ["Orders In"], "aim": {"at": 3}});
        let arc: TopologyArc = serde_json::from_value(value).unwrap();
        assert_eq!(arc.reaches, ["Orders In"]);
        assert_eq!(arc.does, Some(Does::Other("mutate".to_owned())));
        assert_eq!(
            to_value(&arc),
            json!({"name": "field", "place": "Field", "transition": "Hand Over",
                   "direction": "in", "does": "mutate", "count": 1,
                   "reaches": ["Orders In"]})
        );
        let read: TopologyArc = serde_json::from_value(json!({"name": "field",
            "place": "Field", "transition": "Look", "direction": "in",
            "does": "read", "count": 1, "reaches": ["Orders In"]}))
        .unwrap();
        assert_eq!(read.does, Some(Does::Read));
        assert_eq!(read.reaches, ["Orders In"], "a reach on a read is read");
        let value = json!({"name": "promotions", "place": "Promotions",
                           "transition": "Price Order", "direction": "in",
                           "does": "snapshot", "count": "all", "at_least": 0});
        let snapshot: TopologyArc = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(snapshot.does, Some(Does::Other("snapshot".to_owned())));
        assert_eq!(to_value(&snapshot), value, "written back unchanged");
        let plain: TopologyArc = serde_json::from_value(json!({"name": "field",
            "place": "Field", "transition": "Hand Over", "direction": "in",
            "does": "take", "count": 1}))
        .unwrap();
        assert!(plain.reaches.is_empty());
        assert!(
            to_value(&plain).get("reaches").is_none(),
            "written only when there are some"
        );
    }

    /// An arc of every token writes its least beside `"all"`, 0 included;
    /// what an arc does that this version does not know is kept as
    /// written; a count is a number or `"all"` and nothing else.
    #[test]
    fn a_count_is_a_number_or_all_with_its_least() {
        let reset: TopologyArc = serde_json::from_value(json!({"name": "cars",
            "place": "Waiting", "transition": "Go", "direction": "in", "does": "take",
            "count": "all", "at_least": 0}))
        .unwrap();
        assert_eq!((reset.count, reset.at_least), (Some(Count::All), Some(0)));
        assert_eq!(to_value(&reset)["count"], json!("all"));
        assert_eq!(to_value(&reset)["at_least"], json!(0));
        let glance: TopologyArc = serde_json::from_value(json!({"name": "book",
            "place": "Shelf", "transition": "Glance", "direction": "in", "does": "glance",
            "count": 2}))
        .unwrap();
        assert_eq!(glance.does, Some(Does::Other("glance".into())));
        assert_eq!(glance.count, Some(Count::Number(2)));
        assert_eq!(
            to_value(&glance)["does"],
            json!("glance"),
            "written back as it was"
        );
        for count in [json!("some"), json!(-1), json!(1.5), json!([1])] {
            let arc = json!({"name": "book", "place": "Shelf", "transition": "Glance",
                             "direction": "in", "does": "take", "count": count});
            assert!(
                serde_json::from_value::<TopologyArc>(arc).is_err(),
                "{count}"
            );
        }
    }

    /// A topology with `places` and `arcs` alone, its tie-break the
    /// default.
    fn shaped(places: Value, arcs: Value) -> Value {
        json!({"places": places, "transitions": [], "arcs": arcs, "tie_break": "first_declared"})
    }

    /// What reading `topology` was refused for.
    fn refusal(topology: Value) -> String {
        serde_json::from_value::<Topology>(topology)
            .unwrap_err()
            .to_string()
    }

    /// A topology whose input arc leaves out `does`, `count`, or, for a
    /// count of `"all"`, `at_least`, all of which the protocol always sends
    /// for such an arc, is refused, naming the field and the arc (since
    /// 2026-12-07). An output arc carries none of them.
    #[test]
    fn an_input_arc_without_what_the_protocol_always_sends_for_it_is_refused() {
        let place = json!([{"name": "Lot", "type_name": "Car", "serializable": true}]);
        let reset = json!({"name": "cars", "place": "Lot", "transition": "Go",
                           "direction": "in", "does": "take", "count": "all", "at_least": 0});
        let out = json!({"name": "gone", "place": "Lot", "transition": "Go", "direction": "out"});
        let whole: Topology =
            serde_json::from_value(shaped(place.clone(), json!([reset.clone(), out]))).unwrap();
        assert_eq!(whole.arcs.len(), 2, "an output arc needs none of them");
        for field in ["does", "count", "at_least"] {
            let mut arc = reset.clone();
            arc.as_object_mut().unwrap().remove(field);
            let refused = refusal(shaped(place.clone(), json!([arc])));
            assert!(
                refused.contains(&format!(
                    "missing field `{field}` on input arc \"cars\" of transition \"Go\""
                )),
                "{refused}"
            );
        }
        let plain = json!([{"name": "car", "place": "Lot", "transition": "Go",
                            "direction": "in", "does": "take", "count": 1}]);
        serde_json::from_value::<Topology>(shaped(place, plain))
            .expect("at_least only where the count is \"all\"");
    }

    /// A topology whose place leaves out what the protocol always sends for
    /// it is refused, naming the field and the place (since 2026-12-07):
    /// `serializable` on a place that is not a subnet place, a port among
    /// a subnet place's `ports` included; `stepping` on a place that holds
    /// nets; and a subnet place's `ports`.
    #[test]
    fn a_place_without_what_the_protocol_always_sends_for_it_is_refused() {
        let plain = json!({"name": "Lot", "type_name": "Car", "serializable": true});
        let nested = json!({"name": "Ships", "type_name": "Ship", "serializable": false,
                            "nested": true, "stepping": "inner_first"});
        let subnet = json!({"name": "Kiln", "type_name": "", "subnet": true,
                            "ports": [{"name": "Hatch", "type_name": "String", "serializable": true}],
                            "stepping": "inner_first"});
        let whole: Topology = serde_json::from_value(shaped(
            json!([plain.clone(), nested.clone(), subnet.clone()]),
            json!([]),
        ))
        .unwrap();
        assert_eq!(whole.places.len(), 3);
        for (place, field) in [
            (&plain, "serializable"),
            (&nested, "stepping"),
            (&subnet, "stepping"),
            (&subnet, "ports"),
        ] {
            let mut lacking = place.clone();
            lacking.as_object_mut().unwrap().remove(field);
            let name = &place["name"];
            let refused = refusal(shaped(json!([lacking]), json!([])));
            assert!(
                refused.contains(&format!("missing field `{field}` on place {name}")),
                "{refused}"
            );
        }
        let mut port_lacking = subnet;
        port_lacking["ports"][0]
            .as_object_mut()
            .unwrap()
            .remove("serializable");
        let refused = refusal(shaped(json!([port_lacking]), json!([])));
        assert!(
            refused.contains("missing field `serializable` on place \"Hatch\""),
            "{refused}"
        );
    }

    /// A place lists its keys with their kinds, by the four words, and
    /// none when it declares none.
    #[test]
    fn a_place_lists_its_keys_with_their_kinds() {
        let value = json!({"name": "Tables", "type_name": "Table", "serializable": true,
                           "keys": [{"name": "room", "kind": "string"},
                                    {"name": "table", "kind": "whole"},
                                    {"name": "booked", "kind": "boolean"},
                                    {"name": "width", "kind": "real"}]});
        let place: Place = serde_json::from_value(value.clone()).unwrap();
        let kinds: Vec<KeyKind> = place.keys.iter().map(|key| key.kind).collect();
        assert_eq!(
            kinds,
            [
                KeyKind::String,
                KeyKind::Whole,
                KeyKind::Boolean,
                KeyKind::Real
            ]
        );
        assert_eq!(place.keys[1].name, "table");
        assert_eq!(to_value(&place), value);
        let bare = Place {
            keys: Vec::new(),
            ..place
        };
        assert!(to_value(&bare).get("keys").is_none(), "absent with none");
        assert!(
            serde_json::from_value::<Key>(json!({"name": "table", "kind": "int"})).is_err(),
            "the kind is one of the four words"
        );
    }
}
