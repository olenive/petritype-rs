//! The answer to `get_state`: the net's shape, its transitions, its
//! marking and its progress.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{
    Amount, Does, FailureKind, FiringAmount, Keys, Level, OutrankedBy, PathStep, ThreadLimit,
    Topology, WaitingAmount,
};

/// The answer to `get_state` (PROTOCOL.md §5).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct State {
    /// Always 4 here ([`PROTOCOL_VERSION`](super::PROTOCOL_VERSION)).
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
    pub marking_stamp: u64,
    /// See PROTOCOL.md §4.
    pub running: bool,
    /// How often `running` has changed (PROTOCOL.md §4).
    pub running_stamp: u64,
    /// The clock the net goes by, the loaded net's for a net inside it.
    pub clock: Clock,
    /// The shape, by names.
    pub topology: Topology,
    /// Each transition's state, by name.
    pub transitions: BTreeMap<String, TransitionState>,
    /// The tokens.
    pub marking: Marking,
    /// Firing statistics kept by the runner.
    pub progress: Progress,
    /// The net's own firings whose functions the engine abandoned and which
    /// have not yet been told returned (§5, §6.3).
    pub abandoned: Vec<AbandonedFiring>,
    /// The loaded net's thread limit, threads in use and refusal of a
    /// thread, the same in every net's state (§5).
    pub threads: ThreadLimit,
    /// The inner net's path, for the state of an inner net (§12.3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<Vec<PathStep>>,
    /// The inner net's nested id, for the state of an inner net.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nested_id: Option<String>,
    /// The template that built the inner net, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    /// The firings that hold the inner net, oldest first: each, reserved,
    /// in flight or its function abandoned, took or reads the token that
    /// carries it directly. Absent when none does, and for a net held only
    /// because a net around it is (PROTOCOL.md §12.3). The state is the net
    /// as it was when they took their tokens.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held_by: Vec<Holder>,
    /// What the net waits for, a reading (PROTOCOL.md §4, §5); absent where
    /// nothing waits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting: Option<Waiting>,
}

/// What a net waits for, as its library answers it (PROTOCOL.md §5
/// `waiting`): its `kind`, `words` for people, and the fields that kind
/// carries, each absent where it has none. Paths run from the loaded net
/// down, whichever net's state or line carries them, each with the nested
/// id of the net it leads to; both are absent for the loaded net.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Waiting {
    /// Which of the six it is.
    pub kind: WaitingKind,
    /// The runtime's sentence for people, which ends where it is.
    pub words: String,
    /// The firing reserved, between tries, or whose try or deadline is due.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub firing: Option<u64>,
    /// The transition, by its name in its net.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition: Option<String>,
    /// The way down to the net it is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<Vec<PathStep>>,
    /// That net's nested id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nested_id: Option<String>,
    /// For the clock, the instant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    /// For the clock, what is due then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub what: Option<WaitingDue>,
    /// For the clock, whether it is the deadline of a firing between tries
    /// whose transition is switched off; always sent on a clock wait.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub switched_off: Option<bool>,
    /// For a launch, what the net waits for on the clock beside it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock: Option<Box<Waiting>>,
    /// For a free token or a net held still, the token; absent of kind `held`
    /// where the net whose state it is, at `path`, is itself held.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<WaitingToken>,
    /// For a free token, what the transition would take of an amount that other
    /// firings read too much of, in place of `token`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amount: Option<WaitingAmount>,
    /// For a free token, what the transition would do with it.
    #[serde(default, rename = "use", skip_serializing_if = "Option::is_none")]
    pub token_use: Option<WaitingUse>,
    /// For a free token or a net held still, the firing that holds it; for a
    /// thread, the firing that has one; for the clock, the firing that holds
    /// the net what is due is in, absent where none does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub holder: Option<WaitingHolder>,
}

/// Why a run ended, as `ended_because` and `reasons` of an `execution_stopped`
/// name it, in that order (PROTOCOL.md §6.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EndReason {
    /// The clock reads the run's `until`.
    InstantReached,
    /// It was stopped.
    Stopped,
    /// Its limit on launches is spent.
    LaunchLimitReached,
    /// It waits for something that it cannot bring about itself.
    Waiting,
    /// It may move the clock no further.
    HorizonReached,
    /// Nothing is left for it to do, and it waits for nothing.
    AtRest,
}

/// One thing that a run that stopped waits for (PROTOCOL.md §6.3), its `path`
/// from the loaded net down.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitedFor {
    /// What it is; `clock` for whatever has an instant.
    pub kind: WaitedForKind,
    /// The runtime's sentence for people, which ends where it is.
    pub words: String,
    /// The way down to the net it is in, or that is held.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<Vec<PathStep>>,
    /// That net's nested id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nested_id: Option<String>,
    /// Its transition, by name in its net.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition: Option<String>,
    /// Its firing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub firing: Option<u64>,
    /// Its instant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    /// What is due then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub what: Option<WaitingDue>,
    /// Everything known to hold it back, absent where nothing is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_back_by: Option<Vec<HeldBackBy>>,
}

