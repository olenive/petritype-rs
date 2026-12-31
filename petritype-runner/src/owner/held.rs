//! The nets a firing holds through a token that carries them directly, each
//! told in its own stream (PROTOCOL.md §7.1, §12.3), and a read at a port,
//! a change of the port for the net on the other side (§12.7).
//!
//! The lines of a batch are written once the core call that made it has
//! returned, so the net as it stands is the batch's end. Who holds each
//! net, and the room each holder keeps there, is kept here as the lines
//! tell it instead, so that each `held` line is as of its own moment: two
//! readers launched and landed within one step are told held by the
//! first, by both, by the second, and by none.

use std::collections::HashMap;

use petritype::{Does, Event, FiringId, InputToken, Net, NetId, PlaceId, SystemTime, TokenId};

use crate::protocol::{self, HeldPlace, Notification, PathStep};
use crate::translate::{self, Names};

use super::address::{Found, Level, descend, locate, locate_moved};
use super::placed::Placed;
use super::room::Room;
use super::{Inner, Loaded, Outgoing, Seat, push};

/// What the lines have told of the nets firings hold directly: each such
/// net's holders, and what each firing holds.
#[derive(Debug, Default)]
pub(super) struct Holds {
    /// By nested id, each net held now.
    nets: HashMap<NetId, Held>,
    /// By the firing's net (`None` for the loaded net) and its id there,
    /// what it holds, from its reservation or launch until it lets go.
    firings: HashMap<(Option<NetId>, FiringId), Grasp>,
    /// By the same key, the subnets that the firing read whole and that its function,
    /// abandoned, keeps until it returns.
    kept: HashMap<(Option<NetId>, FiringId), Vec<NetId>>,
}

/// One net held, as the lines told it.
#[derive(Debug)]
struct Held {
    /// Its holders, in the order its state lists them (PROTOCOL.md §12.3).
    grips: Vec<Grip>,
    /// While a firing that took its token holds it, which a walk of the
    /// marking does not reach.
    taken: Option<Taken>,
    /// The path its last line was told at.
    path: Vec<PathStep>,
}

/// Where a firing that took the token of a net keeps it.
#[derive(Debug, Clone, Copy)]
struct Taken {
    /// The firing's net, `None` for the loaded net.
    by: Option<NetId>,
    /// The place the token was taken from, and the token.
    place: PlaceId,
    token: TokenId,
    /// The net's position among the token's nets.
    index: usize,
    /// How many steps lead from the firing's net to the net.
    steps: usize,
}

/// One firing that holds a net.
#[derive(Debug, Clone, Copy)]
struct Grip {
    /// The firing's net, `None` for the loaded net.
    by: Option<NetId>,
    firing: FiringId,
    transition: petritype::TransitionId,
    reserved: bool,
    /// Whether the firing is between tries.
    between_tries: bool,
    /// Whether its cancel was asked, the firing not ended.
    cancel_asked: bool,
    /// When it took its tokens, as the library orders holders.
    since: SystemTime,
    /// A firing of the net around the subnet whose port holds the token,
    /// listed before the subnet's own.
    around: bool,
}

impl Grip {
    fn order(&self) -> (SystemTime, bool, u64) {
        (self.since, !self.around, self.firing.get())
    }
}

/// What one firing holds.
#[derive(Debug, Default)]
struct Grasp {
    /// The nets its tokens carry directly, in the order of its tokens and
    /// of the nets in each.
    nets: Vec<Carried>,
    /// The places of its own net where it read a token, and, once its
    /// function is abandoned, where it put back what it took: where its
    /// end changes who holds a token there.
    reads: Vec<PlaceId>,
    put_back: Vec<PlaceId>,
    launched_at: Option<SystemTime>,
    /// Whether it is between tries.
    between_tries: bool,
    /// Whether it failed, its function abandoned: its function's return
    /// lets go of what it holds. The return of the function of a try that
    /// failed before, the firing still kept, lets go of nothing.
    failed: bool,
}

/// A net one firing holds, and how it reached it.
#[derive(Debug)]
struct Carried {
    id: NetId,
    /// The room the firing reserved there, by place, in the order of its
    /// `room_reserved`; given back as it ends.
    room: Vec<(PlaceId, u32)>,
    /// The place of the firing's own net the token was in, and the token.
    place: PlaceId,
    token: TokenId,
    /// How many steps lead from the firing's net to this one.
    steps: usize,
}

