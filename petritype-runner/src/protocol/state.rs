//! The answer to `get_state`: the net's shape, its transitions, its
//! marking and its progress.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{Capacity, Does, FailureKind, Keys, OutrankedBy, PathStep, Topology};

/// The answer to `get_state` (PROTOCOL.md §5).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct State {
    /// Always 3 here ([`PROTOCOL_VERSION`](super::PROTOCOL_VERSION)).
    pub protocol_version: u32,
    /// `"rust"`.
    pub runtime: String,
    /// The loaded net's registered name; for an inner net, its name within
    /// the token that holds it (`""` for a bare net), and for a subnet, the
    /// name of its subnet place.
    pub net: String,
    /// See PROTOCOL.md §4; always 1 for an inner net.
    pub generation: u64,
    /// See PROTOCOL.md §4.
    pub marking_version: u64,
    /// See PROTOCOL.md §4.
    pub running: bool,
    /// The shape, by names.
    pub topology: Topology,
    /// Each transition's state, by name.
    pub transitions: BTreeMap<String, TransitionState>,
    /// The tokens.
    pub marking: Marking,
    /// Firing statistics kept by the runner.
    pub progress: Progress,
    /// The net's own firings whose functions the engine abandoned and which
    /// have not yet been told returned (§5, §6.3, since 2026-12-06).
    pub abandoned: Vec<AbandonedFiring>,
    /// The loaded net's capacity in threads and what of it is in use, the
    /// same in every net's state (§5, since 2026-12-07).
    pub capacity: Capacity,
    /// The inner net's path, for the state of an inner net (§12.3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<Vec<PathStep>>,
    /// The inner net's nested id, for the state of an inner net.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nested_id: Option<String>,
    /// The template that built the inner net, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    /// The firings in flight that hold the inner net, oldest first: each
    /// took or reads a token that carries it, at any depth. Absent when
    /// none does. The state is the net as it was at their launch.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held_by: Vec<Holder>,
}

/// A firing that holds a net or a token, as a `held_by` names it: in
/// flight, or its function, abandoned, still running.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Holder {
    /// The firing's id, in the net it is a firing of.
    pub firing: u64,
    /// Its transition's name, in that net.
    pub transition: String,
    /// That net's nested id, when it is not the loaded net.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nested_id: Option<String>,
}

/// One transition's state (PROTOCOL.md §5.2).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TransitionState {
    /// The on/off switch.
    pub switched_on: bool,
    /// Whether it could fire now: switched on, its arcs and guard
    /// satisfied, and fewer firings in flight than its auto-concurrency.
    pub enabled: bool,
    /// How many more of its firings could start now (since 2026-12-07).
    pub enabling_degree: u32,
    /// Whether it is enabled with degree 0, its arcs satisfied only by
    /// tokens in use: read by a firing in flight, held by an abandoned
    /// function, or carrying a net with a firing in flight (since
    /// 2026-12-07).
    pub waiting_for_free_token: bool,
    /// Its firings in flight, oldest first, each with its launch and its
    /// tokens; empty when none is.
    pub in_flight: Vec<InFlightFiring>,
    /// Its firings since load or reset (§5.2).
    pub counts: Counts,
    /// Whether it is firable: enabled, and no transition of higher priority
    /// in its net firable or with a firing in flight (since 2026-12-07).
    pub firable: bool,
    /// Whether it waits for a thread: firable, its tokens free, and its
    /// body does not fit the capacity in threads (since 2026-12-07).
    pub waiting_for_thread: bool,
    /// The priority of its binding, the oldest (since 2026-12-07; until then
    /// a score asked of any transition); omitted for a
    /// transition with no binding, and for one whose priority function
    /// panicked or answered what is not a finite number, which is then not
    /// firable, as the Python runner does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<f64>,
    /// What holds it back by priority, when it is enabled and not firable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outranked_by: Option<OutrankedBy>,
    /// Whether its priority function failed; written only when it did.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub priority_failed: bool,
}

