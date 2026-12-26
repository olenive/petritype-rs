//! Which nets the loaded net holds inside it now, kept from change to
//! change: a change of one net among thousands is followed by a look at the
//! tokens it reached, not by a walk of them all.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};

use petritype::{Net, NetId, PlaceId, TokenId};

use super::Around;
use super::address::{Level, Way, walk_all};

/// The inner nets that have had events since something last asked, each once,
/// in the order they first had them.
#[derive(Debug, Default)]
pub(super) struct Touched {
    /// Each net by its turn.
    order: BTreeMap<u64, NetId>,
    turns: HashMap<NetId, u64>,
    next: u64,
}

impl Touched {
    /// Adds the net `id` as the last, unless it is there.
    pub(super) fn push(&mut self, id: NetId) {
        if let Entry::Vacant(vacant) = self.turns.entry(id) {
            vacant.insert(self.next);
            self.order.insert(self.next, id);
            self.next += 1;
        }
    }

    pub(super) fn remove(&mut self, id: NetId) {
        if let Some(turn) = self.turns.remove(&id) {
            self.order.remove(&turn);
        }
    }

    /// The nets, in order, and none from now on.
    pub(super) fn take(&mut self) -> Vec<NetId> {
        self.turns.clear();
        std::mem::take(&mut self.order).into_values().collect()
    }
}

/// Where a net a token carries rides: the net that holds the token, its
/// place there and its id.
type Seat = (NetId, PlaceId, TokenId);

/// What [`Roster::look`] calls with each net that was not there before: the
/// way down to it, the net around it if it is a subnet, and the net.
type Came<'v> = dyn FnMut(&[Way<'_>], Option<Around>, &Net) + 'v;

/// Every net the marking of the loaded net holds, at any depth, as
/// [`walk_all`] comes to them: a net a firing took is not among them until
/// it is put back.
///
/// [`look`](Roster::look) brings it level with the marking. It goes down
/// only where the library says a token came, left or was reached since the
/// last look ([`Net::carriers_reached`]); a net that comes to a token is
/// gone through whole, wherever it was before.
#[derive(Debug, Default)]
pub(super) struct Roster {
    /// Every net there.
    there: HashSet<NetId>,
    /// Where each net rides, but the subnets.
    seats: HashMap<NetId, Seat>,
    /// The nets each token carries directly, by the net that holds the
    /// token, its place and its id.
    carried: HashMap<NetId, HashMap<(PlaceId, TokenId), Vec<NetId>>>,
    /// The subnets of each net there that has any.
    subnets: HashMap<NetId, Vec<NetId>>,
    /// The net around each subnet there, and its subnet place.
    around: HashMap<NetId, (NetId, PlaceId)>,
    /// The nets that may have a record and be there no more: each that left,
    /// and each a record was made for as it was not there, since the last
    /// [`gone`](Roster::gone).
    doubtful: HashSet<NetId>,
    /// The net last looked at: a host program may put another in its place.
    of: Option<NetId>,
}

impl Roster {
    /// Brings the roster level with the marking of `outer`, the loaded net,
    /// and calls `came` with each net that was not there at the last look.
    pub(super) fn look(&mut self, outer: &Net, came: &mut Came<'_>) {
        let whole = self.of != Some(outer.id());
        if whole {
            self.doubtful.extend(self.there.drain());
            *self = Roster {
                of: Some(outer.id()),
                doubtful: std::mem::take(&mut self.doubtful),
                ..Roster::default()
            };
        }
        let mut lapsed = Vec::new();
        self.go_through(outer, whole, &mut Vec::new(), &mut lapsed, came);
        for (id, seat) in lapsed {
            if self.seats.get(&id) == Some(&seat) && !self.carries(seat, id) {
                self.leave(id);
            }
        }
        if outer.checks_kept_answers() {
            self.check(outer);
        }
    }

    /// Whether the net `id` is in the marking.
    pub(super) fn holds(&self, id: NetId) -> bool {
        self.there.contains(&id)
    }

