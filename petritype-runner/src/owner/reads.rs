//! The reads: one net as a read sees it, and the answers to `get_state`,
//! `get_token` and `query`.

use std::collections::HashMap;

use petritype::{Net, NetError, NetId, PlaceId, Query, TokenId, Topology};

use crate::errors::CoreError;
use crate::projection::Projection;
use crate::protocol::{
    self, ErrorCode, PathStep, PlaceEntry, PlaceMarking, QueryMatch, QueryResult, State,
    SubnetEntry, SubnetMarking, TokenBody, TokenValue,
};
use crate::time::iso8601;
use crate::translate::{self, Names};

use super::address::{Level, Target, descend};
use super::args::{Args, filter_error, optional, page_limit};
use super::clock::{clock_of, next_due_of};
use super::events::enabling;
use super::room::Room;
use super::{Inner, Outgoing, Owner, ProgressKept, RpcError, Seat, path_text, respond};

/// One net as a read sees it: the outer net, or an inner net with its
/// record.
pub(super) struct View<'a> {
    pub(super) net: &'a Net,
    topology: &'a Topology,
    names: &'a Names,
    progress: &'a ProgressKept,
    pub(super) marking_stamp: u64,
    /// The net's wire path, empty for the outer one, which the paths of its
    /// tokens' `nets` extend.
    pub(super) path: Vec<PathStep>,
    /// What a result about an inner net carries besides (§12.3).
    inner: Option<InnerView>,
    /// The connection's projection of this net, if it set one (§13.4).
    pub(super) projection: Option<&'a Projection>,
    /// Its subnet places.
    seats: &'a [Seat],
    /// Every inner net's record: its subnets' among them, whose projections
    /// project their ports (§12.7).
    records: &'a HashMap<NetId, Inner>,
    /// How the firings that hold its tokens are named.
    naming: Naming<'a>,
    /// For a subnet, the net around it and the place it has for each port:
    /// `(port, window)` pairs, through which a port's token is held from
    /// both sides (§5.3).
    around: Option<(&'a Net, Vec<(PlaceId, PlaceId)>)>,
}

/// How a read names the firings that hold a token or a net (PROTOCOL.md
/// §5.3, §12.3): each with its transition's name in its net, and that net's
/// nested id when it is not the loaded net; and the stamp of each net it
/// names.
#[derive(Clone, Copy)]
pub(super) struct Naming<'a> {
    loaded: NetId,
    names: &'a Names,
    records: &'a HashMap<NetId, Inner>,
}

impl Naming<'_> {
    /// The `marking_stamp` the net `id`, inside the loaded one, stands at:
    /// 0 for one with no record yet, nothing of which has been told.
    fn stamp_of(&self, id: NetId) -> u64 {
        self.records
            .get(&id)
            .map_or(0, |record| record.marking_stamp)
    }

    /// The library's holders, as the wire names them.
    fn wire(&self, holders: Vec<petritype::Holder>) -> Vec<protocol::Holder> {
        holders
            .into_iter()
            .map(|holder| {
                let own = holder.net == self.loaded;
                let names = if own {
                    Some(self.names)
                } else {
                    self.records.get(&holder.net).map(|record| &record.names)
                };
                protocol::Holder {
                    firing: holder.firing.get(),
                    transition: names.map_or_else(
                        || holder.transition.to_string(),
                        |names| names.transition(holder.transition),
                    ),
                    nested_id: (!own).then(|| holder.net.to_string()),
                    reserved: holder.reserved,
                    between_tries: holder.between_tries,
                    cancel_asked: holder.cancel_asked,
                }
            })
            .collect()
    }
}

/// Where the firings that hold the tokens of one place are read: a net,
/// its place, and how they are named. A port's tokens are read in the net
/// around its subnet, through the place it has for the port, which names
/// the firings of both nets ([`Net::token_held_by`]).
#[derive(Clone, Copy)]
pub(super) struct Held<'a> {
    net: &'a Net,
    place: PlaceId,
    naming: Naming<'a>,
}

