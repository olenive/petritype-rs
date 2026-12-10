//! Notifications: what the runner tells of a change, unasked.

use std::collections::BTreeMap;
use std::fmt;

use petritype::KeyValue;
use serde::de::{MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::{Does, PathStep, to_line};

/// A notification line: `{"method": ..., "params": {...}}`.
///
/// Every notification carries `marking_version` (after the change, if it made
/// one) and `running` (PROTOCOL.md §7). The state notifications are the ones
/// that raise `marking_version` by one each; see
/// [`is_state`](Notification::is_state).
///
/// A port place is in the markings of two nets, its subnet and the net
/// around it, so a state notification that changes one raises both nets'
/// versions and carries the other net's new value besides its own
/// (PROTOCOL.md §12.7): `subnet_marking_versions` when the net around the
/// subnet tells it, `outer_marking_version` when the subnet does.
/// [`across`](Notification::across) sets them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "method", content = "params", rename_all = "snake_case")]
pub enum Notification {
    /// A firing was launched: its tokens are taken and its body runs
    /// (PROTOCOL.md §7.1).
    Launched {
        /// The firing's id in its net: 1 for the net's first firing, never
        /// used twice in that net, a reset included.
        firing: u64,
        /// The transition launched.
        transition: String,
        /// When it was launched, by the wall clock, ISO 8601 in UTC: the
        /// `launched_at` the state gives the firing in flight, and its log
        /// entry's `started_at`.
        launched_at: String,
        /// Every token the firing took or read, with its arc, in arc order
        /// ([`FiringToken`]).
        tokens: Vec<FiringToken>,
        /// See the type's documentation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subnet_marking_versions: Option<BTreeMap<String, u64>>,
        /// See the type's documentation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outer_marking_version: Option<u64>,
        /// See the type's documentation.
        marking_version: u64,
        /// See the type's documentation.
        running: bool,
    },
    /// A firing landed: its body returned and its outputs are placed.
    Landed {
        /// The firing's id, as its `launched` gave it.
        firing: u64,
        /// The transition that landed.
        transition: String,
        /// Each token produced, with its arc, label, fill and keys
        /// ([`Produced`]).
        produced: Vec<Produced>,
        /// How long the body ran.
        duration_ms: f64,
        /// See the type's documentation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subnet_marking_versions: Option<BTreeMap<String, u64>>,
        /// See the type's documentation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outer_marking_version: Option<u64>,
        /// See the type's documentation.
        marking_version: u64,
        /// See the type's documentation.
        running: bool,
    },
    /// A firing failed, and the tokens it took went back.
    Failed {
        /// The firing's id, as its `launched` gave it.
        firing: u64,
        /// The transition whose firing failed.
        transition: String,
        /// `body` for a body that returned an error or panicked, `result`
        /// for a result that could not be placed.
        kind: FailureKind,
        /// The error's text.
        error: String,
        /// Each token the firing took, back where it was ([`PutBack`]). A
        /// token it read never left its place, and is not listed.
        put_back: Vec<PutBack>,
        /// Whether its function still runs, abandoned: it holds the tokens
        /// the firing read and those put back until its
        /// `function_returned`. Written only when true.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        abandoned: bool,
        /// See the type's documentation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subnet_marking_versions: Option<BTreeMap<String, u64>>,
        /// See the type's documentation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outer_marking_version: Option<u64>,
        /// See the type's documentation.
        marking_version: u64,
        /// See the type's documentation.
        running: bool,
    },
    /// The function of a failed firing, which the engine abandoned, returned
    /// (PROTOCOL.md §6.3, §7.1, since 2026-12-06): the net's `abandoned` no
    /// longer lists it.
    FunctionReturned {
        /// The id of the firing it ran for.
        firing: u64,
        /// That firing's transition.
        transition: String,
        /// The generation the firing was of, for one of an earlier
        /// generation than the net's now, cancelled by a `reset` or a
        /// `load` (§6.3, since 2026-12-07); absent for the generation now.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        generation: Option<u64>,
        /// See the type's documentation.
        marking_version: u64,
        /// See the type's documentation.
        running: bool,
    },
    /// A token arrived from outside; or, under the connection's filter, a
    /// token came into its view (PROTOCOL.md §13.4).
    Added {
        /// Where: the place, or the subnet place of a port (§12.7).
        place: String,
        /// The port of the subnet place `place`, for a port place.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        port: Option<String>,
        /// Its id.
        id: String,
        /// For a write the body of a firing made into a net its token
        /// carries: that firing's id, in the net that holds the token, whose
        /// `landed` follows. Absent for a program's write.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        firing: Option<u64>,
        /// Its label.
        label: String,
        /// Its fill, `#rrggbb`, when its place has a style that gives
        /// it one (§5.3).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fill: Option<String>,
        /// Its keys, when its place declares some (§13.1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        keys: Option<Keys>,
        /// See the type's documentation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subnet_marking_versions: Option<BTreeMap<String, u64>>,
        /// See the type's documentation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outer_marking_version: Option<u64>,
        /// See the type's documentation.
        marking_version: u64,
        /// See the type's documentation.
        running: bool,
    },
    /// A token was removed from outside; or, under the connection's
    /// filter, a token went out of its view (PROTOCOL.md §13.4).
    Removed {
        /// Where from: the place, or the subnet place of a port (§12.7).
        place: String,
        /// The port of the subnet place `place`, for a port place.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        port: Option<String>,
        /// Its id.
        id: String,
        /// As in an `added`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        firing: Option<u64>,
        /// See the type's documentation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subnet_marking_versions: Option<BTreeMap<String, u64>>,
        /// See the type's documentation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outer_marking_version: Option<u64>,
        /// See the type's documentation.
        marking_version: u64,
        /// See the type's documentation.
        running: bool,
    },
    /// A token changed in place.
    Mutated {
        /// Where: the place, or the subnet place of a port (§12.7).
        place: String,
        /// The port of the subnet place `place`, for a port place.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        port: Option<String>,
        /// Its id.
        id: String,
        /// As in an `added`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        firing: Option<u64>,
        /// Its new label.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        /// Its keys after the change, when its place declares some (§13.1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        keys: Option<Keys>,
        /// See the type's documentation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subnet_marking_versions: Option<BTreeMap<String, u64>>,
        /// See the type's documentation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outer_marking_version: Option<u64>,
        /// See the type's documentation.
        marking_version: u64,
        /// See the type's documentation.
        running: bool,
    },
    /// Stands in for an `added`, `removed` or `mutated` about a token the
    /// connection's filter hides (PROTOCOL.md §13.4): a state notification,
    /// so the version moves as the hidden one would have, and nothing of the
    /// token is told but where it is.
    Hidden {
        /// What happened to the hidden token.
        kind: HiddenKind,
        /// The place it happened in, or the subnet place of a port (§12.7).
        place: String,
        /// The port of the subnet place `place`, for a port place.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        port: Option<String>,
        /// See the type's documentation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subnet_marking_versions: Option<BTreeMap<String, u64>>,
        /// See the type's documentation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outer_marking_version: Option<u64>,
        /// See the type's documentation.
        marking_version: u64,
        /// See the type's documentation.
        running: bool,
    },
    /// A transition's switch changed.
    Switched {
        /// The transition.
        transition: String,
        /// Its switch now.
        switched_on: bool,
        /// See the type's documentation.
        marking_version: u64,
        /// See the type's documentation.
        running: bool,
    },
    /// `set_param` took effect.
    ParamChanged {
        /// The parameter's wire name.
        param: String,
        /// See the type's documentation.
        marking_version: u64,
        /// See the type's documentation.
        running: bool,
    },
    /// The marking was replaced wholesale: refetch state.
    Reloaded {
        /// The new generation.
        generation: u64,
        /// `"load"`, `"reset"` or `"resync"`.
        reason: String,
        /// See the type's documentation.
        marking_version: u64,
        /// See the type's documentation.
        running: bool,
    },
    /// Each transition whose entry changed since the last `enabled` told
    /// it, after a batch of changes, a launch included (PROTOCOL.md §7.2),
    /// and, in the loaded net's, the capacity in threads when what is in
    /// use changed (since 2026-12-07); sent only when one did, so
    /// `transitions` may be empty. One that stops being enabled is told
    /// with degree 0 and `false` throughout.
    Enabled {
        /// Those transitions, by name, in declaration order.
        transitions: EnabledTransitions,
        /// The loaded net's capacity in threads, when what is in use
        /// differs from the last one sent; never in a `nested` one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        capacity: Option<Capacity>,
        /// See the type's documentation.
        marking_version: u64,
        /// See the type's documentation.
        running: bool,
    },
    /// A `"24/7"` net found nothing enabled; once per idle spell.
    Idle {
        /// When the spell began.
        idle_since: String,
        /// See the type's documentation.
        marking_version: u64,
        /// See the type's documentation.
        running: bool,
    },
    /// The net stopped running on its own.
    ExecutionStopped {
        /// `"no_enabled_transitions"` or `"transition_failed"`.
        reason: String,
        /// `"panic"` or `"error"`, for a failure.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error_type: Option<String>,
        /// The failure's text.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
        /// See the type's documentation.
        marking_version: u64,
        /// See the type's documentation.
        running: bool,
    },
    /// Periodic while loaded: how many firings are in flight and how many
    /// abandoned functions still run in the loaded net's whole tree, and the
    /// firing in flight launched earliest, absent when none is
    /// (PROTOCOL.md §7.2). The two counts are always written, and a
    /// heartbeat that leaves one out is refused, naming it.
    Heartbeat {
        /// The firings in flight in the tree: launched, and not yet landed
        /// or failed.
        in_flight: u64,
        /// The abandoned functions still running that keep the tree from
        /// launching, those carried over a `reset` or `load` included.
        abandoned: u64,
        /// The firing in flight launched earliest ([`Longest`]).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        longest: Option<Longest>,
        /// See the type's documentation.
        marking_version: u64,
        /// See the type's documentation.
        running: bool,
    },
    /// Progress of a `load`.
    LoadProgress {
        /// The stage, `"build"`.
        step: String,
        /// Free text.
        message: String,
        /// See the type's documentation.
        marking_version: u64,
        /// See the type's documentation.
        running: bool,
    },
    /// An event inside an inner net (PROTOCOL.md §12.4): the notification
    /// that net would send on its own, wrapped once whatever the depth.
    ///
    /// `event` carries the inner net's own `marking_version`; the wrapper
    /// carries the loaded net's, which an inner event moves only when it
    /// changes a port place of one of the loaded net's subnet places
    /// (§12.7), and then the event says so with `outer_marking_version`.
    /// The wrapper is not a state notification of its own.
    Nested {
        /// The inner net's full path from the loaded net, as the marking
        /// stood when the event was lifted (§12.1).
        path: Vec<PathStep>,
        /// The inner net's nested id.
        nested_id: String,
        /// The inner notification, `{method, params}`.
        event: Box<Notification>,
        /// The loaded net's version, after the event.
        marking_version: u64,
        /// See the type's documentation.
        running: bool,
    },
}

/// The firing in flight launched earliest in the loaded net's tree, as a
/// heartbeat names it: its id and transition in its net, when it was
/// launched, and, when its net is not the loaded one, that net's `path`
/// (PROTOCOL.md §12.1) and `nested_id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Longest {
    /// The firing's id, in its net.
    pub firing: u64,
    /// Its transition's name, in its net.
    pub transition: String,
    /// When it was launched.
    pub launched_at: String,
    /// The path of its net, for a net inside the loaded one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<Vec<PathStep>>,
    /// That net's nested id, present and absent with `path`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nested_id: Option<String>,
}

