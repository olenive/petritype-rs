//! The events a net logs, told as the notifications of the wire, in its
//! order, through the connection's projections, with the stamps they
//! raise.

use std::collections::{BTreeMap, HashMap, HashSet};

use std::time::Duration;

use petritype::{
    Does, Event, FailureKind, FiringId, InputToken, Net, NetId, PlaceId, PlacedToken, TokenId,
    TransitionId, TransitionStatus,
};

use crate::amounts;
use crate::projection::{Lens, Seen, SubnetLens};
use crate::protocol::{self, EnabledTransitions, Enabling, HiddenKind, Notification, PathStep};
use crate::time::iso8601;
use crate::translate::{self, AsPlaced, Names};

use super::address::{Found, Level, Pairs, descend, find, locate};
use super::firing::InnerStart;
use super::held::token_nets;
use super::hosted::reconcile;
use super::lifted::Lifted;
use super::placed::Placed;
use super::room::Room;
use super::{Around, End, Inner, Loaded, Outgoing, Owner, Running, Seat, millis, push};

/// The places a state notification made of `event` changed, as its own net
/// names them (PROTOCOL.md §12.7): what a firing took or put, what a failed
/// one put back, amounts and what was read of one among them, and the place of a
/// token that was added, removed or mutated or of an amount added or removed. What happened counts, not what a connection's filter
/// lets the notification list, and a reset arc on an empty place changes
/// nothing. A token read changes who holds it, which [`Loaded::hold`] adds
/// at each moment of the firing that reads it.
pub(super) fn changed_places(event: &Event) -> Vec<PlaceId> {
    let placed = |tokens: &[PlacedToken]| tokens.iter().map(|token| token.place).collect();
    // An amount read changes what its place's entry says is read there.
    let with = |mut places: Vec<PlaceId>, amounts: &[petritype::FiringAmount]| {
        places.extend(amounts.iter().map(|each| each.place));
        places
    };
    match event {
        // A firing takes its tokens when it is reserved; the `Launched` of
        // a firing that was reserved takes none.
        Event::Reserved {
            tokens, amounts, ..
        }
        | Event::Launched {
            tokens: Some(tokens),
            amounts,
            ..
        } => with(
            tokens
                .iter()
                .filter(|token| token.does != Does::Read)
                .map(|token| token.place)
                .collect(),
            amounts,
        ),
        Event::Landed {
            produced, amounts, ..
        } => with(placed(produced), amounts),
        Event::Failed {
            put_back, amounts, ..
        } => with(placed(put_back), amounts),
        Event::Added { place, .. }
        | Event::Removed { place, .. }
        | Event::Mutated { place, .. }
        | Event::AmountAdded { place, .. }
        | Event::AmountRemoved { place, .. } => {
            vec![*place]
        }
        _ => Vec::new(),
    }
}

/// The tokens a firing took, of those its `Reserved` or `Launched` lists,
/// each with its arc and where it was: what a log entry's `consumed` names.
pub(super) fn taken(tokens: &[InputToken]) -> Vec<InputToken> {
    tokens
        .iter()
        .filter(|token| token.does != Does::Read)
        .copied()
        .collect()
}

/// The entries as an inner firing's launch left them, taken just before
/// its transition function ran within an unnamed `fire`
/// (`Net::fire_choice_with`): what the `enabled`s right after its
/// `launched` tell, ahead of the landing the same call made
/// ([`Owner::tell_events`]).
pub(super) struct AfterLaunch {
    /// The thread limit and threads in use as the launch left them.
    room: Room,
    /// The loaded net's.
    outer: Vec<(String, Enabling)>,
    /// By nested id, the entries of each inner net the launch's events may
    /// touch ([`Loaded::cross`]): the net the firing is in, its subnets,
    /// the net around it when it is a subnet, the nets around it at any
    /// depth, and the nets its tokens carry directly, which it holds. A net
    /// with no topology on record yet is left out, and compared after the
    /// landing.
    inner: Vec<(NetId, Vec<(String, Enabling)>)>,
}

impl AfterLaunch {
    /// The entries of `outer`, the loaded net as a launch left it, named by
    /// `names`, its subnet places `seats`, the inner nets by `records`, for
    /// the firing `within` names in an inner net, by that net and its id
    /// there, or for one in the loaded net for `None`, each judged against
    /// `room`, the thread limit and threads in use as that launch left
    /// them.
    pub(super) fn take(
        outer: &Net,
        names: &Names,
        seats: &[Seat],
        records: &HashMap<NetId, Inner>,
        within: Option<(NetId, FiringId)>,
        room: &Room,
    ) -> AfterLaunch {
        let mut ids: Vec<NetId> = Vec::new();
        match within {
            None => ids.extend(seats.iter().map(|seat| seat.id)),
            Some((id, _)) => {
                ids.push(id);
                if let Some(record) = records.get(&id) {
                    ids.extend(record.seats.iter().map(|seat| seat.id));
                    if let Some(Around::Inner(around)) = record.around {
                        ids.push(around);
                    }
                    if let Some((found, _)) = locate(outer, id, Some(&record.last_path)) {
                        ids.extend(ancestors(outer, &found.levels));
                    }
                }
            }
        }
        // The nets the launch holds, where it keeps them: a firing inside
        // takes them from that net's places.
        let mut held: Vec<(NetId, &Net)> = Vec::new();
        let firing_net = within.and_then(|(id, firing)| {
            if id == outer.id() {
                return Some((outer, seats, firing));
            }
            let record = records.get(&id)?;
            let (_, net) = locate(outer, id, Some(&record.last_path))?;
            Some((net, &record.seats[..], firing))
        });
        if let Some((net, seats, firing)) = firing_net {
            let tokens = net
                .firings_in_flight()
                .into_iter()
                .find(|each| each.firing == firing)
                .map(|each| each.tokens)
                .unwrap_or_default();
            for token in tokens {
                if let Some(nets) = token_nets(net, seats, token.place, token.id) {
                    held.extend(nets.into_iter().map(|(_, inner)| (inner.id(), inner)));
                }
            }
        }
        let mut inner: Vec<(NetId, Vec<(String, Enabling)>)> = ids
            .into_iter()
            .filter_map(|id| {
                let record = records
                    .get(&id)
                    .filter(|record| record.topology.is_some())?;
                let (found, net) = locate(outer, id, Some(&record.last_path))?;
                Some((id, enablings((net, &found.path), &record.names, room)))
            })
            .collect();
        for (id, net) in held {
            if let Some(record) = records.get(&id).filter(|record| record.topology.is_some())
                && !inner.iter().any(|(each, _)| *each == id)
            {
                let asked = (net, &record.last_path[..]);
                inner.push((id, enablings(asked, &record.names, room)));
            }
        }
        AfterLaunch {
            room: room.clone(),
            outer: enablings((outer, &[]), names, room),
            inner,
        }
    }

    /// The degrees the launch left the inner net `id` with, if they were
    /// taken.
    fn inner_of(&self, id: NetId) -> Option<&[(String, Enabling)]> {
        self.inner
            .iter()
            .find(|(net, _)| *net == id)
            .map(|(_, enabled)| enabled.as_slice())
    }
}

/// What one flush wrote: the events, for the caller to read ids off.
pub(super) struct Flushed {
    pub(super) events: Vec<Event>,
}

impl Flushed {
    /// How many launches the events tell, in the loaded net and the nets
    /// inside it: each firing's, and each later try's.
    pub(super) fn launches(&self) -> usize {
        self.events
            .iter()
            .map(|event| Lifted::of(event).map_or(event, |lifted| lifted.event))
            .filter(|event| matches!(event, Event::Launched { .. } | Event::TryLaunched { .. }))
            .count()
    }

    /// The firings the events tell the end of, each by its net, `outer` the
    /// loaded net's, and its id there.
    pub(super) fn ended(&self, outer: NetId) -> Vec<(NetId, FiringId)> {
        self.events
            .iter()
            .filter_map(|event| {
                let (net, event) = match Lifted::of(event) {
                    Some(lifted) => (lifted.nested_id(), lifted.event),
                    None => (outer, event),
                };
                match event {
                    Event::Landed { firing, .. } | Event::Failed { firing, .. } => {
                        Some((net, *firing))
                    }
                    _ => None,
                }
            })
            .collect()
    }

