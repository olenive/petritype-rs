//! What a net has under way as the runner is given it: a program may serve a
//! net, and a factory hand one over, whose firings began before anyone heard
//! their events. What the runner knows of a firing from its events alone it
//! takes from the net then, so that the net is told from there on as one whose
//! firings it saw begin.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::time::Duration;

use petritype::{Does, FiringStage, FiringUnderWay, Net, NetId, PlaceId, TransitionId};

use super::address::{around_of, descend, find_live, path_of, walk_all_held};
use super::events::taken;
use super::held::Reading;
use super::placed::{self, Arrived};
use super::room::Room;
use super::{Around, Carried, Flight, Inner, InnerFlight, Loaded, ReservedFlight};

impl Loaded {
    /// Takes on every firing under way in the loaded net and in each net
    /// inside it, and every abandoned function: which nets it holds and the
    /// room it keeps, at its ports too, what it took and when it began, and a
    /// record of each net that it took out of the marking. Whether an abandoned
    /// function among them has returned, which the net has still to tell.
    pub(super) fn take_on_under_way(&mut self) -> bool {
        let summary = self.net.in_flight_summary();
        let counts = [
            summary.reserved,
            summary.in_flight,
            summary.between_tries,
            summary.abandoned,
        ];
        if counts == [0; 4] {
            return false;
        }
        self.know_held();
        let mut under_way: Vec<(Option<NetId>, Vec<FiringUnderWay>)> = Vec::new();
        {
            let mut watched = placed::look(&self.watched);
            let mut take_on = |of: Option<NetId>, net: &Net| {
                let firings = net.firings_under_way();
                for each in &firings {
                    watched.holds.take_on(net, each);
                }
                if !firings.is_empty() {
                    under_way.push((of, firings));
                }
            };
            take_on(None, &self.net);
            walk_all_held(&self.net, &mut |_, _, _, net| {
                take_on(Some(net.id()), net);
                None::<()>
            });
        }
        let mut returned = false;
        for (of, firings) in under_way {
            for each in firings {
                returned |= matches!(each.stage, FiringStage::Ended { returned: true, .. });
                self.takes_on(of, each);
            }
        }
        returned
    }

    /// Makes a record for each net of `arrived`, those that came into the loaded
    /// net in the change to be told and that the marking does not hold now: a
    /// firing took it, or it is gone. Then takes on what each had under way,
    /// beside `under_way`, of the nets that came and are at rest.
    pub(super) fn meet(
        &mut self,
        arrived: HashMap<NetId, Arrived>,
        mut under_way: Vec<(NetId, FiringUnderWay)>,
    ) {
        for (id, came) in arrived {
            if !self.inner.contains_key(&id) {
                let around = came.around.map(Around::Inner);
                let shape = Some(*came.shape);
                let record = match find_live(&self.net, id) {
                    Some(found) => {
                        let net = descend(&self.net, &found.levels);
                        let room = Room::of(&self.net);
                        Inner::shaped(shape, net, found.path, Some(&room), around)
                    }
                    None => Inner::shaped(shape, None, Vec::new(), None, around),
                };
                self.keep_record(id, record);
            }
            under_way.extend(came.under_way.into_iter().map(|each| (id, each)));
        }
        for (id, each) in under_way {
            self.takes_on(Some(id), each);
        }
    }

    /// Keeps `record` of the net `id`, which the marking may not hold.
    pub(super) fn keep_record(&mut self, id: NetId, record: Inner) {
        self.roster.keeps(id);
        placed::look(&self.watched).knows([id]);
        self.inner.insert(id, record);
    }

