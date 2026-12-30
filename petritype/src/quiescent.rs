//! Whether a net is quiescent, and the key `quiescent` of a token that
//! carries nets (`rules/nets-inside-nets.md` 24).
//!
//! A net is quiescent when, in it and in every net inside it at any depth, no
//! transition is enabled and no firing is under way. Whether a firing is under
//! way is read from the net's kept [`Summary`](crate::summary::Summary), which
//! asks no designer's function. Whether a transition is enabled is read from
//! each net's kept answers ([`Net::kept_enabled`]), and only where nothing is
//! under way, so that a designer's function is asked only where what it says
//! decides.
//!
//! A token's key is worked out as a filter, a query or a state comes to the
//! token, and kept by nobody but the answer of a transition whose filter read
//! it. Three things keep that answer right:
//!
//! - a change of a net inside marks the transitions around with an arc on
//!   the token's place, as for any filter;
//! - a change of a stepping rule, and a function taken on from a net that
//!   was replaced, change no token and are told by no event, so they mark the
//!   transitions whose filter reads the key ([`Net::quiescence_changed`]);
//! - a key that rests on external state, on a function that failed or on a
//!   function taken on, which returns with nothing told, holds for its piece
//!   of work alone ([`Quiescence::of_this_work`]), and so does the answer
//!   that read it.

use std::any::Any;
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::error::{Panicked, PathStep};
use crate::ids::{NetId, PlaceId, TokenId, TransitionId};
use crate::keys::{KeyInfo, KeyKind};
use crate::nested::Stepping;
use crate::net::Net;
use crate::place::{Look, PlaceMeta, PlaceSlot};

/// The name of the key, which the library keeps at every place that holds
/// nets.
pub(crate) const QUIESCENT: &str = "quiescent";

/// The key, as the keys of a place list it.
pub(crate) const QUIESCENT_KEY: KeyInfo = KeyInfo {
    name: QUIESCENT,
    kind: KeyKind::Bool,
    optional: false,
};

impl PlaceMeta {
    /// The key `name` of the tokens of the place, if they have one: a key
    /// the place declares, or `quiescent` at a place that holds nets.
    pub(crate) fn key_info(&self, name: &str) -> Option<&KeyInfo> {
        if self.gives_quiescent(name) {
            return Some(&QUIESCENT_KEY);
        }
        self.keys.as_ref().and_then(|keys| keys.info(name))
    }

    /// Whether `name` is the key `quiescent` that the library gives the
    /// tokens of the place: not a key of that name which a place that holds
    /// no nets declares.
    pub(crate) fn gives_quiescent(&self, name: &str) -> bool {
        self.nested.is_some() && name == QUIESCENT
    }
}

/// A transition in a net that could not be judged as the net's quiescence
/// was worked out, because a guard, a filter, a key or a binding function
/// panicked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NotJudged {
    /// The way down to its net from the net asked.
    pub(crate) path: Vec<PathStep>,
    /// That net.
    pub(crate) net: NetId,
    pub(crate) transition: TransitionId,
    pub(crate) name: String,
    /// What the function panicked with.
    pub(crate) error: Panicked,
}

/// Whether a net, or every net of a token, is quiescent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Quiescence {
    pub(crate) quiescent: bool,
    /// Whether it holds for the piece of work under way alone: it rests on
    /// external state, on a function that failed, or on a function taken on
    /// from a net that was replaced, which returns with no change told.
    pub(crate) of_this_work: bool,
    /// Where it is not quiescent only because a designer's function failed,
    /// the first transition that could not be judged.
    pub(crate) failure: Option<NotJudged>,
}

/// The parts of a [`Quiescence`] that a walk of the nets inside gathers.
#[derive(Default)]
struct Walk {
    of_this_work: bool,
    failure: Option<NotJudged>,
}

impl Net {
    /// Whether this net is quiescent (`rules/nets-inside-nets.md` 24): in it
    /// and in every net inside it, at any depth, no transition is enabled and
    /// no firing is under way.
    ///
    /// A firing is under way while it is in flight, reserved or between
    /// tries, and while a function it abandoned still runs, as far as the net
    /// has heard: a function's return is told by the next call that lands
    /// ([`catch_up`](Net::catch_up)).
    ///
    /// A timed transition that is enabled counts although it is not yet due.
    /// One that is switched off is not enabled. In the nets of a
    /// [passive](Stepping::Passive) place, and in every net inside them, only
    /// the program fires, so an enabled transition there does not count, and a
    /// firing under way there does. The other three stepping rules decide only
    /// the order of the firings, so they count alike here.
    ///
    /// False where a guard, a filter or a binding function panics as the
    /// transitions are judged and nothing else keeps the net from being
    /// quiescent. The panic goes no further: a fire, a step or a run that
    /// meets it reports it.
    ///
    /// The net is judged from itself inward: that it stands in a passive place
    /// of a net around it changes nothing here.
    ///
    /// A net that is quiescent has not necessarily reached its goal: one
    /// that is stuck for want of a token can be quiescent too. A token that
    /// carries nets says the same of them by its key `quiescent`, which the
    /// filter of an arc and a query read ([`filter`](crate::filter)).
    pub fn is_quiescent_deep(&self) -> bool {
        let _work = self.begin_need();
        self.quiescence(false).quiescent
    }

    /// Whether a firing is under way here or in a net inside, at any depth:
    /// in flight, reserved or between tries, or its abandoned function still
    /// runs, as far as the net has heard.
    pub(crate) fn is_under_way(&self) -> bool {
        let summary = self.summary();
        summary.is_under_way()
            || !summary.abandoned.is_empty()
            || summary.taken_on.iter().any(|watch| !watch.released())
    }

