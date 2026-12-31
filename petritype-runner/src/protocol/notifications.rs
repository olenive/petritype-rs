//! Notifications: what the runner tells of a change, unasked.

use std::collections::BTreeMap;
use std::fmt;

use petritype::KeyValue;
use serde::de::{MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::{
    Amount, Does, FailureInside, FiringAmount, HeldBack, Holder, LeftBehind, Level, PathStep,
    RoomReserved, WaitingToken, WorkInside, to_line,
};

/// A notification line: `{"method": ..., "params": {...}}`.
///
/// Every notification carries `marking_stamp` (after the change, if it made
/// one), `running` and `running_stamp`, how often `running` has changed
/// (PROTOCOL.md §4, §7). The state notifications are the ones that raise
/// `marking_stamp` by one each; see [`is_state`](Notification::is_state).
///
/// A port place is in the markings of two nets, its subnet and the net
/// around it, so a state notification that changes one raises both nets'
/// stamps and carries the other net's new value besides its own
/// (PROTOCOL.md §12.7): `subnet_marking_stamps` when the net around the
/// subnet tells it, `outer_marking_stamp` when the subnet does.
/// [`across`](Notification::across) sets them.
// The largest, an `execution_stopped`, is told once a run.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "method", content = "params", rename_all = "snake_case")]
pub enum Notification {
    /// A firing of a transition that waits for its launch was reserved:
    /// its tokens are taken or read, and its transition function waits for
    /// a `launch` (PROTOCOL.md §7.1). Shaped as a
    /// [`Launched`](Notification::Launched) with `reserved_at` in place of
    /// `launched_at`.
    Reserved {
        /// The firing's id in its net, from the one sequence of firing ids
        /// that a launched firing's comes from.
        firing: u64,
        /// The transition reserved.
        transition: String,
        /// When it was reserved, by the wall clock, ISO 8601 in UTC: the
        /// `reserved_at` the state gives the reservation.
        reserved_at: String,
        /// For a timed transition's firing, the due instant it was chosen
        /// for; absent for an untimed one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        due_at: Option<String>,
        /// Every token the firing took or read, with its arc, in arc order
        /// ([`FiringToken`]).
        tokens: Vec<FiringToken>,
        /// The room it reserved, held from now: its own net's places in
        /// the order of its output arcs, then those of the nets its tokens
        /// carry ([`RoomReserved`]); written only when there is some.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        room_reserved: Vec<RoomReserved>,
        /// Each arc of every token a place's limit held to fewer tokens
        /// than its filter accepted, in arc order ([`LeftBehind`]); written
        /// only when there are some.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        left_behind: Vec<LeftBehind>,
        /// For a firing of a transition that fires in batches, how many
        /// times it does the transition, fixed from now; written for such a
        /// firing alone.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        times: Option<u64>,
        /// What it moves and reads at quantitative places, from now: what it takes,
        /// what it reads and then what it puts, each as declared, with what its place
        /// then holds ([`FiringAmount`]); written only when there is some.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        amounts: Vec<FiringAmount>,
        /// See the type's documentation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subnet_marking_stamps: Option<BTreeMap<String, u64>>,
        /// See the type's documentation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outer_marking_stamp: Option<u64>,
        /// See the type's documentation.
        marking_stamp: u64,
        /// See the type's documentation.
        running: bool,
        /// See the type's documentation.
        running_stamp: u64,
    },
    /// A firing was launched: its tokens are taken and its transition
    /// function runs (PROTOCOL.md §7.1).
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
        /// For a timed transition's firing, the due instant it was chosen
        /// for; absent for an untimed one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        due_at: Option<String>,
        /// Its net-time deadline, worked out at its launch; absent where
        /// its transition declares none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        deadline_at: Option<String>,
        /// Every token the firing took or read, with its arc, in arc order
        /// ([`FiringToken`]); absent for a firing that was reserved, whose
        /// `reserved` told them.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tokens: Option<Vec<FiringToken>>,
        /// The value its launch handed the transition function, for a
        /// firing that was reserved and launched with one; absent
        /// otherwise.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        launch_value: Option<LaunchValue>,
        /// The room it reserved, as a `reserved` tells it; absent for a
        /// firing that was reserved, whose `reserved` told it, and where
        /// there is none.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        room_reserved: Vec<RoomReserved>,
        /// What a place's limit held its arcs of every token to, as a
        /// `reserved` tells it; absent for a firing that was reserved and
        /// where there is none.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        left_behind: Vec<LeftBehind>,
        /// For a firing of a transition that fires in batches, how many
        /// times it does the transition, as a `reserved` tells it; absent
        /// for a firing that was reserved, whose `reserved` told it, and for
        /// any firing of a transition that does not fire in batches.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        times: Option<u64>,
        /// What it moves and reads at quantitative places, as a `reserved` tells it;
        /// absent for a firing that was reserved, whose `reserved` told it, and where
        /// there is none.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        amounts: Vec<FiringAmount>,
        /// See the type's documentation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subnet_marking_stamps: Option<BTreeMap<String, u64>>,
        /// See the type's documentation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outer_marking_stamp: Option<u64>,
        /// See the type's documentation.
        marking_stamp: u64,
        /// See the type's documentation.
        running: bool,
        /// See the type's documentation.
        running_stamp: u64,
    },
    /// A firing landed: its transition function returned and its outputs
    /// are placed.
    Landed {
        /// The firing's id, as its `launched` gave it.
        firing: u64,
        /// The transition that landed.
        transition: String,
        /// Each token produced, with its arc, label, fill and keys
        /// ([`Produced`]).
        produced: Vec<Produced>,
        /// What it moved and read at quantitative places, one left to the transition
        /// function as that gave it, each with what its place holds now; written only
        /// when there is some.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        amounts: Vec<FiringAmount>,
        /// The note its transition function set, what the firing meant;
        /// absent when it set none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
        /// How long the transition function ran.
        duration_ms: f64,
        /// See the type's documentation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subnet_marking_stamps: Option<BTreeMap<String, u64>>,
        /// See the type's documentation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outer_marking_stamp: Option<u64>,
        /// See the type's documentation.
        marking_stamp: u64,
        /// See the type's documentation.
        running: bool,
        /// See the type's documentation.
        running_stamp: u64,
    },
    /// A firing failed, and the tokens it took went back.
    Failed {
        /// The firing's id, as its `launched` gave it.
        firing: u64,
        /// The transition whose firing failed.
        transition: String,
        /// How it failed: by which function, or `result` for a result that
        /// could not be placed ([`FailureKind`]).
        kind: FailureKind,
        /// The error's text.
        error: String,
        /// Each token the firing took, back where it was ([`PutBack`]). A
        /// token it read never left its place, and is not listed.
        put_back: Vec<PutBack>,
        /// What it had held at quantitative places, given back at once, each with what
        /// its place holds now; written only when there is some.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        amounts: Vec<FiringAmount>,
        /// Whether its function, abandoned, has not returned: it holds the
        /// tokens the firing read and those put back until its
        /// `function_returned`. Written only when true.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        abandoned: bool,
        /// See the type's documentation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subnet_marking_stamps: Option<BTreeMap<String, u64>>,
        /// See the type's documentation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outer_marking_stamp: Option<u64>,
        /// See the type's documentation.
        marking_stamp: u64,
        /// See the type's documentation.
        running: bool,
        /// See the type's documentation.
        running_stamp: u64,
    },
    /// A try of a firing failed and another follows: the firing is between
    /// tries, its tokens with it (PROTOCOL.md §7.1). The last try's failure
    /// is told as a `failed` alone.
    TryFailed {
        /// The firing's id, as its `launched` gave it.
        firing: u64,
        /// Its transition.
        transition: String,
        /// The number of the try that failed: 1 for the first.
        try_number: u32,
        /// `transition_function`, `placement_function` or `timed_out`, the
        /// kinds tried again.
        kind: FailureKind,
        /// The error's text.
        error: String,
        /// When the next try is due, an instant on the net's clock.
        next_try_at: String,
        /// Whether the try's function, abandoned, has not returned: the
        /// next try waits for its return. Written only when true.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        abandoned: bool,
        /// See the type's documentation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subnet_marking_stamps: Option<BTreeMap<String, u64>>,
        /// See the type's documentation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outer_marking_stamp: Option<u64>,
        /// See the type's documentation.
        marking_stamp: u64,
        /// See the type's documentation.
        running: bool,
        /// See the type's documentation.
        running_stamp: u64,
    },
    /// A try of a firing after its first was launched (PROTOCOL.md §7.1).
    TryLaunched {
        /// The firing's id, as its `launched` gave it.
        firing: u64,
        /// Its transition.
        transition: String,
        /// The number of the try: 2 for the second.
        try_number: u32,
        /// When it was launched: its real-time limit counts from here.
        launched_at: String,
        /// See the type's documentation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subnet_marking_stamps: Option<BTreeMap<String, u64>>,
        /// See the type's documentation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outer_marking_stamp: Option<u64>,
        /// See the type's documentation.
        marking_stamp: u64,
        /// See the type's documentation.
        running: bool,
        /// See the type's documentation.
        running_stamp: u64,
    },
    /// The function of a failed firing, which the engine abandoned, returned
    /// (PROTOCOL.md §6.3, §7.1): the net's `abandoned` no
    /// longer lists it.
    FunctionReturned {
        /// The id of the firing it ran for.
        firing: u64,
        /// That firing's transition.
        transition: String,
        /// The generation the firing was of, for one of an earlier
        /// generation than the net's now, cancelled by a `reset` or a
        /// `load` (§6.3); absent for the generation now.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        generation: Option<u64>,
        /// What went wrong as it ended, once abandoned, worded as a
        /// `failed`'s `error`; absent for a return that went well.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        /// The firing read, or took and put back, a token at a port of a
        /// subnet place, which its function held until now: each such
        /// subnet's new stamp, by its subnet place (§12.7).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subnet_marking_stamps: Option<BTreeMap<String, u64>>,
        /// It did so at a port of this net, a subnet: the net around's new
        /// stamp.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outer_marking_stamp: Option<u64>,
        /// See the type's documentation.
        marking_stamp: u64,
        /// See the type's documentation.
        running: bool,
        /// See the type's documentation.
        running_stamp: u64,
    },
    /// A net a token carries directly was taken hold of or let go by a
    /// firing of the net around it, or the room that firing holds in it
    /// changed (PROTOCOL.md §7.1, §12.3): told in that net's own stream,
    /// inside a `nested` line, at each moment of the firing (its
    /// reservation, its launch, its end, and, for an abandoned function,
    /// its return).
    Held {
        /// The firings that hold the net now, as its state names them;
        /// empty once none does.
        held_by: Vec<Holder>,
        /// Each place of the net whose `coming` changed with the room the
        /// firing reserved there or gave back, with its new value, in the
        /// order of the firing's `room_reserved`; absent when none did.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        places: Option<Vec<HeldPlace>>,
        /// See the type's documentation.
        marking_stamp: u64,
        /// See the type's documentation.
        running: bool,
        /// See the type's documentation.
        running_stamp: u64,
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
        /// For a write the transition function of a firing made into a net
        /// its token carries: that firing's id, in the net that holds the
        /// token, whose `landed` follows. Absent for a program's write.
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
        subnet_marking_stamps: Option<BTreeMap<String, u64>>,
        /// See the type's documentation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outer_marking_stamp: Option<u64>,
        /// See the type's documentation.
        marking_stamp: u64,
        /// See the type's documentation.
        running: bool,
        /// See the type's documentation.
        running_stamp: u64,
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
        subnet_marking_stamps: Option<BTreeMap<String, u64>>,
        /// See the type's documentation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outer_marking_stamp: Option<u64>,
        /// See the type's documentation.
        marking_stamp: u64,
        /// See the type's documentation.
        running: bool,
        /// See the type's documentation.
        running_stamp: u64,
    },
    /// An amount arrived at a quantitative place from outside a firing: an `inject`,
    /// a command, a call of the program's.
    AmountAdded {
        /// Where: the place, or the subnet place of a port (§12.7).
        place: String,
        /// The port of the subnet place `place`, for a port place.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        port: Option<String>,
        /// How much; of a number set, that number, which may be 0 or below.
        amount: Amount,
        /// What the place then holds.
        level: Level,
        /// See the type's documentation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subnet_marking_stamps: Option<BTreeMap<String, u64>>,
        /// See the type's documentation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outer_marking_stamp: Option<u64>,
        /// See the type's documentation.
        marking_stamp: u64,
        /// See the type's documentation.
        running: bool,
        /// See the type's documentation.
        running_stamp: u64,
    },
    /// An amount was removed from a quantitative place from outside a firing. A set
    /// of the number is told as what was present removed and then the number added,
    /// each with the level the set leaves.
    AmountRemoved {
        /// Where: the place, or the subnet place of a port (§12.7).
        place: String,
        /// The port of the subnet place `place`, for a port place.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        port: Option<String>,
        /// How much; of a number set, what was present, which may be 0 or below.
        amount: Amount,
        /// What the place then holds.
        level: Level,
        /// See the type's documentation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subnet_marking_stamps: Option<BTreeMap<String, u64>>,
        /// See the type's documentation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outer_marking_stamp: Option<u64>,
        /// See the type's documentation.
        marking_stamp: u64,
        /// See the type's documentation.
        running: bool,
        /// See the type's documentation.
        running_stamp: u64,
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
        subnet_marking_stamps: Option<BTreeMap<String, u64>>,
        /// See the type's documentation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outer_marking_stamp: Option<u64>,
        /// See the type's documentation.
        marking_stamp: u64,
        /// See the type's documentation.
        running: bool,
        /// See the type's documentation.
        running_stamp: u64,
    },
    /// Stands in for an `added`, `removed` or `mutated` about a token the
    /// connection's filter hides (PROTOCOL.md §13.4): a state notification,
    /// so the stamp moves as the hidden one would have, and nothing of the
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
        subnet_marking_stamps: Option<BTreeMap<String, u64>>,
        /// See the type's documentation.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outer_marking_stamp: Option<u64>,
        /// See the type's documentation.
        marking_stamp: u64,
        /// See the type's documentation.
        running: bool,
        /// See the type's documentation.
        running_stamp: u64,
    },
    /// A transition's switch changed.
    Switched {
        /// The transition.
        transition: String,
        /// Its switch now.
        switched_on: bool,
        /// See the type's documentation.
        marking_stamp: u64,
        /// See the type's documentation.
        running: bool,
        /// See the type's documentation.
        running_stamp: u64,
    },
    /// `set_param` took effect.
    ParamChanged {
        /// The parameter's wire name.
        param: String,
        /// See the type's documentation.
        marking_stamp: u64,
        /// See the type's documentation.
        running: bool,
        /// See the type's documentation.
        running_stamp: u64,
    },
    /// The marking was replaced wholesale: refetch state.
    Reloaded {
        /// The new generation.
        generation: u64,
        /// `"load"`, `"reset"` or `"resync"`.
        reason: String,
        /// See the type's documentation.
        marking_stamp: u64,
        /// See the type's documentation.
        running: bool,
        /// See the type's documentation.
        running_stamp: u64,
    },
    /// Each transition whose entry changed since the last `enabled` told
    /// it, after a batch of changes, a launch included (PROTOCOL.md §7.2),
    /// and, in the loaded net's, `threads` when the threads in use, or
    /// whether the system refuses a thread, changed, also after a call
    /// that changed nothing else; sent only when one did, so `transitions`
    /// may be empty.
    /// One that stops being enabled is told with degree 0 and `false`
    /// throughout.
    Enabled {
        /// Those transitions, by name, in declaration order.
        transitions: EnabledTransitions,
        /// The loaded net's `threads`, when the threads in use, or the
        /// refusal of a thread, differ from the last sent; never in a
        /// `nested` one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        threads: Option<ThreadLimit>,
        /// See the type's documentation.
        marking_stamp: u64,
        /// See the type's documentation.
        running: bool,
        /// See the type's documentation.
        running_stamp: u64,
    },
    /// The loaded net's clock was moved or given a new rate, by an
    /// `advance` or a `set_clock_rate` that was done, or by a run's own
    /// advance: its reading and rate now, so that every viewer follows.
    /// Told once the runner has looked at the net, as a reading does, and
    /// before the `enabled` that look changed (PROTOCOL.md §6.3).
    Clock {
        /// Its reading.
        now: String,
        /// Its rate.
        rate: super::Rate,
        /// The earliest instant anything is due in the loaded net's tree,
        /// after that look; absent when nothing is.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next_due: Option<String>,
        /// See the type's documentation.
        marking_stamp: u64,
        /// See the type's documentation.
        running: bool,
        /// See the type's documentation.
        running_stamp: u64,
    },
    /// A `"24/7"` net found nothing to launch, nothing in flight; once per
    /// idle spell.
    Idle {
        /// When the spell began.
        idle_since: String,
        /// The earliest instant anything is due in the loaded net's tree;
        /// absent when nothing is.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next_due: Option<String>,
        /// What the net waits for, where it waits (PROTOCOL.md §5).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        waiting: Option<super::Waiting>,
        /// See the type's documentation.
        marking_stamp: u64,
        /// See the type's documentation.
        running: bool,
        /// See the type's documentation.
        running_stamp: u64,
    },
    /// The net stopped running on its own.
    ExecutionStopped {
        /// `"transition_failed"`, `"key_failed"`, `"waiting"`,
        /// `"no_enabled_transitions"`, nothing waiting, or
        /// `"until_reached"`, a run at its `until`, whatever it left due, which
        /// `waiting` then names: by `ended_because`, for a run that did not
        /// fail (PROTOCOL.md §6.3).
        reason: String,
        /// For a failure, the runtime's word for it (PROTOCOL.md §6.3). This
        /// runner's: `"error"` for a firing that failed, whatever it failed
        /// with, a panic among them, and for a launch the net refused the
        /// run; `"panic"` where the net's own code panicked outside any
        /// firing and the runner caught it; `"selection"` where a choice
        /// could not be made. The Python runner's is the exception's class.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error_type: Option<String>,
        /// The failure's text.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
        /// For `"key_failed"`, the key that failed, as the `key_failed`
        /// error's `data` names it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        data: Option<KeyFailure>,
        /// Where `waiting` is for the clock, the earliest instant anything is
        /// due in the loaded net's tree.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next_due: Option<String>,
        /// For `"waiting"`, what the net waits for (PROTOCOL.md §5); for
        /// `"until_reached"`, what was due by then and had not launched,
        /// where anything was.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        waiting: Option<super::Waiting>,
        /// For a run that did not fail, the primary reason why it ended: the
        /// first of `reasons`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ended_because: Option<super::EndReason>,
        /// For a run that did not fail, every reason that holds, in order.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reasons: Option<Vec<super::EndReason>>,
        /// Everything that the run waits for, in order, absent where that is
        /// nothing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        waits_for: Option<Vec<super::WaitedFor>>,
        /// See the type's documentation.
        marking_stamp: u64,
        /// See the type's documentation.
        running: bool,
        /// See the type's documentation.
        running_stamp: u64,
    },
    /// A key of a token whose net a change made could not be worked out
    /// again, and neither an answer nor a stop tells it: the change stands,
    /// and the token rests without keys (PROTOCOL.md §13.1). Written after
    /// the change's own notifications: at a landing in a net that does not
    /// run, before the answer of a request answered with an error of its
    /// own, or, `running`, before the `execution_stopped` of a run another
    /// failure stops.
    KeyFailed {
        /// The key, its place and its token, as the `key_failed` error's
        /// `data` names them.
        data: KeyFailure,
        /// The runtime's word for the error: this runner's is `KeyRefused`.
        error_type: String,
        /// The error's text, each other key that failed in the change after
        /// it.
        message: String,
        /// See the type's documentation.
        marking_stamp: u64,
        /// See the type's documentation.
        running: bool,
        /// See the type's documentation.
        running_stamp: u64,
    },
    /// The system gave no thread for the next try of a firing, due, that
    /// the runner launched of its own, at a wake or a run's turn, and
    /// neither an answer nor a stop tells it: the firing stays between
    /// tries, its try due, until a later call launches it
    /// (`rules/firing.md` 27). Written after what that catch-up changed, the
    /// net not running: a run another failure stops launches nothing after
    /// it, and its due tries are the next call's.
    ThreadUnavailable {
        /// The runtime's word for the error: this runner's is
        /// `ThreadUnavailable`.
        error_type: String,
        /// The error's text.
        message: String,
        /// The firing's id, in its net.
        firing: u64,
        /// Its transition's name, in its net.
        transition: String,
        /// The path of its net, for a net inside the loaded one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<Vec<PathStep>>,
        /// That net's nested id, present and absent with `path`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        nested_id: Option<String>,
        /// See the type's documentation.
        marking_stamp: u64,
        /// See the type's documentation.
        running: bool,
        /// See the type's documentation.
        running_stamp: u64,
    },
    /// No executor took the task of the next try of a firing, due, that the
    /// runner launched of its own, and neither an answer nor a stop tells
    /// it: as [`ThreadUnavailable`](Notification::ThreadUnavailable), for a
    /// try of an async function, and written where that is. This runner's
    /// alone: the Python runner's functions run on its own event loop.
    NoSpawner {
        /// The runtime's word for the error: this runner's is `NoSpawner`.
        error_type: String,
        /// The error's text.
        message: String,
        /// The firing's id, in its net.
        firing: u64,
        /// Its transition's name, in its net.
        transition: String,
        /// The path of its net, for a net inside the loaded one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<Vec<PathStep>>,
        /// That net's nested id, present and absent with `path`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        nested_id: Option<String>,
        /// See the type's documentation.
        marking_stamp: u64,
        /// See the type's documentation.
        running: bool,
        /// See the type's documentation.
        running_stamp: u64,
    },
    /// Periodic while loaded: how many firings are reserved, how many are
    /// in flight and how many abandoned functions have not returned in the
    /// loaded net's whole tree, and the firing in flight launched earliest,
    /// absent when none is (PROTOCOL.md §7.2). The three counts are always
    /// written, and a heartbeat that leaves one out is refused, naming it.
    Heartbeat {
        /// The firings reserved in the tree, waiting for their launch.
        reserved: u64,
        /// The firings in flight in the tree: launched, and not yet landed
        /// or failed.
        in_flight: u64,
        /// The firings between tries in the tree: a try failed, and the
        /// next is to come. Neither reserved nor in flight.
        between_tries: u64,
        /// The abandoned functions not yet returned that keep the tree from
        /// launching, those carried over a `reset` or `load` included.
        abandoned: u64,
        /// The firing in flight launched earliest ([`Longest`]); a
        /// reservation is never it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        longest: Option<Longest>,
        /// See the type's documentation.
        marking_stamp: u64,
        /// See the type's documentation.
        running: bool,
        /// See the type's documentation.
        running_stamp: u64,
    },
    /// Progress of a `load`.
    LoadProgress {
        /// The stage, `"build"`.
        step: String,
        /// Free text.
        message: String,
        /// See the type's documentation.
        marking_stamp: u64,
        /// See the type's documentation.
        running: bool,
        /// See the type's documentation.
        running_stamp: u64,
    },
    /// An event inside an inner net (PROTOCOL.md §12.4): the notification
    /// that net would send on its own, wrapped once whatever the depth.
    ///
    /// `event` carries the inner net's own `marking_stamp`; the wrapper
    /// carries the loaded net's, which an inner event moves only when it
    /// changes a port place of one of the loaded net's subnet places
    /// (§12.7), and then the event says so with `outer_marking_stamp`.
    /// The wrapper is not a state notification of its own.
    Nested {
        /// The inner net's full path from the loaded net, as the marking
        /// stood when the event was lifted (§12.1).
        path: Vec<PathStep>,
        /// The inner net's nested id.
        nested_id: String,
        /// The inner notification, `{method, params}`.
        event: Box<Notification>,
        /// The loaded net's stamp, after the event.
        marking_stamp: u64,
        /// See the type's documentation.
        running: bool,
        /// See the type's documentation.
        running_stamp: u64,
    },
}

