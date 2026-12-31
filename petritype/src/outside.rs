//! The one ordered check of a write of tokens (`rules/from-outside.md` 2):
//! from outside a firing, a call of the program's, an erased
//! [`Command`](crate::Command) or a control's that puts tokens into a place,
//! takes them out or replaces them; and a transition function's into a net
//! its firing took, through a [`CarriedNet`](crate::CarriedNet)
//! (`rules/nets-inside-nets.md` 15).
//!
//! An accepted write is checked whole before anything changes, each
//! designer's function asked once. A refused one asks nothing more, and
//! tells every reason that holds, the first leading
//! ([the reasons of a refused write](crate::NetError#the-reasons-of-a-refused-write)).
//!
//! A write that names no place of the net, and one of a transition function
//! that may change nothing there, are told that alone, before this check. A
//! parameter and a switch have one reason each, so they need none: no scope
//! lends a net that a firing holds, so nothing else holds beside it.

use std::any::Any;
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::SystemTime;
use crate::encapsulated::{Hold, Shield};
use crate::error::{
    Carried, CarrierNames, EncapsulatedRefusal, KeyFault, KeyRefused, NetError, Panicked, PathStep,
};
use crate::ids::{FiringId, NetId, PlaceId, TokenId, TransitionId};
use crate::index::KeyValues;
use crate::keys::not_finite;
use crate::net::{CheckedToken, Net, slot_of};
use crate::place::{ErasedToken, PlaceMeta};
use crate::transition::UnderWay;

/// A write of tokens, for [`Net::judge_write`], beside the tokens it gives.
#[derive(Clone, Copy)]
pub(crate) struct TokenWrite {
    /// The place, one of the net's.
    pub(crate) place: PlaceId,
    /// What the write is, as [`NetError::EncapsulatedNet`] says it.
    pub(crate) act: &'static str,
    /// The type name to blame for a token given of another type than the
    /// place's.
    pub(crate) found: &'static str,
    /// How many more tokens it gives that could not be read at all, which
    /// the caller refuses: they count against the place's room.
    pub(crate) unread: usize,
    /// The tokens it takes out.
    pub(crate) leaving: Leaving,
}

/// Which tokens of the place a write takes out.
#[derive(Clone, Copy)]
pub(crate) enum Leaving {
    None,
    One(TokenId),
    /// The oldest, this many.
    Oldest(usize),
    All,
}

/// Who makes a write.
pub(crate) enum Writer<'a> {
    /// The program or a control, from outside a firing: the encapsulated
    /// nets around the net written to, each by its name, the nearest first,
    /// asked for where the write is not a control's.
    Outside(&'a dyn Fn() -> Vec<String>),
    /// The transition function of the firing that holds the net.
    Function {
        hold: &'a Hold,
        /// The input arc that handed it the net.
        arc: usize,
        /// The net, as its firing's records name it ([`Hold::written`]).
        at: (usize, usize),
    },
}

/// A net on the way down from a carried net to one inside it, borrowed from
/// the walk that goes there.
#[derive(Clone, Copy)]
pub(crate) struct Way<'a> {
    net: &'a Net,
    /// The step that led here, and the net it was taken from; `None` for the
    /// carried net itself.
    from: Option<(&'a PathStep, &'a Way<'a>)>,
}

impl<'a> Way<'a> {
    /// The way to `net` itself, a carried net.
    pub(crate) fn to(net: &'a Net) -> Way<'a> {
        Way { net, from: None }
    }
}

impl Way<'_> {
    /// The steps from the carried net to here.
    pub(crate) fn steps(&self) -> Vec<PathStep> {
        let mut steps = Vec::new();
        let mut at = self;
        while let Some((step, before)) = at.from {
            steps.push(step.clone());
            at = before;
        }
        steps.reverse();
        steps
    }

    /// The net the first step from the carried net leads to; the carried
    /// net itself where there is no step.
    fn first(&self) -> &Net {
        match self.from {
            Some((_, before)) if before.from.is_some() => before.first(),
            _ => self.net,
        }
    }
}

