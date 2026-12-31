//! A net's shape keyed by names: its places, transitions, arcs, groups
//! and controls.

use std::collections::{HashMap, HashSet};

use petritype::BindingBound;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::amount::{Amount, ArcAmount, Moves, NO_AMOUNT_PUT, PlaceQuantity, QuantityKind, given};
use super::shape::{Misshapen, Shape, called};
use super::{BindingFunction, Filter, Guard, Timing};

/// The net's shape keyed by names (PROTOCOL.md §5.1). No `hints`: nothing in
/// the core produces positions.
///
/// Read, it refuses a topology that leaves out a field the protocol always
/// sends, naming the field: its `tie_break`; a transition's `inline`,
/// `waits_for_launch`, `real_time_limit`, `auto_concurrency`, `per_thread`
/// and `priority`; a
/// place's `serializable`, but on a subnet place, and `autonomous` on a place
/// that holds nets; a subnet place's `ports`; an input arc's `does`, an
/// inhibitor arc's `count`, and the `at_least` of an arc whose `list_of`
/// is `"all"`. It refuses too an output arc that carries neither `count`
/// nor both `at_least` and `at_most`, or both, a field, a number or a word
/// an arc or a reach entry may not carry where it stands, `count` on an
/// arc that takes or reads among them, an `at_least` above a numeric
/// `at_most` on either ([`TopologyArc`]), a place, a port among a
/// subnet place's `ports` included, with a `capacity` of 0, and a
/// transition that carries one of `batch_at_least` and `batch_at_most`
/// without the other, a bound of 0, or a least above a numeric most.
///
/// So it does an arc that does not fit its place: on a quantitative place one
/// with no amount, with what goes with tokens, or with a number not of the
/// place's kind; and on a place of tokens one with an amount. The numbers of an
/// arc and of a place are those of its kind once they are read, however they
/// were spelt. An arc on a place the topology does not list is not judged by it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(remote = "Self")]
pub struct Topology {
    /// Every place, in id order.
    pub places: Vec<Place>,
    /// Every transition, in declaration order.
    pub transitions: Vec<Transition>,
    /// Every arc, transition by transition, inputs then outputs.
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
    /// Whether the net's definition declares it exposed (§5.1): `exposed: true`,
    /// written only then. A net without `exposed` is encapsulated: from
    /// outside it, tokens are written only at the places it shows as `port`,
    /// and an `inject` anywhere else is `encapsulated_net`, so a net that
    /// shows no port takes nothing from outside, and nor does any net inside
    /// it, at a port or not.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exposed: bool,
    /// How the net breaks ties among the transitions it would offer a
    /// selector (§5.1): always written, and a topology
    /// that leaves it out is refused. Fixed when the net is built. A net
    /// inside a net carries its own.
    pub tie_break: TieBreak,
    /// The name of the net's selector (§5.1); written only
    /// for a net with one, which then does not use its tie-break.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selector: Option<String>,
    /// The completion criteria the net declares, in the order declared (§5.1); written
    /// only when there are some.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub completion_criteria: Vec<TopologyCriterion>,
}

/// A completion criterion in [`Topology`] (§5.1): what one place holds when the net
/// has reached its goal.
///
/// Read, one is refused that no net declares: one with neither limit or a least above
/// its most, one whose limit is no number of tokens or none of its quantitative
/// place's kind, and one with a filter at such a place.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TopologyCriterion {
    /// The place, a port's by its subnet place.
    pub place: String,
    /// The port, for one of a subnet place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<String>,
    /// The least it holds: a whole number of tokens, or an amount in a number of its
    /// place's kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_least: Option<Amount>,
    /// The most.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_most: Option<Amount>,
    /// The filter of the tokens it counts, as an arc's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<Filter>,
}

impl TopologyCriterion {
    /// This criterion on a place that holds `holds`, `None` where the topology lists
    /// none, its limits in numbers of the place's kind; or why no net declares it.
    fn fitted_to(
        mut self,
        holds: Option<Option<QuantityKind>>,
    ) -> Result<TopologyCriterion, Vec<String>> {
        let on = match &self.port {
            Some(port) => format!("port {port:?} of {:?}", self.place),
            None => format!("{:?}", self.place),
        };
        let mut found = Vec::new();
        let mut refuse = |why: &str| found.push(format!("completion criterion on {on}{why}"));
        if self.at_least.is_none() && self.at_most.is_none() {
            refuse(" declares neither at_least nor at_most; declare one of them, or both");
        }
        let mut sound = true;
        for (name, limit) in [
            ("at_least", &mut self.at_least),
            ("at_most", &mut self.at_most),
        ] {
            let Some(given) = *limit else {
                continue;
            };
            let why = match (holds, given) {
                (Some(Some(kind)), _) => match given.spelt_for(kind, &format!("its {name}")) {
                    Ok(fitted) => {
                        *limit = Some(fitted);
                        None
                    }
                    Err(why) => Some(format!(": {why}")),
                },
                (Some(None), Amount::Real(_)) => Some(format!(
                    " has {name} {given}; a number of tokens is a whole number"
                )),
                (Some(None), Amount::Whole(count)) if count < 0 => Some(format!(
                    " has {name} {count}; a number of tokens is 0 or more"
                )),
                _ => None,
            };
            if let Some(why) = why {
                sound = false;
                refuse(&why);
            }
        }
        if let (true, Some(least), Some(most)) = (sound, self.at_least, self.at_most) {
            let above = match (least, most) {
                (Amount::Whole(least), Amount::Whole(most)) => least > most,
                (Amount::Real(least), Amount::Real(most)) => least > most,
                // At a place the topology does not list, which says no kind.
                _ => false,
            };
            if above {
                refuse(&format!(
                    " has at_least {least} above its at_most {most}, so no number meets it"
                ));
            }
        }
        if matches!(holds, Some(Some(_))) && self.filter.is_some() {
            refuse(
                " has a filter, but a quantitative place holds an amount and no tokens for it \
                 to choose among",
            );
        }
        if found.is_empty() {
            Ok(self)
        } else {
            Err(found)
        }
    }
}

impl Serialize for Topology {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Topology::serialize(self, serializer)
    }
}

/// Reads a topology, or refuses it with every fault of its places, then of its
/// transitions, then of its arcs, each after the one before it as a net that is
/// built is refused. Of one of them that is not of its JSON shape each field it lacks
/// is told, and each of another JSON type, and nothing of what the whole would mean;
/// and so of what else the topology carries: a field of its own that it lacks is told
/// before the rest. Of a key, a reach or another part of a part the first is told.
impl<'de> Deserialize<'de> for Topology {
    fn deserialize<D: serde::Deserializer<'de>>(reader: D) -> Result<Topology, D::Error> {
        let mut written = Map::deserialize(reader)?;
        let mut faults = Vec::new();
        let places = each_read(&mut written, "places", Place::read, &mut faults);
        let transitions = each_read(&mut written, "transitions", Transition::read, &mut faults);
        let arcs = each_read(&mut written, "arcs", TopologyArc::read, &mut faults);
        let holding = Holding::of(&places);
        let mut fitted = Vec::with_capacity(arcs.len());
        // The faults of each arc stand together, those its place gives it included.
        for ArcRead { arc, own, unread } in arcs {
            let holds = holding.get(&arc);
            let (arc, unfit) = arc.fitted_to(holds, unread);
            faults.extend(in_order(own.into_iter().chain(unfit)));
            fitted.push(arc);
        }
        let shape = Shape {
            least: json!({"places": [], "transitions": [], "arcs": [], "tie_break": "last_declared"}),
            order: &[
                "places",
                "transitions",
                "arcs",
                "groups",
                "controls",
                "completion_criteria",
            ],
            read: |written| Topology::deserialize(written),
        };
        match shape.read(Value::Object(written), |_| "the topology".to_owned()) {
            Ok(mut read) => {
                let mut criteria = Vec::with_capacity(read.completion_criteria.len());
                for criterion in std::mem::take(&mut read.completion_criteria) {
                    let on = (criterion.place.clone(), criterion.port.clone());
                    match criterion.fitted_to(holding.at(&on)) {
                        Ok(criterion) => criteria.push(criterion),
                        Err(refused) => faults.extend(refused),
                    }
                }
                if faults.is_empty() {
                    return Ok(Topology {
                        places,
                        transitions,
                        arcs: fitted,
                        completion_criteria: criteria,
                        ..read
                    });
                }
            }
            Err(misshapen) => {
                faults.splice(0..0, misshapen.lacks);
                faults.extend(misshapen.wrong.into_iter().map(|(_, why)| why));
            }
        }
        Err(refused_for(faults))
    }
}

/// Each element of the list `name` of `written`, read by `read`, with what is wrong
/// with those that cannot be added to `faults`, in order. The list is left there
/// empty; anything else there stays, for the reader to refuse.
fn each_read<T>(
    written: &mut Map<String, Value>,
    name: &str,
    read: impl Fn(Value) -> Result<T, Vec<String>>,
    faults: &mut Vec<String>,
) -> Vec<T> {
    let Some(Value::Array(elements)) = written.get_mut(name) else {
        return Vec::new();
    };
    let elements = std::mem::take(elements).into_iter();
    elements
        .filter_map(|element| read(element).map_err(|refused| faults.extend(refused)).ok())
        .collect()
}

/// The refusal of what was read for `faults`, at least one: each in its words and
/// once, as a net that is built is refused.
fn refused_for<E: serde::de::Error>(mut faults: Vec<String>) -> E {
    let mut told = HashSet::new();
    faults.retain(|fault| told.insert(fault.clone()));
    E::custom(petritype::told_together(
        faults.into_iter().enumerate().collect(),
    ))
}

/// What each place of a topology holds, as an arc names it: tokens, `None`, or a
/// number of a kind. Empty where no place holds a number.
struct Holding(HashMap<(String, Option<String>), Option<QuantityKind>>);

impl Holding {
    fn of(places: &[Place]) -> Holding {
        let kind = |place: &Place| place.quantity.map(|quantity| quantity.kind);
        let mut holding = HashMap::new();
        for place in places {
            for port in place.ports.iter().flatten() {
                holding.insert((place.name.clone(), Some(port.name.clone())), kind(port));
            }
            if !place.subnet {
                holding.insert((place.name.clone(), None), kind(place));
            }
        }
        Holding(holding)
    }

    /// What the place of `arc` holds; `None` where the topology lists no such
    /// place.
    fn get(&self, arc: &TopologyArc) -> Option<Option<QuantityKind>> {
        self.at(&(arc.place.clone(), arc.port.clone()))
    }

    /// The same of the place, or the port of a subnet place, of these names.
    fn at(&self, place: &(String, Option<String>)) -> Option<Option<QuantityKind>> {
        self.0.get(place).copied()
    }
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
    /// `"inject"`, `"fire"`, `"switch"`, `"launch"` or `"cancel"`: what a
    /// press does, for the viewer's lighting rule.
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
/// ports, autonomous, group?}`: its `type_name` the template that built its
/// subnet, or `""`, and `ports` its subnet's port places in the subnet's
/// declaration order, each as the subnet's own topology has it but without
/// `port` and `group`. It is not serializable, holding no tokens of its
/// own.
///
/// A quantitative place, which holds one number in place of tokens, is `{name,
/// quantity, port?, capacity?, minimum?, absolute_tolerance?,
/// relative_tolerance?, group?}`: what it declares is its
/// [`quantity`](Place::quantity), and it carries nothing that goes with tokens.
/// Read, one is refused that does, one whose limits contradict each other, and
/// one of a real number that leaves out a tolerance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self")]
pub struct Place {
    /// Unique within the net.
    pub name: String,
    /// The Rust type name of its tokens, for display; for a subnet place,
    /// its subnet's template, or `""`. `""`, and not written, for a
    /// quantitative place, which has none.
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
    /// it is: the loaded net, a net a token carries or a subnet. Written
    /// only when true, so never on a port listed in a subnet place's
    /// `ports`, a list that holds ports alone.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub port: bool,
    /// Whether the nets the place holds launch in turn with the net around
    /// them, or are driven, fired by the program alone (§5.1, §12.3): written
    /// exactly for a place that holds nets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autonomous: Option<bool>,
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
    /// The most tokens the place may hold, its own limit, 1 or more
    /// (§5.1); written exactly for a place that declares one, a port listed
    /// in a subnet place's `ports` included.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capacity: Option<u32>,
    /// The fewest tokens a token may leave behind in the place (§5.1);
    /// written exactly for a place that declares one above 0, a port
    /// listed in a subnet place's `ports` included.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimum: Option<u32>,
    /// What a quantitative place declares, whose own `capacity` and `minimum`
    /// these are; `None` for a place of tokens and a subnet place.
    #[serde(skip)]
    pub quantity: Option<PlaceQuantity>,
}

impl Serialize for Place {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct OfAnAmount<'a> {
            name: &'a str,
            #[serde(flatten)]
            quantity: &'a PlaceQuantity,
            #[serde(skip_serializing_if = "std::ops::Not::not")]
            port: bool,
            #[serde(skip_serializing_if = "Option::is_none")]
            group: Option<&'a str>,
        }
        let Some(quantity) = &self.quantity else {
            return Place::serialize(self, serializer);
        };
        OfAnAmount {
            name: &self.name,
            quantity,
            port: self.port,
            group: self.group.as_deref(),
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Place {
    fn deserialize<D: serde::Deserializer<'de>>(reader: D) -> Result<Place, D::Error> {
        Place::of_written(Map::deserialize(reader)?).map_err(refused_for)
    }
}

impl Place {
    /// A place as a topology carries it, or everything that is wrong with it.
    fn read(written: Value) -> Result<Place, Vec<String>> {
        let written = Map::deserialize(written).map_err(|refused| vec![refused.to_string()])?;
        let place = Place::of_written(written)?;
        let lacks = place.lacks();
        if lacks.is_empty() {
            Ok(place)
        } else {
            Err(lacks)
        }
    }