    /// Whether the events tell a change that no firing made, in the loaded
    /// net or a net inside it: a token put in, taken out or replaced, a
    /// switch, or a parameter.
    pub(super) fn wrote(&self) -> bool {
        self.events
            .iter()
            .map(|event| Lifted::of(event).map_or(event, |lifted| lifted.event))
            .any(|event| {
                matches!(
                    event,
                    Event::Added { .. }
                        | Event::Removed { .. }
                        | Event::Mutated { .. }
                        | Event::AmountAdded { .. }
                        | Event::AmountRemoved { .. }
                        | Event::Switched { .. }
                        | Event::ParamChanged { .. }
                )
            })
    }
}

/// Whether a net's own event is told as a state notification, one that
/// raises that net's marking stamp: a firing's, its reservation
/// included, an abandoned function's return, a token's, an amount's, a `switched` or
/// a `param_changed`. A resync, and an event this runner does not know, are
/// told as a `reloaded`, which raises nothing. A `Nested` event raises the
/// stamp of the net it happened in, which this does not answer for.
pub(super) fn is_state_event(event: &Event) -> bool {
    matches!(
        event,
        Event::Reserved { .. }
            | Event::Launched { .. }
            | Event::Landed { .. }
            | Event::Failed { .. }
            | Event::TryFailed { .. }
            | Event::TryLaunched { .. }
            | Event::FunctionReturned { .. }
            | Event::Added { .. }
            | Event::Removed { .. }
            | Event::Mutated { .. }
            | Event::AmountAdded { .. }
            | Event::AmountRemoved { .. }
            | Event::Switched { .. }
            | Event::ParamChanged { .. }
    )
}

/// Every transition of a net by name, in declaration order, with its
/// entry ([`enabling`]), whether it waits for a thread judged against
/// `room`, the loaded net's thread limit and threads in use as the library
/// counts them. With the net, the path to it from the loaded net.
pub(super) fn enablings(
    (net, path): (&Net, &[PathStep]),
    names: &Names,
    room: &Room,
) -> Vec<(String, Enabling)> {
    let statuses = net.transition_statuses();
    net.transitions()
        .zip(statuses)
        .map(|((transition, info), status)| {
            let mut entry = enabling((net, path), names, transition, &status);
            // A firing that waits for its launch is reserved, which takes
            // no thread (PROTOCOL.md §6.3).
            entry.waiting_for_thread = room.waits(
                info.runs != petritype::Runs::Thread || info.waits_for_launch,
                info.per_thread,
                entry.firable,
                entry.enabling_degree,
            );
            (names.transition(transition), entry)
        })
        .collect()
}

/// One transition's entry as its [`TransitionStatus`] tells it: its enabling
/// degree, whether it waits for a free token, whether it is firable, what
/// outranks it, whether its guard or a filter failed, whether its binding
/// function failed, whether its priority function failed, a timed one's
/// wait, and what a place's limit alone holds it back by, told only of a
/// transition an arc of which touches a limit, and of any limit an amount meets, its
/// place's minimum of 0 included (PROTOCOL.md §5.2); and the work inside a
/// token it waits for, as the net at `path` from the loaded net names it; not yet
/// whether it waits for a thread. A guard that panics leaves its transition
/// `enabling_failed`, a binding function that fails `binding_failed`, not
/// enabled, or where it stopped the count of the enabling degree enabled
/// for the binding found, and the runner goes on, so that a guard which
/// panics is met as a refused step, never as a lost runner.
pub(super) fn enabling(
    (net, path): (&Net, &[PathStep]),
    names: &Names,
    transition: TransitionId,
    status: &TransitionStatus,
) -> Enabling {
    Enabling {
        enabling_degree: status.enabling_degree,
        waiting_for_free_token: status.waiting_for_free_token,
        firable: status.firable,
        waiting_for_thread: false,
        outranked_by: status.outranked_by.map(|outranker| protocol::OutrankedBy {
            transition: names.transition(outranker.transition),
            priority: outranker.priority,
            firing: outranker.firing.map(FiringId::get),
        }),
        enabling_failed: status.enabling_failed,
        binding_failed: status.binding_failed,
        priority_failed: status.priority_failed,
        // A timed transition's wait, as the library notes it (§5.2).
        enabled_since: status.enabled_since.map(iso8601),
        due: status.due.map(iso8601),
        timing_failed: status.timing_failed,
        held_back: status.held_back.as_ref().and_then(|reason| {
            match amounts::held_back(names, reason) {
                None if names.is_limited(transition) => names.held_back(reason),
                of_an_amount => of_an_amount,
            }
        }),
        waiting_for_work_inside: status
            .waiting_for_work_inside
            .as_ref()
            .map(|work| super::waiting::work_inside(net, path, work)),
    }
}

/// The entries of `now` that differ from `last`, in the order of `now`: a
/// transition `last` does not name stood at degree 0, not waiting, not
/// firable, which is what a net that was never told stands at.
pub(super) fn changed_since(
    last: &[(String, Enabling)],
    now: &[(String, Enabling)],
) -> Vec<(String, Enabling)> {
    now.iter()
        .filter(|(name, enabling)| {
            let before = last
                .iter()
                .find(|(was, _)| was == name)
                .map(|(_, enabling)| enabling.clone())
                .unwrap_or_default();
            before != *enabling
        })
        .cloned()
        .collect()
}

/// A token event (`Added`, `Removed` or `Mutated`) as the notification the
/// connection is told (PROTOCOL.md §7.1, §13.4), through the projections
/// `lens` holds: a token the filter hides is told of as `hidden`, and a
/// mutation that carries a token across the filter's boundary as an `added`
/// or a `removed`, in place of its `mutated`. A port of one of the net's
/// subnet places is named by the pair and projected by its subnet's filter
/// (§12.7). `net` is the net it happened in, `None` when it cannot be read;
/// `noted`, the token as the event found it, which an `added` or a
/// `mutated` tells, and whether the filter kept it then, which decides
/// where it was judged. `None` for any other event.
fn token_line(
    names: &Names,
    net: Option<&Net>,
    lens: &mut Lens,
    event: &Event,
    noted: (Option<AsPlaced>, Option<bool>),
    marking_stamp: u64,
    running: Running,
) -> Option<Notification> {
    let (told, kept) = noted;
    let added = |place, token, firing: Option<FiringId>, told| {
        let mut line = added_line(names, told, place, token, marking_stamp, running);
        if let Notification::Added { firing: by, .. } = &mut line {
            *by = firing.map(FiringId::get);
        }
        line
    };
    let removed = |place, token, firing: Option<FiringId>| {
        let mut line = removed_line(names, place, token, marking_stamp, running);
        if let Notification::Removed { firing: by, .. } = &mut line {
            *by = firing.map(FiringId::get);
        }
        line
    };
    let hidden = |kind, place| {
        let (place, port) = names.split(place);
        Notification::Hidden {
            kind,
            place,
            port,
            subnet_marking_stamps: None,
            outer_marking_stamp: None,
            marking_stamp,
            running: running.is,
            running_stamp: running.stamp,
        }
    };
    Some(match *event {
        Event::Added {
            place,
            token,
            firing,
        } => {
            if lens.arrived(net, place, token, kept) {
                added(place, token, firing, told)
            } else {
                hidden(HiddenKind::Added, place)
            }
        }
        Event::Removed {
            place,
            token,
            firing,
        } => {
            if lens.left(place, token) {
                removed(place, token, firing)
            } else {
                hidden(HiddenKind::Removed, place)
            }
        }
        Event::Mutated {
            place,
            token,
            firing,
        } => match lens.changed(net, place, token, kept) {
            Seen::Mutated => {
                let (where_, port) = names.split(place);
                let (label, keys) = told.map_or((None, None), |told| (Some(told.label), told.keys));
                Notification::Mutated {
                    place: where_,
                    port,
                    id: token.to_string(),
                    firing: firing.map(FiringId::get),
                    label,
                    keys,
                    subnet_marking_stamps: None,
                    outer_marking_stamp: None,
                    marking_stamp,
                    running: running.is,
                    running_stamp: running.stamp,
                }
            }
            Seen::Added => added(place, token, firing, told),
            Seen::Removed => removed(place, token, firing),
            Seen::Hidden => hidden(HiddenKind::Mutated, place),
        },
        _ => return None,
    })
}