/// The kinds of [`WaitedFor`]: those of a [`Waiting`], and two more.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitedForKind {
    /// Something due at an instant.
    Clock,
    /// A firing reserved waits for its launch.
    Launch,
    /// A launch waits for a thread.
    Thread,
    /// A firing between tries waits for its switch.
    Switch,
    /// A transition waits for a token in use.
    FreeToken,
    /// A net that a firing holds has something enabled.
    Held,
    /// An abandoned function has not returned.
    AbandonedFunction,
    /// A firing is in flight in a net that is held, so that it cannot land.
    InFlight,
}

/// One thing that holds back what a run that stopped waits for (PROTOCOL.md
/// §6.3): its `kind`, and the fields that kind carries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldBackBy {
    /// Which of the seven it is.
    pub kind: HeldBackByKind,
    /// The firing that holds the net, uses the token or the amount, has the
    /// thread, or whose abandoned function has not returned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub holder: Option<WaitingHolder>,
    /// When that firing is tried again, where it is between tries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_try_at: Option<String>,
    /// For `not_fired_here`, why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<NotFiredHere>,
    /// For `outranked`, by what.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outranked_by: Option<super::OutrankedBy>,
    /// For `token`, the token in use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<WaitingToken>,
    /// For `token`, the amount being read, in place of `token`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amount: Option<WaitingAmount>,
    /// For `token`, what the transition would do with it.
    #[serde(default, rename = "use", skip_serializing_if = "Option::is_none")]
    pub token_use: Option<WaitingUse>,
}

/// The kinds of [`HeldBackBy`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeldBackByKind {
    /// A firing holds its net.
    HeldNet,
    /// The token or the amount it would use is in use.
    Token,
    /// A firing has the thread.
    Thread,
    /// The run fires nothing new in its net.
    NotFiredHere,
    /// Something of higher priority goes first.
    Outranked,
    /// An abandoned function has not returned.
    AbandonedFunction,
    /// Its transition is switched off.
    SwitchedOff,
}

/// Why a run fires nothing new in a net.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotFiredHere {
    /// The net is around the run's, or beside it.
    Around,
    /// It is driven, or inside a net that is.
    Driven,
    /// It is held still for a transition that waits.
    HeldStill,
}

/// The kinds of [`Waiting`], in the order the first that holds is told.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitingKind {
    /// A firing reserved waits for its launch.
    Launch,
    /// In the state of a net inside only: all it would launch waits for a
    /// thread that a firing outside it has.
    Thread,
    /// Something due later on the clock.
    Clock,
    /// A firing between tries waits for its switch.
    Switch,
    /// A transition waits for a token in use.
    FreeToken,
    /// A net a firing holds still has something enabled: one a token carries,
    /// or, with no `token`, the net whose state it is, which may have a firing
    /// reserved instead.
    Held,
}

/// What is due on the clock a [`Waiting`] waits for, its
/// [`what`](Waiting::what).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitingDue {
    /// A timed transition, enabled, is due to fire.
    Fire,
    /// A transition that reads external state is asked again.
    Recheck,
    /// A firing's next try.
    Try,
    /// A firing's net-time deadline.
    Deadline,
}

/// What a transition that waits for a free token would do with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitingUse {
    /// Take it.
    Take,
    /// Read it.
    Read,
    /// Have its reset arc's filter over all handed it.
    Handed,
    /// None of those: another token at one of its places.
    AtPlace,
    /// Change, at its ports, a subnet that another firing reads whole.
    Change,
}

/// A token a [`Waiting`] names: `{place, port?, id}`, a port's by its
/// pair, its id a string; or, with no `id`, the subnet of the subnet place `place`,
/// which a read arc reads whole.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitingToken {
    /// The place, or the subnet place whose port it is.
    pub place: String,
    /// The port, for a token at one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<String>,
    /// Its id there; absent for a subnet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

/// What a transition with no binding waits for along an arc whose filter
/// accepts only a token with nothing in flight inside, and has accepted none
/// (PROTOCOL.md §5.2): `{arc, token, holder}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkInside {
    /// The arc, by name.
    pub arc: String,
    /// The first token the filter refused for the work inside it alone.
    pub token: WaitingToken,
    /// The firing in flight in a net that token carries, as a [`Waiting`]
    /// names a holder, its `state` `"in_flight"`.
    pub holder: WaitingHolder,
}

/// Why the filter of an arc of a transition with no binding refused a token
/// for its key `quiescent` or `completed`: a guard, a filter or a binding function
/// failed as the nets the token carries were judged, so the key is false (PROTOCOL.md
/// §5.2): `{key, place, port?, token?, path, nested_id, transition?, criterion?,
/// error_type, message}`, one of `transition` and `criterion`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailureInside {
    /// The key, by its name.
    pub key: String,
    /// The place of the first token so refused, a port's by its subnet place.
    pub place: String,
    /// The port, for a token at a port of a subnet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<String>,
    /// The token's id there; absent where the arc reads the whole subnet of `place`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    /// The way down from the loaded net to the net in which the function
    /// failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<Vec<PathStep>>,
    /// That net's nested id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nested_id: Option<String>,
    /// The transition that could not be judged, by its name in its net.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition: Option<String>,
    /// The place that the completion criterion names which could not be judged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub criterion: Option<CriterionPlace>,
    /// The kind of error the function failed with; this library's is
    /// `"panic"`.
    pub error_type: String,
    /// What the function failed with, in words.
    pub message: String,
}

/// The place that a completion criterion names: `{place, port?}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CriterionPlace {
    /// The place, a port's by its subnet place.
    pub place: String,
    /// The port, for one of a subnet place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<String>,
}

