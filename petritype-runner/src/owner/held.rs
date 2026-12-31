//! The nets a firing holds through a token that carries them directly, each
//! told in its own stream (PROTOCOL.md §7.1, §12.3), and a token whose holders
//! change at a port, a change of the port for the net on the other side (§12.7).
//!
//! The lines of a batch are written once the call that made it has returned,
//! when a net may have been taken again, passed on or taken for good. So who
//! holds each net, where the net is and the room its holders keep there are
//! noted as each event happens ([`Holds::note`]), and each `held` line is
//! written from the note of its event.

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use petritype::{
    Does, Event, FiringId, FiringStage, FiringUnderWay, InputToken, Net, NetId, PlaceId, PlaceInfo,
    PlacedToken, RoomReserved, SystemTime, TokenId, TransitionId,
};

use crate::protocol::{self, HeldPlace, Notification, PathStep};
use crate::translate;

use super::address::{Found, Level, found_at, locate, locate_moved};
use super::placed;
use super::room::Room;
use super::waiting::way;
use super::{Inner, Loaded, Outgoing, push};

/// Who holds each net that a token carries directly, and what each firing
/// holds, as of the last event that the observer of the loaded net was told.
///
/// The holders are kept from event to event, since no net can be asked for
/// them all: a subnet does not see the firings of the net around it, which
/// hold the tokens at its ports too.
#[derive(Debug, Default)]
pub(super) struct Holds {
    /// By nested id, each net held now.
    nets: HashMap<NetId, Held>,
    /// By the firing's net and its id there, what it holds, from its
    /// reservation or launch until it lets go. Only a firing that holds a
    /// net is kept.
    firings: HashMap<(NetId, FiringId), Grasp>,
    /// By the same key, each subnet that the firing read whole and that its
    /// function, abandoned, keeps until it returns, with its place in the
    /// firing's net.
    kept: HashMap<(NetId, FiringId), Vec<(PlaceId, NetId)>>,
}

/// One net held.
#[derive(Debug, Default)]
struct Held {
    /// Its holders, in the order its state lists them (PROTOCOL.md §12.3).
    grips: Vec<Grip>,
    /// While a firing that took its token holds it, which a walk of the
    /// marking does not reach.
    taken: Option<Taken>,
}

/// Where a firing that took the token of a net keeps it.
#[derive(Debug, Clone, Copy)]
struct Taken {
    /// The firing's net.
    by: NetId,
    /// The place the token was taken from, and the token.
    place: PlaceId,
    token: TokenId,
    /// The net's position among the token's nets.
    index: usize,
}

/// One firing that holds a net.
#[derive(Debug, Clone, Copy)]
struct Grip {
    /// The firing's net.
    by: NetId,
    firing: FiringId,
    transition: TransitionId,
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

    fn is_of(&self, (net, firing): (NetId, FiringId)) -> bool {
        (self.by, self.firing) == (net, firing)
    }
}

/// What one firing holds.
#[derive(Debug, Default)]
struct Grasp {
    /// The nets its tokens carry directly, in the order of its tokens and
    /// of the nets in each.
    nets: Vec<Carried>,
    /// Whether it failed, its function abandoned: its function's return
    /// lets go of what it holds. The return of the function of a try that
    /// failed before, the firing still kept, lets go of nothing.
    failed: bool,
}

/// A net one firing holds, and how it reached it.
#[derive(Debug)]
struct Carried {
    id: NetId,
    /// The places there where the firing reserved room, given back as it ends.
    room: Vec<PlaceId>,
    /// The place of the firing's own net the token was in, the token, and
    /// whether the firing took it.
    place: PlaceId,
    token: TokenId,
    taken: bool,
}

/// What a `held` line tells of the net `id`, as it stood at the event that
/// the line follows.
#[derive(Debug)]
pub(super) struct HeldNote {
    id: NetId,
    /// The way to it from the net that the event happened in, its holders,
    /// and what was coming to each place where a holder reserved room or gave
    /// it back. All three are empty where nobody reads the lines.
    steps: Vec<PathStep>,
    grips: Vec<Grip>,
    coming: Vec<(PlaceId, u32)>,
}

