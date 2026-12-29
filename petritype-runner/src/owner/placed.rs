//! What a batch's lines tell of a token or a net, read as each event
//! happens (PROTOCOL.md §7.1, §12.3, §13.4): a batch is told after the call
//! that logged it, when a token one of its events placed may already be
//! taken again, or replaced, and an inner net may be held by a transition
//! function.

use std::collections::{HashMap, VecDeque};
use std::mem::{Discriminant, discriminant};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use petritype::{Event, FiringId, Net, NetId, PlaceId, Query, TokenId};

use crate::projection;
use crate::translate::{self, AsPlaced};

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

/// What an observer of the loaded net and of every net inside it read at
/// each event: each token a `Landed`, `Added` or `Mutated` names, by its
/// net, place and id, oldest first, a token placed twice in a batch once
/// for each time; the nets the tokens a `Landed` or `Failed` placed carry
/// directly, by the firing's net and its id; how long the function of
/// each firing that landed took; and which firings that may hold a net beside
/// one that lets go of it have had their cancel asked.
#[derive(Debug, Default)]
pub(super) struct Placed {
    /// Whether anyone reads the lines: a hosted net nobody listens to
    /// builds none, so nothing is read for them.
    noting: bool,
    /// The query of each projection `set_filter` has set, by the nested id
    /// of its net.
    queries: HashMap<NetId, Query>,
    tokens: HashMap<(NetId, PlaceId, TokenId), VecDeque<Noted>>,
    carried: HashMap<(NetId, FiringId), Vec<NetId>>,
    /// The time the function of each firing that landed took, by the
    /// firing's net and its id.
    took: HashMap<(NetId, FiringId), Duration>,
    /// By the net and the firing of an event after which a `held` may be told,
    /// and the event's kind: each firing there whose cancel was asked and that
    /// had not ended ([`Net::cancels_asked`]). None noted where there is none.
    asked: HashMap<Happened, Vec<(NetId, FiringId)>>,
}

/// An event of a firing: its net, the firing, and the event's kind.
type Happened = (NetId, FiringId, Discriminant<Event>);

impl Placed {
    /// A record shared with the observer [`observe`] attaches, which notes
    /// while `noting`.
    pub(super) fn shared(noting: bool) -> Arc<Mutex<Placed>> {
        Arc::new(Mutex::new(Placed {
            noting,
            ..Placed::default()
        }))
    }

    /// Notes what `event`, an event of `net`, names, as `net` stands at it.
    fn note(&mut self, event: &Event, net: &Net) {
        if !self.noting {
            return;
        }
        if let Event::Landed { firing, .. }
        | Event::Failed { firing, .. }
        | Event::TryFailed { firing, .. }
        | Event::FunctionReturned { firing, .. } = event
        {
            let asked = net.cancels_asked();
            if !asked.is_empty() {
                let happened = (net.id(), *firing, discriminant(event));
                self.asked.insert(happened, asked);
            }
        }
        match event {
            Event::Landed {
                firing, produced, ..
            } => {
                if let Some(took) = net.function_took(*firing) {
                    self.took.insert((net.id(), *firing), took);
                }
                for token in produced {
                    self.note_token(net, token.place, token.id);
                }
                self.note_carried(net, *firing, produced.iter().map(|t| (t.place, t.id)));
            }
            Event::Failed {
                firing, put_back, ..
            } => self.note_carried(net, *firing, put_back.iter().map(|t| (t.place, t.id))),
            Event::Added { place, token, .. } | Event::Mutated { place, token, .. } => {
                self.note_token(net, *place, *token);
            }
            _ => {}
        }
    }

    fn note_token(&mut self, net: &Net, place: PlaceId, token: TokenId) {
        if let Some(told) = translate::as_placed(net, place, token) {
            let kept = self.judged(net, place, token);
            self.tokens
                .entry((net.id(), place, token))
                .or_default()
                .push_back(Noted { told, kept });
        }
    }

    /// The nets the tokens `placed` of `net` carry directly, kept for the
    /// firing `firing` of `net` when there are any.
    fn note_carried(
        &mut self,
        net: &Net,
        firing: FiringId,
        placed: impl Iterator<Item = (PlaceId, TokenId)>,
    ) {
        let nets: Vec<NetId> = placed
            .filter_map(|(place, token)| net.nested(place, token))
            .flatten()
            .map(|(_, inner)| inner.id())
            .collect();
        if !nets.is_empty() {
            self.carried.insert((net.id(), firing), nets);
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

    /// Whether, as `event`, of the firing `firing` of the net `net`, happened,
    /// the cancel of `holder`, a firing by its net and its id, was asked, the
    /// firing not ended.
    pub(super) fn asked(
        &self,
        (net, firing, event): (NetId, FiringId, &Event),
        holder: (NetId, FiringId),
    ) -> bool {
        self.asked
            .get(&(net, firing, discriminant(event)))
            .is_some_and(|asked| asked.contains(&holder))
    }

    /// Whether the tokens the `Landed` or `Failed` of the firing `firing`
    /// of the net `net` placed carried the net `carried` directly as it
    /// happened.
    pub(super) fn carried(&self, net: NetId, firing: FiringId, carried: NetId) -> bool {
        self.carried
            .get(&(net, firing))
            .is_some_and(|nets| nets.contains(&carried))
    }
}

/// Everything `placed` has noted, taken out of it, for the batch now drained.
pub(super) fn drain(placed: &Mutex<Placed>) -> Placed {
    let mut placed = placed.lock().unwrap_or_else(PoisonError::into_inner);
    Placed {
        noting: placed.noting,
        queries: HashMap::new(),
        tokens: std::mem::take(&mut placed.tokens),
        carried: std::mem::take(&mut placed.carried),
        took: std::mem::take(&mut placed.took),
        asked: std::mem::take(&mut placed.asked),
    }
}

/// Has `placed` note whether anyone reads the lines; nothing noted is kept
/// once nobody does.
pub(super) fn set_noting(placed: &Mutex<Placed>, noting: bool) {
    let mut placed = placed.lock().unwrap_or_else(PoisonError::into_inner);
    placed.noting = noting;
    if !noting {
        placed.tokens.clear();
        placed.carried.clear();
        placed.took.clear();
        placed.asked.clear();
    }
}

/// Has `placed` judge the tokens of the net `net` by `query`, the query of
/// the projection `set_filter` gave it, or by none.
pub(super) fn set_query(placed: &Mutex<Placed>, net: NetId, query: Option<Query>) {
    let mut placed = placed.lock().unwrap_or_else(PoisonError::into_inner);
    match query {
        Some(query) => placed.queries.insert(net, query),
        None => placed.queries.remove(&net),
    };
}

/// Attaches to `net`, the loaded net, the observer that notes in `placed`
/// what each of its events, and those of every net inside it, names.
pub(super) fn observe(net: &mut Net, placed: &Arc<Mutex<Placed>>) {
    let placed = Arc::clone(placed);
    net.observe(move |event, _, net| {
        placed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .note(event, net);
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
        let placed = Placed::shared(true);
        observe(&mut net, &placed);
        let bowl = net.put(shelf, "Bowl".to_owned());
        let nowhere = Query {
            places: Some(Vec::new()),
            ..Query::new()
        };
        set_query(&placed, net.id(), Some(nowhere));
        net.replace(shelf, bowl, "Jug".to_owned()).unwrap();
        let mut told = drain(&placed);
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
        set_noting(&placed, false);
        net.put(shelf, "Cup".to_owned());
        assert!(drain(&placed).tokens.is_empty());
    }
}
