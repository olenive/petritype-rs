//! The one ordered check of a write from outside a firing
//! (`rules/from-outside.md` 2): a call of the program's, an erased
//! [`Command`](crate::Command) or a control's that puts tokens into a place,
//! takes them out or replaces them.
//!
//! An accepted write is checked whole before anything changes, each
//! designer's function asked once. A refused one asks nothing more, and
//! tells every reason that holds, the first leading
//! ([the reasons of a refused write](crate::NetError#the-reasons-of-a-refused-write)).
//!
//! A write that names no place of the net is told that alone, before this
//! check. A parameter and a switch have one reason each, so they need none:
//! no scope lends a net that a firing holds, so nothing else holds beside
//! it. A transition function's writes into a net it holds are judged by its
//! firing ([`CarriedNet`](crate::CarriedNet)).

use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::encapsulated::Shield;
use crate::error::{
    Carried, CarrierNames, EncapsulatedRefusal, KeyFault, KeyRefused, NetError, Panicked, PathStep,
};
use crate::ids::{FiringId, PlaceId, TokenId, TransitionId};
use crate::index::KeyValues;
use crate::keys::not_finite;
use crate::net::{CheckedToken, Net, slot_of};
use crate::place::{ErasedToken, PlaceMeta};
use crate::transition::UnderWay;

/// A write of tokens from outside a firing, for [`Net::judge_outside`].
pub(crate) struct OutsideWrite {
    /// The place, one of the net's.
    pub(crate) place: PlaceId,
    /// What the write is, as [`NetError::EncapsulatedNet`] says it.
    pub(crate) act: &'static str,
    /// The tokens it gives, in order.
    pub(crate) given: Vec<ErasedToken>,
    /// The type name to blame for one of another type than the place's.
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

/// The encapsulated nets around the net written to, each by its name, the
/// nearest first.
type Around = Vec<String>;

/// A net on the way down from a carried net to one inside it, borrowed from
/// the walk that goes there.
#[derive(Clone, Copy)]
struct Way<'a> {
    net: &'a Net,
    /// The step that led here, and the net it was taken from; `None` for the
    /// carried net itself.
    from: Option<(&'a PathStep, &'a Way<'a>)>,
}

impl Way<'_> {
    /// The steps from the carried net to here.
    fn steps(&self) -> Vec<PathStep> {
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
}

/// What carries a net a write would bring in or send away.
#[derive(Clone, Copy)]
struct Carrier<'a> {
    place: PlaceId,
    /// The token, and the net's name in it; `None` for a token given.
    token: Option<(TokenId, &'a str)>,
}

impl Net {
    /// The tokens `write` gives, each with its key values worked out for it
    /// to land with, or, refused, its first reason telling the others.
    pub(crate) fn admit_outside(&self, write: OutsideWrite) -> Result<Vec<CheckedToken>, NetError> {
        let around = || {
            std::iter::successors(self.live_shield(), |shield| shield.outer.clone())
                .map(|shield| shield.name.clone())
                .collect()
        };
        let (tokens, reasons) = self.judge_outside(write, around);
        NetError::first_of(reasons)?;
        Ok(tokens)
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
        tokens: Option<Vec<Box<dyn std::any::Any + Send + Sync>>>,
        around: &[&Net],
    ) -> Vec<NetError> {
        let write = OutsideWrite {
            place,
            act: crate::encapsulated::ADD,
            unread: usize::from(tokens.is_none()),
            given: tokens.map_or_else(Vec::new, crate::place::store_all),
            found: crate::command::ERASED,
            leaving: Leaving::None,
        };
        let around = || {
            around
                .iter()
                .filter(|net| net.is_encapsulated())
                .map(|net| net.display_name())
                .collect()
        };
        self.judge_outside(write, around).1
    }

