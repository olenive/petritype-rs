//! The keys that the library gives a token at a place that holds nets
//! (`rules/nets-inside-nets.md` 24 and 25): `quiescent`, true when every net
//! the token carries is quiescent, and `completed`, true when every one that
//! declares completion criteria meets them, and absent where none does. Here is
//! what both share, and what is judged of one net for the first; the
//! [`completion`](crate::completion) module judges one for the second.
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
//! - a change of whether a place's nets are autonomous, and a function taken
//!   on from a net that was replaced, change no token and are told by no event,
//!   so they mark the transitions whose filter reads a key of the library's
//!   ([`Net::quiescence_changed`]);
//! - a key that rests on external state, on a function that failed or on a
//!   function taken on, which returns with nothing told, holds for its piece
//!   of work alone ([`Verdict::of_this_work`]), and so does the answer
//!   that read it.

use std::any::Any;
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::error::{Panicked, PathStep};
use crate::ids::{NetId, PlaceId, TokenId, TransitionId};
use crate::keys::{KeyInfo, KeyKind};
use crate::net::Net;
use crate::place::{Look, PlaceMeta};

/// A key that the library gives a token that carries nets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum NetKey {
    Quiescent,
    Completed,
}

impl NetKey {
    /// Each, in the order a state lists them.
    pub(crate) const ALL: [NetKey; 2] = [NetKey::Quiescent, NetKey::Completed];

    pub(crate) const fn name(self) -> &'static str {
        match self {
            NetKey::Quiescent => "quiescent",
            NetKey::Completed => "completed",
        }
    }

    /// The key of this name, which the library keeps at every place that holds
    /// nets.
    pub(crate) fn named(name: &str) -> Option<NetKey> {
        NetKey::ALL.into_iter().find(|key| key.name() == name)
    }

    /// The key, as the keys of a place list it.
    pub(crate) const fn info(self) -> &'static KeyInfo {
        const fn listed(key: NetKey) -> KeyInfo {
            KeyInfo {
                name: key.name(),
                kind: KeyKind::Bool,
                optional: matches!(key, NetKey::Completed),
            }
        }
        const QUIESCENT: &KeyInfo = &listed(NetKey::Quiescent);
        const COMPLETED: &KeyInfo = &listed(NetKey::Completed);
        match self {
            NetKey::Quiescent => QUIESCENT,
            NetKey::Completed => COMPLETED,
        }
    }

    /// The key of `value`, a token of the place `meta` describes, each path in it
    /// beginning at the token `at` its place.
    pub(crate) fn of_value(
        self,
        meta: &PlaceMeta,
        value: &dyn Any,
        at: (PlaceId, TokenId),
    ) -> Verdict {
        match self {
            NetKey::Quiescent => quiescence_of(meta, value, at),
            NetKey::Completed => crate::completion::completion_of(meta, value, at),
        }
    }

    /// [`of_value`](NetKey::of_value), for something that `takes` only some of its
    /// values: where it takes true and false alike, whether the key is there at all
    /// is told without working it out.
    pub(crate) fn read(
        self,
        meta: &PlaceMeta,
        value: &dyn Any,
        at: (PlaceId, TokenId),
        takes: Takes,
    ) -> Verdict {
        if takes.yes != takes.no {
            return self.of_value(meta, value, at);
        }
        let absent =
            self == NetKey::Completed && !crate::completion::any_criteria(meta.nested, value);
        Verdict {
            value: (!absent).then_some(true),
            ..Verdict::default()
        }
    }

    /// The key's value, `None` where it is absent ([`of_value`](NetKey::of_value)).
    pub(crate) fn value_of(self, meta: &PlaceMeta, value: &dyn Any) -> Option<bool> {
        self.of_value(meta, value, (PlaceId(0), TokenId(0))).value
    }
}

/// Which values of a [`NetKey`] a part of a filter accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Takes {
    pub(crate) yes: bool,
    pub(crate) no: bool,
    pub(crate) absent: bool,
}

