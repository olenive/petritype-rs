//! The event log: what a net's model took, entry by entry and in order,
//! for a reader who wants the order in which things happened rather than
//! how long they took. [`Entry`] is one thing the model acts on, [`EventLog`]
//! keeps the entries in a ring with the [`Standing`] state its oldest kept
//! entry starts from, and the [`Roster`] of the tokens it can name there,
//! and [`EventPlayer`] replays the log one entry at a time, each shown for a
//! fixed dwell.

use std::collections::VecDeque;
#[cfg(feature = "serde")]
use std::io::{self, Write};
use std::mem::{size_of, size_of_val};
use std::time::{Duration, SystemTime};

use petritype::{
    Does, Event, FailureKind, FiringId, InputToken, PlaceId, PlacedToken, TokenId, TransitionId,
};

use crate::checkpoints::CheckpointCache;
use crate::delta::{Delta, PlaceDelta, TransitionDelta};
use crate::grid::Grid;
use crate::model::Activity;
use crate::record::{file_stem, model_on, unix_ms};
use crate::settings::ActivitySettings;
#[cfg(feature = "serde")]
use crate::tokens::WrittenLook;
use crate::tokens::{Look, Roster};

/// One thing an [`Activity`] acts on, as an [`EventLog`] keeps it: each of
/// the core's events that moves a level, by ids only, and the two
/// corrections a host makes when it sets the model from a mirror's state.
///
/// The core's [`Event`] is emitted and never read back, so the log keeps
/// entries of its own: [`from_event`](Entry::from_event) makes one from an
/// event, and [`Activity::apply_entry`] applies it by the rules, and the
/// code, [`Activity::apply`] applies the event by. Token ids are kept, so
/// that a reader can follow a token through the log, and so are firing
/// ids, which pair a firing's [`Launched`](Entry::Launched) with the
/// [`Landed`](Entry::Landed) or [`Failed`](Entry::Failed) that ends it.
///
/// With the `serde` feature it is `Serialize` and `Deserialize`, tagged by
/// variant under `"event"` in `snake_case` with ids as bare numbers, the
/// form the core writes its events in, a reservation's `reserved_at` and a
/// launch's `launched_at` and `launch_value` aside, which an entry's own time
/// stands for or the model does not read: a [`Launched`](Entry::Launched)
/// reads
/// `{"event":"launched","firing":1,"transition":0,"tokens":[{"arc":0,"place":0,"id":17,"does":"take"}]}`,
/// the launch of a firing reserved has no `tokens`, and a
/// [`Count`](Entry::Count) reads `{"event":"count","place":2,"count":3}`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(tag = "event", rename_all = "snake_case"))]
pub enum Entry {
    /// A firing reserved, its tokens taken, waiting for its launch:
    /// [`Event::Reserved`].
    Reserved {
        /// The firing, which the entries that launch and end it name too.
        firing: FiringId,
        /// The transition, not in flight until the launch.
        transition: TransitionId,
        /// Every token the firing took or read, with its arc, in arc
        /// order. A token read stays in its place.
        #[cfg_attr(feature = "serde", serde(deserialize_with = "core_form::input_tokens"))]
        tokens: Vec<InputToken>,
        /// For a firing of a transition that fires in batches, how many
        /// times it does the transition; `None` for any other, and with
        /// serde then not written.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        times: Option<u64>,
    },
    /// A firing launched, its tokens taken: [`Event::Launched`].
    Launched {
        /// The firing, which the entry that ends it names too.
        firing: FiringId,
        /// The transition now in flight.
        transition: TransitionId,
        /// Every token the firing took or read, with its arc, in arc
        /// order. A token read stays in its place. `None` for a firing
        /// reserved, whose [`Reserved`](Entry::Reserved) took them; with
        /// serde it is then not written.
        #[cfg_attr(
            feature = "serde",
            serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "core_form::some_input_tokens"
            )
        )]
        tokens: Option<Vec<InputToken>>,
        /// For a firing of a transition that fires in batches, how many
        /// times it does the transition; `None` for any other, and for a
        /// firing reserved, whose [`Reserved`](Entry::Reserved) told it;
        /// with serde then not written.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        times: Option<u64>,
    },
    /// A firing landed: [`Event::Landed`].
    Landed {
        /// The firing.
        firing: FiringId,
        /// The transition that completed.
        transition: TransitionId,
        /// The tokens written, with their arcs and the places they went to.
        #[cfg_attr(
            feature = "serde",
            serde(deserialize_with = "core_form::placed_tokens")
        )]
        produced: Vec<PlacedToken>,
        /// The note its transition function set, which the model does not
        /// read: `None` when it set none; with serde it is then not
        /// written.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        note: Option<String>,
    },
    /// A firing that failed: [`Event::Failed`].
    Failed {
        /// The firing.
        firing: FiringId,
        /// The transition that failed.
        transition: TransitionId,
        /// Whether the transition function failed or its result could not
        /// be placed.
        #[cfg_attr(feature = "serde", serde(deserialize_with = "core_form::failure_kind"))]
        kind: FailureKind,
        /// The failure, as the event rendered it.
        error: String,
        /// The tokens the firing took, back where they were. A token it
        /// read never left its place, and is not listed.
        #[cfg_attr(
            feature = "serde",
            serde(deserialize_with = "core_form::placed_tokens")
        )]
        put_back: Vec<PlacedToken>,
    },
    /// A token added from outside the net: [`Event::Added`].
    Added {
        /// The place it is now in.
        place: PlaceId,
        /// The new token.
        token: TokenId,
    },
    /// A token taken out from outside the net: [`Event::Removed`].
    Removed {
        /// The place it was in.
        place: PlaceId,
        /// The retired token.
        token: TokenId,
    },
    /// A token changed in place: [`Event::Mutated`].
    Mutated {
        /// The place holding it.
        place: PlaceId,
        /// The token, whose id is unchanged.
        token: TokenId,
    },
    /// A place's standing count, as the host read it from a mirror's state:
    /// what [`Activity::set_count`] takes.
    Count {
        /// The place.
        place: PlaceId,
        /// Its count.
        count: usize,
    },
    /// Whether a transition stands in flight, as the host read it from a
    /// mirror's state: what [`Activity::set_in_flight`] takes. On, a
    /// transition with no firing in flight has one, known only by the
    /// transition; off, every firing of it is ended.
    InFlight {
        /// The transition.
        transition: TransitionId,
        /// Whether it is in flight.
        on: bool,
    },
}

impl Entry {
    /// The entry for one of the core's events, or `None` for an event the
    /// model takes nothing from: [`Switched`](Event::Switched),
    /// [`ParamChanged`](Event::ParamChanged), [`Resynced`](Event::Resynced),
    /// [`Nested`](Event::Nested) and any variant the core's enum gains.
    pub fn from_event(event: &Event) -> Option<Entry> {
        Some(match event {
            Event::Reserved {
                firing,
                transition,
                tokens,
                times,
                ..
            } => Entry::Reserved {
                firing: *firing,
                transition: *transition,
                tokens: tokens.clone(),
                times: *times,
            },
            Event::Launched {
                firing,
                transition,
                tokens,
                times,
                ..
            } => Entry::Launched {
                firing: *firing,
                transition: *transition,
                tokens: tokens.clone(),
                times: *times,
            },
            Event::Landed {
                firing,
                transition,
                produced,
                note,
                amounts: _,
            } => Entry::Landed {
                firing: *firing,
                transition: *transition,
                produced: produced.clone(),
                note: note.clone(),
            },
            Event::Failed {
                firing,
                transition,
                kind,
                error,
                put_back,
                ..
            } => Entry::Failed {
                firing: *firing,
                transition: *transition,
                kind: *kind,
                error: error.clone(),
                put_back: put_back.clone(),
            },
            Event::Added { place, token, .. } => Entry::Added {
                place: *place,
                token: *token,
            },
            Event::Removed { place, token, .. } => Entry::Removed {
                place: *place,
                token: *token,
            },
            Event::Mutated { place, token, .. } => Entry::Mutated {
                place: *place,
                token: *token,
            },
            _ => return None,
        })
    }
}

/// The tokens a launch or a reservation took, by place, leaving out those it
/// read.
pub(crate) fn taken(tokens: &[InputToken]) -> impl Iterator<Item = (PlaceId, TokenId)> + '_ {
    tokens
        .iter()
        .filter(|token| token.does == Does::Take)
        .map(|token| (token.place, token.id))
}

/// Tokens a firing placed, by place.
pub(crate) fn placed(tokens: &[PlacedToken]) -> impl Iterator<Item = (PlaceId, TokenId)> + '_ {
    tokens.iter().map(|token| (token.place, token.id))
}

/// Reading the core's firing tokens and failure kinds, which the core
/// writes and never reads, in the form it writes them.
#[cfg(feature = "serde")]
mod core_form {
    use petritype::{Does, FailureKind, InputToken, PlaceId, PlacedToken, TokenId};
    use serde::{Deserialize, Deserializer};

    #[derive(Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum DoesData {
        Take,
        Read,
        Inhibit,
    }

    #[derive(Deserialize)]
    struct InputTokenData {
        arc: usize,
        place: PlaceId,
        id: TokenId,
        does: DoesData,
    }

    #[derive(Deserialize)]
    struct PlacedTokenData {
        arc: usize,
        place: PlaceId,
        id: TokenId,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum FailureKindData {
        TransitionFunction,
        PlacementFunction,
        NetFunction,
        TokenCopy,
        ParameterCopy,
        #[serde(rename = "result")]
        Unplaced,
        Cancelled,
        TimedOut,
        DeadlinePassed,
    }

    pub(super) fn input_tokens<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Vec<InputToken>, D::Error> {
        let tokens = Vec::<InputTokenData>::deserialize(d)?;
        Ok(tokens
            .into_iter()
            .map(|token| InputToken {
                arc: token.arc,
                place: token.place,
                id: token.id,
                does: match token.does {
                    DoesData::Take => Does::Take,
                    DoesData::Read => Does::Read,
                    DoesData::Inhibit => Does::Inhibit,
                },
            })
            .collect())
    }

    /// [`input_tokens`] for a field that may be missing, read as `None`.
    pub(super) fn some_input_tokens<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<Vec<InputToken>>, D::Error> {
        input_tokens(d).map(Some)
    }

    pub(super) fn placed_tokens<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Vec<PlacedToken>, D::Error> {
        let tokens = Vec::<PlacedTokenData>::deserialize(d)?;
        Ok(tokens
            .into_iter()
            .map(|token| PlacedToken {
                arc: token.arc,
                place: token.place,
                id: token.id,
            })
            .collect())
    }

    pub(super) fn failure_kind<'de, D: Deserializer<'de>>(d: D) -> Result<FailureKind, D::Error> {
        Ok(match FailureKindData::deserialize(d)? {
            FailureKindData::TransitionFunction => FailureKind::TransitionFunction,
            FailureKindData::PlacementFunction => FailureKind::PlacementFunction,
            FailureKindData::NetFunction => FailureKind::NetFunction,
            FailureKindData::TokenCopy => FailureKind::TokenCopy,
            FailureKindData::ParameterCopy => FailureKind::ParameterCopy,
            FailureKindData::Unplaced => FailureKind::Unplaced,
            FailureKindData::Cancelled => FailureKind::Cancelled,
            FailureKindData::TimedOut => FailureKind::TimedOut,
            FailureKindData::DeadlinePassed => FailureKind::DeadlinePassed,
        })
    }
}

/// The counts and the firings in flight standing at one moment: each place
/// holding tokens with its count, each firing in flight, by its id or,
/// when that is not known, by its transition alone, and each firing reserved
/// and waiting for its launch, by its id, with no place at a count of 0.
///
/// [`Activity::standing_state`] reads it off a model, an [`EventLog`] keeps
/// the one its oldest kept entry starts from as its
/// [`base`](EventLog::base), and [`advance`](Standing::advance) moves it on
/// by an entry, by the model's count rule. [`new`](Standing::new) makes one
/// from counts and flights in any order. The lists are private, so that
/// they stay in order and the lookups that search them stay right
/// ([`counts`](Standing::counts) and [`in_flight`](Standing::in_flight)
/// read them).
///
/// With the `serde` feature it is `Serialize` and `Deserialize`, written as
/// `counts`, `[place, count]` pairs; `in_flight`, every transition in
/// flight; `firings`, `[firing, transition]` pairs for the firings in flight
/// known by id; `reserved`, the same pairs for the firings reserved; and
/// `unidentified`, `[transition, n]` pairs for the
/// transitions with `n` firings in flight known only by the transition. A
/// list that would be empty is not written, but for `counts` and
/// `in_flight`, and neither is a transition's `unidentified` count that
/// reading gives it anyway: a transition in `in_flight` that neither of the
/// other two names has one firing in flight known only by it, which is the
/// form written without firing ids, when a transition had one firing in
/// flight at most. Reading refuses a list out of the order of its ids (the
/// firings, in flight or reserved, in the order of their transitions, then
/// of their ids' numbers) or naming an id twice, a firing both in flight and
/// reserved, a firing in flight or count for a transition not in
/// `in_flight`, and a count of 0; a place written at a count of 0 is left
/// out.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Deserialize),
    serde(try_from = "StandingData")
)]
pub struct Standing {
    /// Each place holding tokens, with its count, in the order of their ids.
    pub(crate) counts: Vec<(PlaceId, usize)>,
    /// Each transition in flight, in the order of their ids: those with a
    /// firing in either of the lists below.
    pub(crate) in_flight: Vec<TransitionId>,
    /// The firings in flight known by id, each with its transition, in the
    /// order of their transitions and then of their ids' numbers, which
    /// gives one state one spelling and means nothing more.
    firings: Vec<(FiringId, TransitionId)>,
    /// The firings reserved and not launched, each with its transition, in
    /// the order of `firings`. They are not in flight.
    reserved: Vec<(FiringId, TransitionId)>,
    /// How many firings in flight each transition has that are known only
    /// by the transition, in the order of their ids, none at 0.
    unidentified: Vec<(TransitionId, u64)>,
}

