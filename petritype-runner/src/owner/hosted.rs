//! A net the host program owns: read over the wire, fired by the program.

use std::collections::HashSet;
use std::time::Duration;

use petritype::{Event, FiringId, Net, SystemTime};

use crate::amounts;
use crate::protocol::{LogEntry, LogOutcome};
use crate::registry::{LoadError, NetEntry, Params};
use crate::time::iso8601;

use super::address::{path_of, walk_all_held};
use super::events::{changed_places, enablings, is_state_event, taken};
use super::lifted::is_lifted;
use super::placed::{self, Placed};
use super::room::Room;
use super::{Flight, Loaded, Outgoing, Owner, ReservedFlight, StatusCell};

/// What a hosted owner's net is called when something reaches for it.
const HOSTED: &str = "a hosted owner always holds its net";

impl Owner {
    /// An owner of `net`, which the host program built and keeps firing:
    /// what [`Host`](crate::Host) wraps.
    ///
    /// The net is loaded from the start, as generation 1, under `name`. The
    /// wire reads it (`describe` and the reads) and nothing else: every
    /// other method is `unsupported`, and the owner never fires it. It
    /// reports `running: true`, at `running_stamp` 1, until
    /// [`set_running`](Owner::set_running) says otherwise.
    pub(crate) fn hosted(
        name: &'static str,
        net: Net,
        status: StatusCell,
        heartbeat: Duration,
    ) -> Owner {
        let entry = NetEntry::new(name, |_: &Params| {
            Err(LoadError::Other("the host program owns this net".into()))
        })
        .description("Owned by the program that serves it.");
        let mut owner = Owner::new(vec![entry], status, heartbeat);
        owner.hosted = true;
        // The thread limit is the host program's to state.
        owner.install(0, Params::new(), None, net);
        owner.loaded.as_mut().expect(HOSTED).running.set(true);
        owner.mirror_gauges();
        owner
    }

    /// The hosted net, to read.
    pub(crate) fn hosted_net(&self) -> &Net {
        &self.loaded.as_ref().expect(HOSTED).net
    }

    /// The stamp the loaded net's marking is at: the stamp of the
    /// last line [`handle`](Owner::handle) or a hosted change made that
    /// moved it.
    pub(crate) fn marking_stamp(&self) -> u64 {
        self.marking_stamp
    }

    /// What every later line says of the hosted net's `running`: whether
    /// the host program is firing it. Its `running_stamp` rises where that
    /// changes.
    pub(crate) fn set_running(&mut self, running: bool) {
        self.loaded.as_mut().expect(HOSTED).running.set(running);
        self.mirror_gauges();
    }

    /// Whether anyone reads the lines that tell of the hosted net's
    /// changes. While nobody does, [`host_changes`](Owner::host_changes)
    /// builds no line. Turned on, it first takes the enabled sets afresh
    /// and tells no one, so that the next `enabled` line goes out exactly
    /// when a set differs from what a reader of the state now holds.
    /// Setting it to what it already is does nothing.
    pub(crate) fn set_listening(&mut self, listening: bool) {
        let loaded = self.loaded.as_mut().expect(HOSTED);
        if listening && !self.listening {
            loaded.refresh_enabled();
        }
        placed::set_noting(&loaded.placed, listening);
        self.listening = listening;
    }