    /// The levels down to the net `id` as it was last looked at; `None` where
    /// it is not in the marking.
    pub(super) fn levels_to(&self, id: NetId) -> Option<Vec<Level>> {
        let mut levels = Vec::new();
        let mut at = id;
        while Some(at) != self.of {
            if let Some(&(holder, place)) = self.around.get(&at) {
                levels.push(Level::Subnet { place });
                at = holder;
                continue;
            }
            let &(holder, place, token) = self.seats.get(&at)?;
            let nets = self.carried.get(&holder)?.get(&(place, token))?;
            levels.push(Level::Token {
                place,
                token,
                index: nets.iter().position(|net| *net == at)?,
            });
            at = holder;
        }
        levels.reverse();
        Some(levels)
    }

    /// Notes that something is kept of the net `id`, which
    /// [`gone`](Roster::gone) then names if it is not there.
    pub(super) fn keeps(&mut self, id: NetId) {
        if !self.holds(id) {
            self.doubtful.insert(id);
        }
    }

    /// The nets something may be kept of that are not there, each named
    /// once.
    pub(super) fn gone(&mut self) -> Vec<NetId> {
        std::mem::take(&mut self.doubtful)
            .into_iter()
            .filter(|&id| !self.holds(id))
            .collect()
    }

    /// Goes through the tokens of `net` that carry nets, those reached since
    /// the last look, or every one with `whole`, and its subnets, `way` the
    /// way down to it. A net whose token is there no more, or was reached,
    /// goes to `lapsed` with the seat it had.
    fn go_through<'a>(
        &mut self,
        net: &'a Net,
        whole: bool,
        way: &mut Vec<Way<'a>>,
        lapsed: &mut Vec<(NetId, Seat)>,
        came: &mut Came<'_>,
    ) {
        let holder = net.id();
        // Asked in any case: the next look counts from this one.
        let reached = net.carriers_reached().filter(|_| !whole);
        let known = self.carried.remove(&holder).unwrap_or_default();
        let (mut kept, before): (HashMap<_, _>, HashMap<_, _>) = match &reached {
            Some(reached) => {
                let mut kept = known;
                let before = reached
                    .iter()
                    .filter_map(|token| kept.remove_entry(token))
                    .collect();
                (kept, before)
            }
            None => (HashMap::new(), known),
        };
        for (&(place, token), nets) in &before {
            lapsed.extend(nets.iter().map(|&id| (id, (holder, place, token))));
        }
        for (place, info) in net.places() {
            // The nets of a port's tokens are the subnet's.
            if info.port_of.is_some() {
                continue;
            }
            if let Some(subnet) = net.subnet(place).filter(|_| info.subnet) {
                let around = if way.is_empty() {
                    Around::Loaded
                } else {
                    Around::Inner(holder)
                };
                way.push(Way::Subnet { place: info.name });
                let new = self.there.insert(subnet.id());
                if new {
                    self.subnets.entry(holder).or_default().push(subnet.id());
                    self.around.insert(subnet.id(), (holder, place));
                    came(way, Some(around), subnet);
                }
                self.go_through(subnet, whole || new, way, lapsed, came);
                way.pop();
                continue;
            }
            if !info.nested {
                continue;
            }
            let tokens: Vec<TokenId> = match &reached {
                Some(reached) => reached
                    .iter()
                    .filter(|(at, _)| *at == place)
                    .map(|&(_, token)| token)
                    .collect(),
                None => net.tokens(place).map(|(token, _)| token).collect(),
            };
            for token in tokens {
                let Some(nets) = net.nested(place, token) else {
                    continue;
                };
                let was = before.get(&(place, token));
                let mut ids = Vec::with_capacity(nets.len());
                for (name, inner) in nets {
                    let id = inner.id();
                    ids.push(id);
                    // One that was in this token at the last look says what
                    // was reached in it since; one from elsewhere may have
                    // been looked at by others since.
                    let stayed = !whole
                        && self.there.contains(&id)
                        && was.is_some_and(|was| was.contains(&id));
                    self.seats.insert(id, (holder, place, token));
                    way.push(Way::Token {
                        place: info.name,
                        token,
                        net: name,
                    });
                    if self.there.insert(id) {
                        came(way, None, inner);
                    }
                    self.go_through(inner, !stayed, way, lapsed, came);
                    way.pop();
                }
                kept.insert((place, token), ids);
            }
        }
        if !kept.is_empty() {
            self.carried.insert(holder, kept);
        }
    }

    /// Whether the token at `seat` carries the net `id`, as last looked at.
    fn carries(&self, (holder, place, token): Seat, id: NetId) -> bool {
        self.carried
            .get(&holder)
            .and_then(|tokens| tokens.get(&(place, token)))
            .is_some_and(|nets| nets.contains(&id))
    }

    /// The net `id` is there no more, and with it each net inside it that
    /// did not go elsewhere.
    fn leave(&mut self, id: NetId) {
        self.seats.remove(&id);
        self.around.remove(&id);
        self.there.remove(&id);
        self.doubtful.insert(id);
        for subnet in self.subnets.remove(&id).unwrap_or_default() {
            self.leave(subnet);
        }
        for ((place, token), nets) in self.carried.remove(&id).unwrap_or_default() {
            for inner in nets {
                if self.seats.get(&inner) == Some(&(id, place, token)) {
                    self.leave(inner);
                }
            }
        }
    }

    /// Checks the roster against a walk of the marking, and panics where
    /// they differ: what a net that checks what it keeps asks.
    fn check(&self, outer: &Net) {
        let mut walked = HashSet::new();
        walk_all(outer, &mut |_, _, _, net| {
            walked.insert(net.id());
            None::<()>
        });
        assert_eq!(
            self.there,
            walked,
            "the roster of the nets inside {:?} is what a walk finds",
            outer.id()
        );
    }
}