/// The firing that holds a token a [`Waiting`] names, has the thread one
/// waits for, or holds the net something one of kind `clock` names is due
/// in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitingHolder {
    /// The firing, in its net.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub firing: Option<u64>,
    /// Its transition, by its name in its net.
    pub transition: String,
    /// The way down to its net from the loaded net.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<Vec<PathStep>>,
    /// That net's nested id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nested_id: Option<String>,
    /// How it holds the token, the thread or the net.
    pub state: WaitingHolderState,
    /// Whether its cancel was asked and it has not ended: `true` on the wire
    /// once it was, the key absent otherwise (§6.3).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cancel_asked: bool,
}

/// How a firing holds what a [`Waiting`] names it for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitingHolderState {
    /// The firing reads it.
    Reads,
    /// The firing's function, abandoned, keeps it.
    Keeps,
    /// A firing in flight in a net the token carries, or with the thread;
    /// or, of a net something is due or enabled in, one that has taken the
    /// token that carries it or has an arc on a port of its subnet.
    InFlight,
    /// A firing reserved in a net the token carries; or, of a net something
    /// is due or enabled in, holding it as one in flight does.
    Reserved,
    /// A firing between tries, in a net the token carries or holding a net as
    /// one reserved does.
    BetweenTries,
}

/// The clock a net goes by, as a state tells it: `{"kind": "real", "now"}`
/// or `{"kind": "simulated", "now", "rate"}`, with `next_due` when
/// anything is due in the loaded net's tree.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Clock {
    /// `real` or `simulated`.
    pub kind: ClockKind,
    /// Its reading.
    pub now: String,
    /// The rate of a simulated clock: absent for the real clock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate: Option<Rate>,
    /// The earliest instant anything is due in the loaded net's tree, its
    /// `next_due` (§5): a timed transition's due instant, a recheck or a
    /// firing's net-time deadline. Absent when nothing is due.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_due: Option<String>,
}

/// The kind of a net's clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClockKind {
    /// It follows the time of day.
    Real,
    /// It starts at an instant and runs at a rate.
    Simulated,
}

/// The rate of a simulated clock: a finite number, 0 or more, written
/// without a fraction when it is a whole number (`0`, `60`), as Python
/// writes one. A whole number past 2^53, which an `f64` need not hold, is
/// kept beside it and written as it was sent; any other rate is made with
/// [`Rate::from`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rate(pub f64, Option<i64>);

impl From<f64> for Rate {
    fn from(rate: f64) -> Rate {
        Rate(rate, None)
    }
}

impl Rate {
    /// The rate `rate` that was given as the whole number `whole`, where it
    /// was, which is kept where `rate` is the `f64` nearest to it.
    pub(crate) fn given_as(rate: f64, whole: Option<i64>) -> Rate {
        let past = |whole: &i64| *whole > EXACT as i64 && *whole as f64 == rate;
        Rate(rate, whole.filter(past))
    }
}

/// 2^53: up to it a double holds every whole number.
const EXACT: f64 = 9_007_199_254_740_992.0;

/// Read as it is written, a whole number kept exactly.
impl<'de> Deserialize<'de> for Rate {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let number = serde_json::Number::deserialize(deserializer)?;
        let rate = number
            .as_f64()
            .ok_or_else(|| serde::de::Error::custom("a rate is a finite number"))?;
        Ok(Rate::given_as(rate, number.as_i64()))
    }
}

impl Serialize for Rate {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        // A whole number is written as one, where a double holds it exactly
        // or it was given as one.
        if let Rate(_, Some(whole)) = Rate::given_as(self.0, self.1) {
            serializer.serialize_i64(whole)
        } else if self.0.fract() == 0.0 && (0.0..=EXACT).contains(&self.0) {
            serializer.serialize_u64(self.0 as u64)
        } else {
            serializer.serialize_f64(self.0)
        }
    }
}

/// A firing that holds a net or a token, as a `held_by` names it:
/// reserved, in flight, or its function, abandoned, not yet returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Holder {
    /// The firing's id, in the net it is a firing of.
    pub firing: u64,
    /// Its transition's name, in that net.
    pub transition: String,
    /// That net's nested id, when it is not the loaded net.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nested_id: Option<String>,
    /// Whether the firing is reserved, not launched yet: `true` on the wire
    /// while it is, the key absent otherwise.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reserved: bool,
    /// Whether the firing is between tries: `true` on the wire while it
    /// is, the key absent otherwise.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub between_tries: bool,
    /// Whether its cancel was asked and it has not ended: `true` on the wire
    /// once it was, the key absent otherwise (§6.3).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cancel_asked: bool,
}