/// The lines that tell a connection which tokens went out of its view and
/// which came into it although none of them moved (PROTOCOL.md §13.4): a
/// `removed` for each of `gone`, then an `added` for each of `came`, each a
/// state notification stamped from `stamp` upward, beside the place it
/// changed.
fn view_lines(
    names: &Names,
    net: &Net,
    gone: &[(PlaceId, TokenId)],
    came: &[(PlaceId, TokenId)],
    stamp: &mut u64,
    running: Running,
) -> Vec<(PlaceId, Notification)> {
    let mut lines = Vec::with_capacity(gone.len() + came.len());
    for &(place, token) in gone {
        *stamp += 1;
        lines.push((place, removed_line(names, place, token, *stamp, running)));
    }
    for &(place, token) in came {
        *stamp += 1;
        let told = translate::as_placed(net, place, token);
        let line = added_line(names, told, place, token, *stamp, running);
        lines.push((place, line));
    }
    lines
}

/// An `added` of `token` in `place`, labelled, filled and keyed as `told`
/// has it, and with `""` and no fill or keys without it. A port of one of
/// the net's subnet places is named by the pair (§12.7).
fn added_line(
    names: &Names,
    told: Option<AsPlaced>,
    place: PlaceId,
    token: TokenId,
    marking_stamp: u64,
    running: Running,
) -> Notification {
    let (where_, port) = names.split(place);
    let (label, fill, keys) = told.map_or((String::new(), None, None), |told| {
        (told.label, told.fill, told.keys)
    });
    Notification::Added {
        place: where_,
        port,
        id: token.to_string(),
        firing: None,
        label,
        fill,
        keys,
        subnet_marking_stamps: None,
        outer_marking_stamp: None,
        marking_stamp,
        running: running.is,
        running_stamp: running.stamp,
    }
}

/// A `removed` of `token` from `place`, a port named by the pair (§12.7).
fn removed_line(
    names: &Names,
    place: PlaceId,
    token: TokenId,
    marking_stamp: u64,
    running: Running,
) -> Notification {
    let (place, port) = names.split(place);
    Notification::Removed {
        place,
        port,
        id: token.to_string(),
        firing: None,
        subnet_marking_stamps: None,
        outer_marking_stamp: None,
        marking_stamp,
        running: running.is,
        running_stamp: running.stamp,
    }
}

/// The tokens the `reserved`, or the `launched` of a firing that was not
/// reserved, of `firing` names, as the connection is told of them, through
/// the projections `lens` holds (PROTOCOL.md §13.4): each
/// token taken that the connection was shown, which moves out of its view,
/// one left out noted for a failure of that firing that puts it back; and
/// each token read that it was shown, which stays where it is. Every one
/// where no projection covers its place.
fn launched_tokens(lens: &mut Lens, firing: FiringId, tokens: &[InputToken]) -> Vec<InputToken> {
    tokens
        .iter()
        .copied()
        .filter(|token| match token.does {
            Does::Read => lens.shows(token.place, token.id),
            _ => lens.took(firing, token.place, token.id),
        })
        .collect()
}

/// The tokens the `landed` of `firing` names: what that firing took is gone
/// for good, and each token it produced that comes into the connection's
/// view is told, judged as the filter judged it as it landed where that
/// was noted (`produced`, each token with what was noted of it).
fn landed_tokens(
    lens: &mut Lens,
    net: Option<&Net>,
    firing: FiringId,
    produced: &[(PlacedToken, Option<AsPlaced>, Option<bool>)],
) -> Vec<PlacedToken> {
    lens.landed(firing);
    produced
        .iter()
        .filter(|(token, _, kept)| lens.arrived(net, token.place, token.id, *kept))
        .map(|(token, ..)| *token)
        .collect()
}

/// How one net's own events are told: what [`Telling::line`] needs besides
/// the event, the same for every event of a batch in that net.
pub(super) struct Telling<'a> {
    /// The net's names.
    pub(super) names: &'a Names,
    /// The id of the net the events happened in.
    pub(super) id: NetId,
    /// That net; `None` when it cannot be read, an inner net whose token a
    /// transition function holds.
    pub(super) net: Option<&'a Net>,
    /// Its generation, which a `reloaded` carries: 1 for an inner net,
    /// which is in its first generation for as long as it exists.
    pub(super) generation: u64,
    /// Whether the loaded net runs.
    pub(super) running: Running,
}