impl Holds {
    /// Notes what `event`, of the net `net` as the event left it, changed of
    /// who holds the nets its firing's tokens carry, and gives what to tell of
    /// each. Anything but a firing's moment changes nothing, nor does a firing
    /// whose tokens carry no net. `heard` says whether anyone reads the lines.
    pub(super) fn note(&mut self, event: &Event, net: &Net, heard: bool) -> Vec<HeldNote> {
        let mut notes = self.change(event, net, heard);
        if !heard || notes.is_empty() {
            return notes;
        }
        let asked = net.cancels_asked();
        for note in &mut notes {
            let Some(held) = self.nets.get_mut(&note.id) else {
                continue;
            };
            for grip in &mut held.grips {
                grip.cancel_asked |= asked.contains(&(grip.by, grip.firing));
            }
            note.grips.clone_from(&held.grips);
        }
        notes
    }

    /// [`note`](Holds::note), but for who holds each net now.
    fn change(&mut self, event: &Event, net: &Net, heard: bool) -> Vec<HeldNote> {
        let grip =
            |firing: &FiringId, transition: &TransitionId, since: &SystemTime, reserved| Grip {
                by: net.id(),
                firing: *firing,
                transition: *transition,
                reserved,
                between_tries: false,
                cancel_asked: false,
                since: *since,
                around: false,
            };
        match event {
            Event::Reserved {
                firing,
                transition,
                reserved_at,
                tokens,
                room_reserved,
                ..
            } => {
                let grip = grip(firing, transition, reserved_at, true);
                let tokens = tokens.iter().map(held_token);
                self.take_hold(net, grip, tokens, room_reserved, heard)
            }
            Event::Launched {
                firing,
                transition,
                launched_at,
                tokens: Some(tokens),
                room_reserved,
                ..
            } => {
                let grip = grip(firing, transition, launched_at, false);
                let tokens = tokens.iter().map(held_token);
                self.take_hold(net, grip, tokens, room_reserved, heard)
            }
            // A net whose firings hold no net, a flat one among them.
            _ if self.firings.is_empty() && self.kept.is_empty() && !abandons(event) => Vec::new(),
            Event::Launched { firing, .. } => {
                self.hold_otherwise(net, *firing, heard, |grip| grip.reserved = false)
            }
            // Between tries and at its next try, a firing holds what it held.
            Event::TryLaunched { firing, .. } => {
                self.hold_otherwise(net, *firing, heard, |grip| grip.between_tries = false)
            }
            Event::TryFailed {
                firing,
                transition,
                abandoned,
                ..
            } => {
                let mut notes =
                    self.hold_otherwise(net, *firing, heard, |grip| grip.between_tries = true);
                if *abandoned {
                    notes.extend(self.keep_subnets(net, *firing, *transition, true));
                }
                notes
            }
            Event::Failed {
                firing,
                transition,
                abandoned,
                ..
            } => {
                let of = (net.id(), *firing);
                let mut notes = if *abandoned {
                    self.fail_abandoned(net, *firing, heard)
                } else {
                    self.let_go(net, *firing, None, heard)
                };
                if let Some(kept) = self.kept.get(&of) {
                    // The function of its last try keeps what it kept, and the
                    // firing is between tries no more.
                    for &(place, id) in kept {
                        let grips = self.nets.get_mut(&id).map(|held| &mut held.grips);
                        for grip in grips.into_iter().flatten().filter(|grip| grip.is_of(of)) {
                            grip.between_tries = false;
                        }
                        notes.push(note_of(id, step_to_subnet(net, place)));
                    }
                } else if *abandoned {
                    notes.extend(self.keep_subnets(net, *firing, *transition, false));
                }
                notes
            }
            Event::Landed {
                firing, produced, ..
            } => self.let_go(net, *firing, Some(produced), heard),
            Event::FunctionReturned { firing, .. } => {
                let of = (net.id(), *firing);
                // A firing between tries, or on its next, holds what it held.
                let ended = self.firings.get(&of).is_some_and(|grasp| grasp.failed);
                let mut notes = if ended {
                    self.let_go(net, *firing, None, heard)
                } else {
                    Vec::new()
                };
                for (place, id) in self.kept.remove(&of).unwrap_or_default() {
                    self.loosen(id, of);
                    notes.push(note_of(id, step_to_subnet(net, place)));
                }
                notes
            }
            _ => Vec::new(),
        }
    }