#[cfg(test)]
mod tests {
    use petritype::{Lent, NetBuilder, PlaceRef, TakeArc};

    use super::*;

    /// A net of a place `Inside`, a port, for nets like it, and declared
    /// exposed, so that the nets inside it may be written to.
    fn hold() -> (Net, PlaceRef<Net>) {
        let mut b = NetBuilder::new();
        let inside = b.place_nested::<Net>("Inside");
        b.port(inside);
        b.exposed();
        (b.build().unwrap(), inside)
    }

    /// A hold of `count` holds.
    fn full(count: usize) -> Net {
        let (mut net, inside) = hold();
        for _ in 0..count {
            net.put(inside, hold().0);
        }
        net
    }

    /// Looks at `outer`, checks the roster against a walk, and gives the ids
    /// of the nets that came.
    fn look(roster: &mut Roster, outer: &Net) -> Vec<NetId> {
        let mut came = Vec::new();
        roster.look(outer, &mut |_, _, net| came.push(net.id()));
        roster.check(outer);
        for &id in &roster.there {
            let levels = roster.levels_to(id).expect("a net there has a way");
            let net = super::super::address::descend(outer, &levels);
            assert_eq!(net.map(Net::id), Some(id), "the way down to it");
        }
        came
    }

    fn first(net: &Net, place: PlaceRef<Net>) -> TokenId {
        let (token, _) = net.tokens(place.id()).next().expect("a token");
        token
    }