/// What one moment of a firing changed besides its own line: the nets to
/// tell `held` to, each with the places whose `coming` changed and the
/// path it is told at, and the places of the firing's own net where a
/// token's holders changed, which a port's other net sees (§12.7).
#[derive(Debug, Default)]
pub(super) struct Moment {
    nets: Vec<(NetId, Vec<PlaceId>, Vec<PathStep>)>,
    pub(super) ports: Vec<PlaceId>,
}

/// A `held` line that tells room, kept until the batch's end, when the room
/// a net's own firings hold beside its holders' is known: where it was
/// written among the lines, its net, the places it tells and the line.
pub(super) struct Unsettled {
    at: usize,
    id: NetId,
    places: Vec<PlaceId>,
    line: Notification,
}

/// A token of the firing's own net and the nets it carries directly, each
/// with its name in the token and its position there, and where it lies.
struct Carrying {
    nets: Vec<(String, NetId, usize)>,
    /// The path down to each net but its own step: the subnet's step first
    /// for a token at a port of a subnet place.
    through: Option<String>,
    /// The token's place name, in the net that holds the token.
    place_name: String,
    taken: bool,
}

impl Loaded {
    /// Keeps what `event`, an event of the net `of` (the loaded net for
    /// `None`) at `path`, changes of who holds the nets its firing's tokens
    /// carry, and says what to tell ([`Moment`]). Anything but a firing's
    /// moment changes nothing. A flat net's firing that reads nothing keeps
    /// nothing. `placed` is what an observer read as the batch's events
    /// happened: where a firing's end left the nets it lets go of, and which
    /// of the firings that hold them still have had their cancel asked.
    pub(super) fn hold(
        &mut self,
        of: Option<NetId>,
        path: &[PathStep],
        event: &Event,
        placed: &Placed,
    ) -> Moment {
        self.follow_the_net(of, path, event);
        let mut moment = self.change_holds(of, path, event, placed);
        self.keep_subnets(of, path, event, &mut moment);
        let (Event::Landed { firing, .. }
        | Event::Failed { firing, .. }
        | Event::TryFailed { firing, .. }
        | Event::FunctionReturned { firing, .. }) = event
        else {
            return moment;
        };
        let loaded = self.net.id();
        let happened = (of.unwrap_or(loaded), *firing, event);
        for (id, ..) in &moment.nets {
            for grip in self
                .holds
                .nets
                .get_mut(id)
                .into_iter()
                .flat_map(|held| &mut held.grips)
            {
                let holder = (grip.by.unwrap_or(loaded), grip.firing);
                grip.cancel_asked |= placed.asked(happened, holder);
            }
        }
        moment
    }

    /// Has the path of each net that the firing of `event` holds begin at `path`, where the
    /// firing's own net `of` is now: a firing of a net around may have moved that net, with
    /// the firing under way in it, since the last line (`rules/nets-inside-nets.md` 20).
    fn follow_the_net(&mut self, of: Option<NetId>, path: &[PathStep], event: &Event) {
        let (Event::Launched { firing, .. }
        | Event::Landed { firing, .. }
        | Event::Failed { firing, .. }
        | Event::TryFailed { firing, .. }
        | Event::TryLaunched { firing, .. }) = event
        else {
            // Nothing launches while an abandoned function runs, so nothing moves its net.
            return;
        };
        if of.is_none() {
            return;
        }
        let grasp = self.holds.firings.get(&(of, *firing));
        for carried in grasp.into_iter().flat_map(|grasp| &grasp.nets) {
            if let Some(held) = self.holds.nets.get_mut(&carried.id) {
                held.path = from_net(path, &held.path, carried.steps);
            }
        }
    }