    /// The place `written`, or what is wrong with it.
    fn of_written(written: Map<String, Value>) -> Result<Place, Vec<String>> {
        #[derive(Deserialize)]
        struct OfAnAmount {
            name: String,
            #[serde(default)]
            port: Option<bool>,
            #[serde(default)]
            group: Option<String>,
        }
        if written.get("quantity").is_none_or(Value::is_null) {
            let shape = Shape {
                least: json!({"name": "", "type_name": ""}),
                order: &[
                    "name",
                    "type_name",
                    "serializable",
                    "nested",
                    "subnet",
                    "ports",
                    "port",
                    "capacity",
                    "minimum",
                    "keys",
                    "autonomous",
                    "style",
                    "group",
                ],
                read: |written| Place::deserialize(written),
            };
            let read = shape.read(Value::Object(written), |place| called("place", place));
            return read.map_err(Misshapen::told);
        }
        let quantity = PlaceQuantity::parse(&written);
        let shape = Shape {
            least: json!({"name": ""}),
            order: &["name", "port", "group"],
            read: |written| OfAnAmount::deserialize(written),
        };
        let place = called("quantitative place", &written);
        let read = shape.read(Value::Object(written), |_| place.clone());
        let mut faults = Vec::new();
        let of_an_amount = read.map_err(|misshapen| faults = misshapen.told()).ok();
        let said = |why| format!("{place} is one that no net has: {why}");
        let quantity = quantity.map_err(|reasons| faults.extend(reasons.into_iter().map(said)));
        match (of_an_amount, quantity) {
            (Some(OfAnAmount { name, port, group }), Ok(quantity)) => {
                let port = port == Some(true);
                Ok(Place::of_an_amount(name, quantity, port, group))
            }
            _ => Err(faults),
        }
    }

    /// A quantitative place, which carries nothing that goes with tokens.
    pub fn of_an_amount(
        name: String,
        quantity: PlaceQuantity,
        port: bool,
        group: Option<String>,
    ) -> Place {
        Place {
            name,
            type_name: String::new(),
            serializable: None,
            nested: false,
            subnet: false,
            ports: None,
            port,
            autonomous: None,
            keys: Vec::new(),
            style: None,
            group,
            capacity: None,
            minimum: None,
            quantity: Some(quantity),
        }
    }

    /// Each field the protocol always sends for a place like this one
    /// that it lacks, and each value it may not carry, the ports' included
    /// (§5.1, §12.7): `serializable` on any place but a subnet place,
    /// `autonomous` on one that holds nets, and `ports` on a subnet place; and
    /// a `capacity` of 0.
    fn lacks(&self) -> Vec<String> {
        let missing = |field: &str| {
            format!(
                "missing field `{field}` on place {:?}, which the protocol always sends there",
                self.name
            )
        };
        let mut found = Vec::new();
        if self.subnet && self.ports.is_none() {
            found.push(missing("ports"));
        }
        if !self.subnet && self.quantity.is_none() && self.serializable.is_none() {
            found.push(missing("serializable"));
        }
        if (self.subnet || self.nested) && self.autonomous.is_none() {
            found.push(missing("autonomous"));
        }
        if self.capacity == Some(0) {
            found.push(format!(
                "place {:?} carries a capacity of 0, which the protocol refuses there: a \
                 capacity is 1 or more",
                self.name
            ));
        }
        found.extend(self.ports.iter().flatten().flat_map(Place::lacks));
        found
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
/// `priority`, `inline`, `waits_for_launch`, `real_time_limit`, `tries` and
/// `switched_off_when_failed` are always written, and a topology that
/// leaves one out is refused, naming it: but for the `real_time_limit` of one
/// that [runs](Transition::runs) nothing, which has none.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(remote = "Self")]
pub struct Transition {
    /// Unique within the net.
    pub name: String,
    /// Rust's introspection: the parameter type names. Optional in the
    /// contract, a free object no reader depends on; another runtime's reads as
    /// empty. Absent for a transition with no transition function.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<TransitionDetail>,
    /// The most of its firings that may be reserved, in flight or between
    /// tries at once, at least 1 (§5.1).
    pub auto_concurrency: u32,
    /// For a transition that fires in batches (§5.1), the fewest times
    /// each of its firings does it, from 1 to 2^63 - 1. Written for such a
    /// transition alone, beside `batch_at_most`; a topology that carries
    /// one without the other, any other bound or a least above a numeric
    /// most is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_at_least: Option<u64>,
    /// For a transition that fires in batches (§5.1), the most times each
    /// of its firings does it: such a number, or `"any"`. Written for such a
    /// transition alone, beside `batch_at_least`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_at_most: Option<BatchAtMost>,
    /// How many calls of its transition function count as one thread
    /// against the thread limit, each running on a thread of its own, at
    /// least 1 (§5.1).
    pub per_thread: u32,
    /// Its priority (§5.1): a number, 0 for one that
    /// declares none, or its priority function's name.
    pub priority: Priority,
    /// How its transition function runs (§5.1): `"thread"`, on a thread of
    /// its own; `"inline"`, on the thread that runs its firing;
    /// `"async"`, as a task of the runtime's executor, using no thread
    /// (§6.3); or `"none"`, where it has none and only moves amounts.
    pub runs: petritype::Runs,
    /// Whether its firings wait to be launched (§5.1): one chosen is
    /// reserved, its tokens held, and its transition function starts at a
    /// `launch`.
    pub waits_for_launch: bool,
    /// The seconds of real time one of its firings may take, its own or its
    /// net's (§5.1, §6.3). `None`, and not written, exactly for one that runs
    /// nothing, which can run out of no time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub real_time_limit: Option<f64>,
    /// The name of the group the transition is in, one of
    /// [`Topology::groups`] (§5.1); written only for a transition in a
    /// group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// The transition's binding function (§5.1, §13.5); written only for
    /// a transition with one. The arcs it decides each carry `chosen_by`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding_function: Option<BindingFunction>,
    /// The transition's guard (§5.1, §13.5); written only for a
    /// transition with one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guard: Option<Guard>,
    /// The placement function composed after its transition function
    /// (§5.1), by its name alone, in a designer's guard's shape; written
    /// only for a transition with one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement_function: Option<PlacementFunction>,
    /// What one of its functions reads that the net does not hold (§5.1);
    /// written only for a transition that declares it, `{}` for the
    /// declaration alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reads_external_state: Option<ExternalState>,
    /// Its timing, for a timed transition (§5.1): when it is due, worked
    /// out from the instant it became enabled. Written only for a timed
    /// one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timing: Option<Timing>,
    /// Its net-time deadline (§5.1): by when each of its firings must have
    /// landed, worked out from its launch. Written only where one is
    /// declared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub net_time_deadline: Option<Timing>,
    /// How many times one of its firings' function may be started, its own
    /// or its net's, 1 by default (§5.1). Always written.
    pub tries: u32,
    /// Whether the failure of one of its firings, a cancel excepted,
    /// switches it off, its own or its net's, false by default (§5.1).
    /// Always written.
    pub switched_off_when_failed: bool,
    /// The wait between two tries of one of its firings, in a timing's
    /// shape (§5.1): `{"function": "doubling", "length": 1.0}` by default.
    /// Written only for a transition of more than 1 try.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_between_tries: Option<Timing>,
}

/// A [`Transition`]'s `placement_function` (§5.1): the function composed
/// after its transition function that says what goes along which output
/// arc, and in what order, by its name alone: `{"function": "route"}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlacementFunction {
    /// Its name.
    pub function: String,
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
    /// left out.
    #[serde(default)]
    pub params: Vec<String>,
}

/// An arc in [`Topology`], with the fields its definition declares. An
/// input arc that takes or reads is `{name, place, port?, transition,
/// direction: "in", does, list_of?, at_least?, filter?, reaches?}`, with
/// `list_of` where it declares a list and no `list_of` for an arc of one
/// token; an inhibitor arc carries `count` in place of `list_of`; an output
/// arc is `{name, place, port?, transition, direction: "out"}` with either
/// `count` or both `at_least` and `at_most`, and `passes_on` for one that
/// passes tokens on: a transition function gives its result per output arc,
/// by name.
///
/// An arc on a port place of one of the net's subnet places names the
/// subnet place as `place` and the port as `port` (§12.7). A reader keys an
/// arc by its transition, its direction and its name.
///
/// An input arc that takes `"all"` carries its limits: `at_least`, and
/// `at_most` where it declares one, each a number or a net parameter,
/// `{"parameter": "<name>"}`.
///
/// Read, an input arc's `list_of` is a number of 1 or more or `"all"`, and
/// an inhibitor arc's `count` a number; no other input arc carries an
/// `at_most` or a limit that is a parameter, and none a least above its most
/// where both are numbers; an output arc carries `count`, a
/// number of 1 or more or [`Count::AsManyAs`], or `at_least` and
/// `at_most`, the most a number of 1 or more and not below the least,
/// `"any"` or as many as an input arc took; and each entry of `reaches` is
/// a [`Reach`]. A topology with another, or with `count` on an arc that
/// takes or reads or `list_of` on any other, is refused, naming the arc.
/// An arc whose `does` this version does not know is read with whichever
/// it carries.
///
/// An arc on a quantitative place carries its [`amount`](TopologyArc::amount)
/// and none of `list_of`, `count`, `passes_on`, `filter`, `reaches`,
/// `cancels_reserved` and `chosen_by`. A topology with one that carries any of
/// these, no amount, or numbers that no arc there declares is refused, naming
/// the arc, and so is one with an amount on a place of tokens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self")]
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
    /// How many tokens an input arc that takes or reads hands its
    /// transition function as a list, where it declares one, a list of 1
    /// included; an arc of one token, handed as it is, carries none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list_of: Option<ListOf>,
    /// For an inhibitor arc, how many tokens hold its transition back;
    /// written for every inhibitor arc. For an output arc, exactly how many
    /// tokens one firing produces along it, 1 for an arc that declares
    /// nothing, or as many as an input arc took; written for every output
    /// arc that declares no range. Never on an arc that takes or reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<Count>,
    /// The least number of tokens the arc carries, 0 included: for an input
    /// arc written exactly when `list_of` is `"all"`, on one that takes a
    /// number or a net parameter, `{"parameter": "<name>"}`; and for an output
    /// arc, a number, exactly when it declares a range, with `at_most`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "write_least",
        deserialize_with = "read_least"
    )]
    pub at_least: Option<BindingBound>,
    /// The most tokens one firing moves through an input arc that takes
    /// `"all"` and declares one, a number of 1 or more or
    /// [`AtMost::Parameter`], the rest staying in the place; or produces along
    /// an output arc that declares a range, written exactly then, with
    /// `at_least`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_most: Option<AtMost>,
    /// The input arc whose tokens an output arc passes on, by name;
    /// written exactly for an output arc that passes tokens on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passes_on: Option<String>,
    /// The filter an input arc chooses its tokens with, as declared
    /// (§13.5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<Filter>,
    /// The places of its tokens' nets an input arc says its transition
    /// function changes, each with what the function puts there, in the
    /// declared order (§5.1); written only when there are some.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reaches: Vec<Reach>,
    /// `true` on an input arc that takes and cancels what is reserved in
    /// the nets of the tokens it takes (§5.1); written only there. Read, it
    /// is refused on an output arc, on an arc that reads or inhibits, and as
    /// `false`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancels_reserved: Option<bool>,
    /// `"binding_function"` on an input arc that takes whose tokens its
    /// transition's binding function chooses (§5.1, §13.5); written only
    /// there. Read, it is refused on an output arc, on an arc that reads or
    /// inhibits, and as any other word.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chosen_by: Option<String>,
    /// `true` on an output arc that leaves its amount to the transition function,
    /// reads a limit from a net parameter and has its limits checked again as a
    /// firing lands (§5.1); written only there. Read, it is refused on any other
    /// arc, and as `false`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recheck_limits_when_landing: Option<bool>,
    /// What an arc on a quantitative place moves or looks at, its limits, the
    /// `at_least` and `at_most` of the wire, among it; `None` for an arc of
    /// tokens. An output arc read alone, with a range of whole numbers, is read
    /// as one of tokens: which it is, its place says ([`Topology`]).
    #[serde(skip)]
    pub amount: Option<ArcAmount>,
}

impl Serialize for TopologyArc {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct OfAnAmount<'a> {
            name: &'a str,
            place: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            port: Option<&'a str>,
            transition: &'a str,
            direction: Direction,
            #[serde(skip_serializing_if = "Option::is_none")]
            does: Option<&'a Does>,
            #[serde(flatten)]
            amount: &'a ArcAmount,
            #[serde(skip_serializing_if = "Option::is_none")]
            recheck_limits_when_landing: Option<bool>,
        }
        let Some(amount) = &self.amount else {
            return TopologyArc::serialize(self, serializer);
        };
        OfAnAmount {
            name: &self.name,
            place: &self.place,
            port: self.port.as_deref(),
            transition: &self.transition,
            direction: self.direction,
            does: self.does.as_ref(),
            amount,
            recheck_limits_when_landing: self.recheck_limits_when_landing,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for TopologyArc {
    fn deserialize<D: serde::Deserializer<'de>>(reader: D) -> Result<TopologyArc, D::Error> {
        let read = TopologyArc::read(Value::Object(Map::deserialize(reader)?));
        match read {
            Ok(ArcRead { arc, own, .. }) if own.is_empty() => Ok(arc),
            Ok(ArcRead { own, .. }) => Err(refused_for(in_order(own).collect())),
            Err(faults) => Err(refused_for(faults)),
        }
    }
}

/// What of one arc is wrong, in the order its faults are told, which is that in
/// which an arc declares its parts (`rules/nets-and-tokens.md` 2).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum OfArc {
    Name,
    Place,
    /// Whether it takes, reads or inhibits there.
    Kind,
    /// How many tokens, or how much.
    Number,
    /// Whether its limits are checked again.
    Recheck,
    /// Which tokens.
    Which,
    CancelsReserved,
    Reach,
    /// What a function gives it.
    Function,
}

impl OfArc {
    /// What the field `name` of an arc declares.
    fn of_field(name: &str) -> OfArc {
        match name {
            "name" => OfArc::Name,
            "place" | "port" | "transition" | "direction" => OfArc::Place,
            "does" => OfArc::Kind,
            "recheck_limits_when_landing" => OfArc::Recheck,
            "passes_on" | "filter" => OfArc::Which,
            "cancels_reserved" => OfArc::CancelsReserved,
            "reaches" => OfArc::Reach,
            "chosen_by" => OfArc::Function,
            _ => OfArc::Number,
        }
    }
}

/// `faults` of one arc in the order they are told, those of one part as found.
fn in_order(faults: impl IntoIterator<Item = (OfArc, String)>) -> impl Iterator<Item = String> {
    let mut faults: Vec<(OfArc, String)> = faults.into_iter().collect();
    faults.sort_by_key(|(of, _)| *of);
    faults.into_iter().map(|(_, why)| why)
}

/// An arc of its shape, as [`TopologyArc::read`] reads one.
struct ArcRead {
    arc: TopologyArc,
    /// What is wrong with it wherever it stands.
    own: Vec<(OfArc, String)>,
    /// Whether its amount is among that, so that the arc has none.
    unread: bool,
}

