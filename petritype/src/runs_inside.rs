//! What a run until an instant goes by when it is asked of a net inside
//! another, on a clock that stands still (`rules/time.md` 26,
//! `rules/in-rust.md` 19): the run moves the clock of the whole tree, and
//! reaches none of the nets around its own, which the scope that lent it
//! holds. So a scope lends beside the net what is ahead in the nets around
//! ([`Around`]): whether a firing is in flight there, which holds the clock
//! where it is, and the first instant at which something is due there, past
//! which the run does not go; and how far the outermost net lets such a run
//! move the clock ([`HorizonForRunsInside`]).
//!
//! The nets around do not change while the scope lasts, but for those the
//! same scope lent beside the run's, the other nets of one token: each of
//! them tells what is ahead in it as each of its changes is whole.
//!
//! A scope looks only where such a run could move a clock: on one that stands
//! still, and that the outermost net lets one move. What is first due in the nets of a place is kept with its tokens
//! ([`Queue::first_due`](crate::place::Queue::first_due)), so that a scope
//! looks again only at the nets that changed since the last.

use std::any::Any;
use std::sync::{Arc, Mutex, PoisonError, Weak};

use crate::clock::{HorizonForRunsInside, SystemTime};
use crate::ids::{NetId, PlaceId};
use crate::net::Net;
use crate::place::{Arrival, ErasedToken};
use crate::summary::InFlight;

/// What is ahead in some nets of a tree, as far as a run that does nothing
/// there goes by it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Ahead {
    /// Whether a firing is in flight there.
    in_flight: bool,
    /// The first instant at which something is due there; not looked for
    /// where a firing is in flight.
    due: Option<SystemTime>,
}

impl Ahead {
    /// What is ahead in these nets and in those of `other`.
    fn and(self, other: Ahead) -> Ahead {
        Ahead {
            in_flight: self.in_flight || other.in_flight,
            due: first_of(self.due, other.due),
        }
    }
}

fn first_of(one: Option<SystemTime>, other: Option<SystemTime>) -> Option<SystemTime> {
    match (one, other) {
        (Some(one), Some(other)) => Some(one.min(other)),
        (one, other) => one.or(other),
    }
}

/// What a scope lends its nets of the nets around them, for a run until an
/// instant: kept by the scope, which each net lent holds a [`Weak`] to.
#[derive(Debug)]
pub(crate) struct Around {
    /// How far the outermost net lets a run of a net inside it move the clock,
    /// which nothing changes while the scope borrows that net.
    horizon: HorizonForRunsInside,
    /// What is ahead in the net the scope was opened on and the nets inside
    /// it, but for the nets lent.
    rest: Ahead,
    /// What is ahead in each net lent, as it last told, where the program can
    /// reach one while another runs: the scope lent several, or a scope
    /// around it did.
    lent: Option<Mutex<Vec<(NetId, Ahead)>>>,
    /// The net the scope was opened on and what the scope that lent it lent,
    /// where it is itself inside another.
    beyond: Option<(NetId, Weak<Around>)>,
}

impl Around {
    /// What is ahead in every net around `net`, one of those lent: `None`
    /// once a scope around has ended.
    fn of(&self, net: NetId) -> Option<Ahead> {
        let beside = self.lent.as_ref().map(|lent| {
            let lent = lent.lock().unwrap_or_else(PoisonError::into_inner);
            let others = lent.iter().filter(|(id, _)| *id != net);
            others.fold(Ahead::default(), |all, (_, each)| all.and(*each))
        });
        let beyond = match &self.beyond {
            Some((opened_on, around)) => around.upgrade()?.of(*opened_on)?,
            None => Ahead::default(),
        };
        Some(self.rest.and(beside.unwrap_or_default()).and(beyond))
    }

    /// Notes that `ahead` is what is ahead in `net` now, one of those lent,
    /// and so in the net the scope was opened on, which its own scope is told.
    fn tell(&self, net: NetId, ahead: Ahead) {
        let Some(lent) = &self.lent else {
            return;
        };
        let all = {
            let mut lent = lent.lock().unwrap_or_else(PoisonError::into_inner);
            match lent.iter_mut().find(|(id, _)| *id == net) {
                Some((_, was)) => *was = ahead,
                None => lent.push((net, ahead)),
            }
            lent.iter().fold(self.rest, |all, (_, each)| all.and(*each))
        };
        if let Some((opened_on, around)) = &self.beyond
            && let Some(around) = around.upgrade()
        {
            around.tell(*opened_on, all);
        }
    }
}