impl Telling<'_> {
    /// The notification an event of the net's own is told as (PROTOCOL.md
    /// §7): a state notification carrying `at + 1`, `at` being the net's
    /// stamp before it, or a `reloaded` carrying `at`. The tokens a firing
    /// or a token event names go through the projections `lens` holds, and
    /// each token a `landed`, an `added` or a `mutated` tells is told as
    /// `placed` noted it at its event, taken out of it whether told or not,
    /// or as the net has it now where nothing was noted. `took` is how long
    /// the firing this event ends took, when the owner timed it, and 0
    /// otherwise. `carried` names a firing of a net the loaded net replaced
    /// whose function returned: its transition's name there, and its
    /// generation. An event lifted out of an inner net is that net's own,
    /// and is told inside a `nested` line (§12.4).
    pub(super) fn line(
        &self,
        lens: &mut Lens,
        placed: &mut Placed,
        event: &Event,
        at: u64,
        took: Option<Duration>,
        carried: Option<(String, u64)>,
    ) -> Notification {
        let (names, net, running) = (self.names, self.net, self.running);
        let stamp = at + 1;
        let mut told = |place, token| match placed.take(self.id, place, token) {
            Some(noted) => (Some(noted.told), noted.kept),
            None => (
                net.and_then(|net| translate::as_placed(net, place, token)),
                None,
            ),
        };
        match event {
            Event::Reserved {
                firing,
                transition,
                reserved_at,
                due_at,
                tokens,
                room_reserved,
                left_behind,
                times,
                amounts,
            } => Notification::Reserved {
                firing: firing.get(),
                transition: names.transition(*transition),
                reserved_at: iso8601(*reserved_at),
                due_at: due_at.map(iso8601),
                tokens: names.firing_tokens(*transition, &launched_tokens(lens, *firing, tokens)),
                room_reserved: names.room_reserved(room_reserved),
                left_behind: names.left_behind(left_behind),
                times: *times,
                amounts: amounts::moved(names, amounts),
                subnet_marking_stamps: None,
                outer_marking_stamp: None,
                marking_stamp: stamp,
                running: running.is,
                running_stamp: running.stamp,
            },
            // A firing that was reserved took its tokens then, and its
            // launch tells none of them again.
            Event::Launched {
                firing,
                transition,
                launched_at,
                due_at,
                deadline_at,
                tokens,
                launch_value,
                room_reserved,
                left_behind,
                times,
                amounts,
            } => Notification::Launched {
                firing: firing.get(),
                transition: names.transition(*transition),
                launched_at: iso8601(*launched_at),
                due_at: due_at.map(iso8601),
                deadline_at: deadline_at.map(iso8601),
                tokens: tokens.as_ref().map(|tokens| {
                    names.firing_tokens(*transition, &launched_tokens(lens, *firing, tokens))
                }),
                launch_value: translate::launch_value_out(launch_value),
                room_reserved: names.room_reserved(room_reserved),
                left_behind: names.left_behind(left_behind),
                times: *times,
                amounts: amounts::moved(names, amounts),
                subnet_marking_stamps: None,
                outer_marking_stamp: None,
                marking_stamp: stamp,
                running: running.is,
                running_stamp: running.stamp,
            },
            // A firing lands with the time from its `launched` to its
            // landing; one the owner did not time, the host program's
            // inside an inner net, with 0.
            Event::Landed {
                firing,
                transition,
                produced,
                note,
                amounts,
            } => Notification::Landed {
                firing: firing.get(),
                transition: names.transition(*transition),
                produced: {
                    let found: Vec<(PlacedToken, Option<AsPlaced>, Option<bool>)> = produced
                        .iter()
                        .map(|token| {
                            let (told, kept) = told(token.place, token.id);
                            (*token, told, kept)
                        })
                        .collect();
                    names.produced(
                        *transition,
                        &landed_tokens(lens, net, *firing, &found),
                        |place, id| {
                            found
                                .iter()
                                .find(|(token, ..)| (token.place, token.id) == (place, id))
                                .and_then(|(_, told, _)| told.clone())
                        },
                    )
                },
                amounts: amounts::moved(names, amounts),
                note: note.clone(),
                duration_ms: took.map_or(0.0, millis),
                subnet_marking_stamps: None,
                outer_marking_stamp: None,
                marking_stamp: stamp,
                running: running.is,
                running_stamp: running.stamp,
            },
            Event::Failed {
                firing,
                transition,
                kind,
                error,
                put_back,
                abandoned,
                amounts,
            } => Notification::Failed {
                firing: firing.get(),
                transition: names.transition(*transition),
                kind: wire_kind(*kind),
                error: error.clone(),
                amounts: amounts::moved(names, amounts),
                put_back: names.put_back(*transition, &lens.failed(*firing, put_back)),
                abandoned: *abandoned,
                subnet_marking_stamps: None,
                outer_marking_stamp: None,
                marking_stamp: stamp,
                running: running.is,
                running_stamp: running.stamp,
            },
            Event::TryFailed {
                firing,
                transition,
                try_number,
                kind,
                error,
                next_try_at,
                abandoned,
            } => Notification::TryFailed {
                firing: firing.get(),
                transition: names.transition(*transition),
                try_number: *try_number,
                kind: wire_kind(*kind),
                error: error.clone(),
                next_try_at: iso8601(*next_try_at),
                abandoned: *abandoned,
                marking_stamp: stamp,
                running: running.is,
                running_stamp: running.stamp,
            },
            Event::TryLaunched {
                firing,
                transition,
                try_number,
                launched_at,
            } => Notification::TryLaunched {
                firing: firing.get(),
                transition: names.transition(*transition),
                try_number: *try_number,
                launched_at: iso8601(*launched_at),
                marking_stamp: stamp,
                running: running.is,
                running_stamp: running.stamp,
            },
            Event::FunctionReturned {
                firing,
                transition,
                error,
                ..
            } => {
                let (transition, generation) = match carried {
                    Some((name, generation)) => (name, Some(generation)),
                    None => (names.transition(*transition), None),
                };
                Notification::FunctionReturned {
                    firing: firing.get(),
                    transition,
                    generation,
                    error: error.clone(),
                    subnet_marking_stamps: None,
                    outer_marking_stamp: None,
                    marking_stamp: stamp,
                    running: running.is,
                    running_stamp: running.stamp,
                }
            }
            // The token as its event found it: by the time the line is
            // written the same call may have taken it again, and a
            // transition function may hold the inner net it is in.
            event @ (Event::Added { place, token, .. } | Event::Mutated { place, token, .. }) => {
                let told = told(*place, *token);
                token_line(names, net, lens, event, told, stamp, running).expect("a token event")
            }
            event @ Event::Removed { .. } => {
                token_line(names, net, lens, event, (None, None), stamp, running)
                    .expect("a token event")
            }
            Event::AmountAdded {
                place,
                amount,
                level,
            } => {
                let (place, port) = names.split(*place);
                Notification::AmountAdded {
                    place,
                    port,
                    amount: *amount,
                    level: protocol::Level::of(*level),
                    subnet_marking_stamps: None,
                    outer_marking_stamp: None,
                    marking_stamp: stamp,
                    running: running.is,
                    running_stamp: running.stamp,
                }
            }
            Event::AmountRemoved {
                place,
                amount,
                level,
            } => {
                let (place, port) = names.split(*place);
                Notification::AmountRemoved {
                    place,
                    port,
                    amount: *amount,
                    level: protocol::Level::of(*level),
                    subnet_marking_stamps: None,
                    outer_marking_stamp: None,
                    marking_stamp: stamp,
                    running: running.is,
                    running_stamp: running.stamp,
                }
            }
            Event::Switched {
                transition,
                switched_on,
            } => Notification::Switched {
                transition: names.transition(*transition),
                switched_on: *switched_on,
                marking_stamp: stamp,
                running: running.is,
                running_stamp: running.stamp,
            },
            // The parameter's name, which the event carries.
            Event::ParamChanged { name } => Notification::ParamChanged {
                param: name.clone(),
                marking_stamp: stamp,
                running: running.is,
                running_stamp: running.stamp,
            },
            // An `import_marking`: the marking was replaced wholesale and is
            // not told as events (DESIGN §8.1), so a reader refetches. Inside
            // an inner net, a transition function loading a saved cabin,
            // say.
            Event::Resynced => Notification::Reloaded {
                generation: self.generation,
                reason: "resync".into(),
                marking_stamp: at,
                running: running.is,
                running_stamp: running.stamp,
            },
            // An event this runner does not know: say the marking moved in a
            // way it cannot describe.
            _ => Notification::Reloaded {
                generation: self.generation,
                reason: "resync".into(),
                marking_stamp: at,
                running: running.is,
                running_stamp: running.stamp,
            },
        }
    }
}

/// How a failure's kind is told on the wire.
fn wire_kind(kind: FailureKind) -> protocol::FailureKind {
    match kind {
        FailureKind::TransitionFunction => protocol::FailureKind::TransitionFunction,
        FailureKind::PlacementFunction => protocol::FailureKind::PlacementFunction,
        FailureKind::NetFunction => protocol::FailureKind::NetFunction,
        FailureKind::TokenCopy => protocol::FailureKind::TokenCopy,
        FailureKind::ParameterCopy => protocol::FailureKind::ParameterCopy,
        FailureKind::Unplaced => protocol::FailureKind::Unplaced,
        FailureKind::Cancelled => protocol::FailureKind::Cancelled,
        FailureKind::TimedOut => protocol::FailureKind::TimedOut,
        FailureKind::DeadlinePassed => protocol::FailureKind::DeadlinePassed,
        // A kind this runner does not know yet goes by the core's own word
        // for it.
        other => protocol::FailureKind::Other(
            serde_json::to_value(other)
                .ok()
                .and_then(|word| word.as_str().map(str::to_owned))
                .unwrap_or_else(|| format!("{other:?}")),
        ),
    }
}

impl Loaded {
    /// The projections one event of the net `of` (the loaded net for
    /// `None`) goes through, taken out of their records: the net's own, and
    /// each of its subnets', for the places it has for their ports
    /// (PROTOCOL.md §12.7), with what the lines of its firings under way
    /// left out. [`restore`](Loaded::restore) puts them back.
    pub(super) fn lens(&mut self, of: Option<NetId>) -> Lens {
        let (own, left_out, seats) = match of {
            None => (
                self.projection.take(),
                std::mem::take(&mut self.left_out),
                self.seats.clone(),
            ),
            Some(id) => self
                .inner
                .get_mut(&id)
                .map_or_else(Default::default, |inner| {
                    (
                        inner.projection.take(),
                        std::mem::take(&mut inner.left_out),
                        inner.seats.clone(),
                    )
                }),
        };
        let subnets = seats
            .into_iter()
            .map(|seat| SubnetLens {
                place: seat.place,
                id: seat.id,
                projection: self
                    .inner
                    .get_mut(&seat.id)
                    .and_then(|inner| inner.projection.take()),
                windows: seat.windows,
            })
            .collect();
        Lens {
            left_out,
            own,
            subnets,
        }
    }

    /// Puts back what [`lens`](Loaded::lens) took.
    pub(super) fn restore(&mut self, of: Option<NetId>, lens: Lens) {
        match of {
            None => {
                self.projection = lens.own;
                self.left_out = lens.left_out;
            }
            Some(id) => {
                if let Some(inner) = self.inner.get_mut(&id) {
                    inner.projection = lens.own;
                    inner.left_out = lens.left_out;
                }
            }
        }
        for subnet in lens.subnets {
            if let Some(inner) = self.inner.get_mut(&subnet.id) {
                inner.projection = subnet.projection;
            }
        }
    }