impl Held<'_> {
    /// The firings that hold `token`, oldest launched first.
    pub(super) fn of(&self, token: TokenId) -> Vec<protocol::Holder> {
        self.naming.wire(self.net.token_held_by(self.place, token))
    }
}

struct InnerView {
    nested_id: String,
    /// Its name within the token, or a subnet's place: what its
    /// `get_state` calls it.
    name: String,
    template: Option<String>,
}

/// A port place of one of a net's subnet places, as a read of that net
/// reads it: in the subnet, whose place it is (PROTOCOL.md §12.7).
pub(super) struct PortRead<'a> {
    /// The subnet.
    net: &'a Net,
    /// The port's id in the subnet.
    place: PlaceId,
    /// The net that reads the port, and the place it has for it, where the
    /// firings that hold the port's tokens are read.
    held: Held<'a>,
    /// The port's name.
    name: String,
    /// The subnet's path, which the paths of its tokens' nets extend.
    path: Vec<PathStep>,
    /// The subnet's projection, which projects the port in both views.
    projection: Option<&'a Projection>,
}

impl<'a> PortRead<'a> {
    /// The port's `count`, its tokens from `offset` up to `limit`, and
    /// under the subnet's filter `matching`.
    pub(super) fn page(
        &self,
        offset: usize,
        limit: usize,
    ) -> (usize, Option<usize>, Vec<protocol::Token>) {
        page(
            self.net,
            &self.path,
            self.place,
            &self.name,
            self.projection,
            (offset, limit),
            self.held,
        )
    }
}

/// One place's `count`, its tokens from `offset` up to `limit`, and, under
/// the connection's filter, `matching`, the page then of the tokens the
/// filter keeps (§13.4).
pub(super) fn page(
    net: &Net,
    path: &[PathStep],
    place: PlaceId,
    name: &str,
    projection: Option<&Projection>,
    (offset, limit): (usize, usize),
    held: Held<'_>,
) -> (usize, Option<usize>, Vec<protocol::Token>) {
    let count = net.count(place);
    let told: (translate::Holders<'_>, translate::Stamps<'_>) =
        (&|token| held.of(token), &|id| held.naming.stamp_of(id));
    match projection {
        None => (
            count,
            None,
            translate::tokens(net, path, place, name, (offset, limit), told),
        ),
        Some(projection) => {
            let kept = projection.kept_in(net, place);
            let tokens = kept
                .iter()
                .skip(offset)
                .take(limit)
                .map(|&token| translate::entry(net, path, place, name, token, told))
                .collect();
            (count, Some(kept.len()), tokens)
        }
    }
}

impl<'a> View<'a> {
    /// The `path` and `nested_id` a result about an inner net carries; both
    /// `None` for the outer net.
    pub(super) fn address(&self) -> (Option<Vec<PathStep>>, Option<String>) {
        match &self.inner {
            Some(inner) => (Some(self.path.clone()), Some(inner.nested_id.clone())),
            None => (None, None),
        }
    }

    /// The subnet place a window of this net is for, and the port's id in
    /// the subnet; `None` for a place of the net's own.
    fn seat(&self, window: PlaceId) -> Option<(&'a Seat, PlaceId)> {
        self.seats.iter().find_map(|seat| {
            seat.windows
                .iter()
                .find(|(w, _)| *w == window)
                .map(|&(_, port)| (seat, port))
        })
    }