/// What a [`Notification::Hidden`] stands in for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HiddenKind {
    /// An `added`.
    Added,
    /// A `removed`.
    Removed,
    /// A `mutated`.
    Mutated,
}

/// One entry of a `launched`'s `tokens` (PROTOCOL.md §7.1): a token the
/// firing took or read, and the arc that did it.
///
/// `place` is a place's name; for a port place of one of the net's subnet
/// places it is the subnet place, and `port` names the port (§12.7), as in
/// an `added`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FiringToken {
    /// The input arc's name.
    pub arc: String,
    /// The place the token is in.
    pub place: String,
    /// The port of the subnet place `place`, for a port place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<String>,
    /// Its id.
    pub id: String,
    /// `take` for a token taken out of its place, `read` for one read where
    /// it lies.
    pub does: Does,
}

/// One entry of a `landed`'s `produced` (PROTOCOL.md §7.1): a token the
/// firing placed, the output arc it went by, and what a viewer draws it
/// with. `place` and `port` as in a [`FiringToken`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Produced {
    /// The output arc's name.
    pub arc: String,
    /// The place the token went to.
    pub place: String,
    /// The port of the subnet place `place`, for a port place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<String>,
    /// Its id.
    pub id: String,
    /// Its label.
    pub label: String,
    /// Its fill, `#rrggbb`, when its place has a style that gives it one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<String>,
    /// Its keys, when its place declares some.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keys: Option<Keys>,
}