/// One firing in flight, in its transition's state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InFlightFiring {
    /// The firing's id, as its `launched` gave it.
    pub firing: u64,
    /// When it was launched, as the heartbeat writes a time.
    pub launched_at: String,
    /// Every token it took or reads, in arc order, as its `launched` listed
    /// them, each with its whole token entry.
    pub tokens: Vec<InFlightToken>,
}

/// One token of a firing in flight: its arc, its place and what the arc
/// does, as in a `launched`, and its token entry, a token taken as one
/// read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InFlightToken {
    /// The input arc's name.
    pub arc: String,
    /// The place it was taken from or is read in; for a port place, its
    /// subnet place, with `port`.
    pub place: String,
    /// The port of the subnet place `place`, for a port place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<String>,
    /// `take` or `read`.
    pub does: Does,
    /// The token's entry.
    #[serde(flatten)]
    pub token: Token,
}

/// The tokens of every place (PROTOCOL.md §5.3).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Marking {
    /// By place name.
    pub places: BTreeMap<String, PlaceEntry>,
}

/// One place's entry in a [`Marking`]: its tokens, or, for a subnet place,
/// which holds none of its own, its subnet and its ports (PROTOCOL.md
/// §12.7).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PlaceEntry {
    /// A place's tokens.
    Tokens(PlaceMarking),
    /// A subnet place's `{subnet, ports}`.
    Subnet(SubnetMarking),
}

/// A subnet place's entry in a [`Marking`] (PROTOCOL.md §12.7).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubnetMarking {
    /// Its subnet, as a token's `nets[]` entry names a net, without `name`.
    pub subnet: SubnetEntry,
    /// Each port's tokens, by the port's name, as a place gives them.
    pub ports: BTreeMap<String, PlaceMarking>,
}

/// The subnet of a subnet place, as its [`SubnetMarking`] names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubnetEntry {
    /// Its nested id: the same from `load` or `reset` until the next.
    pub nested_id: String,
    /// Its path: the path of the net that holds the subnet place, and the
    /// step `{"place"}`.
    pub path: Vec<PathStep>,
    /// The template that built it, when one did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    /// How many tokens its own places hold, its ports included; those of a
    /// subnet of its own are counted in that subnet's entry. A hint.
    pub count: usize,
}

/// One place's tokens: the true count and the oldest ones, capped.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlaceMarking {
    /// How many tokens the place holds.
    pub count: usize,
    /// How many of them the connection's filter lets through, while one is
    /// set (PROTOCOL.md §13.4); `tokens` then holds only those.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matching: Option<usize>,
    /// The oldest, up to the limit.
    pub tokens: Vec<Token>,
}

/// A token on the wire: its id, a label of at most 1000 characters, the
/// `"..."` that ends a label that was cut counted among them (PROTOCOL.md
/// §5.3), its fill if it has one, its keys if its place declares some,
/// and the nets it holds, if any.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Token {
    /// The decimal id.
    pub id: String,
    /// The token's `Debug`, cut to 1000 characters with `"..."` as the
    /// last three when it is longer.
    pub label: String,
    /// Its fill, `#rrggbb`, when its place has a style that gives it one
    /// (§5.3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<String>,
    /// Its keys, when its place declares some (§13.1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keys: Option<Keys>,
    /// The nets the token holds (§12.2), in the token's own order; omitted
    /// for a token that holds none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nets: Vec<InnerNet>,
    /// The firings that hold it, oldest launched first: those in flight
    /// that read it, and those whose abandoned functions still hold it, of
    /// its place's net and, at a port, of the net on the other side.
    /// Omitted for a token that is free.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held_by: Vec<Holder>,
}

/// One net a token holds, as a token entry lists it (`nets[]`, §12.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InnerNet {
    /// The net's name within the token; `""` for a token that is a net.
    pub name: String,
    /// Its nested id: stable while the token moves.
    pub nested_id: String,
    /// Its path as the marking stands now: the path of the net the token is
    /// in, and one step more.
    pub path: Vec<PathStep>,
    /// The template that built it, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    /// How many tokens it holds, over all its places: a hint for a badge,
    /// read with the outer state.
    pub count: usize,
}