    /// Takes on what `each`, a firing of `net` that began before the net was
    /// watched, holds now, as its events would have left it.
    pub(super) fn take_on(&mut self, net: &Net, each: &FiringUnderWay) {
        // A function taken on from a net that this one replaced holds nothing.
        if each.net != net.id() {
            return;
        }
        let between_tries = matches!(each.stage, FiringStage::BetweenTries { .. });
        let grip = Grip {
            by: net.id(),
            firing: each.firing,
            transition: each.transition,
            reserved: each.stage == FiringStage::Reserved,
            between_tries,
            cancel_asked: false,
            since: each.since,
            around: false,
        };
        let room = &each.room_reserved;
        match &each.stage {
            FiringStage::Ended { keeps, .. } => {
                let kept = keeps.iter().map(|&(place, token)| (place, token, false));
                self.take_hold(net, grip, kept, room, false);
                if let Some(grasp) = self.firings.get_mut(&(net.id(), each.firing)) {
                    grasp.failed = true;
                }
            }
            _ => {
                self.take_hold(net, grip, each.tokens.iter().map(held_token), room, false);
            }
        }
        if matches!(
            each.stage,
            FiringStage::Ended { .. } | FiringStage::BetweenTries { abandoned: true }
        ) {
            self.keep_subnets(net, each.firing, each.transition, between_tries);
        }
    }

    /// A firing's first moment, its reservation or its direct launch, `grip`:
    /// it holds each net that `tokens` carry, each by its place, its id and
    /// whether the firing took it, with the room of `room` that is in that net.
    fn take_hold(
        &mut self,
        net: &Net,
        grip: Grip,
        tokens: impl Iterator<Item = (PlaceId, TokenId, bool)>,
        room: &[RoomReserved],
        heard: bool,
    ) -> Vec<HeldNote> {
        let mut grasp = Grasp::default();
        let mut notes = Vec::new();
        for (place, token, taken) in tokens {
            let nets = if taken {
                net.taken_token(place, token)
                    .and_then(|taken| taken.nested())
            } else {
                net.nested(place, token)
            };
            for (index, (name, inner)) in nets.into_iter().flatten().enumerate() {
                let id = inner.id();
                let mut places: Vec<PlaceId> = Vec::new();
                for each in room.iter().filter(|each| each.net == Some(id)) {
                    if !places.contains(&each.place) {
                        places.push(each.place);
                    }
                }
                let held = self.nets.entry(id).or_default();
                held.grips.push(Grip {
                    around: info(net, place).is_some_and(|at| at.port_of.is_some()),
                    ..grip
                });
                held.grips.sort_by_key(Grip::order);
                if taken {
                    held.taken = Some(Taken {
                        by: grip.by,
                        place,
                        token,
                        index,
                    });
                }
                let steps = heard.then(|| steps_to(net, place, token, name));
                notes.push(HeldNote {
                    coming: coming(Some(inner), &places, heard),
                    ..note_of(id, steps)
                });
                grasp.nets.push(Carried {
                    id,
                    room: places,
                    place,
                    token,
                    taken,
                });
            }
        }
        if !grasp.nets.is_empty() {
            self.firings.insert((grip.by, grip.firing), grasp);
        }
        notes
    }

    /// The firing `firing` of `net` goes on holding what it holds, in the way
    /// that `otherwise` gives its grip.
    fn hold_otherwise(
        &mut self,
        net: &Net,
        firing: FiringId,
        heard: bool,
        otherwise: impl Fn(&mut Grip),
    ) -> Vec<HeldNote> {
        let of = (net.id(), firing);
        let Some(grasp) = self.firings.get(&of) else {
            return Vec::new();
        };
        let mut notes = Vec::with_capacity(grasp.nets.len());
        for carried in &grasp.nets {
            let grips = self.nets.get_mut(&carried.id).map(|held| &mut held.grips);
            let own = grips.into_iter().flatten().filter(|grip| grip.is_of(of));
            own.for_each(&otherwise);
            let steps = heard.then(|| carried.steps(net));
            notes.push(note_of(carried.id, steps));
        }
        notes
    }