/// A place of a net a firing holds whose `coming` changed with the room
/// that firing reserved there or gave back, as a `held` line tells it
/// (PROTOCOL.md §7.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldPlace {
    /// The place's name in the net held.
    pub place: String,
    /// Its `coming` now (§5.3).
    pub coming: u32,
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
    /// Whether its cancel was asked and it has not ended: `true` on the wire
    /// once it was, the key absent otherwise (§6.3). This
    /// runner writes no heartbeat while a cancel goes on, and so never `true`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cancel_asked: bool,
}

/// The value a `launch` handed a reserved firing's transition function, as
/// a `launched` carries it: a boolean, a finite number or a text, the bare
/// JSON value (PROTOCOL.md §6.3, §7.1). A whole number is written without a
/// fraction, `3` and not `3.0`, as the Python runner writes the whole
/// number a launch was handed; any other number as JSON writes it.
#[derive(Debug, Clone, PartialEq)]
pub enum LaunchValue {
    /// A boolean.
    Bool(bool),
    /// A finite number.
    Number(f64),
    /// A text.
    Text(String),
    /// A whole number past 2^53 either side of 0, where an `f64` does not
    /// hold every one; a nearer one is a [`Number`](LaunchValue::Number).
    /// Hidden: its name is not settled.
    #[doc(hidden)]
    Whole(i64),
}