    /// Adds to `moment` each subnet that the firing of `event`, of the net `of` at `path`,
    /// read whole, where its function was now abandoned and keeps the subnet; where,
    /// abandoned before, it goes on and the firing, between tries, has ended; or where it
    /// has returned.
    fn keep_subnets(
        &mut self,
        of: Option<NetId>,
        path: &[PathStep],
        event: &Event,
        moment: &mut Moment,
    ) {
        let (firing, transition, between_tries) = match event {
            // The function of its last try keeps what it kept.
            Event::Failed { firing, .. } if self.holds.kept.contains_key(&(of, *firing)) => {
                for id in &self.holds.kept[&(of, *firing)] {
                    let Some(held) = self.holds.nets.get_mut(id) else {
                        continue;
                    };
                    for grip in &mut held.grips {
                        if (grip.by, grip.firing) == (of, *firing) {
                            grip.between_tries = false;
                        }
                    }
                    moment.nets.push((*id, Vec::new(), held.path.clone()));
                }
                return;
            }
            Event::Failed {
                firing,
                transition,
                abandoned: true,
                ..
            } => (*firing, *transition, false),
            Event::TryFailed {
                firing,
                transition,
                abandoned: true,
                ..
            } => (*firing, *transition, true),
            Event::FunctionReturned { firing, .. } => {
                for id in self.holds.kept.remove(&(of, *firing)).unwrap_or_default() {
                    let Some(held) = self.holds.nets.get_mut(&id) else {
                        continue;
                    };
                    held.grips
                        .retain(|grip| (grip.by, grip.firing) != (of, *firing));
                    let path = held.path.clone();
                    if held.grips.is_empty() {
                        self.holds.nets.remove(&id);
                    }
                    moment.nets.push((id, Vec::new(), path));
                }
                return;
            }
            _ => return,
        };
        let net = match of {
            None => Some(&self.net),
            Some(id) => locate(&self.net, id, Some(path)).map(|(_, net)| net),
        };
        let names = match of {
            None => Some(&self.names),
            Some(id) => self.inner.get(&id).map(|record| &record.names),
        };
        let (Some(net), Some(names)) = (net, names) else {
            return;
        };
        let mut kept = Vec::new();
        for (place, id) in net.subnets_read_whole(transition) {
            let mut steps = path.to_vec();
            steps.push(translate::subnet_step(&names.place(place)));
            let mut listed = net.abandoned().into_iter();
            let grip = Grip {
                by: of,
                firing,
                transition,
                reserved: false,
                between_tries,
                cancel_asked: false,
                since: listed
                    .find(|each| each.firing == firing)
                    .map_or(SystemTime::UNIX_EPOCH, |each| each.launched_at),
                around: false,
            };
            let held = self.holds.nets.entry(id).or_insert_with(|| Held {
                grips: Vec::new(),
                taken: None,
                path: steps.clone(),
            });
            held.grips.push(grip);
            held.grips.sort_by_key(Grip::order);
            kept.push(id);
            moment.nets.push((id, Vec::new(), steps));
        }
        if !kept.is_empty() {
            self.holds.kept.insert((of, firing), kept);
        }
    }