    /// Hands the hosted net to `change`, then reports whatever it did as
    /// the lines a step or an inject would have caused: one notification
    /// per event, the enabled sets that changed, and a log entry and
    /// progress for every firing.
    ///
    /// The enabled sets are compared after each call that told anything,
    /// a firing's `launched` included.
    ///
    /// While nobody is listening ([`set_listening`](Owner::set_listening))
    /// there are no lines: [`note_events`](Owner::note_events) keeps the
    /// rest and compares no enabled set.
    ///
    /// A call that leaves the net's event log empty costs the closure and
    /// nothing else, but where the system began or ended a refusal of a
    /// thread, which a listener is told by the loaded net's `enabled`.
    pub(crate) fn host_changes<R>(
        &mut self,
        change: impl FnOnce(&mut Net) -> R,
    ) -> (R, Vec<Outgoing>) {
        let mut out = Vec::new();
        let loaded = self.loaded.as_mut().expect(HOSTED);
        let result = change(&mut loaded.net);
        let (events, placed) = loaded.drain_named();
        if events.is_empty() {
            // A launch the system refused a thread may be all it did.
            if self.listening && loaded.refusal_moved() {
                loaded.compare_outer_enabled(self.marking_stamp, None, &mut out);
            }
            return (result, out);
        }
        // A token the host put in or a firing produced may carry nets
        // nobody has seen: their enabled sets are taken silently (§7.2).
        loaded.know_new();
        // Each firing is counted in the progress of the net it was in alone
        // (PROTOCOL.md §5.4), as the events are told or noted.
        if self.listening {
            self.tell_events(events, placed, None, None, &mut out);
        } else {
            self.note_events(&events);
        }
        let loaded = self.loaded.as_mut().expect(HOSTED);
        // While a firing the host launched or reserved holds tokens, the
        // nets inside them keep their records.
        if loaded.holds_no_token() {
            loaded.prune();
        }
        self.mirror_gauges();
        (result, out)
    }

    /// Keeps what `events` changed, for a hosted net nobody is listening
    /// to, and builds no notification: the marking stamp, raised once
    /// for each event a state notification would have told of, and the
    /// stamps across the port places it changed (§12.7); the log entry
    /// and progress of every firing, the outer net's and the inner nets';
    /// and the inner nets' records and stamps, and which of them had
    /// events. In the order logged, so that the log is the one a listener's
    /// would be. No enabled set is compared:
    /// [`set_listening`](Owner::set_listening) takes them afresh. A hosted
    /// net has no projection (`set_filter` is not served there), so there
    /// is no view to reconcile either.
    fn note_events(&mut self, events: &[Event]) {
        let marking_stamp = &mut self.marking_stamp;
        let loaded = self.loaded.as_mut().expect(HOSTED);
        // Every instant the runner tells is the net's clock's reading.
        let now = loaded.net.now();
        for event in events {
            if is_lifted(event) {
                loaded.note_lifted(event, marking_stamp, now);
                continue;
            }
            if is_state_event(event) {
                *marking_stamp += 1;
                let mut changed = changed_places(event);
                changed.extend(loaded.room_changed(None, event));
                // Nobody reads the lines, so nothing was read at the events.
                let moment = loaded.hold(None, &[], event, &Placed::default());
                changed.extend(moment.ports.iter().copied());
                loaded.cross(None, &changed, marking_stamp);
                loaded.note_held(&moment);
            }
            let took = loaded.took(None, event, None);
            loaded.record_firing(event, now, took);
        }
        reconcile(&mut loaded.flights, &loaded.net);
    }
}

/// Forgets every firing among `flights` that `net`, a hosted net, no
/// longer has in flight, matched by its id: its landing never reached the
/// owner as events, because the program drained the net's events itself
/// inside a change.
pub(super) fn reconcile(flights: &mut Vec<Flight>, net: &Net) {
    if flights.is_empty() {
        return;
    }
    let in_flight: Vec<FiringId> = net
        .firings_in_flight()
        .into_iter()
        .map(|each| each.firing)
        .collect();
    let between: Vec<FiringId> = net
        .firings_between_tries()
        .into_iter()
        .map(|each| each.firing)
        .collect();
    flights.retain(|flight| in_flight.contains(&flight.firing) || between.contains(&flight.firing));
}