impl Takes {
    pub(crate) fn takes(self, value: Option<bool>) -> bool {
        match value {
            Some(true) => self.yes,
            Some(false) => self.no,
            None => self.absent,
        }
    }
}

impl PlaceMeta {
    /// The key `name` of the tokens of the place, if they have one: a key
    /// the place declares, or one of the library's at a place that holds nets.
    pub(crate) fn key_info(&self, name: &str) -> Option<&KeyInfo> {
        if let Some(key) = self.net_key(name) {
            return Some(key.info());
        }
        self.keys.as_ref().and_then(|keys| keys.info(name))
    }

    /// The key of this name that the library gives the tokens of the place: not
    /// one which a place that holds no nets declares.
    pub(crate) fn net_key(&self, name: &str) -> Option<NetKey> {
        self.nested.and_then(|_| NetKey::named(name))
    }
}

/// What of a net could not be judged as one of the library's keys was worked
/// out, because a designer's function panicked
/// ([`FailureInside`](crate::FailureInside)).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Unjudged {
    /// Whether this transition is enabled: a guard, a filter, a key or a binding
    /// function panicked.
    #[non_exhaustive]
    Transition {
        /// The transition, of that net.
        id: TransitionId,
        /// Its name.
        name: String,
    },
    /// Whether the net meets a completion criterion: its filter panicked.
    #[non_exhaustive]
    Criterion {
        /// The place the criterion names, a place of that net.
        place: PlaceId,
        /// The place's name: for a port, the port's.
        name: String,
        /// For a port, the name of its subnet place.
        subnet: Option<String>,
    },
}

impl std::fmt::Display for Unjudged {
    /// `transition "Drain oil"`, or `the completion criterion on "Returned"`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unjudged::Transition { name, .. } => write!(f, "transition {name:?}"),
            Unjudged::Criterion { name, subnet, .. } => {
                f.write_str("the completion criterion on ")?;
                f.write_str(&crate::completion::on_place(name, subnet.as_deref()))
            }
        }
    }
}

/// What could not be judged of a net as one of the library's keys was worked out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NotJudged {
    /// The way down to its net from the net asked.
    pub(crate) path: Vec<PathStep>,
    /// That net.
    pub(crate) net: NetId,
    pub(crate) what: Unjudged,
    /// What the function panicked with.
    pub(crate) error: Panicked,
}

/// One of the library's keys, of a net or of a token.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Verdict {
    /// Its value, `None` where it is absent.
    pub(crate) value: Option<bool>,
    /// Whether it holds for the piece of work under way alone: it rests on
    /// external state, on a function that failed, or on a function taken on
    /// from a net that was replaced, which returns with no change told.
    pub(crate) of_this_work: bool,
    /// Where it is false only because a designer's function failed, the first
    /// that did.
    pub(crate) failure: Option<NotJudged>,
}

impl Verdict {
    pub(crate) fn of(value: bool) -> Verdict {
        Verdict {
            value: Some(value),
            ..Verdict::default()
        }
    }

    /// Whether it is false whatever a function that failed would have said.
    pub(crate) fn is_no(&self) -> bool {
        self.value == Some(false) && self.failure.is_none()
    }

    /// The verdict of all of `verdicts`, each worked out as it is come to: true
    /// where each is. One that is false for certain ends the look; a function that
    /// failed does not, since another may make its answer unneeded.
    pub(crate) fn of_all(verdicts: impl IntoIterator<Item = Verdict>) -> Verdict {
        let mut all = Verdict::of(true);
        for mut verdict in verdicts {
            all.of_this_work |= verdict.of_this_work;
            if verdict.is_no() {
                return Verdict {
                    of_this_work: all.of_this_work,
                    ..verdict
                };
            }
            if let Some(failure) = verdict.failure.take() {
                all.failure.get_or_insert(failure);
            }
        }
        all.value = Some(all.failure.is_none());
        all
    }