    /// The firing `firing` of `net` failed, its function abandoned: that
    /// function keeps what it held until it returns, and the room it reserved
    /// in the nets it took comes back now (PROTOCOL.md §5.3). A note for each
    /// net where it held room, its holders unchanged, and for each net if it
    /// was between tries, which it is no more.
    fn fail_abandoned(&mut self, net: &Net, firing: FiringId, heard: bool) -> Vec<HeldNote> {
        let of = (net.id(), firing);
        let Some(grasp) = self.firings.get_mut(&of) else {
            return Vec::new();
        };
        grasp.failed = true;
        let since = abandoned_since(net, firing);
        let mut notes = Vec::new();
        for carried in &mut grasp.nets {
            let Some(held) = self.nets.get_mut(&carried.id) else {
                continue;
            };
            // The token is back in its place.
            held.taken = None;
            let mut between_tries = false;
            for grip in held.grips.iter_mut().filter(|grip| grip.is_of(of)) {
                between_tries |= grip.between_tries;
                grip.reserved = false;
                grip.between_tries = false;
                grip.cancel_asked = false;
                grip.since = since.unwrap_or(grip.since);
            }
            held.grips.sort_by_key(Grip::order);
            let room = std::mem::take(&mut carried.room);
            if !room.is_empty() || between_tries {
                let inner = carried_there(net, carried.place, carried.token, carried.id);
                notes.push(HeldNote {
                    coming: coming(inner.map(|(_, inner)| inner), &room, heard),
                    ..note_of(carried.id, heard.then(|| carried.steps(net)))
                });
            }
        }
        notes
    }

    /// A firing's end, or its abandoned function's return: it lets go of every
    /// net it held. `produced` is what it put where it landed: a net that it
    /// took is in one of those tokens, directly or deeper inside, or is gone
    /// with its token, of which nothing is told. Any other net is where it was.
    fn let_go(
        &mut self,
        net: &Net,
        firing: FiringId,
        produced: Option<&[PlacedToken]>,
        heard: bool,
    ) -> Vec<HeldNote> {
        let of = (net.id(), firing);
        let Some(grasp) = self.firings.remove(&of) else {
            return Vec::new();
        };
        let mut notes = Vec::new();
        for carried in grasp.nets {
            self.loosen(carried.id, of);
            let found = match produced.filter(|_| carried.taken) {
                Some(produced) => passed_on(net, produced, carried.id, heard),
                None => carried_there(net, carried.place, carried.token, carried.id)
                    .map(|(_, inner)| (heard.then(|| carried.steps(net)), inner)),
            };
            let Some((steps, inner)) = found else {
                continue;
            };
            notes.push(HeldNote {
                coming: coming(Some(inner), &carried.room, heard),
                ..note_of(carried.id, steps)
            });
        }
        notes
    }

    /// Takes the firing `of` from the holders of the net `id`.
    fn loosen(&mut self, id: NetId, of: (NetId, FiringId)) {
        let Some(held) = self.nets.get_mut(&id) else {
            return;
        };
        held.grips.retain(|grip| !grip.is_of(of));
        // A token that a firing took has no other holder.
        held.taken = None;
        if held.grips.is_empty() {
            self.nets.remove(&id);
        }
    }

    /// The function of a try of the firing `firing` of `net`, abandoned, keeps
    /// each subnet that `transition` reads whole, the firing `between_tries`
    /// or ended.
    fn keep_subnets(
        &mut self,
        net: &Net,
        firing: FiringId,
        transition: TransitionId,
        between_tries: bool,
    ) -> Vec<HeldNote> {
        let of = (net.id(), firing);
        let mut notes = Vec::new();
        let mut kept = Vec::new();
        for (place, id) in net.subnets_read_whole(transition) {
            let held = self.nets.entry(id).or_default();
            held.grips.push(Grip {
                by: net.id(),
                firing,
                transition,
                reserved: false,
                between_tries,
                cancel_asked: false,
                since: abandoned_since(net, firing).unwrap_or(SystemTime::UNIX_EPOCH),
                around: false,
            });
            held.grips.sort_by_key(Grip::order);
            kept.push((place, id));
            notes.push(note_of(id, step_to_subnet(net, place)));
        }
        if !kept.is_empty() {
            self.kept.insert(of, kept);
        }
        notes
    }