/// One entry of a `failed`'s `put_back` (PROTOCOL.md §7.1): a token the
/// firing took, back where it was, and the input arc that took it.
/// `place` and `port` as in a [`FiringToken`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PutBack {
    /// The input arc's name.
    pub arc: String,
    /// The place the token is back in.
    pub place: String,
    /// The port of the subnet place `place`, for a port place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<String>,
    /// Its id.
    pub id: String,
}

/// What made a firing fail, a `failed`'s `kind` (PROTOCOL.md §7.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    /// The body failed or did what it may not: it returned an error,
    /// panicked, or wrote where a net it was lent refused it.
    Body,
    /// What the body returned could not be placed: `"result"` on the wire.
    #[serde(rename = "result")]
    Unplaced,
    /// The firing was cancelled, or let go of, before it landed.
    Cancelled,
    /// The firing ran past its transition's real-time limit (since
    /// 2026-12-06).
    TimedOut,
    /// A word this version does not know, written back unchanged.
    #[serde(untagged)]
    Other(String),
}

/// What holds an enabled transition back by priority, as its state and
/// its `enabled` entry name it: the transition the `outranked` refusal
/// names, its priority, and the firing when what outranks is a firing in
/// flight.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutrankedBy {
    /// The transition of higher priority, by name.
    pub transition: String,
    /// Its priority, a finite number.
    pub priority: f64,
    /// The firing in flight that outranks, when what outranks is a firing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub firing: Option<u64>,
}