/// Why no arc that does as `moves` and is `written` so has its limits checked
/// again as a firing lands (§5.1), as it says; `None` for one that may, and for one
/// that does not say so.
fn rechecks_none(written: &Map<String, Value>, moves: Moves) -> Option<&'static str> {
    match given(written, "recheck_limits_when_landing")? {
        Value::Bool(true) => {}
        Value::Bool(false) => {
            return Some(
                "`recheck_limits_when_landing: false`, which the protocol writes only as true",
            );
        }
        _ => return None, // told as another type
    }
    let beside = |name| given(written, name).is_some();
    if moves != Moves::Puts || beside("amount") || beside("count") {
        return Some(
            "`recheck_limits_when_landing`, which only an output arc that leaves its amount to the \
             transition function carries",
        );
    }
    let of_a_parameter = |name| given(written, name).is_some_and(Value::is_object);
    (!of_a_parameter("at_least") && !of_a_parameter("at_most")).then_some(
        "`recheck_limits_when_landing`, and neither its `at_least` nor its `at_most` is a net \
         parameter",
    )
}

impl TopologyArc {
    /// An arc as a topology carries it, with what is wrong with its amount and the
    /// checking of its limits; or what is wrong with it, where it is not of its shape.
    fn read(written: Value) -> Result<ArcRead, Vec<String>> {
        let mut written = Map::deserialize(written).map_err(|refused| vec![refused.to_string()])?;
        let moves = match (written.get("direction"), written.get("does")) {
            (Some(Value::String(out)), _) if out == "out" => Moves::Puts,
            (_, Some(Value::String(does))) => match does.as_str() {
                "take" => Moves::Takes,
                "read" => Moves::Reads,
                "inhibit" => Moves::Inhibits,
                _ => Moves::Unknown,
            },
            _ => Moves::Unknown,
        };
        let amount = ArcAmount::parse(&written, moves);
        let rechecks = rechecks_none(&written, moves);
        if !matches!(amount, Ok(None)) {
            for name in ["amount", "at_least", "at_most"] {
                written.remove(name);
            }
        }
        let shape = Shape {
            least: json!({"name": "", "place": "", "transition": "", "direction": "in"}),
            order: &[
                "name",
                "place",
                "port",
                "transition",
                "direction",
                "does",
                "list_of",
                "count",
                "at_least",
                "at_most",
                "recheck_limits_when_landing",
                "passes_on",
                "filter",
                "cancels_reserved",
                "reaches",
                "chosen_by",
            ],
            read: |written| TopologyArc::deserialize(written),
        };
        match (
            shape.read(Value::Object(written), TopologyArc::called),
            amount,
        ) {
            (Ok(mut arc), amount) => {
                let rechecks = rechecks.map(|why| arc.refused(why));
                let refused = amount.as_ref().err().map(|why| arc.refused(why));
                let unread = refused.is_some();
                arc.amount = amount.unwrap_or_default();
                let refused = refused.map(|why| (OfArc::Number, why));
                let rechecks = rechecks.map(|why| (OfArc::Recheck, why));
                let own = refused.into_iter().chain(rechecks).collect();
                Ok(ArcRead { arc, own, unread })
            }
            (Err(mut misshapen), amount) => {
                // What it may carry is judged by what it does.
                let mut wrong = misshapen.wrong.iter().map(|(name, _)| name.as_str());
                let judged = !wrong.any(|name| ["direction", "does"].contains(&name));
                let rest = misshapen.rest.take().filter(|_| judged);
                let wrong = misshapen.wrong.into_iter();
                let mut faults: Vec<_> = wrong
                    .map(|(name, why)| (OfArc::of_field(&name), why))
                    .collect();
                if let Some(arc) = rest {
                    let amount = amount.err().map(|why| (OfArc::Number, arc.refused(&why)));
                    let rechecks = rechecks.map(|why| (OfArc::Recheck, arc.refused(why)));
                    faults.extend(amount.into_iter().chain(rechecks));
                }
                let lacks = misshapen.lacks.into_iter();
                Err(lacks.chain(in_order(faults)).collect())
            }
        }
    }

    /// What the arc `written` is called.
    fn called(written: &Map<String, Value>) -> String {
        let arc = called("arc", written);
        match written.get("transition") {
            Some(Value::String(transition)) => format!("{arc} of transition {transition:?}"),
            _ => arc,
        }
    }
}

/// An entry of an input [`TopologyArc`]'s `reaches`: `{"place"}`, a place
/// of the nets the arc's tokens carry, by its name there, with what the
/// transition function puts there each firing, in each net taken, where the
/// entry declares it, in an output arc's words: `count`, or `at_least` and
/// `at_most`, and `passes_on` for an entry that moves the tokens an input
/// arc took; and what the function removes there, where the entry states
/// it: `removes`, an exact number, or `removes_at_least` and
/// `removes_at_most`, a number or `"any"`. An entry that declares no number
/// carries the place alone, and one that states a removal alone, which puts
/// none there, carries no number of what it puts. A least with no most has
/// `"at_most": "any"`, and `"removes_at_most": "any"` for a removal. A
/// numeric most is never below the least, and never 0.
///
/// `{"place": "Driver", "count": 1, "removes": 1}`, `{"place": "Log",
/// "removes_at_least": 0, "removes_at_most": 2}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reach {
    /// The place, by its name in the nets the arc's tokens carry.
    pub place: String,
    /// Exactly how many tokens the transition function puts there: a number
    /// of 1 or more, or as many as an input arc took.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<Count>,
    /// The fewest it puts there, with `at_most`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_least: Option<u32>,
    /// The most it puts there, 1 or more, with `at_least`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_most: Option<AtMost>,
    /// The input arc whose tokens the transition function moves there, by
    /// name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passes_on: Option<String>,
    /// Exactly how many tokens the transition function removes there, 1 or
    /// more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removes: Option<u32>,
    /// The fewest it removes there, with `removes_at_most`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removes_at_least: Option<u32>,
    /// The most it removes there, with `removes_at_least`: a number of 1
    /// or more, or [`AtMost::Any`]; never as many as an input arc took.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removes_at_most: Option<AtMost>,
}

impl Reach {
    /// What is wrong with the entry, each reason: a `count` that is no number
    /// of 1 or more and no as-many-as, a least without a most or a most
    /// without a least, both a count and a range, a least above a numeric
    /// most, a most of 0, or a most that is no number, `"any"` or
    /// as-many-as; and of what it removes, the same of `removes`,
    /// `removes_at_least` and `removes_at_most`, whose numbers are never as
    /// many as an input arc took.
    fn faults(&self) -> Vec<String> {
        let mut found = Vec::new();
        if let Some(count) = &self.count
            && !count.is_produced()
        {
            found.push(format!("a count of {}", count.words()));
        }
        let mut sound = true;
        match self.at_most {
            Some(AtMost::Number(0)) => {
                sound = false;
                found.push(
                    "a most of 0, which the protocol no longer sends: an entry where the \
                     transition function puts none states a removal alone"
                        .to_owned(),
                );
            }
            Some(AtMost::Parameter(_)) => {
                found.push("a most that is a net parameter".to_owned());
            }
            _ => {}
        }
        found.extend(match (&self.count, self.at_least, &self.at_most) {
            (None, Some(least), Some(most)) if sound => most.below(least),
            (Some(_), None, None) | (None, None, None) | (None, Some(_), Some(_)) => None,
            (Some(_), ..) => Some("both a count and a range".to_owned()),
            (None, Some(_), None) => Some("a least with no most".to_owned()),
            (None, None, Some(_)) => Some("a most with no least".to_owned()),
        });
        self.removal_faults(&mut found);
        found
    }

    /// Adds to `found` each thing wrong with what the entry removes.
    fn removal_faults(&self, found: &mut Vec<String>) {
        let mut sound = true;
        match self.removes_at_most {
            Some(AtMost::Number(0)) => {
                sound = false;
                found.push("a removal's most of 0".to_owned());
            }
            Some(AtMost::Parameter(_)) => {
                found.push("a removal's most that is a net parameter".to_owned());
            }
            Some(AtMost::AsManyAs(ref arc)) => {
                found.push(format!(
                    "a removal's most of as many as {arc:?}: a removal is a number or \"any\""
                ));
            }
            _ => {}
        }
        if self.removes == Some(0) {
            found.push("a removal of 0".to_owned());
        }
        let range = (self.removes_at_least, &self.removes_at_most);
        found.extend(match (self.removes, range) {
            (_, (None, None)) => None,
            (Some(_), _) => Some("both an exact removal and a range".to_owned()),
            (None, (Some(least), Some(most))) if sound => {
                most.below(least).map(|why| format!("a removal with {why}"))
            }
            (None, (Some(_), Some(_))) => None,
            (None, (Some(_), None)) => Some("a removal's least with no most".to_owned()),
            (None, (None, Some(_))) => Some("a removal's most with no least".to_owned()),
        });
    }
}

impl TopologyArc {
    /// The refusal of this arc for `why`, what it carries.
    fn refused(&self, why: &str) -> String {
        self.refused_as(
            match self.direction {
                Direction::In => "input",
                Direction::Out => "output",
            },
            why,
        )
    }

    /// [`refused`](TopologyArc::refused) of this arc called a `direction` arc.
    fn refused_as(&self, direction: &str, why: &str) -> String {
        format!(
            "{direction} arc {:?} of transition {:?} carries {why}, which the protocol refuses \
             there",
            self.name, self.transition
        )
    }

    /// This arc on a place that holds `holds`, `None` where the topology lists none,
    /// its amount's numbers of the place's kind; with each reason no net has it
    /// there. Of one `refused` for its amount, what goes with tokens alone.
    fn fitted_to(
        mut self,
        holds: Option<Option<QuantityKind>>,
        refused: bool,
    ) -> (TopologyArc, Vec<(OfArc, String)>) {
        let amount = self.amount.take();
        let knows_what_it_does = !matches!(self.does, Some(Does::Other(_)));
        let Some(Some(kind)) = holds.filter(|_| knows_what_it_does) else {
            let Some(amount) = amount else {
                let lacks = if refused { Vec::new() } else { self.lacks() };
                return (self, lacks);
            };
            let mut unfit = Vec::new();
            if holds.is_some() && knows_what_it_does {
                let why = self.refused(&amount.on_a_place_of_tokens(&self.place));
                unfit.push((OfArc::Number, why));
            }
            self.amount = Some(amount);
            return (self, unfit);
        };
        let of_tokens = [
            ("list_of", self.list_of.is_some()),
            ("count", self.count.is_some()),
            ("passes_on", self.passes_on.is_some()),
            ("filter", self.filter.is_some()),
            ("reaches", !self.reaches.is_empty()),
            ("cancels_reserved", self.cancels_reserved.is_some()),
            ("chosen_by", self.chosen_by.is_some()),
        ];
        let of_tokens = of_tokens.into_iter().filter(|(_, carried)| *carried);
        let mut unfit: Vec<(OfArc, String)> = of_tokens
            .map(|(name, _)| {
                let why = format!(
                    "`{name}`, which goes with tokens, and {:?} is a quantitative place",
                    self.place
                );
                (OfArc::of_field(name), self.refused(&why))
            })
            .collect();
        if refused {
            return (self, unfit);
        }
        let least = self.at_least.take();
        let amount = match (amount, self.direction, least, self.at_most.take()) {
            (Some(amount), ..) => Ok(amount),
            (None, Direction::Out, Some(BindingBound::Number(least)), Some(most)) => match most {
                AtMost::Any => Ok(None),
                AtMost::Number(most) => Ok(Some(BindingBound::Number(Amount::Whole(most.into())))),
                most => Err(format!("a most of {}", most.words())),
            }
            .map(|at_most| ArcAmount::Left {
                at_least: BindingBound::Number(Amount::Whole(least.into())),
                at_most,
            }),
            // One that carries a count is told of that.
            (None, Direction::Out, ..) if !unfit.is_empty() => return (self, unfit),
            (None, Direction::Out, ..) => Err(NO_AMOUNT_PUT.to_owned()),
            (None, Direction::In, ..) => Err(format!(
                "no `amount`, on quantitative place {:?}",
                self.place
            )),
        };
        match amount.and_then(|amount| amount.at(kind)) {
            Ok(amount) => self.amount = Some(amount),
            Err(why) => unfit.push((OfArc::Number, self.refused(&why))),
        }
        (self, unfit)
    }

    /// Each field the protocol always sends for an arc like this one
    /// that it lacks, and each field or value it may not carry there (§5.1):
    /// an input arc's `does`; an inhibitor arc's `count`, a number, and no
    /// `list_of`; no `count` on an arc that takes or reads, and its
    /// `at_least` where its `list_of` is `"all"`; an output arc's `count`,
    /// or its `at_least` and `at_most`, in their shapes and the least not
    /// above a numeric most, and no `list_of`; an input arc's limits
    /// ([`limits_fault`](TopologyArc::limits_fault)); each reach entry's; and
    /// `cancels_reserved`, only as true, and `chosen_by`, only as
    /// `"binding_function"`, on no arc that does not take.
    fn lacks(&self) -> Vec<(OfArc, String)> {
        let mut found = Vec::new();
        if self.cancels_reserved == Some(false) {
            let why = self.refused(
                "`cancels_reserved: false`, which the protocol writes only as true, where an \
                     arc takes and cancels what is reserved",
            );
            found.push((OfArc::CancelsReserved, why));
        }
        if let Some(chooser) = &self.chosen_by
            && chooser != "binding_function"
        {
            let why = self.refused(&format!(
                "`chosen_by: {chooser:?}`, where the protocol writes only \"binding_function\""
            ));
            found.push((OfArc::Function, why));
        }
        match self.direction {
            Direction::In => self.lacks_as_an_input(&mut found),
            Direction::Out => self.lacks_as_an_output(&mut found),
        }
        found
    }

    /// [`lacks`](TopologyArc::lacks) of an output arc, added to `found`.
    fn lacks_as_an_output(&self, found: &mut Vec<(OfArc, String)>) {
        if self.cancels_reserved == Some(true) {
            let why = self.refused("`cancels_reserved`, which only an arc that takes declares");
            found.push((OfArc::CancelsReserved, why));
        }
        if self.chosen_by.as_deref() == Some("binding_function") {
            let why = self.refused("`chosen_by`: a binding function decides only arcs that take");
            found.push((OfArc::Function, why));
        }
        let mut refuse = |why: &str| found.push((OfArc::Number, self.refused(why)));
        if self.list_of.is_some() {
            refuse("a `list_of`");
        }
        if let Some(count) = &self.count
            && !count.is_produced()
        {
            refuse(&format!("a count of {}", count.words()));
        }
        let most_of_0 = self.at_most == Some(AtMost::Number(0));
        if most_of_0 {
            refuse("a most of 0");
        }
        let of_a_parameter = matches!(self.at_least, Some(BindingBound::Parameter(_)))
            || matches!(self.at_most, Some(AtMost::Parameter(_)));
        if of_a_parameter {
            refuse("a limit that is a net parameter: an output arc's range is of numbers");
        }
        match (&self.count, &self.at_least, &self.at_most) {
            (Some(_), None, None) => {}
            (Some(_), ..) => refuse("both a count and a range"),
            (None, Some(least), Some(most)) => {
                if let (BindingBound::Number(least), false) = (least, most_of_0)
                    && let Some(why) = most.below(*least)
                {
                    refuse(&why);
                }
            }
            // An arc that carries a list is told of that.
            (None, ..) if self.list_of.is_some() => {}
            (None, ..) => {
                let why = format!(
                    "output arc {:?} of transition {:?} carries neither `count` nor both \
                     `at_least` and `at_most`, one of which the protocol always sends there",
                    self.name, self.transition
                );
                found.push((OfArc::Number, why));
            }
        }
    }