/// One transition's state (PROTOCOL.md §5.2).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TransitionState {
    /// The on/off switch.
    pub switched_on: bool,
    /// Whether it could fire now: switched on, its arcs and guard
    /// satisfied, and fewer firings reserved, in flight or between tries
    /// than its auto-concurrency.
    pub enabled: bool,
    /// How many more of its firings could start now.
    pub enabling_degree: u32,
    /// Whether it is enabled with degree 0, its arcs satisfied only by
    /// tokens in use: read by a firing in flight, held by an abandoned
    /// function, or carrying a net with a firing in flight that the arc does
    /// not move (PROTOCOL.md §5.2).
    pub waiting_for_free_token: bool,
    /// Its firings reserved and not yet launched, oldest first, each with
    /// its reservation and its tokens; empty when none is.
    pub reserved: Vec<ReservedFiring>,
    /// Its firings in flight, launched and not yet ended, oldest first,
    /// each with its launch and its tokens; empty when none is.
    pub in_flight: Vec<InFlightFiring>,
    /// Its firings between tries, in the order they were first launched,
    /// each shaped as an `in_flight` entry with its `try_number`, the
    /// tries made so far, and its `next_try_at`; empty when none is.
    pub between_tries: Vec<InFlightFiring>,
    /// Its firings since load or reset (§5.2).
    pub counts: Counts,
    /// Whether it is firable: enabled, and no transition of higher priority
    /// in its net firable or with a firing in flight.
    pub firable: bool,
    /// Whether it waits for a thread: firable, its tokens free, and its
    /// transition function does not fit the thread limit, or needs a
    /// thread while the system refuses one (`threads.refused`).
    pub waiting_for_thread: bool,
    /// The priority of its binding, the oldest; omitted for a
    /// transition with no binding, and for one whose priority function
    /// panicked or answered what is not a finite number, which is then not
    /// firable, as the Python runner does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<f64>,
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
    /// For a timed transition that is enabled, since when: the instant its
    /// wait started. Absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled_since: Option<String>,
    /// For a timed transition that is enabled, the instant it is due, from
    /// which it is firable, priority allowing; a reader that holds it knows
    /// from when, since on a clock that moves it comes due with no event.
    /// Absent otherwise, and where its timing failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due: Option<String>,
    /// Whether its timing failed; written only when it did.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub timing_failed: bool,
    /// The limit that alone keeps it from being enabled, when it has the
    /// tokens for a firing; absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_back: Option<HeldBack>,
    /// The work inside a token it waits for to end, where it has no binding
    /// and an arc's filter asks for nothing in flight inside
    /// ([`WorkInside`]); absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_for_work_inside: Option<WorkInside>,
    /// The failure in a net a token carries that keeps an arc's filter from
    /// accepting the token, where the transition has no binding
    /// ([`FailureInside`]); absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_inside: Option<FailureInside>,
    /// The first token that keeps an arc from being met as it lacks the key
    /// `completed`, no net it carries declaring completion criteria, where the
    /// transition has no binding; absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_completion_criteria: Option<WaitingToken>,
}

/// Why a transition that has the tokens for a firing is not enabled, when
/// a limit alone keeps it so, as its state and its entry in an
/// `enabled` tell it (PROTOCOL.md §5.2): which limit, the transition's arc
/// whose limit it is, and the place. It carries no numbers of a place of tokens:
/// the marking and the topology hold them. At a quantitative place it carries
/// `asked` and `had`, and every further reason in `also`.
///
/// `arc` is the input arc for a minimum or for its own most, the output arc for room, and the
/// input arc that reaches for room in a net its token carries. A place of
/// the transition's own net is named as an arc names its place, `place`
/// with `port` for a port of a subnet place; a place of a net a token
/// carries by that net's `nested_id` and the place's name there, the net
/// of the oldest token the arc would otherwise take.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeldBack {
    /// Which limit.
    pub limit: Limit,
    /// The transition's arc whose limit it is.
    pub arc: String,
    /// The place, or the subnet place of a port.
    pub place: String,
    /// The port of the subnet place `place`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<String>,
    /// The nested id of the net a token carries that the place is in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nested_id: Option<String>,
    /// At a quantitative place, the amount asked: a put less the transition's own
    /// take there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked: Option<Amount>,
    /// The figure it was compared with: what the minimum or a read leaves, the
    /// room, the arc's own most, or the place's number, which the amount is too
    /// small to change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub had: Option<Amount>,
    /// Every further reason the same take does not fit, in the same form; written
    /// only when there are some.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also: Vec<HeldBack>,
}

/// Its numbers are finite, so it is equal to itself.
impl Eq for HeldBack {}

/// Which limit a [`HeldBack`] or a [`LeftBehind`] names: a place's, or, in a
/// `HeldBack` alone, an arc's own.
///
/// Read tolerantly: a word this version does not know is kept as
/// [`Other`](Limit::Other), as written, and the rest is read.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Limit {
    /// `"minimum"`: the fewest tokens a token may leave behind in the place.
    Minimum,
    /// `"room"`: the room under the place's capacity.
    Room,
    /// `"at_most"`: an input arc's own most, which its binding function's
    /// answer is above; of an amount, an output arc's too.
    AtMost,
    /// `"read"`: what other firings read of a quantitative place.
    Read,
    /// `"own_read"`: what the transition itself reads there, in a `HeldBack`'s
    /// `also` alone.
    OwnRead,
    /// A word this version does not know, written back unchanged.
    #[serde(untagged)]
    Other(String),
}

/// The room a firing reserved or in flight holds in one place, for the
/// tokens it may produce there beyond those it has out of it (PROTOCOL.md
/// §5.2, §7.1): a place of the firing's own net as an arc names its place,
/// or one of a net a token it took carries by that net's `nested_id` and
/// the place's name there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomReserved {
    /// The place, or the subnet place of a port.
    pub place: String,
    /// The port of the subnet place `place`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<String>,
    /// The nested id of the net a token carries that the place is in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nested_id: Option<String>,
    /// The room.
    pub room: u32,
}