/// `priority` is always a finite number, so equal to itself.
impl Eq for OutrankedBy {}

/// One transition's enabling degree, whether it waits for a free token,
/// whether it is firable, whether it waits for a thread and what outranks
/// it, as an `enabled` and a transition's state tell them (PROTOCOL.md
/// §5.2, §7.2): a transition that is not enabled has degree 0 and `false`
/// throughout.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Enabling {
    /// How many more of its firings could start now.
    pub enabling_degree: u32,
    /// Whether it is enabled with degree 0: its arcs are satisfied only by
    /// tokens in use, read by a firing in flight, held by an abandoned
    /// function, or carrying a net with a firing in flight.
    pub waiting_for_free_token: bool,
    /// Whether it is firable: enabled, and no transition of higher priority
    /// in its net firable or with a firing in flight (since 2026-12-07). A
    /// transition whose priority function fails is told not firable.
    pub firable: bool,
    /// Whether it waits for a thread: firable, its tokens free, and its
    /// body does not fit the capacity in threads (since 2026-12-07).
    pub waiting_for_thread: bool,
    /// What holds it back by priority, when it is enabled and not firable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outranked_by: Option<OutrankedBy>,
    /// Whether its priority function failed; written only when it did.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub priority_failed: bool,
}

/// The loaded net's capacity in threads, as the state and an `enabled`
/// tell it (PROTOCOL.md §5, §7.2, since 2026-12-07): the cap `load` set,
/// and what the bodies of the firings in flight on threads use, in the
/// loaded net and every net inside it, each counted from its `launched` to
/// its `landed` or `failed`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capacity {
    /// The cap, a whole number of threads.
    pub threads: u64,
    /// `[per_thread, bodies]` pairs in ascending `per_thread`, each with
    /// `bodies` above 0: so many bodies of transitions that run that many
    /// bodies to a thread. Empty when no body is on a thread.
    pub in_use: Vec<(u32, u64)>,
}

/// The transitions an `enabled` tells of, `{name: {enabling_degree,
/// waiting_for_free_token, firable}}`, written in the order the net
/// declares them: each whose entry changed since the last one told.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnabledTransitions(pub Vec<(String, Enabling)>);

impl Serialize for EnabledTransitions {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (name, enabling) in &self.0 {
            map.serialize_entry(name, enabling)?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for EnabledTransitions {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Object;

        impl<'de> Visitor<'de> for Object {
            type Value = EnabledTransitions;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object of transitions' enabling degrees")
            }

            fn visit_map<A: MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<EnabledTransitions, A::Error> {
                let mut transitions = Vec::new();
                while let Some(entry) = map.next_entry::<String, Enabling>()? {
                    transitions.push(entry);
                }
                Ok(EnabledTransitions(transitions))
            }
        }

        deserializer.deserialize_map(Object)
    }
}

/// A token's keys on the wire (PROTOCOL.md §13.1): `{name: value}`, written
/// in the order its place declares them, each value a string, an integer or
/// a boolean.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Keys(pub Vec<(String, KeyValue)>);

impl Keys {
    /// The value of the key `name`, if the token has that key.
    pub fn get(&self, name: &str) -> Option<&KeyValue> {
        self.0.iter().find(|(n, _)| n == name).map(|(_, v)| v)
    }
}