    /// Whether this net is quiescent, in a place that takes no turn where
    /// `driven`: then an enabled transition does not count, here or inside.
    pub(crate) fn quiescence(&self, driven: bool) -> Quiescence {
        let summary = self.summary();
        if summary.is_under_way() || !summary.abandoned.is_empty() {
            return Quiescence::default();
        }
        if self.is_under_way() {
            return Quiescence {
                of_this_work: true,
                ..Quiescence::default()
            };
        }
        let mut walk = Walk::default();
        let enabled = !driven && self.any_enabled(&mut Vec::new(), &mut walk);
        Quiescence {
            quiescent: !enabled && walk.failure.is_none(),
            of_this_work: walk.of_this_work,
            failure: walk.failure.filter(|_| !enabled),
        }
    }

    /// Whether a transition is enabled here or in a net inside that is in no
    /// passive place, `path` leading here from the net asked. One that cannot
    /// be judged is noted in `walk`, the first of them, and the search goes on:
    /// an enabled transition decides whatever another function would have said.
    fn any_enabled(&self, path: &mut Vec<PathStep>, walk: &mut Walk) -> bool {
        for (index, slot) in self.transitions.iter().enumerate() {
            walk.of_this_work |= slot.external.is_some();
            match catch_unwind(AssertUnwindSafe(|| self.kept_enabled(index))) {
                Ok(true) => return true,
                Ok(false) => {}
                Err(payload) => {
                    walk.of_this_work = true;
                    walk.failure.get_or_insert_with(|| NotJudged {
                        path: path.clone(),
                        net: self.id,
                        transition: TransitionId::of(self.family(), index),
                        name: slot.name.clone(),
                        error: crate::kept::panicked(payload),
                    });
                }
            }
        }
        if !self.holds_nets {
            return false;
        }
        for (index, slot) in self.places.iter().enumerate() {
            // A window's tokens are its subnet's, and found there.
            if slot.meta.window.is_some() || slot.meta.stepping == Stepping::Passive {
                continue;
            }
            let place = PlaceId(index as u32);
            if let Some(subnet) = &slot.subnet {
                path.push(PathStep::Subnet { place });
                let enabled = subnet.net.any_enabled(path, walk);
                path.pop();
                if enabled {
                    return true;
                }
                continue;
            }
            let Some(nested) = slot.meta.nested else {
                continue;
            };
            // A token whose nets are known to have nothing enabled until
            // they change is passed over.
            let known = slot.tokens.to_look_at(Look::Readiness);
            let positions: Vec<usize> = match known {
                Some(arrivals) => {
                    let found = arrivals.into_iter().filter_map(|at| slot.tokens.find(at));
                    let mut found: Vec<usize> = found.collect();
                    found.sort_unstable();
                    found
                }
                None => (0..slot.tokens.len()).collect(),
            };
            for at in positions {
                let (token, value) = &slot.tokens[at];
                let value: &dyn Any = &**value;
                for (name, inner) in (nested.nets)(value) {
                    path.push(PathStep::Token {
                        place,
                        token: *token,
                        net: name.to_owned(),
                    });
                    let enabled = inner.any_enabled(path, walk);
                    path.pop();
                    if enabled {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// Notes that the nets the tokens of `place` carry may have come to be
    /// quiescent, or no longer to be, with no token changed and nothing told:
    /// marks the answers of the transitions with an arc there whose filter
    /// reads the key `quiescent`, through a window those of the subnet too, and
    /// has the net around do the same for what stands around this one.
    pub(crate) fn quiescence_changed(&mut self, place: PlaceId) {
        self.observation.quiescence_untold();
        self.kept.mark_quiescent(place);
        let Some(meta) = self.places.get(place.0 as usize).map(|slot| &slot.meta) else {
            return;
        };
        let (window, port) = (meta.window, meta.port);
        if port {
            self.kept.note_quiescent_port(place);
        }
        if let Some(window) = window
            && let Some(subnet) = self.places[window.subnet.0 as usize].subnet.as_deref_mut()
        {
            subnet.net.kept.mark_quiescent(window.port);
        }
    }
}

/// Whether every net that `value`, a token of the place `meta` describes,
/// carries is quiescent: the token's key `quiescent`, true for a token that
/// carries none, each path in it beginning at `token` in `place`.
pub(crate) fn of_value(
    meta: &PlaceMeta,
    value: &dyn Any,
    (place, token): (PlaceId, TokenId),
) -> Quiescence {
    let mut all = Quiescence {
        quiescent: true,
        ..Quiescence::default()
    };
    let Some(nested) = meta.nested else {
        return all;
    };
    let driven = meta.stepping == Stepping::Passive;
    for (name, net) in (nested.nets)(value) {
        if net.copied_under_way {
            return Quiescence::default();
        }
        let one = net.quiescence(driven);
        all.of_this_work |= one.of_this_work;
        all.quiescent &= one.quiescent;
        match one.failure {
            None if !one.quiescent => {
                all.failure = None;
                return all;
            }
            None => {}
            Some(mut failure) => {
                let net = name.to_owned();
                failure
                    .path
                    .insert(0, PathStep::Token { place, token, net });
                all.failure.get_or_insert(failure);
            }
        }
    }
    all
}

/// Whether every net that `value`, a token of the place `meta` describes,
/// carries is quiescent ([`of_value`]).
pub(crate) fn all_quiescent(meta: &PlaceMeta, value: &dyn Any) -> bool {
    of_value(meta, value, (PlaceId(0), TokenId(0))).quiescent
}

/// The key of the token at `at` of `slot`, the slot that holds the tokens of
/// `place` ([`of_value`]).
pub(crate) fn of_token(slot: &PlaceSlot, at: usize, place: PlaceId) -> Quiescence {
    let (token, value) = &slot.tokens[at];
    of_value(&slot.meta, &**value, (place, *token))
}