    /// Raises the stamps on the far side of the port places a state
    /// notification of the net `of` (the loaded net for `None`) changed,
    /// `changed` being the places it changed as that net names them, and
    /// says what they became (PROTOCOL.md §12.7): for each subnet place one
    /// of whose windows changed, its subnet's new stamp, by the subnet
    /// place's name, the notification's `subnet_marking_stamps`; and when
    /// `of` is a subnet and one of its own ports changed, the new stamp of
    /// the net around it, its `outer_marking_stamp`, which for the loaded
    /// net is `loaded_stamp`. Each net moves once, however many of its
    /// ports changed, and is touched, so that its enabled set is compared.
    /// The caller has raised `of`'s own stamp.
    pub(super) fn cross(
        &mut self,
        of: Option<NetId>,
        changed: &[PlaceId],
        loaded_stamp: &mut u64,
    ) -> (Option<BTreeMap<String, u64>>, Option<u64>) {
        if changed.is_empty() {
            return (None, None);
        }
        let (moved, around): (Vec<(String, NetId)>, Option<Around>) = {
            let (seats, names, around, topology) = match of {
                None => (&self.seats, &self.names, None, None),
                Some(id) => match self.inner.get(&id) {
                    Some(inner) => (
                        &inner.seats,
                        &inner.names,
                        inner.around,
                        inner.topology.as_ref(),
                    ),
                    None => return (None, None),
                },
            };
            let moved = seats
                .iter()
                .filter(|seat| seat.windows.iter().any(|(w, _)| changed.contains(w)))
                .map(|seat| (names.place(seat.place), seat.id))
                .collect();
            let own_port = topology.is_some_and(|topology| {
                topology
                    .places
                    .iter()
                    .any(|place| place.port && changed.contains(&place.id))
            });
            (moved, around.filter(|_| own_port))
        };
        let mut subnets = BTreeMap::new();
        for (name, id) in moved {
            let here = of.map_or(Around::Loaded, Around::Inner);
            let inner = self
                .inner
                .entry(id)
                .or_insert_with(|| Inner::new(None, Vec::new(), None, Some(here)));
            inner.marking_stamp += 1;
            subnets.insert(name, inner.marking_stamp);
            self.touch(id);
        }
        let outer = match around {
            None => None,
            Some(Around::Loaded) => {
                *loaded_stamp += 1;
                Some(*loaded_stamp)
            }
            Some(Around::Inner(id)) => {
                let stamp = self.inner.get_mut(&id).map(|inner| {
                    inner.marking_stamp += 1;
                    inner.marking_stamp
                });
                if stamp.is_some() {
                    self.touch(id);
                }
                stamp
            }
        };
        ((!subnets.is_empty()).then_some(subnets), outer)
    }

    /// The places of its own net where the firing `event` names reserves
    /// room or frees it, of the net `of` (the loaded net for `None`): what
    /// a `reserved`, or a `launched` that took its tokens, reserves, kept
    /// until the `landed` or `failed` that frees it. Room reserved or freed
    /// at a port place is a change of that place, which [`cross`] tells
    /// the net on the far side of (PROTOCOL.md §12.7). A net without
    /// limits keeps nothing.
    ///
    /// [`cross`]: Loaded::cross
    pub(super) fn room_changed(&mut self, of: Option<NetId>, event: &Event) -> Vec<PlaceId> {
        match event {
            Event::Reserved {
                firing,
                room_reserved,
                ..
            }
            | Event::Launched {
                firing,
                room_reserved,
                ..
            } => {
                let own: Vec<PlaceId> = room_reserved
                    .iter()
                    .filter(|each| each.net.is_none())
                    .map(|each| each.place)
                    .collect();
                if !own.is_empty() {
                    self.room_held.insert((of, *firing), own.clone());
                }
                own
            }
            Event::Landed { firing, .. } | Event::Failed { firing, .. }
                if !self.room_held.is_empty() =>
            {
                self.room_held.remove(&(of, *firing)).unwrap_or_default()
            }
            _ => Vec::new(),
        }
    }

    /// Notes that the inner net `id` had an event, so that its enabled set
    /// is compared at the next comparison.
    pub(super) fn touch(&mut self, id: NetId) {
        self.roster.keeps(id);
        self.touched.push(id);
    }

    /// The `added`s and `removed`s of the tokens that came into a
    /// projection's view, or went out of it, with no token event of their
    /// own (PROTOCOL.md §13.4), after a batch's events and before its
    /// `enabled`s, as the Python runner tells them: after a change of a net
    /// parameter a filter names, every token is compared;
    /// after inner events, the tokens they were lifted through, whose keys
    /// may read the nets they hold. The outer net's first, then each inner
    /// net's, `nested`; each line a state notification of its own net.
    fn reproject(
        &mut self,
        outer_stamp: &mut u64,
        params_changed: &[Option<NetId>],
        lifted_through: &[(Option<NetId>, PlaceId, TokenId)],
        out: &mut Vec<Outgoing>,
    ) {
        if params_changed.is_empty() && lifted_through.is_empty() {
            return;
        }
        let running = self.running;
        let mut nets: Vec<Option<NetId>> = vec![None];
        for which in params_changed
            .iter()
            .copied()
            .chain(lifted_through.iter().map(|&(which, ..)| which))
        {
            if !nets.contains(&which) {
                nets.push(which);
            }
        }
        for which in nets {
            let only: Pairs = lifted_through
                .iter()
                .filter(|&&(net, ..)| net == which)
                .map(|&(_, place, token)| (place, token))
                .collect();
            let asks_all = params_changed.contains(&which);
            match which {
                None => {
                    let Some(projection) = self.projection.as_mut() else {
                        continue;
                    };
                    let full = asks_all && projection.reads_params();
                    if !full && only.is_empty() {
                        continue;
                    }
                    let (gone, came) =
                        projection.reconcile(&self.net, (!full).then_some(only.as_slice()));
                    let lines =
                        view_lines(&self.names, &self.net, &gone, &came, outer_stamp, running);
                    for (place, mut line) in lines {
                        let (subnets, _) = self.cross(None, &[place], outer_stamp);
                        line.across(subnets, None);
                        push(out, line);
                    }
                }
                Some(id) => {
                    let Some(inner) = self.inner.get_mut(&id) else {
                        continue;
                    };
                    let Some(projection) = inner.projection.as_mut() else {
                        continue;
                    };
                    let full = asks_all && projection.reads_params();
                    if !full && only.is_empty() {
                        continue;
                    }
                    let Some((found, net)) = find(&self.net, |net| net.id() == id) else {
                        continue;
                    };
                    let (gone, came) =
                        projection.reconcile(net, (!full).then_some(only.as_slice()));
                    let lines = view_lines(
                        &inner.names,
                        net,
                        &gone,
                        &came,
                        &mut inner.marking_stamp,
                        running,
                    );
                    // A token of a subnet's port that comes into view or
                    // goes out of it is a change of the port (§12.7).
                    for (place, mut line) in lines {
                        let (subnets, outer) = self.cross(Some(id), &[place], outer_stamp);
                        line.across(subnets, outer);
                        push(
                            out,
                            Notification::Nested {
                                path: found.path.clone(),
                                nested_id: id.to_string(),
                                event: Box::new(line),
                                marking_stamp: *outer_stamp,
                                running: running.is,
                                running_stamp: running.stamp,
                            },
                        );
                    }
                }
            }
        }
    }

    /// The loaded net's `enabled` ([`compare_outer_enabled`]), then each
    /// touched inner net's ([`compare_inner_enabled`]): the entries as they
    /// stand, or with `after`, as a launch left them.
    ///
    /// [`compare_outer_enabled`]: Loaded::compare_outer_enabled
    /// [`compare_inner_enabled`]: Loaded::compare_inner_enabled
    fn compare_enabled(
        &mut self,
        outer_stamp: u64,
        after: Option<&AfterLaunch>,
        out: &mut Vec<Outgoing>,
    ) {
        self.compare_outer_enabled(outer_stamp, after, out);
        self.compare_inner_enabled(outer_stamp, after, out);
    }

    /// Whether the system began or ended a refusal of a thread in the
    /// loaded net's tree since the last `enabled` told `threads` (PROTOCOL.md
    /// §5, §7.2): it begins at a launch the system refuses a thread while a
    /// call counts, which may be all a call does, a step or an unnamed fire
    /// that launches nothing, a named fire or launch refused
    /// `waiting_for_thread`, or a try due that waits.
    pub(super) fn refusal_moved(&self) -> bool {
        self.net.thread_refused() != self.last_refused
    }