/// A standing state as written, checked on reading.
#[cfg(feature = "serde")]
#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct StandingData {
    counts: Vec<(PlaceId, usize)>,
    in_flight: Vec<TransitionId>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    firings: Vec<(FiringId, TransitionId)>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    reserved: Vec<(FiringId, TransitionId)>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    unidentified: Vec<(TransitionId, u64)>,
}

#[cfg(feature = "serde")]
impl serde::Serialize for Standing {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        // A transition's count of firings known only by it is written
        // unless reading gives it anyway.
        let unidentified = self
            .unidentified
            .iter()
            .copied()
            .filter(|&(transition, n)| n != 1 || self.has_firing_known(transition))
            .collect();
        StandingData {
            counts: self.counts.clone(),
            in_flight: self.in_flight.clone(),
            firings: self.firings.clone(),
            reserved: self.reserved.clone(),
            unidentified,
        }
        .serialize(serializer)
    }
}

#[cfg(feature = "serde")]
impl TryFrom<StandingData> for Standing {
    type Error = String;

    fn try_from(data: StandingData) -> Result<Self, Self::Error> {
        if !data.counts.is_sorted_by(|a, b| a.0 < b.0) {
            return Err(
                "a standing state's counts are out of the order of their places, \
                        or name a place twice"
                    .to_owned(),
            );
        }
        if !data.in_flight.is_sorted_by(|a, b| a < b) {
            return Err(
                "a standing state's transitions in flight are out of order, \
                        or name a transition twice"
                    .to_owned(),
            );
        }
        let mut ids: Vec<u64> = data
            .firings
            .iter()
            .chain(&data.reserved)
            .map(|(f, _)| f.get())
            .collect();
        ids.sort_unstable();
        if !data.firings.is_sorted_by(|a, b| order(a) < order(b))
            || !data.reserved.is_sorted_by(|a, b| order(a) < order(b))
            || ids.windows(2).any(|pair| pair[0] == pair[1])
        {
            return Err(
                "a standing state's firings are out of the order of their transitions \
                        and ids, or name a firing twice"
                    .to_owned(),
            );
        }
        if !data.unidentified.is_sorted_by(|a, b| a.0 < b.0) {
            return Err(
                "a standing state's unidentified firings are out of the order of their \
                        transitions, or name a transition twice"
                    .to_owned(),
            );
        }
        if data.unidentified.iter().any(|&(_, n)| n == 0) {
            return Err("a standing state counts 0 unidentified firings".to_owned());
        }
        let flying = |transition: &TransitionId| data.in_flight.binary_search(transition).is_ok();
        if !data.firings.iter().all(|(_, t)| flying(t))
            || !data.unidentified.iter().all(|(t, _)| flying(t))
        {
            return Err("a standing state names a firing of a transition not in flight".to_owned());
        }
        // A transition in flight that the two lists do not name has one
        // firing known only by it: the form written without firing ids.
        let mut unidentified = data.unidentified;
        for &transition in &data.in_flight {
            let named = data.firings.iter().any(|(_, t)| *t == transition)
                || unidentified.iter().any(|(t, _)| *t == transition);
            if !named {
                unidentified.push((transition, 1));
            }
        }
        unidentified.sort_by_key(|(t, _)| *t);
        let mut counts = data.counts;
        counts.retain(|&(_, count)| count > 0);
        Ok(Standing::of(
            counts,
            data.firings,
            data.reserved,
            unidentified,
        ))
    }
}

/// The order a standing state keeps its firings in: by transition, then by
/// the id's number, which gives a state one spelling and means nothing more.
fn order(&(firing, transition): &(FiringId, TransitionId)) -> (TransitionId, u64) {
    (transition, firing.get())
}

/// Whether `firing` was reserved at the end of `entries`, as far as they
/// tell: its reservation is among them and no launch of it is.
fn was_reserved(entries: &[Entry], firing: FiringId) -> bool {
    let mut reserved = false;
    for entry in entries {
        match entry {
            Entry::Reserved { firing: f, .. } if *f == firing => reserved = true,
            Entry::Launched { firing: f, .. } if *f == firing => reserved = false,
            _ => {}
        }
    }
    reserved
}

impl Standing {
    /// The state of these counts and these transitions in flight, given in
    /// any order: each count set in turn, as a [`Count`](Entry::Count)
    /// entry sets it, so that a later count for a place replaces an earlier
    /// one and a count of 0 names nothing, and each transition in flight
    /// once, with one firing in flight known only by the transition, as
    /// an [`InFlight`](Entry::InFlight) entry puts it there.
    ///
    /// ```
    /// use petritype::{PlaceId, TransitionId};
    /// use petritype_activity::Standing;
    ///
    /// let (a, b) = (PlaceId::new(0), PlaceId::new(1));
    /// let standing = Standing::new([(b, 2), (a, 1), (b, 3)], [TransitionId::new(0)]);
    /// assert_eq!(standing.counts(), [(a, 1), (b, 3)]);
    /// assert_eq!(standing.count(b), 3);
    /// assert!(standing.is_in_flight(TransitionId::new(0)));
    /// ```
    pub fn new(
        counts: impl IntoIterator<Item = (PlaceId, usize)>,
        in_flight: impl IntoIterator<Item = TransitionId>,
    ) -> Standing {
        let mut standing = Standing::default();
        for (place, count) in counts {
            standing.set_count(place, count);
        }
        for transition in in_flight {
            standing.set_in_flight(transition, true);
        }
        standing
    }

    /// A state of counts in order with none at 0, firings in flight and
    /// firings reserved in any order, `unidentified` in the order of its
    /// transitions with none at 0: the transitions in flight are those
    /// `firings` and `unidentified` name.
    pub(crate) fn of(
        counts: Vec<(PlaceId, usize)>,
        mut firings: Vec<(FiringId, TransitionId)>,
        mut reserved: Vec<(FiringId, TransitionId)>,
        unidentified: Vec<(TransitionId, u64)>,
    ) -> Standing {
        firings.sort_by_key(order);
        reserved.sort_by_key(order);
        let mut in_flight: Vec<TransitionId> = firings
            .iter()
            .map(|(_, t)| *t)
            .chain(unidentified.iter().map(|(t, _)| *t))
            .collect();
        in_flight.sort_unstable();
        in_flight.dedup();
        Standing {
            counts,
            in_flight,
            firings,
            reserved,
            unidentified,
        }
    }

    /// Each place holding tokens, with its count, in the order of their
    /// ids, none at a count of 0.
    pub fn counts(&self) -> &[(PlaceId, usize)] {
        &self.counts
    }

    /// Each transition in flight, in the order of their ids: each with a
    /// firing in flight, however many it has.
    pub fn in_flight(&self) -> &[TransitionId] {
        &self.in_flight
    }

    /// Moves the state on by one entry, by the count rule
    /// [`Activity::apply_entry`] follows, and nothing of its levels:
    ///
    /// - [`Reserved`](Entry::Reserved) takes the tokens it took, not those
    ///   it read, and its firing is reserved, not in flight.
    /// - [`Launched`](Entry::Launched) takes the tokens it took, not those
    ///   it read, none for a firing reserved, and puts its firing in flight.
    /// - [`Landed`](Entry::Landed) adds its produced tokens and takes its
    ///   firing out of flight: the one of that id, or else one known only by
    ///   its transition, or else none. The transition is in flight until its
    ///   last firing in flight is out.
    /// - [`Failed`](Entry::Failed) adds back the tokens it put back and
    ///   ends its firing as a landing does, or a firing reserved of that id.
    /// - [`Added`](Entry::Added) adds one, [`Removed`](Entry::Removed) takes
    ///   one, and [`Mutated`](Entry::Mutated) moves nothing.
    /// - [`Count`](Entry::Count) and [`InFlight`](Entry::InFlight) set what
    ///   they name.
    ///
    /// A count never goes below 0. The state knows no net, so it follows an
    /// entry naming a node the model does not know, which the model ignores.
    ///
    /// [`worked_back`](Standing::worked_back) undoes what this does.
    pub fn advance(&mut self, entry: &Entry) {
        match entry {
            Entry::Reserved {
                firing,
                transition,
                tokens,
                ..
            } => {
                self.take(taken(tokens));
                self.reserve(*firing, *transition);
            }
            Entry::Launched {
                firing,
                transition,
                tokens,
                ..
            } => {
                self.take(taken(tokens.as_deref().unwrap_or_default()));
                self.launch(*firing, *transition);
            }
            Entry::Landed {
                firing,
                transition,
                produced,
                ..
            } => {
                self.add(placed(produced));
                self.end(*firing, *transition);
            }
            Entry::Failed {
                firing,
                transition,
                put_back,
                ..
            } => {
                self.add(placed(put_back));
                self.end(*firing, *transition);
            }
            Entry::Added { place, .. } => {
                self.set_count(*place, self.count(*place).saturating_add(1));
            }
            Entry::Removed { place, .. } => {
                self.set_count(*place, self.count(*place).saturating_sub(1));
            }
            Entry::Mutated { .. } => {}
            Entry::Count { place, count } => self.set_count(*place, *count),
            Entry::InFlight { transition, on } => self.set_in_flight(*transition, *on),
        }
    }

    /// The state that stood before `entries`, when this one stands after
    /// them: each is undone, the last first, by the rule
    /// [`advance`](Standing::advance) did it by. It is how a host begins a
    /// log on a net it first reads after some of the net's entries have
    /// come, such as an inner net whose first event it sees before it can
    /// read the net, or whose state it asks for and reads after more events
    /// came: read the state, work it back through those entries, and the log
    /// begins on the counts that stood before the first of them.
    ///
    /// A landing or a failure is undone to its firing in flight, known by
    /// its id, whether or not its launch is among the entries, and a launch
    /// is undone as a landing is done, the launch of a firing reserved back
    /// to its reservation. A failure is undone to a reservation when the
    /// firing's reservation is among the entries before it and its launch is
    /// not; a failure of a firing reserved before the first entry is undone
    /// to a firing in flight, since the entries do not say it was reserved.
    /// A reservation is undone to its tokens back and its firing gone. A
    /// correction is undone as far as it can be: an
    /// [`InFlight`](Entry::InFlight) was the other way before,
    /// a host logging one only when it changes something, and a
    /// [`Count`](Entry::Count) keeps the count, the one before it being
    /// unknown.
    ///
    /// ```
    /// use petritype::{Does, FiringId, InputToken, PlaceId, PlacedToken, TokenId, TransitionId};
    /// use petritype_activity::{Entry, Standing};
    ///
    /// let (queue, done) = (PlaceId::new(0), PlaceId::new(1));
    /// let (firing, transition) = (FiringId::new(1), TransitionId::new(0));
    /// let entries = [
    ///     Entry::Launched {
    ///         firing,
    ///         transition,
    ///         tokens: Some(vec![InputToken { arc: 0, place: queue, id: TokenId::new(1), does: Does::Take }]),
    ///         times: None,
    ///     },
    ///     Entry::Landed {
    ///         firing,
    ///         transition,
    ///         produced: vec![PlacedToken { arc: 0, place: done, id: TokenId::new(2) }],
    ///         note: None,
    ///     },
    /// ];
    /// let before = Standing::new([(queue, 2)], []);
    /// let mut after = before.clone();
    /// for entry in &entries {
    ///     after.advance(entry);
    /// }
    /// assert_eq!(after.worked_back(&entries), before);
    /// let between = after.worked_back(&entries[1..]);
    /// assert_eq!((between.counts(), between.in_flight()), (&[(queue, 1)][..], &[transition][..]));
    /// ```
    pub fn worked_back(&self, entries: &[Entry]) -> Standing {
        let mut standing = self.clone();
        for (at, entry) in entries.iter().enumerate().rev() {
            match entry {
                Entry::Reserved { firing, tokens, .. } => {
                    standing.add(taken(tokens));
                    standing.reserved.retain(|(f, _)| f != firing);
                }
                Entry::Launched {
                    firing,
                    transition,
                    tokens: Some(tokens),
                    ..
                } => {
                    standing.add(taken(tokens));
                    standing.end(*firing, *transition);
                }
                Entry::Launched {
                    firing,
                    transition,
                    tokens: None,
                    ..
                } => {
                    standing.end(*firing, *transition);
                    standing.reserve(*firing, *transition);
                }
                Entry::Landed {
                    firing,
                    transition,
                    produced,
                    ..
                } => {
                    standing.take(placed(produced));
                    standing.launch(*firing, *transition);
                }
                Entry::Failed {
                    firing,
                    transition,
                    put_back,
                    ..
                } => {
                    standing.take(placed(put_back));
                    if was_reserved(&entries[..at], *firing) {
                        standing.reserve(*firing, *transition);
                    } else {
                        standing.launch(*firing, *transition);
                    }
                }
                Entry::Added { place, .. } => {
                    standing.set_count(*place, standing.count(*place).saturating_sub(1));
                }
                Entry::Removed { place, .. } => {
                    standing.set_count(*place, standing.count(*place).saturating_add(1));
                }
                Entry::Mutated { .. } | Entry::Count { .. } => {}
                Entry::InFlight { transition, on } => standing.set_in_flight(*transition, !on),
            }
        }
        standing
    }

    /// A place's count: 0 for a place it does not name.
    pub fn count(&self, place: PlaceId) -> usize {
        self.counts
            .binary_search_by_key(&place, |&(p, _)| p)
            .map_or(0, |at| self.counts[at].1)
    }

    /// Whether a transition is in flight.
    pub fn is_in_flight(&self, transition: TransitionId) -> bool {
        self.in_flight.binary_search(&transition).is_ok()
    }