/// A firing under way, as [`Net::under_way_of`] finds it.
#[derive(Clone, Copy)]
pub(crate) struct Found<'a> {
    pub(crate) transition: TransitionId,
    pub(crate) name: &'a str,
    pub(crate) firing: FiringId,
    pub(crate) state: UnderWay,
    /// When it began, on the net's clock.
    pub(crate) reserved_at: SystemTime,
    /// What keeps a subnet that the firing read whole once it, or a try of it, has ended.
    pub(crate) kept: Option<crate::KeptBy>,
}

/// What carries a net a write would bring in or send away.
#[derive(Clone, Copy)]
struct Carrier<'a> {
    place: PlaceId,
    /// The token, and the net's name in it; `None` for a token given.
    token: Option<(TokenId, &'a str)>,
}

/// The names of those of the nets `around` one that are encapsulated.
pub(crate) fn encapsulated_names(around: &[&Net]) -> Vec<String> {
    let encapsulated = around.iter().filter(|net| net.is_encapsulated());
    encapsulated.map(|net| net.display_name()).collect()
}

impl Net {
    /// The tokens `given` by `write`, one from outside a firing, each with
    /// its key values worked out for it to land with, or, refused, its first
    /// reason telling the others.
    pub(crate) fn admit_outside(
        &self,
        write: TokenWrite,
        given: Vec<ErasedToken>,
    ) -> Result<Vec<CheckedToken>, NetError> {
        let (keys, reasons) = self.judge_outside(write, &given);
        NetError::first_of(reasons)?;
        Ok(given.into_iter().zip(keys).collect())
    }

    /// [`judge_write`](Net::judge_write) of a write from outside a firing.
    pub(crate) fn judge_outside(
        &self,
        write: TokenWrite,
        given: &[ErasedToken],
    ) -> (Vec<Option<KeyValues>>, Vec<NetError>) {
        let around = || self.shields_around();
        self.judge_write(write, &each_any(given), Writer::Outside(&around))
    }

    /// The encapsulated nets around this one, each by its name, the nearest
    /// first.
    pub(crate) fn shields_around(&self) -> Vec<String> {
        std::iter::successors(self.live_shield(), |shield| shield.outer.clone())
            .map(|shield| shield.name.clone())
            .collect()
    }

    /// The refusal of the write `act` at the place of `meta`, one of this
    /// encapsulated net that is not one of its ports, a port of a subnet
    /// place included. A control's write is from inside the net.
    pub(crate) fn not_a_port(&self, meta: &PlaceMeta, act: &'static str) -> Option<NetError> {
        (!self.inside && self.is_encapsulated() && !meta.port)
            .then(|| self.shut(&meta.name, act, EncapsulatedRefusal::NotAPort))
    }

    /// The refusal of the write `act` at the place of `meta`, one from
    /// outside a firing, by each of the encapsulated nets `around` this one.
    pub(crate) fn shut_around(
        &self,
        meta: &PlaceMeta,
        act: &'static str,
        around: &dyn Fn() -> Vec<String>,
    ) -> Vec<NetError> {
        if self.inside {
            return Vec::new();
        }
        let shut = |net| self.shut(&meta.name, act, EncapsulatedRefusal::Around { net });
        around().into_iter().map(shut).collect()
    }

    /// Every reason an [`extend`](Net::extend) of `place` with `tokens` is
    /// refused for, in order, `around` the nets around this one, the
    /// outermost last; none for one that would land. `None` for tokens is
    /// one that could not be read, whose own refusal is the caller's.
    /// Nothing is changed.
    ///
    /// Hidden: for the runner crate. No scope lends a net a firing holds
    /// (`rules/in-rust.md` 19), so no write of the library's reaches one, and
    /// an `inject` into one tells the hold beside its other reasons
    /// (PROTOCOL.md §12.3); so does one whose token does not decode.
    #[doc(hidden)]
    pub fn reasons_against_extend(
        &self,
        place: PlaceId,
        tokens: Option<Vec<Box<dyn Any + Send + Sync>>>,
        around: &[&Net],
    ) -> Vec<NetError> {
        let write = TokenWrite {
            place,
            act: crate::encapsulated::ADD,
            unread: usize::from(tokens.is_none()),
            found: crate::command::ERASED,
            leaving: Leaving::None,
        };
        let around = || encapsulated_names(around);
        let given = tokens.map_or_else(Vec::new, crate::place::store_all);
        self.judge_write(write, &each_any(&given), Writer::Outside(&around))
            .1
    }