    /// A window of this net read as its port, in its subnet; `None` for a
    /// place of the net's own.
    pub(super) fn port(&self, window: PlaceId) -> Option<PortRead<'a>> {
        let (seat, place) = self.seat(window)?;
        let net = self.net.subnet(seat.place)?;
        let mut path = self.path.clone();
        path.push(translate::subnet_step(&self.names.place(seat.place)));
        Some(PortRead {
            net,
            place,
            held: Held {
                net: self.net,
                place: window,
                naming: self.naming,
            },
            name: self.names.place(window),
            path,
            projection: self
                .records
                .get(&seat.id)
                .and_then(|inner| inner.projection.as_ref()),
        })
    }

    /// One token entry of a place of this net, a window's read in its
    /// subnet, so that the paths of the token's nets go through the subnet
    /// (§12.1).
    fn entry(&self, place: PlaceId, token: TokenId) -> protocol::Token {
        match self.port(place) {
            Some(port) => translate::entry(
                port.net,
                &port.path,
                port.place,
                &port.name,
                token,
                (&|token| port.held.of(token), &|id| self.naming.stamp_of(id)),
            ),
            None => translate::entry(
                self.net,
                &self.path,
                place,
                &self.names.place(place),
                token,
                (&|token| self.held(place).of(token), &|id| {
                    self.naming.stamp_of(id)
                }),
            ),
        }
    }

    /// Where the firings that hold the tokens of `place`, a place of this
    /// net's own, are read: here, or, for a port of a subnet, in the net
    /// around it through the place it has for the port.
    pub(super) fn held(&self, place: PlaceId) -> Held<'a> {
        let around = self.around.as_ref().and_then(|(around, windows)| {
            windows
                .iter()
                .find(|&&(port, _)| port == place)
                .map(|&(_, window)| (*around, window))
        });
        let (net, place) = around.unwrap_or((self.net, place));
        Held {
            net,
            place,
            naming: self.naming,
        }
    }

    /// The entry of a token a firing in flight of this net took or reads,
    /// as its transition's state lists it: one taken read where its place
    /// keeps it, a window's in its subnet, as [`entry`](View::entry) reads
    /// one in its place. `None` for a token the connection's filter hides
    /// (§13.4), a window's under its subnet's, one taken judged as it was
    /// taken.
    fn in_flight_entry(&self, token: &petritype::InputToken) -> Option<protocol::Token> {
        let kept = match self.port(token.place) {
            Some(port) => port
                .projection
                .is_none_or(|projection| projection.keeps(Some(port.net), port.place, token.id)),
            None => self
                .projection
                .is_none_or(|projection| projection.keeps(Some(self.net), token.place, token.id)),
        };
        if !kept {
            return None;
        }
        if token.does != petritype::Does::Take {
            return Some(self.entry(token.place, token.id));
        }
        let stamps = &|id| self.naming.stamp_of(id);
        let taken = match self.port(token.place) {
            Some(port) => translate::taken_entry(
                port.net, &port.path, port.place, &port.name, token.id, stamps,
            ),
            None => translate::taken_entry(
                self.net,
                &self.path,
                token.place,
                &self.names.place(token.place),
                token.id,
                stamps,
            ),
        };
        Some(taken.unwrap_or_else(|| protocol::Token {
            id: token.id.to_string(),
            label: String::new(),
            fill: None,
            keys: None,
            nets: Vec::new(),
            held_by: Vec::new(),
        }))
    }

    /// The place a request names by `place` and `port` (PROTOCOL.md
    /// §12.7): a place of this net by its name, or a port of one of its
    /// subnet places by the pair, as the place this net has for it. A
    /// subnet place named without a `port` holds no tokens of its own and
    /// is `invalid_params`; a place this net does not have, a `port` its
    /// subnet place does not have, and a `port` beside a place that is no
    /// subnet place are `unknown_place`.
    pub(super) fn place(&self, place: &str, port: Option<&str>) -> Result<PlaceId, RpcError> {
        resolve_place(self.net, place, port)
    }
}

/// What a place that declares a capacity holds beyond its tokens present,
/// as its marking entry tells it (PROTOCOL.md §5.3): `(out, coming)`, both
/// always, 0 included; nothing for a place with no capacity, for which
/// nothing is worked out.
fn held_beyond(capacity: bool, net: &Net, place: PlaceId) -> (Option<u32>, Option<u32>) {
    if !capacity {
        return (None, None);
    }
    let holding = net.holding(place);
    (Some(holding.out), Some(holding.coming))
}