impl Serialize for Keys {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (name, value) in &self.0 {
            map.serialize_entry(name, value)?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for Keys {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Object;

        impl<'de> Visitor<'de> for Object {
            type Value = Keys;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object of strings, integers and booleans")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Keys, A::Error> {
                let mut keys = Vec::new();
                while let Some(entry) = map.next_entry::<String, KeyValue>()? {
                    keys.push(entry);
                }
                Ok(Keys(keys))
            }
        }

        deserializer.deserialize_map(Object)
    }
}

impl Notification {
    /// Whether this is a state notification (PROTOCOL.md §7.1), the kind that
    /// raises `marking_version` by exactly one.
    pub fn is_state(&self) -> bool {
        matches!(
            self,
            Notification::Launched { .. }
                | Notification::Landed { .. }
                | Notification::Failed { .. }
                | Notification::FunctionReturned { .. }
                | Notification::Added { .. }
                | Notification::Removed { .. }
                | Notification::Mutated { .. }
                | Notification::Hidden { .. }
                | Notification::Switched { .. }
                | Notification::ParamChanged { .. }
        )
    }

    /// The notification as one line of JSON, without the newline.
    ///
    /// # Errors
    ///
    /// What `serde_json` says when the notification cannot be written
    /// (since 2026-11-28; until then this panicked). The runner leaves such
    /// a line out and says so on stderr, as the Python runner does.
    pub fn to_line(&self) -> Result<String, serde_json::Error> {
        to_line(self)
    }