    /// [`hold`](Loaded::hold), but for whose cancel was asked.
    fn change_holds(
        &mut self,
        of: Option<NetId>,
        path: &[PathStep],
        event: &Event,
        placed: &Placed,
    ) -> Moment {
        match event {
            Event::Reserved {
                firing,
                transition,
                reserved_at,
                tokens,
                room_reserved,
                ..
            } => self.take_hold(
                of,
                path,
                (*firing, *transition, *reserved_at, true),
                tokens,
                room_reserved,
            ),
            Event::Launched {
                firing,
                transition,
                launched_at,
                tokens: Some(tokens),
                room_reserved,
                ..
            } => {
                let moment = self.take_hold(
                    of,
                    path,
                    (*firing, *transition, *launched_at, false),
                    tokens,
                    room_reserved,
                );
                if let Some(grasp) = self.holds.firings.get_mut(&(of, *firing)) {
                    grasp.launched_at = Some(*launched_at);
                }
                moment
            }
            Event::Launched {
                firing,
                launched_at,
                tokens: None,
                ..
            } => {
                let Some(grasp) = self.holds.firings.get_mut(&(of, *firing)) else {
                    return Moment::default();
                };
                grasp.launched_at = Some(*launched_at);
                let mut moment = Moment {
                    nets: Vec::new(),
                    ports: grasp.reads.clone(),
                };
                for carried in &grasp.nets {
                    let Some(held) = self.holds.nets.get_mut(&carried.id) else {
                        continue;
                    };
                    for grip in &mut held.grips {
                        if grip.by == of && grip.firing == *firing {
                            grip.reserved = false;
                        }
                    }
                    moment
                        .nets
                        .push((carried.id, Vec::new(), held.path.clone()));
                }
                moment
            }
            Event::Failed {
                firing,
                abandoned: true,
                put_back,
                ..
            } => {
                // Its function keeps what it held until it returns, and the
                // room it reserved in the nets it took comes back now
                // (PROTOCOL.md §5.3): a `held` for each net where it held
                // room, its holders unchanged, and for each net if it was
                // between tries, which it is no more. The `held_by` of a
                // token it read at a port loses that too, which changes the
                // port (§12.7). The library lists an abandoned function by its
                // launch.
                let grasp = self.holds.firings.entry((of, *firing)).or_default();
                grasp.put_back = put_back.iter().map(|token| token.place).collect();
                grasp.failed = true;
                let since = grasp.launched_at;
                let mut moment = Moment::default();
                if std::mem::take(&mut grasp.between_tries) {
                    moment.ports.clone_from(&grasp.reads);
                }
                for carried in &mut grasp.nets {
                    let places = places_of(&carried.room);
                    carried.room.clear();
                    let Some(held) = self.holds.nets.get_mut(&carried.id) else {
                        continue;
                    };
                    // The token is back in its place.
                    held.taken = None;
                    let mut between_tries = false;
                    for grip in &mut held.grips {
                        if grip.by == of && grip.firing == *firing {
                            between_tries |= grip.between_tries;
                            grip.reserved = false;
                            grip.between_tries = false;
                            grip.cancel_asked = false;
                            if let Some(since) = since {
                                grip.since = since;
                            }
                        }
                    }
                    held.grips.sort_by_key(Grip::order);
                    if !places.is_empty() || between_tries {
                        moment.nets.push((carried.id, places, held.path.clone()));
                    }
                }
                moment
            }
            Event::Landed {
                firing, produced, ..
            } => {
                let produced: Vec<(PlaceId, TokenId)> =
                    produced.iter().map(|each| (each.place, each.id)).collect();
                self.let_go(of, path, *firing, &produced, false, placed)
            }
            Event::Failed { firing, .. } => self.let_go(of, path, *firing, &[], false, placed),
            // A firing between tries, or on its next, holds what it held.
            Event::FunctionReturned { firing, .. }
                if self
                    .holds
                    .firings
                    .get(&(of, *firing))
                    .is_some_and(|grasp| !grasp.failed) =>
            {
                Moment::default()
            }
            Event::FunctionReturned { firing, .. } => {
                self.let_go(of, path, *firing, &[], true, placed)
            }
            // Between tries and at its next try, a firing holds what it
            // held: only who holds is told again, as at a reservation's
            // launch.
            Event::TryFailed { firing, .. } => self.mark_between(of, *firing, true),
            Event::TryLaunched { firing, .. } => self.mark_between(of, *firing, false),
            _ => Moment::default(),
        }
    }

    /// Marks firing `firing` of the net `of` between tries, or not, in each
    /// net it holds: a `held` for each.
    fn mark_between(&mut self, of: Option<NetId>, firing: FiringId, between: bool) -> Moment {
        let Some(grasp) = self.holds.firings.get_mut(&(of, firing)) else {
            return Moment::default();
        };
        grasp.between_tries = between;
        let mut moment = Moment {
            nets: Vec::new(),
            ports: grasp.reads.clone(),
        };
        for carried in &grasp.nets {
            let Some(held) = self.holds.nets.get_mut(&carried.id) else {
                continue;
            };
            for grip in &mut held.grips {
                if grip.by == of && grip.firing == firing {
                    grip.between_tries = between;
                }
            }
            moment
                .nets
                .push((carried.id, Vec::new(), held.path.clone()));
        }
        moment
    }