    /// Where a firing that took the token of the net `id` keeps it, while it does.
    fn taken(&self, id: NetId) -> Option<Taken> {
        self.nets.get(&id)?.taken
    }
}

impl Carried {
    /// The way to the net from `net`, the firing's own, where its token is or
    /// was taken from.
    fn steps(&self, net: &Net) -> Vec<PathStep> {
        let found = carried_there(net, self.place, self.token, self.id);
        let name = found.map_or("", |(name, _)| name);
        steps_to(net, self.place, self.token, name)
    }
}

/// A token of a firing by its place, its id and whether the firing took it.
fn held_token(token: &InputToken) -> (PlaceId, TokenId, bool) {
    (token.place, token.id, token.does != Does::Read)
}

/// Whether `event` says that a function was abandoned, which may keep a
/// subnet that its firing read whole.
fn abandons(event: &Event) -> bool {
    matches!(
        event,
        Event::Failed {
            abandoned: true,
            ..
        } | Event::TryFailed {
            abandoned: true,
            ..
        }
    )
}

/// A note of the net `id` at the end of `steps`, `None` where nobody reads the
/// line, with nothing coming, whose holders [`Holds::note`] adds.
fn note_of(id: NetId, steps: Option<Vec<PathStep>>) -> HeldNote {
    HeldNote {
        id,
        steps: steps.unwrap_or_default(),
        grips: Vec::new(),
        coming: Vec::new(),
    }
}

/// What is coming to each of `places` of `net`, where anyone reads the line.
fn coming(net: Option<&Net>, places: &[PlaceId], heard: bool) -> Vec<(PlaceId, u32)> {
    let Some(net) = net.filter(|_| heard) else {
        return Vec::new();
    };
    let each = places.iter();
    each.map(|&place| (place, net.holding(place).coming))
        .collect()
}

/// When the function of the firing `firing` of `net` was launched, as the net
/// lists it once abandoned, by which the library orders holders.
fn abandoned_since(net: &Net, firing: FiringId) -> Option<SystemTime> {
    let listed = net.abandoned().into_iter();
    let mut of_it = listed.filter(|each| each.net == net.id() && each.firing == firing);
    of_it.next().map(|each| each.launched_at)
}

/// The way from `net` to the net `name` in the token `token` of `place`: one
/// step, or, at a port of a subnet place, the subnet's step first.
fn steps_to(net: &Net, place: PlaceId, token: TokenId, name: &str) -> Vec<PathStep> {
    let Some(at) = info(net, place) else {
        return Vec::new();
    };
    let around = at.port_of.and_then(|subnet| info(net, subnet));
    around
        .map(|subnet| translate::subnet_step(subnet.name))
        .into_iter()
        .chain([translate::step(at.name, token, name)])
        .collect()
}

/// The way from `net` to the subnet of its place `place`.
fn step_to_subnet(net: &Net, place: PlaceId) -> Option<Vec<PathStep>> {
    info(net, place).map(|at| vec![translate::subnet_step(at.name)])
}

/// What `net` tells of its place `place`.
fn info(net: &Net, place: PlaceId) -> Option<PlaceInfo<'_>> {
    net.places()
        .find(|&(id, _)| id == place)
        .map(|(_, info)| info)
}

/// The net `id` among those that the token `token`, in `place` of `net` or
/// taken from there by a firing, carries directly, with its name in the token.
fn carried_there(net: &Net, place: PlaceId, token: TokenId, id: NetId) -> Option<(&str, &Net)> {
    let nets = net
        .nested(place, token)
        .or_else(|| net.taken_token(place, token)?.nested())?;
    nets.into_iter().find(|(_, inner)| inner.id() == id)
}