/// What a scope lends, left out of what is ahead around it.
#[derive(Debug, Clone, Copy)]
pub(crate) enum LentNets {
    /// The subnet of this place.
    Subnet(PlaceId),
    /// The nets of the token that arrived so in this place, which for a
    /// window is that port of the subnet at the place beside it.
    OfToken {
        place: PlaceId,
        arrival: Arrival,
        through: Option<PlaceId>,
    },
}

impl Net {
    /// What a scope opened on this net lends `lent` for a run until an
    /// instant ([`Around`]). `None` where no such run moves a clock: on one
    /// that moves by itself, where the outermost net lets none move it, and in a net that no scope lent, whose nets
    /// around nothing here reaches.
    pub(crate) fn around_lent(&self, lent: LentNets) -> Option<Arc<Around>> {
        let (horizon, around) = match self.clock.horizon() {
            Some(horizon) => (horizon, None),
            None => {
                let around = self.runs_around.as_ref()?.upgrade()?;
                (around.horizon, Some(around))
            }
        };
        if horizon == HorizonForRunsInside::NotAtAll || self.clock.rate() != Some(0.0) {
            return None;
        }
        let nets = self.nets_lent(lent);
        let flights = self.summary().flights;
        let lent_have = || nets.iter().map(|net| net.summary().flights).sum::<usize>();
        let around_is_in_flight = flights > 0 && flights > lent_have();
        let several = nets.len() > 1 || around.as_ref().is_some_and(|around| around.lent.is_some());
        let rest = if around_is_in_flight {
            Ahead {
                in_flight: true,
                due: None,
            }
        } else {
            Ahead {
                in_flight: false,
                due: self.first_due_but(Some(lent)).0,
            }
        };
        let lent = several.then(|| {
            let ahead = nets.iter().map(|net| (net.id, net.ahead()));
            Mutex::new(ahead.collect())
        });
        Some(Arc::new(Around {
            horizon,
            rest,
            lent,
            beyond: around.map(|around| (self.id, Arc::downgrade(&around))),
        }))
    }

    /// The nets `lent` says.
    fn nets_lent(&self, lent: LentNets) -> Vec<&Net> {
        match lent {
            LentNets::Subnet(place) => {
                let subnet = self.places[place.0 as usize].subnet.as_deref();
                subnet.map(|subnet| &subnet.net).into_iter().collect()
            }
            LentNets::OfToken {
                place,
                arrival,
                through,
            } => {
                let holder = match through {
                    Some(subnet) => self.places[subnet.0 as usize].subnet.as_deref(),
                    None => None,
                };
                let holder = holder.map_or(self, |subnet| &subnet.net);
                let slot = &holder.places[place.0 as usize];
                let value = slot.tokens.find(arrival).map(|at| &slot.tokens[at].1);
                match (slot.meta.nested, value) {
                    (Some(nested), Some(value)) => {
                        let value: &dyn Any = &**value;
                        let nets = (nested.nets)(value).into_iter();
                        nets.map(|(_, inner)| inner).collect()
                    }
                    _ => Vec::new(),
                }
            }
        }
    }

    /// What is ahead in this net and every net inside it.
    fn ahead(&self) -> Ahead {
        let in_flight = self.summary().flights > 0;
        Ahead {
            in_flight,
            due: (!in_flight).then(|| self.first_due_but(None).0).flatten(),
        }
    }

    /// Tells the nets a scope lent beside this one, once a change of it is
    /// whole, what is ahead in it now ([`Around`]).
    pub(crate) fn tell_ahead(&self) {
        if let Some(around) = &self.runs_around
            && let Some(around) = around.upgrade()
            && around.lent.is_some()
        {
            around.tell(self.id, self.ahead());
        }
    }

