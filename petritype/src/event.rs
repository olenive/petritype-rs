//! The events: what changed, in order.

use crate::arc::Does;
use crate::clock::SystemTime;
use crate::ids::{FiringId, NetId, PlaceId, TokenId, TransitionId};
use crate::quantity_place::{AnyAmount, AnyLevel};

/// One change to the net, built while something observes the net: handed to
/// its observers ([`Net::observe`](crate::Net::observe)) and kept in its
/// record when it was asked to keep one
/// ([`Net::record_events`](crate::Net::record_events)), which
/// [`Net::drain_events`](crate::Net::drain_events) reads. A net that nothing
/// observes builds none.
///
/// Events are the cheap update channel for an observer: following them
/// costs O(changes), never O(state). The read API
/// ([`Net::places`](crate::Net::places),
/// [`Net::label`](crate::Net::label), ...) is the other channel, for the
/// initial mirror and for detail panels.
///
/// The enum is `#[non_exhaustive]`: match with a `_` arm.
///
/// Every firing logs its moments, however it was made:
/// [`Launched`](Event::Launched) when its tokens are taken, and then
/// [`Landed`](Event::Landed) when its outputs are placed, or
/// [`Failed`](Event::Failed). A firing that
/// [waits for its launch](crate::TransitionBuilder::waits_for_launch) logs
/// [`Reserved`](Event::Reserved) when its tokens are taken, and its
/// `Launched`, which tells no tokens, when it is launched. Each carries the
/// same [`FiringId`], which is how a reader pairs them. No firing sends
/// [`Mutated`](Event::Mutated); a caller's replace does.
///
/// With the `serde` feature it is `Serialize` (never `Deserialize`) in the
/// core's id form, for logs and tests: tagged by variant under `"event"`,
/// ids as bare numbers and an arc as its position among its transition's
/// input or output arcs, and a time as serde writes a `SystemTime`, so a
/// [`Launched`](Event::Launched) reads
/// `{"event":"launched","firing":1,"transition":0,"launched_at":{"secs_since_epoch":1791020102,"nanos_since_epoch":413000000},"tokens":[{"arc":0,"place":0,"id":17,"does":"take"}]}`
/// and a [`ParamChanged`](Event::ParamChanged)
/// `{"event":"param_changed","name":"limit"}`. Shapes keyed by name, for a
/// wire protocol, live outside this crate.
///
/// A net whose tokens carry nets of their own ([`Nested`](crate::Nested))
/// reports what happens inside them here too, each inner event wrapped in a
/// [`Nested`](Event::Nested) that says where it happened.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(tag = "event", rename_all = "snake_case"))]
#[non_exhaustive]
pub enum Event {
    /// A firing of a transition that
    /// [waits for its launch](crate::TransitionBuilder::waits_for_launch)
    /// was reserved: its tokens are taken and held for it, and its
    /// transition function waits for its [`Launched`](Event::Launched).
    ///
    /// It holds its tokens from here until the
    /// [`Landed`](Event::Landed) or [`Failed`](Event::Failed) with the same
    /// `firing`, which a cancelling of a firing never launched is.
    Reserved {
        /// The firing's id, which the events that launch and end it carry
        /// too.
        firing: FiringId,
        /// Its transition.
        transition: TransitionId,
        /// When it was reserved, on the net's clock: the time
        /// [`Net::firings_reserved`](crate::Net::firings_reserved) gives it.
        reserved_at: SystemTime,
        /// For a [timed](crate::timing) transition, the due instant it was
        /// chosen for; `None` for an untimed one, and with serde then not
        /// written.
        #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
        due_at: Option<SystemTime>,
        /// Every token the firing took or reads, with the arc that did it,
        /// as a [`Launched`](Event::Launched) lists them.
        tokens: Vec<InputToken>,
        /// The room it reserved, held from this moment, as a
        /// [`Launched`](Event::Launched) lists it; empty for most firings,
        /// and with serde then not written.
        #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Vec::is_empty"))]
        room_reserved: Vec<crate::limits::RoomReserved>,
        /// Each arc of every token that a place's limit held to fewer
        /// tokens than its filter accepted, as a
        /// [`Launched`](Event::Launched) lists them; empty for most firings,
        /// and with serde then not written.
        #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Vec::is_empty"))]
        left_behind: Vec<crate::limits::LeftBehind>,
        /// For a firing of a transition that
        /// [fires in batches](crate::TransitionBuilder::batch), how many
        /// times it does the transition, fixed from here; `None` for any
        /// other, and with serde then not written.
        #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
        times: Option<u64>,
        /// Every amount the firing moves or reads at a quantitative place, what
        /// it takes, what it reads and then what it puts, each in the order
        /// declared and with the place's level as the reservation left it. What a
        /// survey hands is not told: it holds nothing. Empty for a firing that
        /// moves and reads tokens alone, and with serde then not written.
        #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Vec::is_empty"))]
        amounts: Vec<crate::amount_arcs::FiringAmount>,
    },
    /// A firing was launched: its tokens are taken and its transition
    /// function may run.
    ///
    /// The transition is [in flight](crate::Net::in_flight) from here until
    /// the [`Landed`](Event::Landed) or [`Failed`](Event::Failed) with the
    /// same `firing`.
    Launched {
        /// The firing's id, which the event that ends it carries too.
        firing: FiringId,
        /// The transition now in flight.
        transition: TransitionId,
        /// When it was launched, on the net's clock: the time
        /// [`Net::firings_in_flight`](crate::Net::firings_in_flight) gives
        /// the firing, so that a reader that follows the events and one
        /// that joins from the state read the same time.
        launched_at: SystemTime,
        /// For a [timed](crate::timing) transition, the due instant it was
        /// chosen for, at its reservation for one that waited for its
        /// launch; `None` for an untimed one, and with serde then not
        /// written.
        #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
        due_at: Option<SystemTime>,
        /// For a transition with a
        /// [net-time deadline](crate::TransitionBuilder::net_time_deadline),
        /// the firing's deadline, worked out at this launch; `None` for one
        /// that declares none, and with serde then not written.
        #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
        deadline_at: Option<SystemTime>,
        /// Every token the firing took or reads, with the arc that did it:
        /// in the order its arcs were declared, and each arc's in the order
        /// it took or read them. An arc that got no token, a reset arc on an
        /// empty place say, lists nothing, and an inhibitor arc never lists
        /// any. A token read stays in its place, being read, until the
        /// firing ends. `None` for a firing that was reserved, whose
        /// [`Reserved`](Event::Reserved) told them; with serde it is then
        /// not written.
        #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
        tokens: Option<Vec<InputToken>>,
        /// The value its launch handed the transition function
        /// ([`Net::launch`](crate::Net::launch)):
        /// [`Value::None`](crate::control::Value::None) for every other
        /// firing; with serde it is then not written.
        #[cfg_attr(
            feature = "serde",
            serde(skip_serializing_if = "crate::control::Value::is_none")
        )]
        launch_value: crate::control::Value,
        /// The room it reserved in each place with a capacity it may
        /// produce into, and for its transition function's puts in the nets
        /// its tokens carry, as
        /// [`FiringInFlight::room_reserved`](crate::FiringInFlight::room_reserved)
        /// lists it. Empty for most firings, and for one that was reserved,
        /// whose [`Reserved`](Event::Reserved) told it; with serde then not
        /// written.
        #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Vec::is_empty"))]
        room_reserved: Vec<crate::limits::RoomReserved>,
        /// Each arc of every token that took fewer tokens than its filter
        /// accepted, held to them by a place's limit: the minimum of its
        /// own place, or the room in a place an output arc that takes its
        /// number from it feeds. Empty for most firings, and for one that
        /// was reserved, whose [`Reserved`](Event::Reserved) told them; with
        /// serde then not written.
        #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Vec::is_empty"))]
        left_behind: Vec<crate::limits::LeftBehind>,
        /// For a firing of a transition that
        /// [fires in batches](crate::TransitionBuilder::batch), how many
        /// times it does the transition, fixed from here; `None` for any
        /// other, and for one that was reserved, whose
        /// [`Reserved`](Event::Reserved) told it; with serde then not
        /// written.
        #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
        times: Option<u64>,
        /// Every amount the firing moves or reads at a quantitative place, what
        /// it takes, what it reads and then what it puts, each in the order
        /// declared and with the place's level as the launch left it. Empty for a
        /// firing that moves and reads tokens alone, and for one that was reserved, whose [`Reserved`](Event::Reserved)
        /// told them, and with serde then not written.
        #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Vec::is_empty"))]
        amounts: Vec<crate::amount_arcs::FiringAmount>,
    },
    /// A firing landed: what its transition function produced is in its
    /// output places. What it took and read was told by the
    /// [`Launched`](Event::Launched) with the same `firing`.
    Landed {
        /// The firing's id.
        firing: FiringId,
        /// The transition that completed.
        transition: TransitionId,
        /// The tokens written to the output places, with the arc each went
        /// by, in the order they landed: arc by arc in the order its arcs
        /// were declared, each arc's in the order the result gave them, or,
        /// for a [`Placement`](crate::Placement), in the order of its list.
        /// A token passed on keeps the id its launch gave it while it stays
        /// in its net; through a port into another net it has its id there.
        produced: Vec<PlacedToken>,
        /// The note its transition function set
        /// ([`FiringInfo::note`](crate::FiringInfo::note)): what the firing
        /// meant. `None` when it set none; with serde it is then not
        /// written.
        #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
        note: Option<String>,
        /// Every amount the firing moves or reads at a quantitative place, what
        /// it takes, what it reads and then what it puts, each in the order
        /// declared and with the place's level as the landing left it. Empty for a
        /// firing that moves and reads tokens alone, and with serde then not written.
        #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Vec::is_empty"))]
        amounts: Vec<crate::amount_arcs::FiringAmount>,
    },
    /// A firing failed: its transition function failed or did what it may
    /// not, or what it returned could not be placed (`kind` says which).
    /// Nothing landed.
    Failed {
        /// The firing's id.
        firing: FiringId,
        /// The transition that failed.
        transition: TransitionId,
        /// Whether the transition function failed or its result could not
        /// be placed.
        kind: FailureKind,
        /// The failure, rendered with `Display`, and a later failure of the
        /// same firing after it, if there is one
        /// ([`FiringFailed::error_text`](crate::FiringFailed::error_text)). A
        /// panicking transition function reads `"panicked: ..."`
        /// ([`Panicked`](crate::Panicked)); the value itself is on the
        /// [`FiringFailed`](crate::FiringFailed) the failing call returns.
        error: String,
        /// The tokens the firing took, put back: every one is where it was
        /// among the others of its place, with its id, so an observer that
        /// re-reads the marking when this event arrives sees them there,
        /// and no [`Added`](Event::Added) says so. A token it read never
        /// left its place and is not listed.
        put_back: Vec<PlacedToken>,
        /// Whether its function, begun and not returned, is abandoned
        /// ([`Net::abandoned`](crate::Net::abandoned)), one on a thread
        /// whether or not its thread had called it, and that of its last try
        /// where it ended between tries: it holds the tokens its
        /// firing read and those put back until the net logs its
        /// [`FunctionReturned`](Event::FunctionReturned). Only a firing out
        /// of time or [cancelled](FailureKind::Cancelled) leaves one; with
        /// serde it is written only when true.
        #[cfg_attr(feature = "serde", serde(skip_serializing_if = "std::ops::Not::not"))]
        abandoned: bool,
        /// Every amount the firing moves or reads at a quantitative place, what
        /// it takes, what it reads and then what it puts, each in the order
        /// declared and with the place's level as the failure left it, all it took
        /// back. Empty for a firing that moves and reads tokens alone, and with serde then not written.
        #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Vec::is_empty"))]
        amounts: Vec<crate::amount_arcs::FiringAmount>,
    },
    /// A try of a firing failed and another follows
    /// ([`TransitionBuilder::tries`](crate::TransitionBuilder::tries)): the
    /// firing is between tries, its tokens and its room with it, and
    /// nothing the try produced or wrote landed. The last try's failure is
    /// told as [`Failed`](Event::Failed) alone.
    TryFailed {
        /// The firing's id.
        firing: FiringId,
        /// Its transition.
        transition: TransitionId,
        /// The number of the try that failed: 1 for the first.
        try_number: u32,
        /// How it failed: [`FailureKind::TransitionFunction`],
        /// [`FailureKind::PlacementFunction`] or [`FailureKind::TimedOut`],
        /// the three that are tried again.
        kind: FailureKind,
        /// The failure, rendered with `Display`, as a
        /// [`Failed`](Event::Failed)'s.
        error: String,
        /// When the next try is due, on the net's clock.
        next_try_at: SystemTime,
        /// Whether the try's function is abandoned, as a
        /// [`Failed`](Event::Failed)'s is: the next try waits for its
        /// return. With serde it is written only when true.
        #[cfg_attr(feature = "serde", serde(skip_serializing_if = "std::ops::Not::not"))]
        abandoned: bool,
    },
    /// A try of a firing after its first was launched: its function
    /// started again, handed the firing's tokens as the first try was.
    TryLaunched {
        /// The firing's id.
        firing: FiringId,
        /// Its transition.
        transition: TransitionId,
        /// The number of the try: 2 for the second.
        try_number: u32,
        /// When it was launched, on the net's clock: its real-time limit
        /// counts from here.
        launched_at: SystemTime,
    },
    /// The function of a failed firing, which the engine abandoned, returned,
    /// or its thread let go of it uncalled: it is no longer listed in
    /// [`Net::abandoned`](crate::Net::abandoned), and once none is, the net
    /// launches again. Logged at the net's first call that launches, lands,
    /// waits or cancels after the function returned; what it returned went
    /// nowhere.
    FunctionReturned {
        /// The id of the firing it ran for, in the net `net`.
        firing: FiringId,
        /// That firing's transition, in the net `net`.
        transition: TransitionId,
        /// The net whose firing it was: this one, or a net this one replaced
        /// and took the function on from
        /// ([`continue_abandoned`](crate::Net::continue_abandoned)), as
        /// [`Abandoned::net`](crate::Abandoned::net) says.
        net: NetId,
        /// What went wrong as it ended, once abandoned, rendered as a
        /// [`Failed`](Event::Failed)'s error is: its own `Err` or panic, or
        /// its placement function's, a refused write it went on from left
        /// out; or a panic as what it came to was let go of, a token's
        /// `Drop` in its late result, say. The first of these. `None` for a
        /// return that went well and for a function never called, and with
        /// serde then not written.
        #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
        error: Option<String>,
    },
    /// A token appeared in a place from outside the net: an
    /// [`extend`](crate::Net::extend), a [`put`](crate::Net::put) or the
    /// second half of a [`set_tokens`](crate::Net::set_tokens). The seeded
    /// marking of a fresh net is setup rather than change and is not
    /// reported here.
    Added {
        /// The place the token is now in.
        place: PlaceId,
        /// The new token's id, never seen before in this net.
        token: TokenId,
        /// For a write the transition function of a firing made into this
        /// net, which a token that firing took carries: that firing's id,
        /// in the net that holds the token, whose [`Landed`](Event::Landed)
        /// follows. `None` for a change a program made. With serde it is
        /// written only when there is one.
        #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
        firing: Option<FiringId>,
    },
    /// A token was taken out of a place from outside the net: a
    /// [`remove`](crate::Net::remove) or the first half of a
    /// [`set_tokens`](crate::Net::set_tokens). Tokens a firing takes are
    /// reported by its [`Launched`](Event::Launched) instead.
    Removed {
        /// The place the token was in.
        place: PlaceId,
        /// The retired token id, which will never be handed out again.
        token: TokenId,
        /// As for [`Added`](Event::Added): the firing whose transition
        /// function made the write, or `None` for a program's.
        #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
        firing: Option<FiringId>,
    },
    /// A token changed in place, keeping its id and its position in the
    /// queue: a [`replace`](crate::Net::replace). No firing sends it: a
    /// transition function changes a token by taking it and putting a new
    /// one back.
    Mutated {
        /// The place holding the token.
        place: PlaceId,
        /// The token, whose id is unchanged (its label and JSON are not).
        token: TokenId,
        /// As for [`Added`](Event::Added). A transition function changes no
        /// token in place, so it is `None` here.
        #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
        firing: Option<FiringId>,
    },
    /// An amount was added to a
    /// [quantitative place](crate::NetBuilder::quantitative_place) from
    /// outside the net: an [`add_amount`](crate::Net::add_amount), or the
    /// second half of a [`set_amount`](crate::Net::set_amount).
    ///
    /// A set is told as what was present, an
    /// [`AmountRemoved`](Event::AmountRemoved), and the number set, this
    /// event, once both are done: each has the level the set left, and either
    /// amount may be 0 or below. A net told as it is tells what is present at
    /// each of its quantitative places so.
    AmountAdded {
        /// The place: one of this net's, or the place it has for a port of a
        /// subnet.
        place: PlaceId,
        /// The amount, an `i64` or an `f64` as the place holds.
        amount: AnyAmount,
        /// The place's [`Level`](crate::Level) as the change left it, so that
        /// a reader adds nothing up.
        level: AnyLevel,
    },
    /// An amount was removed from a quantitative place from outside the net:
    /// a [`remove_amount`](crate::Net::remove_amount), or the first half of a
    /// [`set_amount`](crate::Net::set_amount). The fields are as for
    /// [`AmountAdded`](Event::AmountAdded).
    AmountRemoved {
        /// As for [`AmountAdded`](Event::AmountAdded).
        place: PlaceId,
        /// As for [`AmountAdded`](Event::AmountAdded).
        amount: AnyAmount,
        /// As for [`AmountAdded`](Event::AmountAdded).
        level: AnyLevel,
    },
    /// A transition was switched on or off.
    Switched {
        /// The transition that was switched.
        transition: TransitionId,
        /// Its new state.
        switched_on: bool,
    },
    /// A parameter value was replaced: a
    /// [`set_param`](crate::Net::set_param) or an erased
    /// [`Command::SetParam`](crate::Command::SetParam).
    ///
    /// A parameter need not be `Debug`, so only its name is reported.
    /// Firings already in flight are unaffected:
    /// each took its clone at launch.
    ParamChanged {
        /// The name of the parameter whose value changed.
        name: String,
    },
    /// Something changed that is not told as events: re-read the marking.
    ///
    /// An `import_marking` (a `serde` feature method) replaces the marking
    /// wholesale, which is not a sequence of changes, so it reports no
    /// [`Removed`](Event::Removed) or [`Added`](Event::Added) per token: it
    /// emits this once, and moves [`state_counter`](crate::Net::state_counter)
    /// by one; every token after it has an id the reader has not seen.
    /// A net that comes inside an observed net says it too, as its own event,
    /// when the nets around were told of it before and it, or a net inside
    /// it, changed since unseen: then it moves no version, and its tokens
    /// keep their ids. It speaks of that net alone: each subnet inside says it
    /// of itself after it, and so does each net a token there carries, but
    /// for one whose every change was told.
    /// Python petritype has an event of the same name, recorded per place
    /// with the place's name; an import here replaces every place at once,
    /// so it is one event with no fields. The runner reports it as
    /// `reloaded {reason: "resync"}`.
    Resynced,
    /// Something happened inside an inner net of one of this net's tokens:
    /// `event` is what that net did, and the other fields say where it was.
    /// Deeper levels nest: an event two nets down is a `Nested` inside a
    /// `Nested`. It is how this net's record keeps an inner net's event; an
    /// observer is handed the inner event itself, with the way down.
    ///
    /// An inner net's events are *lifted* into this net's record by the net
    /// itself, never by a driver, at fixed moments, each with the place and
    /// the token id the token has at that moment. What a net did before it
    /// arrived, rules 2 and 3 below, is not its history: a net that comes
    /// inside an observed net holding changes the nets around were never
    /// told says what it holds now, one `Added` per token and one
    /// `AmountAdded` per quantitative place, at every depth, or, where it was
    /// told of before, [`Resynced`](Event::Resynced):
    ///
    /// 1. after an inner firing made by an unnamed
    ///    [`fire`](crate::Net::fire), its [`Launched`](Event::Launched), within
    ///    the call, and what ends it, within the call that lands it, under the
    ///    place the token sits in;
    /// 2. when a firing produces the token, before its
    ///    [`Landed`](Event::Landed), under the place it landed in and the id
    ///    that event announces for it, so that what the transition function
    ///    wrote into its net is told before the firing ends, as the wire
    ///    tells it;
    /// 3. when a token arrives from outside ([`put`](crate::Net::put),
    ///    [`extend`](crate::Net::extend), [`set_tokens`](crate::Net::set_tokens),
    ///    [`replace`](crate::Net::replace), and their
    ///    [`Command`](crate::Command)s), after its [`Added`](Event::Added) or
    ///    [`Mutated`](Event::Mutated);
    /// 4. when the closure given to [`nested_scope`](crate::Net::nested_scope)
    ///    returns;
    /// 5. for a firing the concurrent driver launches inside: its
    ///    [`Launched`](Event::Launched), once that net's part of the driver's
    ///    pass is over, and its [`Landed`](Event::Landed) or
    ///    [`Failed`](Event::Failed) as it lands, through every level on the
    ///    way down to it.
    ///
    /// Each of them lifts before the call that made the events returns, so
    /// no inner net holds anything between calls: a token that leaves, taken
    /// by a firing or removed, has nothing left to tell.
    ///
    /// Each change lifted is one change here, and moves
    /// [`state_counter`](crate::Net::state_counter) by one, observed or not.
    /// Seeded tokens are setup: whatever their inner nets did before the net
    /// was built is dropped by [`build`](crate::NetBuilder::build).
    ///
    /// With the `serde` feature the wrapped event is under `"inner"`, since
    /// `"event"` is the tag: `{"event":"nested","place":0,"token":3,
    /// "net":"cabin","nested_id":7,"inner":{"event":"landed",...}}`.
    Nested {
        /// The nested place the token was in when this was lifted.
        place: PlaceId,
        /// The token, by the id it had in that place when this was lifted.
        /// A token carried on, or passed on through a port into another
        /// net, gets a new id, and one passed on within its net keeps it;
        /// `nested_id` does not change.
        token: TokenId,
        /// The inner net's name, as [`Nested::nets`](crate::Nested::nets)
        /// gave it; `""` for a bare [`Net`](crate::Net) token.
        net: String,
        /// The inner net's own [`Net::id`](crate::Net::id): stable while the
        /// token moves from place to place and its [`TokenId`] changes, so it
        /// is the id to follow one token's inner life by. Process-local,
        /// like every [`NetId`].
        nested_id: NetId,
        /// What the inner net logged.
        #[cfg_attr(feature = "serde", serde(rename = "inner"))]
        event: Box<Event>,
    },
    /// Something happened inside the subnet of one of this net's subnet
    /// places ([`NetBuilder::subnet_place`](crate::NetBuilder::subnet_place)):
    /// `event` is what the subnet logged, in its own ids, and the other
    /// fields say which subnet it was. A subnet inside a subnet nests, as a
    /// [`Nested`](Event::Nested) does.
    ///
    /// A change is told once, by the net whose transition made it. A firing
    /// of this net that takes from or puts into a port tells it here, in its
    /// own [`Launched`](Event::Launched) and
    /// [`Landed`](Event::Landed), under the place this net has for
    /// the port; a firing of the subnet tells it in the subnet's log, which
    /// is lifted into this one wrapped in this variant: right after an inner
    /// firing made by an unnamed [`fire`](crate::Net::fire), and when the
    /// closure given to [`subnet_scope`](crate::Net::subnet_scope) returns.
    /// Each lifted event is one change here, and moves
    /// [`state_counter`](crate::Net::state_counter) by one.
    ///
    /// With the `serde` feature the wrapped event is under `"inner"`, as
    /// for [`Nested`](Event::Nested): `{"event":"subnet","place":2,
    /// "nested_id":7,"inner":{"event":"landed",...}}`.
    Subnet {
        /// The subnet place.
        place: PlaceId,
        /// The subnet's own [`Net::id`](crate::Net::id), process-local like
        /// every [`NetId`].
        nested_id: NetId,
        /// What the subnet logged.
        #[cfg_attr(feature = "serde", serde(rename = "inner"))]
        event: Box<Event>,
    },
}