    /// The key values of each of the tokens `given` by `write`, which
    /// `writer` makes, and every reason it is refused for, in the order of
    /// `rules/from-outside.md` 2, none for one that lands, whose keys are
    /// then one for each token.
    pub(crate) fn judge_write(
        &self,
        write: TokenWrite,
        given: &[&dyn Any],
        writer: Writer<'_>,
    ) -> (Vec<Option<KeyValues>>, Vec<NetError>) {
        let TokenWrite {
            place,
            act,
            found,
            unread,
            leaving,
        } = write;
        // Told alone, as a place that is not there is.
        if let Err(refused) = self.check_holds_tokens(place, crate::encapsulated::act_at(act)) {
            return (Vec::new(), vec![refused]);
        }
        let meta = &self.places[place.0 as usize].meta;
        let mut reasons = Vec::new();
        let adding = given.len() + unread;

        // What is given: the type of each token, the keys of each, then the
        // nets each carries. One of another type has no keys, and its nets
        // cannot be read.
        let fitting: Vec<&dyn Any> = given
            .iter()
            .copied()
            .filter(|token| {
                let fits = (**token).type_id() == meta.type_id;
                if !fits {
                    reasons.push(NetError::TypeMismatch {
                        place,
                        name: meta.name.clone(),
                        expected: meta.type_name,
                        found,
                        also: Box::default(),
                    });
                }
                fits
            })
            .collect();
        let carried: Vec<Vec<(&str, &Net)>> = match meta.nested {
            Some(nested) => fitting.iter().map(|token| (nested.nets)(*token)).collect(),
            None => Vec::new(),
        };
        // A token built round a stand-in is asked for no key: it fails the
        // firing as it lands.
        let stands_in = |at: usize| {
            matches!(writer, Writer::Function { .. })
                && carried
                    .get(at)
                    .is_some_and(|nets| nets.iter().any(|(_, net)| net.is_stand_in()))
        };
        let keys: Vec<Option<KeyValues>> = fitting
            .iter()
            .enumerate()
            .map(|(at, token)| {
                (!stands_in(at))
                    .then(|| self.each_key(place, meta, *token, &mut reasons))
                    .flatten()
            })
            .collect();
        for nets in &carried {
            self.reach_reasons(place, nets, &mut |reason| reasons.push(reason));
        }

        // What the net's definition does not let in.
        let removing = matches!(leaving, Leaving::One(_));
        reasons.extend(self.not_a_port(meta, act));
        // How many tokens the function put there and removed from there
        // before: the place is judged with them.
        let before = match writer {
            Writer::Outside(around) => {
                reasons.extend(self.shut_around(meta, act, around));
                (0, 0)
            }
            Writer::Function { hold, arc, at } => {
                let before = hold.written(at, place);
                reasons.extend(self.beyond_reach(
                    (hold, arc),
                    (meta, act),
                    (adding > 0, removing),
                    before,
                ));
                before
            }
        };

        // The place as it stands: a token it does not hold, or that the
        // function removed already, or else its capacity or its minimum,
        // never both. The tokens found there leave it, whatever else is
        // asked for. A function's writes are judged against the minimum as
        // its firing lands, on the whole of them.
        let slot = slot_of(&self.places, place);
        let there = |count: usize| -> Vec<TokenId> {
            slot.into_iter()
                .flat_map(|slot| slot.tokens.iter())
                .take(count)
                .map(|(token, _)| *token)
                .collect()
        };
        let (leaving, missing) = match leaving {
            Leaving::None => (Vec::new(), None),
            Leaving::All => (there(usize::MAX), None),
            Leaving::Oldest(count) => {
                let leaving = there(count);
                let few = (leaving.len() < count).then(|| NetError::TooFewTokens {
                    place,
                    name: meta.name.clone(),
                    holds: leaving.len(),
                    count,
                    also: Box::default(),
                });
                (leaving, few)
            }
            Leaving::One(token) => {
                if slot.is_some_and(|slot| slot.position(token).is_some()) {
                    (vec![token], None)
                } else {
                    let missing = NetError::NoSuchToken {
                        place,
                        name: meta.name.clone(),
                        token,
                        also: Box::default(),
                    };
                    (Vec::new(), Some(missing))
                }
            }
        };
        reasons.extend(missing.or_else(|| {
            match writer {
                Writer::Outside(_) => self
                    .check_room(place, adding, leaving.len())
                    .and_then(|()| self.check_minimum(place, leaving.len(), adding))
                    .err(),
                Writer::Function { hold, at, .. } => leaving
                    .iter()
                    .find(|token| hold.removed(at, place, **token))
                    .map(|token| NetError::RemovedAlready {
                        place,
                        name: meta.name.clone(),
                        token: *token,
                        also: Box::default(),
                    })
                    .or_else(|| {
                        if adding == 0 {
                            return None;
                        }
                        self.check_room_after(place, before, adding, leaving.len())
                            .err()
                    }),
            }
        }));

        // What a firing holds: the subnet of a port, each token the write
        // takes out, each net it would bring in, and each net of a token it
        // takes out.
        if let Some(window) = meta.window {
            reasons.extend(self.holding_subnet(window.subnet));
        }
        for &token in &leaving {
            if self.token_is_read(place, token) {
                reasons.extend(self.each_reader(place, token, act));
            }
        }
        let shared = self.clock.shared();
        for (_, inner) in carried.iter().flatten() {
            // A net that goes by this net's clock already is not affected.
            if !inner.goes_by(&shared) {
                let carrier = Carrier { place, token: None };
                self.busy(inner, carrier, &mut reasons);
            }
        }
        if let (Some(nested), Some(slot)) = (meta.nested, slot) {
            for &token in &leaving {
                let Some(at) = slot.position(token) else {
                    continue;
                };
                for (name, inner) in (nested.nets)(&*slot.tokens[at].1) {
                    let carrier = Carrier {
                        place,
                        token: Some((token, name)),
                    };
                    self.busy(inner, carrier, &mut reasons);
                }
            }
        }
        (keys, reasons)
    }