    /// The state as a [`Delta`] with no hit, as
    /// [`Activity::standing`] gives it.
    pub(crate) fn to_delta(&self) -> Delta {
        let mut delta = Delta::default();
        for &(place, count) in &self.counts {
            delta.places.insert(
                place,
                PlaceDelta {
                    count,
                    ..PlaceDelta::default()
                },
            );
        }
        for &transition in &self.in_flight {
            delta.transitions.insert(
                transition,
                TransitionDelta {
                    in_flight: true,
                    ..TransitionDelta::default()
                },
            );
        }
        delta
    }

    /// A model run by `settings` on `grid`'s nodes, every level at 0, with
    /// these counts and flights set and no account kept: what a player
    /// folds from.
    fn model_on(&self, grid: &Grid, settings: ActivitySettings) -> Activity {
        let mut activity = model_on(grid, settings).without_account();
        for &(place, count) in &self.counts {
            activity.set_count(place, count);
        }
        for &(firing, transition) in &self.firings {
            activity.firing_in_flight(transition, firing);
        }
        for &(firing, transition) in &self.reserved {
            activity.firing_reserved(transition, firing);
        }
        for &(transition, n) in &self.unidentified {
            activity.unidentified_in_flight(transition, n);
        }
        activity
    }

    /// About how many bytes its lists hold.
    pub(crate) fn bytes(&self) -> usize {
        size_of_val(&self.counts[..])
            + size_of_val(&self.in_flight[..])
            + size_of_val(&self.firings[..])
            + size_of_val(&self.reserved[..])
            + size_of_val(&self.unidentified[..])
    }

    /// One token taken from each place `tokens` names.
    fn take(&mut self, tokens: impl Iterator<Item = (PlaceId, TokenId)>) {
        for (place, _) in tokens {
            self.set_count(place, self.count(place).saturating_sub(1));
        }
    }

    /// One token added to each place `tokens` names.
    fn add(&mut self, tokens: impl Iterator<Item = (PlaceId, TokenId)>) {
        for (place, _) in tokens {
            self.set_count(place, self.count(place).saturating_add(1));
        }
    }

    fn set_count(&mut self, place: PlaceId, count: usize) {
        match self.counts.binary_search_by_key(&place, |&(p, _)| p) {
            Ok(at) if count == 0 => {
                self.counts.remove(at);
            }
            Ok(at) => self.counts[at].1 = count,
            Err(at) if count > 0 => self.counts.insert(at, (place, count)),
            Err(_) => {}
        }
    }

    /// A transition in flight or not, as [`Activity::set_in_flight`] sets
    /// it: on, one firing known only by it unless it has one in flight
    /// already; off, none.
    fn set_in_flight(&mut self, transition: TransitionId, on: bool) {
        if !on {
            self.firings.retain(|(_, t)| *t != transition);
            self.unidentified.retain(|(t, _)| *t != transition);
        } else if !self.is_in_flight(transition) {
            self.change_unidentified(transition, |n| n + 1);
        }
        self.keep_in_step(transition);
    }

    /// A firing in flight, known by its id, and no longer reserved.
    fn launch(&mut self, firing: FiringId, transition: TransitionId) {
        self.reserved.retain(|(f, _)| *f != firing);
        if !self.firings.iter().any(|(f, _)| *f == firing) {
            let at = self
                .firings
                .partition_point(|known| order(known) < order(&(firing, transition)));
            self.firings.insert(at, (firing, transition));
        }
        self.keep_in_step(transition);
    }

    /// A firing reserved, known by its id, not in flight.
    fn reserve(&mut self, firing: FiringId, transition: TransitionId) {
        if !self.reserved.iter().any(|(f, _)| *f == firing) {
            let at = self
                .reserved
                .partition_point(|known| order(known) < order(&(firing, transition)));
            self.reserved.insert(at, (firing, transition));
        }
    }

    /// A firing ended: the one in flight of that id, or else the one
    /// reserved of that id, or else one in flight known only by its
    /// transition, or else none.
    fn end(&mut self, firing: FiringId, transition: TransitionId) {
        if let Some(at) = self.firings.iter().position(|(f, _)| *f == firing) {
            let (_, known) = self.firings.remove(at);
            self.keep_in_step(known);
        } else if let Some(at) = self.reserved.iter().position(|(f, _)| *f == firing) {
            self.reserved.remove(at);
        } else {
            self.change_unidentified(transition, |n| n.saturating_sub(1));
        }
        self.keep_in_step(transition);
    }

    /// Whether a firing of `transition` is in flight known by its id.
    fn has_firing_known(&self, transition: TransitionId) -> bool {
        self.firings.iter().any(|(_, t)| *t == transition)
    }

    /// A transition's count of firings known only by it, changed, and left
    /// out at 0.
    fn change_unidentified(&mut self, transition: TransitionId, change: impl FnOnce(u64) -> u64) {
        match self
            .unidentified
            .binary_search_by_key(&transition, |(t, _)| *t)
        {
            Ok(at) => {
                let n = change(self.unidentified[at].1);
                if n == 0 {
                    self.unidentified.remove(at);
                } else {
                    self.unidentified[at].1 = n;
                }
            }
            Err(at) => {
                let n = change(0);
                if n > 0 {
                    self.unidentified.insert(at, (transition, n));
                }
            }
        }
    }

    /// The list of transitions in flight in step with the firings of
    /// `transition`.
    fn keep_in_step(&mut self, transition: TransitionId) {
        let on = self.has_firing_known(transition)
            || self
                .unidentified
                .binary_search_by_key(&transition, |(t, _)| *t)
                .is_ok();
        match (self.in_flight.binary_search(&transition), on) {
            (Ok(at), false) => {
                self.in_flight.remove(at);
            }
            (Err(at), true) => self.in_flight.insert(at, transition),
            _ => {}
        }
    }
}

/// One entry as an [`EventLog`] keeps it: the host's position for it, when
/// it came, the entry, and how the tokens it put down or changed looked.
///
/// The position is the host's to give. A host that keeps the logs of
/// several nets, a net and the nets inside it, numbers every entry of every
/// one on one sequence, so that a position in one log names the same moment
/// in every other ([`EventLog::index_at`]).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(from = "LoggedData")
)]
pub struct Logged {
    /// The host's position for the entry, the number a
    /// [`Recorder`](crate::Recorder) marks its bin with
    /// ([`mark`](crate::Recorder::mark)), so that a bin's log range names
    /// the entries it was built from.
    pub seq: u64,
    /// When it came, in milliseconds from the log's start on the wall
    /// clock: for a reader and for the time shown beside it. A replay goes
    /// at a pace of its own.
    pub at_ms: u64,
    /// What the model took.
    pub entry: Entry,
    /// How each token the entry put down or changed looked after it, with the
    /// place the entry names it in, for those the host could read: a look is
    /// kept once for each change of a token. Empty for an entry that put down
    /// and changed nothing, and for a host that keeps no looks. With the
    /// `serde` feature it is left out when empty, and a log written before it
    /// existed reads with none. An earlier version wrote a look without the
    /// place: it is read as that of the one place in which the entry names the
    /// token, and left out where the entry names it in two.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Vec::is_empty"))]
    pub looks: Vec<(PlaceId, TokenId, Look)>,
}

/// An entry as written, whose looks may be without their places.
#[cfg(feature = "serde")]
#[derive(serde::Deserialize)]
struct LoggedData {
    seq: u64,
    at_ms: u64,
    entry: Entry,
    #[serde(default)]
    looks: Vec<WrittenLook>,
}

#[cfg(feature = "serde")]
impl From<LoggedData> for Logged {
    fn from(data: LoggedData) -> Logged {
        let put: Vec<(PlaceId, TokenId)> = match &data.entry {
            Entry::Landed { produced, .. } => placed(produced).collect(),
            Entry::Failed { put_back, .. } => placed(put_back).collect(),
            Entry::Added { place, token } | Entry::Mutated { place, token } => {
                vec![(*place, *token)]
            }
            _ => Vec::new(),
        };
        let looks = data.looks.into_iter();
        Logged {
            looks: looks
                .filter_map(|look| look.placed(put.iter().copied()))
                .collect(),
            seq: data.seq,
            at_ms: data.at_ms,
            entry: data.entry,
        }
    }
}

impl Logged {
    /// About how many bytes it holds, its token lists, its error, its note
    /// and its looks' labels among them: what a host counts against a budget.
    pub fn bytes(&self) -> usize {
        let entry = match &self.entry {
            Entry::Reserved { tokens, .. } => size_of_val(&tokens[..]),
            Entry::Launched { tokens, .. } => tokens.as_deref().map_or(0, size_of_val),
            Entry::Landed { produced, note, .. } => {
                size_of_val(&produced[..]) + note.as_ref().map_or(0, String::len)
            }
            Entry::Failed {
                put_back, error, ..
            } => size_of_val(&put_back[..]) + error.len(),
            _ => 0,
        };
        let looks: usize = self
            .looks
            .iter()
            .map(|(.., look)| size_of::<(PlaceId, TokenId)>() + look.bytes())
            .sum();
        size_of::<Logged>() + entry + looks
    }
}

/// The entries a net's model took, in order, each with the host's position
/// and its time: a ring of the last `entry_limit` entries, or every one.
///
/// When the ring drops its oldest entry, the [`base`](EventLog::base)
/// advances by it, so the base is always the standing state the oldest
/// kept entry starts from and a replay of what is kept starts from the
/// counts that stood. An entry's absolute index is
/// [`first`](EventLog::first) plus its place in the ring, and stays the
/// same while entries drop behind it.
///
/// Beside the base it keeps the [`Roster`] of the tokens it can name at the
/// oldest kept entry, [`base_tokens`](EventLog::base_tokens), advanced with
/// the base, so that a reader can name the tokens of a place at any kept
/// entry and say how each looked ([`EventPlayer::tokens_at`]).
///
/// An entry with two short token lists takes on the order of 150 bytes, so
/// a hundred thousand take some 15 MB; [`bytes`](EventLog::bytes) counts
/// what a log holds, labels included, for a host that bounds its logs by
/// memory. With the `serde` feature the log is written as JSON by
/// `write_json` and read back by `read_json`. Reading refuses a log that no
/// log could have become: an entry limit of 0, more entries kept than its
/// entry limit, positions that go down from one entry to the next, a base or
/// a roster out of the order of its ids, or more than
/// [`MAX_COUNTED`](EventLog::MAX_COUNTED) entries counted.
///
/// ```
/// use std::time::Duration;
///
/// use petritype::{Launch, Lent, NetBuilder, TakeArc};
/// use petritype_activity::{Activity, ActivitySettings, Entry, EventLog};
///
/// let mut b = NetBuilder::new();
/// let inbox = b.place::<u32>("Inbox");
/// let out = b.place::<u32>("Out");
/// b.seed(inbox, [1, 2]);
/// b.transition("Go", (TakeArc::new(inbox).named("inbox"),), (out.named("out").passing_on("inbox"),), |n: Lent<u32>| (n.pass_on(),));
/// let mut net = b.build()?;
/// net.record_events(true);
///
/// let mut activity = Activity::from_net(&net, ActivitySettings::default());
/// let mut log = EventLog::new(Some(2), None, activity.standing_state());
/// let mut seq = 0;
/// for _ in 0..2 {
///     net.step_with(Launch::WAIT)?;
///     for event in net.drain_events() {
///         if let Some(entry) = Entry::from_event(&event) {
///             activity.apply_entry(&entry);
///             log.push(entry, seq, Duration::from_millis(100 * seq));
///             seq += 1;
///         }
///     }
/// }
/// // Each step is a launch and a landing.
/// assert_eq!((log.len(), log.dropped(), log.first()), (2, 2, 2));
/// // The base stands after the first firing, which the ring dropped.
/// assert_eq!(log.base().count(out.id()), 1);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(try_from = "EventLogData")
)]
pub struct EventLog {
    /// How many entries the ring keeps, or `None` for every one.
    entry_limit: Option<usize>,
    /// When the log began, in milliseconds since the Unix epoch.
    start_unix_ms: Option<u64>,
    /// The standing state the oldest kept entry starts from.
    base: Standing,
    /// The tokens named at the oldest kept entry, and their looks. A log
    /// written before it existed reads with none.
    tokens: Roster,
    /// How many entries are no longer kept.
    dropped: u64,
    entries: VecDeque<Logged>,
    /// What the kept entries hold, counted as they come and go.
    #[cfg_attr(feature = "serde", serde(skip))]
    held: usize,
    /// How many times the log was cleared since it was made or read, so
    /// that a player following it starts afresh after a clear. Not
    /// written.
    #[cfg_attr(feature = "serde", serde(skip))]
    clears: u64,
}

/// A log as written, checked on reading.
#[cfg(feature = "serde")]
#[derive(serde::Deserialize)]
struct EventLogData {
    /// Required, `null` for none: a log written with the `capacity` it
    /// had before is not read.
    #[serde(deserialize_with = "Option::deserialize")]
    entry_limit: Option<usize>,
    start_unix_ms: Option<u64>,
    base: Standing,
    #[serde(default)]
    tokens: Roster,
    dropped: u64,
    entries: VecDeque<Logged>,
}

#[cfg(feature = "serde")]
impl TryFrom<EventLogData> for EventLog {
    type Error = String;