/// Read as the library reads a launch's value, so that a whole number is
/// kept exactly.
impl<'de> Deserialize<'de> for LaunchValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = petritype::control::Value::deserialize(deserializer)?;
        crate::translate::launch_value_out(&value).ok_or_else(|| {
            serde::de::Error::custom("a launch value is a boolean, a finite number or a text")
        })
    }
}

impl Serialize for LaunchValue {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            LaunchValue::Bool(on) => serializer.serialize_bool(*on),
            LaunchValue::Number(number) => match whole(*number) {
                Some(Whole::Signed(whole)) => serializer.serialize_i64(whole),
                Some(Whole::Unsigned(whole)) => serializer.serialize_u64(whole),
                None => serializer.serialize_f64(*number),
            },
            LaunchValue::Whole(whole) => serializer.serialize_i64(*whole),
            LaunchValue::Text(text) => serializer.serialize_str(text),
        }
    }
}

/// A whole number that a 64-bit integer holds.
enum Whole {
    Signed(i64),
    Unsigned(u64),
}

/// `number` as a 64-bit integer, when it is a whole number one holds
/// exactly; `-0.0` is `0`. `None` for a fraction, and for a whole number
/// too large for one, which JSON writes in its own way.
fn whole(number: f64) -> Option<Whole> {
    // 2^63 and 2^64, exactly, as floats.
    const SIGNED: f64 = 9_223_372_036_854_775_808.0;
    const UNSIGNED: f64 = 18_446_744_073_709_551_616.0;
    if !number.is_finite() || number.fract() != 0.0 {
        return None;
    }
    if (-SIGNED..SIGNED).contains(&number) {
        Some(Whole::Signed(number as i64))
    } else if (0.0..UNSIGNED).contains(&number) {
        Some(Whole::Unsigned(number as u64))
    } else {
        None
    }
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
    /// The transition's function failed or did what it may not: it returned
    /// an error, panicked, or wrote where a net it was lent refused it.
    TransitionFunction,
    /// The transition's placement function failed.
    PlacementFunction,
    /// A function the net is given failed: the transition's net-time
    /// deadline at the launch, or its wait between tries.
    NetFunction,
    /// A copy of a token the firing took failed as a later try launched: a
    /// Python net's failure, its tries handed copies, where a Rust net's
    /// are handed the tokens themselves.
    TokenCopy,
    /// A copy of a net parameter the transition's function reads failed as
    /// a later try launched: a Rust net's failure, which a Python net never
    /// tells.
    ParameterCopy,
    /// What the transition function returned could not be placed:
    /// `"result"` on the wire.
    #[serde(rename = "result")]
    Unplaced,
    /// The firing was cancelled, or let go of, before it landed.
    Cancelled,
    /// The firing ran out of its transition's real-time limit.
    TimedOut,
    /// The firing had not landed when its net's clock read its net-time
    /// deadline.
    DeadlinePassed,
    /// A word this version does not know, written back unchanged: an older
    /// runner's `"body"` among them.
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
    /// function, or carrying a net with a firing in flight that the arc does
    /// not move (PROTOCOL.md §5.2).
    pub waiting_for_free_token: bool,
    /// Whether it is firable: enabled, and no transition of higher priority
    /// in its net firable or with a firing in flight. A transition whose
    /// priority function fails is told not firable.
    pub firable: bool,
    /// Whether it waits for a thread: firable, its tokens free, and its
    /// transition function does not fit the thread limit, or needs a
    /// thread while the system refuses one (`threads.refused`).
    pub waiting_for_thread: bool,
    /// What holds it back by priority, when it is enabled and not firable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outranked_by: Option<OutrankedBy>,
    /// Whether its guard or a filter panicked as its enabling was worked
    /// out: not enabled where no binding was found before it, and beside an
    /// `enabling_degree` of 1 or more, `firable` as for that binding, where
    /// it stopped the count of the degree; written only when it did.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub enabling_failed: bool,
    /// Whether its binding function failed as its enabling was worked out,
    /// a panic or an answer it may not give, told as `enabling_failed` is;
    /// written only when it did.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub binding_failed: bool,
    /// Whether its priority function failed; written only when it did.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub priority_failed: bool,
    /// For a timed transition that is enabled, since when; absent
    /// otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled_since: Option<String>,
    /// For a timed transition that is enabled, the instant it is due;
    /// absent otherwise, and where its timing failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due: Option<String>,
    /// Whether its timing failed; written only when it did.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub timing_failed: bool,
    /// The limit that alone keeps it from being enabled, when it has the
    /// tokens for a firing ([`HeldBack`]); absent otherwise. A change of it
    /// alone is a change of the entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_back: Option<HeldBack>,
    /// The work inside a token it waits for to end, where it has no binding
    /// and an arc's filter asks for nothing in flight inside
    /// ([`WorkInside`]); absent otherwise. A change of it alone is a change of
    /// the entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_for_work_inside: Option<WorkInside>,
    /// The failure in a net a token carries that keeps an arc's filter from
    /// accepting the token, where the transition has no binding
    /// ([`FailureInside`]); absent otherwise. A change of it alone is a change
    /// of the entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_inside: Option<FailureInside>,
    /// The first token that keeps an arc from being met as it lacks the key
    /// `completed`, no net it carries declaring completion criteria, where the
    /// transition has no binding; absent otherwise. A change of it alone is a change
    /// of the entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_completion_criteria: Option<WaitingToken>,
}