    /// [`each_key`] of `value` for `place`, the refusals added to `reasons`.
    pub(crate) fn each_key(
        &self,
        place: PlaceId,
        meta: &PlaceMeta,
        value: &dyn Any,
        reasons: &mut Vec<NetError>,
    ) -> Option<KeyValues> {
        let mut refused = Vec::new();
        let values = each_key(self.id, place, meta, value, &mut refused);
        reasons.extend(refused.into_iter().map(NetError::from));
        values
    }

    /// Adds to `reasons` a [`NetError::InFlight`] for each firing under way
    /// in `inner`, a net `carrier` carries, or in a net inside it, in the
    /// order the tree is walked. The walk is the one an accepted write
    /// makes, so that a token's nets are asked for no more often.
    fn busy(&self, inner: &Net, carrier: Carrier<'_>, reasons: &mut Vec<NetError>) {
        Way::to(inner).each_under_way(&mut |way, found| {
            let Found {
                transition,
                name,
                firing,
                state,
                ..
            } = found;
            let mut path = way.steps();
            let named = |net: &Net| (net.id, net.display_name());
            // The way down leaves by the token's place, where the token is
            // the net's; else by the carried net's own, or, where the firing
            // is in that net itself, by the place it would enter.
            let (first, deeper) = match &carrier.token {
                Some((token, net)) => {
                    path.insert(
                        0,
                        PathStep::Token {
                            place: carrier.place,
                            token: *token,
                            net: (*net).to_owned(),
                        },
                    );
                    (self.place_name(carrier.place), path.len() > 1)
                }
                None => match path.first() {
                    Some(step) => (inner.place_name(step.place()), path.len() > 1),
                    None => (self.place_name(carrier.place), false),
                },
            };
            let leads_by = match carrier.token {
                Some(_) => inner,
                None => way.first(),
            };
            let mut names =
                CarrierNames::new(first, named(way.net), deeper.then(|| named(leads_by)));
            names.carried = Some(Carried {
                token: carrier.token.map(|(token, _)| token),
                net: named(inner),
            });
            reasons.push(NetError::InFlight {
                transition,
                name: name.to_owned(),
                firing,
                path,
                reserved: state == UnderWay::Reserved,
                between_tries: state == UnderWay::BetweenTries,
                names: Some(Box::new(names)),
                also: Box::default(),
            });
        });
    }