    /// [`lacks`](TopologyArc::lacks) of an input arc, added to `found`.
    fn lacks_as_an_input(&self, found: &mut Vec<(OfArc, String)>) {
        let missing = |field: &str| {
            let why = format!(
                "missing field `{field}` on input arc {:?} of transition {:?}, which the \
                 protocol always sends there",
                self.name, self.transition
            );
            (OfArc::of_field(field), why)
        };
        let follows = match &self.count {
            Some(count @ Count::AsManyAs(_)) => Some(format!("a count of {}", count.words())),
            _ => None,
        };
        let has_no_number = follows.is_some();
        found.extend(follows.map(|why| (OfArc::Number, self.refused(&why))));
        for entry in &self.reaches {
            let faults = entry.faults().into_iter();
            found.extend(faults.map(|fault| {
                let why = format!("a reach entry for {:?} with {fault}", entry.place);
                (OfArc::Reach, self.refused(&why))
            }));
        }
        let does = match &self.does {
            Some(Does::Read) => Some("reads"),
            Some(Does::Inhibit) => Some("inhibits"),
            _ => None,
        };
        if let Some(does) = does {
            if self.cancels_reserved == Some(true) {
                let why = self.refused(&format!(
                    "`cancels_reserved` and {does}: only an arc that takes cancels what is \
                     reserved in the nets of the tokens it takes"
                ));
                found.push((OfArc::CancelsReserved, why));
            }
            if self.chosen_by.as_deref() == Some("binding_function") {
                let why = self.refused(&format!(
                    "`chosen_by` and {does}: a binding function decides only arcs that take"
                ));
                found.push((OfArc::Function, why));
            }
        }
        match &self.does {
            None => found.push(missing("does")),
            Some(Does::Take | Does::Read) => {
                if self.count.is_some() && !has_no_number {
                    let why = "a `count`, which an arc that takes or reads declares as `list_of`";
                    found.push((OfArc::Number, self.refused(why)));
                }
                if self.list_of == Some(ListOf::All) && self.at_least.is_none() {
                    found.push(missing("at_least"));
                }
            }
            Some(Does::Inhibit) => {
                if self.list_of.is_some() {
                    let why = self.refused_as("inhibitor", "a `list_of`");
                    found.push((OfArc::Number, why));
                }
                if self.count.is_none() && self.list_of.is_none() {
                    found.push(missing("count"));
                }
            }
            Some(Does::Other(_)) => return,
        }
        found.extend(
            self.limits_fault()
                .map(|why| (OfArc::Number, self.refused(&why))),
        );
    }

    /// What is wrong with an input arc's `at_least` and `at_most`, or `None`: a
    /// most, or a net parameter, on one that does not take all, a most that is
    /// no number of 1 or more, and a least above a most.
    fn limits_fault(&self) -> Option<String> {
        let takes_all = self.does == Some(Does::Take) && self.list_of == Some(ListOf::All);
        let limit = match (&self.at_most, &self.at_least) {
            (Some(most), _) => Some(format!("an `at_most` of {}", most.words())),
            (None, Some(BindingBound::Parameter(name))) => {
                Some(format!("an `at_least` of the parameter {name:?}"))
            }
            _ => None,
        };
        if !takes_all && let Some(limit) = limit {
            return Some(format!(
                "{limit}: only an arc that takes all carries an `at_most`, or a limit that is a \
                 net parameter"
            ));
        }
        match (&self.at_least, self.at_most.as_ref()?) {
            (_, most @ (AtMost::Number(0) | AtMost::Any | AtMost::AsManyAs(_))) => Some(format!(
                "an `at_most` of {}: the most of an input arc is a number of 1 or more, or a net \
                 parameter",
                most.words()
            )),
            (Some(BindingBound::Number(least)), most) => most.below(*least),
            _ => None,
        }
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
    /// Hands the transition function nothing, and enables its transition
    /// only while its place holds fewer than its `count` of tokens its
    /// filter accepts.
    Inhibit,
    /// A word this version does not know, written back unchanged.
    #[serde(untagged)]
    Other(String),
}

/// How many tokens an inhibitor [`TopologyArc`], an output arc or a
/// [`Reach`] counts or carries: a number; and on an output arc or a reach
/// entry, as many as an input arc took. An arc that takes or reads says
/// how many with [`ListOf`].
///
/// No longer `Copy`, since [`AsManyAs`](Count::AsManyAs) holds the arc's
/// name.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Count {
    /// A number of tokens, the arc weight.
    Number(u32),
    /// `{"as_many_as": "<input arc>"}`: as many as the input arc of this
    /// name, of the same transition, took in the same firing.
    AsManyAs(String),
}

impl Count {
    /// Whether an output arc or a reach entry may carry it as its count: a
    /// number of 1 or more, or as many as an input arc took.
    fn is_produced(&self) -> bool {
        matches!(self, Count::Number(1..) | Count::AsManyAs(_))
    }

    /// The count as a refusal names it.
    fn words(&self) -> String {
        match self {
            Count::Number(count) => count.to_string(),
            Count::AsManyAs(arc) => format!("as many as {arc:?}"),
        }
    }
}

/// How many tokens an input [`TopologyArc`] that takes or reads hands its
/// transition function as a list, its `list_of`: a number of 1 or more, a 1
/// included, or `"all"`, every token the place holds that its filter
/// accepts, of which the arc's `at_least` must be present.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ListOf {
    /// A number of tokens, 1 or more: the arc weight.
    Number(u32),
    /// `"all"`: every token, of which the arc's `at_least` must be present.
    All,
}

impl Serialize for ListOf {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            ListOf::Number(count) => serializer.serialize_u32(*count),
            ListOf::All => serializer.serialize_str("all"),
        }
    }
}

impl<'de> Deserialize<'de> for ListOf {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<ListOf, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Written {
            Number(u32),
            Other(Value),
        }
        match Written::deserialize(deserializer)? {
            Written::Number(count @ 1..) => Ok(ListOf::Number(count)),
            Written::Other(Value::String(word)) if word == "all" => Ok(ListOf::All),
            Written::Number(other) => Err(serde::de::Error::custom(format!(
                "a list_of is a number of 1 or more or \"all\", not {other}"
            ))),
            Written::Other(other) => Err(serde::de::Error::custom(format!(
                "a list_of is a number of 1 or more or \"all\", not {other}"
            ))),
        }
    }
}

/// The JSON object `{"as_many_as": "<input arc>"}`, a [`Count`]'s and an
/// [`AtMost`]'s shape for a number that follows an input arc.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AsManyAs {
    as_many_as: String,
}

impl Serialize for Count {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Count::Number(count) => serializer.serialize_u32(*count),
            Count::AsManyAs(arc) => AsManyAs {
                as_many_as: arc.clone(),
            }
            .serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for Count {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Count, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Written {
            Number(u32),
            Follows(AsManyAs),
            Other(Value),
        }
        match Written::deserialize(deserializer)? {
            Written::Number(count) => Ok(Count::Number(count)),
            Written::Follows(AsManyAs { as_many_as }) => Ok(Count::AsManyAs(as_many_as)),
            Written::Other(other) => Err(serde::de::Error::custom(format!(
                "a count is a number or {{\"as_many_as\": an arc}}, not {other}"
            ))),
        }
    }
}

impl Serialize for Transition {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Transition::serialize(self, serializer)
    }
}

impl<'de> Deserialize<'de> for Transition {
    fn deserialize<D: serde::Deserializer<'de>>(reader: D) -> Result<Transition, D::Error> {
        let read = Transition::of_written(Value::deserialize(reader)?).map_err(refused_for)?;
        match read.runs_what_it_says() {
            Some(why) => Err(refused_for(vec![why])),
            None => Ok(read),
        }
    }
}

impl Transition {
    /// A transition as a topology carries it, or everything that is wrong with it.
    fn read(written: Value) -> Result<Transition, Vec<String>> {
        let read = Transition::of_written(written)?;
        let mut faults: Vec<String> = read.runs_what_it_says().into_iter().collect();
        faults.extend(read.lacks());
        if faults.is_empty() {
            Ok(read)
        } else {
            Err(faults)
        }
    }

    /// The transition `written`, or what is wrong with its fields.
    fn of_written(written: Value) -> Result<Transition, Vec<String>> {
        let shape = Shape {
            least: json!({
                "name": "", "auto_concurrency": 1, "per_thread": 1, "priority": 0,
                "runs": "none", "waits_for_launch": false, "tries": 1,
                "switched_off_when_failed": false,
            }),
            order: &[
                "name",
                "detail",
                "auto_concurrency",
                "batch_at_least",
                "batch_at_most",
                "per_thread",
                "priority",
                "runs",
                "waits_for_launch",
                "real_time_limit",
                "group",
                "binding_function",
                "guard",
                "placement_function",
                "reads_external_state",
                "timing",
                "net_time_deadline",
                "tries",
                "switched_off_when_failed",
                "wait_between_tries",
            ],
            read: |written| Transition::deserialize(written),
        };
        let read = shape.read(written, |transition| called("transition", transition));
        read.map_err(Misshapen::told)
    }

    /// What it lacks of a transition with a transition function, or carries that
    /// one without cannot have (§5.1).
    fn runs_what_it_says(&self) -> Option<String> {
        if self.runs != petritype::Runs::None {
            return self.real_time_limit.is_none().then(|| {
                format!(
                    "missing field `real_time_limit` on transition {:?}, which the protocol always \
                     sends for one with a transition function",
                    self.name
                )
            });
        }
        let carried = [
            ("`detail`", self.detail.is_some()),
            ("`real_time_limit`", self.real_time_limit.is_some()),
            ("`tries` above 1", self.tries > 1),
            ("`switched_off_when_failed`", self.switched_off_when_failed),
        ];
        let carried = carried.into_iter().filter(|(_, carried)| *carried);
        let carried: Vec<&str> = carried.map(|(name, _)| name).collect();
        (!carried.is_empty()).then(|| {
            format!(
                "transition {:?} has no transition function and carries {}, which the protocol \
                 refuses there",
                self.name,
                carried.join(" and ")
            )
        })
    }

    /// Each thing it carries that the protocol refuses (§5.1): one of
    /// `batch_at_least` and `batch_at_most` without the other, a bound of 0,
    /// one past 2^63 - 1, and a least above a numeric most.
    fn lacks(&self) -> Vec<String> {
        let refused = |why: String, because: &str| {
            format!(
                "transition {:?} carries {why}, which the protocol refuses there{because}",
                self.name
            )
        };
        let missing = |field: &str, beside: &str| {
            format!(
                "missing field `{field}` on transition {:?}, which the protocol always sends \
                 beside `{beside}`",
                self.name
            )
        };
        let largest = i64::MAX.unsigned_abs();
        let least = self.batch_at_least;
        let most = match self.batch_at_most {
            Some(BatchAtMost::Number(most)) => Some(most),
            _ => None,
        };
        let mut found = Vec::new();
        match (least, self.batch_at_most) {
            (Some(_), None) => found.push(missing("batch_at_most", "batch_at_least")),
            (None, Some(_)) => found.push(missing("batch_at_least", "batch_at_most")),
            _ => {}
        }
        for (field, bound) in [("batch_at_least", least), ("batch_at_most", most)] {
            match bound {
                Some(0) => found.push(refused(
                    format!("a `{field}` of 0"),
                    ": a bound of a batch is 1 or more",
                )),
                Some(bound) if bound > largest => found.push(format!(
                    "transition {:?} has {field} {bound}; it is a whole number, {largest} or less",
                    self.name
                )),
                _ => {}
            }
        }
        if let (true, Some(least), Some(most)) = (found.is_empty(), least, most)
            && least > most
        {
            found.push(refused(
                format!("a `batch_at_least` of {least} above a `batch_at_most` of {most}"),
                "",
            ));
        }
        found
    }
}

/// A [`Transition`]'s `batch_at_most`: the most times each of its batch
/// firings does it, a number, or `"any"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BatchAtMost {
    /// A number, from 1 to 2^63 - 1.
    Number(u64),
    /// `"any"`: as many times as fit.
    Any,
}

impl BatchAtMost {
    /// The most of a transition's [`Batch`](petritype::Batch) as the wire
    /// writes it.
    pub fn of(most: Option<u64>) -> BatchAtMost {
        most.map_or(BatchAtMost::Any, BatchAtMost::Number)
    }
}

impl Serialize for BatchAtMost {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            BatchAtMost::Number(most) => serializer.serialize_u64(*most),
            BatchAtMost::Any => serializer.serialize_str("any"),
        }
    }
}

impl<'de> Deserialize<'de> for BatchAtMost {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<BatchAtMost, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Written {
            Number(u64),
            Word(String),
            Other(Value),
        }
        let refused = |what: String| {
            serde::de::Error::custom(format!("a batch's most is a number or \"any\", not {what}"))
        };
        match Written::deserialize(deserializer)? {
            Written::Number(most) => Ok(BatchAtMost::Number(most)),
            Written::Word(word) if word == "any" => Ok(BatchAtMost::Any),
            Written::Word(word) => Err(refused(format!("{word:?}"))),
            Written::Other(other) => Err(refused(other.to_string())),
        }
    }
}

/// The most tokens a [`TopologyArc`] or a [`Reach`] carries in a firing: of an
/// output arc or a reach, with its `at_least`, a number, `"any"`, or
/// `{"as_many_as": "<input arc>"}`; of an input arc that takes `"all"`, a
/// number or `{"parameter": "<name>"}`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum AtMost {
    /// A number, not below the least: 1 or more on an output arc, and 0 or
    /// more on a reach entry, where 0 says the transition function puts
    /// nothing there.
    Number(u32),
    /// `"any"`: any number from the least.
    Any,
    /// As many as the input arc of this name took in the same firing.
    AsManyAs(String),
    /// `{"parameter": "<name>"}`: what the net parameter of this name holds, on
    /// an input arc alone.
    Parameter(String),
}