    /// A firing's first moment, its reservation or its direct launch:
    /// `firing` its id, transition, when and whether it is reserved, at
    /// `tokens`, reserving `room`.
    fn take_hold(
        &mut self,
        of: Option<NetId>,
        path: &[PathStep],
        (firing, transition, since, reserved): (
            FiringId,
            petritype::TransitionId,
            SystemTime,
            bool,
        ),
        tokens: &[InputToken],
        room: &[petritype::RoomReserved],
    ) -> Moment {
        let reads: Vec<PlaceId> = tokens
            .iter()
            .filter(|token| token.does == Does::Read)
            .map(|token| token.place)
            .collect();
        let mut grasp = Grasp {
            reads,
            ..Grasp::default()
        };
        let mut moment = Moment {
            nets: Vec::new(),
            ports: grasp.reads.clone(),
        };
        let (holding, seats) = match of {
            None => (&self.holding, &self.seats),
            Some(id) => match self.inner.get(&id) {
                Some(record) => (&record.holding, &record.seats),
                None => return moment,
            },
        };
        // A token that carries nets lies in a place that holds them, or in
        // a port of a subnet place.
        let carrying: Vec<&InputToken> = tokens
            .iter()
            .filter(|token| holding.contains(&token.place) || window(seats, token.place).is_some())
            .collect();
        if carrying.is_empty() {
            if !grasp.reads.is_empty() {
                self.holds.firings.insert((of, firing), grasp);
            }
            return moment;
        }
        let net = match of {
            None => Some(&self.net),
            Some(id) => locate(&self.net, id, Some(path)).map(|(_, net)| net),
        };
        let names = match of {
            None => &self.names,
            Some(id) => &self.inner[&id].names,
        };
        for token in carrying {
            let found = net
                .and_then(|net| carried_by(net, holding, seats, names, token))
                .or_else(|| self.carried_by_record(path, seats, names, token));
            let Some(found) = found else {
                continue;
            };
            for (name, id, index) in found.nets {
                let mut steps = path.to_vec();
                steps.extend(found.through.as_deref().map(translate::subnet_step));
                steps.push(translate::step(&found.place_name, token.id, &name));
                let room: Vec<(PlaceId, u32)> = room
                    .iter()
                    .filter(|each| each.net == Some(id))
                    .map(|each| (each.place, each.room))
                    .collect();
                let grip = Grip {
                    by: of,
                    firing,
                    transition,
                    reserved,
                    between_tries: false,
                    cancel_asked: false,
                    since,
                    around: found.through.is_some(),
                };
                let held = self.holds.nets.entry(id).or_insert_with(|| Held {
                    grips: Vec::new(),
                    taken: None,
                    path: Vec::new(),
                });
                held.grips.push(grip);
                held.grips.sort_by_key(Grip::order);
                let own_steps = steps.len() - path.len();
                if found.taken {
                    held.taken = Some(Taken {
                        by: of,
                        place: token.place,
                        token: token.id,
                        index,
                        steps: own_steps,
                    });
                }
                held.path.clone_from(&steps);
                moment.nets.push((id, places_of(&room), steps));
                grasp.nets.push(Carried {
                    id,
                    room,
                    place: token.place,
                    token: token.id,
                    steps: own_steps,
                });
            }
        }
        self.holds.firings.insert((of, firing), grasp);
        moment
    }

    /// A firing's end, or its abandoned function's return (`returned`):
    /// it lets go of every net it held. A net gone with its token is told
    /// nothing. `produced`, where a landing put its tokens. Where `placed`
    /// saw a net in a token the landing passed on within its net, or the
    /// failure put back, the net is where that token rested then, though
    /// the same call may have taken it again since; any other is looked
    /// for where it is now.
    fn let_go(
        &mut self,
        of: Option<NetId>,
        path: &[PathStep],
        firing: FiringId,
        produced: &[(PlaceId, TokenId)],
        returned: bool,
        placed: &Placed,
    ) -> Moment {
        let net_id = of.unwrap_or_else(|| self.net.id());
        let seats = match of {
            None => &self.seats[..],
            Some(id) => self
                .inner
                .get(&id)
                .map(|record| &record.seats[..])
                .unwrap_or_default(),
        };
        let Some(grasp) = self.holds.firings.remove(&(of, firing)) else {
            return Moment::default();
        };
        let mut moment = Moment {
            nets: Vec::new(),
            ports: grasp.reads.clone(),
        };
        if returned {
            moment.ports.extend(grasp.put_back.iter().copied());
        }
        for carried in grasp.nets {
            let Some(held) = self.holds.nets.get_mut(&carried.id) else {
                continue;
            };
            held.grips
                .retain(|grip| !(grip.by == of && grip.firing == firing));
            if held.taken.is_some_and(|taken| {
                (taken.by, taken.place, taken.token) == (of, carried.place, carried.token)
            }) {
                held.taken = None;
            }
            // Where the token rests now: where a landing passed it on to
            // within the net that held it, under the id it had there, or
            // where it was, found by a walk otherwise.
            let passed_on = produced
                .iter()
                .find(|&&(place, id)| {
                    id == carried.token
                        && subnet_place(seats, place) == subnet_place(seats, carried.place)
                })
                .map(|&(place, _)| place);
            let mut guess = held.path.clone();
            let own_step = guess.len() == path.len() + 1;
            if let (Some(place), Some(PathStep::Token { place: name, .. })) =
                (passed_on, guess.last_mut())
                && own_step
            {
                *name = match of {
                    None => self.names.place(place),
                    Some(id) => self
                        .inner
                        .get(&id)
                        .map_or_else(|| place.to_string(), |record| record.names.place(place)),
                };
            }
            // A failure puts its tokens back where they were taken from,
            // and it alone ends a firing with nothing produced.
            let failed = !returned && produced.is_empty();
            let at_event = placed.carried(net_id, firing, carried.id)
                && (failed || (passed_on.is_some() && own_step));
            let now = if at_event {
                Some(guess)
            } else {
                locate_moved(&self.net, carried.id, Some(&guess), &self.roster)
                    .map(|(found, _)| found.path)
            };
            if held.grips.is_empty() {
                self.holds.nets.remove(&carried.id);
            } else if let Some(path) = &now {
                held.path.clone_from(path);
            }
            if let Some(path) = now {
                moment
                    .nets
                    .push((carried.id, places_of(&carried.room), path));
            }
        }
        moment
    }