/// A firing whose function the engine abandoned, still running
/// (PROTOCOL.md §5, §6.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AbandonedFiring {
    /// The firing's id.
    pub firing: u64,
    /// Its transition's name.
    pub transition: String,
    /// The generation the firing was of, for one cancelled by a `reset` or
    /// a `load` (§6.3, since 2026-12-07); absent for the generation now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<u64>,
    /// Why it was abandoned: `timed_out` or `cancelled`.
    pub kind: FailureKind,
    /// When its firing was launched, as the heartbeat writes a time.
    pub launched_at: String,
}

/// Firing statistics (PROTOCOL.md §5.4). Each field is always written, a
/// `null` included, and a progress that leaves one out is refused, naming
/// it (since 2026-12-07).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    /// The net's firings since load or reset: its own transitions' added up.
    pub counts: Counts,
    /// The transition of this net whose firing landed most recently, or
    /// `null`.
    #[serde(deserialize_with = "Option::deserialize")]
    pub last_landed: Option<String>,
    /// When the last firing landed, or `null`.
    #[serde(deserialize_with = "Option::deserialize")]
    pub last_progress_at: Option<String>,
}

/// A transition's firings, or a net's, launched, landed and failed
/// (PROTOCOL.md §5.2, §5.4): in flight is launched less the other two.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counts {
    /// Launched: their tokens taken.
    pub launched: u64,
    /// Landed: their outputs placed.
    pub landed: u64,
    /// Failed, a cancelled firing included.
    pub failed: u64,
}

