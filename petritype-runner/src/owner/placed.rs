//! What a batch's lines tell of a token or a net, read as each event
//! happens (PROTOCOL.md §7.1, §12.3, §13.4): a batch is told after the call
//! that logged it, when a token one of its events placed may already be
//! taken again, or replaced, and an inner net may be held by a transition
//! function, passed on or gone.

use std::collections::{HashMap, HashSet, VecDeque};
use std::mem::{Discriminant, discriminant};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use petritype::{Event, FiringId, FiringUnderWay, Net, NetId, PlaceId, Query, TokenId};

use crate::projection;
use crate::translate::{self, AsPlaced};

use super::address::{around_of, walk_all};
use super::held::{HeldNote, Holds};
use super::{Around, Shape, holding};

/// A token as an observer read it at a `Landed`, `Added` or `Mutated`: as
/// the line tells it, and whether the connection's filter kept it then.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Noted {
    /// The token as the line tells it.
    pub(super) told: AsPlaced,
    /// Whether the query of the projection that covers its place kept it
    /// ([`Projection::keeps`](crate::projection::Projection::keeps));
    /// `None` where no projection covers it.
    pub(super) kept: Option<bool>,
}

/// What an observer of the loaded net and of every net inside it keeps from
/// batch to batch, and what it has read for the batch under way.
#[derive(Debug, Default)]
pub(super) struct Watched {
    /// Whether anyone reads the lines: a hosted net nobody listens to
    /// builds none, so nothing is read for them but which nets a `held` would
    /// be about, whose stamps rise all the same.
    noting: bool,
    /// The query of each projection `set_filter` has set, by the nested id
    /// of its net.
    queries: HashMap<NetId, Query>,
    /// Who holds each net a token carries directly, as of the last event,
    /// whether or not anyone reads the lines.
    pub(super) holds: Holds,
    /// Each net inside that the runner has a record of, or is to make one of
    /// for `arrived`.
    known: HashSet<NetId>,
    /// Each net that came into the loaded net since the runner last looked, as
    /// it came: by the time the runner looks it may be gone.
    arrived: HashMap<NetId, Arrived>,
    placed: Placed,
}

/// A net that came into the loaded net, as it came.
#[derive(Debug)]
pub(super) struct Arrived {
    pub(super) shape: Box<Shape>,
    /// For a subnet, the net around it.
    pub(super) around: Option<NetId>,
    /// The functions abandoned in it before: a net that has a firing under way
    /// comes into no other.
    pub(super) under_way: Vec<FiringUnderWay>,
}

/// What the observer read at each event of a batch: each token a `Landed`,
/// `Added` or `Mutated` names, by its net, place and id, oldest first, a
/// token placed twice in a batch once for each time; how long the function of
/// each firing that landed took; and what each event changed of who holds a
/// net.
#[derive(Debug, Default)]
pub(super) struct Placed {
    tokens: HashMap<(NetId, PlaceId, TokenId), VecDeque<Noted>>,
    /// The time the function of each firing that landed took, by the
    /// firing's net and its id.
    took: HashMap<(NetId, FiringId), Duration>,
    /// By each event of a firing that changed who holds a net, what to tell of
    /// it, oldest first where a batch has several of one kind.
    held: HashMap<Happened, VecDeque<Vec<HeldNote>>>,
}

/// An event of a firing: its net, the firing, and the event's kind.
type Happened = (NetId, FiringId, Discriminant<Event>);

impl Watched {
    /// A record shared with the observer [`observe`] attaches, which notes
    /// while `noting`.
    pub(super) fn shared(noting: bool) -> Arc<Mutex<Watched>> {
        Arc::new(Mutex::new(Watched {
            noting,
            ..Watched::default()
        }))
    }

    /// Notes what `event`, an event of `net`, names, as `net` stands at it.
    fn note(&mut self, event: &Event, net: &Net) {
        match event {
            Event::Landed { produced, .. } => {
                for token in produced {
                    self.meet(net, token.place, token.id);
                }
            }
            Event::Added { place, token, .. } | Event::Mutated { place, token, .. } => {
                self.meet(net, *place, *token);
            }
            _ => {}
        }
        let held = self.holds.note(event, net, self.noting);
        if let Some(firing) = firing_of(event)
            && (!held.is_empty() || happens_again(event))
        {
            let happened = (net.id(), firing, discriminant(event));
            let each = self.placed.held.entry(happened).or_default();
            each.push_back(held);
        }
        if !self.noting {
            return;
        }
        match event {
            Event::Landed {
                firing, produced, ..
            } => {
                if let Some(took) = net.function_took(*firing) {
                    self.placed.took.insert((net.id(), *firing), took);
                }
                for token in produced {
                    self.note_token(net, token.place, token.id);
                }
            }
            Event::Added { place, token, .. } | Event::Mutated { place, token, .. } => {
                self.note_token(net, *place, *token);
            }
            _ => {}
        }
    }