/// The net `id`, which a firing of `net` took, in one of the tokens it
/// `produced`, and, where anyone reads the line, the way to it from `net`;
/// `None` where it is in none.
fn passed_on<'a>(
    net: &'a Net,
    produced: &[PlacedToken],
    id: NetId,
    heard: bool,
) -> Option<(Option<Vec<PathStep>>, &'a Net)> {
    let directly = produced.iter().find_map(|token| {
        let (name, inner) = carried_there(net, token.place, token.id, id)?;
        let steps = heard.then(|| steps_to(net, token.place, token.id, name));
        Some((steps, inner))
    });
    directly.or_else(|| {
        // The firing's function put its token into a net that it passed on.
        produced.iter().find_map(|token| {
            let nets = net.nested(token.place, token.id)?;
            nets.into_iter().find_map(|(name, around)| {
                let found = around.net_in_tree(id)?;
                let steps = heard.then(|| {
                    let steps = steps_to(net, token.place, token.id, name);
                    way(around, &steps, &found.path).0.unwrap_or(steps)
                });
                Some((steps, found.net))
            })
        })
    })
}

/// Where one firing changes who holds a token by its end, for the net across a
/// port (PROTOCOL.md §12.7).
#[derive(Debug, Default)]
pub(super) struct Reading {
    /// The places of its own net where it read a token, and, once its
    /// function is abandoned, where it put back what it took.
    reads: Vec<PlaceId>,
    put_back: Vec<PlaceId>,
    between_tries: bool,
    /// Whether it failed, its function abandoned.
    failed: bool,
}

impl Reading {
    /// Of a firing whose events were not heard, or, where it `failed`, of its
    /// abandoned function, which keeps tokens in `reads`.
    pub(super) fn of(reads: Vec<PlaceId>, between_tries: bool, failed: bool) -> Reading {
        Reading {
            reads,
            put_back: Vec::new(),
            between_tries,
            failed,
        }
    }
}

impl Loaded {
    /// The places of its own net where the firing of `event`, of the net `of`
    /// (the loaded net for `None`), changes who holds a token that it does not
    /// move, which a port's other net sees (PROTOCOL.md §12.7).
    ///
    /// They are where it reads: as it is reserved or launched, as a try of it
    /// fails or is launched, and as it ends. A firing that fails as its function
    /// goes on changes nothing there, since that function holds the token as the
    /// firing did in flight, unless the firing was between tries, which the
    /// token's `held_by` no longer says. As that function returns, they are
    /// where the firing read and where it put back what it took.
    pub(super) fn holders_changed(&mut self, of: Option<NetId>, event: &Event) -> Vec<PlaceId> {
        match event {
            Event::Reserved { firing, tokens, .. }
            | Event::Launched {
                firing,
                tokens: Some(tokens),
                ..
            } => {
                let read = tokens.iter().filter(|token| token.does == Does::Read);
                let reads: Vec<PlaceId> = read.map(|token| token.place).collect();
                if !reads.is_empty() {
                    let reading = Reading {
                        reads: reads.clone(),
                        ..Reading::default()
                    };
                    self.reading.insert((of, *firing), reading);
                }
                reads
            }
            Event::Failed {
                firing,
                abandoned: true,
                put_back,
                ..
            } => {
                let reading = self.reading.entry((of, *firing)).or_default();
                reading.failed = true;
                reading.put_back = put_back.iter().map(|token| token.place).collect();
                if std::mem::take(&mut reading.between_tries) {
                    reading.reads.clone()
                } else {
                    Vec::new()
                }
            }
            _ if self.reading.is_empty() => Vec::new(),
            Event::Launched { firing, .. }
            | Event::TryFailed { firing, .. }
            | Event::TryLaunched { firing, .. } => {
                let Some(reading) = self.reading.get_mut(&(of, *firing)) else {
                    return Vec::new();
                };
                reading.between_tries = matches!(event, Event::TryFailed { .. });
                reading.reads.clone()
            }
            Event::Landed { firing, .. } | Event::Failed { firing, .. } => {
                let ended = self.reading.remove(&(of, *firing));
                ended.map_or_else(Vec::new, |reading| reading.reads)
            }
            Event::FunctionReturned { firing, .. } => {
                // A firing between tries, or on its next, reads what it read.
                match self.reading.entry((of, *firing)) {
                    Entry::Occupied(kept) if kept.get().failed => {
                        let Reading {
                            mut reads,
                            put_back,
                            ..
                        } = kept.remove();
                        reads.extend(put_back);
                        reads
                    }
                    _ => Vec::new(),
                }
            }
            _ => Vec::new(),
        }
    }