    /// The firings of this net under way of the transitions `of` lets
    /// through, those in flight first, then those that wait, each in the
    /// order the transitions are declared and by id.
    pub(crate) fn under_way_of(&self, of: impl Fn(TransitionId) -> bool) -> Vec<Found<'_>> {
        let mut found: Vec<_> = self
            .transitions
            .iter()
            .enumerate()
            .filter(|(_, slot)| !slot.flights.is_empty())
            .map(|(index, slot)| (TransitionId::of(self.family(), index), slot))
            .filter(|(transition, _)| of(*transition))
            .flat_map(|(transition, slot)| {
                slot.flights.iter().map(move |flight| Found {
                    transition,
                    name: &slot.name,
                    firing: flight.id,
                    state: flight.under_way(),
                    reserved_at: flight.reserved_at,
                    kept: None,
                })
            })
            .collect();
        found.sort_by_key(|each| {
            let waits = each.state != UnderWay::InFlight;
            (waits, each.transition.0, each.firing.0)
        });
        found
    }
}

/// Each of `tokens`, to look at: the inner `dyn Any`, whose type is the
/// token's and not the `Arc`'s.
fn each_any(tokens: &[ErasedToken]) -> Vec<&dyn Any> {
    tokens.iter().map(|token| &**token as &dyn Any).collect()
}

impl Way<'_> {
    /// Calls `visit` with each firing under way here and in each net inside,
    /// at any depth, a net before those inside it, with the way to its net.
    pub(crate) fn each_under_way(&self, visit: &mut dyn FnMut(&Way<'_>, Found<'_>)) {
        for firing in self.net.under_way_of(|_| true) {
            visit(self, firing);
        }
        self.net.each_inside(&mut |inside| {
            Way {
                net: inside.net,
                from: Some((&inside.step, self)),
            }
            .each_under_way(visit);
        });
    }
}

impl Shield {
    /// `net` as the nearest encapsulated net around, `outer` the next.
    pub(crate) fn of(net: &Net, outer: Option<std::sync::Arc<Shield>>) -> Shield {
        Shield {
            name: net.display_name(),
            outer,
        }
    }
}

/// The key values of `value` for `place`, a place of the net `net`, each key asked
/// once whatever another answers; the refusal of each that cannot be read is added
/// to `refused`, in the order the keys are declared.
pub(crate) fn each_key(
    net: NetId,
    place: PlaceId,
    meta: &PlaceMeta,
    value: &dyn Any,
    refused: &mut Vec<KeyRefused>,
) -> Option<KeyValues> {
    let keys = meta.keys.as_ref()?;
    let mut values = Vec::with_capacity(keys.names.len());
    for (position, name) in keys.names.iter().enumerate() {
        let read = catch_unwind(AssertUnwindSafe(|| keys.value(position, value)));
        let fault = match read {
            Ok(read) => {
                let fault = not_finite(read.as_ref()).map(KeyFault::NotFinite);
                values.push(read);
                fault
            }
            Err(payload) => Some(KeyFault::Panicked(Panicked::from_payload(payload).message)),
        };
        if let Some(why) = fault {
            let name_of_place = meta.name.clone();
            refused.push(KeyRefused::new(net, place, name_of_place, name, why, None));
        }
    }
    Some(values)
}
