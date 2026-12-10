//! The events: what changed, in order.

use crate::arc::Does;
use crate::clock::SystemTime;
use crate::ids::{FiringId, NetId, PlaceId, TokenId, TransitionId};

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
/// Every firing logs both of its moments, however it was made:
/// [`Launched`](Event::Launched) when its tokens are taken, and then
/// [`Landed`](Event::Landed) when its outputs are placed, or
/// [`Failed`](Event::Failed). The two carry the same
/// [`FiringId`], which is how a reader pairs them. No firing sends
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
    /// A firing was launched: its tokens are taken and its body may run.
    ///
    /// The transition is [in flight](crate::Net::in_flight) from here until
    /// the [`Landed`](Event::Landed) or [`Failed`](Event::Failed) with the
    /// same `firing`.
    Launched {
        /// The firing's id, which the event that ends it carries too.
        firing: FiringId,
        /// The transition now in flight.
        transition: TransitionId,
        /// When it was launched, by the wall clock: the time
        /// [`Net::firings_in_flight`](crate::Net::firings_in_flight) gives
        /// the firing, so that a reader that follows the events and one
        /// that joins from the state read the same time.
        launched_at: SystemTime,
        /// Every token the firing took or read, with the arc that did it:
        /// in the order its arcs were declared, and each arc's in the order
        /// it took or read them. An arc that got no token, a reset arc on an
        /// empty place say, lists nothing, and an inhibitor arc never lists
        /// any. A token read stays in its place, being read, until the
        /// firing ends.
        tokens: Vec<InputToken>,
    },
    /// A firing landed: what its body produced is in its output places.
    /// What it took and read was told by the [`Launched`](Event::Launched)
    /// with the same `firing`.
    Landed {
        /// The firing's id.
        firing: FiringId,
        /// The transition that completed.
        transition: TransitionId,
        /// The tokens written to the output places, with the arc each went
        /// by, in the order they landed. A token passed on keeps the id its
        /// launch gave it while it stays in its net; through a port into
        /// another net it has its id there.
        produced: Vec<PlacedToken>,
    },
    /// A firing failed: its body failed or did what it may not, or what it
    /// returned could not be placed (`kind` says which). Nothing landed.
    Failed {
        /// The firing's id.
        firing: FiringId,
        /// The transition that failed.
        transition: TransitionId,
        /// Whether the body failed or its result could not be placed.
        kind: FailureKind,
        /// The failure, rendered with `Display`. A panicking body reads
        /// `"panicked: ..."` ([`BodyPanicked`](crate::BodyPanicked)); the
        /// value itself is on the
        /// [`FiringFailed`](crate::FiringFailed) the failing call returns.
        error: String,
        /// The tokens the firing took, put back: every one is where it was
        /// among the others of its place, with its id, so an observer that
        /// re-reads the marking when this event arrives sees them there,
        /// and no [`Added`](Event::Added) says so. A token it read never
        /// left its place and is not listed.
        put_back: Vec<PlacedToken>,
        /// Whether its function still runs, abandoned
        /// ([`Net::abandoned`](crate::Net::abandoned)): it holds the tokens
        /// its firing read and those put back until the net logs its
        /// [`FunctionReturned`](Event::FunctionReturned). Only a firing
        /// [timed out](FailureKind::TimedOut) or
        /// [cancelled](FailureKind::Cancelled) leaves one; with serde it is
        /// written only when true.
        #[cfg_attr(feature = "serde", serde(skip_serializing_if = "std::ops::Not::not"))]
        abandoned: bool,
    },
    /// The function of a failed firing, which the engine abandoned while it
    /// ran, returned (since 2026-12-06): it is no longer listed in
    /// [`Net::abandoned`](crate::Net::abandoned), and once none is, the net
    /// launches again. Logged at the net's first call that changes it after
    /// the function returned; what it returned went nowhere.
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
        /// For a write the body of a firing made into this net, which a
        /// token that firing took carries: that firing's id, in the net
        /// that holds the token, whose [`Landed`](Event::Landed) follows.
        /// `None` for a change a program made. With serde it is written
        /// only when there is one.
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
        /// As for [`Added`](Event::Added): the firing whose body made the
        /// write, or `None` for a program's.
        #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
        firing: Option<FiringId>,
    },
    /// A token changed in place, keeping its id and its position in the
    /// queue: a [`replace`](crate::Net::replace). No firing sends it: a
    /// body changes a token by taking it and putting a new one back.
    Mutated {
        /// The place holding the token.
        place: PlaceId,
        /// The token, whose id is unchanged (its label and JSON are not).
        token: TokenId,
        /// As for [`Added`](Event::Added). A body changes no token in
        /// place, so it is `None` here.
        #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
        firing: Option<FiringId>,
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
    /// Parameters are deliberately not `Debug`, so only the parameter's
    /// name is reported: a parameter may be a secret, and an event log is
    /// the last place for one. Firings already in flight are unaffected:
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
    /// Since 2026-12-07 a net that comes inside an observed net says it too,
    /// as its own event, when the nets around were told of it before and it
    /// changed since unseen: then it moves no version, and its tokens keep
    /// their ids.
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
    /// arrived, rules 4 and 5 below, is not its history (since 2026-12-07):
    /// a net that comes inside an observed net holding changes the nets
    /// around were never told says what it holds now, one `Added` per token,
    /// at every depth, or, told of before, [`Resynced`](Event::Resynced):
    ///
    /// 1. after an inner firing made by an unnamed
    ///    [`fire`](crate::Net::fire), its [`Launched`](Event::Launched) and
    ///    what ends it, within the call, under the place the token sits in;
    /// 2. no longer used: until 2026-12-05, after a mutating arc's body ran
    ///    on the token;
    /// 3. no longer used: until 2026-12-05, when a firing took the token, at
    ///    launch;
    /// 4. when a firing produces the token, before its
    ///    [`Landed`](Event::Landed), under the
    ///    place it landed in and the id that event announces for it, so that
    ///    what the body wrote into its net is told before the firing ends,
    ///    as the wire tells it;
    /// 5. when a token arrives from outside ([`put`](crate::Net::put),
    ///    [`extend`](crate::Net::extend), [`set_tokens`](crate::Net::set_tokens),
    ///    [`replace`](crate::Net::replace), and their
    ///    [`Command`](crate::Command)s), after its [`Added`](Event::Added) or
    ///    [`Mutated`](Event::Mutated);
    /// 6. when the closure given to [`nested_scope`](crate::Net::nested_scope)
    ///    returns;
    /// 7. for a firing the concurrent driver launches inside (since 0.4.0):
    ///    its [`Launched`](Event::Launched), once that net's part of the
    ///    driver's pass is over, and its
    ///    [`Landed`](Event::Landed) or [`Failed`](Event::Failed)
    ///    as it lands, through every level on the way down to it.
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
    /// The body failed or did what it may not: it returned `Err`, panicked,
    /// or wrote into a net it was lent where that net refused it (the rule
    /// on encapsulated nets, say), which the firing fails with when the
    /// body returns. `"body"` with serde.
    Body,
    /// The body returned, and what it returned could not be placed: a
    /// [`DistributionError`](crate::DistributionError) (a place that is no
    /// output, a token of the wrong type), a
    /// [`PassOnRefused`](crate::PassOnRefused), a
    /// [`KeyRefused`](crate::KeyRefused), a write into a net it reaches
    /// that the net refused at landing, or a panic of the net's own code as
    /// the result was placed. `"result"` with serde, as on the wire; the
    /// variant is not called `Result`, which would make the compiler spell
    /// the standard `Result` in full in a program's errors.
    #[cfg_attr(feature = "serde", serde(rename = "result"))]
    Unplaced,
    /// The firing was cancelled before it landed: by
    /// [`Net::cancel_in_flight`](crate::Net::cancel_in_flight), or dropped
    /// inside the library, which the net finds at its next call that changes
    /// it. `"cancelled"` with serde, as on the wire.
    Cancelled,
    /// The firing ran past its transition's real-time limit (since
    /// 2026-12-06): its body had not returned when its time was up, or
    /// returned late. The error is a [`TimedOut`](crate::TimedOut). A body
    /// still running is abandoned and runs on, and the net launches
    /// nothing until it returns ([`Event::FunctionReturned`]).
    /// `"timed_out"` with serde, as on the wire.
    TimedOut,
}