    /// The loaded net's `enabled`, naming each transition whose entry
    /// changed since the last one told, with `threads` when the threads in
    /// use, or whether the system refuses a thread, changed since the last
    /// one told (PROTOCOL.md §7.2): the entries as they stand, or with
    /// `after`, as a launch left them. None is sent where nothing changed.
    pub(super) fn compare_outer_enabled(
        &mut self,
        outer_stamp: u64,
        after: Option<&AfterLaunch>,
        out: &mut Vec<Outgoing>,
    ) {
        let room = match after {
            Some(after) => after.room.clone(),
            None => Room::of(&self.net),
        };
        let now = match after {
            Some(after) => after.outer.clone(),
            None => enablings((&self.net, &[]), &self.names, &room),
        };
        let changed = changed_since(&self.last_enabled, &now);
        self.last_enabled = now;
        let (in_use, refused) = (room.in_use(), room.refused());
        let threads =
            (in_use != self.last_in_use || refused != self.last_refused).then(|| room.wire());
        (self.last_in_use, self.last_refused) = (in_use, refused);
        if !changed.is_empty() || threads.is_some() {
            push(
                out,
                Notification::Enabled {
                    transitions: EnabledTransitions(changed),
                    threads,
                    marking_stamp: outer_stamp,
                    running: self.running.is,
                    running_stamp: self.running.stamp,
                },
            );
        }
    }

    /// The `enabled` of each inner net that had events since it was last
    /// compared, whose ports a change told by another net touched (§12.7),
    /// that a firing took hold of or let go (§12.3), or that is around such
    /// a net, at any depth, `nested`, when an entry changed since the last
    /// one told: after the outer net's, and a net's before those of the
    /// nets inside it, so shallower nets first (PROTOCOL.md §12.4). Not a
    /// state notification, so no stamp moves. A net whose token is gone
    /// is skipped; one a firing took is found where it keeps it. With
    /// `after`, each net's entries are those the launch left, and a net
    /// whose entries it did not take stays touched, to be compared after
    /// the landing.
    fn compare_inner_enabled(
        &mut self,
        outer_stamp: u64,
        after: Option<&AfterLaunch>,
        out: &mut Vec<Outgoing>,
    ) {
        let running = self.running;
        let touched = self.touched.take();
        // Each net touched, and the nets around it, each once.
        let mut found: Vec<(NetId, Found)> = Vec::new();
        let mut seen: HashSet<NetId> = HashSet::new();
        let mut queue = touched;
        let mut next = 0;
        while let Some(&id) = queue.get(next) {
            next += 1;
            if !seen.insert(id) {
                continue;
            }
            let Some((at, _)) = self.find_told(id) else {
                continue;
            };
            queue.extend(
                ancestors(&self.net, &at.levels)
                    .into_iter()
                    .filter(|around| self.inner.contains_key(around)),
            );
            found.push((id, at));
        }
        if let Some(after) = after {
            let later;
            (found, later) = found
                .into_iter()
                .partition(|(id, _)| after.inner_of(*id).is_some());
            for (id, _) in later {
                self.touched.push(id);
            }
        }
        found.sort_by_key(|(_, at)| at.path.len());
        let room = Room::of(&self.net);
        for (id, at) in found {
            let Some(net) = descend(&self.net, &at.levels) else {
                continue;
            };
            let Some(inner) = self.inner.get_mut(&id) else {
                continue;
            };
            inner.see(net);
            inner.last_path.clone_from(&at.path);
            let now = match after.and_then(|after| after.inner_of(id)) {
                Some(enabled) => enabled.to_vec(),
                None => enablings((net, &at.path), &inner.names, &room),
            };
            let changed = changed_since(&inner.last_enabled, &now);
            inner.last_enabled = now;
            if changed.is_empty() {
                continue;
            }
            push(
                out,
                Notification::Nested {
                    path: at.path,
                    nested_id: id.to_string(),
                    event: Box::new(Notification::Enabled {
                        transitions: EnabledTransitions(changed),
                        threads: None,
                        marking_stamp: inner.marking_stamp,
                        running: running.is,
                        running_stamp: running.stamp,
                    }),
                    marking_stamp: outer_stamp,
                    running: running.is,
                    running_stamp: running.stamp,
                },
            );
        }
    }
}

/// The nested ids of the nets on the way down `levels` from `outer`, the
/// loaded net and the last net left out: the nets around the net they
/// lead to, outermost first.
pub(super) fn ancestors(outer: &Net, levels: &[Level]) -> Vec<NetId> {
    let mut nets = Vec::new();
    let mut here = outer;
    for level in levels.iter().take(levels.len().saturating_sub(1)) {
        let Some(below) = descend(here, std::slice::from_ref(level)) else {
            break;
        };
        nets.push(below.id());
        here = below;
    }
    nets
}

impl Owner {
    /// The `enabled` of the loaded net and of every net inside it with a
    /// record, for each whose entries changed with no event: after a change
    /// of the clock, which brings a timed transition due or a recheck that
    /// changes what is enabled (PROTOCOL.md §6.3, §7.2).
    pub(super) fn tell_enabled(&mut self, out: &mut Vec<Outgoing>) {
        let marking_stamp = self.marking_stamp;
        let loaded = self.loaded_mut();
        let ids: Vec<NetId> = loaded.inner.keys().copied().collect();
        for id in ids {
            loaded.touch(id);
        }
        loaded.compare_enabled(marking_stamp, None, out);
    }

    /// Drains the loaded net's log and tells what it holds ([`tell_events`],
    /// the entries an inner launch left, `after`, told after that
    /// launch's `launched`, and `started` when that inner firing began);
    /// takes silently the entries of the inner nets the batch brought;
    /// forgets the records of the inner nets it took away, once no firing
    /// of the loaded net holds a token; then answers the requests whose
    /// firings have all ended. Returns what it told.
    ///
    /// [`tell_events`]: Owner::tell_events
    pub(super) fn tell_now(
        &mut self,
        after: Option<&AfterLaunch>,
        started: InnerStart,
        out: &mut Vec<Outgoing>,
    ) -> Flushed {
        let flushed = self.tell_change(after, started, out);
        self.answer_waits(out);
        flushed
    }

    /// What [`tell_now`](Owner::tell_now) does for a change no request made,
    /// a wake's or a run's turn, in which `keys` failed (PROTOCOL.md §13.1):
    /// the change's own lines, then the keys, then the answers. Each key is
    /// told by the answer that waits for the firing whose end failed it
    /// ([`keys_to_answers`](super::Loaded::keys_to_answers)). In a running
    /// net they stop the run, unless another failure does: the call's own,
    /// `stopped`, or that of a firing told while the net runs. True where
    /// they do, for the caller to stop it. Where they do not, those no
    /// answer tells are told by a `key_failed` notification. The try
    /// `unlaunched` names, due, that the change could not launch is told by
    /// each answer that waits for its firing, and else by the stop of a
    /// running net, which the caller makes, or by a notification
    /// ([`tell_unlaunched`](Owner::tell_unlaunched)); but where another
    /// failure stops the net, by the next call that comes to the try, once
    /// the net has stopped. Beside it, how many launches the change made.
    pub(super) fn tell_unasked(
        &mut self,
        (after, started): (Option<&AfterLaunch>, InnerStart),
        (keys, stopped): (Option<&petritype::KeyRefused>, bool),
        unlaunched: Option<&super::Unlaunched>,
        out: &mut Vec<Outgoing>,
    ) -> (bool, usize) {
        let flushed = self.tell_change(after, started, out);
        let loaded = self.loaded_mut();
        let untold = keys.and_then(|keys| {
            let ended = flushed.ended(loaded.net.id());
            loaded.keys_to_answers(keys, &ended)
        });
        let stop = keys.is_some()
            && loaded.running.is
            && !stopped
            && loaded.failed_while_running.is_none();
        let other = stop || stopped || loaded.failed_while_running.is_some();
        let running = loaded.running.is;
        let unlaunched = unlaunched.filter(|_| !(running && other));
        let answered = unlaunched.is_some_and(|unlaunched| loaded.tell_waits(unlaunched));
        if !stop && let Some(untold) = untold {
            self.tell_key_failed(&untold, out);
        }
        if let Some(unlaunched) = unlaunched.filter(|_| !answered && !running) {
            self.tell_unlaunched(unlaunched, out);
        }
        if !self.loaded_ref().enabled_owed {
            self.answer_waits(out);
        }
        (stop, flushed.launches())
    }