/// For the subnet `subnet`, which `levels` lead to from `loaded`, the net
/// around it and the place that net has for each of its ports, as
/// `(port, window)` pairs; `None` for a net that is no subnet.
fn around_subnet<'a>(
    loaded: &'a Net,
    levels: &[Level],
    subnet: &Net,
) -> Option<(&'a Net, Vec<(PlaceId, PlaceId)>)> {
    let (Level::Subnet { place: seat }, above) = levels.split_last()? else {
        return None;
    };
    let around = descend(loaded, above)?;
    let windows = around
        .places()
        .filter(|(_, info)| info.port_of == Some(*seat))
        .filter_map(|(window, info)| Some((subnet.place_named(info.name)?, window)))
        .collect();
    Some((around, windows))
}

/// [`View::place`], for any net.
pub(super) fn resolve_place(
    net: &Net,
    place: &str,
    port: Option<&str>,
) -> Result<PlaceId, RpcError> {
    let id = net.place_named(place).ok_or_else(|| {
        RpcError::new(ErrorCode::UnknownPlace, format!("no place named {place:?}"))
    })?;
    let subnet = net.subnet(id).is_some();
    match port {
        None if subnet => Err(RpcError::new(
            ErrorCode::InvalidParams,
            format!(
                "{place:?} is a subnet place, which holds no tokens of its own: \
                 name one of its ports as \"port\""
            ),
        )),
        None => Ok(id),
        Some(port) if !subnet => Err(RpcError::new(
            ErrorCode::UnknownPlace,
            format!("{place:?} is not a subnet place, so it has no port {port:?}"),
        )),
        Some(port) => translate::window_of(net, id, port).ok_or_else(|| {
            RpcError::new(
                ErrorCode::UnknownPlace,
                format!("subnet place {place:?} has no port {port:?}"),
            )
        }),
    }
}

impl Owner {
    /// `query {filter?, places?, prefix?, token_limit?, path?, nested_id?}`
    /// (PROTOCOL.md §13.3): the tokens `filter` keeps in the places `places`
    /// and `prefix` limit it to (or, with none of the three, what the
    /// connection's filter keeps, or else every token) in place order then
    /// token order, from the key index; `count` all of them, and the first
    /// `token_limit` in full, each with its JSON where its place is
    /// serializable.
    ///
    /// The ports of the net's subnet places are covered at their subnet
    /// place's position, each match there naming the pair (§12.7). With
    /// none of the three a port is projected by its subnet's connection
    /// filter and the net's own places by the net's; a query of the
    /// request's own applies to every place, ports included.
    pub(super) fn query(
        &mut self,
        id: &str,
        args: &Args,
        out: &mut Vec<Outgoing>,
    ) -> Result<(), RpcError> {
        let limit = page_limit(args, "token_limit")?;
        let target = self.target(args, super::dispatch::Method::Query)?;
        let view = self.view(&target)?;
        let net = view.net;
        let failed = |error: NetError| RpcError::core(CoreError::Net(&error));
        let [filter, places, prefix] =
            ["filter", "places", "prefix"].map(|key| optional(args, key));
        let found: Vec<(PlaceId, TokenId)> =
            match translate::query(filter, places, prefix, net).map_err(filter_error)? {
                Some(given) => net.query_ids(&given).map_err(failed)?,
                None => {
                    let mut found: Vec<(PlaceId, TokenId)> = match view.projection {
                        Some(projection) => projection.kept(net),
                        None => net
                            .query_ids(&Query::new())
                            .map_err(failed)?
                            .into_iter()
                            .filter(|&(place, _)| view.names.window(place).is_none())
                            .collect(),
                    };
                    for seat in view.seats {
                        for &(window, _) in &seat.windows {
                            let Some(port) = view.port(window) else {
                                continue;
                            };
                            let kept = match port.projection {
                                Some(projection) => projection.kept_in(port.net, port.place),
                                None => port.net.tokens(port.place).map(|(t, _)| t).collect(),
                            };
                            found.extend(kept.into_iter().map(|token| (window, token)));
                        }
                    }
                    // Place order: a window's id follows its subnet place's.
                    found.sort_by_key(|&(place, _)| place);
                    found
                }
            };
        let matches = found
            .iter()
            .take(limit)
            .map(|&(place, token)| {
                let (name, port) = view.names.split(place);
                QueryMatch {
                    token: view.entry(place, token),
                    // Left out for a token that has no JSON form (§13.3), as
                    // the Python runner leaves it out.
                    json: translate::json(net, place, token),
                    place: name,
                    port,
                }
            })
            .collect();
        let running = self.running();
        respond(
            out,
            id,
            QueryResult {
                marking_stamp: view.marking_stamp,
                running: running.is,
                running_stamp: running.stamp,
                count: found.len(),
                matches,
            },
        );
        Ok(())
    }

