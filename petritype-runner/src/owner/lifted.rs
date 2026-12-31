//! Events lifted out of inner nets, each told as one `nested` line around
//! the inner net's own notification (PROTOCOL.md §12.4).

use std::time::Duration;

use petritype::{Event, Net, NetId, PlaceId, SystemTime, TokenId};

use crate::amounts;
use crate::protocol::{LogEntry, LogOutcome, Notification, PathStep};
use crate::time::iso8601;
use crate::translate;

use super::events::{Telling, changed_places, is_state_event, taken};
use super::held::HeldNote;
use super::placed::Placed;
use super::{Around, Inner, InnerFlight, Loaded, millis};

/// Whether an event was lifted out of an inner net: out of a token's net
/// (`Event::Nested`) or out of a subnet (`Event::Subnet`).
pub(super) fn is_lifted(event: &Event) -> bool {
    matches!(event, Event::Nested { .. } | Event::Subnet { .. })
}

/// One level an event was lifted through.
#[derive(Debug, Clone, Copy)]
pub(super) struct LiftLevel<'e> {
    /// The place in the net above: a nested place, or a subnet place.
    pub(super) place: PlaceId,
    /// The token in it as it was when the event was lifted; `None` for a
    /// subnet place, which holds a net and no tokens.
    pub(super) token: Option<TokenId>,
    /// The net's name in the token; `""` for a subnet.
    net: &'e str,
    /// Its nested id.
    pub(super) id: NetId,
}

/// An event lifted out of an inner net, unwrapped down to the net it
/// happened in: one wrapper on the wire whatever the depth (§12.4).
pub(super) struct Lifted<'e> {
    /// Per level, outer to inner.
    pub(super) levels: Vec<LiftLevel<'e>>,
    /// What the innermost net logged.
    pub(super) event: &'e Event,
}

impl<'e> Lifted<'e> {
    /// `None` for an event of the outer net itself.
    pub(super) fn of(mut event: &'e Event) -> Option<Lifted<'e>> {
        let mut levels = Vec::new();
        loop {
            match event {
                Event::Nested {
                    place,
                    token,
                    net,
                    nested_id,
                    event: inner,
                } => {
                    levels.push(LiftLevel {
                        place: *place,
                        token: Some(*token),
                        net: net.as_str(),
                        id: *nested_id,
                    });
                    event = inner;
                }
                Event::Subnet {
                    place,
                    nested_id,
                    event: inner,
                } => {
                    levels.push(LiftLevel {
                        place: *place,
                        token: None,
                        net: "",
                        id: *nested_id,
                    });
                    event = inner;
                }
                _ => break,
            }
        }
        (!levels.is_empty()).then_some(Lifted { levels, event })
    }

    /// The nested id of the net the event happened in.
    pub(super) fn nested_id(&self) -> NetId {
        self.levels.last().expect("a lifted event has a level").id
    }

    pub(super) fn chain(&self) -> Vec<NetId> {
        self.levels.iter().map(|level| level.id).collect()
    }

    /// The net it happened in, if its token is where the event says, at
    /// every level: not while a transition function holds it, nor once it
    /// is gone.
    pub(super) fn live<'a>(&self, outer: &'a Net) -> Option<&'a Net> {
        self.levels.iter().try_fold(outer, |here, level| {
            let found = match level.token {
                Some(token) => here
                    .nested(level.place, token)?
                    .into_iter()
                    .find(|(_, inner)| inner.id() == level.id)
                    .map(|(_, inner)| inner),
                None => here.subnet(level.place),
            };
            found.filter(|inner| inner.id() == level.id)
        })
    }
}

impl Loaded {
    /// The wire path of a lifted event: one step per level, the place's name
    /// in the net above, and for a token's net the token and the net's name
    /// in the token. Makes a record for each net on the way that has none.
    fn lifted_path(&mut self, lifted: &Lifted<'_>) -> Vec<PathStep> {
        let mut path = Vec::with_capacity(lifted.levels.len());
        for (depth, level) in lifted.levels.iter().enumerate() {
            let place = level.place;
            let place_name = match depth {
                0 => self.names.place(place),
                _ => {
                    let above = lifted.levels[depth - 1].id;
                    self.inner
                        .get(&above)
                        .map_or_else(|| place.to_string(), |inner| inner.names.place(place))
                }
            };
            path.push(match level.token {
                Some(token) => translate::step(&place_name, token, level.net),
                None => translate::subnet_step(&place_name),
            });
            let live = Lifted {
                levels: lifted.levels[..=depth].to_vec(),
                event: lifted.event,
            }
            .live(&self.net);
            match self.inner.get_mut(&level.id) {
                Some(inner) => {
                    if let Some(net) = live {
                        inner.see(net);
                    }
                    inner.last_path.clone_from(&path);
                }
                None => {
                    let around = level.token.is_none().then(|| match depth {
                        0 => Around::Loaded,
                        _ => Around::Inner(lifted.levels[depth - 1].id),
                    });
                    self.roster.keeps(level.id);
                    self.inner
                        .insert(level.id, Inner::new(live, path.clone(), None, around));
                }
            }
        }
        path
    }