/// The loaded net's thread limit and threads in use, as the state and an
/// `enabled` tell them as `threads` (PROTOCOL.md §5, §7.2): the limit
/// `load` set; the threads in use by the calls of transition functions on
/// threads, in the loaded net and every net inside it, each counted from
/// its `launched` to its `landed`, `failed` or `try_failed`, and an
/// abandoned function's to its `function_returned`; and whether the system
/// refuses a thread in the tree.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadLimit {
    /// The thread limit, a whole number of threads.
    pub limit: u64,
    /// `[per_thread, count]` pairs in ascending `per_thread`, each with
    /// `count` above 0: so many calls on threads of transitions that count
    /// that many calls to a thread. Empty when no call counts.
    pub in_use: Vec<(u32, u64)>,
    /// Whether the system refuses a thread in the tree: from a launch it
    /// refused a thread while a call counted until the refusal ends. While
    /// it holds, every firable transition whose function needs a thread
    /// waits for one, whatever `in_use`. Written only while it holds, and
    /// read only as `true`.
    #[serde(
        default,
        skip_serializing_if = "std::ops::Not::not",
        deserialize_with = "only_true"
    )]
    pub refused: bool,
}

/// A field the protocol writes only as `true`, and leaves out otherwise:
/// `false` is refused.
fn only_true<'de, D: Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    if bool::deserialize(deserializer)? {
        Ok(true)
    } else {
        Err(serde::de::Error::custom(
            "`false`, which the protocol never writes here: the field is `true` or left out",
        ))
    }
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