    /// The first instant at which anything is due in this net or in a net
    /// inside it, as [`next_due`](Net::next_due) says, but in the nets `but`
    /// says, and as last noted, asking no designer's function; and whether
    /// that stays so until the net changes. It does not
    /// where something there reads external state, whose recheck is set as it
    /// is asked, nor where a firing is under way, whose cancel may be asked
    /// from elsewhere.
    pub(crate) fn first_due_but(&self, but: Option<LentNets>) -> (Option<SystemTime>, bool) {
        let mut due = self.own_first_due();
        let mut stays = !self.kept.reads_external() && self.summary().is_at_rest();
        if !self.holds_nets {
            return (due, stays);
        }
        for (index, slot) in self.places.iter().enumerate() {
            // A window's tokens are its subnet's, and found there.
            if slot.meta.window.is_some() {
                continue;
            }
            let here = PlaceId(index as u32);
            if let Some(subnet) = &slot.subnet {
                let inside = match but {
                    Some(LentNets::Subnet(place)) if place == here => continue,
                    Some(LentNets::OfToken {
                        place,
                        arrival,
                        through: Some(through),
                    }) if through == here => Some(LentNets::OfToken {
                        place,
                        arrival,
                        through: None,
                    }),
                    _ => None,
                };
                let (inner, inner_stays) = subnet.net.first_due_but(inside);
                due = first_of(due, inner);
                stays &= inner_stays;
                continue;
            }
            let Some(nested) = slot.meta.nested else {
                continue;
            };
            let of_token = |value: &ErasedToken| {
                let value: &dyn Any = &**value;
                let nets = (nested.nets)(value).into_iter();
                nets.fold((None, true), |(due, stays), (_, inner)| {
                    let (inner, inner_stays) = inner.first_due_but(None);
                    (first_of(due, inner), stays && inner_stays)
                })
            };
            let left_out = match but {
                Some(LentNets::OfToken {
                    place,
                    arrival,
                    through: None,
                }) if place == here => Some(arrival),
                _ => None,
            };
            let (inner, inner_stays) = slot.tokens.first_due(left_out, &of_token);
            due = first_of(due, inner);
            stays &= inner_stays;
            for taken in &slot.taken {
                due = first_of(due, of_token(&taken.value).0);
                stays = false;
            }
        }
        (due, stays)
    }

    /// The first instant at which anything of this net's own is due, as last
    /// noted.
    fn own_first_due(&self) -> Option<SystemTime> {
        let wait = self.earliest_noted_wait();
        let recheck = self.earliest_recheck().map(|(at, _)| at);
        let deadline = self.earliest_deadline(InFlight::Every).map(|(at, _, _)| at);
        let tried = self.next_tries().into_iter().map(|(at, _, _)| at).min();
        first_of(first_of(wait, recheck), first_of(deadline, tried))
    }

    /// Checks what the places of this net keep of what is first due in their
    /// tokens' nets against what is due there, and panics where they differ.
    pub(crate) fn check_first_due(&self) {
        for slot in &self.places {
            let Some(nested) = slot.meta.nested else {
                continue;
            };
            for (at, (token, value)) in slot.tokens.iter().enumerate() {
                let Some(kept) = slot.tokens.first_due_kept(slot.tokens.arrival_at(at)) else {
                    continue;
                };
                let nets = (nested.nets)(&**value).into_iter();
                let due = nets.fold(None, |due, (_, inner)| first_of(due, inner.next_due()));
                assert_eq!(
                    kept, due,
                    "the net {:?} kept what is first due in the nets of token {token}, which no \
                     longer holds",
                    self.id
                );
            }
        }
    }

    /// Moves the clock on for a run until `until` that is asked of this net,
    /// inside another, at rest (`time.md` 26): to the next thing due in this
    /// net or a net inside it, or as far as the run may, which is no later
    /// than `until`, the horizon the outermost net sets and the first instant at
    /// which something is due around this net. True where it came to something due here, which a round more
    /// does. It moves nothing while something here is due already, which the
    /// run could not do, nor while a firing is in flight anywhere in the tree.
    pub(crate) fn go_on_inside(&mut self, until: SystemTime) -> bool {
        let Some(lent) = self.runs_around.as_ref().and_then(Weak::upgrade) else {
            return false;
        };
        let (horizon, Some(around)) = (lent.horizon, lent.of(self.id)) else {
            return false;
        };
        if around.in_flight || self.summary().flights > 0 {
            return false;
        }
        let shared = self.clock.shared();
        let now = shared.now();
        let own = self.next_due();
        if own.is_some_and(|due| due <= now) {
            return false;
        }
        let Some(far) = horizon.as_far_as(until, now) else {
            return false;
        };
        let far = around.due.map_or(far, |due| due.min(far));
        let next = own.filter(|&due| due <= far);
        let to = next.unwrap_or(far);
        if to <= now {
            return false;
        }
        shared.go_on_to(to);
        next.is_some()
    }
}
