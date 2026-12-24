//! A connection's projection of one net through its filter (PROTOCOL.md
//! §13.4, DESIGN §19.3.12).
//!
//! `set_filter` gives a net (the outer one, or an inner one named by `path`
//! or `nested_id`) a [`Projection`]. Reads ask it which tokens to list
//! ([`Projection::kept`], from the net's key index); the owner asks it, event
//! by event, what the connection is told: a token that arrives or changes
//! is checked against the filter as it was at its event, judged then by an
//! observer of the net, or where it stands when there is no such
//! judgement ([`Net::matches`]); and a token that leaves is told of exactly
//! when the connection was shown it, which only the projection can
//! remember, since the token is gone by the time its event is read.
//!
//! A port place is projected by its subnet's filter, in the reads and the
//! notifications of both nets that see it (PROTOCOL.md §12.7). So a net's
//! own projection covers its own places alone, and a [`Lens`] puts the two
//! together for one event of a net: its own projection for its own places,
//! and its subnets' for the places it has for their ports.

use std::collections::{BTreeSet, HashMap, HashSet};

use petritype::{Filter, FiringId, Net, NetId, Operand, PlaceId, Query, TokenId};

/// `(place, token)` pairs, as the core's events carry them.
pub(crate) type Pairs = Vec<(PlaceId, TokenId)>;

/// A firing, by the nested id of the net it is a firing of and its id
/// there: a projection's tokens may be taken by firings of two nets, its
/// own and, through a port, the net around it, whose ids may be the same.
pub(crate) type Taker = (NetId, FiringId);

/// One net's projection: the query, and what the connection has been shown.
#[derive(Debug)]
pub(crate) struct Projection {
    /// The connection's query: its filter, and the places and prefix it is
    /// limited to, places by id.
    pub(crate) query: Query,
    /// The live tokens the connection has been shown: what the filter kept
    /// as of the last line written. A token keeps its place for as long as
    /// it keeps its id, so the pair names it.
    shown: HashSet<(PlaceId, TokenId)>,
    /// Shown tokens a firing has taken, each with the firing that took it,
    /// until that firing lands or fails: a failure puts them back and names
    /// them again, and the connection must be told exactly those, whatever
    /// other firing has landed meanwhile.
    taken: HashMap<(PlaceId, TokenId), Taker>,
}

/// What a token that changed in place is to the connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Seen {
    /// Shown before and after: `mutated`.
    Mutated,
    /// Hidden before, shown now: `added`, though it did not move.
    Added,
    /// Shown before, hidden now: `removed`, though it did not move.
    Removed,
    /// Hidden before and after: `hidden {kind: "mutated"}`.
    Hidden,
}

impl Projection {
    /// The projection of `net` through `query`, the connection shown what
    /// the query keeps now. `set_filter` announces nothing: the client
    /// changed its view and reads it afresh.
    ///
    /// The query is kept to `net`'s own places ([`own_places`]): what it
    /// says of a port of one of `net`'s subnet places is the subnet's to
    /// say.
    pub(crate) fn new(query: Query, net: &Net) -> Projection {
        let mut projection = Projection {
            query: own_places(query, net),
            shown: HashSet::new(),
            taken: HashMap::new(),
        };
        projection.shown = projection.kept(net).into_iter().collect();
        projection
    }

    /// Every token the query keeps now, in place order then token order,
    /// from the net's key index. The query was checked when it was set,
    /// against this net, whose places and parameters' types never change,
    /// so it is answered as an arc's filter is, a parameter that holds
    /// `None` equal to nothing. Were it refused, it would keep nothing.
    pub(crate) fn kept(&self, net: &Net) -> Pairs {
        net.query_ids(&self.query).unwrap_or_default()
    }

    /// The tokens of one place the filter keeps now, oldest first.
    pub(crate) fn kept_in(&self, net: &Net, place: PlaceId) -> Vec<TokenId> {
        if self
            .query
            .places
            .as_ref()
            .is_some_and(|places| !places.contains(&place))
        {
            return Vec::new();
        }
        let within = Query {
            places: Some(vec![place]),
            ..self.query.clone()
        };
        net.query_ids(&within)
            .unwrap_or_default()
            .into_iter()
            .map(|(_, token)| token)
            .collect()
    }