    /// This, of the net called `name` of the token `at` its place.
    pub(crate) fn of_token(mut self, (place, token): (PlaceId, TokenId), name: &str) -> Verdict {
        if let Some(failure) = &mut self.failure {
            // An arc reads the whole subnet of a subnet place.
            let step = match crate::place::is_whole_subnet(token) {
                true => PathStep::Subnet { place },
                false => PathStep::Token {
                    place,
                    token,
                    net: name.to_owned(),
                },
            };
            failure.path.insert(0, step);
        }
        self
    }
}

/// The parts of a [`Verdict`] that a walk of the nets inside gathers.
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
    /// One that is switched off is not enabled. In a
    /// [driven](crate::NetBuilder::autonomous) net, and in every net inside it,
    /// only the program fires, so an enabled transition there does not count,
    /// and a firing under way there does.
    ///
    /// False where a guard, a filter or a binding function panics as the
    /// transitions are judged and nothing else keeps the net from being
    /// quiescent. The panic goes no further: a fire, a step or a run that
    /// meets it reports it.
    ///
    /// The net is judged from itself inward: that it stands in a driven place
    /// of a net around it changes nothing here.
    ///
    /// A net that is quiescent has not necessarily reached its goal: one
    /// that is stuck for want of a token can be quiescent too. A token that
    /// carries nets says the same of them by its key `quiescent`, which the
    /// filter of an arc and a query read ([`filter`](crate::filter)).
    pub fn is_quiescent_deep(&self) -> bool {
        let _work = self.begin_need();
        self.quiescence(false).value == Some(true)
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
    pub(crate) fn quiescence(&self, driven: bool) -> Verdict {
        if self.is_under_way() {
            return Verdict {
                // The return of a function taken on is told by no change.
                of_this_work: !self.summary().taken_on.is_empty(),
                ..Verdict::of(false)
            };
        }
        let mut walk = Walk::default();
        let enabled = !driven && self.any_enabled(&mut Vec::new(), &mut walk);
        Verdict {
            value: Some(!enabled && walk.failure.is_none()),
            of_this_work: walk.of_this_work,
            failure: walk.failure.filter(|_| !enabled),
        }
    }

    /// Whether a transition is enabled here or in a net inside that is in no
    /// driven place, `path` leading here from the net asked. One that cannot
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
                        what: Unjudged::Transition {
                            id: TransitionId::of(self.family(), index),
                            name: slot.name.clone(),
                        },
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
            if slot.meta.window.is_some() || !slot.meta.autonomous {
                continue;
            }
            let place = PlaceId(index as u32);
            if let Some(subnet) = &slot.subnet {
                path.push(PathStep::Subnet { place });
                let enabled = subnet.net().any_enabled(path, walk);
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
    /// reads a key of the library's, since a completion criterion may read whether
    /// a net is quiescent, through a window those of the subnet too, and
    /// has the net around do the same for what stands around this one.
    pub(crate) fn quiescence_changed(&mut self, place: PlaceId) {
        self.observation.quiescence_untold();
        self.kept.mark_net_keys(place);
        let Some(meta) = self.places.get(place.0 as usize).map(|slot| &slot.meta) else {
            return;
        };
        let (window, port) = (meta.window, meta.port);
        if port {
            self.kept.note_net_key_port(place);
        }
        if let Some(window) = window
            && let Some(subnet) = self.subnet(window.subnet)
        {
            subnet
                .kept
                .mark_from_around(window.port, crate::kept::AtAPort::NetKeys);
        }
        if let Some(window) = window {
            self.whole_subnet_changed(window.subnet);
        }
    }
}

/// The key `quiescent` of `value`, a token of the place `meta` describes, `at` its
/// place: whether every net it carries is quiescent, true for a token that
/// carries none.
fn quiescence_of(meta: &PlaceMeta, value: &dyn Any, at: (PlaceId, TokenId)) -> Verdict {
    let nets = meta.nested.map(|nested| (nested.nets)(value));
    let driven = !meta.autonomous;
    Verdict::of_all(nets.into_iter().flatten().map(|(name, net)| {
        if net.copied_under_way {
            return Verdict::of(false);
        }
        net.quiescence(driven).of_token(at, name)
    }))
}