    /// One `held` line for each of `notes`, of an event of the net at `path`,
    /// each `nested` in the stream of the net it is about and raising that net's
    /// stamp by one (PROTOCOL.md §7.1), the loaded net's stamp `loaded_stamp` on
    /// the wrapper. Each net is touched, so that its enabled set is compared.
    pub(super) fn tell_held(
        &mut self,
        path: &[PathStep],
        notes: Vec<HeldNote>,
        loaded_stamp: u64,
        out: &mut Vec<Outgoing>,
    ) {
        let running = self.running;
        for note in notes {
            let path = [path, &note.steps].concat();
            let Some(stamp) = self.raise(note.id, &path) else {
                continue;
            };
            let names = self.inner.get(&note.id).map(|record| &record.names);
            let coming = note.coming.iter().map(|&(place, coming)| HeldPlace {
                place: names.map_or_else(|| place.to_string(), |names| names.place(place)),
                coming,
            });
            let line = Notification::Nested {
                path,
                nested_id: note.id.to_string(),
                event: Box::new(Notification::Held {
                    held_by: self.holders(&note.grips),
                    places: (!note.coming.is_empty()).then(|| coming.collect()),
                    marking_stamp: stamp,
                    running: running.is,
                    running_stamp: running.stamp,
                }),
                marking_stamp: loaded_stamp,
                running: running.is,
                running_stamp: running.stamp,
            };
            push(out, line);
            self.touch(note.id);
        }
    }

    /// What [`tell_held`](Loaded::tell_held) keeps of `notes` when nobody is
    /// listening: each net's stamp, raised as its line would.
    pub(super) fn note_held(&mut self, notes: &[HeldNote]) {
        for note in notes {
            self.raise(note.id, &[]);
        }
    }

    /// Raises the stamp of the net `id` and returns it: its record made
    /// silently if it has none, as a request naming it would, at the path
    /// where the net is, or `path`, where it was, for one that is gone.
    fn raise(&mut self, id: NetId, path: &[PathStep]) -> Option<u64> {
        if !self.inner.contains_key(&id) {
            let record = {
                let (path, net) = match self.find_inner(id) {
                    Some((found, net)) => (found.path, Some(net)),
                    None => (path.to_vec(), None),
                };
                let room = Room::of(&self.net);
                Inner::new(net, path, Some(&room), None)
            };
            self.roster.keeps(id);
            self.inner.insert(id, record);
        }
        let record = self.inner.get_mut(&id)?;
        record.marking_stamp += 1;
        Some(record.marking_stamp)
    }

    /// The holders `grips`, named as a net's state names them.
    fn holders(&self, grips: &[Grip]) -> Vec<protocol::Holder> {
        let loaded = self.net.id();
        let each = grips.iter().map(|grip| {
            let by = Some(grip.by).filter(|&by| by != loaded);
            let names = match by {
                None => Some(&self.names),
                Some(by) => self.inner.get(&by).map(|record| &record.names),
            };
            protocol::Holder {
                firing: grip.firing.get(),
                transition: names.map_or_else(
                    || grip.transition.to_string(),
                    |names| names.transition(grip.transition),
                ),
                nested_id: by.map(|by| by.to_string()),
                reserved: grip.reserved,
                between_tries: grip.between_tries,
                cancel_asked: grip.cancel_asked,
            }
        });
        each.collect()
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

    /// The net `id` where a firing that took its token keeps it, while it does.
    fn find_taken(&self, id: NetId) -> Option<(Found, &Net)> {
        let taken = placed::look(&self.watched).holds.taken(id)?;
        let mut levels = if taken.by == self.net.id() {
            Vec::new()
        } else {
            let last = self
                .inner
                .get(&taken.by)
                .map(|record| &record.last_path[..]);
            let (found, _) = locate_moved(&self.net, taken.by, last, &self.roster)?;
            found.levels
        };
        levels.push(Level::Taken {
            place: taken.place,
            token: taken.token,
            index: taken.index,
        });
        found_at(&self.net, levels).filter(|(found, _)| found.nested_id == id)
    }
}