/// An arc of every token that took fewer tokens than its filter accepted,
/// held to them by a place's limit (PROTOCOL.md §5.2, §7.1): how many it
/// left, and the place whose limit it was, named as in a [`RoomReserved`]:
/// the arc's own for a minimum, the place it feeds for room.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeftBehind {
    /// The input arc's name.
    pub arc: String,
    /// How many tokens its filter accepted that it left in its place.
    pub left: u32,
    /// The place, or the subnet place of a port.
    pub place: String,
    /// The port of the subnet place `place`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<String>,
    /// The nested id of the net a token carries that the place is in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nested_id: Option<String>,
    /// Which limit.
    pub limit: Limit,
}

/// One firing reserved and waiting for its launch, in its transition's
/// state: shaped as an [`InFlightFiring`], with `reserved_at` in place of
/// `launched_at`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReservedFiring {
    /// The firing's id, as its `reserved` gave it.
    pub firing: u64,
    /// When it was reserved, as the heartbeat writes a time.
    pub reserved_at: String,
    /// For a timed transition's firing, the due instant it was chosen for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_at: Option<String>,
    /// Every token it took or reads, in arc order, as its `reserved`
    /// listed them, each with its whole token entry.
    pub tokens: Vec<InFlightToken>,
    /// The room it holds, from its reservation, as its `reserved` told it;
    /// written only when there is some.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub room_reserved: Vec<RoomReserved>,
    /// Each arc of every token a place's limit held to fewer tokens than
    /// its filter accepted, as its `reserved` told them; written only when
    /// there are some.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_behind: Vec<LeftBehind>,
    /// For a firing of a transition that fires in batches, how many times
    /// it does the transition, as its `reserved` told it; written for such
    /// a firing alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub times: Option<u64>,
    /// What it moves and reads at quantitative places, what it takes, then what it
    /// reads, then what it puts, each as declared, with no level; written only when
    /// there is some (§5.2).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub amounts: Vec<FiringAmount>,
    /// Whether its cancel was asked and it has not ended: `true` on the wire
    /// once it was, the key absent otherwise (§6.3).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cancel_asked: bool,
}

/// One firing in flight, in its transition's state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InFlightFiring {
    /// The firing's id, as its `launched` gave it.
    pub firing: u64,
    /// When it was launched, as the heartbeat writes a time.
    pub launched_at: String,
    /// For a timed transition's firing, the due instant it was chosen for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_at: Option<String>,
    /// Its net-time deadline, worked out at its launch, where its
    /// transition declares one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline_at: Option<String>,
    /// Every token it took or reads, in arc order, as its `launched` listed
    /// them, each with its whole token entry.
    pub tokens: Vec<InFlightToken>,
    /// The room it holds, as its `reserved` or its `launched` told it;
    /// written only when there is some.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub room_reserved: Vec<RoomReserved>,
    /// Each arc of every token a place's limit held to fewer tokens than
    /// its filter accepted, as its `reserved` or its `launched` told them;
    /// written only when there are some.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_behind: Vec<LeftBehind>,
    /// For a firing of a transition that fires in batches, how many times
    /// it does the transition, as its `reserved` or its `launched` told
    /// it; written for such a firing alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub times: Option<u64>,
    /// The number of its try: in flight, written only above 1; between
    /// tries, the tries made so far, always written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub try_number: Option<u32>,
    /// When its next try is due, or would have been, where its cancel was
    /// asked; written for a firing between tries alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_try_at: Option<String>,
    /// What it moves and reads at quantitative places, what it takes, then what it
    /// reads, then what it puts, each as declared, with no level; written only when
    /// there is some (§5.2).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub amounts: Vec<FiringAmount>,
    /// Whether its cancel was asked and it has not ended: `true` on the wire
    /// once it was, the key absent otherwise (§6.3).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cancel_asked: bool,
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
    /// A quantitative place's level.
    Amount(Level),
}

/// A port's entry in a [`SubnetMarking`]: what a place of its kind has in a
/// [`Marking`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PortEntry {
    /// Its tokens.
    Tokens(PlaceMarking),
    /// Its level, where it is a quantitative place.
    Amount(Level),
}

/// A subnet place's entry in a [`Marking`] (PROTOCOL.md §12.7).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubnetMarking {
    /// Its subnet, as a token's `nets[]` entry names a net, without `name`.
    pub subnet: SubnetEntry,
    /// Each port's tokens, or its level, by the port's name, as a place gives them.
    pub ports: BTreeMap<String, PortEntry>,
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
    /// Its own `marking_stamp` (PROTOCOL.md §4), as its state says it: a
    /// reader that holds the net knows whether to read it again.
    pub marking_stamp: u64,
    /// How many tokens its own places hold, its ports included; those of a
    /// subnet of its own are counted in that subnet's entry. A hint.
    pub count: usize,
}