    /// The nets `token` carried, read off the records the runner keeps:
    /// for a token gone by the time its lines are written, consumed within
    /// the same batch, whose nets the marking no longer has. In the order of
    /// their nested ids, which the library gives a token's nets in turn.
    fn carried_by_record(
        &self,
        path: &[PathStep],
        seats: &[Seat],
        names: &Names,
        token: &InputToken,
    ) -> Option<Carrying> {
        let (through, place_name) = match window(seats, token.place) {
            Some((seat, _)) => (Some(names.place(seat)), names.place(token.place)),
            None => (None, names.place(token.place)),
        };
        let wanted = token.id.to_string();
        let depth = path.len() + usize::from(through.is_some()) + 1;
        let mut nets: Vec<(String, NetId, usize)> = self
            .inner
            .iter()
            .filter_map(|(id, record)| {
                let steps = &record.last_path;
                if steps.len() != depth || !steps.starts_with(path) {
                    return None;
                }
                if let Some(subnet) = &through
                    && !matches!(&steps[path.len()], PathStep::Subnet { place } if place == subnet)
                {
                    return None;
                }
                match steps.last()? {
                    PathStep::Token { place, token, net }
                        if *place == place_name && *token == wanted =>
                    {
                        Some((net.clone(), *id, 0))
                    }
                    _ => None,
                }
            })
            .collect();
        if nets.is_empty() {
            return None;
        }
        nets.sort_by_key(|&(_, id, _)| id.get());
        Some(Carrying {
            nets,
            through,
            place_name,
            taken: false,
        })
    }

    /// One `held` line per net `moment` names, each `nested` in that net's
    /// stream and raising its stamp by one (PROTOCOL.md §7.1), the loaded
    /// net's stamp `loaded_stamp` on the wrapper; each net touched, so
    /// that its enabled set is compared. A line that tells room is kept in
    /// `unsettled` for [`settle_held`](Loaded::settle_held).
    pub(super) fn tell_held(
        &mut self,
        moment: &Moment,
        loaded_stamp: u64,
        out: &mut Vec<Outgoing>,
        unsettled: &mut Vec<Unsettled>,
    ) {
        let running = self.running;
        for (id, places, path) in &moment.nets {
            let held_by = self.holders(*id);
            let coming = (!places.is_empty()).then(|| self.coming(*id, places));
            let Some(stamp) = self.raise(*id, path) else {
                continue;
            };
            let line = Notification::Nested {
                path: path.clone(),
                nested_id: id.to_string(),
                event: Box::new(Notification::Held {
                    held_by,
                    places: coming,
                    marking_stamp: stamp,
                    running: running.is,
                    running_stamp: running.stamp,
                }),
                marking_stamp: loaded_stamp,
                running: running.is,
                running_stamp: running.stamp,
            };
            if !places.is_empty() {
                unsettled.push(Unsettled {
                    at: out.len(),
                    id: *id,
                    places: places.clone(),
                    line: line.clone(),
                });
            }
            push(out, line);
            self.touch(*id);
        }
    }

    /// What [`tell_held`](Loaded::tell_held) keeps of `moment` when nobody
    /// is listening: each net's stamp, raised as its line would.
    pub(super) fn note_held(&mut self, moment: &Moment) {
        for (id, _, path) in &moment.nets {
            self.raise(*id, path);
        }
    }

    /// Raises the stamp of the net `id`, told at `path`, and returns it:
    /// its record made silently if it has none, as a request naming it
    /// would.
    fn raise(&mut self, id: NetId, path: &[PathStep]) -> Option<u64> {
        if !self.inner.contains_key(&id) {
            let record = {
                let net = self.find_inner(id).map(|(_, net)| net);
                let room = Room::of(&self.net);
                Inner::new(net, path.to_vec(), Some(&room), None)
            };
            self.roster.keeps(id);
            self.inner.insert(id, record);
        }
        let record = self.inner.get_mut(&id)?;
        record.marking_stamp += 1;
        Some(record.marking_stamp)
    }