    /// Whether the query keeps the token where it stands now; false when
    /// the net cannot be read (an inner net whose token a transition
    /// function holds).
    pub(crate) fn keeps(&self, net: Option<&Net>, place: PlaceId, token: TokenId) -> bool {
        net.is_some_and(|net| net.matches(&self.query, place, token).unwrap_or(false))
    }

    /// Whether the filter names a net parameter, so that a change of one
    /// may bring tokens into view or out of it without any token event.
    pub(crate) fn reads_params(&self) -> bool {
        fn names_one(filter: &Filter) -> bool {
            match filter {
                Filter::Compare {
                    operand: Operand::Parameter(_),
                    ..
                } => true,
                Filter::AllOf { filters } => filters.iter().any(names_one),
                _ => false,
            }
        }
        self.query.filter.as_ref().is_some_and(names_one)
    }

    /// A token arrived (`added`): whether the connection is told of it, as
    /// `judged` says the query kept it at its event, or as it stands now
    /// where there is no judgement.
    pub(crate) fn arrived(
        &mut self,
        net: Option<&Net>,
        place: PlaceId,
        token: TokenId,
        judged: Option<bool>,
    ) -> bool {
        let kept = judged.unwrap_or_else(|| self.keeps(net, place, token));
        if kept {
            self.shown.insert((place, token));
        }
        kept
    }

    /// A token left from outside (`removed`): whether the connection is
    /// told of it, which is whether it had been shown.
    pub(crate) fn left(&mut self, place: PlaceId, token: TokenId) -> bool {
        self.shown.remove(&(place, token))
    }

    /// A token changed in place (`mutated`), judged as `judged` says the
    /// query kept it at its event, or as it stands now where there is no
    /// judgement. With neither a judgement nor a net to read, its view is
    /// left as it was.
    pub(crate) fn changed(
        &mut self,
        net: Option<&Net>,
        place: PlaceId,
        token: TokenId,
        judged: Option<bool>,
    ) -> Seen {
        let was = self.shown.contains(&(place, token));
        let now = match (judged, net) {
            (Some(kept), _) => kept,
            (None, Some(_)) => self.keeps(net, place, token),
            (None, None) => was,
        };
        match (was, now) {
            (true, true) => Seen::Mutated,
            (false, true) => {
                self.shown.insert((place, token));
                Seen::Added
            }
            (true, false) => {
                self.shown.remove(&(place, token));
                Seen::Removed
            }
            (false, false) => Seen::Hidden,
        }
    }

    /// Whether the connection was shown this token and is still: what a
    /// `launched` tells of a token the firing reads, which stays where it
    /// is.
    pub(crate) fn shows(&self, place: PlaceId, token: TokenId) -> bool {
        self.shown.contains(&(place, token))
    }

    /// The firing `by` took these tokens (`launched`): the ones the
    /// connection was shown, which are what it is told of.
    pub(crate) fn took(&mut self, by: Taker, consumed: &[(PlaceId, TokenId)]) -> Pairs {
        consumed
            .iter()
            .copied()
            .filter(|pair| {
                let shown = self.shown.remove(pair);
                if shown {
                    self.taken.insert(*pair, by);
                }
                shown
            })
            .collect()
    }

    /// A firing failed (`failed`): of the tokens it took, those the
    /// connection was shown, shown again, since they went back.
    pub(crate) fn failed(&mut self, consumed: &[(PlaceId, TokenId)]) -> Pairs {
        let told: Pairs = consumed
            .iter()
            .copied()
            .filter(|pair| self.taken.remove(pair).is_some())
            .collect();
        self.shown.extend(told.iter().copied());
        told
    }

    /// The firing `by` landed: what it took is gone for good. What other
    /// firings took stays theirs, to be named again should they fail.
    pub(crate) fn landed(&mut self, by: Taker) {
        self.taken.retain(|_, taker| *taker != by);
    }