/// One place's tokens: the true count and the oldest ones, capped; and,
/// for a place that declares a capacity, what else it holds against it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlaceMarking {
    /// How many tokens the place holds: those present.
    pub count: usize,
    /// For a place that declares a capacity, the tokens a firing reserved
    /// or in flight took from it, which keep their room until it lands or
    /// fails; written exactly for such a place, 0 included, with `coming`.
    /// A port is counted once, the same in both nets' states.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub out: Option<u32>,
    /// For a place that declares a capacity, the room the firings reserved
    /// or in flight hold for the tokens they may produce there, beyond
    /// those each has out of it; written exactly for such a place, 0
    /// included, with `out`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coming: Option<u32>,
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
    /// The firings that hold it, oldest first: those reserved or in flight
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
    /// Its own `marking_stamp` (PROTOCOL.md §4), as its state says it: a
    /// reader that holds the net knows whether to read it again.
    pub marking_stamp: u64,
    /// How many tokens it holds, over all its places: a hint for a badge,
    /// read with the outer state.
    pub count: usize,
}

/// A firing whose function the engine abandoned, not yet returned
/// (PROTOCOL.md §5, §6.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AbandonedFiring {
    /// The firing's id.
    pub firing: u64,
    /// Its transition's name.
    pub transition: String,
    /// The generation the firing was of, for one cancelled by a `reset` or
    /// a `load` (§6.3); absent for the generation now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<u64>,
    /// Why it was abandoned: `timed_out`, `deadline_passed` or `cancelled`.
    pub kind: FailureKind,
    /// When its firing was launched, as the heartbeat writes a time.
    pub launched_at: String,
}

/// Firing statistics (PROTOCOL.md §5.4). Each field is always written, a
/// `null` included, and a progress that leaves one out is refused, naming
/// it.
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

/// A transition's firings, or a net's, reserved, launched, landed and
/// failed (PROTOCOL.md §5.2, §5.4), one count for each moment of a firing:
/// the still reserved and those in flight are reserved less the landed and
/// the failed. For a transition that does not wait for its launch,
/// reserved and launched count at its one moment.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counts {
    /// Reserved: their tokens taken.
    pub reserved: u64,
    /// Launched: their transition functions started.
    pub launched: u64,
    /// Landed: their outputs placed.
    pub landed: u64,
    /// Failed, a cancelled firing included.
    pub failed: u64,
}