    /// Every way a net comes, goes or moves, at the top and further in, two
    /// of them in one look among them, leaves the roster what a walk finds,
    /// and names each net that came or is gone once.
    #[test]
    fn the_roster_is_what_a_walk_finds_whatever_moved() {
        let (mut outer, inside) = hold();
        let mut roster = Roster::default();
        assert!(look(&mut roster, &outer).is_empty());

        // A net that comes brings those inside it.
        let one = outer.put(inside, full(2));
        let other = outer.put(inside, full(1));
        assert_eq!(look(&mut roster, &outer).len(), 5);
        assert!(look(&mut roster, &outer).is_empty(), "nothing since");
        assert!(roster.gone().is_empty());

        // One moved out of a net that then leaves stays; the rest go.
        let (moved, left) = {
            let nets = outer.nested(inside.id(), one).unwrap();
            let ids: Vec<NetId> = nets[0]
                .1
                .tokens(inside.id())
                .map(|(token, _)| nets[0].1.nested(inside.id(), token).unwrap()[0].1.id())
                .collect();
            (ids[0], [nets[0].1.id(), ids[1]])
        };
        let taken = outer
            .nested_scope(inside.id(), one, |nets| {
                let place = nets[0].1.place_ref::<Net>("Inside").unwrap();
                nets[0].1.take(place, 1).pop().unwrap()
            })
            .unwrap();
        let moved_to = outer.put(inside, taken);
        let away = outer.take(inside, 1).pop().unwrap();
        assert!(look(&mut roster, &outer).is_empty());
        assert!(roster.holds(moved));
        let mut gone = roster.gone();
        gone.sort_by_key(|id| id.get());
        let mut expected = left.to_vec();
        expected.sort_by_key(|id| id.get());
        assert_eq!(gone, expected);
        assert!(roster.gone().is_empty(), "each named once");

        // Changed while it was out, it comes back as a net never seen.
        let mut away = away;
        let place = away.place_ref::<Net>("Inside").unwrap();
        away.put(place, full(1));
        let back = outer.put(inside, away);
        assert_eq!(look(&mut roster, &outer).len(), 4);
        assert!(roster.gone().is_empty());

        // A net put further in, and one taken from there.
        outer
            .nested_scope(inside.id(), back, |nets| {
                let place = nets[0].1.place_ref::<Net>("Inside").unwrap();
                nets[0].1.put(place, hold().0);
                let first = first(nets[0].1, place);
                nets[0].1.remove(place.id(), first).unwrap();
            })
            .unwrap();
        assert_eq!(look(&mut roster, &outer).len(), 1);
        assert_eq!(roster.gone().len(), 1);

        // One in place of another, and all of them at once.
        outer.replace(inside, other, full(3)).unwrap();
        assert_eq!(look(&mut roster, &outer).len(), 4);
        assert_eq!(roster.gone().len(), 2);
        outer.set_tokens(inside, [full(1)]);
        assert_eq!(look(&mut roster, &outer).len(), 2);
        assert!(!roster.holds(moved));
        assert!(outer.nested(inside.id(), moved_to).is_none());

        // Another net in the outer one's place.
        let before = roster.there.len();
        roster.gone();
        let outer = full(3);
        assert_eq!(look(&mut roster, &outer).len(), 3);
        assert_eq!(roster.gone().len(), before);
    }

    /// A net a firing took is not there until it is put back, and one kept
    /// something of while it was not there is named with those gone.
    #[test]
    fn a_net_a_firing_holds_is_not_there_until_it_is_put_back() {
        let mut b = NetBuilder::new();
        let inside = b.place_nested::<Net>("Inside");
        b.seed(inside, [full(1)]);
        let hold = b
            .transition(
                "Hold",
                (TakeArc::new(inside).named("net"),),
                (inside.named("net").passing_on("net"),),
                |net: Lent<Net>| (net.pass_on(),),
            )
            .waits_for_launch()
            .id();
        let mut outer = b.build().unwrap();
        let mut roster = Roster::default();
        assert_eq!(look(&mut roster, &outer).len(), 2);
        let reserved = outer.fire(hold).unwrap().expect("reserved");
        assert!(look(&mut roster, &outer).is_empty());
        let mut gone = roster.gone();
        assert_eq!(gone.len(), 2, "not in the marking");
        let id = gone.pop().unwrap();
        roster.keeps(id);
        outer.cancel(reserved.id()).unwrap();
        assert_eq!(look(&mut roster, &outer).len(), 2);
        assert!(roster.gone().is_empty(), "back again");
        let stranger = full(0).id();
        roster.keeps(stranger);
        assert_eq!(roster.gone(), [stranger]);
    }

    /// The nets touched come out in the order they were first touched since
    /// they were last asked for or removed.
    #[test]
    fn touched_nets_keep_the_order_they_were_first_touched_in() {
        let [one, two, three] = [(); 3].map(|()| hold().0.id());
        let mut touched = Touched::default();
        for id in [two, one, two, three, one] {
            touched.push(id);
        }
        touched.remove(one);
        touched.push(one);
        assert_eq!(touched.take(), [two, three, one]);
        assert!(touched.take().is_empty());
        touched.push(one);
        assert_eq!(touched.take(), [one]);
    }
}