    /// Keeps what the lines tell by of each net that the token `token`, placed
    /// in `place` of `net`, brought into the loaded net, at any depth.
    fn meet(&mut self, net: &Net, place: PlaceId, token: TokenId) {
        for (_, came) in net.nested(place, token).into_iter().flatten() {
            if self.known.contains(&came.id()) {
                continue;
            }
            if !self.arrives(came, None) {
                continue;
            }
            walk_all(came, &mut |levels, _, _, inner| {
                let around = around_of(came, levels).map(|around| match around {
                    Around::Loaded => came.id(),
                    Around::Inner(id) => id,
                });
                self.arrives(inner, around);
                None::<()>
            });
        }
    }

    /// Keeps it of `net`, a subnet of the net `around` or a token's: whether a
    /// place of it holds nets.
    fn arrives(&mut self, net: &Net, around: Option<NetId>) -> bool {
        if !self.known.insert(net.id()) {
            return true;
        }
        let under_way = if net.abandoned().is_empty() {
            Vec::new()
        } else {
            net.firings_under_way()
        };
        for each in &under_way {
            self.holds.take_on(net, each);
        }
        let shape = Box::new(Shape::of(net));
        let holds_nets = !holding(&shape.topology).is_empty();
        let arrived = Arrived {
            shape,
            around,
            under_way,
        };
        self.arrived.insert(net.id(), arrived);
        holds_nets
    }

    /// Notes that the runner has a record of each of `nets`.
    pub(super) fn knows(&mut self, nets: impl IntoIterator<Item = NetId>) {
        self.known.extend(nets);
    }

    /// Notes that the runner has dropped its record of the net `id`.
    pub(super) fn forgets(&mut self, id: NetId) {
        self.known.remove(&id);
    }

    /// The nets that came since the runner last looked, taken out of the record.
    pub(super) fn arrived(&mut self) -> HashMap<NetId, Arrived> {
        std::mem::take(&mut self.arrived)
    }

    /// Whether a net came since the runner last looked.
    pub(super) fn has_arrived(&self) -> bool {
        !self.arrived.is_empty()
    }

    fn note_token(&mut self, net: &Net, place: PlaceId, token: TokenId) {
        if let Some(told) = translate::as_placed(net, place, token) {
            let kept = self.judged(net, place, token);
            self.placed
                .tokens
                .entry((net.id(), place, token))
                .or_default()
                .push_back(Noted { told, kept });
        }
    }

    /// Whether the query of the projection that covers `place` of `net`
    /// keeps `token` now, as a [`Lens`](crate::projection::Lens) routes it:
    /// a place `net` has for a port of one of its subnet places by the
    /// subnet's query, under the port's own id; any other by `net`'s own.
    /// `None` where no projection covers it.
    fn judged(&self, net: &Net, place: PlaceId, token: TokenId) -> Option<bool> {
        if self.queries.is_empty() {
            return None;
        }
        let (_, info) = net.places().find(|&(id, _)| id == place)?;
        let (net, place) = match info.port_of {
            Some(seat) => {
                let subnet = net.subnet(seat)?;
                (subnet, subnet.place_named(info.name)?)
            }
            None => (net, place),
        };
        let query = self.queries.get(&net.id())?;
        Some(projection::keeps(query, net, place, token))
    }
}

impl Placed {
    /// The token `token` of `place` in the net `net` as the oldest event
    /// noted for it and not yet told found it, taken out of the record.
    pub(super) fn take(&mut self, net: NetId, place: PlaceId, token: TokenId) -> Option<Noted> {
        let key = (net, place, token);
        let queue = self.tokens.get_mut(&key)?;
        let noted = queue.pop_front();
        if queue.is_empty() {
            self.tokens.remove(&key);
        }
        noted
    }