impl From<petritype::Counts> for Counts {
    fn from(counts: petritype::Counts) -> Self {
        Counts {
            reserved: counts.reserved,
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
    use crate::protocol::{Place, to_value};

    /// A clock's rate that is a whole number is written without a
    /// fraction, as Python writes it, and read back; a real clock has none.
    #[test]
    fn a_whole_rate_is_written_without_a_fraction() {
        let clock = Clock {
            next_due: None,
            kind: ClockKind::Simulated,
            now: "2030-01-01T00:00:00.000Z".into(),
            rate: Some(Rate::from(60.0)),
        };
        assert_eq!(
            serde_json::to_string(&clock).unwrap(),
            r#"{"kind":"simulated","now":"2030-01-01T00:00:00.000Z","rate":60}"#
        );
        let back: Clock = serde_json::from_value(to_value(&clock)).unwrap();
        assert_eq!(back, clock);
        assert_eq!(serde_json::to_string(&Rate::from(0.0)).unwrap(), "0");
        assert_eq!(serde_json::to_string(&Rate::from(0.5)).unwrap(), "0.5");
        // A whole number no double holds is kept as it is read, beside the
        // rate; one that is not the rate is not kept.
        let large: Rate = serde_json::from_str("9007199254740993").unwrap();
        assert_eq!(large.0, 9_007_199_254_740_992.0);
        assert_eq!(serde_json::to_string(&large).unwrap(), "9007199254740993");
        let mut changed = large;
        changed.0 = 5.0;
        assert_eq!(serde_json::to_string(&changed).unwrap(), "5");
        assert_eq!(Rate::given_as(60.0, Some(60)), Rate::from(60.0));
        assert_eq!(Rate::given_as(2.0, Some((1 << 53) + 1)), Rate::from(2.0));
        assert_eq!(Rate::given_as(1e17, Some((1 << 53) + 1)), Rate::from(1e17));
        let real = Clock {
            next_due: None,
            kind: ClockKind::Real,
            now: "2030-01-01T00:00:00.000Z".into(),
            rate: None,
        };
        assert_eq!(
            to_value(&real),
            json!({"kind": "real", "now": "2030-01-01T00:00:00.000Z"})
        );
    }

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
            autonomous: None,
            keys: Vec::new(),
            style: None,
            group: None,
            capacity: None,
            minimum: None,
            quantity: None,
        };
        assert_eq!(
            to_value(&place),
            json!({"name": "P", "type_name": "u32", "serializable": false})
        );
        for autonomous in [true, false] {
            let nested = Place {
                nested: true,
                autonomous: Some(autonomous),
                ..place.clone()
            };
            assert_eq!(
                to_value(&nested),
                json!({"name": "P", "type_name": "u32", "serializable": false,
                       "nested": true, "autonomous": autonomous})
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
                marking_stamp: 4,
                count: 0,
            }],
            ..token
        };
        assert_eq!(
            to_value(&held)["nets"],
            json!([{"name": "cabin", "nested_id": "3",
                    "path": [{"place": "Depot", "token": "17", "net": "cabin"}],
                    "marking_stamp": 4, "count": 0}])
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
            autonomous: None,
            keys: Vec::new(),
            style: None,
            group: None,
            capacity: None,
            minimum: None,
            quantity: None,
        };
        let level = Place {
            name: "Level 3".into(),
            type_name: "Level".into(),
            serializable: None,
            subnet: true,
            ports: Some(vec![lobby.clone()]),
            autonomous: Some(true),
            ..lobby.clone()
        };
        assert_eq!(
            to_value(&level),
            json!({"name": "Level 3", "type_name": "Level", "subnet": true,
                   "ports": [{"name": "Lobby", "type_name": "Hero", "serializable": true}],
                   "autonomous": true})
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
                marking_stamp: 7,
                count: 2,
            },
            ports: BTreeMap::from([(
                "Lobby".to_owned(),
                PortEntry::Tokens(PlaceMarking {
                    count: 1,
                    out: None,
                    coming: None,
                    matching: None,
                    tokens: Vec::new(),
                }),
            )]),
        });
        let value = to_value(&entry);
        assert_eq!(
            value,
            json!({"subnet": {"nested_id": "5", "path": [{"place": "Level 3"}], "template": "Level",
                              "marking_stamp": 7, "count": 2},
                   "ports": {"Lobby": {"count": 1, "tokens": []}}})
        );
        let back: PlaceEntry = serde_json::from_value(value).unwrap();
        assert_eq!(back, entry);
        let place: PlaceEntry = serde_json::from_value(json!({"count": 0, "tokens": []})).unwrap();
        assert!(matches!(place, PlaceEntry::Tokens(_)));
    }

    /// What a place with a capacity holds beyond its tokens present, what
    /// a firing holds and why a transition is held back are read and
    /// written back as the protocol shapes them; a limit this version does
    /// not know is kept as written; and a reader takes a state without them.
    #[test]
    fn what_places_firings_and_transitions_hold_reads_and_writes_back() {
        let place: PlaceMarking =
            serde_json::from_value(json!({"count": 0, "out": 1, "coming": 2, "tokens": []}))
                .unwrap();
        assert_eq!((place.out, place.coming), (Some(1), Some(2)));
        assert_eq!(
            to_value(&place),
            json!({"count": 0, "out": 1, "coming": 2, "tokens": []})
        );
        let firing = json!({"firing": 2, "reserved_at": "2026-12-12T10:00:00.000Z", "tokens": [],
            "room_reserved": [{"place": "Shelf", "room": 1},
                              {"place": "Kiln", "port": "Hatch", "room": 2},
                              {"place": "Orders In", "nested_id": "7", "room": 1}],
            "left_behind": [{"arc": "all", "left": 3, "place": "Pile", "limit": "minimum"},
                            {"arc": "all", "left": 1, "place": "Orders In", "nested_id": "7",
                             "limit": "room"}]});
        let read: ReservedFiring = serde_json::from_value(firing.clone()).unwrap();
        assert_eq!(
            read.room_reserved[1],
            RoomReserved {
                place: "Kiln".into(),
                port: Some("Hatch".into()),
                nested_id: None,
                room: 2,
            }
        );
        assert_eq!(read.left_behind[0].limit, Limit::Minimum);
        assert_eq!(read.left_behind[1].nested_id.as_deref(), Some("7"));
        assert_eq!(to_value(&read), firing);
        let held = json!({"limit": "room", "arc": "unit", "place": "Orders In", "nested_id": "7"});
        let read: HeldBack = serde_json::from_value(held.clone()).unwrap();
        assert_eq!(
            (read.limit.clone(), read.arc.as_str()),
            (Limit::Room, "unit")
        );
        assert_eq!(to_value(&read), held);
        let later: HeldBack =
            serde_json::from_value(json!({"limit": "weight", "arc": "n", "place": "Scale"}))
                .unwrap();
        assert_eq!(later.limit, Limit::Other("weight".into()));
        assert_eq!(
            to_value(&later)["limit"],
            "weight",
            "written back unchanged"
        );
        let plain: ReservedFiring = serde_json::from_value(
            json!({"firing": 1, "reserved_at": "2026-12-12T10:00:00.000Z", "tokens": []}),
        )
        .unwrap();
        assert!(plain.room_reserved.is_empty() && plain.left_behind.is_empty());
        let plain = to_value(&plain);
        assert!(plain.get("room_reserved").is_none() && plain.get("left_behind").is_none());
    }

    #[test]
    fn under_a_filter_a_place_says_how_many_match() {
        let place = PlaceMarking {
            count: 2,
            out: None,
            coming: None,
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
    /// be left out, for a transition with no binding.
    #[test]
    fn a_transition_state_without_what_the_protocol_always_sends_is_refused() {
        let state = json!({"switched_on": true, "enabled": false, "enabling_degree": 0,
            "waiting_for_free_token": false, "reserved": [], "in_flight": [], "between_tries": [],
            "counts": {"reserved": 0, "launched": 0, "landed": 0, "failed": 0}, "firable": false,
            "waiting_for_thread": false});
        let read: TransitionState = serde_json::from_value(state.clone()).unwrap();
        assert_eq!(read.priority, None, "no binding, no priority");
        for field in [
            "switched_on",
            "enabled",
            "enabling_degree",
            "waiting_for_free_token",
            "waiting_for_thread",
            "reserved",
            "in_flight",
            "between_tries",
            "counts",
            "firable",
        ] {
            refused_without::<TransitionState>(&state, field);
        }
    }

    /// The counts are four, in the order of a firing's moments, each
    /// always written; a reader of counts that leave one out refuses them,
    /// naming it.
    #[test]
    fn the_counts_are_reserved_launched_landed_and_failed_in_that_order() {
        let counts = Counts {
            reserved: 4,
            launched: 3,
            landed: 1,
            failed: 1,
        };
        assert_eq!(
            serde_json::to_string(&counts).unwrap(),
            r#"{"reserved":4,"launched":3,"landed":1,"failed":1}"#
        );
        let value = to_value(counts);
        for field in ["reserved", "launched", "landed", "failed"] {
            refused_without::<Counts>(&value, field);
        }
    }

    /// A transition's state lists its reservations under `reserved`,
    /// directly before `in_flight`, each shaped as an entry of `in_flight`
    /// with `reserved_at` in place of `launched_at`.
    #[test]
    fn a_reservation_is_listed_before_the_firings_in_flight_and_shaped_as_one() {
        let token = InFlightToken {
            arc: "car".into(),
            place: "Queue".into(),
            port: None,
            does: Does::Take,
            token: Token {
                id: "1".into(),
                label: "7".into(),
                fill: None,
                keys: None,
                nets: Vec::new(),
                held_by: Vec::new(),
            },
        };
        let state = TransitionState {
            due: None,
            enabled_since: None,
            timing_failed: false,
            switched_on: true,
            enabled: false,
            enabling_degree: 0,
            waiting_for_free_token: false,
            reserved: vec![ReservedFiring {
                due_at: None,
                firing: 2,
                reserved_at: "2026-12-10T10:00:00.000Z".into(),
                tokens: vec![token.clone()],
                room_reserved: Vec::new(),
                left_behind: Vec::new(),
                times: None,
                cancel_asked: false,
                amounts: Vec::new(),
            }],
            in_flight: vec![InFlightFiring {
                deadline_at: None,
                due_at: None,
                firing: 1,
                launched_at: "2026-12-10T09:59:00.000Z".into(),
                tokens: vec![token],
                room_reserved: Vec::new(),
                left_behind: Vec::new(),
                times: None,
                try_number: None,
                next_try_at: None,
                cancel_asked: false,
                amounts: Vec::new(),
            }],
            between_tries: Vec::new(),
            counts: Counts {
                reserved: 2,
                launched: 1,
                landed: 0,
                failed: 0,
            },
            firable: false,
            waiting_for_thread: false,
            priority: None,
            outranked_by: None,
            enabling_failed: false,
            binding_failed: false,
            priority_failed: false,
            held_back: None,
            waiting_for_work_inside: None,
            failure_inside: None,
            no_completion_criteria: None,
        };
        let text = serde_json::to_string(&state).unwrap();
        assert!(
            text.contains(
                r#""reserved":[{"firing":2,"reserved_at":"2026-12-10T10:00:00.000Z","tokens":[{"arc":"car","place":"Queue","does":"take","id":"1","label":"7"}]}],"in_flight":[{"firing":1,"launched_at":"#
            ),
            "{text}"
        );
        let back: TransitionState = serde_json::from_str(&text).unwrap();
        assert_eq!(back, state);
        assert!(!text.contains("enabling_failed"), "{text}");
        let failed = TransitionState {
            enabling_failed: true,
            ..state
        };
        let text = serde_json::to_string(&failed).unwrap();
        assert!(
            text.ends_with(r#""firable":false,"waiting_for_thread":false,"enabling_failed":true}"#),
            "written only while it holds: {text}"
        );
        let back: TransitionState = serde_json::from_str(&text).unwrap();
        assert_eq!(back, failed);
    }

    /// A transition's state carries `binding_failed` only while its
    /// binding function fails, after `enabling_failed` and before
    /// `priority_failed`, and is read back as written (PROTOCOL.md §5.2).
    #[test]
    fn a_transition_state_carries_binding_failed_only_while_it_holds() {
        let written = concat!(
            r#"{"switched_on":true,"enabled":false,"enabling_degree":0,"#,
            r#""waiting_for_free_token":false,"reserved":[],"in_flight":[],"between_tries":[],"#,
            r#""counts":{"reserved":0,"launched":0,"landed":0,"failed":0},"firable":false,"#,
            r#""waiting_for_thread":false,"enabling_failed":true,"binding_failed":true,"#,
            r#""priority_failed":true}"#
        );
        let read: TransitionState = serde_json::from_str(written).unwrap();
        assert!(read.binding_failed);
        assert_eq!(serde_json::to_string(&read).unwrap(), written);
        let unfailed = TransitionState {
            enabling_failed: false,
            binding_failed: false,
            priority_failed: false,
            ..read
        };
        let text = serde_json::to_string(&unfailed).unwrap();
        assert!(!text.contains("binding_failed"), "{text}");
        let back: TransitionState = serde_json::from_str(&text).unwrap();
        assert!(!back.binding_failed, "absent reads as false");
    }

    /// A net's progress always carries `last_landed` and
    /// `last_progress_at`, `null` before any landing, and a progress that
    /// leaves one out is refused, naming it.
    #[test]
    fn a_progress_without_its_last_landing_is_refused() {
        let progress = to_value(Progress::default());
        assert_eq!(
            progress,
            json!({"counts": {"reserved": 0, "launched": 0, "landed": 0, "failed": 0},
                   "last_landed": null, "last_progress_at": null})
        );
        let read: Progress = serde_json::from_value(progress.clone()).unwrap();
        assert_eq!(read, Progress::default());
        for field in ["last_landed", "last_progress_at"] {
            refused_without::<Progress>(&progress, field);
        }
    }
}