    /// The holders of the net `id` as the lines have told them, named as
    /// its state names them.
    fn holders(&self, id: NetId) -> Vec<protocol::Holder> {
        let Some(held) = self.holds.nets.get(&id) else {
            return Vec::new();
        };
        held.grips
            .iter()
            .map(|grip| {
                let names = match grip.by {
                    None => Some(&self.names),
                    Some(by) => self.inner.get(&by).map(|record| &record.names),
                };
                protocol::Holder {
                    firing: grip.firing.get(),
                    transition: names.map_or_else(
                        || grip.transition.to_string(),
                        |names| names.transition(grip.transition),
                    ),
                    nested_id: grip.by.map(|by| by.to_string()),
                    reserved: grip.reserved,
                    between_tries: grip.between_tries,
                    cancel_asked: grip.cancel_asked,
                }
            })
            .collect()
    }

    /// The `coming` of each of `places` of the net `id` as the room its
    /// holders keep there stands: the room of a net's own firings beside it
    /// is added at the batch's end ([`settle_held`](Loaded::settle_held)).
    fn coming(&self, id: NetId, places: &[PlaceId]) -> Vec<HeldPlace> {
        let names = self.inner.get(&id).map(|record| &record.names);
        places
            .iter()
            .map(|&place| HeldPlace {
                place: names.map_or_else(|| place.to_string(), |names| names.place(place)),
                coming: self.held_room(id, place),
            })
            .collect()
    }

    /// The room the firings that hold the net `id` keep at its `place`, as
    /// the lines have told them.
    fn held_room(&self, id: NetId, place: PlaceId) -> u32 {
        let Some(held) = self.holds.nets.get(&id) else {
            return 0;
        };
        held.grips
            .iter()
            .filter_map(|grip| self.holds.firings.get(&(grip.by, grip.firing)))
            .flat_map(|grasp| &grasp.nets)
            .filter(|carried| carried.id == id)
            .flat_map(|carried| &carried.room)
            .filter(|&&(at, _)| at == place)
            .map(|&(_, room)| room)
            .sum()
    }

    /// Adds to each line of `unsettled` the room the net's own firings
    /// hold at each place it tells, beside its holders', now the batch has
    /// ended: what the place holds as coming less what its holders keep
    /// there, which no line of the batch changed, since a net held changes
    /// nothing of its own. With nothing to add, the common case, no line is
    /// written again.
    pub(super) fn settle_held(&self, unsettled: Vec<Unsettled>, out: &mut [Outgoing]) {
        for Unsettled {
            at,
            id,
            places,
            mut line,
        } in unsettled
        {
            let Some((_, net)) = self.find_inner(id) else {
                continue;
            };
            let Notification::Nested { event, .. } = &mut line else {
                continue;
            };
            let Notification::Held {
                places: Some(told), ..
            } = &mut **event
            else {
                continue;
            };
            let mut changed = false;
            for (each, &place) in told.iter_mut().zip(&places) {
                let own = net
                    .holding(place)
                    .coming
                    .saturating_sub(self.held_room(id, place));
                if own > 0 {
                    each.coming = each.coming.saturating_add(own);
                    changed = true;
                }
            }
            if changed
                && let Ok(text) = line.to_line()
                && let Some(slot) = out.get_mut(at)
            {
                *slot = Outgoing::Line(text);
            }
        }
    }

    /// The live inner net `id`, where the marking holds it or, while a
    /// firing that took its token holds it, where that firing keeps it.
    pub(super) fn find_inner(&self, id: NetId) -> Option<(Found, &Net)> {
        self.find_taken(id).or_else(|| {
            let last = self.inner.get(&id).map(|record| &record.last_path[..]);
            locate_moved(&self.net, id, last, &self.roster)
        })
    }

    /// [`find_inner`](Loaded::find_inner), once what changed has been told,
    /// when the roster is level with the marking
    /// ([`know_new`](Loaded::know_new)): a net it does not have, and that no
    /// firing keeps, is gone, and is not looked for.
    pub(super) fn find_told(&self, id: NetId) -> Option<(Found, &Net)> {
        if self.roster.holds(id) {
            return self.find_inner(id);
        }
        let kept = self.find_taken(id);
        assert!(
            kept.is_some()
                || !self.net.checks_kept_answers()
                || locate(&self.net, id, None).is_none(),
            "the roster is level with the marking once a change is told"
        );
        kept
    }