    /// The time the function of the firing `firing` of the net `net` took,
    /// which landed.
    pub(super) fn took(&self, net: NetId, firing: FiringId) -> Option<Duration> {
        self.took.get(&(net, firing)).copied()
    }

    /// What `event`, of the net `net`, changed of who holds each net that a
    /// token of its firing carries, taken out of the record.
    pub(super) fn held(&mut self, net: NetId, event: &Event) -> Vec<HeldNote> {
        if self.held.is_empty() {
            return Vec::new();
        }
        let happened = firing_of(event).map(|firing| (net, firing, discriminant(event)));
        happened
            .and_then(|happened| self.held.get_mut(&happened)?.pop_front())
            .unwrap_or_default()
    }
}

/// The firing that `event` tells a moment of.
fn firing_of(event: &Event) -> Option<FiringId> {
    match event {
        Event::Reserved { firing, .. }
        | Event::Launched { firing, .. }
        | Event::TryFailed { firing, .. }
        | Event::TryLaunched { firing, .. }
        | Event::Landed { firing, .. }
        | Event::Failed { firing, .. }
        | Event::FunctionReturned { firing, .. } => Some(*firing),
        _ => None,
    }
}

/// Whether a firing may have several events of the kind of `event` in one
/// batch, of which one may change who holds a net and another not: each is
/// then noted, so that each is told what is its own.
fn happens_again(event: &Event) -> bool {
    matches!(
        event,
        Event::TryFailed { .. } | Event::FunctionReturned { .. }
    )
}

/// The record `watched`, to read.
pub(super) fn look(watched: &Mutex<Watched>) -> MutexGuard<'_, Watched> {
    watched.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Everything read for the batch now drained, taken out of `watched`.
pub(super) fn drain(watched: &Mutex<Watched>) -> Placed {
    std::mem::take(&mut look(watched).placed)
}

/// Has `watched` note whether anyone reads the lines; nothing read for them is
/// kept once nobody does.
pub(super) fn set_noting(watched: &Mutex<Watched>, noting: bool) {
    let mut watched = look(watched);
    watched.noting = noting;
    if !noting {
        watched.placed = Placed::default();
    }
}

/// Has `watched` judge the tokens of the net `net` by `query`, the query of
/// the projection `set_filter` gave it, or by none.
pub(super) fn set_query(watched: &Mutex<Watched>, net: NetId, query: Option<Query>) {
    let mut watched = look(watched);
    match query {
        Some(query) => watched.queries.insert(net, query),
        None => watched.queries.remove(&net),
    };
}

/// Attaches to `net`, the loaded net, the observer that notes in `watched`
/// what each of its events, and those of every net inside it, names.
pub(super) fn observe(net: &mut Net, watched: &Arc<Mutex<Watched>>) {
    let watched = Arc::clone(watched);
    net.observe(move |event, _, net| {
        look(&watched).note(event, net);
    });
}

#[cfg(test)]
mod tests {
    use petritype::NetBuilder;

    use super::*;

    /// A token placed and then replaced in one batch is told as each event
    /// found it, in order, judged by the query its net has then, and
    /// nothing is noted while nobody listens.
    #[test]
    fn each_placing_is_told_as_it_was_and_nothing_is_noted_unheard() {
        let mut b = NetBuilder::new();
        let shelf = b.place::<String>("Shelf");
        b.port(shelf);
        let mut net = b.build().unwrap();
        let watched = Watched::shared(true);
        observe(&mut net, &watched);
        let bowl = net.put(shelf, "Bowl".to_owned());
        let nowhere = Query {
            places: Some(Vec::new()),
            ..Query::new()
        };
        set_query(&watched, net.id(), Some(nowhere));
        net.replace(shelf, bowl, "Jug".to_owned()).unwrap();
        let mut told = drain(&watched);
        let seen = |noted: Option<Noted>| noted.map(|noted| (noted.told.label, noted.kept));
        let id = net.id();
        assert_eq!(
            seen(told.take(id, shelf.id(), bowl)),
            Some(("\"Bowl\"".into(), None))
        );
        assert_eq!(
            seen(told.take(id, shelf.id(), bowl)),
            Some(("\"Jug\"".into(), Some(false)))
        );
        assert_eq!(told.take(id, shelf.id(), bowl), None);
        set_noting(&watched, false);
        net.put(shelf, "Cup".to_owned());
        assert!(drain(&watched).tokens.is_empty());
    }
}