    /// Tells what a run's turn left owed as it was to go on to its own
    /// firing and makes none: the `enabled`s of what its first call changed,
    /// then the answers that completes.
    pub(super) fn turn_told(&mut self, out: &mut Vec<Outgoing>) {
        let marking_stamp = self.marking_stamp;
        let loaded = self.loaded_mut();
        if std::mem::take(&mut loaded.enabled_owed) {
            loaded.compare_enabled(marking_stamp, None, out);
            self.answer_waits(out);
        }
    }

    /// [`tell_now`](Owner::tell_now), but for the answers.
    pub(super) fn tell_change(
        &mut self,
        after: Option<&AfterLaunch>,
        started: InnerStart,
        out: &mut Vec<Outgoing>,
    ) -> Flushed {
        let loaded = self.loaded_mut();
        let (events, placed) = loaded.drain_named();
        // A token the batch put into a nested place may carry nets nobody
        // has seen: their entries are taken now, silently (§7.2), so that
        // the first `enabled` for one reports its first change.
        let moved = loaded.know_new_after(&events);
        let flushed = self.tell_events(events, placed, started, after, out);
        let loaded = self.loaded_mut();
        // A token a firing consumed and did not put back took its inner
        // nets with it (§12.6); while a firing holds a token, here or in a
        // net inside, the nets in it keep their records.
        if moved && loaded.holds_no_token() {
            loaded.prune();
        }
        flushed
    }

    /// Writes one notification per event of `events`, a batch drained from
    /// the net's log, in the order logged: each state notification of the
    /// outer net raising its `marking_stamp` by one, each inner event
    /// `nested` and raising its own net's, each token a line tells as
    /// `placed`, drained with the batch, found it at its event. Then, if
    /// anything happened, the outer `enabled` if an entry, the threads in
    /// use or the refusal of a thread changed, and each touched inner net's
    /// after it; with no event, the outer `enabled` alone where the system
    /// began or ended a refusal of a thread
    /// ([`refusal_moved`](Loaded::refusal_moved)). While a run's turn goes on
    /// to its own firing they are left to that
    /// ([`turn_goes_on`](Loaded::turn_goes_on)).
    ///
    /// Each firing is kept from its `launched` for its log entry, and its
    /// end kept for an answer that names it. One that landed carries the
    /// time its function took, as `placed` noted it, but the host program's,
    /// which carries 0. One of the loaded net that failed is logged with the
    /// time since its `launched`, the inner firing `started` names with the
    /// time since it began, and any other inside with 0.
    ///
    /// A batch one core call logged in which an inner firing was launched
    /// and landed comes with `after_launch`, the entries as that launch
    /// left them: they are compared right after the batch's first
    /// `Launched` at any depth, and the entries as they stand at its end,
    /// as always. What may come into a projection's view is compared at
    /// the end alone, against the net as the landing left it, which lifts
    /// through the same tokens as the launch.
    pub(super) fn tell_events(
        &mut self,
        events: Vec<Event>,
        mut placed: Placed,
        started: InnerStart,
        mut after_launch: Option<&AfterLaunch>,
        out: &mut Vec<Outgoing>,
    ) -> Flushed {
        let generation = self.generation;
        let hosted = self.hosted;
        let marking_stamp = &mut self.marking_stamp;
        let loaded = self.loaded.as_mut().expect("events need a net");
        // Every instant the runner tells is the net's clock's reading as
        // it tells it.
        let now = loaded.net.now();
        let running = loaded.running;
        // What may bring tokens into a projection's view, or take them out
        // of it, with no token event (PROTOCOL.md §13.4): a parameter that
        // changed, in the outer net (`None`) or an inner one, and the tokens
        // inner events were lifted through, by the net that holds them.
        let mut params_changed: Vec<Option<NetId>> = Vec::new();
        let mut lifted_through: Vec<(Option<NetId>, PlaceId, TokenId)> = Vec::new();
        let mut unsettled = Vec::new();
        for event in &events {
            // The first failure told while the net runs stops the run,
            // whoever launched the firing (PROTOCOL.md §6.3): a hosted net's
            // run is the host program's.
            if running.is && !hosted && loaded.failed_while_running.is_none() {
                loaded.failed_while_running = failure_told(event, &loaded.net);
            }
            // The entries a launch left go with the batch's first `Launched`.
            let launched = matches!(
                Lifted::of(event).map_or(event, |lifted| lifted.event),
                Event::Launched { .. }
            );
            let after = if launched { after_launch.take() } else { None };
            if let Some(lifted) = Lifted::of(event) {
                let mut above = None;
                for level in &lifted.levels {
                    // A subnet place holds no token for a key to read.
                    if let Some(token) = level.token {
                        lifted_through.push((above, level.place, token));
                    }
                    above = Some(level.id);
                }
                if matches!(lifted.event, Event::ParamChanged { .. }) {
                    params_changed.push(Some(lifted.nested_id()));
                }
                let id = lifted.nested_id();
                let took = match lifted.event {
                    Event::Landed { firing, .. } if !hosted => placed.took(id, *firing),
                    Event::Failed { firing, .. } => started
                        .filter(|(key, _)| *key == (id, *firing))
                        .map(|(_, at)| loaded.net.real_time().elapsed().saturating_sub(at)),
                    _ => None,
                };
                let took = loaded.took(Some(id), lifted.event, took);
                let (line, moment) = loaded.lift(event, &mut placed, marking_stamp, now, took);
                loaded.keep_end_inside(&lifted, &line);
                push(out, line);
                loaded.tell_held(&moment, *marking_stamp, out, &mut unsettled);
                if after.is_some() {
                    loaded.compare_enabled(*marking_stamp, after, out);
                }
                continue;
            }
            // The connection's projection of the outer net, if it set one,
            // and of its subnets, for its windows: every token a line names
            // goes through the one that covers its place (§12.7, §13.4).
            // A firing of the loaded net that landed took as long as its
            // function did, and one that failed is timed from its `launched`
            // line to this one; the host program's firings the owner does not
            // time.
            let took = match event {
                Event::Landed { firing, .. } if !hosted => placed.took(loaded.net.id(), *firing),
                Event::Failed { firing, .. } if !hosted => loaded
                    .flights
                    .iter()
                    .find(|flight| flight.firing == *firing)
                    .map(|flight| {
                        loaded
                            .net
                            .real_time()
                            .elapsed()
                            .saturating_sub(flight.started)
                    }),
                _ => None,
            };
            let took = loaded.took(None, event, took);
            let returned = match event {
                Event::FunctionReturned { firing, net, .. } => loaded.carried_return(*net, *firing),
                _ => None,
            };
            let mut changed = changed_places(event);
            changed.extend(loaded.room_changed(None, event));
            // Who holds the nets this firing's tokens carry, and the tokens
            // it reads at a port, which the net across sees (§12.7).
            let moment = loaded.hold(None, &[], event, &placed);
            changed.extend(moment.ports.iter().copied());
            let mut lens = loaded.lens(None);
            let names = &loaded.names;
            let net = &loaded.net;
            let stamp = *marking_stamp + 1;
            if matches!(event, Event::ParamChanged { .. }) {
                params_changed.push(None);
            }
            let telling = Telling {
                names,
                id: net.id(),
                net: Some(net),
                generation,
                running,
            };
            let mut notification = telling.line(
                &mut lens,
                &mut placed,
                event,
                *marking_stamp,
                took,
                returned,
            );
            loaded.restore(None, lens);
            // The quiet path (`note_events`) raises the stamp by this
            // rule without building the notification: the two must agree.
            debug_assert_eq!(notification.is_state(), is_state_event(event));
            if notification.is_state() {
                *marking_stamp = stamp;
                // A change of a window is a change of its subnet's port too
                // (§12.7): the subnet's stamp rides along.
                let (subnets, _) = loaded.cross(None, &changed, marking_stamp);
                notification.across(subnets, None);
            }
            loaded.keep_own_end(event, &notification);
            push(out, notification);
            loaded.tell_held(&moment, *marking_stamp, out, &mut unsettled);
            // Every firing of the loaded net is logged at its end, in order
            // with the inner ones, whoever launched it.
            loaded.record_firing(event, now, took);
            if after.is_some() {
                loaded.compare_enabled(*marking_stamp, after, out);
            }
        }
        loaded.settle_held(unsettled, out);
        loaded.reproject(marking_stamp, &params_changed, &lifted_through, out);
        if hosted {
            reconcile(&mut loaded.flights, &loaded.net);
        }
        // A turn that goes on tells them once, after its last change; one
        // that a failure ends has made it.
        if loaded.turn_goes_on && loaded.failed_while_running.is_none() {
            loaded.enabled_owed |= !events.is_empty() || loaded.refusal_moved();
        } else if !events.is_empty() || std::mem::take(&mut loaded.enabled_owed) {
            loaded.enabled_owed = false;
            loaded.compare_enabled(*marking_stamp, None, out);
        } else if loaded.refusal_moved() {
            loaded.compare_outer_enabled(*marking_stamp, None, out);
        }
        Flushed { events }
    }
}