impl AtMost {
    /// The most as a refusal names it.
    fn words(&self) -> String {
        match self {
            AtMost::Number(most) => most.to_string(),
            AtMost::Any => "any".to_owned(),
            AtMost::AsManyAs(arc) => format!("as many as {arc:?}"),
            AtMost::Parameter(name) => format!("the parameter {name:?}"),
        }
    }

    /// Where the most is a number below `least`, the two as a refusal names
    /// them; `None` otherwise, a most that is no number included, whose
    /// value is known only as a firing takes its tokens.
    fn below(&self, least: u32) -> Option<String> {
        match self {
            AtMost::Number(most) if *most < least => {
                Some(format!("a least of {least} above a most of {most}"))
            }
            _ => None,
        }
    }
}

impl Serialize for AtMost {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            AtMost::Number(most) => serializer.serialize_u32(*most),
            AtMost::Any => serializer.serialize_str("any"),
            AtMost::AsManyAs(arc) => AsManyAs {
                as_many_as: arc.clone(),
            }
            .serialize(serializer),
            AtMost::Parameter(name) => ParameterNamed {
                parameter: name.clone(),
            }
            .serialize(serializer),
        }
    }
}

/// The JSON object `{"parameter": "<name>"}`: the net parameter a limit of an
/// input arc is read from.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ParameterNamed {
    parameter: String,
}

/// Writes an arc's `at_least`: a number, or `{"parameter": "<name>"}`.
fn write_least<S: serde::Serializer>(
    least: &Option<BindingBound>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match least {
        None => serializer.serialize_none(),
        Some(BindingBound::Number(least)) => serializer.serialize_u32(*least),
        Some(BindingBound::Parameter(name)) => ParameterNamed {
            parameter: name.clone(),
        }
        .serialize(serializer),
    }
}

/// Reads what [`write_least`] writes, `null` being absent.
fn read_least<'de, D: serde::Deserializer<'de>>(
    reader: D,
) -> Result<Option<BindingBound>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Written {
        Number(u32),
        Read(ParameterNamed),
        Other(Value),
    }
    match Option::<Written>::deserialize(reader)? {
        None => Ok(None),
        Some(Written::Number(least)) => Ok(Some(BindingBound::Number(least))),
        Some(Written::Read(ParameterNamed { parameter })) => {
            Ok(Some(BindingBound::Parameter(parameter)))
        }
        Some(Written::Other(other)) => Err(serde::de::Error::custom(format!(
            "a least is a number of 0 or more or {{\"parameter\": a net parameter}}, not {other}"
        ))),
    }
}