impl From<petritype::Counts> for Counts {
    fn from(counts: petritype::Counts) -> Self {
        Counts {
            launched: counts.launched,
            landed: counts.landed,
            failed: counts.failed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    use crate::protocol::address::cabin;
    use crate::protocol::{Place, Stepping, to_value};

    #[test]
    fn the_nested_fields_are_omitted_where_nothing_is_nested() {
        let token = Token {
            id: "1".into(),
            label: "x".into(),
            fill: None,
            keys: None,
            nets: Vec::new(),
            held_by: Vec::new(),
        };
        assert_eq!(to_value(&token), json!({"id": "1", "label": "x"}));
        let place = Place {
            name: "P".into(),
            type_name: "u32".into(),
            serializable: Some(false),
            nested: false,
            subnet: false,
            ports: None,
            port: false,
            stepping: None,
            keys: Vec::new(),
            style: None,
            group: None,
        };
        assert_eq!(
            to_value(&place),
            json!({"name": "P", "type_name": "u32", "serializable": false})
        );
        for (stepping, name) in [
            (Stepping::InnerFirst, "inner_first"),
            (Stepping::TakeTurns, "take_turns"),
            (Stepping::OuterFirst, "outer_first"),
            (Stepping::Passive, "passive"),
        ] {
            let nested = Place {
                nested: true,
                stepping: Some(stepping),
                ..place.clone()
            };
            assert_eq!(
                to_value(&nested),
                json!({"name": "P", "type_name": "u32", "serializable": false,
                       "nested": true, "stepping": name})
            );
            let back: Place = serde_json::from_value(to_value(&nested)).unwrap();
            assert_eq!(back, nested);
        }
        let held = Token {
            nets: vec![InnerNet {
                name: "cabin".into(),
                nested_id: "3".into(),
                path: vec![cabin()],
                template: None,
                count: 0,
            }],
            ..token
        };
        assert_eq!(
            to_value(&held)["nets"],
            json!([{"name": "cabin", "nested_id": "3",
                    "path": [{"place": "Depot", "token": "17", "net": "cabin"}], "count": 0}])
        );
    }

    #[test]
    fn a_subnet_place_is_written_with_its_ports_and_its_entry_with_its_subnet() {
        let lobby = Place {
            name: "Lobby".into(),
            type_name: "Hero".into(),
            serializable: Some(true),
            nested: false,
            subnet: false,
            ports: None,
            port: false,
            stepping: None,
            keys: Vec::new(),
            style: None,
            group: None,
        };
        let level = Place {
            name: "Level 3".into(),
            type_name: "Level".into(),
            serializable: None,
            subnet: true,
            ports: Some(vec![lobby.clone()]),
            stepping: Some(Stepping::InnerFirst),
            ..lobby.clone()
        };
        assert_eq!(
            to_value(&level),
            json!({"name": "Level 3", "type_name": "Level", "subnet": true,
                   "ports": [{"name": "Lobby", "type_name": "Hero", "serializable": true}],
                   "stepping": "inner_first"})
        );
        let inside = Place {
            port: true,
            ..lobby
        };
        assert_eq!(to_value(&inside)["port"], json!(true));
        let entry = PlaceEntry::Subnet(SubnetMarking {
            subnet: SubnetEntry {
                nested_id: "5".into(),
                path: vec![PathStep::Subnet {
                    place: "Level 3".into(),
                }],
                template: Some("Level".into()),
                count: 2,
            },
            ports: BTreeMap::from([(
                "Lobby".to_owned(),
                PlaceMarking {
                    count: 1,
                    matching: None,
                    tokens: Vec::new(),
                },
            )]),
        });
        let value = to_value(&entry);
        assert_eq!(
            value,
            json!({"subnet": {"nested_id": "5", "path": [{"place": "Level 3"}], "template": "Level",
                              "count": 2},
                   "ports": {"Lobby": {"count": 1, "tokens": []}}})
        );
        let back: PlaceEntry = serde_json::from_value(value).unwrap();
        assert_eq!(back, entry);
        let place: PlaceEntry = serde_json::from_value(json!({"count": 0, "tokens": []})).unwrap();
        assert!(matches!(place, PlaceEntry::Tokens(_)));
    }

    #[test]
    fn under_a_filter_a_place_says_how_many_match() {
        let place = PlaceMarking {
            count: 2,
            matching: None,
            tokens: Vec::new(),
        };
        assert_eq!(to_value(&place), json!({"count": 2, "tokens": []}));
        let place = PlaceMarking {
            matching: Some(1),
            ..place
        };
        assert_eq!(
            to_value(&place),
            json!({"count": 2, "matching": 1, "tokens": []})
        );
    }

    /// Reading `value` without `field` is refused, naming it.
    fn refused_without<T: serde::de::DeserializeOwned + std::fmt::Debug>(
        value: &Value,
        field: &str,
    ) {
        let mut lacking = value.clone();
        lacking.as_object_mut().unwrap().remove(field).unwrap();
        let refusal = serde_json::from_value::<T>(lacking)
            .unwrap_err()
            .to_string();
        assert!(
            refusal.contains(&format!("missing field `{field}`")),
            "{refusal}"
        );
    }

    /// A transition's state that leaves out its enabling degree, whether it
    /// waits for a free token, whether it is firable or whether it waits
    /// for a thread is refused, naming the field; its `priority` alone may
    /// be left out, for a transition with no binding (since 2026-12-07).
    #[test]
    fn a_transition_state_without_what_the_protocol_always_sends_is_refused() {
        let state = json!({"switched_on": true, "enabled": false, "enabling_degree": 0,
            "waiting_for_free_token": false, "in_flight": [],
            "counts": {"launched": 0, "landed": 0, "failed": 0}, "firable": false,
            "waiting_for_thread": false});
        let read: TransitionState = serde_json::from_value(state.clone()).unwrap();
        assert_eq!(read.priority, None, "no binding, no priority");
        for field in [
            "switched_on",
            "enabled",
            "enabling_degree",
            "waiting_for_free_token",
            "waiting_for_thread",
            "in_flight",
            "counts",
            "firable",
        ] {
            refused_without::<TransitionState>(&state, field);
        }
    }

    /// A net's progress always carries `last_landed` and
    /// `last_progress_at`, `null` before any landing, and a progress that
    /// leaves one out is refused, naming it (since 2026-12-07).
    #[test]
    fn a_progress_without_its_last_landing_is_refused() {
        let progress = to_value(Progress::default());
        assert_eq!(
            progress,
            json!({"counts": {"launched": 0, "landed": 0, "failed": 0},
                   "last_landed": null, "last_progress_at": null})
        );
        let read: Progress = serde_json::from_value(progress.clone()).unwrap();
        assert_eq!(read, Progress::default());
        for field in ["last_landed", "last_progress_at"] {
            refused_without::<Progress>(&progress, field);
        }
    }
}