    /// The tokens that came into view or went out of it with no token
    /// event of their own (a change of a net parameter a filter names,
    /// or of the inner nets a key reads), found by comparing what the
    /// connection was shown with what the filter keeps now: over every
    /// token, or over `only` those. Out of view first, then into view, each
    /// in id order, as the Python runner tells them; the projection is
    /// brought up to date.
    pub(crate) fn reconcile(
        &mut self,
        net: &Net,
        only: Option<&[(PlaceId, TokenId)]>,
    ) -> (Pairs, Pairs) {
        let (gone, came): (BTreeSet<_>, BTreeSet<_>) = match only {
            None => {
                let now: HashSet<(PlaceId, TokenId)> = self.kept(net).into_iter().collect();
                let gone = self
                    .shown
                    .difference(&now)
                    .map(|&(place, token)| (token, place))
                    .collect();
                let came = now
                    .difference(&self.shown)
                    .map(|&(place, token)| (token, place))
                    .collect();
                (gone, came)
            }
            Some(only) => {
                let mut gone = BTreeSet::new();
                let mut came = BTreeSet::new();
                for &(place, token) in only {
                    let live = net.tokens(place).any(|(t, _)| t == token);
                    if !live {
                        continue;
                    }
                    let was = self.shown.contains(&(place, token));
                    let now = net.matches(&self.query, place, token).unwrap_or(false);
                    if was && !now {
                        gone.insert((token, place));
                    } else if now && !was {
                        came.insert((token, place));
                    }
                }
                (gone, came)
            }
        };
        let gone: Pairs = gone
            .into_iter()
            .map(|(token, place)| (place, token))
            .collect();
        let came: Pairs = came
            .into_iter()
            .map(|(token, place)| (place, token))
            .collect();
        for pair in &gone {
            self.shown.remove(pair);
        }
        // Compared against every token kept now, what was shown loses what
        // is gone and gains what came, and is then exactly what is kept now,
        // every token of it live: a token the connection was shown that
        // left without an event the projection saw is among the gone, and
        // told of.
        self.shown.extend(came.iter().copied());
        (gone, came)
    }
}

/// `query` kept to `net`'s own places: the places `net` has for the ports
/// of its subnet places are projected by their subnets' filters, never by
/// `net`'s (PROTOCOL.md §12.7). A net without subnet places keeps the
/// query as it is.
fn own_places(mut query: Query, net: &Net) -> Query {
    let windows: Vec<PlaceId> = net
        .places()
        .filter(|(_, info)| info.port_of.is_some())
        .map(|(id, _)| id)
        .collect();
    if windows.is_empty() {
        return query;
    }
    query.places = Some(match query.places.take() {
        Some(places) => places
            .into_iter()
            .filter(|place| !windows.contains(place))
            .collect(),
        None => net
            .places()
            .filter(|(_, info)| info.port_of.is_none())
            .map(|(id, _)| id)
            .collect(),
    });
    query
}

/// One subnet place of a net, as a [`Lens`] holds it: the subnet's record,
/// the subnet's projection, and the places the net has for its ports, each
/// with the port's own id in the subnet.
#[derive(Debug)]
pub(crate) struct SubnetLens {
    /// The subnet place, in the net the lens is of.
    pub(crate) place: PlaceId,
    /// The subnet's nested id: whose record the projection goes back to.
    pub(crate) id: NetId,
    /// Each window, and the port it is for, by its id in the subnet.
    pub(crate) windows: Vec<(PlaceId, PlaceId)>,
    /// The subnet's projection, while `set_filter` has set one.
    pub(crate) projection: Option<Projection>,
}

/// What a connection is told of the tokens one event of a net names
/// (PROTOCOL.md §12.7, §13.4): the net's own projection decides for its own
/// places, and a subnet's for the places the net has for the subnet's
/// ports, which it reads under the port's own id in the subnet. A place no
/// projection covers is told as it is.
///
/// The projections are taken out of the owner's records for the length of
/// one event and put back after it, since an event of a subnet in the same
/// batch goes through the subnet's projection on its own.
#[derive(Debug)]
pub(crate) struct Lens {
    /// The nested id of the net it is of: whose firings its events tell.
    pub(crate) net: NetId,
    /// The net's own projection.
    pub(crate) own: Option<Projection>,
    /// The net's subnet places.
    pub(crate) subnets: Vec<SubnetLens>,
}