    fn try_from(data: EventLogData) -> Result<Self, Self::Error> {
        if let Some(limit) = data.entry_limit {
            if limit == 0 {
                return Err("an event log keeps at least one entry, not 0".to_owned());
            }
            if data.entries.len() > limit {
                return Err(format!(
                    "an event log with an entry limit of {limit} keeps {} entries",
                    data.entries.len()
                ));
            }
        }
        if let Some(at) = data
            .entries
            .iter()
            .zip(data.entries.iter().skip(1))
            .position(|(a, b)| b.seq < a.seq)
        {
            return Err(format!(
                "an event log's positions go down, from {} to {} at entry {}",
                data.entries[at].seq,
                data.entries[at + 1].seq,
                at + 1
            ));
        }
        if data
            .dropped
            .checked_add(data.entries.len() as u64)
            .is_none_or(|counted| counted > EventLog::MAX_COUNTED)
        {
            return Err(format!(
                "an event log counts {} entries dropped and {} kept, past the {} a log can",
                data.dropped,
                data.entries.len(),
                EventLog::MAX_COUNTED
            ));
        }
        Ok(EventLog {
            held: data.entries.iter().map(Logged::bytes).sum(),
            entry_limit: data.entry_limit,
            start_unix_ms: data.start_unix_ms,
            base: data.base,
            tokens: data.tokens,
            dropped: data.dropped,
            entries: data.entries,
            clears: 0,
        })
    }
}

impl EventLog {
    /// The most entries a log read back may count, dropped and kept
    /// together: 2^63, more than any log can take in, which leaves its
    /// absolute indices room to grow without overflow.
    pub const MAX_COUNTED: u64 = 1 << 63;

    /// A log keeping the last `entry_limit` entries (at least one), or every
    /// entry for `None`, begun at `start`, for its file name and the
    /// entries' times (`None` leaves it undated), on `base`, the counts and
    /// flights standing when it began: a model's
    /// [`standing_state`](Activity::standing_state). It names no token at
    /// its start until [`with_tokens`](EventLog::with_tokens) says.
    pub fn new(entry_limit: Option<usize>, start: Option<SystemTime>, base: Standing) -> Self {
        Self {
            entry_limit: entry_limit.map(|n| n.max(1)),
            start_unix_ms: start.map(unix_ms),
            base,
            tokens: Roster::default(),
            dropped: 0,
            entries: VecDeque::new(),
            held: 0,
            clears: 0,
        }
    }

    /// The same log, naming `tokens` at its start: the tokens its host
    /// could read in each place when it began, with their looks.
    pub fn with_tokens(mut self, tokens: Roster) -> Self {
        self.tokens = tokens;
        self
    }

    /// Adds an entry at the host's position `seq`, `at` after the log's
    /// start, with no look. Past the entry limit the oldest entry is dropped
    /// and the base advanced by it.
    ///
    /// The positions are the host's to give, and must not go down from one
    /// entry to the next: two entries of one moment may share one.
    /// [`index_at`](EventLog::index_at) and
    /// [`position_at`](EventLog::position_at) search the entries by their
    /// positions, and read a log whose positions go down wrongly, and
    /// reading one back from JSON refuses it.
    pub fn push(&mut self, entry: Entry, seq: u64, at: Duration) {
        self.push_with(entry, seq, at, Vec::new());
    }

    /// Adds an entry as [`push`](EventLog::push) does, with how each token
    /// it put down or changed looked after it, by its place and its id: the
    /// looks a reader names those tokens by ([`Logged::looks`]). Its position must not be below
    /// the last entry's, as for [`push`](EventLog::push).
    pub fn push_with(
        &mut self,
        entry: Entry,
        seq: u64,
        at: Duration,
        looks: Vec<(PlaceId, TokenId, Look)>,
    ) {
        let logged = Logged {
            seq,
            at_ms: u64::try_from(at.as_millis()).unwrap_or(u64::MAX),
            entry,
            looks,
        };
        self.held += logged.bytes();
        self.entries.push_back(logged);
        while self
            .entry_limit
            .is_some_and(|limit| self.entries.len() > limit)
        {
            let Some(oldest) = self.entries.pop_front() else {
                break;
            };
            self.held = self.held.saturating_sub(oldest.bytes());
            self.base.advance(&oldest.entry);
            self.tokens.advance(&oldest);
            self.dropped = self.dropped.saturating_add(1);
        }
    }

    /// About how many bytes the log holds: its entries, their looks'
    /// labels, its base and the roster of tokens it names at its start.
    pub fn bytes(&self) -> usize {
        size_of::<EventLog>() + self.held + self.tokens.bytes() + self.base.bytes()
    }

    /// The tokens named at the oldest kept entry, with their looks: the
    /// roster the log began with, advanced by every entry dropped since.
    pub fn base_tokens(&self) -> &Roster {
        &self.tokens
    }

    /// The absolute index of the last kept entry at or before the host's
    /// position `seq`, the moment a reader of several logs on one sequence
    /// shows this one at; `None` when every kept entry is after it, or none
    /// is kept, where the log stands at its base.
    pub fn index_at(&self, seq: u64) -> Option<u64> {
        index_at(&self.entries, self.dropped, seq)
    }

    /// How many entries are no longer kept, dropped past the entry limit or
    /// cleared.
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    /// The absolute index of the oldest entry kept, which is
    /// [`dropped`](EventLog::dropped): an entry's absolute index is this
    /// plus its place in the ring.
    pub fn first(&self) -> u64 {
        self.dropped
    }

    /// How many entries are kept.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether no entry is kept.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// How many entries the ring keeps, its entry limit, or `None` for every
    /// one.
    pub fn entry_limit(&self) -> Option<usize> {
        self.entry_limit
    }

    /// A kept entry by its absolute index.
    pub fn get(&self, index: u64) -> Option<&Logged> {
        let at = index.checked_sub(self.dropped)?;
        self.entries.get(usize::try_from(at).ok()?)
    }

    /// The kept entries, oldest first.
    pub fn iter(&self) -> std::collections::vec_deque::Iter<'_, Logged> {
        self.entries.iter()
    }

    /// The absolute index of the first kept entry at or after the host's
    /// position `seq`, or `None` when every kept entry is before it: the
    /// entry a bin's log range starts at.
    pub fn position_at(&self, seq: u64) -> Option<u64> {
        position_at(&self.entries, self.dropped, seq)
    }

    /// Drops every entry kept and sets the base to `standing`, the counts
    /// and flights that stand now, naming no token. The entry limit and the
    /// start stay, and the entries cleared count as dropped, so that an
    /// absolute index is never used twice. An [`EventPlayer`] following the
    /// log starts afresh from the new base at its next
    /// [`follow`](EventPlayer::follow), whether or not any entry was kept.
    pub fn clear(&mut self, standing: Standing) {
        self.dropped = self.dropped.saturating_add(self.entries.len() as u64);
        self.entries.clear();
        self.held = 0;
        self.base = standing;
        self.tokens = Roster::default();
        self.clears = self.clears.wrapping_add(1);
    }

    /// The standing state the oldest kept entry starts from: the state the
    /// log began on, advanced by every entry dropped since.
    pub fn base(&self) -> &Standing {
        &self.base
    }

    /// When the log began, in milliseconds since the Unix epoch, or `None`
    /// for an undated log. Every entry's [`at_ms`](Logged::at_ms) is from
    /// here.
    pub fn start_unix_ms(&self) -> Option<u64> {
        self.start_unix_ms
    }

    /// The file name for a log of the net `net`:
    /// `<net>-<start>.events.json`, the start as `YYYYMMDD-HHMMSS` in UTC, or
    /// `undated`, by the rule [`Record::file_name`](crate::Record::file_name)
    /// follows, so that a record and a log begun at the same moment share a
    /// stem.
    pub fn file_name(&self, net: &str) -> String {
        format!("{}.events.json", file_stem(net, self.start_unix_ms))
    }
}

#[cfg(feature = "serde")]
impl EventLog {
    /// Writes the log as JSON, one value in one line holding the entry limit,
    /// the start, the base, how many entries were dropped and the entries:
    /// a log is large, so it is not pretty printed. The writer is buffered
    /// here.
    pub fn write_json(&self, w: impl Write) -> io::Result<()> {
        let mut w = io::BufWriter::new(w);
        serde_json::to_writer(&mut w, self)?;
        w.flush()
    }

    /// Reads a log written by [`write_json`](EventLog::write_json), refusing
    /// one no log could have become (see [`EventLog`]). A log whose entries
    /// carry no firing ids reads only when it holds no firing. The reader is
    /// buffered here.
    pub fn read_json(r: impl io::Read) -> io::Result<EventLog> {
        Ok(serde_json::from_reader(io::BufReader::new(r))?)
    }
}

/// The absolute index of the first of `entries`, the first of which has
/// absolute index `first`, at or after position `seq`.
fn position_at(entries: &VecDeque<Logged>, first: u64, seq: u64) -> Option<u64> {
    let at = entries.partition_point(|logged| logged.seq < seq);
    (at < entries.len()).then(|| first.saturating_add(at as u64))
}

/// The absolute index of the last of `entries`, the first of which has
/// absolute index `first`, at or before position `seq`.
fn index_at(entries: &VecDeque<Logged>, first: u64, seq: u64) -> Option<u64> {
    let after = entries.partition_point(|logged| logged.seq <= seq);
    (after > 0).then(|| first.saturating_add(after as u64 - 1))
}

/// A replay of an [`EventLog`] by entry rather than by time: each entry is
/// shown for a fixed `dwell`, so that an observer reads the order in which
/// things happened, whatever the real gaps between them were.
///
/// [`at`](EventPlayer::at) is the model after the entry at an absolute
/// index, folded from a fresh model on the log's base: for each entry, the
/// model [ticks](Activity::tick) by the dwell, except before the log's very
/// first entry, and then [applies](Activity::apply_entry) it. So the entry
/// shown is at full brightness and those before it have decayed by whole
/// dwells on the wall clock. The firings clock moves by the firings in the
/// entries alone, never by the dwell.
///
/// The fold starts from the nearest checkpoint at or before the index, so a
/// jump anywhere costs at most
/// [`checkpoint_every`](EventPlayer::checkpoint_every) entries; the
/// checkpoints are made on the first pass and dropped when the settings or
/// the dwell change. A player holds a copy of the log's entries, and
/// [`follow`](EventPlayer::follow) brings it up to the log as it grows and
/// drops, its entries keeping their absolute indices. A checkpoint made
/// before entries dropped keeps the levels they left, which a fold from the
/// new base, on counts alone, does not have.
///
/// Beside the levels it folds the log's [`Roster`]
/// ([`tokens_at`](EventPlayer::tokens_at)): the tokens named in each place
/// after an entry and how each looked, with checkpoints of its own. Before
/// the first entry held it stands at the log's base
/// ([`before_first`](EventPlayer::before_first),
/// [`tokens_before_first`](EventPlayer::tokens_before_first)), which is where
/// a moment before every entry ([`index_at`](EventPlayer::index_at) `None`)
/// shows it.
#[derive(Debug, Clone)]
pub struct EventPlayer {
    grid: Grid,
    entries: VecDeque<Logged>,
    /// The absolute index of the first entry held.
    first: u64,
    /// The clears of the log followed, as it last counted them.
    clears: u64,
    base: Standing,
    settings: ActivitySettings,
    dwell: Duration,
    /// The model after each entry, folded.
    levels: CheckpointCache<Activity>,
    /// The model before the first entry held: the base's counts and flights,
    /// every level at 0.
    fresh: Activity,
    /// The tokens named before the first entry held.
    tokens: Roster,
    /// The roster after each entry, folded.
    rosters: CheckpointCache<Roster>,
}

impl EventPlayer {
    /// How many entries apart the checkpoints are unless a host says.
    pub const CHECKPOINT_EVERY: usize = 256;

    /// A player of a copy of `log`'s entries, on the nodes of `grid`, run by
    /// `settings`, each entry shown for `dwell`, with a checkpoint every
    /// `checkpoint_every` entries (at least one).
    pub fn new(
        log: &EventLog,
        grid: &Grid,
        settings: ActivitySettings,
        dwell: Duration,
        checkpoint_every: usize,
    ) -> Self {
        Self {
            fresh: log.base.model_on(grid, settings.clone()),
            grid: grid.clone(),
            entries: log.entries.clone(),
            first: log.first(),
            clears: log.clears,
            base: log.base.clone(),
            settings,
            dwell,
            levels: CheckpointCache::new(checkpoint_every),
            tokens: log.tokens.clone(),
            rosters: CheckpointCache::new(checkpoint_every),
        }
    }

    /// The model before the first entry held: the log's base, its counts
    /// and flights, every level at 0. A moment before every entry held
    /// shows it.
    pub fn before_first(&self) -> &Activity {
        &self.fresh
    }

    /// The tokens named before the first entry held, with their looks: the
    /// log's [`base_tokens`](EventLog::base_tokens).
    pub fn tokens_before_first(&self) -> &Roster {
        &self.tokens
    }

    /// The absolute index of the last entry held, or `None` when none is.
    fn last(&self) -> Option<u64> {
        let held = u64::try_from(self.entries.len()).ok()?.checked_sub(1)?;
        Some(self.first.saturating_add(held))
    }

    /// The tokens named after the entry at absolute index `index`, clamped
    /// to the entries held, with how each looked then; the roster before the
    /// first entry when none is held. Folded from the nearest checkpoint, as
    /// [`at`](EventPlayer::at) folds the levels.
    pub fn tokens_at(&mut self, index: u64) -> &Roster {
        let Some(last) = self.last() else {
            return &self.tokens;
        };
        let (first, entries) = (self.first, &self.entries);
        self.rosters
            .fold(first, last, index, &self.tokens, |roster, k| {
                roster.advance(&entries[(k - first) as usize]);
            })
    }

    /// The absolute index of the last entry held at or before the host's
    /// position `seq`, as [`EventLog::index_at`] finds it: `None` when every
    /// entry held is after it, where the player stands
    /// [`before_first`](EventPlayer::before_first).
    pub fn index_at(&self, seq: u64) -> Option<u64> {
        index_at(&self.entries, self.first, seq)
    }