    /// Makes a record for each net that a firing took with its token, which
    /// the marking does not hold, as [`know_new`](Loaded::know_new) does for
    /// each that it holds.
    fn know_held(&mut self) {
        let room = Room::of(&self.net);
        let (outer, records, roster) = (&self.net, &mut self.inner, &mut self.roster);
        walk_all_held(outer, &mut |levels, way, _, net| {
            if let Entry::Vacant(vacant) = records.entry(net.id()) {
                let around = around_of(outer, levels);
                vacant.insert(Inner::new(Some(net), path_of(way), Some(&room), around));
                roster.keeps(net.id());
            }
            None::<()>
        });
    }

    /// Takes on `each`, of the net `of`, the loaded net for `None`, but for the
    /// nets it holds.
    fn takes_on(&mut self, of: Option<NetId>, each: FiringUnderWay) {
        let key = (of, each.firing);
        let id = of.unwrap_or(self.net.id());
        if each.net != id {
            // Of a net that this one replaced: it holds nothing here, and only
            // the library's word says what its transition is called there.
            self.carried.push(Carried {
                net: each.net,
                firing: each.firing,
                name: each.name,
                generation: None,
            });
            return;
        }
        let keeps = match &each.stage {
            FiringStage::Ended { keeps, .. } => Some(keeps.iter().map(|&(place, _)| place)),
            _ => None,
        };
        let failed = keeps.is_some();
        let read = each.tokens.iter().filter(|token| token.does == Does::Read);
        let reads: Vec<PlaceId> = read
            .map(|token| token.place)
            .chain(keeps.into_iter().flatten())
            .collect();
        let between_tries = matches!(each.stage, FiringStage::BetweenTries { .. });
        if failed || !reads.is_empty() {
            let reading = Reading::of(reads, between_tries, failed);
            self.reading.insert(key, reading);
        }
        let own_room = each.room_reserved.iter().filter(|room| room.net.is_none());
        let room: Vec<PlaceId> = own_room.map(|room| room.place).collect();
        if !room.is_empty() {
            self.room_held.insert(key, room);
        }
        if !failed {
            self.takes_on_flight(of, each);
        }
    }

    /// Keeps what the log entry of `each`, a firing of the net `of` that has not
    /// ended, is to say, and when its try in flight is out of time.
    fn takes_on_flight(&mut self, of: Option<NetId>, each: FiringUnderWay) {
        let now = self.net.real_time().elapsed();
        let ran = match each.stage {
            FiringStage::InFlight(ran) => Some(ran),
            _ => None,
        };
        let started = now.saturating_sub(ran.unwrap_or_default());
        let ends_by = started.saturating_add(self.real_time_limit(of, each.transition));
        let consumed = taken(&each.tokens);
        let FiringUnderWay {
            firing,
            since,
            launched_at,
            due_at,
            deadline_at,
            times,
            stage,
            ..
        } = each;
        if let Some(id) = of {
            let flight = InnerFlight {
                consumed,
                started,
                launched_at: launched_at.unwrap_or(since),
                due_at,
                deadline_at,
                times,
                ends_by: ran.map(|_| ends_by),
            };
            self.inner_flights.insert((id, firing), flight);
        } else if stage == FiringStage::Reserved {
            self.reserved.push(ReservedFlight {
                firing,
                consumed,
                reserved_at: since,
                due_at,
                times,
            });
        } else {
            self.flights.push(Flight {
                firing,
                consumed,
                started_at: launched_at.unwrap_or(since),
                due_at,
                deadline_at,
                times,
                started,
                deadline: ends_by,
                between: ran.is_none(),
            });
        }
    }

    /// The real-time limit of `transition` of the net `of`, the loaded net for
    /// `None`.
    pub(super) fn real_time_limit(&self, of: Option<NetId>, transition: TransitionId) -> Duration {
        let topology = match of {
            None => Some(&self.topology),
            Some(id) => self
                .inner
                .get(&id)
                .and_then(|record| record.topology.as_ref()),
        };
        topology
            .and_then(|topology| topology.transitions.get(transition.index() as usize))
            .map_or(petritype::DEFAULT_REAL_TIME_LIMIT, |each| {
                each.real_time_limit
            })
    }
}