impl Loaded {
    /// How long the firing `event` ends took, `took` as it was timed: 0 where its
    /// transition, of the net `of`, the loaded net for `None`, has no transition
    /// function, since then nothing ran (PROTOCOL.md §7.1).
    pub(super) fn took(
        &self,
        of: Option<NetId>,
        event: &Event,
        took: Option<Duration>,
    ) -> Option<Duration> {
        let (Event::Landed { transition, .. } | Event::Failed { transition, .. }) = event else {
            return took;
        };
        let topology = match of {
            None => Some(&self.topology),
            Some(id) => (self.inner.get(&id)).and_then(|record| record.topology.as_ref()),
        };
        let of_it = topology.and_then(|topology| {
            let at = transition.index() as usize;
            topology.transitions.get(at)
        });
        match of_it {
            Some(each) if each.runs == petritype::Runs::None => Some(Duration::ZERO),
            _ => took,
        }
    }

    /// Keeps the end of a firing of the loaded net, as `told` told it, for
    /// an answer that names it.
    fn keep_own_end(&mut self, event: &Event, told: &Notification) {
        if let Event::Landed { firing, .. } | Event::Failed { firing, .. } = *event
            && let Some(end) = end_of(told, None, None)
        {
            self.ends.insert((self.net.id(), firing), end);
        }
    }

    /// [`keep_own_end`](Loaded::keep_own_end) for a firing inside the inner net
    /// `lifted` happened in, `line` being its `nested` line.
    fn keep_end_inside(&mut self, lifted: &Lifted<'_>, line: &Notification) {
        let id = lifted.nested_id();
        if let Event::Landed { firing, .. } | Event::Failed { firing, .. } = *lifted.event
            && let Notification::Nested {
                path,
                nested_id,
                event,
                ..
            } = line
            && let Some(end) = end_of(event, Some(path.clone()), Some(nested_id.clone()))
        {
            self.ends.insert((id, firing), end);
        }
    }

    /// The transition's name and the generation of the firing `firing` of
    /// the net `net` whose function returned, when the loaded net took it on
    /// from `net`, a net it replaced; `None` for one of its own. Forgotten
    /// once told.
    fn carried_return(&mut self, net: NetId, firing: FiringId) -> Option<(String, u64)> {
        let at = self
            .carried
            .iter()
            .position(|each| each.net == net && each.firing == firing)?;
        let each = self.carried.remove(at);
        Some((each.name, each.generation))
    }
}

/// How the firing a `landed` or a `failed` tells of ended, as an answer
/// names it; `None` for any other notification.
fn end_of(
    told: &Notification,
    path: Option<Vec<protocol::PathStep>>,
    nested_id: Option<String>,
) -> Option<End> {
    let (transition, how) = match told {
        Notification::Landed {
            transition,
            produced,
            amounts,
            note,
            ..
        } => {
            let made = (produced.clone(), amounts.clone(), note.clone());
            (transition, Ok(made))
        }
        Notification::Failed {
            transition,
            kind,
            error,
            ..
        } => (transition, Err((kind.clone(), error.clone()))),
        _ => return None,
    };
    Some(End {
        path,
        nested_id,
        transition: transition.clone(),
        how,
    })
}

/// The failure `event` tells, a cancel excepted, in the loaded net `outer`
/// or, lifted, in a net inside it: the firing, by its net and its id there,
/// and the words its `failed` is told with. `None` for any other event.
fn failure_told(event: &Event, outer: &Net) -> Option<((NetId, FiringId), String)> {
    let (net, event) = match Lifted::of(event) {
        Some(lifted) => (lifted.nested_id(), lifted.event),
        None => (outer.id(), event),
    };
    match event {
        Event::Failed {
            firing,
            transition,
            kind,
            error,
            ..
        } if *kind != FailureKind::Cancelled && !switches_off(outer, net, *transition) => {
            Some(((net, *firing), error.clone()))
        }
        _ => None,
    }
}

/// Whether `transition` of the net `id`, the loaded net `outer` or a net
/// inside it, is switched off when its firing fails, which then stops no
/// run (PROTOCOL.md §6.3).
fn switches_off(outer: &Net, id: NetId, transition: petritype::TransitionId) -> bool {
    let declared = |net: &Net| {
        net.transitions()
            .nth(transition.index() as usize)
            .is_some_and(|(_, info)| info.switched_off_when_failed)
    };
    if outer.id() == id {
        return declared(outer);
    }
    super::address::find(outer, |net| net.id() == id).is_some_and(|(_, net)| declared(net))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every kind the core knows is told by the wire's own word for it,
    /// `token_copy`, which only a Python net tells, among them, and never as
    /// a word this runner does not know.
    #[test]
    fn every_failure_kind_of_the_core_is_told_by_its_wire_kind() {
        for (kind, told) in [
            (
                FailureKind::TransitionFunction,
                protocol::FailureKind::TransitionFunction,
            ),
            (
                FailureKind::PlacementFunction,
                protocol::FailureKind::PlacementFunction,
            ),
            (FailureKind::NetFunction, protocol::FailureKind::NetFunction),
            (FailureKind::TokenCopy, protocol::FailureKind::TokenCopy),
            (
                FailureKind::ParameterCopy,
                protocol::FailureKind::ParameterCopy,
            ),
            (FailureKind::Unplaced, protocol::FailureKind::Unplaced),
            (FailureKind::Cancelled, protocol::FailureKind::Cancelled),
            (FailureKind::TimedOut, protocol::FailureKind::TimedOut),
            (
                FailureKind::DeadlinePassed,
                protocol::FailureKind::DeadlinePassed,
            ),
        ] {
            assert_eq!(wire_kind(kind), told, "{kind:?}");
            assert_eq!(
                serde_json::to_value(&told).unwrap(),
                serde_json::to_value(kind).unwrap(),
                "{kind:?}: the same word"
            );
        }
    }

    fn at(enabling_degree: u32, waiting_for_free_token: bool, firable: bool) -> Enabling {
        Enabling {
            enabling_degree,
            waiting_for_free_token,
            firable,
            ..Enabling::default()
        }
    }

    /// What changed, in the order of the net's transitions as it now
    /// lists them, a name never told standing at degree 0, not waiting,
    /// not firable; a change of firable alone is a change.
    #[test]
    fn what_changed_keeps_the_declared_order_and_a_name_never_told_stood_at_zero() {
        let named = |each: &[(&str, Enabling)]| -> Vec<(String, Enabling)> {
            each.iter()
                .map(|(name, enabling)| ((*name).to_owned(), enabling.clone()))
                .collect()
        };
        let last = named(&[
            ("Walk", at(1, false, true)),
            ("Change", at(1, false, true)),
            ("Rest", at(1, false, true)),
        ]);
        let now = named(&[
            ("Walk", at(1, false, true)),
            ("Change", at(0, true, true)),
            ("Rest", at(1, false, false)),
            ("Apply", at(0, false, false)),
            ("Bake", at(2, false, true)),
        ]);
        assert_eq!(
            changed_since(&last, &now),
            named(&[
                ("Change", at(0, true, true)),
                ("Rest", at(1, false, false)),
                ("Bake", at(2, false, true)),
            ]),
            "Apply was never told and is still at 0; Rest is held back now"
        );
        assert!(changed_since(&now, &now).is_empty());
        assert_eq!(
            changed_since(&[], &now),
            named(&[
                ("Walk", at(1, false, true)),
                ("Change", at(0, true, true)),
                ("Rest", at(1, false, false)),
                ("Bake", at(2, false, true)),
            ])
        );
    }
}