    /// One event lifted out of an inner net as the `nested` line the wire
    /// carries (PROTOCOL.md §12.4): the notification the inner net would
    /// send on its own, with its own names and stamp, inside one wrapper
    /// with the full path and the loaded net's stamp, each token it tells
    /// as `placed` noted it at the event. An inner firing also
    /// gets its log entry and its net's progress here. `took` is how long
    /// the firing this event ends took, when the owner timed it; a firing it did
    /// not time, one of the host program's, carries 0.
    ///
    /// A change of a port place (§12.7) moves the stamps on its far side
    /// too ([`cross`](Loaded::cross)), which the inner notification
    /// carries; when the loaded net is the net around the subnet that told
    /// it, `loaded_stamp` moves, and the wrapper carries its new value.
    ///
    /// With the line come the notes of the `held` lines that follow it, and the
    /// path to the net it tells of, which they begin at: empty where there are
    /// none.
    pub(super) fn lift(
        &mut self,
        event: &Event,
        placed: &mut Placed,
        loaded_stamp: &mut u64,
        now: SystemTime,
        took: Option<Duration>,
    ) -> (Notification, Vec<PathStep>, Vec<HeldNote>) {
        let lifted = Lifted::of(event).expect("lift is given a lifted event");
        let path = self.lifted_path(&lifted);
        let nested_id = lifted.nested_id();
        let running = self.running;
        self.touch(nested_id);
        // The inner net's own projection, if `set_filter` named it, and its
        // subnets' for its windows: its events are told through them,
        // whatever the outer net's is.
        let mut lens = self.lens(Some(nested_id));
        let live = lifted.live(&self.net);
        let inner = self
            .inner
            .get(&nested_id)
            .expect("lifted_path made the record");
        let stamp = inner.marking_stamp + 1;
        let telling = Telling {
            names: &inner.names,
            id: nested_id,
            net: live,
            generation: 1,
            running,
        };
        let mut notification = telling.line(
            &mut lens,
            placed,
            lifted.event,
            inner.marking_stamp,
            took,
            None,
        );
        self.restore(Some(nested_id), lens);
        // The quiet path (`note_lifted`) raises stamps by this rule
        // without building the notification: the two must agree.
        debug_assert_eq!(notification.is_state(), is_state_event(lifted.event));
        if notification.is_state() {
            self.inner
                .get_mut(&nested_id)
                .expect("lifted_path made the record")
                .marking_stamp = stamp;
            let mut changed = changed_places(lifted.event);
            changed.extend(self.room_changed(Some(nested_id), lifted.event));
            changed.extend(self.holders_changed(Some(nested_id), lifted.event));
            let (subnets, outer) = self.cross(Some(nested_id), &changed, loaded_stamp);
            notification.across(subnets, outer);
        }
        self.log_lifted(&lifted, &path, now, took);
        let held = placed.held(nested_id, lifted.event);
        let at = if held.is_empty() {
            Vec::new()
        } else {
            path.clone()
        };
        let line = Notification::Nested {
            path,
            nested_id: nested_id.to_string(),
            event: Box::new(notification),
            marking_stamp: *loaded_stamp,
            running: running.is,
            running_stamp: running.stamp,
        };
        (line, at, held)
    }

    /// What one event lifted out of an inner net changes when nobody is
    /// listening to a hosted net: what [`lift`](Loaded::lift) keeps (the
    /// net's record, its stamp and the stamps across its ports, its log
    /// entry and its progress), with no notification built.
    pub(super) fn note_lifted(
        &mut self,
        event: &Event,
        placed: &mut Placed,
        loaded_stamp: &mut u64,
        now: SystemTime,
    ) {
        let lifted = Lifted::of(event).expect("note_lifted is given a lifted event");
        let path = self.lifted_path(&lifted);
        let nested_id = lifted.nested_id();
        self.touch(nested_id);
        if is_state_event(lifted.event) {
            self.inner
                .get_mut(&nested_id)
                .expect("lifted_path made the record")
                .marking_stamp += 1;
            let mut changed = changed_places(lifted.event);
            changed.extend(self.room_changed(Some(nested_id), lifted.event));
            changed.extend(self.holders_changed(Some(nested_id), lifted.event));
            self.cross(Some(nested_id), &changed, loaded_stamp);
            self.note_held(&placed.held(nested_id, lifted.event));
        }
        // The host program fired it, and the owner timed nothing.
        self.log_lifted(&lifted, &path, now, None);
    }

    /// When a try of `transition` of the inner net `nested_id`, launched
    /// now, is out of time, by the loaded net's source of real time: its
    /// transition's real-time limit from now, a little after the core's own
    /// reckoning, so that the core finds it out of time then.
    fn ends_by(&self, nested_id: NetId, transition: petritype::TransitionId) -> Duration {
        let limit = self
            .inner
            .get(&nested_id)
            .and_then(|record| record.topology.as_ref())
            .and_then(|topology| topology.transitions.get(transition.index() as usize))
            .map_or(petritype::DEFAULT_REAL_TIME_LIMIT, |each| {
                each.real_time_limit
            });
        self.net.real_time().elapsed().saturating_add(limit)
    }