    /// The model after the entry at absolute index `index`, clamped to the
    /// entries held; the fresh model on the base when there is none.
    pub fn at(&mut self, index: u64) -> &Activity {
        let Some(last) = self.last() else {
            return &self.fresh;
        };
        let (first, entries, dwell) = (self.first, &self.entries, self.dwell);
        self.levels
            .fold(first, last, index, &self.fresh, |activity, k| {
                if k > 0 {
                    activity.tick(dwell);
                }
                activity.apply_entry(&entries[(k - first) as usize].entry);
            })
    }

    /// Brings the entries up to `log`'s: those it took since are added, and
    /// those it dropped are dropped here too, with the checkpoints before
    /// them, the base taken from the log. The entries held keep their
    /// absolute indices. A log cleared since, or whose first entry is older
    /// than the player's, another log, gives its entries afresh, on its
    /// base, with every fold dropped.
    pub fn follow(&mut self, log: &EventLog) {
        let (theirs, end) = (log.first(), log.first().saturating_add(log.len() as u64));
        if log.clears != self.clears || theirs < self.first {
            self.entries = log.entries.clone();
            self.first = theirs;
            self.clears = log.clears;
            self.rebase(log.base.clone());
            self.tokens = log.tokens.clone();
            self.levels.clear();
            self.rosters.clear();
            return;
        }
        if theirs > self.first {
            let gone = (theirs - self.first).min(self.entries.len() as u64) as usize;
            self.entries.drain(..gone);
            self.first = theirs;
            self.rebase(log.base.clone());
            self.tokens = log.tokens.clone();
            self.levels.forget_before(theirs);
            self.rosters.forget_before(theirs);
        }
        let have = self.first.saturating_add(self.entries.len() as u64);
        for index in have..end {
            if let Some(logged) = log.get(index) {
                self.entries.push_back(logged.clone());
            }
        }
    }

    /// A kept entry by its absolute index.
    pub fn get(&self, index: u64) -> Option<&Logged> {
        let at = index.checked_sub(self.first)?;
        self.entries.get(usize::try_from(at).ok()?)
    }

    /// The absolute index of the first entry held at or after the host's
    /// position `seq`, as [`EventLog::position_at`] finds it.
    pub fn position_at(&self, seq: u64) -> Option<u64> {
        position_at(&self.entries, self.first, seq)
    }

    /// How many entries it holds.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether it holds no entry.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The absolute index of the first entry held.
    pub fn first(&self) -> u64 {
        self.first
    }

    /// The settings the entries are folded under.
    pub fn settings(&self) -> &ActivitySettings {
        &self.settings
    }

    /// How long each entry is shown: the wall time ticked between two.
    pub fn dwell(&self) -> Duration {
        self.dwell
    }

    /// How many entries apart the checkpoints are.
    pub fn checkpoint_every(&self) -> usize {
        self.levels.every()
    }

    /// Folds under new settings from now on: a change drops every
    /// checkpoint, which the next pass makes again.
    pub fn set_settings(&mut self, settings: ActivitySettings) {
        if settings != self.settings {
            self.settings = settings;
            self.refold();
        }
    }

    /// Shows each entry for `dwell` from now on: a change drops every
    /// checkpoint, which the next pass makes again.
    pub fn set_dwell(&mut self, dwell: Duration) {
        if dwell != self.dwell {
            self.dwell = dwell;
            self.refold();
        }
    }

    /// The fresh model on a new base.
    fn rebase(&mut self, base: Standing) {
        self.fresh = base.model_on(&self.grid, self.settings.clone());
        self.base = base;
    }