impl Lens {
    /// The projection that decides for `place` of `net`, the net that
    /// projection reads (`net` itself, or the subnet of a window), and the
    /// place's id there; `None` when no projection covers it.
    fn route<'n>(
        &mut self,
        net: Option<&'n Net>,
        place: PlaceId,
    ) -> Option<(&mut Projection, Option<&'n Net>, PlaceId)> {
        for subnet in &mut self.subnets {
            if let Some(&(_, port)) = subnet.windows.iter().find(|(window, _)| *window == place) {
                let inside = net.and_then(|net| net.subnet(subnet.place));
                return subnet
                    .projection
                    .as_mut()
                    .map(|projection| (projection, inside, port));
            }
        }
        self.own.as_mut().map(|projection| (projection, net, place))
    }

    /// [`Projection::arrived`], or true where no projection covers the
    /// place: a token that arrived, or that a firing placed (`landed`).
    pub(crate) fn arrived(
        &mut self,
        net: Option<&Net>,
        place: PlaceId,
        token: TokenId,
        judged: Option<bool>,
    ) -> bool {
        self.route(net, place)
            .is_none_or(|(projection, net, place)| projection.arrived(net, place, token, judged))
    }

    /// [`Projection::left`], or true where no projection covers the place.
    pub(crate) fn left(&mut self, place: PlaceId, token: TokenId) -> bool {
        self.route(None, place)
            .is_none_or(|(projection, _, place)| projection.left(place, token))
    }

    /// [`Projection::changed`], or [`Seen::Mutated`] where no projection
    /// covers the place.
    pub(crate) fn changed(
        &mut self,
        net: Option<&Net>,
        place: PlaceId,
        token: TokenId,
        judged: Option<bool>,
    ) -> Seen {
        self.route(net, place)
            .map_or(Seen::Mutated, |(projection, net, place)| {
                projection.changed(net, place, token, judged)
            })
    }

    /// [`Projection::shows`], or true where no projection covers the place.
    pub(crate) fn shows(&mut self, place: PlaceId, token: TokenId) -> bool {
        self.route(None, place)
            .is_none_or(|(projection, _, place)| projection.shows(place, token))
    }

    /// [`Projection::took`], token by token, each by the projection that
    /// covers its place, the firing `by` being one of the net the lens is of.
    pub(crate) fn took(&mut self, by: FiringId, consumed: &[(PlaceId, TokenId)]) -> Pairs {
        let by = (self.net, by);
        consumed
            .iter()
            .copied()
            .filter(|&(place, token)| {
                self.route(None, place)
                    .is_none_or(|(projection, _, place)| {
                        !projection.took(by, &[(place, token)]).is_empty()
                    })
            })
            .collect()
    }

    /// [`Projection::failed`], token by token, each by the projection that
    /// covers its place.
    pub(crate) fn failed(&mut self, consumed: &[(PlaceId, TokenId)]) -> Pairs {
        consumed
            .iter()
            .copied()
            .filter(|&(place, token)| {
                self.route(None, place)
                    .is_none_or(|(projection, _, place)| {
                        !projection.failed(&[(place, token)]).is_empty()
                    })
            })
            .collect()
    }

    /// [`Projection::landed`] for the firing `by` of the net the lens is
    /// of, in every projection the lens holds: its own net's, and its
    /// subnets', whose ports it may have taken from.
    pub(crate) fn landed(&mut self, by: FiringId) {
        let by = (self.net, by);
        for projection in self.own.iter_mut().chain(
            self.subnets
                .iter_mut()
                .filter_map(|s| s.projection.as_mut()),
        ) {
            projection.landed(by);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use petritype::NetBuilder;

    /// `Pond` of numbers keyed by parity, holding 1, 2, 3 and 4, the net's
    /// port, where the tests change tokens from outside.
    fn pond() -> (Net, PlaceId, Vec<TokenId>) {
        let mut b = NetBuilder::new();
        let pond = b.place::<i64>("Pond");
        b.port(pond);
        b.key(pond, "even", |n: &i64| n % 2 == 0);
        b.seed(pond, [1, 2, 3, 4]);
        let net = b.build().unwrap();
        let ids = net.tokens(pond.id()).map(|(t, _)| t).collect();
        (net, pond.id(), ids)
    }

    fn evens() -> Query {
        Query::from(Filter::equal("even", true))
    }

    #[test]
    fn it_starts_from_what_the_filter_keeps() {
        let (net, pond, ids) = pond();
        let projection = Projection::new(evens(), &net);
        assert_eq!(projection.kept(&net), [(pond, ids[1]), (pond, ids[3])]);
        assert_eq!(projection.kept_in(&net, pond), [ids[1], ids[3]]);
        let elsewhere = Projection::new(evens().in_places([]), &net);
        assert!(elsewhere.kept_in(&net, pond).is_empty());
    }

    #[test]
    fn a_taken_token_is_told_of_again_only_if_it_was_shown() {
        let (net, pond, ids) = pond();
        let mut projection = Projection::new(evens(), &net);
        let by = (net.id(), FiringId::new(1));
        let consumed = [(pond, ids[0]), (pond, ids[1])];
        assert_eq!(projection.took(by, &consumed), [(pond, ids[1])]);
        assert_eq!(projection.failed(&consumed), [(pond, ids[1])]);
        assert!(projection.left(pond, ids[1]), "shown again once back");
        assert!(projection.took(by, &consumed).is_empty());
    }

    /// Two firings in flight, each with a token the connection was shown:
    /// the first lands, and the second's token is still named again when
    /// it fails and puts it back.
    #[test]
    fn a_landing_forgets_only_what_its_own_firing_took() {
        let (net, pond, ids) = pond();
        let mut projection = Projection::new(evens(), &net);
        let (first, second) = ((net.id(), FiringId::new(1)), (net.id(), FiringId::new(2)));
        assert_eq!(projection.took(first, &[(pond, ids[1])]), [(pond, ids[1])]);
        assert_eq!(projection.took(second, &[(pond, ids[3])]), [(pond, ids[3])]);
        projection.landed(first);
        assert!(
            projection.failed(&[(pond, ids[1])]).is_empty(),
            "gone for good"
        );
        assert_eq!(projection.failed(&[(pond, ids[3])]), [(pond, ids[3])]);
    }

    #[test]
    fn a_change_crosses_the_boundary_both_ways() {
        let (mut net, pond, ids) = pond();
        let mut projection = Projection::new(evens(), &net);
        let place = net.place_ref::<i64>("Pond").unwrap();
        net.replace(place, ids[0], 10).unwrap();
        assert_eq!(
            projection.changed(Some(&net), pond, ids[0], None),
            Seen::Added
        );
        net.replace(place, ids[1], 11).unwrap();
        assert_eq!(
            projection.changed(Some(&net), pond, ids[1], None),
            Seen::Removed
        );
        assert_eq!(
            projection.changed(Some(&net), pond, ids[2], None),
            Seen::Hidden
        );
        assert_eq!(
            projection.changed(Some(&net), pond, ids[3], None),
            Seen::Mutated
        );
        assert_eq!(
            projection.changed(None, pond, ids[3], None),
            Seen::Mutated,
            "unreadable: left as it was"
        );
    }

    /// What the filter said of a token at its event decides, whatever the
    /// net holds now, or whether it can be read at all.
    #[test]
    fn a_judgement_made_at_the_event_decides_over_the_net_now() {
        let (net, pond, ids) = pond();
        let mut projection = Projection::new(evens(), &net);
        assert!(
            projection.arrived(None, pond, ids[0], Some(true)),
            "odd now, kept then"
        );
        assert!(
            !projection.arrived(Some(&net), pond, ids[1], Some(false)),
            "even now, not kept then"
        );
        assert_eq!(
            projection.changed(None, pond, ids[0], Some(false)),
            Seen::Removed
        );
        assert_eq!(
            projection.changed(Some(&net), pond, ids[2], Some(true)),
            Seen::Added
        );
    }

    #[test]
    fn reconciling_finds_what_moved_without_an_event() {
        let (mut net, pond, ids) = pond();
        let mut projection = Projection::new(evens(), &net);
        let place = net.place_ref::<i64>("Pond").unwrap();
        // Changed behind the projection's back: no `changed` was asked.
        net.replace(place, ids[0], 10).unwrap();
        net.replace(place, ids[3], 7).unwrap();
        assert_eq!(
            projection.reconcile(&net, Some(&[(pond, ids[3])])),
            (vec![(pond, ids[3])], vec![])
        );
        assert_eq!(
            projection.reconcile(&net, None),
            (vec![], vec![(pond, ids[0])])
        );
        assert_eq!(projection.reconcile(&net, None), (vec![], vec![]));
    }
}