impl Loaded {
    /// The log entry and the progress of one firing of the loaded net, read
    /// off the events that told of it, whoever launched it: its `Reserved`,
    /// for a transition that waits for its launch, whose tokens are kept
    /// until its `Launched`; its `Launched`, whose flight is kept; and then
    /// the `Landed` or `Failed` with the same firing id. Any other event is
    /// not a firing and does nothing. Its `started_at` is the time the
    /// library launched it, as its `Launched` gave it, or, for a
    /// reservation that ended without a launch, the time it was reserved.
    /// Its `duration_ms` is `took`, the time its `landed` gave it, or, for
    /// a firing the owner did not time, the host program's, the time by
    /// the monotonic clock from the telling of its launch to the telling of
    /// its end.
    pub(super) fn record_firing(&mut self, event: &Event, now: SystemTime, took: Option<Duration>) {
        // What it took, and when it was launched and its launch told; a
        // firing whose launch the owner never saw starts as its end is told.
        let mut ended = |firing: FiringId| {
            let at = self.flights.iter().position(|f| f.firing == firing);
            if let Some(at) = at {
                let f = self.flights.remove(at);
                return (
                    f.consumed,
                    (f.started_at, f.due_at, f.deadline_at, f.times),
                    Some(f.started),
                );
            }
            let at = self.reserved.iter().position(|r| r.firing == firing);
            at.map(|at| self.reserved.remove(at))
                .map_or((Vec::new(), (now, None, None, None), None), |r| {
                    (r.consumed, (r.reserved_at, r.due_at, None, r.times), None)
                })
        };
        let (firing, transition, consumed, made, (started_at, told), failure) = match event {
            Event::Reserved {
                firing,
                reserved_at,
                due_at,
                tokens,
                times,
                ..
            } => {
                self.reserved.push(ReservedFlight {
                    firing: *firing,
                    consumed: taken(tokens),
                    reserved_at: *reserved_at,
                    due_at: *due_at,
                    times: *times,
                });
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
                // its times.
                let (consumed, times) = match tokens {
                    Some(tokens) => (taken(tokens), *times),
                    None => {
                        let at = self.reserved.iter().position(|r| r.firing == *firing);
                        at.map(|at| self.reserved.remove(at))
                            .map(|r| (r.consumed, r.times))
                            .unwrap_or_default()
                    }
                };
                let started = self.net.real_time().elapsed();
                let limit = self
                    .topology
                    .transitions
                    .get(transition.index() as usize)
                    .map_or(petritype::DEFAULT_REAL_TIME_LIMIT, |each| {
                        each.real_time_limit
                    });
                self.flights.push(Flight {
                    firing: *firing,
                    consumed,
                    started_at: *launched_at,
                    due_at: *due_at,
                    deadline_at: *deadline_at,
                    times,
                    started,
                    deadline: started.saturating_add(limit),
                    between: false,
                });
                return;
            }
            // Between tries, its time is not counted; its next try's counts
            // from that try's launch, and its `duration_ms` is that try's.
            Event::TryFailed { firing, .. } => {
                if let Some(flight) = self.flights.iter_mut().find(|f| f.firing == *firing) {
                    flight.between = true;
                }
                return;
            }
            Event::TryLaunched {
                firing, transition, ..
            } => {
                let started = self.net.real_time().elapsed();
                let limit = self
                    .topology
                    .transitions
                    .get(transition.index() as usize)
                    .map_or(petritype::DEFAULT_REAL_TIME_LIMIT, |each| {
                        each.real_time_limit
                    });
                if let Some(flight) = self.flights.iter_mut().find(|f| f.firing == *firing) {
                    flight.between = false;
                    flight.started = started;
                    flight.deadline = started.saturating_add(limit);
                }
                // A try launched ends an idle spell, as a firing a turn
                // launches does.
                self.idle = false;
                return;
            }
            Event::Landed {
                firing,
                transition,
                produced,
                note,
                amounts,
            } => {
                let (consumed, started_at, told) = ended(*firing);
                (
                    *firing,
                    *transition,
                    self.names.log_taken(*transition, &consumed),
                    (
                        self.names.log_produced(*transition, produced),
                        amounts,
                        note.clone(),
                    ),
                    (started_at, told),
                    None,
                )
            }
            Event::Failed {
                firing,
                transition,
                put_back,
                error,
                amounts,
                ..
            } => {
                let (_, started_at, told) = ended(*firing);
                (
                    *firing,
                    *transition,
                    self.names.log_put_back(*transition, put_back),
                    (Vec::new(), amounts, None),
                    (started_at, told),
                    Some(error.clone()),
                )
            }
            _ => return,
        };
        // What it placed, and its note: none for a firing that failed; and what it
        // moved and read at quantitative places, or had held there.
        let (produced, amounts, note) = made;
        let amounts = amounts::without_levels(amounts::moved(&self.names, amounts));
        let name = self.names.transition(transition);
        self.log_seq += 1;
        let entry = LogEntry {
            seq: self.log_seq,
            firing: firing.get(),
            transition: name.clone(),
            started_at: iso8601(started_at.0),
            due_at: started_at.1.map(iso8601),
            deadline_at: started_at.2.map(iso8601),
            times: started_at.3,
            duration_ms: super::millis(
                took.or_else(|| {
                    told.map(|told| self.net.real_time().elapsed().saturating_sub(told))
                })
                .unwrap_or_default(),
            ),
            outcome: if failure.is_some() {
                LogOutcome::Failed
            } else {
                LogOutcome::Landed
            },
            consumed,
            produced,
            amounts,
            note,
            error: failure.clone(),
            path: None,
            nested_id: None,
        };
        self.push_log(entry, Vec::new());
        if failure.is_none() {
            self.progress.landed(&name, now);
        }
    }