    /// The log entry and the progress of an inner firing, when the lifted
    /// event ends one (`Landed` or `Failed`): the entry, and a count in its
    /// net's progress unless it failed. What a `Reserved` or a `Launched`
    /// took, and when the library launched it, is kept in
    /// [`Loaded::inner_flights`], by
    /// its net and its firing id, until the event that ends it, whichever
    /// batch brings that. Any other event does nothing. The entry starts at
    /// its launch, or at `now` for a firing whose launch the owner never
    /// saw, and lasts `took`, or 0 for a firing the owner did not time.
    fn log_lifted(
        &mut self,
        lifted: &Lifted<'_>,
        path: &[PathStep],
        now: SystemTime,
        took: Option<Duration>,
    ) {
        let nested_id = lifted.nested_id();
        let (firing, transition, amounts, ended) = match lifted.event {
            Event::Reserved {
                firing,
                reserved_at,
                due_at,
                tokens,
                times,
                ..
            } => {
                let flight = InnerFlight {
                    consumed: taken(tokens),
                    started: self.net.real_time().elapsed(),
                    launched_at: *reserved_at,
                    due_at: *due_at,
                    deadline_at: None,
                    times: *times,
                    ends_by: None,
                };
                self.inner_flights.insert((nested_id, *firing), flight);
                return;
            }
            Event::Launched {
                firing,
                transition,
                launched_at,
                due_at,
                deadline_at,
                tokens,
                times,
                ..
            } => {
                // A firing that was reserved took its tokens then, and told
                // its times: its flight is kept from its reservation, and
                // starts now.
                let (consumed, times) = match tokens {
                    Some(tokens) => (taken(tokens), *times),
                    None => self
                        .inner_flights
                        .remove(&(nested_id, *firing))
                        .map(|flight| (flight.consumed, flight.times))
                        .unwrap_or_default(),
                };
                let flight = InnerFlight {
                    consumed,
                    started: self.net.real_time().elapsed(),
                    launched_at: *launched_at,
                    due_at: *due_at,
                    deadline_at: *deadline_at,
                    times,
                    ends_by: Some(self.ends_by(nested_id, *transition)),
                };
                self.inner_flights.insert((nested_id, *firing), flight);
                return;
            }
            // Between tries, its time is not counted; its next try's counts
            // from that try's launch.
            Event::TryFailed { firing, .. } => {
                if let Some(flight) = self.inner_flights.get_mut(&(nested_id, *firing)) {
                    flight.ends_by = None;
                }
                return;
            }
            Event::TryLaunched {
                firing, transition, ..
            } => {
                let ends_by = self.ends_by(nested_id, *transition);
                let started = self.net.real_time().elapsed();
                if let Some(flight) = self.inner_flights.get_mut(&(nested_id, *firing)) {
                    flight.ends_by = Some(ends_by);
                    flight.started = started;
                }
                return;
            }
            Event::Landed {
                firing,
                transition,
                produced,
                note,
                amounts,
            } => (*firing, *transition, amounts, Ok((produced, note))),
            Event::Failed {
                firing,
                transition,
                put_back,
                error,
                amounts,
                ..
            } => (*firing, *transition, amounts, Err((put_back, error))),
            _ => return,
        };
        let flight = self.inner_flights.remove(&(nested_id, firing));
        let started_at = flight.as_ref().map_or(now, |flight| flight.launched_at);
        let (due_at, deadline_at, times) = flight.as_ref().map_or((None, None, None), |flight| {
            (flight.due_at, flight.deadline_at, flight.times)
        });
        let inner = self
            .inner
            .get_mut(&nested_id)
            .expect("lifted_path made the record");
        // A landing names what it took, kept from its launch; a failure what
        // it put back, which is what it took.
        let (consumed, (made, note), failure) = match ended {
            Ok((produced, note)) => {
                let consumed = flight.map(|flight| flight.consumed).unwrap_or_default();
                (
                    inner.names.log_taken(transition, &consumed),
                    (inner.names.log_produced(transition, produced), note.clone()),
                    None,
                )
            }
            Err((put_back, error)) => (
                inner.names.log_put_back(transition, put_back),
                (Vec::new(), None),
                Some(error.clone()),
            ),
        };
        let amounts = amounts::without_levels(amounts::moved(&inner.names, amounts));
        let transition = inner.names.transition(transition);
        if failure.is_none() {
            inner.progress.landed(&transition, now);
        }
        self.log_seq += 1;
        let entry = LogEntry {
            seq: self.log_seq,
            firing: firing.get(),
            transition: transition.clone(),
            started_at: iso8601(started_at),
            due_at: due_at.map(iso8601),
            deadline_at: deadline_at.map(iso8601),
            times,
            duration_ms: took.map_or(0.0, millis),
            outcome: if failure.is_some() {
                LogOutcome::Failed
            } else {
                LogOutcome::Landed
            },
            consumed,
            produced: made,
            amounts,
            note,
            error: failure.clone(),
            path: Some(path.to_vec()),
            nested_id: Some(nested_id.to_string()),
        };
        self.push_log(entry, lifted.chain());
    }
}