    /// The notification's `method`, as on the wire: `"launched"`, `"added"`
    /// and so on.
    pub fn method(&self) -> &'static str {
        match self {
            Notification::Launched { .. } => "launched",
            Notification::Landed { .. } => "landed",
            Notification::Failed { .. } => "failed",
            Notification::FunctionReturned { .. } => "function_returned",
            Notification::Added { .. } => "added",
            Notification::Removed { .. } => "removed",
            Notification::Mutated { .. } => "mutated",
            Notification::Hidden { .. } => "hidden",
            Notification::Switched { .. } => "switched",
            Notification::ParamChanged { .. } => "param_changed",
            Notification::Reloaded { .. } => "reloaded",
            Notification::Enabled { .. } => "enabled",
            Notification::Idle { .. } => "idle",
            Notification::ExecutionStopped { .. } => "execution_stopped",
            Notification::Heartbeat { .. } => "heartbeat",
            Notification::LoadProgress { .. } => "load_progress",
            Notification::Nested { .. } => "nested",
        }
    }

    /// Sets the versions of the nets on the far side of the port places
    /// this notification changed (PROTOCOL.md §12.7): `subnets`, each
    /// subnet place's subnet's new version, when the net around them tells
    /// it, and `outer`, the new version of the net around this one, when
    /// this net is a subnet and tells it. A notification that is not a
    /// state notification about tokens carries neither, and is left as it
    /// is.
    pub fn across(&mut self, subnets: Option<BTreeMap<String, u64>>, outer: Option<u64>) {
        match self {
            Notification::Launched {
                subnet_marking_versions,
                outer_marking_version,
                ..
            }
            | Notification::Landed {
                subnet_marking_versions,
                outer_marking_version,
                ..
            }
            | Notification::Failed {
                subnet_marking_versions,
                outer_marking_version,
                ..
            }
            | Notification::Added {
                subnet_marking_versions,
                outer_marking_version,
                ..
            }
            | Notification::Removed {
                subnet_marking_versions,
                outer_marking_version,
                ..
            }
            | Notification::Mutated {
                subnet_marking_versions,
                outer_marking_version,
                ..
            }
            | Notification::Hidden {
                subnet_marking_versions,
                outer_marking_version,
                ..
            } => {
                *subnet_marking_versions = subnets;
                *outer_marking_version = outer;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    use crate::protocol::address::cabin;
    use crate::protocol::{Token, to_value};

    #[test]
    fn a_nested_notification_wraps_the_inner_one_and_moves_no_outer_version() {
        let n = Notification::Nested {
            path: vec![cabin()],
            nested_id: "3".into(),
            event: Box::new(Notification::Added {
                place: "Door".into(),
                port: None,
                id: "1".into(),
                firing: None,
                label: "\"Ada\"".into(),
                fill: None,
                keys: None,
                subnet_marking_versions: None,
                outer_marking_version: None,
                marking_version: 4,
                running: false,
            }),
            marking_version: 42,
            running: false,
        };
        assert!(!n.is_state(), "the outer version does not move");
        assert_eq!(
            to_value(&n),
            json!({"method": "nested", "params": {
                "path": [{"place": "Depot", "token": "17", "net": "cabin"}], "nested_id": "3",
                "event": {"method": "added", "params": {
                    "place": "Door", "id": "1", "label": "\"Ada\"",
                    "marking_version": 4, "running": false}},
                "marking_version": 42, "running": false}})
        );
        let back: Notification = serde_json::from_value(to_value(&n)).unwrap();
        assert_eq!(back, n);
    }

    fn bird() -> Keys {
        Keys(vec![
            ("species".into(), KeyValue::from("Robin")),
            ("legs".into(), KeyValue::Int(2)),
            ("flies".into(), KeyValue::Bool(true)),
        ])
    }

    #[test]
    fn keys_are_an_object_in_declaration_order() {
        let keys = bird();
        assert_eq!(
            serde_json::to_string(&keys).unwrap(),
            r#"{"species":"Robin","legs":2,"flies":true}"#,
            "declaration order, not sorted"
        );
        let back: Keys =
            serde_json::from_str(r#"{"species":"Robin","legs":2,"flies":true}"#).unwrap();
        assert_eq!(back, keys);
        assert_eq!(keys.get("legs"), Some(&KeyValue::Int(2)));
        // A key with a fraction is a JSON number (since 2026-12-02).
        let weighed: Keys = serde_json::from_value(json!({"weight": 1.5})).unwrap();
        assert_eq!(weighed.get("weight"), Some(&KeyValue::Float(1.5)));
        let token = Token {
            id: "1".into(),
            label: "Robin".into(),
            fill: None,
            keys: Some(keys),
            nets: Vec::new(),
            held_by: Vec::new(),
        };
        assert_eq!(
            to_value(&token),
            json!({"id": "1", "label": "Robin", "keys": {"species": "Robin", "legs": 2, "flies": true}})
        );
    }

    #[test]
    fn the_firing_notifications_carry_the_firing_and_each_token_as_an_object() {
        let launched = Notification::Launched {
            firing: 7,
            transition: "Sort".into(),
            launched_at: "2026-12-08T10:00:00.000Z".into(),
            tokens: vec![
                FiringToken {
                    arc: "parcel".into(),
                    place: "Receiving".into(),
                    port: None,
                    id: "1".into(),
                    does: Does::Take,
                },
                FiringToken {
                    arc: "rates".into(),
                    place: "Level 3".into(),
                    port: Some("Rates".into()),
                    id: "3".into(),
                    does: Does::Read,
                },
            ],
            subnet_marking_versions: None,
            outer_marking_version: None,
            marking_version: 12,
            running: false,
        };
        assert_eq!(
            to_value(&launched),
            json!({"method": "launched", "params": {"firing": 7, "transition": "Sort",
                "launched_at": "2026-12-08T10:00:00.000Z", "tokens": [
                    {"arc": "parcel", "place": "Receiving", "id": "1", "does": "take"},
                    {"arc": "rates", "place": "Level 3", "port": "Rates", "id": "3", "does": "read"}],
                "marking_version": 12, "running": false}})
        );
        let landed = Notification::Landed {
            firing: 7,
            transition: "Sort".into(),
            produced: vec![Produced {
                arc: "sorted".into(),
                place: "Sorting".into(),
                port: None,
                id: "1".into(),
                label: "1".into(),
                fill: Some("#d94f4f".into()),
                keys: Some(bird()),
            }],
            duration_ms: 12.5,
            subnet_marking_versions: None,
            outer_marking_version: None,
            marking_version: 13,
            running: false,
        };
        assert_eq!(
            to_value(&landed),
            json!({"method": "landed", "params": {"firing": 7, "transition": "Sort",
                "produced": [{"arc": "sorted", "place": "Sorting", "id": "1", "label": "1",
                    "fill": "#d94f4f", "keys": {"species": "Robin", "legs": 2, "flies": true}}],
                "duration_ms": 12.5, "marking_version": 13, "running": false}})
        );
        let failed = Notification::Failed {
            firing: 8,
            transition: "Glaze".into(),
            kind: FailureKind::Body,
            error: "cracked".into(),
            put_back: vec![PutBack {
                arc: "cup".into(),
                place: "Bench".into(),
                port: None,
                id: "2".into(),
            }],
            abandoned: false,
            subnet_marking_versions: None,
            outer_marking_version: None,
            marking_version: 14,
            running: false,
        };
        assert_eq!(
            to_value(&failed),
            json!({"method": "failed", "params": {"firing": 8, "transition": "Glaze",
                "kind": "body", "error": "cracked",
                "put_back": [{"arc": "cup", "place": "Bench", "id": "2"}],
                "marking_version": 14, "running": false}})
        );
        for n in [launched, landed, failed] {
            assert!(n.is_state());
            // Read from text, as a line arrives: a `json!` value sorts keys.
            let back: Notification = serde_json::from_str(&n.to_line().unwrap()).unwrap();
            assert_eq!(back, n);
        }
        let kind: FailureKind = serde_json::from_value(json!("struck_by_lightning")).unwrap();
        assert_eq!(
            kind,
            FailureKind::Other("struck_by_lightning".into()),
            "a later kind reads"
        );
        for (kind, word) in [
            (FailureKind::Body, "body"),
            (FailureKind::Unplaced, "result"),
            (FailureKind::Cancelled, "cancelled"),
            (FailureKind::TimedOut, "timed_out"),
        ] {
            assert_eq!(to_value(&kind), json!(word));
            let back: FailureKind = serde_json::from_value(json!(word)).unwrap();
            assert_eq!(back, kind, "{word} reads as itself, not as another word");
        }
    }

    #[test]
    fn a_fill_is_written_where_a_token_has_one() {
        let token = Token {
            id: "1".into(),
            label: "Red".into(),
            fill: Some("#ff6347".into()),
            keys: None,
            nets: Vec::new(),
            held_by: Vec::new(),
        };
        assert_eq!(
            to_value(&token),
            json!({"id": "1", "label": "Red", "fill": "#ff6347"})
        );
        let added = Notification::Added {
            place: "Light".into(),
            port: None,
            id: "1".into(),
            firing: None,
            label: "Red".into(),
            fill: Some("#ff6347".into()),
            keys: None,
            subnet_marking_versions: None,
            outer_marking_version: None,
            marking_version: 2,
            running: false,
        };
        assert_eq!(
            to_value(&added),
            json!({"method": "added", "params": {"place": "Light", "id": "1", "label": "Red",
                   "fill": "#ff6347", "marking_version": 2, "running": false}})
        );
        let back: Notification = serde_json::from_value(to_value(&added)).unwrap();
        assert_eq!(back, added);
    }

    #[test]
    fn hidden_is_a_state_notification_naming_only_the_place() {
        let n = Notification::Hidden {
            kind: HiddenKind::Mutated,
            place: "Savanna".into(),
            port: None,
            subnet_marking_versions: None,
            outer_marking_version: None,
            marking_version: 9,
            running: false,
        };
        assert!(n.is_state(), "it moves the version as the hidden one would");
        assert_eq!(
            to_value(&n),
            json!({"method": "hidden", "params": {"kind": "mutated", "place": "Savanna",
                   "marking_version": 9, "running": false}})
        );
    }

    #[test]
    fn a_change_of_a_port_carries_the_version_across_it() {
        let mut n = Notification::Removed {
            place: "Level 3".into(),
            port: Some("Lobby".into()),
            id: "4".into(),
            firing: None,
            subnet_marking_versions: None,
            outer_marking_version: None,
            marking_version: 43,
            running: false,
        };
        n.across(Some(BTreeMap::from([("Level 3".to_owned(), 8)])), None);
        assert_eq!(
            to_value(&n),
            json!({"method": "removed", "params": {"place": "Level 3", "port": "Lobby", "id": "4",
                   "subnet_marking_versions": {"Level 3": 8},
                   "marking_version": 43, "running": false}})
        );
        let back: Notification = serde_json::from_value(to_value(&n)).unwrap();
        assert_eq!(back, n);
        let mut enabled = Notification::Enabled {
            transitions: EnabledTransitions::default(),
            capacity: None,
            marking_version: 1,
            running: false,
        };
        let before = enabled.clone();
        enabled.across(None, Some(9));
        assert_eq!(enabled, before, "not a change of tokens");
    }

    #[test]
    fn enabled_names_each_transition_with_its_degree_in_declared_order() {
        let enabling =
            |enabling_degree, waiting_for_free_token, firable, waiting_for_thread| Enabling {
                enabling_degree,
                waiting_for_free_token,
                firable,
                waiting_for_thread,
                outranked_by: None,
                priority_failed: false,
            };
        let n = Notification::Enabled {
            transitions: EnabledTransitions(vec![
                ("Sort".to_owned(), enabling(2, false, false, false)),
                ("Change".to_owned(), enabling(0, true, true, false)),
                ("Ack".to_owned(), enabling(1, false, true, true)),
            ]),
            capacity: None,
            marking_version: 4,
            running: false,
        };
        assert_eq!(
            n.to_line().unwrap(),
            concat!(
                r#"{"method":"enabled","params":{"transitions":{"#,
                r#""Sort":{"enabling_degree":2,"waiting_for_free_token":false,"firable":false,"waiting_for_thread":false},"#,
                r#""Change":{"enabling_degree":0,"waiting_for_free_token":true,"firable":true,"waiting_for_thread":false},"#,
                r#""Ack":{"enabling_degree":1,"waiting_for_free_token":false,"firable":true,"waiting_for_thread":true}},"#,
                r#""marking_version":4,"running":false}}"#
            ),
            "in the order given, not by name, and no capacity where in use is unchanged"
        );
        let back: Notification = serde_json::from_str(&n.to_line().unwrap()).unwrap();
        assert_eq!(back, n, "and read back in that order");
    }

    #[test]
    fn enabled_carries_the_capacity_as_pairs_in_ascending_per_thread() {
        let n = Notification::Enabled {
            transitions: EnabledTransitions::default(),
            capacity: Some(Capacity {
                threads: 4,
                in_use: vec![(1, 2), (10, 3)],
            }),
            marking_version: 5,
            running: true,
        };
        assert_eq!(
            to_value(&n),
            json!({"method": "enabled", "params": {"transitions": {},
                   "capacity": {"threads": 4, "in_use": [[1, 2], [10, 3]]},
                   "marking_version": 5, "running": true}})
        );
        let back: Notification = serde_json::from_value(to_value(&n)).unwrap();
        assert_eq!(back, n);
    }

    /// Reading `line` without the field at `path`, a list of keys from the
    /// top, is refused, naming the field.
    fn refused_without(line: &Value, path: &[&str]) {
        let mut lacking = line.clone();
        let (field, within) = path.split_last().unwrap();
        let mut object = &mut lacking;
        for key in within {
            object = &mut object[*key];
        }
        object.as_object_mut().unwrap().remove(*field).unwrap();
        let refusal = serde_json::from_value::<Notification>(lacking)
            .unwrap_err()
            .to_string();
        assert!(
            refusal.contains(&format!("missing field `{field}`")),
            "{refusal}"
        );
    }

    /// An `enabled` entry that leaves out its enabling degree, whether it
    /// waits for a free token, whether it is firable or whether it waits for
    /// a thread, all of which the protocol always sends, is refused, naming
    /// the field (since 2026-12-07).
    #[test]
    fn an_enabled_entry_without_any_of_its_four_is_refused() {
        let line = json!({"method": "enabled", "params": {"transitions": {"Sort":
            {"enabling_degree": 1, "waiting_for_free_token": false, "firable": true,
             "waiting_for_thread": false}},
            "marking_version": 4, "running": false}});
        serde_json::from_value::<Notification>(line.clone()).expect("whole");
        for field in [
            "enabling_degree",
            "waiting_for_free_token",
            "firable",
            "waiting_for_thread",
        ] {
            refused_without(&line, &["params", "transitions", "Sort", field]);
        }
    }

    /// A heartbeat's two counts are always written, and one that leaves
    /// either out is refused, naming it; `longest` is written only while a
    /// firing is in flight, with `path` and `nested_id` only for a firing
    /// inside.
    #[test]
    fn a_heartbeat_tells_two_counts_and_the_longest_firing() {
        let idle = json!({"method": "heartbeat", "params": {"in_flight": 0, "abandoned": 1,
            "marking_version": 4, "running": true}});
        let read: Notification = serde_json::from_value(idle.clone()).unwrap();
        let Notification::Heartbeat {
            in_flight,
            abandoned,
            longest,
            ..
        } = &read
        else {
            panic!("a heartbeat");
        };
        assert_eq!((*in_flight, *abandoned, longest), (0, 1, &None));
        assert_eq!(to_value(&read), idle);
        for field in ["in_flight", "abandoned"] {
            refused_without(&idle, &["params", field]);
        }
        let busy = Notification::Heartbeat {
            in_flight: 3,
            abandoned: 0,
            longest: Some(Longest {
                firing: 7,
                transition: "Sort".into(),
                launched_at: "2026-12-08T10:00:00.000Z".into(),
                path: Some(vec![cabin()]),
                nested_id: Some("3".into()),
            }),
            marking_version: 42,
            running: true,
        };
        assert_eq!(
            to_value(&busy),
            json!({"method": "heartbeat", "params": {"in_flight": 3, "abandoned": 0,
                "longest": {"firing": 7, "transition": "Sort",
                            "launched_at": "2026-12-08T10:00:00.000Z",
                            "path": [{"place": "Depot", "token": "17", "net": "cabin"}],
                            "nested_id": "3"},
                "marking_version": 42, "running": true}})
        );
    }
}