    /// Takes the enabling degrees afresh from the marking as it is now, the
    /// outer net's and those of every inner net with a record, and tells no
    /// one: what a hosted net does when someone starts listening, so that
    /// what it remembers is what that reader's `get_state` reports. An inner
    /// net whose token a transition function holds is read as it was at the
    /// launch, as a reader reads it (PROTOCOL.md §12.3).
    fn refresh_enabled(&mut self) {
        let room = Room::of(&self.net);
        self.last_enabled = enablings((&self.net, &[]), &self.names, &room);
        self.last_in_use = room.in_use();
        self.last_refused = room.refused();
        let records = &mut self.inner;
        let mut refreshed = HashSet::new();
        walk_all_held(&self.net, &mut |_, way, _, net| {
            if let Some(record) = records.get_mut(&net.id()) {
                record.see(net);
                record.last_path = path_of(way);
                let asked = (net, &record.last_path[..]);
                record.last_enabled = enablings(asked, &record.names, &room);
                refreshed.insert(net.id());
            }
            None::<()>
        });
        for id in refreshed {
            self.touched.remove(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use petritype::{Lent, NetBuilder, TakeArc};

    use super::*;

    /// Two firings of one transition in flight, and the program lands one
    /// itself: the other is kept, matched by its id, not by the transition
    /// they share.
    #[test]
    fn a_firing_landed_unseen_is_forgotten_and_its_sibling_kept() {
        // The transition function's call for the second order waits until
        // the test lets it go, so that the first lands alone.
        let (release, gate) = std::sync::mpsc::channel::<()>();
        let gate = std::sync::Mutex::new(gate);
        let mut b = NetBuilder::new();
        let queue = b.place::<u32>("Orders");
        let plates = b.place::<u32>("Plates");
        b.seed(queue, [1, 2]);
        let cook = b
            .transition(
                "Cook",
                (TakeArc::new(queue).named("order"),),
                (plates.named("plate").passing_on("order"),),
                move |n: Lent<u32>| {
                    if *n == 2 {
                        gate.lock().unwrap().recv().unwrap();
                    }
                    (n.pass_on(),)
                },
            )
            .auto_concurrency(2)
            .id();
        let mut net = b.build().unwrap();
        // Room for both calls at once.
        let two = petritype::Launch {
            threads: std::num::NonZeroUsize::new(2),
            wait: false,
        };
        let first = net.fire_with(cook, two).unwrap().unwrap();
        let second = net.fire_with(cook, two).unwrap().unwrap();
        let flight = |firing: FiringId| Flight {
            firing,
            consumed: Vec::new(),
            started_at: SystemTime::UNIX_EPOCH,
            due_at: None,
            deadline_at: None,
            times: None,
            started: Duration::ZERO,
            deadline: Duration::ZERO,
            between: false,
        };
        let mut flights = vec![flight(first.id()), flight(second.id())];
        let kept = second.id();
        assert!(net.wait(&[first]).unwrap()[0].landed());
        reconcile(&mut flights, &net);
        let left: Vec<FiringId> = flights.iter().map(|flight| flight.firing).collect();
        assert_eq!(left, [kept]);
        assert_eq!(
            Room::of(&net).in_use(),
            [(1, 1)],
            "its function is counted out with it"
        );
        release.send(()).unwrap();
        assert!(net.wait(&[second]).unwrap()[0].landed());
        reconcile(&mut flights, &net);
        assert!(flights.is_empty());
        assert!(Room::of(&net).in_use().is_empty());
    }
}