impl<'de> Deserialize<'de> for AtMost {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<AtMost, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Written {
            Number(u32),
            Word(String),
            Follows(AsManyAs),
            Read(ParameterNamed),
            Other(Value),
        }
        let refused = |what: String| {
            serde::de::Error::custom(format!(
                "a most is a number, \"any\", {{\"as_many_as\": an arc}} or, on an input arc, \
                 {{\"parameter\": a net parameter}}, not {what}"
            ))
        };
        match Written::deserialize(deserializer)? {
            Written::Number(most) => Ok(AtMost::Number(most)),
            Written::Word(word) if word == "any" => Ok(AtMost::Any),
            Written::Follows(AsManyAs { as_many_as }) => Ok(AtMost::AsManyAs(as_many_as)),
            Written::Read(ParameterNamed { parameter }) => Ok(AtMost::Parameter(parameter)),
            Written::Word(word) => Err(refused(format!("{word:?}"))),
            Written::Other(other) => Err(refused(other.to_string())),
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
            autonomous: None,
            keys: Vec::new(),
            style: Some(PlaceStyle { fill: Fill::Token }),
            group: None,
            capacity: None,
            minimum: None,
            quantity: None,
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
            completion_criteria: Vec::new(),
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
            net_time_deadline: None,
            tries: 1,
            switched_off_when_failed: false,
            wait_between_tries: None,
            timing: None,
            name: "Weigh".into(),
            detail: Some(TransitionDetail {
                params: vec!["f64".into()],
            }),
            auto_concurrency: 1,
            batch_at_least: None,
            batch_at_most: None,
            per_thread: 1,
            priority: Priority::Number(0.0),
            runs: petritype::Runs::Thread,
            waits_for_launch: false,
            real_time_limit: Some(300.0),
            group: None,
            binding_function: None,
            guard: None,
            placement_function: None,
            reads_external_state: None,
        };
        assert_eq!(
            to_value(&weigh),
            json!({"name": "Weigh", "detail": {"params": ["f64"]}, "auto_concurrency": 1,
                   "per_thread": 1, "priority": 0.0, "runs": "thread", "waits_for_launch": false, "real_time_limit": 300.0, "tries": 1, "switched_off_when_failed": false})
        );
        for detachable in [true, false] {
            let earlier = json!({"name": "Weigh", "detail": {"params": ["f64"], "detachable": detachable},
                                 "auto_concurrency": 1, "per_thread": 1, "priority": 0.0,
                                 "runs": "thread", "waits_for_launch": false, "real_time_limit": 300.0, "tries": 1, "switched_off_when_failed": false});
            let read: Transition = serde_json::from_value(earlier).unwrap();
            assert_eq!(read, weigh, "detachable {detachable} is passed over");
        }
    }

    /// A transition's placement function is written by its name alone, in a
    /// designer's guard's shape, only where it has one, and read back.
    #[test]
    fn a_placement_function_is_written_by_its_name_only_where_there_is_one() {
        let sort = Transition {
            net_time_deadline: None,
            tries: 1,
            switched_off_when_failed: false,
            wait_between_tries: None,
            timing: None,
            name: "Sort".into(),
            detail: Some(TransitionDetail::default()),
            auto_concurrency: 1,
            batch_at_least: None,
            batch_at_most: None,
            per_thread: 1,
            priority: Priority::Number(0.0),
            runs: petritype::Runs::Thread,
            waits_for_launch: false,
            real_time_limit: Some(300.0),
            group: None,
            binding_function: None,
            guard: None,
            placement_function: Some(PlacementFunction {
                function: "route".into(),
            }),
            reads_external_state: None,
        };
        let written = to_value(&sort);
        assert_eq!(written["placement_function"], json!({"function": "route"}));
        let read: Transition = serde_json::from_value(written).unwrap();
        assert_eq!(read, sort);
        let plain = Transition {
            placement_function: None,
            ..sort
        };
        assert!(to_value(&plain).get("placement_function").is_none());
    }

    /// Whether a transition waits for its launch is written for every
    /// transition, directly after `inline`, and read back.
    #[test]
    fn waits_for_launch_is_written_after_inline() {
        let go = Transition {
            net_time_deadline: None,
            tries: 1,
            switched_off_when_failed: false,
            wait_between_tries: None,
            timing: None,
            name: "Go".into(),
            detail: Some(TransitionDetail::default()),
            auto_concurrency: 1,
            batch_at_least: None,
            batch_at_most: None,
            per_thread: 1,
            priority: Priority::Number(0.0),
            runs: petritype::Runs::Thread,
            waits_for_launch: true,
            real_time_limit: Some(300.0),
            group: None,
            binding_function: None,
            guard: None,
            placement_function: None,
            reads_external_state: None,
        };
        let text = serde_json::to_string(&go).unwrap();
        assert!(
            text.contains(r#""runs":"thread","waits_for_launch":true,"real_time_limit":300.0"#),
            "{text}"
        );
        let back: Transition = serde_json::from_str(&text).unwrap();
        assert_eq!(back, go);
    }

    /// A transition that declares it reads external state says so: nothing
    /// for one that declares none, `{}` for the declaration alone, and
    /// `recheck_every` in seconds and `what` each when stated. Each shape
    /// reads back as it was written.
    #[test]
    fn reads_external_state_is_written_only_when_declared_with_each_part_when_stated() {
        let tick = Transition {
            net_time_deadline: None,
            tries: 1,
            switched_off_when_failed: false,
            wait_between_tries: None,
            timing: None,
            name: "Tick".into(),
            detail: Some(TransitionDetail::default()),
            auto_concurrency: 1,
            batch_at_least: None,
            batch_at_most: None,
            per_thread: 1,
            priority: Priority::Number(0.0),
            runs: petritype::Runs::Thread,
            waits_for_launch: false,
            real_time_limit: Some(300.0),
            group: None,
            binding_function: None,
            guard: None,
            placement_function: None,
            reads_external_state: None,
        };
        let plain = json!({"name": "Tick", "detail": {"params": []}, "auto_concurrency": 1,
                           "per_thread": 1, "priority": 0.0, "runs": "thread", "waits_for_launch": false,
                           "real_time_limit": 300.0, "tries": 1, "switched_off_when_failed": false});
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
    /// that leaves it out is refused, naming it.
    #[test]
    fn auto_concurrency_is_always_written_and_refused_when_left_out() {
        let cook = Transition {
            net_time_deadline: None,
            tries: 1,
            switched_off_when_failed: false,
            wait_between_tries: None,
            timing: None,
            name: "Cook".into(),
            detail: Some(TransitionDetail::default()),
            auto_concurrency: 3,
            batch_at_least: None,
            batch_at_most: None,
            per_thread: 1,
            priority: Priority::Number(0.0),
            runs: petritype::Runs::Thread,
            waits_for_launch: false,
            real_time_limit: Some(300.0),
            group: None,
            binding_function: None,
            guard: None,
            placement_function: None,
            reads_external_state: None,
        };
        assert_eq!(to_value(&cook)["auto_concurrency"], json!(3));
        refused_without::<Transition>(to_value(&cook), "auto_concurrency");
    }

    /// `per_thread` is written on every transition, and a topology that
    /// leaves it out is refused, naming it.
    #[test]
    fn per_thread_is_always_written_and_refused_when_left_out() {
        let fetch = Transition {
            net_time_deadline: None,
            tries: 1,
            switched_off_when_failed: false,
            wait_between_tries: None,
            timing: None,
            name: "Fetch".into(),
            detail: Some(TransitionDetail::default()),
            auto_concurrency: 20,
            batch_at_least: None,
            batch_at_most: None,
            per_thread: 10,
            priority: Priority::Number(0.0),
            runs: petritype::Runs::Thread,
            waits_for_launch: false,
            real_time_limit: Some(300.0),
            group: None,
            binding_function: None,
            guard: None,
            placement_function: None,
            reads_external_state: None,
        };
        let value = to_value(&fetch);
        assert_eq!(value["per_thread"], json!(10));
        let back: Transition = serde_json::from_value(value).unwrap();
        assert_eq!(back, fetch);
        refused_without::<Transition>(to_value(&fetch), "per_thread");
    }

    /// A net's tie-break is written on every topology, in snake case, and a
    /// topology that leaves it out is refused, naming it; its selector's
    /// name only where it has one.
    #[test]
    fn the_tie_break_is_always_written_and_the_selector_only_where_there_is_one() {
        let plain = Topology {
            places: Vec::new(),
            transitions: Vec::new(),
            arcs: Vec::new(),
            groups: Vec::new(),
            controls: Vec::new(),
            completion_criteria: Vec::new(),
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
    /// name, and a topology that leaves it out is refused, naming it.
    #[test]
    fn a_priority_is_always_written_as_a_number_or_a_name_and_refused_when_left_out() {
        let urgent = Transition {
            net_time_deadline: None,
            tries: 1,
            switched_off_when_failed: false,
            wait_between_tries: None,
            timing: None,
            name: "Urgent".into(),
            detail: Some(TransitionDetail::default()),
            auto_concurrency: 1,
            batch_at_least: None,
            batch_at_most: None,
            per_thread: 1,
            priority: Priority::Number(5.0),
            runs: petritype::Runs::Thread,
            waits_for_launch: false,
            real_time_limit: Some(300.0),
            group: None,
            binding_function: None,
            guard: None,
            placement_function: None,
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

    /// `inline`, `waits_for_launch` and `real_time_limit`, which the
    /// protocol always sends, are refused when left out, naming each.
    #[test]
    fn a_transition_without_inline_waits_for_launch_or_its_real_time_limit_is_refused() {
        let plain = to_value(&Transition {
            net_time_deadline: None,
            tries: 1,
            switched_off_when_failed: false,
            wait_between_tries: None,
            timing: None,
            name: "Plain".into(),
            detail: Some(TransitionDetail::default()),
            auto_concurrency: 1,
            batch_at_least: None,
            batch_at_most: None,
            per_thread: 1,
            priority: Priority::Number(0.0),
            runs: petritype::Runs::Inline,
            waits_for_launch: false,
            real_time_limit: Some(300.0),
            group: None,
            binding_function: None,
            guard: None,
            placement_function: None,
            reads_external_state: None,
        });
        for field in ["runs", "waits_for_launch", "real_time_limit"] {
            refused_without::<Transition>(plain.clone(), field);
        }
    }

    /// Every transition carries `tries` and `switched_off_when_failed`, and
    /// a topology that leaves either out is refused, naming it; one of more
    /// than 1 try carries `wait_between_tries` in a timing's shape,
    /// `{"function": "doubling", "length": 1.0}` by default, read back as
    /// written.
    #[test]
    fn tries_are_always_written_and_their_wait_beside_more_than_one() {
        let one = Transition {
            net_time_deadline: None,
            tries: 1,
            switched_off_when_failed: false,
            wait_between_tries: None,
            timing: None,
            name: "Charge".into(),
            detail: Some(TransitionDetail::default()),
            auto_concurrency: 1,
            batch_at_least: None,
            batch_at_most: None,
            per_thread: 1,
            priority: Priority::Number(0.0),
            runs: petritype::Runs::Thread,
            waits_for_launch: false,
            real_time_limit: Some(300.0),
            group: None,
            binding_function: None,
            guard: None,
            placement_function: None,
            reads_external_state: None,
        };
        let written = to_value(&one);
        assert_eq!(written["tries"], json!(1));
        assert_eq!(written["switched_off_when_failed"], json!(false));
        assert!(written.get("wait_between_tries").is_none());
        for field in ["tries", "switched_off_when_failed"] {
            refused_without::<Transition>(written.clone(), field);
        }
        let three = Transition {
            tries: 3,
            switched_off_when_failed: true,
            wait_between_tries: Some(Timing::of(&petritype::Timing::doubling(
                std::time::Duration::from_secs(1),
            ))),
            ..one
        };
        let written = to_value(&three);
        assert_eq!(
            (
                &written["tries"],
                &written["switched_off_when_failed"],
                &written["wait_between_tries"]
            ),
            (
                &json!(3),
                &json!(true),
                &json!({"function": "doubling", "length": 1.0})
            )
        );
        let back: Transition = serde_json::from_value(written).unwrap();
        assert_eq!(back, three);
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
            autonomous: None,
            keys: Vec::new(),
            style: None,
            group: Some("Sorting".into()),
            capacity: None,
            minimum: None,
            quantity: None,
        };
        let sort = Transition {
            net_time_deadline: None,
            tries: 1,
            switched_off_when_failed: false,
            wait_between_tries: None,
            timing: None,
            name: "Sort".into(),
            detail: Some(TransitionDetail::default()),
            auto_concurrency: 1,
            batch_at_least: None,
            batch_at_most: None,
            per_thread: 1,
            priority: Priority::Number(0.0),
            runs: petritype::Runs::Inline,
            waits_for_launch: false,
            real_time_limit: Some(0.05),
            group: Some("Sorting".into()),
            binding_function: None,
            guard: None,
            placement_function: None,
            reads_external_state: None,
        };
        let topology = Topology {
            places: vec![sorted.clone()],
            transitions: vec![sort.clone()],
            arcs: Vec::new(),
            completion_criteria: Vec::new(),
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
                                    "runs": "inline", "waits_for_launch": false, "real_time_limit": 0.05, "tries": 1, "switched_off_when_failed": false, "group": "Sorting"}],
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
    /// reach on an arc that does not take is read as it stands, though the
    /// libraries refuse one when a net is built, and `"mutate"` and
    /// `"snapshot"`, which no arc of this version says, are words this
    /// version does not know, kept and written back unchanged.
    #[test]
    fn an_arc_reads_its_reaches_and_passes_over_a_field_it_does_not_know() {
        let orders_in = Reach {
            place: "Orders In".into(),
            count: None,
            at_least: None,
            at_most: None,
            passes_on: None,
            removes: None,
            removes_at_least: None,
            removes_at_most: None,
        };
        let value = json!({"name": "field", "place": "Field", "transition": "Hand Over",
                           "direction": "in", "does": "mutate", "count": 1,
                           "reaches": [{"place": "Orders In"}], "aim": {"at": 3}});
        let arc: TopologyArc = serde_json::from_value(value).unwrap();
        assert_eq!(arc.reaches, std::slice::from_ref(&orders_in));
        assert_eq!(arc.does, Some(Does::Other("mutate".to_owned())));
        assert_eq!(
            to_value(&arc),
            json!({"name": "field", "place": "Field", "transition": "Hand Over",
                   "direction": "in", "does": "mutate", "count": 1,
                   "reaches": [{"place": "Orders In"}]})
        );
        let read: TopologyArc = serde_json::from_value(json!({"name": "field",
            "place": "Field", "transition": "Look", "direction": "in",
            "does": "read", "reaches": [{"place": "Orders In"}]}))
        .unwrap();
        assert_eq!(read.does, Some(Does::Read));
        assert_eq!(read.reaches, [orders_in], "a reach on a read is read");
        let value = json!({"name": "promotions", "place": "Promotions",
                           "transition": "Price Order", "direction": "in",
                           "does": "snapshot", "list_of": "all", "at_least": 0});
        let snapshot: TopologyArc = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(snapshot.does, Some(Does::Other("snapshot".to_owned())));
        assert_eq!(to_value(&snapshot), value, "written back unchanged");
        let plain: TopologyArc = serde_json::from_value(json!({"name": "field",
            "place": "Field", "transition": "Hand Over", "direction": "in",
            "does": "take"}))
        .unwrap();
        assert!(plain.reaches.is_empty());
        assert!(
            to_value(&plain).get("reaches").is_none(),
            "written only when there are some"
        );
    }

    /// An arc of every token writes its least beside `"all"`, 0 included,
    /// and an arc of a list its number, 1 included; what an arc does that
    /// this version does not know is kept as written; a `list_of` is a
    /// number of 1 or more or `"all"` and nothing else, and a `count` a
    /// number or as many as an arc took, never `"all"`.
    #[test]
    fn a_list_of_is_a_number_or_all_with_its_least() {
        let reset: TopologyArc = serde_json::from_value(json!({"name": "cars",
            "place": "Waiting", "transition": "Go", "direction": "in", "does": "take",
            "list_of": "all", "at_least": 0}))
        .unwrap();
        assert_eq!(
            (reset.list_of, reset.count.clone(), reset.at_least.clone()),
            (Some(ListOf::All), None, Some(BindingBound::Number(0)))
        );
        assert_eq!(to_value(&reset)["list_of"], json!("all"));
        assert_eq!(to_value(&reset)["at_least"], json!(0));
        let one: TopologyArc = serde_json::from_value(json!({"name": "car",
            "place": "Waiting", "transition": "Go", "direction": "in", "does": "read",
            "list_of": 1}))
        .unwrap();
        assert_eq!(one.list_of, Some(ListOf::Number(1)));
        assert_eq!(to_value(&one)["list_of"], json!(1), "a 1 written back");
        let glance: TopologyArc = serde_json::from_value(json!({"name": "book",
            "place": "Shelf", "transition": "Glance", "direction": "in", "does": "glance",
            "list_of": 2}))
        .unwrap();
        assert_eq!(glance.does, Some(Does::Other("glance".into())));
        assert_eq!(glance.list_of, Some(ListOf::Number(2)));
        assert_eq!(
            to_value(&glance)["does"],
            json!("glance"),
            "written back as it was"
        );
        for list_of in [json!("some"), json!(0), json!(-1), json!(1.5), json!([1])] {
            let arc = json!({"name": "book", "place": "Shelf", "transition": "Glance",
                             "direction": "in", "does": "take", "list_of": list_of});
            assert!(
                serde_json::from_value::<TopologyArc>(arc).is_err(),
                "{list_of}"
            );
        }
        for count in [json!("all"), json!("some"), json!(-1)] {
            let arc = json!({"name": "calm", "place": "Shelf", "transition": "Glance",
                             "direction": "in", "does": "inhibit", "count": count});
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

    /// `cancels_reserved` is read as `true` on an arc that takes and on one
    /// whose `does` this version does not know, and written back after
    /// `reaches`; it is refused on an output arc, on an arc that reads or
    /// inhibits, and as `false`, naming the arc.
    #[test]
    fn cancels_reserved_is_read_on_an_arc_that_takes_and_refused_elsewhere() {
        let place = json!([{"name": "Sea", "type_name": "Net", "serializable": true}]);
        let arc = |direction: &str, does: Option<&str>, fields: Value| {
            let mut arc = json!({"name": "ship", "place": "Sea", "transition": "Scrap",
                                 "direction": direction});
            if let Some(does) = does {
                arc["does"] = json!(does);
            }
            arc.as_object_mut()
                .unwrap()
                .extend(fields.as_object().unwrap().clone());
            arc
        };
        for does in ["take", "dock"] {
            let taking = arc(
                "in",
                Some(does),
                json!({"reaches": [{"place": "Deck"}], "cancels_reserved": true}),
            );
            let read: Topology =
                serde_json::from_value(shaped(place.clone(), json!([taking.clone()]))).unwrap();
            assert_eq!(read.arcs[0].cancels_reserved, Some(true), "{does}");
            let written = serde_json::to_string(&read.arcs[0]).unwrap();
            assert!(
                written.ends_with(r#""reaches":[{"place":"Deck"}],"cancels_reserved":true}"#),
                "{written}"
            );
        }
        let plain: Topology = serde_json::from_value(shaped(
            place.clone(),
            json!([arc("in", Some("take"), json!({}))]),
        ))
        .unwrap();
        assert_eq!(plain.arcs[0].cancels_reserved, None);
        assert!(
            !serde_json::to_string(&plain)
                .unwrap()
                .contains("cancels_reserved")
        );
        for (arc, refused) in [
            (
                arc("out", None, json!({"count": 1, "cancels_reserved": true})),
                "output arc \"ship\" of transition \"Scrap\" carries `cancels_reserved`, which only \
                 an arc that takes declares, which the protocol refuses there",
            ),
            (
                arc("in", Some("read"), json!({"cancels_reserved": true})),
                "input arc \"ship\" of transition \"Scrap\" carries `cancels_reserved` and reads: \
                 only an arc that takes cancels what is reserved in the nets of the tokens it \
                 takes, which the protocol refuses there",
            ),
            (
                arc(
                    "in",
                    Some("inhibit"),
                    json!({"count": 1, "cancels_reserved": true}),
                ),
                "input arc \"ship\" of transition \"Scrap\" carries `cancels_reserved` and \
                 inhibits: only an arc that takes cancels what is reserved in the nets of the \
                 tokens it takes, which the protocol refuses there",
            ),
            (
                arc("in", Some("take"), json!({"cancels_reserved": false})),
                "input arc \"ship\" of transition \"Scrap\" carries `cancels_reserved: false`, \
                 which the protocol writes only as true, where an arc takes and cancels what is \
                 reserved, which the protocol refuses there",
            ),
        ] {
            assert_eq!(refusal(shaped(place.clone(), json!([arc]))), refused);
        }
    }

    /// `chosen_by` is read as `"binding_function"` on an arc that takes, of
    /// one token, a number or all, and on one whose `does` this version
    /// does not know, and written back after `cancels_reserved`; it is
    /// refused on an output arc, on an arc that reads or inhibits, and as
    /// any other word, naming the arc, as the Python library's reader
    /// refuses it (PROTOCOL.md §5.1).
    #[test]
    fn chosen_by_is_read_on_an_arc_that_takes_and_refused_elsewhere() {
        let place = json!([{"name": "A", "type_name": "u32", "serializable": true}]);
        let arc = |direction: &str, does: Option<&str>, fields: Value| {
            let mut arc = json!({"name": "a", "place": "A", "transition": "Merge",
                                 "direction": direction});
            if let Some(does) = does {
                arc["does"] = json!(does);
            }
            arc.as_object_mut()
                .unwrap()
                .extend(fields.as_object().unwrap().clone());
            arc
        };
        for (does, fields) in [
            ("take", json!({"chosen_by": "binding_function"})),
            (
                "take",
                json!({"list_of": 2, "chosen_by": "binding_function"}),
            ),
            (
                "take",
                json!({"list_of": "all", "at_least": 0, "chosen_by": "binding_function"}),
            ),
            ("dock", json!({"chosen_by": "binding_function"})),
        ] {
            let taking = arc("in", Some(does), fields);
            let read: Topology =
                serde_json::from_value(shaped(place.clone(), json!([taking.clone()]))).unwrap();
            assert_eq!(
                read.arcs[0].chosen_by.as_deref(),
                Some("binding_function"),
                "{taking}"
            );
            assert_eq!(to_value(&read.arcs[0]), taking);
        }
        let both = arc(
            "in",
            Some("take"),
            json!({"cancels_reserved": true, "chosen_by": "binding_function"}),
        );
        let read: Topology = serde_json::from_value(shaped(place.clone(), json!([both]))).unwrap();
        assert!(
            serde_json::to_string(&read.arcs[0])
                .unwrap()
                .ends_with(r#""cancels_reserved":true,"chosen_by":"binding_function"}"#)
        );
        let plain: Topology = serde_json::from_value(shaped(
            place.clone(),
            json!([arc("in", Some("take"), json!({}))]),
        ))
        .unwrap();
        assert_eq!(plain.arcs[0].chosen_by, None);
        assert!(!serde_json::to_string(&plain).unwrap().contains("chosen_by"));
        for (arc, refused) in [
            (
                arc(
                    "out",
                    None,
                    json!({"count": 1, "chosen_by": "binding_function"}),
                ),
                "output arc \"a\" of transition \"Merge\" carries `chosen_by`: a binding \
                 function decides only arcs that take, which the protocol refuses there",
            ),
            (
                arc("in", Some("read"), json!({"chosen_by": "binding_function"})),
                "input arc \"a\" of transition \"Merge\" carries `chosen_by` and reads: a \
                 binding function decides only arcs that take, which the protocol refuses there",
            ),
            (
                arc(
                    "in",
                    Some("inhibit"),
                    json!({"count": 1, "chosen_by": "binding_function"}),
                ),
                "input arc \"a\" of transition \"Merge\" carries `chosen_by` and inhibits: a \
                 binding function decides only arcs that take, which the protocol refuses there",
            ),
            (
                arc("in", Some("take"), json!({"chosen_by": "guard"})),
                "input arc \"a\" of transition \"Merge\" carries `chosen_by: \"guard\"`, where \
                 the protocol writes only \"binding_function\", which the protocol refuses there",
            ),
        ] {
            assert_eq!(refusal(shaped(place.clone(), json!([arc]))), refused);
        }
    }

    /// A transition's `binding_function` is written in its shape only where
    /// it has one, after `group` and before `guard`, and read back; one
    /// whose members do not fit its function refuses the topology.
    #[test]
    fn a_binding_function_is_written_only_where_there_is_one_and_read_back() {
        let transition = |binding: Option<Value>| {
            let mut transition = json!({"name": "Merge", "auto_concurrency": 1, "per_thread": 1,
                                        "priority": 0.0, "runs": "inline",
                                        "waits_for_launch": false, "real_time_limit": 300.0,
                                        "group": "Yard", "guard": {"function": "fits"},
                                        "tries": 1, "switched_off_when_failed": false});
            if let Some(binding) = binding {
                transition["binding_function"] = binding;
            }
            transition
        };
        let topology = |binding: Option<Value>| {
            json!({"places": [], "transitions": [transition(binding)], "arcs": [],
                   "tie_break": "first_declared"})
        };
        let shares = json!({"function": "even_shares", "arcs": []});
        let read: Topology = serde_json::from_value(topology(Some(shares))).unwrap();
        assert_eq!(
            read.transitions[0].binding_function,
            Some(BindingFunction::EvenShares { arcs: Vec::new() })
        );
        let written = serde_json::to_string(&read.transitions[0]).unwrap();
        assert!(
            written.contains(
                r#""group":"Yard","binding_function":{"function":"even_shares","arcs":[]},"guard":"#
            ),
            "{written}"
        );
        let plain: Topology = serde_json::from_value(topology(None)).unwrap();
        assert_eq!(plain.transitions[0].binding_function, None);
        assert!(
            !serde_json::to_string(&plain)
                .unwrap()
                .contains("binding_function")
        );
        let refused = refusal(topology(Some(
            json!({"function": "heaviest_two", "arc": "a"}),
        )));
        assert!(
            refused.contains("binding function \"heaviest_two\" has no \"arc\""),
            "{refused}"
        );
    }

    /// A topology whose input arc leaves out `does`, an inhibitor arc's
    /// `count`, or, for a `list_of` of `"all"`, `at_least`, all of which
    /// the protocol always sends for such an arc, is refused, naming the
    /// field and the arc. An output arc carries none of them, and an arc
    /// that takes or reads with neither `list_of` nor `count` is an arc of
    /// one token.
    #[test]
    fn an_input_arc_without_what_the_protocol_always_sends_for_it_is_refused() {
        let place = json!([{"name": "Lot", "type_name": "Car", "serializable": true}]);
        let reset = json!({"name": "cars", "place": "Lot", "transition": "Go",
                           "direction": "in", "does": "take", "list_of": "all", "at_least": 0});
        let calm = json!({"name": "calm", "place": "Lot", "transition": "Go",
                          "direction": "in", "does": "inhibit", "count": 1});
        let out = json!({"name": "gone", "place": "Lot", "transition": "Go", "direction": "out",
                         "count": 1});
        let whole: Topology = serde_json::from_value(shaped(
            place.clone(),
            json!([reset.clone(), calm.clone(), out]),
        ))
        .unwrap();
        assert_eq!(whole.arcs.len(), 3, "an output arc needs none of them");
        for (arc, field) in [(&reset, "does"), (&reset, "at_least"), (&calm, "count")] {
            let mut arc = arc.clone();
            arc.as_object_mut().unwrap().remove(field);
            let name = arc["name"].clone();
            let refused = refusal(shaped(place.clone(), json!([arc])));
            assert!(
                refused.contains(&format!(
                    "missing field `{field}` on input arc {name} of transition \"Go\""
                )),
                "{refused}"
            );
        }
        let plain = json!([{"name": "car", "place": "Lot", "transition": "Go",
                            "direction": "in", "does": "take"},
                           {"name": "look", "place": "Lot", "transition": "Go",
                            "direction": "in", "does": "read"}]);
        let plain: Topology = serde_json::from_value(shaped(place, plain))
            .expect("at_least only where the list_of is \"all\", and no list_of for one token");
        assert_eq!(
            plain.arcs.iter().map(|arc| arc.list_of).collect::<Vec<_>>(),
            [None, None]
        );
    }

    /// An arc that takes `"all"` carries its limits, each a number or a net
    /// parameter, and writes them back; on every other arc a most, or a limit
    /// that is a parameter, is refused, naming the arc.
    #[test]
    fn the_limits_of_an_arc_that_takes_all_are_read_and_written_and_refused_on_another() {
        let place = json!([{"name": "In", "type_name": "Case", "serializable": true}]);
        let arc = |fields: Value| {
            let mut arc = json!({"name": "x", "place": "In", "transition": "T",
                                 "direction": "in"});
            arc.as_object_mut()
                .unwrap()
                .extend(fields.as_object().unwrap().clone());
            arc
        };
        for limits in [
            json!({"at_least": 0}),
            json!({"at_least": 0, "at_most": 5}),
            json!({"at_least": {"parameter": "few"}, "at_most": {"parameter": "load"}}),
        ] {
            let mut written = arc(json!({"does": "take", "list_of": "all"}));
            written
                .as_object_mut()
                .unwrap()
                .extend(limits.as_object().unwrap().clone());
            let read: Topology =
                serde_json::from_value(shaped(place.clone(), json!([written.clone()]))).unwrap();
            assert_eq!(to_value(&read.arcs[0]), written);
        }
        // An arc that does what this version does not know is not judged.
        let unknown = arc(json!({"does": "sift", "at_most": 3}));
        let read: Topology =
            serde_json::from_value(shaped(place.clone(), json!([unknown.clone()]))).unwrap();
        assert_eq!(to_value(&read.arcs[0]), unknown);
        let alone = "only an arc that takes all carries an `at_most`, or a limit that is a net \
                     parameter";
        let number = "the most of an input arc is a number of 1 or more, or a net parameter";
        for (fields, why) in [
            (
                json!({"does": "take", "at_most": 5}),
                format!("an `at_most` of 5: {alone}"),
            ),
            (
                json!({"does": "take", "list_of": 3, "at_most": 3}),
                format!("an `at_most` of 3: {alone}"),
            ),
            (
                json!({"does": "read", "list_of": "all", "at_least": 0, "at_most": 5}),
                format!("an `at_most` of 5: {alone}"),
            ),
            (
                json!({"does": "read", "list_of": "all", "at_least": {"parameter": "few"}}),
                format!("an `at_least` of the parameter \"few\": {alone}"),
            ),
            (
                json!({"does": "inhibit", "count": 1, "at_most": 5}),
                format!("an `at_most` of 5: {alone}"),
            ),
            (
                json!({"does": "take", "list_of": "all", "at_least": 0, "at_most": 0}),
                format!("an `at_most` of 0: {number}"),
            ),
            (
                json!({"does": "take", "list_of": "all", "at_least": 0, "at_most": "any"}),
                format!("an `at_most` of any: {number}"),
            ),
            (
                json!({"does": "take", "list_of": "all", "at_least": 0,
                       "at_most": {"as_many_as": "y"}}),
                format!("an `at_most` of as many as \"y\": {number}"),
            ),
            (
                json!({"does": "take", "list_of": "all", "at_least": 6, "at_most": 5}),
                "a least of 6 above a most of 5".to_owned(),
            ),
        ] {
            assert_eq!(
                refusal(shaped(place.clone(), json!([arc(fields)]))),
                format!(
                    "input arc \"x\" of transition \"T\" carries {why}, which the protocol \
                     refuses there"
                )
            );
        }
        for limits in [
            json!({"at_least": 0, "at_most": {"parameter": "load"}}),
            json!({"at_least": {"parameter": "few"}, "at_most": 5}),
        ] {
            let mut out = json!({"name": "x", "place": "In", "transition": "T",
                                 "direction": "out"});
            out.as_object_mut()
                .unwrap()
                .extend(limits.as_object().unwrap().clone());
            assert_eq!(
                refusal(shaped(place.clone(), json!([out]))),
                "output arc \"x\" of transition \"T\" carries a limit that is a net parameter: \
                 an output arc's range is of numbers, which the protocol refuses there"
            );
        }
        let entry = json!({"place": "Notes", "at_least": 0, "at_most": {"parameter": "load"}});
        let reaching = arc(json!({"does": "take", "reaches": [entry]}));
        let refused = refusal(shaped(place, json!([reaching])));
        assert!(
            refused.contains("a reach entry for \"Notes\" with a most that is a net parameter"),
            "{refused}"
        );
    }

    /// An arc that takes or reads says how many with `list_of`, never
    /// `count`, and only it carries a `list_of`: a `count` on it, or a
    /// `list_of` on an inhibitor or an output arc, is refused, naming the
    /// arc.
    #[test]
    fn a_count_on_an_arc_that_takes_or_reads_is_refused_as_a_list_of_elsewhere() {
        let place = json!([{"name": "Lot", "type_name": "Car", "serializable": true}]);
        let arc = |direction: &str, does: Option<&str>, fields: Value| {
            let mut arc = json!({"name": "car", "place": "Lot", "transition": "Go",
                                 "direction": direction});
            if let Some(does) = does {
                arc["does"] = json!(does);
            }
            arc.as_object_mut()
                .unwrap()
                .extend(fields.as_object().unwrap().clone());
            arc
        };
        for (arc, refused) in [
            (
                arc("in", Some("take"), json!({"count": 1})),
                "input arc \"car\" of transition \"Go\" carries a `count`, which an arc that \
                 takes or reads declares as `list_of`, which the protocol refuses there",
            ),
            (
                arc("in", Some("read"), json!({"count": 2})),
                "input arc \"car\" of transition \"Go\" carries a `count`, which an arc that \
                 takes or reads declares as `list_of`, which the protocol refuses there",
            ),
            (
                arc("in", Some("inhibit"), json!({"count": 1, "list_of": 1})),
                "inhibitor arc \"car\" of transition \"Go\" carries a `list_of`, which the \
                 protocol refuses there",
            ),
            (
                arc("out", None, json!({"count": 1, "list_of": 1})),
                "output arc \"car\" of transition \"Go\" carries a `list_of`, which the \
                 protocol refuses there",
            ),
        ] {
            let why = refusal(shaped(place.clone(), json!([arc])));
            assert!(why.contains(refused), "{why}");
        }
        let unknown = arc("in", Some("glance"), json!({"count": 2}));
        serde_json::from_value::<Topology>(shaped(place, json!([unknown])))
            .expect("an arc of a kind this version does not know is read as it stands");
    }

    /// Every output arc carries either `count` or both `at_least` and
    /// `at_most`, in their shapes, and `passes_on` where it passes tokens
    /// on: each is read and written back as it was.
    #[test]
    fn an_output_arc_reads_and_writes_what_it_declares() {
        let out = |fields: Value| {
            let mut arc = json!({"name": "shelf", "place": "Shelf", "transition": "Stock",
                                 "direction": "out"});
            arc.as_object_mut()
                .unwrap()
                .extend(fields.as_object().unwrap().clone());
            arc
        };
        for (fields, count, at_least, at_most, passes_on) in [
            (
                json!({"count": 1}),
                Some(Count::Number(1)),
                None,
                None,
                None,
            ),
            (
                json!({"count": 3}),
                Some(Count::Number(3)),
                None,
                None,
                None,
            ),
            (
                json!({"count": {"as_many_as": "parcels"}, "passes_on": "parcels"}),
                Some(Count::AsManyAs("parcels".into())),
                None,
                None,
                Some("parcels"),
            ),
            (
                json!({"at_least": 0, "at_most": 1}),
                None,
                Some(0),
                Some(AtMost::Number(1)),
                None,
            ),
            (
                json!({"at_least": 1, "at_most": "any"}),
                None,
                Some(1),
                Some(AtMost::Any),
                None,
            ),
            (
                json!({"at_least": 0, "at_most": {"as_many_as": "parcels"},
                       "passes_on": "parcels"}),
                None,
                Some(0),
                Some(AtMost::AsManyAs("parcels".into())),
                Some("parcels"),
            ),
        ] {
            let value = out(fields);
            let arc: TopologyArc =
                serde_json::from_value(shaped(json!([]), json!([value.clone()])))
                    .map(|topology: Topology| topology.arcs[0].clone())
                    .unwrap();
            assert_eq!(
                (
                    arc.count.clone(),
                    arc.at_least.clone(),
                    arc.at_most.clone(),
                    arc.passes_on.as_deref()
                ),
                (
                    count,
                    at_least.map(BindingBound::Number),
                    at_most,
                    passes_on
                ),
                "{value}"
            );
            assert_eq!(to_value(&arc), value, "written back as it was");
        }
    }

    /// An output arc that carries neither form, both, or a number or a word
    /// it may not carry is refused, naming the arc, as an input arc's count
    /// that is no number of tokens is; and an input arc may not carry a
    /// count that follows another arc.
    #[test]
    fn an_output_arc_that_declares_neither_or_another_shape_is_refused() {
        let place = json!([{"name": "Shelf", "type_name": "u32", "serializable": true}]);
        let out = |fields: Value| {
            let mut arc = json!({"name": "shelf", "place": "Shelf", "transition": "Stock",
                                 "direction": "out"});
            arc.as_object_mut()
                .unwrap()
                .extend(fields.as_object().unwrap().clone());
            arc
        };
        for (fields, says) in [
            (
                json!({}),
                "carries neither `count` nor both `at_least` and `at_most`",
            ),
            (json!({"at_least": 0}), "carries neither"),
            (json!({"at_most": 2}), "carries neither"),
            (
                json!({"count": 1, "at_least": 0, "at_most": 1}),
                "both a count and a range",
            ),
            (json!({"count": "all"}), "a count is a number"),
            (json!({"count": 0}), "a count of 0"),
            (json!({"at_least": 0, "at_most": 0}), "a most of 0"),
            (json!({"count": "some"}), "a count is a number"),
            (json!({"count": {"as_many": "x"}}), "a count is a number"),
            (
                json!({"at_least": 0, "at_most": "lots"}),
                "a most is a number",
            ),
            (
                json!({"at_least": -1, "at_most": 1}),
                "a least is a number of 0 or more",
            ),
        ] {
            let refused = refusal(shaped(place.clone(), json!([out(fields.clone())])));
            assert!(refused.contains(says), "{fields}: {refused}");
            if !says.starts_with("a count is")
                && !says.starts_with("a most is")
                && !says.starts_with("a least is")
            {
                assert!(
                    refused.contains("output arc \"shelf\" of transition \"Stock\""),
                    "{refused}"
                );
            }
        }
        let follows = json!([{"name": "n", "place": "Shelf", "transition": "Stock",
                              "direction": "in", "does": "take",
                              "count": {"as_many_as": "m"}}]);
        let refused = refusal(shaped(place, follows));
        assert!(
            refused.contains(
                "input arc \"n\" of transition \"Stock\" carries a count of as many as \"m\""
            ),
            "{refused}"
        );
    }

    /// An output arc or a reach entry whose least is above its most, where
    /// the most is a number, is refused, naming the arc and the entry: no
    /// firing could keep to it. A reach entry's most of 0 is refused
    /// whatever its least. A least equal to its most is read, and so is any
    /// least beside a most of `"any"` or one that follows an input arc.
    #[test]
    fn a_least_above_a_numeric_most_is_refused() {
        let place = json!([{"name": "Stop", "type_name": "Net", "serializable": false,
                            "nested": true, "autonomous": true}]);
        let output = |at_least: u32, at_most: Value| {
            json!({"name": "shelf", "place": "Stop", "transition": "Board",
                   "direction": "out", "at_least": at_least, "at_most": at_most})
        };
        let reaching = |at_least: u32, at_most: Value| {
            json!({"name": "bus", "place": "Stop", "transition": "Board", "direction": "in",
                   "does": "take",
                   "reaches": [{"place": "Seats", "at_least": at_least, "at_most": at_most}]})
        };
        let entry = "input arc \"bus\" of transition \"Board\" carries a reach entry for \"Seats\" \
                     with";
        for (arc, says) in [
            (
                output(3, json!(2)),
                "output arc \"shelf\" of transition \"Board\" carries a least of 3 above a most \
                 of 2"
                    .to_owned(),
            ),
            (
                reaching(3, json!(2)),
                format!("{entry} a least of 3 above a most of 2"),
            ),
            (
                reaching(1, json!(0)),
                format!("{entry} a most of 0, which the protocol no longer sends"),
            ),
            (
                reaching(0, json!(0)),
                format!("{entry} a most of 0, which the protocol no longer sends"),
            ),
        ] {
            let refused = refusal(shaped(place.clone(), json!([arc])));
            assert!(refused.contains(&says), "{refused}");
        }
        let follows = json!({"as_many_as": "bus"});
        for arc in [
            output(2, json!(2)),
            output(5, json!("any")),
            output(5, follows.clone()),
            reaching(2, json!(2)),
            reaching(5, json!("any")),
            reaching(5, follows.clone()),
        ] {
            let read: Topology = serde_json::from_value(shaped(place.clone(), json!([arc])))
                .unwrap_or_else(|error| panic!("{error}"));
            assert_eq!(read.arcs.len(), 1);
        }
    }

    /// Each reach entry is an object, its place with what it declares in
    /// an output arc's words: read and written back as it was. An entry
    /// that is a name alone, or that declares a count and a range, half a
    /// range, a count of 0 or a most of 0, is refused. What it removes is
    /// `a_reach_entry_tells_what_its_transition_function_removes`.
    #[test]
    fn a_reach_entry_is_an_object_in_an_output_arc_s_words() {
        let place = json!([{"name": "Stop", "type_name": "Net", "serializable": false,
                            "nested": true, "autonomous": true}]);
        let arc = |reaches: Value| {
            json!([{"name": "bus", "place": "Stop", "transition": "Board", "direction": "in",
                    "does": "take", "reaches": reaches}])
        };
        let entries = json!([
            {"place": "Seats", "count": {"as_many_as": "rider"}, "passes_on": "rider"},
            {"place": "Notes", "count": 2},
            {"place": "Door", "at_least": 0, "at_most": 1},
            {"place": "Log", "at_least": 1, "at_most": "any"},
            {"place": "Spare"},
        ]);
        let topology: Topology =
            serde_json::from_value(shaped(place.clone(), arc(entries.clone()))).unwrap();
        let reaches = &topology.arcs[0].reaches;
        assert_eq!(
            reaches[0],
            Reach {
                place: "Seats".into(),
                count: Some(Count::AsManyAs("rider".into())),
                at_least: None,
                at_most: None,
                passes_on: Some("rider".into()),
                removes: None,
                removes_at_least: None,
                removes_at_most: None,
            }
        );
        assert_eq!(
            (reaches[2].at_least, reaches[2].at_most.clone()),
            (Some(0), Some(AtMost::Number(1))),
            "a range"
        );
        assert_eq!(
            reaches[4],
            Reach {
                place: "Spare".into(),
                count: None,
                at_least: None,
                at_most: None,
                passes_on: None,
                removes: None,
                removes_at_least: None,
                removes_at_most: None,
            }
        );
        assert_eq!(to_value(&topology.arcs[0])["reaches"], entries);
        for (entries, says) in [
            (json!(["Seats"]), "invalid type: string"),
            (json!([{"count": 1}]), "missing field `place`"),
            (
                json!([{"place": "Seats", "count": 1, "at_least": 0, "at_most": 1}]),
                "both a count and a range",
            ),
            (
                json!([{"place": "Seats", "at_least": 1}]),
                "a least with no most",
            ),
            (
                json!([{"place": "Seats", "at_most": 1}]),
                "a most with no least",
            ),
            (json!([{"place": "Seats", "count": 0}]), "a count of 0"),
            (
                json!([{"place": "Seats", "at_least": 0, "at_most": 0}]),
                "a most of 0, which the protocol no longer sends: an entry where the transition \
                 function puts none states a removal alone",
            ),
            (
                json!([{"place": "Seats", "count": "all"}]),
                "a count is a number or {\"as_many_as\": an arc}, not \"all\"",
            ),
        ] {
            let refused = refusal(shaped(place.clone(), arc(entries.clone())));
            assert!(refused.contains(says), "{entries}: {refused}");
        }
    }

    /// A reach entry tells what its transition function removes there,
    /// where it states it: `removes`, an exact number, or
    /// `removes_at_least` and `removes_at_most`, a number or `"any"`, read
    /// and written back beside what it puts. An entry with no removal
    /// carries none of the three. A removal of 0 or with a most of 0, both
    /// forms at once, half a range, a least above a numeric most, or a most
    /// that follows an input arc is refused, naming the entry.
    #[test]
    fn a_reach_entry_tells_what_its_transition_function_removes() {
        let place = json!([{"name": "Rank", "type_name": "Net", "serializable": false,
                            "nested": true, "autonomous": true}]);
        let arc = |reaches: Value| {
            json!([{"name": "taxi", "place": "Rank", "transition": "Change shift",
                    "direction": "in", "does": "take", "reaches": reaches}])
        };
        let entries = json!([
            {"place": "Driver", "count": 1, "removes": 1},
            {"place": "Log", "removes_at_least": 0, "removes_at_most": 2},
            {"place": "Seats", "at_least": 0, "at_most": 2, "removes_at_least": 1,
             "removes_at_most": "any"},
            {"place": "Notes"},
        ]);
        let topology: Topology =
            serde_json::from_value(shaped(place.clone(), arc(entries.clone()))).unwrap();
        let reaches = &topology.arcs[0].reaches;
        let removal = |at: usize| {
            (
                reaches[at].removes,
                reaches[at].removes_at_least,
                reaches[at].removes_at_most.clone(),
            )
        };
        assert_eq!(removal(0), (Some(1), None, None));
        assert_eq!(removal(1), (None, Some(0), Some(AtMost::Number(2))));
        assert_eq!(removal(2), (None, Some(1), Some(AtMost::Any)));
        assert_eq!(removal(3), (None, None, None));
        assert_eq!(to_value(&topology.arcs[0])["reaches"], entries);
        let entry = "input arc \"taxi\" of transition \"Change shift\" carries a reach entry for \
                     \"Log\" with";
        for (removal, says) in [
            (json!({"removes": 0}), "a removal of 0"),
            (
                json!({"removes_at_least": 0, "removes_at_most": 0}),
                "a removal's most of 0",
            ),
            (
                json!({"removes": 1, "removes_at_least": 0, "removes_at_most": 1}),
                "both an exact removal and a range",
            ),
            (
                json!({"removes_at_least": 1}),
                "a removal's least with no most",
            ),
            (
                json!({"removes_at_most": "any"}),
                "a removal's most with no least",
            ),
            (
                json!({"removes_at_least": 3, "removes_at_most": 2}),
                "a removal with a least of 3 above a most of 2",
            ),
            (
                json!({"removes_at_least": 0, "removes_at_most": {"as_many_as": "taxi"}}),
                "a removal's most of as many as \"taxi\": a removal is a number or \"any\"",
            ),
        ] {
            let mut entry_json = removal.clone();
            entry_json["place"] = json!("Log");
            let refused = refusal(shaped(place.clone(), arc(json!([entry_json]))));
            assert!(
                refused.contains(&format!("{entry} {says}")),
                "{removal}: {refused}"
            );
        }
    }

    /// A place carries its own `capacity` and `minimum` exactly where it
    /// declares them, a port listed under its subnet place too: read and
    /// written back.
    #[test]
    fn a_place_carries_its_limits_where_it_declares_them() {
        let places = json!([
            {"name": "Shelf", "type_name": "u32", "serializable": true, "capacity": 3},
            {"name": "Float", "type_name": "u32", "serializable": true, "capacity": 4,
             "minimum": 2},
            {"name": "Plain", "type_name": "u32", "serializable": true},
            {"name": "Kiln", "type_name": "", "subnet": true, "autonomous": true,
             "ports": [{"name": "Hatch", "type_name": "u32", "serializable": true,
                        "capacity": 1}]},
        ]);
        let topology: Topology = serde_json::from_value(shaped(places.clone(), json!([]))).unwrap();
        let limits: Vec<(Option<u32>, Option<u32>)> = topology
            .places
            .iter()
            .map(|place| (place.capacity, place.minimum))
            .collect();
        assert_eq!(
            limits,
            [
                (Some(3), None),
                (Some(4), Some(2)),
                (None, None),
                (None, None)
            ]
        );
        assert_eq!(
            topology.places[3].ports.as_ref().unwrap()[0].capacity,
            Some(1)
        );
        assert_eq!(to_value(&topology)["places"], places);
    }

    /// A topology whose place leaves out what the protocol always sends for
    /// it is refused, naming the field and the place: `serializable` on a
    /// place that is not a subnet place, a port among a subnet place's
    /// `ports` included; `autonomous` on a place that holds nets; and a
    /// subnet place's `ports`.
    #[test]
    fn a_place_without_what_the_protocol_always_sends_for_it_is_refused() {
        let plain = json!({"name": "Lot", "type_name": "Car", "serializable": true});
        let nested = json!({"name": "Ships", "type_name": "Ship", "serializable": false,
                            "nested": true, "autonomous": true});
        let subnet = json!({"name": "Kiln", "type_name": "", "subnet": true,
                            "ports": [{"name": "Hatch", "type_name": "String", "serializable": true}],
                            "autonomous": true});
        let whole: Topology = serde_json::from_value(shaped(
            json!([plain.clone(), nested.clone(), subnet.clone()]),
            json!([]),
        ))
        .unwrap();
        assert_eq!(whole.places.len(), 3);
        for (place, field) in [
            (&plain, "serializable"),
            (&nested, "autonomous"),
            (&subnet, "autonomous"),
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

    /// A place with a capacity of 0, which could hold no token, is refused,
    /// naming the place, a port among a subnet place's `ports` included; a
    /// capacity of 1 is read.
    #[test]
    fn a_place_with_a_capacity_of_0_is_refused() {
        let shelf = |capacity: u32| {
            json!({"name": "Shelf", "type_name": "u32", "serializable": true,
                   "capacity": capacity})
        };
        let kiln = |capacity: u32| {
            json!({"name": "Kiln", "type_name": "", "subnet": true, "autonomous": true,
                   "ports": [{"name": "Hatch", "type_name": "u32", "serializable": true,
                              "capacity": capacity}]})
        };
        for (place, name) in [(shelf(0), "Shelf"), (kiln(0), "Hatch")] {
            let refused = refusal(shaped(json!([place]), json!([])));
            assert!(
                refused.contains(&format!("place {name:?} carries a capacity of 0")),
                "{refused}"
            );
        }
        let read: Topology =
            serde_json::from_value(shaped(json!([shelf(1), kiln(1)]), json!([]))).unwrap();
        assert_eq!(read.places[0].capacity, Some(1));
        assert_eq!(read.places[1].ports.as_ref().unwrap()[0].capacity, Some(1));
    }

    /// A topology of `transitions` alone, with no place and no arc.
    fn of_transitions(transitions: Value) -> Value {
        json!({"places": [], "transitions": transitions, "arcs": [], "tie_break": "first_declared"})
    }

    /// `Throw` as the protocol always sends a transition, with `fields`
    /// beside.
    fn throw(fields: Value) -> Value {
        let mut throw = json!({"name": "Throw", "detail": {"params": []}, "runs": "thread",
                               "waits_for_launch": false, "real_time_limit": 300.0,
                               "auto_concurrency": 1, "per_thread": 1, "priority": 0.0,
                               "tries": 1, "switched_off_when_failed": false});
        let throw_fields = throw.as_object_mut().unwrap();
        for (field, value) in fields.as_object().unwrap() {
            throw_fields.insert(field.clone(), value.clone());
        }
        throw
    }

    /// A batch transition's `batch_at_least` and `batch_at_most`, a number
    /// or `"any"`, are read and written back as they came: a least below
    /// its most, equal to it, or beside `"any"`.
    #[test]
    fn a_batch_transition_s_bounds_are_read_and_written_back() {
        for (least, most, read_most) in [
            (2, json!(3), BatchAtMost::Number(3)),
            (2, json!(2), BatchAtMost::Number(2)),
            (5, json!("any"), BatchAtMost::Any),
            (1 << 32, json!(1_u64 << 32), BatchAtMost::Number(1 << 32)),
            (
                (1 << 63) - 1,
                json!((1_u64 << 63) - 1),
                BatchAtMost::Number((1 << 63) - 1),
            ),
        ] {
            let topology = of_transitions(json!([throw(
                json!({"batch_at_least": least, "batch_at_most": most})
            )]));
            let read: Topology = serde_json::from_value(topology.clone()).unwrap();
            let throw = &read.transitions[0];
            assert_eq!(
                (throw.batch_at_least, throw.batch_at_most),
                (Some(least), Some(read_most))
            );
            assert_eq!(to_value(&read), topology);
        }
    }

    /// A transition that carries one of `batch_at_least` and
    /// `batch_at_most` without the other, a bound of 0, one past 2^63 - 1,
    /// one that is no whole number, or a least above a numeric most is refused, naming the
    /// transition where it is the transition's.
    #[test]
    fn a_batch_transition_s_bounds_are_refused_alone_at_0_too_large_or_the_least_above_the_most() {
        for (bounds, says) in [
            (
                json!({"batch_at_least": 2}),
                "missing field `batch_at_most` on transition \"Throw\", which the protocol \
                 always sends beside `batch_at_least`",
            ),
            (
                json!({"batch_at_most": 3}),
                "missing field `batch_at_least` on transition \"Throw\", which the protocol \
                 always sends beside `batch_at_most`",
            ),
            (
                json!({"batch_at_least": 4, "batch_at_most": 3}),
                "transition \"Throw\" carries a `batch_at_least` of 4 above a `batch_at_most` \
                 of 3, which the protocol refuses there",
            ),
            (
                json!({"batch_at_least": 0, "batch_at_most": 3}),
                "transition \"Throw\" carries a `batch_at_least` of 0, which the protocol \
                 refuses there: a bound of a batch is 1 or more",
            ),
            (
                json!({"batch_at_least": 2, "batch_at_most": 0}),
                "transition \"Throw\" carries a `batch_at_most` of 0, which the protocol \
                 refuses there: a bound of a batch is 1 or more",
            ),
            (
                json!({"batch_at_least": 1_u64 << 63, "batch_at_most": "any"}),
                "transition \"Throw\" has batch_at_least 9223372036854775808; it is a whole \
                 number, 9223372036854775807 or less",
            ),
            (
                json!({"batch_at_least": 2, "batch_at_most": 1_u64 << 63}),
                "transition \"Throw\" has batch_at_most 9223372036854775808; it is a whole \
                 number, 9223372036854775807 or less",
            ),
            (
                json!({"batch_at_least": u64::MAX, "batch_at_most": 1_u64 << 63}),
                "transition \"Throw\" has batch_at_least 18446744073709551615; it is a whole \
                 number, 9223372036854775807 or less",
            ),
            (
                json!({"batch_at_least": 2, "batch_at_most": "all"}),
                "a batch's most is a number or \"any\", not \"all\"",
            ),
            (
                json!({"batch_at_least": "2", "batch_at_most": 3}),
                "invalid type: string \"2\"",
            ),
            (
                json!({"batch_at_least": 2.0, "batch_at_most": 3}),
                "invalid type: floating point",
            ),
        ] {
            let refused = refusal(of_transitions(json!([throw(bounds.clone())])));
            assert!(refused.contains(says), "{bounds}: {refused}");
        }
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