    /// The net `target` names, as a read sees it.
    pub(super) fn view(&self, target: &Target) -> Result<View<'_>, RpcError> {
        let loaded = self.loaded_ref();
        let naming = Naming {
            loaded: loaded.net.id(),
            names: &loaded.names,
            records: &loaded.inner,
        };
        let Target::Inner(found) = target else {
            return Ok(View {
                net: &loaded.net,
                topology: &loaded.topology,
                names: &loaded.names,
                progress: &loaded.progress,
                marking_stamp: self.marking_stamp,
                path: Vec::new(),
                inner: None,
                projection: loaded.projection.as_ref(),
                seats: &loaded.seats,
                records: &loaded.inner,
                naming,
                around: None,
            });
        };
        let gone = || {
            RpcError::new(
                ErrorCode::UnknownNet,
                format!("no live inner net at {}", path_text(&found.path)),
            )
        };
        let net = descend(&loaded.net, &found.levels).ok_or_else(gone)?;
        let inner = loaded.inner.get(&found.nested_id).ok_or_else(gone)?;
        let topology = inner.topology.as_ref().ok_or_else(gone)?;
        Ok(View {
            net,
            topology,
            names: &inner.names,
            progress: &inner.progress,
            marking_stamp: inner.marking_stamp,
            path: found.path.clone(),
            inner: Some(InnerView {
                nested_id: found.nested_id.to_string(),
                name: found.name.clone(),
                template: inner.template.clone(),
            }),
            projection: inner.projection.as_ref(),
            seats: &inner.seats,
            records: &loaded.inner,
            naming,
            around: around_subnet(&loaded.net, &found.levels, net),
        })
    }

    pub(super) fn state(&self, target: &Target, token_limit: usize) -> Result<State, RpcError> {
        let view = self.view(target)?;
        let net = view.net;
        // Each priority as its binding gives it, left out where there is
        // none and where it cannot be told (§5.2): a function that panics or
        // answers what is not a finite number, whose transition is then
        // told not firable and holds nothing back, as the Python runner does.
        let statuses = net.transition_statuses();
        let in_flight = net.firings_in_flight();
        let reserved = net.firings_reserved();
        let between = net.firings_between_tries();
        // The loaded tree's thread limit and threads in use, as the library
        // counts them now.
        let room = {
            let loaded = self.loaded_ref();
            Room::of(&loaded.net)
        };
        let transitions = view
            .topology
            .transitions
            .iter()
            .map(|t| {
                let status = &statuses[t.id.index() as usize];
                let enabling = enabling((net, &view.path), view.names, t.id, status);
                // A firing that waits for its launch is reserved, which
                // takes no thread (PROTOCOL.md §6.3).
                let waiting_for_thread = room.waits(
                    t.runs != petritype::Runs::Thread || t.waits_for_launch,
                    t.per_thread,
                    enabling.firable,
                    enabling.enabling_degree,
                );
                (
                    t.name.clone(),
                    protocol::TransitionState {
                        switched_on: net.is_switched_on(t.id),
                        enabled: status.enabled,
                        enabling_degree: enabling.enabling_degree,
                        waiting_for_free_token: enabling.waiting_for_free_token,
                        firable: enabling.firable,
                        waiting_for_thread,
                        reserved: view.names.reserved(
                            t.id,
                            &reserved,
                            (net, |token| view.in_flight_entry(token)),
                        ),
                        in_flight: view.names.in_flight(
                            t.id,
                            &in_flight,
                            (net, |token| view.in_flight_entry(token)),
                        ),
                        between_tries: view.names.between_tries(
                            t.id,
                            &between,
                            (net, |token| view.in_flight_entry(token)),
                        ),
                        counts: net.transition_counts(t.id).into(),
                        priority: status.priority,
                        outranked_by: enabling.outranked_by,
                        enabling_failed: enabling.enabling_failed,
                        binding_failed: enabling.binding_failed,
                        priority_failed: enabling.priority_failed,
                        enabled_since: enabling.enabled_since,
                        due: enabling.due,
                        timing_failed: enabling.timing_failed,
                        held_back: enabling.held_back,
                        waiting_for_work_inside: enabling.waiting_for_work_inside,
                        failure_inside: enabling.failure_inside,
                        no_completion_criteria: enabling.no_completion_criteria,
                    },
                )
            })
            .collect();
        // Under the connection's filter, each place lists the tokens it
        // keeps and says how many there are (§13.4), from the key index.
        let kept: Option<HashMap<PlaceId, Vec<TokenId>>> = view.projection.map(|projection| {
            let mut kept: HashMap<PlaceId, Vec<TokenId>> = HashMap::new();
            for (place, token) in projection.kept(net) {
                kept.entry(place).or_default().push(token);
            }
            kept
        });
        // A subnet place is `{subnet, ports}` (§12.7), each port read in the
        // subnet under the subnet's filter; the places the net has for those
        // ports have no entry of their own.
        let places = view
            .topology
            .places
            .iter()
            .filter(|p| p.port_of.is_none())
            .map(|p| {
                if let Some(seat) = view.seats.iter().find(|seat| seat.place == p.id)
                    && let Some(subnet) = net.subnet(p.id)
                {
                    let mut path = view.path.clone();
                    path.push(translate::subnet_step(&p.name));
                    let ports = seat
                        .windows
                        .iter()
                        .filter_map(|&(window, _)| Some((window, view.port(window)?)))
                        .map(|(window, port)| {
                            if let Some(level) = port.net.any_level(port.place) {
                                let level = protocol::Level::of(level);
                                return (port.name, protocol::PortEntry::Amount(level));
                            }
                            let (count, matching, tokens) = port.page(0, token_limit);
                            // A port is one place, counted once for both
                            // nets: the subnet reads it.
                            let (out, coming) =
                                held_beyond(view.names.has_capacity(window), port.net, port.place);
                            let marking = PlaceMarking {
                                count,
                                out,
                                coming,
                                matching,
                                tokens,
                            };
                            (port.name, protocol::PortEntry::Tokens(marking))
                        })
                        .collect();
                    let entry = SubnetMarking {
                        subnet: SubnetEntry {
                            nested_id: subnet.id().to_string(),
                            path,
                            template: subnet.template().map(str::to_owned),
                            marking_stamp: view.naming.stamp_of(subnet.id()),
                            count: translate::own_count(subnet),
                        },
                        ports,
                    };
                    return (p.name.clone(), PlaceEntry::Subnet(entry));
                }
                // A connection's filter is of tokens, and hides no number (§5.3).
                if let Some(level) = net.any_level(p.id) {
                    let level = protocol::Level::of(level);
                    return (p.name.clone(), PlaceEntry::Amount(level));
                }
                let held = view.held(p.id);
                let told: (translate::Holders<'_>, translate::Stamps<'_>) =
                    (&|token| held.of(token), &|id| view.naming.stamp_of(id));
                let (matching, tokens) = match &kept {
                    None => (
                        None,
                        translate::tokens(net, &view.path, p.id, &p.name, (0, token_limit), told),
                    ),
                    Some(kept) => {
                        let ids = kept.get(&p.id).map_or(&[][..], Vec::as_slice);
                        let tokens = ids
                            .iter()
                            .take(token_limit)
                            .map(|&token| {
                                translate::entry(net, &view.path, p.id, &p.name, token, told)
                            })
                            .collect();
                        (Some(ids.len()), tokens)
                    }
                };
                let (out, coming) = held_beyond(p.capacity.is_some(), net, p.id);
                let marking = PlaceMarking {
                    count: net.count(p.id),
                    out,
                    coming,
                    matching,
                    tokens,
                };
                (p.name.clone(), PlaceEntry::Tokens(marking))
            })
            .collect();
        let (path, nested_id) = view.address();
        let loaded = self.loaded_ref();
        Ok(State {
            protocol_version: protocol::PROTOCOL_VERSION,
            runtime: protocol::RUNTIME.to_owned(),
            net: view
                .inner
                .as_ref()
                .map_or_else(|| loaded.name.to_owned(), |inner| inner.name.clone()),
            // An inner net is in its first generation for as long as it
            // exists (§12.3).
            generation: if view.inner.is_some() {
                1
            } else {
                self.generation
            },
            marking_stamp: view.marking_stamp,
            running: loaded.running.is,
            running_stamp: loaded.running.stamp,
            // The loaded net's clock, which every net inside it goes by,
            // and what is next due in its tree (§5).
            clock: clock_of(net, next_due_of(&loaded.net), loaded.whole_rate),
            topology: protocol::Topology {
                // The outer net's alone: a control is pressed on the outer
                // net (`press` is outer-level, §12.3).
                controls: if view.inner.is_none() {
                    translate::controls(net, view.names)
                } else {
                    Vec::new()
                },
                ..translate::topology(net, view.topology, view.names)
            },
            transitions,
            marking: protocol::Marking { places },
            progress: protocol::Progress {
                // Per net (§5.4): this net's own firings, none of those in
                // the nets inside it.
                counts: net.counts().into(),
                last_landed: view.progress.last_landed.clone(),
                last_progress_at: view.progress.last_progress_at.map(iso8601),
            },
            abandoned: net
                .abandoned()
                .into_iter()
                .map(|each| {
                    // A function the net took on from a net it replaced is
                    // named as that net named it, with its generation.
                    let carried = (each.net != net.id())
                        .then(|| {
                            loaded.carried.iter().find(|carried| {
                                carried.net == each.net && carried.firing == each.firing
                            })
                        })
                        .flatten();
                    let (transition, generation) = match carried {
                        Some(carried) => (carried.name.clone(), Some(carried.generation)),
                        None => (view.names.transition(each.transition), None),
                    };
                    protocol::AbandonedFiring {
                        firing: each.firing.get(),
                        transition,
                        generation,
                        kind: match each.kind {
                            petritype::FailureKind::TimedOut => protocol::FailureKind::TimedOut,
                            petritype::FailureKind::DeadlinePassed => {
                                protocol::FailureKind::DeadlinePassed
                            }
                            _ => protocol::FailureKind::Cancelled,
                        },
                        launched_at: iso8601(each.launched_at),
                    }
                })
                .collect(),
            threads: room.wire(),
            path,
            template: view.inner.as_ref().and_then(|inner| inner.template.clone()),
            held_by: match &nested_id {
                Some(_) => self.held_by(target),
                None => Vec::new(),
            },
            nested_id,
            // A reading, worked out as the state is read (§4).
            waiting: std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                loaded.net.waiting_inside(net)
            }))
            .ok()
            .flatten()
            // A function abandoned anywhere in the tree keeps every
            // launch back whatever thread is free; read so, a net inside
            // does not see one of a net around it.
            .filter(|(waiting, _)| {
                !matches!(waiting, petritype::Waiting::Thread(_))
                    || loaded.net.function_still_running().is_none()
            })
            .map(|(waiting, whose)| {
                let around = view
                    .around
                    .as_ref()
                    .map(|(around, windows)| (*around, windows.as_slice()));
                let named = (loaded.net.id(), loaded.name);
                let whose =
                    whose.and_then(|id| super::waiting::HolderAround::find(&loaded.net, id, named));
                let held = (&waiting, whose.as_ref());
                let said = super::waiting::wire_held(net, &view.path, around, named, held);
                super::waiting::with_thread_holder(said, &loaded.net, named)
            }),
        })
    }

    /// `get_token {id}` (PROTOCOL.md §6.5): the live token with that id, in
    /// its one canonical form (`"01"` names no token), among the net's own
    /// places. A port's tokens carry their subnet's ids, which may equal the
    /// net's own, so a port's token is read through its subnet (§12.7).
    pub(super) fn token(&self, target: &Target, wanted: &str) -> Result<TokenValue, RpcError> {
        let view = self.view(target)?;
        let unknown =
            || RpcError::new(ErrorCode::UnknownToken, format!("no live token {wanted:?}"));
        let token = translate::token_id(wanted).ok_or_else(unknown)?;
        let net = view.net;
        let place = view
            .topology
            .places
            .iter()
            .filter(|p| p.port_of.is_none())
            .find(|p| net.tokens(p.id).any(|(t, _)| t == token))
            .ok_or_else(unknown)?;
        // A token the connection's filter hides is not there for it
        // (§13.4), and is answered as one that is not there at all.
        if view
            .projection
            .is_some_and(|projection| !projection.keeps(Some(net), place.id, token))
        {
            return Err(unknown());
        }
        // A token that has no JSON form now is shown as text (§6.5), as the
        // Python runner shows it.
        let value = match translate::json(net, place.id, token) {
            Some(value) => TokenBody::Json { value },
            None => TokenBody::Text {
                text: translate::text(net, place.id, token).unwrap_or_default(),
            },
        };
        let (path, nested_id) = view.address();
        let running = self.running();
        Ok(TokenValue {
            id: wanted.to_owned(),
            place: place.name.clone(),
            type_name: place.type_name.to_owned(),
            value,
            marking_stamp: view.marking_stamp,
            running: running.is,
            running_stamp: running.stamp,
            path,
            nested_id,
            nets: translate::nets(net, &view.path, place.id, &place.name, token, &|id| {
                view.naming.stamp_of(id)
            }),
            held_by: view.held(place.id).of(token),
        })
    }

    /// The firings that hold the inner net `target` names through the
    /// token that carries it directly, oldest first, each with its
    /// transition's name and, when it is not a firing of the loaded net,
    /// its net's nested id (PROTOCOL.md §12.3); none for the outer net, for
    /// a subnet, and for a net held only because a net around it is.
    fn held_by(&self, target: &Target) -> Vec<protocol::Holder> {
        let Target::Inner(found) = target else {
            return Vec::new();
        };
        let loaded = self.loaded_ref();
        let naming = Naming {
            loaded: loaded.net.id(),
            names: &loaded.names,
            records: &loaded.inner,
        };
        naming.wire(direct_holders(&loaded.net, &found.levels, found.nested_id))
    }
}

/// The firings that hold the net `id`, which `levels` lead to from `outer`,
/// through the token that carries it directly: the firings of the net that
/// holds that token, and, for a token at a port of a subnet, of the net
/// around that subnet too, which takes or reads it there. A net deeper
/// inside a held net is held because a net around it is, which its own
/// state does not tell. A subnet is held so only by an abandoned function that still
/// reads it whole, of the net around it.
pub(super) fn direct_holders(outer: &Net, levels: &[Level], id: NetId) -> Vec<petritype::Holder> {
    let Some((last, above)) = levels.split_last() else {
        return Vec::new();
    };
    let asked = match last {
        Level::Subnet { .. } => above,
        // The level of a token a firing took stays with that firing's net.
        Level::Taken { .. } => above,
        Level::Token { .. } => match above.split_last() {
            Some((Level::Subnet { .. }, around)) => around,
            _ => above,
        },
    };
    descend(outer, asked).map_or_else(Vec::new, |net| net.net_held_by(id))
}