    /// The net `id` where a firing that took its token keeps it, as the
    /// lines told it, while it does.
    fn find_taken(&self, id: NetId) -> Option<(Found, &Net)> {
        let held = self.holds.nets.get(&id)?;
        let taken = held.taken?;
        let (mut levels, around) = match taken.by {
            None => Default::default(),
            Some(by) => {
                let last = self.inner.get(&by).map(|record| &record.last_path[..]);
                let (found, _) = locate_moved(&self.net, by, last, &self.roster)?;
                (found.levels, found.path)
            }
        };
        levels.push(Level::Taken {
            place: taken.place,
            token: taken.token,
            index: taken.index,
        });
        let net = descend(&self.net, &levels).filter(|net| net.id() == id)?;
        let name = match held.path.last() {
            Some(PathStep::Token { net, .. }) => net.clone(),
            _ => String::new(),
        };
        let found = Found {
            levels,
            path: from_net(&around, &held.path, taken.steps),
            nested_id: id,
            name,
        };
        Some((found, net))
    }
}

/// The path to a net told at `told` before, the last `steps` of it made in the net that is at
/// `around` now.
fn from_net(around: &[PathStep], told: &[PathStep], steps: usize) -> Vec<PathStep> {
    [around, &told[told.len() - steps..]].concat()
}

/// The subnet place and the port a place of a net is a window for, by the
/// net's `seats`; `None` for a place of the net's own.
fn window(seats: &[Seat], place: PlaceId) -> Option<(PlaceId, PlaceId)> {
    seats.iter().find_map(|seat| {
        seat.windows
            .iter()
            .find(|&&(window, _)| window == place)
            .map(|&(_, port)| (seat.place, port))
    })
}

/// The subnet place that `place` of a net is a window for, by the net's `seats`; `None` for a
/// place of the net's own. A token's id names it among the places that share this answer: each
/// subnet counts the ids of its tokens apart from the net around it.
fn subnet_place(seats: &[Seat], place: PlaceId) -> Option<PlaceId> {
    window(seats, place).map(|(subnet, _)| subnet)
}

/// The places of `room`, each once, in its order.
fn places_of(room: &[(PlaceId, u32)]) -> Vec<PlaceId> {
    let mut places: Vec<PlaceId> = Vec::new();
    for &(place, _) in room {
        if !places.contains(&place) {
            places.push(place);
        }
    }
    places
}

/// The nets the token `token` of `place`, a place of `net` or one of its
/// windows by `seats`, carries directly, where the token is now: taken and
/// kept by a firing, or lying in its place, read through its subnet at a
/// port.
pub(super) fn token_nets<'a>(
    net: &'a Net,
    seats: &[Seat],
    place: PlaceId,
    token: TokenId,
) -> Option<Vec<(&'a str, &'a Net)>> {
    if let Some(nets) = net
        .taken_token(place, token)
        .and_then(|taken| taken.nested())
    {
        return Some(nets);
    }
    match window(seats, place) {
        Some((seat, port)) => net
            .subnet(seat)
            .and_then(|subnet| subnet.nested(port, token)),
        None => net.nested(place, token),
    }
}

/// The nets `token`, of a firing of `net`, carries directly, where it is
/// now ([`token_nets`]), or passed on, within the net that held it, under
/// the id it had. `None` when that net no longer has it.
fn carried_by(
    net: &Net,
    holding: &[PlaceId],
    seats: &[Seat],
    names: &Names,
    token: &InputToken,
) -> Option<Carrying> {
    let listed = |nets: Vec<(&str, &Net)>| -> Vec<(String, NetId, usize)> {
        nets.into_iter()
            .enumerate()
            .map(|(index, (name, inner))| (name.to_owned(), inner.id(), index))
            .collect()
    };
    let subnet = subnet_place(seats, token.place);
    let found = |nets, taken| Carrying {
        nets,
        through: subnet.map(|subnet| names.place(subnet)),
        place_name: names.place(token.place),
        taken,
    };
    let taken = net.taken_token(token.place, token.id).is_some();
    if let Some(nets) = token_nets(net, seats, token.place, token.id) {
        return Some(found(listed(nets), taken));
    }
    // Passed on by a landing in the same batch: told where it was taken
    // from all the same.
    holding
        .iter()
        .filter(|&&place| subnet_place(seats, place) == subnet)
        .find_map(|&place| net.nested(place, token.id))
        .map(|nets| found(listed(nets), false))
}