    /// Every fold of the levels made so far dropped, and the fresh model
    /// made again. The rosters do not hang on the settings or the dwell.
    fn refold(&mut self) {
        self.levels.clear();
        self.fresh = self.base.model_on(&self.grid, self.settings.clone());
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroUsize;
    use std::sync::Mutex;
    use std::sync::mpsc;

    use petritype::{Firing, Launch, Lent, Net, NetBuilder, NetId, Outcome, ResetArc, TakeArc};
    use petritype_layout::Layout;

    use super::*;
    use crate::settings::Clock;
    use crate::traffic_light::build_traffic_light;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// Fires `transition`, or the net's choice for `None`, and waits for it
    /// to end: how it ended.
    ///
    /// # Panics
    ///
    /// When the net refuses, or nothing can fire.
    fn fire_and_wait(net: &mut Net, transition: impl Into<Option<TransitionId>>) -> Outcome {
        let firing = net
            .fire_with(transition, Launch::WAIT)
            .expect("the net can fire")
            .expect("something can fire");
        firing.outcome().cloned().expect("it has ended")
    }

    fn drain(net: &mut Net, events: &mut Vec<Event>) {
        events.extend(net.drain_events());
    }

    /// The grid of a net with no node.
    fn empty_grid() -> Grid {
        grid_of(&NetBuilder::new().build().expect("an empty net"))
    }

    fn grid_of(net: &Net) -> Grid {
        let mut layout = Layout::default();
        layout.compute(net);
        Grid::from_layout(&layout, &net.topology())
    }

    /// Every level, count and state of every node, for comparing two
    /// models whose accounts may differ.
    fn levels(
        a: &Activity,
    ) -> Vec<(
        Option<crate::PlaceActivity>,
        Option<crate::TransitionActivity>,
    )> {
        let n = a.place_count().max(a.transition_count()) as u32;
        (0..n)
            .map(|i| (a.place(PlaceId::new(i)), a.transition(TransitionId::new(i))))
            .collect()
    }

    /// A run of a net: the model at its start, read off the net, and the
    /// events it logged after.
    struct Run {
        start: Activity,
        grid: Grid,
        events: Vec<Event>,
    }

    /// The traffic light stepped, with cars from outside: fires, adds, and
    /// a light that loops through its transition.
    fn traffic_run() -> Run {
        let mut light = build_traffic_light().expect("it builds");
        light.net.record_events(true);
        let start = Activity::from_net(&light.net, ActivitySettings::default());
        let grid = grid_of(&light.net);
        let mut events = Vec::new();
        for frame in 0..12 {
            if frame % 3 == 2 {
                light.net.put(light.waiting, format!("Car {frame}"));
            } else {
                assert!(fire_and_wait(&mut light.net, None).landed(), "a step");
            }
            drain(&mut light.net, &mut events);
        }
        Run {
            start,
            grid,
            events,
        }
    }

    /// A parcel line after petritype's parcel distribution example, its
    /// weights as tokens, run by launches and landings: `Sort` and
    /// `Stage` in turn, a truck that takes the whole staging area, leaves
    /// every fourth parcel for the next and counts its loads in a fleet,
    /// whose count the run then replaces by hand, and an inspection that
    /// refuses a heavy parcel, which is back where it was. `Inspection` and
    /// `Fleet` are its ports, where the run puts parcels in and takes one
    /// out, and replaces the count.
    fn parcel_run() -> Run {
        let mut b = NetBuilder::new();
        let receiving = b.place::<u32>("Receiving");
        let sorting = b.place::<u32>("Sorting");
        let staging = b.place::<u32>("Staging Area");
        let dispatched = b.place::<u32>("Dispatched");
        let fleet = b.place::<u32>("Fleet");
        let inspection = b.place::<u32>("Inspection");
        b.port(inspection);
        b.port(fleet);
        b.seed(receiving, [5, 12, 30, 8]);
        b.seed(fleet, [0]);
        let sort = b
            .transition(
                "Sort",
                (TakeArc::new(receiving).named("parcel"),),
                (sorting.named("sorting").passing_on("parcel"),),
                |parcel: Lent<u32>| (parcel.pass_on(),),
            )
            .id();
        let stage = b
            .transition(
                "Stage",
                (TakeArc::new(sorting).named("parcel"),),
                (staging.named("staging").passing_on("parcel"),),
                |parcel: Lent<u32>| (parcel.pass_on(),),
            )
            .id();
        let dispatch = b
            .transition(
                "Dispatch Truck",
                (
                    ResetArc::new(staging).at_least(1).named("parcels"),
                    TakeArc::new(fleet).named("loads"),
                ),
                (
                    dispatched
                        .named("dispatched")
                        .passing_on("parcels")
                        .at_least(0),
                    staging.named("left").passing_on("parcels").at_least(0),
                    fleet.named("fleet"),
                ),
                |parcels: Vec<Lent<u32>>, loads: Lent<u32>| {
                    let (left, gone): (Vec<_>, Vec<_>) =
                        parcels.into_iter().partition(|p| **p % 4 == 0);
                    let on = |list: Vec<Lent<u32>>| -> Vec<_> {
                        list.into_iter().map(Lent::pass_on).collect()
                    };
                    (on(gone), on(left), *loads + 1)
                },
            )
            .id();
        let inspect = b
            .transition(
                "Inspect",
                (TakeArc::new(inspection).named("parcel"),),
                (receiving.named("receiving").passing_on("parcel"),),
                |parcel: Lent<u32>| -> Result<_, std::fmt::Error> {
                    if *parcel > 100 {
                        Err(std::fmt::Error)
                    } else {
                        Ok((parcel.pass_on(),))
                    }
                },
            )
            .id();
        let mut net = b.build().expect("the net builds");
        net.record_events(true);
        let start = Activity::from_net(&net, ActivitySettings::default());
        let grid = grid_of(&net);
        let mut events = Vec::new();
        let launch_and_land = |net: &mut Net, events: &mut Vec<Event>, t: TransitionId| {
            let firing = net
                .fire(t)
                .expect("it launches")
                .expect("named, so launched");
            drain(net, events);
            net.wait(&[firing]).expect("a firing of this net");
            drain(net, events);
        };
        assert!(fire_and_wait(&mut net, sort).landed(), "Sort fires");
        drain(&mut net, &mut events);
        launch_and_land(&mut net, &mut events, stage);
        launch_and_land(&mut net, &mut events, sort);
        launch_and_land(&mut net, &mut events, sort);
        launch_and_land(&mut net, &mut events, stage);
        launch_and_land(&mut net, &mut events, stage);
        launch_and_land(&mut net, &mut events, dispatch);
        let (loads, _) = net.tokens(fleet.id()).next().expect("the fleet");
        net.replace(fleet, loads, 0)
            .expect("the count is set by hand");
        let heavy = net.put(inspection, 150);
        net.put(inspection, 20);
        drain(&mut net, &mut events);
        // Refused and put back, launched and landed in separate calls, and
        // by `fire`.
        launch_and_land(&mut net, &mut events, inspect);
        assert!(
            fire_and_wait(&mut net, inspect).failure().is_some(),
            "refused"
        );
        drain(&mut net, &mut events);
        net.remove(inspection.id(), heavy)
            .expect("the heavy one goes");
        assert!(
            fire_and_wait(&mut net, inspect).landed(),
            "the light one passes"
        );
        drain(&mut net, &mut events);
        Run {
            start,
            grid,
            events,
        }
    }

    /// A kitchen whose cook takes two orders at once: a firing in flight
    /// when the model begins, known to it by its id; a second launched
    /// beside it; the first landing while the second is in flight; a third
    /// launched, landing before the second; and a step.
    fn kitchen_run() -> Run {
        // The first two orders' calls each wait until the run lets them
        // go, so that each lands where the run says.
        let (go, gates): (Vec<_>, Vec<_>) = (0..2).map(|_| mpsc::channel::<()>()).unzip();
        let gates: Vec<Mutex<mpsc::Receiver<()>>> = gates.into_iter().map(Mutex::new).collect();
        let mut b = NetBuilder::new();
        let orders = b.place::<u32>("Orders");
        let plates = b.place::<u32>("Plates");
        b.seed(orders, 1..=5);
        let mut cook = b.transition(
            "Cook",
            (TakeArc::new(orders).named("order"),),
            (plates.named("plate").passing_on("order"),),
            move |n: Lent<u32>| {
                if let Some(gate) = gates.get(*n as usize - 1) {
                    gate.lock().unwrap().recv().expect("let go");
                }
                (n.pass_on(),)
            },
        );
        cook.auto_concurrency(2);
        let cook = cook.id();
        let mut net = b.build().expect("the kitchen builds");
        net.record_events(true);
        // Room for both cooks' calls at once.
        let two = Launch {
            threads: NonZeroUsize::new(2),
            wait: false,
        };
        let launch = |net: &mut Net, what: &str| {
            net.fire_with(cook, two)
                .expect(what)
                .expect("named, so launched")
        };
        let land = |net: &mut Net, firing: Firing, what: &str| {
            let outcomes = net.wait(&[firing]).expect("a firing of this net");
            assert!(outcomes[0].landed(), "{what}");
        };
        let before = launch(&mut net, "a cook before the model");
        drop(net.drain_events());
        let start = Activity::from_net(&net, ActivitySettings::default());
        let grid = grid_of(&net);
        let mut events = Vec::new();
        let second = launch(&mut net, "a second cook");
        drain(&mut net, &mut events);
        go[0].send(()).expect("the first cook waits");
        land(&mut net, before, "the first lands");
        drain(&mut net, &mut events);
        let third = launch(&mut net, "a third cook");
        drain(&mut net, &mut events);
        land(&mut net, third, "the third lands before the second");
        drain(&mut net, &mut events);
        go[1].send(()).expect("the second cook waits");
        land(&mut net, second, "the second lands last");
        drain(&mut net, &mut events);
        assert!(fire_and_wait(&mut net, None).landed(), "a step");
        drain(&mut net, &mut events);
        Run {
            start,
            grid,
            events,
        }
    }

    /// An approval desk whose firings wait for their launch: one reserved
    /// before the model begins, known to it by its id; a second reserved,
    /// launched and landing; the first launched, with a value, and landing;
    /// and a third reserved and then cancelled with every firing, its token
    /// back.
    fn approval_run() -> Run {
        use petritype::control::Value;

        let mut b = NetBuilder::new();
        let requests = b.place::<u32>("Requests");
        let approved = b.place::<u32>("Approved");
        b.seed(requests, 1..=4);
        let approve = b
            .transition(
                "Approve",
                (TakeArc::new(requests).named("request"),),
                (approved.named("approved").passing_on("request"),),
                |n: Lent<u32>| (n.pass_on(),),
            )
            .auto_concurrency(2)
            .waits_for_launch()
            .id();
        let mut net = b.build().expect("the desk builds");
        net.record_events(true);
        let reserve = |net: &mut Net, what: &str| {
            let firing = net.fire(approve).expect(what).expect("named");
            assert!(firing.is_reserved(), "{what}");
            firing
        };
        let launch = |net: &mut Net, firing: &Firing, value: Value, what: &str| {
            let firing = net
                .launch_with(firing.id(), value, Launch::WAIT)
                .expect(what);
            assert!(firing.outcome().is_some_and(Outcome::landed), "{what}");
        };
        let first = reserve(&mut net, "a request before the model");
        drop(net.drain_events());
        let start = Activity::from_net(&net, ActivitySettings::default());
        let grid = grid_of(&net);
        let mut events = Vec::new();
        let second = reserve(&mut net, "a second request");
        drain(&mut net, &mut events);
        launch(&mut net, &second, Value::None, "the second approved");
        drain(&mut net, &mut events);
        launch(&mut net, &first, Value::Number(1.0), "the first approved");
        drain(&mut net, &mut events);
        reserve(&mut net, "a third request");
        drain(&mut net, &mut events);
        assert_eq!(net.cancel_in_flight().len(), 1, "the third cancelled");
        assert!(net.firings_reserved().is_empty());
        drain(&mut net, &mut events);
        Run {
            start,
            grid,
            events,
        }
    }

    /// The entries of a run, with the corrections a host makes after a
    /// resync: a count set, a transition put in flight with no launch
    /// seen, its failures, and a flight set and cleared.
    fn entries_of(run: &Run) -> Vec<Entry> {
        let mut entries: Vec<Entry> = run.events.iter().filter_map(Entry::from_event).collect();
        let place = PlaceId::new(0);
        let transition = TransitionId::new(0);
        let failed = |firing, error: &str| Entry::Failed {
            firing: FiringId::new(firing),
            transition,
            kind: FailureKind::TransitionFunction,
            error: error.to_owned(),
            put_back: vec![PlacedToken {
                arc: 0,
                place,
                id: TokenId::new(999),
            }],
        };
        entries.extend([
            Entry::Count { place, count: 9 },
            Entry::InFlight {
                transition,
                on: true,
            },
            failed(900, "failed at a resync"),
            Entry::InFlight {
                transition,
                on: true,
            },
            failed(901, "failed again at a resync"),
            Entry::InFlight {
                transition,
                on: true,
            },
            Entry::InFlight {
                transition,
                on: false,
            },
            Entry::Count { place, count: 0 },
        ]);
        entries
    }

    #[test]
    fn an_entry_is_made_from_every_event_the_model_acts_on_and_none_from_the_rest() {
        let (p, t, k) = (PlaceId::new(1), TransitionId::new(2), TokenId::new(3));
        let f = FiringId::new(5);
        let tokens = vec![
            InputToken {
                arc: 0,
                place: p,
                id: k,
                does: Does::Take,
            },
            InputToken {
                arc: 1,
                place: PlaceId::new(0),
                id: TokenId::new(6),
                does: Does::Read,
            },
        ];
        let produced = vec![PlacedToken {
            arc: 1,
            place: p,
            id: TokenId::new(4),
        }];
        let put_back = vec![PlacedToken {
            arc: 0,
            place: p,
            id: k,
        }];
        let pairs = [
            (
                Event::Launched {
                    firing: f,
                    transition: t,
                    launched_at: std::time::SystemTime::UNIX_EPOCH,
                    tokens: Some(tokens.clone()),
                    launch_value: petritype::control::Value::None,
                    due_at: None,
                    deadline_at: None,
                    room_reserved: Vec::new(),
                    left_behind: Vec::new(),
                    times: None,
                    amounts: vec![],
                },
                Entry::Launched {
                    firing: f,
                    transition: t,
                    tokens: Some(tokens),
                    times: None,
                },
            ),
            (
                Event::Landed {
                    firing: f,
                    transition: t,
                    produced: produced.clone(),
                    note: Some("sorted at hub 2".to_owned()),
                    amounts: vec![],
                },
                Entry::Landed {
                    firing: f,
                    transition: t,
                    produced,
                    note: Some("sorted at hub 2".to_owned()),
                },
            ),
            (
                Event::Failed {
                    firing: f,
                    transition: t,
                    kind: FailureKind::Unplaced,
                    error: "no".to_owned(),
                    put_back: put_back.clone(),
                    abandoned: false,
                    amounts: vec![],
                },
                Entry::Failed {
                    firing: f,
                    transition: t,
                    kind: FailureKind::Unplaced,
                    error: "no".to_owned(),
                    put_back,
                },
            ),
            (
                Event::Added {
                    place: p,
                    token: k,
                    firing: None,
                },
                Entry::Added { place: p, token: k },
            ),
            (
                Event::Removed {
                    place: p,
                    token: k,
                    firing: None,
                },
                Entry::Removed { place: p, token: k },
            ),
            (
                Event::Mutated {
                    place: p,
                    token: k,
                    firing: None,
                },
                Entry::Mutated { place: p, token: k },
            ),
        ];
        for (event, entry) in &pairs {
            assert_eq!(Entry::from_event(event).as_ref(), Some(entry), "{event:?}");
        }
        let nested_id: NetId = NetBuilder::new().build().expect("an empty net").id();
        let ignored = [
            Event::Switched {
                transition: t,
                switched_on: false,
            },
            Event::ParamChanged {
                name: "rate".to_owned(),
            },
            Event::Resynced,
            Event::Nested {
                place: p,
                token: k,
                net: String::new(),
                nested_id,
                event: Box::new(pairs[0].0.clone()),
            },
        ];
        for event in &ignored {
            assert_eq!(Entry::from_event(event), None, "{event:?}");
        }
    }

    #[test]
    fn a_model_fed_entries_equals_the_model_fed_events() {
        for run in [traffic_run(), parcel_run(), kitchen_run(), approval_run()] {
            let (mut by_event, mut by_entry) = (run.start.clone(), run.start.clone());
            assert!(
                run.events
                    .iter()
                    .any(|e| matches!(e, Event::Launched { .. }))
            );
            for event in &run.events {
                by_event.apply(event);
                if let Some(entry) = Entry::from_event(event) {
                    by_entry.apply_entry(&entry);
                }
                assert_eq!(by_entry, by_event, "{event:?}");
                by_event.tick(ms(70));
                by_entry.tick(ms(70));
            }
        }
        // The parcel run has every kind of firing event and outside change,
        // and the traffic light a token read.
        let kinds: Vec<&str> = parcel_run()
            .events
            .iter()
            .map(|e| match e {
                Event::Launched { .. } => "launched",
                Event::Landed { .. } => "landed",
                Event::Failed { .. } => "failed",
                Event::Added { .. } => "added",
                Event::Removed { .. } => "removed",
                Event::Mutated { .. } => "mutated",
                _ => "other",
            })
            .collect();
        for kind in [
            "launched", "landed", "failed", "added", "removed", "mutated",
        ] {
            assert!(kinds.contains(&kind), "{kind} in {kinds:?}");
        }
        assert!(traffic_run().events.iter().any(|e| matches!(
            e,
            Event::Launched { tokens, .. } if tokens.iter().flatten().any(|t| t.does == Does::Read)
        )));
    }

    #[test]
    fn the_corrections_set_the_count_and_the_flight_with_no_hit() {
        let run = traffic_run();
        let mut a = run.start.clone();
        let (place, transition) = (PlaceId::new(1), TransitionId::new(0));
        a.apply_entry(&Entry::Count { place, count: 4 });
        let p = a.place(place).unwrap();
        assert_eq!((p.count, p.pulse, p.ember), (4, 0.0, 0.0));
        a.apply_entry(&Entry::InFlight {
            transition,
            on: true,
        });
        let t = a.transition(transition).unwrap();
        assert_eq!((t.in_flight, t.pulse, t.ember), (true, 1.0, 0.0));
        assert_eq!(a.firings(), 0, "no firing");
        a.apply_entry(&Entry::InFlight {
            transition,
            on: false,
        });
        assert!(!a.transition(transition).unwrap().in_flight);
    }

    #[test]
    fn the_standing_state_advances_as_the_model_does_with_and_without_a_ring_that_drops() {
        for run in [traffic_run(), parcel_run(), kitchen_run(), approval_run()] {
            let entries = entries_of(&run);
            let mut live = run.start.clone();
            let mut standing = live.standing_state();
            assert_eq!(standing.to_delta(), live.standing(), "the walk is shared");
            let mut states = vec![standing.clone()];
            let mut ring = EventLog::new(Some(3), None, live.standing_state());
            let mut all = EventLog::new(None, None, live.standing_state());
            for (seq, entry) in entries.iter().enumerate() {
                live.apply_entry(entry);
                standing.advance(entry);
                assert_eq!(standing, live.standing_state(), "{entry:?}");
                states.push(standing.clone());
                ring.push(entry.clone(), seq as u64, ms(seq as u64));
                all.push(entry.clone(), seq as u64, ms(seq as u64));
                // The ring's base is the state its oldest kept entry starts
                // from, and the base advanced by what is kept is the state
                // that stands.
                assert_eq!(ring.base(), &states[ring.first() as usize]);
                let mut kept = ring.base().clone();
                for logged in ring.iter() {
                    kept.advance(&logged.entry);
                }
                assert_eq!(kept, live.standing_state());
            }
            assert_eq!(all.dropped(), 0);
            assert_eq!(all.base(), &states[0]);
            assert!(ring.dropped() > 0);
        }
    }

    #[test]
    fn the_ring_drops_past_its_entry_limit_and_a_player_on_it_starts_from_the_base() {
        let run = parcel_run();
        let entries = entries_of(&run);
        let mut live = run.start.clone();
        let mut log = EventLog::new(Some(4), None, live.standing_state());
        let mut after = Vec::new();
        for (seq, entry) in entries.iter().take(10).enumerate() {
            live.apply_entry(entry);
            after.push(live.standing_state());
            log.push(entry.clone(), seq as u64, ms(10 * seq as u64));
        }
        assert_eq!((log.len(), log.dropped(), log.first()), (4, 6, 6));
        assert_eq!(log.entry_limit(), Some(4));
        assert!(log.get(5).is_none() && log.get(10).is_none());
        assert_eq!(log.get(6).map(|l| l.seq), Some(6));
        assert_eq!(log.iter().map(|l| l.seq).collect::<Vec<_>>(), [6, 7, 8, 9]);
        assert_eq!(
            log.base(),
            &after[5],
            "the state the oldest kept starts from"
        );

        let mut player = EventPlayer::new(
            &log,
            &run.grid,
            ActivitySettings::default(),
            ms(300),
            EventPlayer::CHECKPOINT_EVERY,
        );
        assert_eq!((player.first(), player.len()), (6, 4));
        // At its first index the player stands on the base, moved on by
        // that entry, and so at every index after.
        for index in 6..10 {
            assert_eq!(
                player.at(index).standing_state(),
                after[index as usize],
                "{index}"
            );
        }
        assert_eq!(player.at(0).standing_state(), after[6], "clamped");
        // A ring of one keeps one, and an empty log plays its base.
        let empty = EventLog::new(Some(0), None, after[3].clone());
        assert_eq!(empty.entry_limit(), Some(1));
        let mut player = EventPlayer::new(&empty, &run.grid, ActivitySettings::default(), ms(1), 1);
        assert_eq!(player.at(5).standing_state(), after[3]);
    }

    #[test]
    fn position_at_finds_the_first_entry_at_or_after_a_position() {
        let mut log = EventLog::new(Some(4), None, Standing::default());
        let entry = Entry::Mutated {
            place: PlaceId::new(0),
            token: TokenId::new(0),
        };
        for seq in [1, 2, 3, 3, 5, 8] {
            log.push(entry.clone(), seq, Duration::ZERO);
        }
        // Kept: 3, 3, 5 and 8 at absolute indices 2 to 5.
        assert_eq!(log.first(), 2);
        assert_eq!(log.position_at(0), Some(2), "before the oldest kept");
        assert_eq!(log.position_at(3), Some(2));
        assert_eq!(log.position_at(4), Some(4));
        assert_eq!(log.position_at(8), Some(5));
        assert_eq!(log.position_at(9), None, "past the end");
        let player = EventPlayer::new(&log, &empty_grid(), ActivitySettings::default(), ms(1), 1);
        assert_eq!(player.position_at(4), Some(4));
        assert_eq!(player.get(4).map(|l| l.seq), Some(5));
    }

    /// The model after the entry at `index` of `log`, folded straight from
    /// its base with no checkpoint.
    fn straight(
        log: &EventLog,
        grid: &Grid,
        settings: &ActivitySettings,
        dwell: Duration,
        index: u64,
    ) -> Activity {
        let mut a = log.base().model_on(grid, settings.clone());
        for k in log.first()..=index {
            if k > 0 {
                a.tick(dwell);
            }
            a.apply_entry(&log.get(k).expect("kept").entry);
        }
        a
    }

    #[test]
    fn a_player_at_any_index_equals_a_straight_fold_with_the_same_dwell() {
        let run = traffic_run();
        let mut log = EventLog::new(None, None, run.start.standing_state());
        for (seq, entry) in entries_of(&run).into_iter().enumerate() {
            log.push(entry, seq as u64, ms(1000 * seq as u64));
        }
        let n = log.len() as u64;
        assert!(n > 12, "{n}");
        let settings = ActivitySettings::default();
        let dwell = ms(300);
        let mut player = EventPlayer::new(&log, &run.grid, settings.clone(), dwell, 4);
        assert_eq!((player.dwell(), player.checkpoint_every()), (dwell, 4));
        for index in [n - 1, 3, 3, 4, 9, 0, 7, 6, n - 2, 8, 1] {
            let fold = straight(&log, &run.grid, &settings, dwell, index);
            let a = player.at(index);
            assert_eq!(
                (levels(a), a.freshness()),
                (levels(&fold), fold.freshness()),
                "{index}"
            );
            assert_eq!(a.firings(), fold.firings());
        }
        // A new dwell or new settings fold anew.
        player.set_dwell(ms(50));
        let fold = straight(&log, &run.grid, &settings, ms(50), 9);
        assert_eq!(levels(player.at(9)), levels(&fold));
        let mut firings = settings.clone();
        firings.pulse.clock = Clock::Firings;
        player.set_settings(firings.clone());
        let fold = straight(&log, &run.grid, &firings, ms(50), 9);
        assert_eq!(levels(player.at(9)), levels(&fold));
        assert_eq!(player.settings(), &firings);
    }

    #[test]
    fn between_two_entries_the_wall_layers_decay_by_one_dwell_and_the_firings_clock_by_none() {
        let mut light = build_traffic_light().expect("it builds");
        light.net.record_events(true);
        let grid = grid_of(&light.net);
        let start = Activity::from_net(&light.net, ActivitySettings::default());
        let mut events = Vec::new();
        assert!(fire_and_wait(&mut light.net, None).landed(), "Change fires");
        light.net.put(light.waiting, "Taxi".to_owned());
        drain(&mut light.net, &mut events);
        let mut log = EventLog::new(None, None, start.standing_state());
        // A minute apart on the wall clock, which the replay does not see.
        for (seq, event) in events.iter().enumerate() {
            let entry = Entry::from_event(event).expect("an entry");
            log.push(entry, seq as u64, Duration::from_secs(60 * seq as u64));
        }
        // The step's launch and landing, then the car.
        assert_eq!(log.len(), 3);
        let change = light.change;
        let dwell = ms(150);
        let wall = ActivitySettings::default();
        let mut player = EventPlayer::new(&log, &grid, wall.clone(), dwell, 256);
        let shown = player.at(1).transition(change).unwrap();
        assert_eq!(shown.pulse, 1.0, "the entry shown is at full brightness");
        let next = player.at(2).transition(change).unwrap();
        let dt = dwell.as_secs_f32();
        assert!((next.pulse - shown.pulse * wall.pulse.decay(Clock::Wall, dt)).abs() < 1e-6);
        assert!((next.ember - shown.ember * wall.ember.decay(Clock::Wall, dt)).abs() < 1e-6);
        assert_eq!(player.at(2).firings(), 1, "the car is no firing");

        let mut firings = ActivitySettings::default();
        firings.pulse.clock = Clock::Firings;
        firings.ember.clock = Clock::Firings;
        player.set_settings(firings);
        let shown = player.at(1).transition(change).unwrap();
        let next = player.at(2).transition(change).unwrap();
        assert_eq!((next.pulse, next.ember), (shown.pulse, shown.ember));
        let lamp = light.light.id();
        assert_eq!(
            player.at(2).place(lamp).map(|p| p.pulse),
            player.at(1).place(lamp).map(|p| p.pulse)
        );
    }

    #[test]
    fn a_player_follows_a_log_as_it_grows_drops_and_is_cleared() {
        let run = parcel_run();
        let entries = entries_of(&run);
        let mut live = run.start.clone();
        let mut log = EventLog::new(Some(6), None, live.standing_state());
        let settings = ActivitySettings::default();
        let push = |log: &mut EventLog, live: &mut Activity, k: usize| {
            live.apply_entry(&entries[k]);
            log.push(entries[k].clone(), k as u64, ms(k as u64));
        };
        for k in 0..4 {
            push(&mut log, &mut live, k);
        }
        let mut player = EventPlayer::new(&log, &run.grid, settings.clone(), ms(100), 2);
        player.at(3);
        for k in 4..15 {
            push(&mut log, &mut live, k);
        }
        player.follow(&log);
        assert_eq!((player.first(), player.len()), (9, 6));
        assert_eq!(
            (9..15).map(|i| player.get(i).cloned()).collect::<Vec<_>>(),
            log.iter().cloned().map(Some).collect::<Vec<_>>()
        );
        assert_eq!(player.at(14).standing_state(), live.standing_state());
        // Cleared: every entry gone, the base the state that stands, and
        // the indices go on.
        log.clear(live.standing_state());
        assert_eq!((log.len(), log.first()), (0, 15));
        push(&mut log, &mut live, 15);
        player.follow(&log);
        assert_eq!((player.first(), player.len()), (15, 1));
        assert_eq!(player.at(15).standing_state(), live.standing_state());
        // Another log, begun later than this one dropped to, starts afresh.
        let other = EventLog::new(None, None, Standing::default());
        player.follow(&other);
        assert!(player.is_empty());
        assert_eq!(player.first(), 0);
    }

    #[test]
    fn a_standing_state_keeps_a_transition_in_flight_until_its_last_firing_ends() {
        let run = kitchen_run();
        let cook = TransitionId::new(0);
        let entries: Vec<Entry> = run.events.iter().filter_map(Entry::from_event).collect();
        let kinds: Vec<(&str, u64)> = entries
            .iter()
            .map(|entry| match entry {
                Entry::Launched { firing, .. } => ("launched", firing.get()),
                Entry::Landed { firing, .. } => ("landed", firing.get()),
                _ => ("other", 0),
            })
            .collect();
        assert_eq!(
            kinds,
            [
                ("launched", 2),
                ("landed", 1),
                ("launched", 3),
                ("landed", 3),
                ("landed", 2),
                ("launched", 4),
                ("landed", 4),
            ],
            "the first launched before the log, landing out of launch order"
        );
        let flights = [true, true, true, true, false, true, false];
        // The firing in flight at the start known by its id, as the model
        // read it off the net, or by its transition alone, as a host that
        // reads only that much puts it.
        let by_id = run.start.standing_state();
        let by_transition = Standing::new(by_id.counts().iter().copied(), [cook]);
        assert_ne!(by_id, by_transition);
        for mut standing in [by_id, by_transition] {
            assert!(standing.is_in_flight(cook));
            for (entry, in_flight) in entries.iter().zip(flights) {
                standing.advance(entry);
                assert_eq!(standing.is_in_flight(cook), in_flight, "{entry:?}");
                assert_eq!(standing.in_flight() == [cook], in_flight);
            }
        }
        // A landing of a firing it does not know, with none known only by
        // its transition, ends no other.
        let mut standing = Standing::default();
        standing.advance(&entries[0]);
        standing.advance(&entries[3]);
        assert!(standing.is_in_flight(cook));
    }

    #[test]
    fn the_standing_state_worked_back_through_entries_is_the_one_they_started_from() {
        for run in [traffic_run(), parcel_run(), kitchen_run()] {
            // Every run of entries, from each start, ending anywhere: the
            // state after them, worked back, is the state they began on.
            // The corrections at the end name counts the run did not lead
            // to, so they are left out here and tried on their own below.
            let entries: Vec<Entry> = run.events.iter().filter_map(Entry::from_event).collect();
            let mut states = vec![run.start.standing_state()];
            for entry in &entries {
                let mut next = states.last().expect("a state").clone();
                next.advance(entry);
                states.push(next);
            }
            // From every start, a firing in flight there included.
            let mut tried = 0;
            for from in 0..entries.len() {
                for to in from..=entries.len() {
                    assert_eq!(
                        states[to].worked_back(&entries[from..to]),
                        states[from],
                        "{from}..{to}"
                    );
                    tried += 1;
                }
            }
            assert!(tried > entries.len(), "{tried}");
        }
        // A correction of a flight was the other way before; one of a count
        // keeps the count.
        let (place, transition) = (PlaceId::new(0), TransitionId::new(0));
        let after = Standing::new([(place, 3)], [transition]);
        let back = after.worked_back(&[
            Entry::Count { place, count: 3 },
            Entry::InFlight {
                transition,
                on: true,
            },
        ]);
        assert_eq!(back, Standing::new([(place, 3)], []));
    }

    /// Worked back through a desk's reservations, launches and a cancelling,
    /// the standing state is the one the entries began on: a launch of a
    /// firing reserved back to its reservation, and a cancelled reservation
    /// back to a reservation. The entries cannot tell a reservation from a
    /// firing in flight when the failure that ends it is among them and its
    /// reservation is not, so those runs are left out, and that one is
    /// undone to a firing in flight.
    #[test]
    fn the_standing_state_worked_back_through_reservations_is_the_one_they_started_from() {
        let run = approval_run();
        let entries: Vec<Entry> = run.events.iter().filter_map(Entry::from_event).collect();
        let kinds: Vec<&str> = entries
            .iter()
            .map(|entry| match entry {
                Entry::Reserved { .. } => "reserved",
                Entry::Launched { tokens: None, .. } => "launched from its reservation",
                Entry::Landed { .. } => "landed",
                Entry::Failed {
                    kind: FailureKind::Cancelled,
                    ..
                } => "cancelled",
                _ => "other",
            })
            .collect();
        assert_eq!(
            kinds,
            [
                "reserved",
                "launched from its reservation",
                "landed",
                "launched from its reservation",
                "landed",
                "reserved",
                "cancelled"
            ]
        );
        let mut states = vec![run.start.standing_state()];
        for entry in &entries {
            let mut next = states.last().expect("a state").clone();
            next.advance(entry);
            states.push(next);
        }
        let cancelled = entries.len() - 1;
        let unknowable = |from: usize, to: usize| from == cancelled && to > cancelled;
        for from in 0..entries.len() {
            for to in from..=entries.len() {
                if unknowable(from, to) {
                    continue;
                }
                assert_eq!(
                    states[to].worked_back(&entries[from..to]),
                    states[from],
                    "{from}..{to}"
                );
            }
        }
        // The reservation before the model, known by its id, is not in
        // flight, and its launch puts it there.
        let (reserved, launched) = (&states[3], &states[4]);
        assert_eq!(reserved.reserved.len(), 1);
        assert!(reserved.in_flight().is_empty());
        assert!(launched.reserved.is_empty());
        assert_eq!(launched.in_flight().len(), 1);
        let undone = states[cancelled + 1].worked_back(&entries[cancelled..]);
        assert_eq!(undone.in_flight().len(), 1, "taken for a firing in flight");
    }

    #[test]
    fn index_at_finds_the_last_entry_at_or_before_a_moment_and_none_before_the_first() {
        let mut log = EventLog::new(Some(4), None, Standing::default());
        let entry = Entry::Mutated {
            place: PlaceId::new(0),
            token: TokenId::new(0),
        };
        for seq in [1, 2, 3, 3, 5, 8] {
            log.push(entry.clone(), seq, Duration::ZERO);
        }
        // Kept: 3, 3, 5 and 8 at absolute indices 2 to 5.
        assert_eq!(log.index_at(2), None, "before the oldest kept");
        assert_eq!(log.index_at(3), Some(3), "the last of two at a moment");
        assert_eq!(log.index_at(4), Some(3));
        assert_eq!(log.index_at(7), Some(4));
        assert_eq!(log.index_at(100), Some(5));
        let player = EventPlayer::new(&log, &empty_grid(), ActivitySettings::default(), ms(1), 1);
        assert_eq!(player.index_at(5), Some(4));
        assert_eq!(player.index_at(0), None);
        assert_eq!(
            EventLog::new(None, None, Standing::default()).index_at(9),
            None
        );
    }

    #[test]
    fn a_player_names_the_tokens_of_each_place_at_any_entry_with_the_looks_they_had() {
        let run = parcel_run();
        let looked = |token: TokenId| Look::new(&format!("token {}", token.get()), None, 200);
        // The roster at the start names the parcels received, as a host
        // reads them off the net.
        let mut start = Roster::default();
        start.set_place(
            PlaceId::new(0),
            (0..4).map(|n| (TokenId::new(n), Some(looked(TokenId::new(n))))),
        );
        let mut log =
            EventLog::new(Some(5), None, run.start.standing_state()).with_tokens(start.clone());
        let mut rosters = vec![start];
        for (seq, event) in run.events.iter().enumerate() {
            let Some(entry) = Entry::from_event(event) else {
                continue;
            };
            let put: Vec<(PlaceId, TokenId)> = match &entry {
                Entry::Landed { produced, .. } => placed(produced).collect(),
                Entry::Added { place, token } | Entry::Mutated { place, token } => {
                    vec![(*place, *token)]
                }
                _ => Vec::new(),
            };
            let looks: Vec<(PlaceId, TokenId, Look)> =
                put.into_iter().map(|(p, t)| (p, t, looked(t))).collect();
            let mut next = rosters.last().expect("a roster").clone();
            next.advance(&Logged {
                seq: seq as u64,
                at_ms: 0,
                entry: entry.clone(),
                looks: looks.clone(),
            });
            rosters.push(next);
            log.push_with(entry, seq as u64, ms(seq as u64), looks);
        }
        assert!(log.dropped() > 0, "the ring dropped entries");
        assert_eq!(
            log.base_tokens(),
            &rosters[log.first() as usize],
            "the base roster advanced"
        );
        let mut player = EventPlayer::new(&log, &run.grid, ActivitySettings::default(), ms(10), 2);
        assert_eq!(player.tokens_before_first(), &rosters[log.first() as usize]);
        for index in (log.first()..log.first() + log.len() as u64).rev() {
            assert_eq!(
                player.tokens_at(index),
                &rosters[index as usize + 1],
                "{index}"
            );
        }
        // The parcels sorted: names and looks moved with them.
        let last = player.tokens_at(u64::MAX).clone();
        assert!(last.places().count() > 0);
        for (place, tokens) in last.places() {
            for token in tokens {
                assert_eq!(last.look(place, token), Some(&looked(token)));
            }
        }
        assert!(player.before_first().place_count() > 0);
    }

    #[test]
    fn a_logs_bytes_count_its_entries_and_their_labels_and_follow_the_ring() {
        // A change of a token the base names none of: what drops leaves
        // the base's counts and roster as they were.
        let entry = || Entry::Mutated {
            place: PlaceId::new(0),
            token: TokenId::new(1),
        };
        let mut log = EventLog::new(Some(2), None, Standing::default());
        let empty = log.bytes();
        log.push(entry(), 0, Duration::ZERO);
        let one = log.bytes();
        assert!(one > empty);
        let label = "x".repeat(150);
        log.push_with(
            entry(),
            1,
            Duration::ZERO,
            vec![(
                PlaceId::new(0),
                TokenId::new(1),
                Look::new(&label, None, 200),
            )],
        );
        assert!(log.bytes() >= one + 150, "the label counts");
        log.push(entry(), 2, Duration::ZERO);
        log.push(entry(), 3, Duration::ZERO);
        assert_eq!(log.bytes(), one + (one - empty), "the labelled one dropped");
        log.clear(Standing::default());
        assert_eq!(log.bytes(), empty);
    }

    #[test]
    fn a_landings_note_counts_among_its_bytes() {
        let landed = |note: Option<&str>| Logged {
            seq: 1,
            at_ms: 0,
            entry: Entry::Landed {
                firing: FiringId::new(1),
                transition: TransitionId::new(0),
                produced: Vec::new(),
                note: note.map(str::to_owned),
            },
            looks: Vec::new(),
        };
        let note = "x".repeat(150);
        assert_eq!(
            landed(Some(&note)).bytes(),
            landed(None).bytes() + 150,
            "the note counts"
        );
    }

    #[test]
    fn a_log_whose_indices_end_at_the_largest_u64_plays_to_its_last_entry() {
        // Reading refuses a log this far on, so it is set here by hand.
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let net = b.build().expect("the net builds");
        let mut log = EventLog::new(None, None, Standing::default());
        log.dropped = u64::MAX - 2;
        let look = Look::new("last", None, 200);
        for seq in 0..3 {
            let token = TokenId::new(seq);
            let entry = Entry::Added {
                place: inbox.id(),
                token,
            };
            log.push_with(
                entry,
                seq,
                Duration::ZERO,
                vec![(inbox.id(), token, look.clone())],
            );
        }
        assert_eq!(log.index_at(2), Some(u64::MAX));
        assert_eq!(log.position_at(2), Some(u64::MAX));
        let mut player =
            EventPlayer::new(&log, &grid_of(&net), ActivitySettings::default(), ms(1), 1);
        for index in [u64::MAX, 0, u64::MAX - 1, u64::MAX] {
            let expected = (index.max(u64::MAX - 2) - (u64::MAX - 3)) as usize;
            assert_eq!(
                player.at(index).place(inbox.id()).map(|p| p.count),
                Some(expected),
                "{index}"
            );
            assert_eq!(player.tokens_at(index).tokens(inbox.id()).len(), expected);
        }
        assert_eq!(
            player.tokens_at(u64::MAX).look(inbox.id(), TokenId::new(2)),
            Some(&look)
        );
        player.follow(&log);
        assert_eq!((player.first(), player.len()), (u64::MAX - 2, 3));
        assert_eq!(player.index_at(9), Some(u64::MAX));
    }

    #[test]
    fn entries_and_logged_entries_are_eq() {
        fn eq<T: Eq>() {}
        eq::<Entry>();
        eq::<Logged>();
        eq::<Standing>();
    }

    #[test]
    fn a_file_name_shares_the_records_stem() {
        let start = std::time::UNIX_EPOCH + Duration::from_millis(1_792_499_696_789);
        let dated = EventLog::new(None, Some(start), Standing::default());
        assert_eq!(dated.start_unix_ms(), Some(1_792_499_696_789));
        assert_eq!(
            dated.file_name("parcel"),
            "parcel-20261020-123456.events.json"
        );
        let undated = EventLog::new(None, None, Standing::default());
        assert_eq!(undated.file_name("parcel"), "parcel-undated.events.json");
        assert_eq!(undated.file_name("a/b"), "a_b-undated.events.json");
        let record = |start_unix_ms| {
            let mut record = crate::Record::new(empty_grid(), ms(100));
            record.start_unix_ms = start_unix_ms;
            record
        };
        for (log, record) in [
            (&dated, record(Some(1_792_499_696_789))),
            (&undated, record(None)),
        ] {
            assert_eq!(
                log.file_name("Traffic light").strip_suffix(".events.json"),
                record
                    .file_name("Traffic light")
                    .strip_suffix(".record.json")
            );
        }
    }

    #[cfg(feature = "serde")]
    #[test]
    fn a_log_round_trips_as_json_in_the_cores_form() {
        let run = parcel_run();
        // An entry's JSON is the core's for the same event, a launch's time
        // aside, which the entry's own time stands for.
        for event in &run.events {
            let entry = Entry::from_event(event).expect("an entry");
            let mut core = serde_json::to_value(event).unwrap();
            if let Some(fields) = core.as_object_mut() {
                fields.remove("launched_at");
            }
            assert_eq!(serde_json::to_value(&entry).unwrap(), core);
        }
        // What the run has none of reads back as it was written too.
        let (firing, transition) = (FiringId::new(2), TransitionId::new(0));
        let noted = Entry::Landed {
            firing,
            transition,
            produced: Vec::new(),
            note: Some("sorted at hub 2".to_owned()),
        };
        assert_eq!(
            serde_json::to_string(&noted).unwrap(),
            r#"{"event":"landed","firing":2,"transition":0,"produced":[],"note":"sorted at hub 2"}"#
        );
        for entry in [
            noted,
            Entry::Launched {
                firing,
                transition,
                tokens: Some(
                    [Does::Take, Does::Read, Does::Inhibit]
                        .into_iter()
                        .enumerate()
                        .map(|(arc, does)| InputToken {
                            arc,
                            place: PlaceId::new(3),
                            id: TokenId::new(arc as u64),
                            does,
                        })
                        .collect(),
                ),
                times: None,
            },
            Entry::Failed {
                firing,
                transition,
                kind: FailureKind::PlacementFunction,
                error: "panicked: no arc fits".to_owned(),
                put_back: Vec::new(),
            },
            Entry::Failed {
                firing,
                transition,
                kind: FailureKind::NetFunction,
                error: "its wait failed".to_owned(),
                put_back: Vec::new(),
            },
            Entry::Failed {
                firing,
                transition,
                kind: FailureKind::TokenCopy,
                error: "RuntimeError: the coat would not copy".to_owned(),
                put_back: Vec::new(),
            },
            Entry::Failed {
                firing,
                transition,
                kind: FailureKind::ParameterCopy,
                error: "panicked: the recipe would not copy".to_owned(),
                put_back: Vec::new(),
            },
            Entry::Failed {
                firing,
                transition,
                kind: FailureKind::Unplaced,
                error: "refused".to_owned(),
                put_back: Vec::new(),
            },
            Entry::Failed {
                firing,
                transition,
                kind: FailureKind::Cancelled,
                error: "dropped".to_owned(),
                put_back: vec![PlacedToken {
                    arc: 0,
                    place: PlaceId::new(3),
                    id: TokenId::new(1),
                }],
            },
            Entry::Failed {
                firing,
                transition,
                kind: FailureKind::TimedOut,
                error: "late".to_owned(),
                put_back: Vec::new(),
            },
            Entry::Failed {
                firing,
                transition,
                kind: FailureKind::DeadlinePassed,
                error: "past its deadline".to_owned(),
                put_back: Vec::new(),
            },
        ] {
            let value = serde_json::to_value(&entry).unwrap();
            assert_eq!(serde_json::from_value::<Entry>(value).unwrap(), entry);
        }
        // A Python net's copy of a token that failed is saved by its own
        // word, not as its transition function's.
        let copied = Entry::Failed {
            firing,
            transition,
            kind: FailureKind::TokenCopy,
            error: "RuntimeError: the coat would not copy".to_owned(),
            put_back: Vec::new(),
        };
        let text = serde_json::to_string(&copied).unwrap();
        assert!(text.contains(r#""kind":"token_copy""#), "{text}");
        assert_eq!(serde_json::from_str::<Entry>(&text).unwrap(), copied);
        // A log saved while a failure's kind could be `"body"` does not load.
        let failed = Entry::Failed {
            firing,
            transition,
            kind: FailureKind::TransitionFunction,
            error: "refused".to_owned(),
            put_back: Vec::new(),
        };
        let text = serde_json::to_string(&failed).unwrap();
        assert!(text.contains(r#""kind":"transition_function""#), "{text}");
        assert_eq!(serde_json::from_str::<Entry>(&text).unwrap(), failed);
        let old = text.replace("transition_function", "body");
        assert!(serde_json::from_str::<Entry>(&old).is_err(), "{old}");
        let start = std::time::UNIX_EPOCH + Duration::from_millis(1_792_499_696_789);
        let red = petritype::style::Rgb(200, 30, 40);
        let mut tokens = Roster::default();
        tokens.set_place(
            PlaceId::new(4),
            [(TokenId::new(4), Some(Look::new("fleet", Some(red), 200)))],
        );
        let mut log =
            EventLog::new(Some(8), Some(start), run.start.standing_state()).with_tokens(tokens);
        for (seq, entry) in entries_of(&run).into_iter().enumerate() {
            let looks = match &entry {
                Entry::Mutated { place, token } => {
                    vec![(*place, *token, Look::new("changed", Some(red), 200))]
                }
                _ => Vec::new(),
            };
            log.push_with(entry, seq as u64, ms(37 * seq as u64), looks);
        }
        assert!(log.dropped() > 0 && !log.base().counts().is_empty());
        let mut text = Vec::new();
        log.write_json(&mut text).expect("it writes");
        let back = EventLog::read_json(text.as_slice()).expect("and reads back");
        assert_eq!(back, log);
        let text = String::from_utf8(text).expect("JSON is text");
        assert!(!text.contains('\n'), "on one line");
        assert!(
            text.contains(r#"{"event":"count","place":0,"count":0}"#),
            "{text}"
        );
        assert!(text.contains(r#""event":"in_flight""#), "{text}");
        assert!(text.contains(r##""fill":"#c81e28""##), "{text}");
        assert!(!text.contains(r#""looks":[]"#), "no looks left out: {text}");
        // A log written before the looks and the roster reads with none.
        let mut old: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        old.as_object_mut().expect("an object").remove("tokens");
        let read = EventLog::read_json(old.to_string().as_bytes()).expect("reads");
        assert!(read.base_tokens().is_empty());
    }

    /// A reservation's entry, and the launch of a firing reserved, are the
    /// core's events in its form, but for the times and the launch's value:
    /// the launch has no `tokens`. A standing state and a roster with a
    /// firing reserved read back as they were written, and a state naming a
    /// firing both in flight and reserved is refused.
    #[cfg(feature = "serde")]
    #[test]
    fn a_reservation_and_its_launch_are_written_in_the_cores_form() {
        let run = approval_run();
        let mut written = Vec::new();
        for event in &run.events {
            let entry = Entry::from_event(event).expect("an entry");
            let mut core = serde_json::to_value(event).unwrap();
            if let Some(fields) = core.as_object_mut() {
                for time in ["reserved_at", "launched_at", "launch_value"] {
                    fields.remove(time);
                }
            }
            let value = serde_json::to_value(&entry).unwrap();
            assert_eq!(value, core);
            assert_eq!(
                serde_json::from_value::<Entry>(value.clone()).unwrap(),
                entry
            );
            written.push(value.to_string());
        }
        assert!(
            written[0].starts_with(r#"{"event":"reserved","firing":"#)
                && written[0].contains("tokens"),
            "{}",
            written[0]
        );
        assert!(
            written[1].starts_with(r#"{"event":"launched","firing":"#)
                && !written[1].contains("tokens"),
            "{}",
            written[1]
        );
        // Mid-run, the first firing reserved and known by its id.
        let mut standing = run.start.standing_state();
        let mut roster = Roster::default();
        for event in &run.events[..3] {
            let entry = Entry::from_event(event).expect("an entry");
            standing.advance(&entry);
            roster.advance(&Logged {
                seq: 0,
                at_ms: 0,
                entry,
                looks: Vec::new(),
            });
        }
        let text = serde_json::to_string(&standing).unwrap();
        assert!(text.contains(r#""reserved":[["#), "{text}");
        assert_eq!(serde_json::from_str::<Standing>(&text).unwrap(), standing);
        let both = r#"{"counts":[],"in_flight":[0],"firings":[[1,0]],"reserved":[[1,0]]}"#;
        assert!(serde_json::from_str::<Standing>(both).is_err());
        let mut reserved = Roster::default();
        reserved.set_place(PlaceId::new(0), [(TokenId::new(9), None)]);
        reserved.advance(&Logged {
            seq: 0,
            at_ms: 0,
            entry: Entry::Reserved {
                firing: FiringId::new(5),
                transition: TransitionId::new(0),
                tokens: vec![InputToken {
                    arc: 0,
                    place: PlaceId::new(0),
                    id: TokenId::new(9),
                    does: Does::Take,
                }],
                times: None,
            },
            looks: Vec::new(),
        });
        let text = serde_json::to_string(&reserved).unwrap();
        assert!(text.contains(r#""reserved":[[5,0,"#), "{text}");
        assert_eq!(serde_json::from_str::<Roster>(&text).unwrap(), reserved);
        assert_eq!(
            serde_json::from_str::<Roster>(&serde_json::to_string(&roster).unwrap()).unwrap(),
            roster
        );
    }
}