    /// The tokens `write` gives with their key values, and every reason it
    /// is refused for, in the order of `rules/from-outside.md` 2, none for
    /// one that lands. `around` names the encapsulated nets around this one.
    fn judge_outside(
        &self,
        write: OutsideWrite,
        around: impl FnOnce() -> Around,
    ) -> (Vec<CheckedToken>, Vec<NetError>) {
        let OutsideWrite {
            place,
            act,
            given,
            found,
            unread,
            leaving,
        } = write;
        let meta = &self.places[place.0 as usize].meta;
        let mut reasons = Vec::new();
        let adding = given.len() + unread;

        // What is given: the type of each token, the keys of each, then the
        // nets each carries. One of another type has no keys, and its nets
        // cannot be read.
        let fitting: Vec<ErasedToken> = given
            .into_iter()
            .filter(|token| {
                // `(**token).type_id()`: the inner `dyn Any`'s type, not the
                // `Arc`'s, as in [`insert_erased`](Net::insert_erased).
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
        let tokens: Vec<CheckedToken> = fitting
            .into_iter()
            .map(|token| {
                let keys = self.each_key(place, meta, &*token, &mut reasons);
                (token, keys)
            })
            .collect();
        let carried: Vec<Vec<(&str, &Net)>> = match meta.nested {
            Some(nested) => tokens
                .iter()
                .map(|(token, _)| (nested.nets)(&**token))
                .collect(),
            None => Vec::new(),
        };
        for nets in &carried {
            self.reach_reasons(place, nets, &mut |reason| reasons.push(reason));
        }

        // What the net's definition does not let in. A control's write is
        // from inside the net.
        if !self.inside {
            if self.is_encapsulated() && !meta.port {
                reasons.push(self.shut(&meta.name, act, EncapsulatedRefusal::NotAPort));
            }
            for net in around() {
                reasons.push(self.shut(&meta.name, act, EncapsulatedRefusal::Around { net }));
            }
        }

        // The place as it stands: a token it does not hold, or else its
        // capacity or its minimum, never both. The tokens found there leave
        // it, whatever else is asked for.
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
            self.check_room(place, adding, leaving.len())
                .and_then(|()| self.check_minimum(place, leaving.len(), adding))
                .err()
        }));

        // What a firing holds: the subnet of a port, each token the write
        // takes out, each net it would bring in, and each net of a token it
        // takes out.
        if let Some(window) = meta.window {
            reasons.extend(
                self.holding_subnet(window.subnet)
                    .into_iter()
                    .map(|(_, held)| held),
            );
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
        drop(carried);
        (tokens, reasons)
    }

    /// The key values of `value` for `place`, each key asked once whatever
    /// another answers; the refusal of each that cannot be read is added to
    /// `reasons`, in the order the keys are declared.
    fn each_key(
        &self,
        place: PlaceId,
        meta: &PlaceMeta,
        value: &dyn std::any::Any,
        reasons: &mut Vec<NetError>,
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
                let refused = KeyRefused::new(self.id, place, name_of_place, name, why, None);
                reasons.push(NetError::from(refused));
            }
        }
        Some(values)
    }

    /// Adds to `reasons` a [`NetError::InFlight`] for each firing under way
    /// in `inner`, a net `carrier` carries, or in a net inside it, in the
    /// order the tree is walked. The walk is the one an accepted write
    /// makes, so that a token's nets are asked for no more often.
    fn busy(&self, inner: &Net, carrier: Carrier<'_>, reasons: &mut Vec<NetError>) {
        let way = Way {
            net: inner,
            from: None,
        };
        way.each_under_way(&mut |way, found| {
            let Found {
                transition,
                name,
                firing,
                state,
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
                firing,
                token: carrier.token.map(|(token, _)| token),
                net: named(inner),
            });
            reasons.push(NetError::InFlight {
                transition,
                name: name.to_owned(),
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
            .map(|(index, slot)| (TransitionId::of(self.id, index), slot))
            .filter(|(transition, _)| of(*transition))
            .flat_map(|(transition, slot)| {
                slot.flights.iter().map(move |flight| Found {
                    transition,
                    name: &slot.name,
                    firing: flight.id,
                    state: flight.under_way(),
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

impl Way<'_> {
    /// Calls `visit` with each firing under way here and in each net inside,
    /// at any depth, a net before those inside it, with the way to its net.
    fn each_under_way(&self, visit: &mut dyn FnMut(&Way<'_>, Found<'_>)) {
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