/// A key of a token whose net changed that could not be worked out again
/// (PROTOCOL.md §13.1), as the `key_failed` error's `data`, a running
/// net's `execution_stopped` and the `key_failed` notification carry it:
/// the key, its place, the token's id, and, for a place of a net inside the
/// loaded one, that net's address (§12.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyFailure {
    /// The key's name.
    pub key: String,
    /// Its place's name, in the net the place is in.
    pub place: String,
    /// The token's id, as a path step names a token.
    pub token: String,
    /// The path to the net the place is in, for a net inside.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<Vec<PathStep>>,
    /// That net's nested id, for a net inside.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nested_id: Option<String>,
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
    /// raises `marking_stamp` by exactly one.
    pub fn is_state(&self) -> bool {
        matches!(
            self,
            Notification::Reserved { .. }
                | Notification::Launched { .. }
                | Notification::Landed { .. }
                | Notification::Failed { .. }
                | Notification::TryFailed { .. }
                | Notification::TryLaunched { .. }
                | Notification::FunctionReturned { .. }
                | Notification::Held { .. }
                | Notification::Added { .. }
                | Notification::Removed { .. }
                | Notification::AmountAdded { .. }
                | Notification::AmountRemoved { .. }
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
    /// What `serde_json` says when the notification cannot be written. The
    /// runner leaves such a line out and says so on stderr, as the Python
    /// runner does.
    pub fn to_line(&self) -> Result<String, serde_json::Error> {
        to_line(self)
    }

    /// The notification's `method`, as on the wire: `"launched"`, `"added"`
    /// and so on.
    pub fn method(&self) -> &'static str {
        match self {
            Notification::Reserved { .. } => "reserved",
            Notification::Launched { .. } => "launched",
            Notification::Landed { .. } => "landed",
            Notification::Failed { .. } => "failed",
            Notification::TryFailed { .. } => "try_failed",
            Notification::TryLaunched { .. } => "try_launched",
            Notification::FunctionReturned { .. } => "function_returned",
            Notification::Held { .. } => "held",
            Notification::Added { .. } => "added",
            Notification::Removed { .. } => "removed",
            Notification::AmountAdded { .. } => "amount_added",
            Notification::AmountRemoved { .. } => "amount_removed",
            Notification::Mutated { .. } => "mutated",
            Notification::Hidden { .. } => "hidden",
            Notification::Switched { .. } => "switched",
            Notification::ParamChanged { .. } => "param_changed",
            Notification::Reloaded { .. } => "reloaded",
            Notification::Enabled { .. } => "enabled",
            Notification::Clock { .. } => "clock",
            Notification::Idle { .. } => "idle",
            Notification::ExecutionStopped { .. } => "execution_stopped",
            Notification::KeyFailed { .. } => "key_failed",
            Notification::ThreadUnavailable { .. } => "thread_unavailable",
            Notification::NoSpawner { .. } => "no_spawner",
            Notification::Heartbeat { .. } => "heartbeat",
            Notification::LoadProgress { .. } => "load_progress",
            Notification::Nested { .. } => "nested",
        }
    }

    /// Sets the stamps of the nets on the far side of the port places
    /// this notification changed (PROTOCOL.md §12.7): `subnets`, each
    /// subnet place's subnet's new stamp, when the net around them tells
    /// it, and `outer`, the new stamp of the net around this one, when
    /// this net is a subnet and tells it. A notification that is not a
    /// state notification about tokens carries neither, and is left as it
    /// is.
    pub fn across(&mut self, subnets: Option<BTreeMap<String, u64>>, outer: Option<u64>) {
        match self {
            Notification::Reserved {
                subnet_marking_stamps,
                outer_marking_stamp,
                ..
            }
            | Notification::Launched {
                subnet_marking_stamps,
                outer_marking_stamp,
                ..
            }
            | Notification::Landed {
                subnet_marking_stamps,
                outer_marking_stamp,
                ..
            }
            | Notification::Failed {
                subnet_marking_stamps,
                outer_marking_stamp,
                ..
            }
            | Notification::TryFailed {
                subnet_marking_stamps,
                outer_marking_stamp,
                ..
            }
            | Notification::TryLaunched {
                subnet_marking_stamps,
                outer_marking_stamp,
                ..
            }
            | Notification::FunctionReturned {
                subnet_marking_stamps,
                outer_marking_stamp,
                ..
            }
            | Notification::Added {
                subnet_marking_stamps,
                outer_marking_stamp,
                ..
            }
            | Notification::Removed {
                subnet_marking_stamps,
                outer_marking_stamp,
                ..
            }
            | Notification::AmountAdded {
                subnet_marking_stamps,
                outer_marking_stamp,
                ..
            }
            | Notification::AmountRemoved {
                subnet_marking_stamps,
                outer_marking_stamp,
                ..
            }
            | Notification::Mutated {
                subnet_marking_stamps,
                outer_marking_stamp,
                ..
            }
            | Notification::Hidden {
                subnet_marking_stamps,
                outer_marking_stamp,
                ..
            } => {
                *subnet_marking_stamps = subnets;
                *outer_marking_stamp = outer;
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

    /// A net's count of its changes is its `marking_stamp` (PROTOCOL.md §4):
    /// a line ends with it and `running`, and one that gives it the name
    /// version 3 did is refused, naming the field it lacks.
    #[test]
    fn a_line_carries_its_net_s_marking_stamp_and_one_that_says_marking_version_is_refused() {
        let line = r#"{"method":"switched","params":{"transition":"T","switched_on":false,"marking_stamp":4,"running":true,"running_stamp":1}}"#;
        let read: Notification = serde_json::from_str(line).unwrap();
        assert_eq!(read.to_line().unwrap(), line);
        let of_version_3 = line.replace("marking_stamp", "marking_version");
        let refused = serde_json::from_str::<Notification>(&of_version_3).unwrap_err();
        assert!(
            refused
                .to_string()
                .contains("missing field `marking_stamp`"),
            "{refused}"
        );
    }

    /// A `held` line is a state notification of the net held: its holders
    /// as its state names them, and `places` only when room changed. It
    /// reads back as written, and a line that leaves out `held_by`, which
    /// is always sent, is refused.
    #[test]
    fn a_held_line_tells_the_holders_and_the_room_and_reads_back() {
        let held = Notification::Held {
            held_by: vec![Holder {
                firing: 1,
                transition: "Hand Over".into(),
                nested_id: None,
                reserved: true,
                between_tries: false,
                cancel_asked: false,
            }],
            places: Some(vec![HeldPlace {
                place: "Orders In".into(),
                coming: 1,
            }]),
            marking_stamp: 3,
            running: false,
            running_stamp: 0,
        };
        assert!(held.is_state(), "it moves the stamp of the net held");
        assert_eq!(held.method(), "held");
        assert_eq!(
            to_value(&held),
            json!({"method": "held", "params": {
                "held_by": [{"firing": 1, "transition": "Hand Over", "reserved": true}],
                "places": [{"place": "Orders In", "coming": 1}],
                "marking_stamp": 3, "running": false, "running_stamp": 0}})
        );
        let back: Notification = serde_json::from_value(to_value(&held)).unwrap();
        assert_eq!(back, held);
        let let_go = Notification::Held {
            held_by: Vec::new(),
            places: None,
            marking_stamp: 4,
            running: false,
            running_stamp: 0,
        };
        assert_eq!(
            to_value(&let_go),
            json!({"method": "held", "params": {"held_by": [], "marking_stamp": 4,
                                                "running": false, "running_stamp": 0}}),
            "`[]` once none holds it; no `places` where no room changed"
        );
        let back: Notification = serde_json::from_value(to_value(&let_go)).unwrap();
        assert_eq!(back, let_go);
        let refused = serde_json::from_value::<Notification>(json!({"method": "held",
            "params": {"marking_stamp": 4, "running": false, "running_stamp": 0}}));
        assert!(
            refused.unwrap_err().to_string().contains("held_by"),
            "a reader names the field left out"
        );
    }

    /// The return of a function that held a token at a port carries the
    /// stamp of the net across, as a firing's other lines do.
    #[test]
    fn a_function_returned_carries_the_stamp_across_a_port() {
        let mut returned = Notification::FunctionReturned {
            firing: 2,
            transition: "Look".into(),
            generation: None,
            error: None,
            subnet_marking_stamps: None,
            outer_marking_stamp: None,
            marking_stamp: 7,
            running: false,
            running_stamp: 0,
        };
        returned.across(Some(BTreeMap::from([("Harbour".to_owned(), 5)])), None);
        assert_eq!(
            to_value(&returned),
            json!({"method": "function_returned", "params": {
                "firing": 2, "transition": "Look", "subnet_marking_stamps": {"Harbour": 5},
                "marking_stamp": 7, "running": false, "running_stamp": 0}})
        );
        let back: Notification = serde_json::from_value(to_value(&returned)).unwrap();
        assert_eq!(back, returned);
    }

    /// The return of a function that went wrong once abandoned carries its
    /// `error`, written after `generation` and before the stamps, as the
    /// Python runner writes it, and reads back; a line without one reads as
    /// a return that went well.
    #[test]
    fn a_function_returned_carries_what_went_wrong_after_its_generation() {
        let returned = Notification::FunctionReturned {
            firing: 4,
            transition: "Dry".into(),
            generation: Some(2),
            error: Some("panicked: Cracked dish broke as it cooled".into()),
            subnet_marking_stamps: Some(BTreeMap::from([("Kiln".to_owned(), 5)])),
            outer_marking_stamp: None,
            marking_stamp: 9,
            running: false,
            running_stamp: 0,
        };
        let line = returned.to_line().unwrap();
        assert_eq!(
            line,
            "{\"method\":\"function_returned\",\"params\":{\"firing\":4,\"transition\":\"Dry\",\
             \"generation\":2,\"error\":\"panicked: Cracked dish broke as it cooled\",\
             \"subnet_marking_stamps\":{\"Kiln\":5},\"marking_stamp\":9,\"running\":false,\"running_stamp\":0}}"
        );
        let back: Notification = serde_json::from_str(&line).unwrap();
        assert_eq!(back, returned);
        let went_well: Notification = serde_json::from_value(json!({"method": "function_returned",
            "params": {"firing": 4, "transition": "Dry", "marking_stamp": 9, "running": false, "running_stamp": 0}}))
        .unwrap();
        assert!(
            matches!(
                went_well,
                Notification::FunctionReturned { error: None, .. }
            ),
            "{went_well:?}"
        );
    }

    /// A Python net's failure of kind `token_copy`, a copy of a token that
    /// failed as a later try launched, and a Rust net's of kind
    /// `parameter_copy`, a copy of a net parameter that failed so, each read
    /// as that kind, not as a word this version does not know, on a
    /// `failed` and on a firing's entry in an answer, and are written back
    /// as read.
    #[test]
    fn a_copy_failure_reads_as_its_own_kind() {
        for (word, kind, error) in [
            (
                "token_copy",
                FailureKind::TokenCopy,
                "RuntimeError: the coat would not copy",
            ),
            (
                "parameter_copy",
                FailureKind::ParameterCopy,
                "panicked: the glaze recipe would not copy",
            ),
        ] {
            let line = format!(
                "{{\"method\":\"failed\",\"params\":{{\"firing\":3,\"transition\":\"Polish\",\
                 \"kind\":\"{word}\",\"error\":\"{error}\",\
                 \"put_back\":[{{\"arc\":\"pot\",\"place\":\"Rough\",\"id\":\"2\"}}],\
                 \"marking_stamp\":11,\"running\":false,\"running_stamp\":0}}}}"
            );
            let failed: Notification = serde_json::from_str(&line).unwrap();
            assert!(
                matches!(&failed, Notification::Failed { kind: read, .. } if *read == kind),
                "{failed:?}"
            );
            assert_eq!(failed.to_line().unwrap(), line, "{word}: written as read");
            let entry = json!({"firing": 3, "transition": "Polish", "status": "failed",
                               "kind": word, "error": error});
            let fired: crate::protocol::Fired = serde_json::from_value(entry.clone()).unwrap();
            assert_eq!(fired.kind, Some(kind), "{word}");
            assert_eq!(to_value(&fired), entry, "{word}: written as read");
        }
    }

    #[test]
    fn a_nested_notification_wraps_the_inner_one_and_moves_no_outer_stamp() {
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
                subnet_marking_stamps: None,
                outer_marking_stamp: None,
                marking_stamp: 4,
                running: false,
                running_stamp: 0,
            }),
            marking_stamp: 42,
            running: false,
            running_stamp: 0,
        };
        assert!(!n.is_state(), "the outer stamp does not move");
        assert_eq!(
            to_value(&n),
            json!({"method": "nested", "params": {
                "path": [{"place": "Depot", "token": "17", "net": "cabin"}], "nested_id": "3",
                "event": {"method": "added", "params": {
                    "place": "Door", "id": "1", "label": "\"Ada\"",
                    "marking_stamp": 4, "running": false, "running_stamp": 0}},
                "marking_stamp": 42, "running": false, "running_stamp": 0}})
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
        // A key with a fraction is a JSON number.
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

    /// A reservation is told as `reserved`, shaped as a `launched` with
    /// `reserved_at` in place of `launched_at`, and raises the stamp;
    /// the `launched` of a firing that was reserved tells no `tokens`, and
    /// carries `launch_value` only when its launch handed one: `false`, `0`
    /// and `""` among them, and a whole number without a fraction.
    #[test]
    fn a_reservation_tells_its_tokens_and_its_launch_tells_only_its_value() {
        let reserved = Notification::Reserved {
            amounts: Vec::new(),
            due_at: None,
            firing: 3,
            transition: "Go".into(),
            reserved_at: "2026-12-10T10:00:00.000Z".into(),
            tokens: vec![FiringToken {
                arc: "car".into(),
                place: "Queue".into(),
                port: None,
                id: "1".into(),
                does: Does::Take,
            }],
            room_reserved: Vec::new(),
            left_behind: Vec::new(),
            times: None,
            subnet_marking_stamps: None,
            outer_marking_stamp: None,
            marking_stamp: 5,
            running: false,
            running_stamp: 0,
        };
        assert_eq!(
            reserved.to_line().unwrap(),
            r#"{"method":"reserved","params":{"firing":3,"transition":"Go","reserved_at":"2026-12-10T10:00:00.000Z","tokens":[{"arc":"car","place":"Queue","id":"1","does":"take"}],"marking_stamp":5,"running":false,"running_stamp":0}}"#
        );
        assert_eq!(reserved.method(), "reserved");
        let launched = |launch_value| Notification::Launched {
            amounts: Vec::new(),
            deadline_at: None,
            due_at: None,
            firing: 3,
            transition: "Go".into(),
            launched_at: "2026-12-10T10:01:00.000Z".into(),
            tokens: None,
            launch_value,
            room_reserved: Vec::new(),
            left_behind: Vec::new(),
            times: None,
            subnet_marking_stamps: None,
            outer_marking_stamp: None,
            marking_stamp: 6,
            running: false,
            running_stamp: 0,
        };
        let head = r#"{"method":"launched","params":{"firing":3,"transition":"Go","launched_at":"2026-12-10T10:01:00.000Z","#;
        let tail = r#""marking_stamp":6,"running":false,"running_stamp":0}}"#;
        for (value, written) in [
            (None, ""),
            (Some(LaunchValue::Bool(true)), r#""launch_value":true,"#),
            (Some(LaunchValue::Number(2.5)), r#""launch_value":2.5,"#),
            (Some(LaunchValue::Number(3.0)), r#""launch_value":3,"#),
            (Some(LaunchValue::Number(0.0)), r#""launch_value":0,"#),
            (Some(LaunchValue::Number(-0.0)), r#""launch_value":0,"#),
            (Some(LaunchValue::Number(-7.0)), r#""launch_value":-7,"#),
            (Some(LaunchValue::Number(-0.5)), r#""launch_value":-0.5,"#),
            (
                Some(LaunchValue::Whole(9_007_199_254_740_993)),
                r#""launch_value":9007199254740993,"#,
            ),
            (
                Some(LaunchValue::Number(1e19)),
                r#""launch_value":10000000000000000000,"#,
            ),
            (
                Some(LaunchValue::Number(1e300)),
                r#""launch_value":1e+300,"#,
            ),
            (Some(LaunchValue::Bool(false)), r#""launch_value":false,"#),
            (
                Some(LaunchValue::Text(String::new())),
                r#""launch_value":"","#,
            ),
            (
                Some(LaunchValue::Text("left".into())),
                r#""launch_value":"left","#,
            ),
        ] {
            let n = launched(value);
            assert_eq!(n.to_line().unwrap(), format!("{head}{written}{tail}"));
            let back: Notification = serde_json::from_str(&n.to_line().unwrap()).unwrap();
            assert_eq!(back, n);
        }
        for n in [reserved, launched(None)] {
            assert!(n.is_state(), "{} raises the stamp", n.method());
            let back: Notification = serde_json::from_str(&n.to_line().unwrap()).unwrap();
            assert_eq!(back, n);
        }
    }

    #[test]
    fn the_firing_notifications_carry_the_firing_and_each_token_as_an_object() {
        let launched = Notification::Launched {
            amounts: Vec::new(),
            deadline_at: None,
            due_at: None,
            firing: 7,
            transition: "Sort".into(),
            launched_at: "2026-12-08T10:00:00.000Z".into(),
            tokens: Some(vec![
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
            ]),
            launch_value: None,
            room_reserved: Vec::new(),
            left_behind: Vec::new(),
            times: None,
            subnet_marking_stamps: None,
            outer_marking_stamp: None,
            marking_stamp: 12,
            running: false,
            running_stamp: 0,
        };
        assert_eq!(
            to_value(&launched),
            json!({"method": "launched", "params": {"firing": 7, "transition": "Sort",
                "launched_at": "2026-12-08T10:00:00.000Z", "tokens": [
                    {"arc": "parcel", "place": "Receiving", "id": "1", "does": "take"},
                    {"arc": "rates", "place": "Level 3", "port": "Rates", "id": "3", "does": "read"}],
                "marking_stamp": 12, "running": false, "running_stamp": 0}})
        );
        let landed = Notification::Landed {
            amounts: Vec::new(),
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
            note: Some("a robin at hub 2".into()),
            duration_ms: 12.5,
            subnet_marking_stamps: None,
            outer_marking_stamp: None,
            marking_stamp: 13,
            running: false,
            running_stamp: 0,
        };
        assert_eq!(
            to_value(&landed),
            json!({"method": "landed", "params": {"firing": 7, "transition": "Sort",
                "produced": [{"arc": "sorted", "place": "Sorting", "id": "1", "label": "1",
                    "fill": "#d94f4f", "keys": {"species": "Robin", "legs": 2, "flies": true}}],
                "note": "a robin at hub 2",
                "duration_ms": 12.5, "marking_stamp": 13, "running": false, "running_stamp": 0}})
        );
        let failed = Notification::Failed {
            amounts: Vec::new(),
            firing: 8,
            transition: "Glaze".into(),
            kind: FailureKind::TransitionFunction,
            error: "cracked".into(),
            put_back: vec![PutBack {
                arc: "cup".into(),
                place: "Bench".into(),
                port: None,
                id: "2".into(),
            }],
            abandoned: false,
            subnet_marking_stamps: None,
            outer_marking_stamp: None,
            marking_stamp: 14,
            running: false,
            running_stamp: 0,
        };
        assert_eq!(
            to_value(&failed),
            json!({"method": "failed", "params": {"firing": 8, "transition": "Glaze",
                "kind": "transition_function", "error": "cracked",
                "put_back": [{"arc": "cup", "place": "Bench", "id": "2"}],
                "marking_stamp": 14, "running": false, "running_stamp": 0}})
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
        let kind: FailureKind = serde_json::from_value(json!("body")).unwrap();
        assert_eq!(
            kind,
            FailureKind::Other("body".into()),
            "an older runner's word is no kind of this version's"
        );
        for (kind, word) in [
            (FailureKind::TransitionFunction, "transition_function"),
            (FailureKind::PlacementFunction, "placement_function"),
            (FailureKind::NetFunction, "net_function"),
            (FailureKind::TokenCopy, "token_copy"),
            (FailureKind::ParameterCopy, "parameter_copy"),
            (FailureKind::Unplaced, "result"),
            (FailureKind::Cancelled, "cancelled"),
            (FailureKind::TimedOut, "timed_out"),
            (FailureKind::DeadlinePassed, "deadline_passed"),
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
            subnet_marking_stamps: None,
            outer_marking_stamp: None,
            marking_stamp: 2,
            running: false,
            running_stamp: 0,
        };
        assert_eq!(
            to_value(&added),
            json!({"method": "added", "params": {"place": "Light", "id": "1", "label": "Red",
                   "fill": "#ff6347", "marking_stamp": 2, "running": false, "running_stamp": 0}})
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
            subnet_marking_stamps: None,
            outer_marking_stamp: None,
            marking_stamp: 9,
            running: false,
            running_stamp: 0,
        };
        assert!(n.is_state(), "it moves the stamp as the hidden one would");
        assert_eq!(
            to_value(&n),
            json!({"method": "hidden", "params": {"kind": "mutated", "place": "Savanna",
                   "marking_stamp": 9, "running": false, "running_stamp": 0}})
        );
    }

    #[test]
    fn a_change_of_a_port_carries_the_stamp_across_it() {
        let mut n = Notification::Removed {
            place: "Level 3".into(),
            port: Some("Lobby".into()),
            id: "4".into(),
            firing: None,
            subnet_marking_stamps: None,
            outer_marking_stamp: None,
            marking_stamp: 43,
            running: false,
            running_stamp: 0,
        };
        n.across(Some(BTreeMap::from([("Level 3".to_owned(), 8)])), None);
        assert_eq!(
            to_value(&n),
            json!({"method": "removed", "params": {"place": "Level 3", "port": "Lobby", "id": "4",
                   "subnet_marking_stamps": {"Level 3": 8},
                   "marking_stamp": 43, "running": false, "running_stamp": 0}})
        );
        let back: Notification = serde_json::from_value(to_value(&n)).unwrap();
        assert_eq!(back, n);
        let mut enabled = Notification::Enabled {
            transitions: EnabledTransitions::default(),
            threads: None,
            marking_stamp: 1,
            running: false,
            running_stamp: 0,
        };
        let before = enabled.clone();
        enabled.across(None, Some(9));
        assert_eq!(enabled, before, "not a change of tokens");
    }

    /// A `reserved` and a `launched` carry the room and what was left
    /// behind, each only when there is some, and an `enabled` entry its
    /// `held_back`; each is read back as written.
    #[test]
    fn a_firing_tells_what_it_holds_and_an_entry_why_it_is_held_back() {
        let reserved = json!({"method": "reserved", "params": {"firing": 1, "transition": "Stock",
            "reserved_at": "2026-12-12T10:00:00.000Z", "tokens": [],
            "room_reserved": [{"place": "Shelf", "room": 1}],
            "left_behind": [{"arc": "all", "left": 2, "place": "Shelf", "limit": "room"}],
            "marking_stamp": 3, "running": false, "running_stamp": 0}});
        let read: Notification = serde_json::from_value(reserved.clone()).unwrap();
        let Notification::Reserved {
            room_reserved,
            left_behind,
            ..
        } = &read
        else {
            panic!("a reserved")
        };
        assert_eq!((room_reserved.len(), left_behind.len()), (1, 1));
        assert_eq!(to_value(&read), reserved);
        let launched = json!({"method": "launched", "params": {"firing": 2, "transition": "Pass",
            "launched_at": "2026-12-12T10:00:00.000Z", "tokens": [],
            "room_reserved": [{"place": "Orders In", "nested_id": "4", "room": 1}],
            "marking_stamp": 4, "running": false, "running_stamp": 0}});
        let read: Notification = serde_json::from_value(launched.clone()).unwrap();
        assert_eq!(to_value(&read), launched);
        let enabled = json!({"method": "enabled", "params": {"transitions": {"Stock": {
            "enabling_degree": 0, "waiting_for_free_token": false, "firable": false,
            "waiting_for_thread": false,
            "held_back": {"limit": "minimum", "arc": "n", "place": "Inbox"}}},
            "marking_stamp": 4, "running": false, "running_stamp": 0}});
        let read: Notification = serde_json::from_value(enabled.clone()).unwrap();
        let Notification::Enabled { transitions, .. } = &read else {
            panic!("an enabled")
        };
        assert_eq!(
            transitions.0[0]
                .1
                .held_back
                .as_ref()
                .map(|held| held.arc.as_str()),
            Some("n")
        );
        assert_eq!(to_value(&read), enabled);
    }

    #[test]
    fn enabled_names_each_transition_with_its_degree_in_declared_order() {
        let enabling =
            |enabling_degree, waiting_for_free_token, firable, waiting_for_thread| Enabling {
                due: None,
                enabled_since: None,
                timing_failed: false,
                enabling_degree,
                waiting_for_free_token,
                firable,
                waiting_for_thread,
                outranked_by: None,
                enabling_failed: false,
                binding_failed: false,
                priority_failed: false,
                held_back: None,
                waiting_for_work_inside: None,
                failure_inside: None,
                no_completion_criteria: None,
            };
        let n = Notification::Enabled {
            transitions: EnabledTransitions(vec![
                ("Sort".to_owned(), enabling(2, false, false, false)),
                ("Change".to_owned(), enabling(0, true, true, false)),
                ("Ack".to_owned(), enabling(1, false, true, true)),
            ]),
            threads: None,
            marking_stamp: 4,
            running: false,
            running_stamp: 0,
        };
        assert_eq!(
            n.to_line().unwrap(),
            concat!(
                r#"{"method":"enabled","params":{"transitions":{"#,
                r#""Sort":{"enabling_degree":2,"waiting_for_free_token":false,"firable":false,"waiting_for_thread":false},"#,
                r#""Change":{"enabling_degree":0,"waiting_for_free_token":true,"firable":true,"waiting_for_thread":false},"#,
                r#""Ack":{"enabling_degree":1,"waiting_for_free_token":false,"firable":true,"waiting_for_thread":true}},"#,
                r#""marking_stamp":4,"running":false,"running_stamp":0}}"#
            ),
            "in the order given, not by name, and no threads where the threads in use are unchanged"
        );
        let back: Notification = serde_json::from_str(&n.to_line().unwrap()).unwrap();
        assert_eq!(back, n, "and read back in that order");
    }

    #[test]
    fn enabled_carries_the_threads_in_use_as_pairs_in_ascending_per_thread() {
        let n = Notification::Enabled {
            transitions: EnabledTransitions::default(),
            threads: Some(ThreadLimit {
                limit: 4,
                in_use: vec![(1, 2), (10, 3)],
                refused: false,
            }),
            marking_stamp: 5,
            running: true,
            running_stamp: 1,
        };
        assert_eq!(
            to_value(&n),
            json!({"method": "enabled", "params": {"transitions": {},
                   "threads": {"limit": 4, "in_use": [[1, 2], [10, 3]]},
                   "marking_stamp": 5, "running": true, "running_stamp": 1}})
        );
        let back: Notification = serde_json::from_value(to_value(&n)).unwrap();
        assert_eq!(back, n);
    }

    /// `refused` is written only while it holds, and read as `true` or
    /// absent: a reader refuses `false`.
    #[test]
    fn threads_carry_refused_only_while_the_system_refuses_a_thread() {
        let held = ThreadLimit {
            limit: 4,
            in_use: vec![(1, 1)],
            refused: true,
        };
        let written = serde_json::to_value(&held).unwrap();
        assert_eq!(
            written,
            json!({"limit": 4, "in_use": [[1, 1]], "refused": true})
        );
        assert_eq!(
            serde_json::from_value::<ThreadLimit>(written).unwrap(),
            held
        );
        let free = ThreadLimit {
            refused: false,
            ..held
        };
        let written = serde_json::to_value(&free).unwrap();
        assert_eq!(written, json!({"limit": 4, "in_use": [[1, 1]]}));
        assert_eq!(
            serde_json::from_value::<ThreadLimit>(written).unwrap(),
            free
        );
        let refused = serde_json::from_value::<ThreadLimit>(
            json!({"limit": 4, "in_use": [], "refused": false}),
        )
        .unwrap_err();
        assert!(refused.to_string().contains("`false`"), "{refused}");
    }

    /// An entry carries `enabling_failed` only while its guard or a filter
    /// fails, after `outranked_by` and before `priority_failed`, as the
    /// Python runner writes it, and is read back as written.
    #[test]
    fn an_entry_carries_enabling_failed_only_while_it_holds() {
        let failed = Enabling {
            enabling_failed: true,
            ..Enabling::default()
        };
        assert_eq!(
            serde_json::to_string(&failed).unwrap(),
            concat!(
                r#"{"enabling_degree":0,"waiting_for_free_token":false,"firable":false,"#,
                r#""waiting_for_thread":false,"enabling_failed":true}"#
            )
        );
        let read: Enabling = serde_json::from_value(to_value(&failed)).unwrap();
        assert_eq!(read, failed);
        let both = Enabling {
            outranked_by: Some(OutrankedBy {
                transition: "High".into(),
                priority: 5.0,
                firing: None,
            }),
            priority_failed: true,
            ..failed
        };
        let written = serde_json::to_string(&both).unwrap();
        assert!(
            written.ends_with(concat!(
                r#""outranked_by":{"transition":"High","priority":5.0},"#,
                r#""enabling_failed":true,"priority_failed":true}"#
            )),
            "{written}"
        );
        let unfailed = to_value(Enabling::default());
        assert!(unfailed.get("enabling_failed").is_none(), "{unfailed}");
        let read: Enabling = serde_json::from_value(unfailed).unwrap();
        assert!(!read.enabling_failed, "absent reads as false");
    }

    /// An entry carries `binding_failed` only while its binding function
    /// fails, after `enabling_failed` and before `priority_failed`, as the
    /// Python runner writes it, and is read back as written (PROTOCOL.md
    /// §5.2, §7.2).
    #[test]
    fn an_entry_carries_binding_failed_only_while_it_holds() {
        let failed = Enabling {
            binding_failed: true,
            ..Enabling::default()
        };
        assert_eq!(
            serde_json::to_string(&failed).unwrap(),
            concat!(
                r#"{"enabling_degree":0,"waiting_for_free_token":false,"firable":false,"#,
                r#""waiting_for_thread":false,"binding_failed":true}"#
            )
        );
        let read: Enabling = serde_json::from_value(to_value(&failed)).unwrap();
        assert_eq!(read, failed);
        let all = Enabling {
            enabling_failed: true,
            priority_failed: true,
            ..failed
        };
        assert!(
            serde_json::to_string(&all).unwrap().ends_with(
                r#""enabling_failed":true,"binding_failed":true,"priority_failed":true}"#
            )
        );
        let unfailed = to_value(Enabling::default());
        assert!(unfailed.get("binding_failed").is_none(), "{unfailed}");
        let read: Enabling = serde_json::from_value(unfailed).unwrap();
        assert!(!read.binding_failed, "absent reads as false");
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
    /// the field.
    #[test]
    fn an_enabled_entry_without_any_of_its_four_is_refused() {
        let line = json!({"method": "enabled", "params": {"transitions": {"Sort":
            {"enabling_degree": 1, "waiting_for_free_token": false, "firable": true,
             "waiting_for_thread": false}},
            "marking_stamp": 4, "running": false, "running_stamp": 0}});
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

    /// A `try_failed` and a `try_launched` are state notifications, each
    /// written with its firing, transition and try's number; a try's
    /// failure says its kind, error and when the next is due, and
    /// `abandoned` only when true. Each reads back as written.
    #[test]
    fn a_try_failed_and_a_try_launched_read_back_as_written() {
        let failed = Notification::TryFailed {
            firing: 3,
            transition: "Charge".into(),
            try_number: 1,
            kind: FailureKind::TimedOut,
            error: "too slow".into(),
            next_try_at: "2027-01-15T08:00:01.000Z".into(),
            abandoned: true,
            subnet_marking_stamps: None,
            outer_marking_stamp: None,
            marking_stamp: 5,
            running: true,
            running_stamp: 1,
        };
        let launched = Notification::TryLaunched {
            firing: 3,
            transition: "Charge".into(),
            try_number: 2,
            launched_at: "2027-01-15T08:00:01.000Z".into(),
            subnet_marking_stamps: None,
            outer_marking_stamp: None,
            marking_stamp: 6,
            running: true,
            running_stamp: 1,
        };
        assert!(failed.is_state() && launched.is_state());
        assert_eq!(
            (failed.method(), launched.method()),
            ("try_failed", "try_launched")
        );
        assert_eq!(
            to_value(&failed),
            json!({"method": "try_failed", "params": {"firing": 3, "transition": "Charge",
                "try_number": 1, "kind": "timed_out", "error": "too slow",
                "next_try_at": "2027-01-15T08:00:01.000Z", "abandoned": true,
                "marking_stamp": 5, "running": true, "running_stamp": 1}})
        );
        assert_eq!(
            to_value(&launched),
            json!({"method": "try_launched", "params": {"firing": 3, "transition": "Charge",
                "try_number": 2, "launched_at": "2027-01-15T08:00:01.000Z",
                "marking_stamp": 6, "running": true, "running_stamp": 1}})
        );
        for mut line in [failed, launched] {
            let back: Notification = serde_json::from_value(to_value(&line)).unwrap();
            assert_eq!(back, line);
            // Of a firing that reads a token at a port, each tells the stamp across it.
            line.across(Some(BTreeMap::from([("Dock".to_owned(), 5)])), Some(9));
            let written = to_value(&line);
            assert_eq!(
                (
                    &written["params"]["subnet_marking_stamps"],
                    &written["params"]["outer_marking_stamp"]
                ),
                (&json!({"Dock": 5}), &json!(9))
            );
            let back: Notification = serde_json::from_value(written).unwrap();
            assert_eq!(back, line);
        }
        let quiet: Notification = serde_json::from_value(json!({"method": "try_failed",
            "params": {"firing": 3, "transition": "Charge", "try_number": 1,
            "kind": "placement_function", "error": "declined",
            "next_try_at": "2027-01-15T08:00:01.000Z",
            "marking_stamp": 5, "running": false, "running_stamp": 0}}))
        .unwrap();
        assert!(matches!(
            quiet,
            Notification::TryFailed {
                abandoned: false,
                ..
            }
        ));
    }

    /// A heartbeat's four counts are always written, `reserved` directly
    /// before `in_flight`, then `between_tries`, and one that leaves any out
    /// is refused, naming it; `longest` is written only while a firing is in
    /// flight, with `path` and `nested_id` only for a firing inside.
    #[test]
    fn a_heartbeat_tells_four_counts_and_the_longest_firing() {
        let idle = json!({"method": "heartbeat", "params": {"reserved": 2, "in_flight": 0,
            "between_tries": 1, "abandoned": 1, "marking_stamp": 4, "running": true, "running_stamp": 1}});
        let read: Notification = serde_json::from_value(idle.clone()).unwrap();
        let Notification::Heartbeat {
            reserved,
            in_flight,
            abandoned,
            longest,
            ..
        } = &read
        else {
            panic!("a heartbeat");
        };
        assert_eq!(
            (*reserved, *in_flight, *abandoned, longest),
            (2, 0, 1, &None)
        );
        assert_eq!(to_value(&read), idle);
        assert_eq!(
            read.to_line().unwrap(),
            r#"{"method":"heartbeat","params":{"reserved":2,"in_flight":0,"between_tries":1,"abandoned":1,"marking_stamp":4,"running":true,"running_stamp":1}}"#
        );
        for field in ["reserved", "in_flight", "between_tries", "abandoned"] {
            refused_without(&idle, &["params", field]);
        }
        let busy = Notification::Heartbeat {
            reserved: 0,
            in_flight: 3,
            between_tries: 0,
            abandoned: 0,
            longest: Some(Longest {
                firing: 7,
                transition: "Sort".into(),
                launched_at: "2026-12-08T10:00:00.000Z".into(),
                path: Some(vec![cabin()]),
                nested_id: Some("3".into()),
                cancel_asked: false,
            }),
            marking_stamp: 42,
            running: true,
            running_stamp: 1,
        };
        assert_eq!(
            to_value(&busy),
            json!({"method": "heartbeat", "params": {"reserved": 0, "in_flight": 3,
                "between_tries": 0, "abandoned": 0,
                "longest": {"firing": 7, "transition": "Sort",
                            "launched_at": "2026-12-08T10:00:00.000Z",
                            "path": [{"place": "Depot", "token": "17", "net": "cabin"}],
                            "nested_id": "3"},
                "marking_stamp": 42, "running": true, "running_stamp": 1}})
        );
    }
}