/// A token a firing took or read at its launch, with the arc that did it:
/// an entry of [`Event::Launched`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct InputToken {
    /// The arc, by its position among its transition's input arcs, as
    /// [`TransitionInfo::input_names`](crate::TransitionInfo::input_names)
    /// lists them.
    pub arc: usize,
    /// The place the token is in: a place of this net, or the place this
    /// net has for a subnet's port.
    pub place: PlaceId,
    /// The token.
    pub id: TokenId,
    /// [`Does::Take`] for a token taken out of its place,
    /// [`Does::Read`] for one read where it lies.
    pub does: Does,
}

/// A token a firing placed, with the arc it went by: one it produced, an
/// entry of [`Event::Landed`], or one it took and put back as it failed, an
/// entry of [`Event::Failed`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct PlacedToken {
    /// The arc, by its position among its transition's output arcs
    /// ([`TransitionInfo::output_names`](crate::TransitionInfo::output_names))
    /// for a token produced, or among its input arcs
    /// ([`TransitionInfo::input_names`](crate::TransitionInfo::input_names))
    /// for one put back.
    pub arc: usize,
    /// The place the token is in now.
    pub place: PlaceId,
    /// The token.
    pub id: TokenId,
}

/// What made a firing fail: the `kind` of [`Event::Failed`].
///
/// `#[non_exhaustive]`: a firing may come to fail in other ways.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum FailureKind {
    /// The transition's function failed or did what it may not: it
    /// returned `Err`, panicked, or wrote into a net it was lent where that
    /// net refused it (the rule on encapsulated nets, say), which the
    /// firing fails with when the function returns, even where the function
    /// dropped the refusal. `"transition_function"` with serde.
    TransitionFunction,
    /// The transition's [placement function](crate::PlacementFunction)
    /// panicked; the error is a [`Panicked`](crate::Panicked). What
    /// it answers that cannot be placed is [`Unplaced`](FailureKind::Unplaced).
    /// `"placement_function"` with serde.
    PlacementFunction,
    /// A function the net is given failed during the firing: its
    /// [net-time deadline](crate::TransitionBuilder::net_time_deadline) at
    /// its launch ([`DeadlineFailed`](crate::DeadlineFailed)), or its
    /// [wait between tries](crate::TransitionBuilder::wait_between_tries)
    /// ([`WaitFailed`](crate::WaitFailed)). Never tried again.
    /// `"net_function"` with serde.
    NetFunction,
    /// A copy of a token the firing took failed as a later try launched:
    /// told only by a Python net, whose tries are handed copies, where a
    /// Rust net's are handed the tokens themselves; a reader of a Python
    /// net's events, over the runner's protocol, meets it.
    /// `"token_copy"` with serde.
    TokenCopy,
    /// The `Clone` of a net parameter the transition's function reads
    /// panicked as a later try launched: the firing fails there, whatever
    /// tries remain, its tokens back, and the try never launches. The
    /// error is a [`Panicked`](crate::Panicked). At a firing's first launch
    /// such a panic goes on out of the call that launches it: nothing is
    /// taken, and a reserved firing stays reserved. Told only by a Rust
    /// net. `"parameter_copy"` with serde.
    ParameterCopy,
    /// The transition function returned, and what it returned could not be
    /// placed: a [`PlacementError`](crate::PlacementError) (an arc that is
    /// no output arc of the transition, a token of the wrong type), a
    /// [`PassOnRefused`](crate::PassOnRefused), a
    /// [`KeyRefused`](crate::KeyRefused), a write into a net it reaches
    /// that the net refused at landing, or a panic of the net's own code as
    /// the result was placed. `"result"` with serde, as on the wire; the
    /// variant is not called `Result`, which would make the compiler spell
    /// the standard `Result` in full in a program's errors.
    #[cfg_attr(feature = "serde", serde(rename = "result"))]
    Unplaced,
    /// The firing was cancelled before it landed: by
    /// [`Net::cancel_in_flight`](crate::Net::cancel_in_flight), reserved by
    /// [`Net::cancel`](crate::Net::cancel), or dropped inside the library,
    /// which the net finds at its next call that launches, lands, waits or
    /// cancels. `"cancelled"`
    /// with serde, as on the wire.
    Cancelled,
    /// The firing ran out of its transition's real-time limit: its transition
    /// function had not returned when its time was up, or returned late.
    /// The error is a [`TimedOut`](crate::TimedOut). A function on a
    /// thread that has not returned is abandoned, and the net launches
    /// nothing until it returns ([`Event::FunctionReturned`]); an async one
    /// is stopped. `"timed_out"` with serde, as on the wire.
    TimedOut,
    /// The firing had not landed when its net's clock read its
    /// [net-time deadline](crate::TransitionBuilder::net_time_deadline):
    /// its transition function had not returned by then, or returned late.
    /// The error is a [`DeadlinePassed`](crate::DeadlinePassed). Ended as a
    /// firing that ran out of its real-time limit is. `"deadline_passed"`
    /// with serde.
    DeadlinePassed,
}
