//! An observer that writes down only what it is told ([`Notebook`]): what
//! each place of each net holds, changed by each event, and read from the net
//! it is handed only where the net says [`Event::Resynced`] of itself.

use std::collections::{BTreeSet, HashMap, HashSet};

use petritype::{AnyAmount, AnyLevel, Event, FiringAmount, Net, NetId, PlaceId, TokenId};

/// A place, by its net and its id there: a port, by the subnet's own.
type Home = (NetId, PlaceId);

/// What a place holds: its tokens, or the amount present.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Held {
    pub tokens: BTreeSet<TokenId>,
    pub amount: Option<AnyAmount>,
}

/// What the observer wrote down.
#[derive(Debug, Default)]
pub struct Notebook {
    holds: HashMap<Home, Held>,
    /// The nets it was told of, or read.
    knows: HashSet<NetId>,
    /// Those it was told of.
    told_of: HashSet<NetId>,
}

/// The amount present at a place whose level is `level`.
fn present(level: &AnyLevel) -> AnyAmount {
    match level {
        AnyLevel::Whole(level) => AnyAmount::Whole(level.amount),
        AnyLevel::Real(level) => AnyAmount::Real(level.amount),
    }
}

/// The place that `place` of `net` is, a port's its subnet's own.
fn home(net: &Net, place: PlaceId) -> Home {
    let (_, info) = net.places().find(|(id, _)| *id == place).expect("a place");
    let Some(subnet) = info.port_of else {
        return (net.id(), place);
    };
    let name = info.name.rsplit('.').next().expect("a port's name");
    let inside = net.subnet(subnet).expect("a subnet");
    home(inside, inside.place_named(name).expect("a port"))
}

/// The name of `place` of `net`.
pub fn label(net: &Net, place: PlaceId) -> String {
    let (_, info) = net.places().find(|(id, _)| *id == place).expect("a place");
    info.name.to_owned()
}

/// What each place of `net` holds, its subnets' and ports left out.
fn own_places(net: &Net) -> Vec<(Home, Held)> {
    let own = net
        .places()
        .filter(|(_, info)| !info.subnet && info.port_of.is_none());
    own.map(|(place, _)| {
        let amount = net.any_level(place).as_ref().map(present);
        let tokens = match amount {
            Some(_) => BTreeSet::new(),
            None => net.tokens(place).map(|(token, _)| token).collect(),
        };
        ((net.id(), place), Held { tokens, amount })
    })
    .collect()
}

/// Every net one step inside `net`: its subnets, and those its tokens carry.
pub fn nets_inside(net: &Net) -> Vec<&Net> {
    let mut found = Vec::new();
    for (place, info) in net.places() {
        if info.port_of.is_some() {
            continue;
        }
        found.extend(net.subnet(place));
        if info.nested {
            for (token, _) in net.tokens(place) {
                let carried = net.nested(place, token).expect("a token of nets");
                found.extend(carried.into_iter().map(|(_, inner)| inner));
            }
        }
    }
    found
}

impl Notebook {
    /// Writes down `event` of `net`, which stands as the event left it.
    pub fn write(&mut self, event: &Event, net: &Net) {
        self.told_of(net.id());
        let mut left = Vec::new();
        let mut came = Vec::new();
        let mut moved: &[FiringAmount] = &[];
        match event {
            Event::Added { place, token, .. } => came.push((*place, *token)),
            Event::Removed { place, token, .. } => left.push((*place, *token)),
            Event::Reserved {
                tokens, amounts, ..
            } => {
                left.extend(tokens.iter().map(|token| (token.place, token.id)));
                moved = amounts;
            }
            Event::Launched {
                tokens, amounts, ..
            } => {
                let taken = tokens.iter().flatten();
                left.extend(taken.map(|token| (token.place, token.id)));
                moved = amounts;
            }
            Event::Landed {
                produced, amounts, ..
            } => {
                came.extend(produced.iter().map(|token| (token.place, token.id)));
                moved = amounts;
            }
            Event::Failed {
                put_back, amounts, ..
            } => {
                came.extend(put_back.iter().map(|token| (token.place, token.id)));
                moved = amounts;
            }
            Event::AmountAdded { place, level, .. } | Event::AmountRemoved { place, level, .. } => {
                self.at(net, *place).amount = Some(present(level));
            }
            Event::Resynced => self.read(net),
            _ => {}
        }
        for (place, token) in left {
            self.at(net, place).tokens.remove(&token);
        }
        for (place, token) in came {
            self.at(net, place).tokens.insert(token);
        }
        for each in moved {
            self.at(net, each.place).amount = Some(present(&each.level));
        }
    }

    fn at(&mut self, net: &Net, place: PlaceId) -> &mut Held {
        self.holds.entry(home(net, place)).or_default()
    }

    /// Notes that something was told of the net `net`, or of one inside it.
    pub fn told_of(&mut self, net: NetId) {
        self.told_of.insert(net);
        self.knows.insert(net);
    }

    /// Drops what it read of `net` and of the nets inside it, where it was never told of
    /// them: a net never told of tells all it holds as it arrives.
    pub fn starts_afresh(&mut self, net: &Net) {
        if !self.told_of.contains(&net.id()) {
            self.knows.remove(&net.id());
            self.holds.retain(|(of, _), _| *of != net.id());
        }
        for inner in nets_inside(net) {
            self.starts_afresh(inner);
        }
    }

    /// Reads what `net` holds, not what the nets inside it do.
    pub fn read(&mut self, net: &Net) {
        self.knows.insert(net.id());
        self.holds.extend(own_places(net));
    }

    /// Whether it was told anything of `net`, or read it.
    pub fn knows(&self, net: &Net) -> bool {
        self.knows.contains(&net.id())
    }

    /// Each place of `net` whose notes are wrong: the place, what is written
    /// down, and what it holds.
    pub fn wrong(&self, net: &Net) -> Vec<(String, Held, Held)> {
        let places = own_places(net).into_iter();
        places
            .filter_map(|(home, holds)| {
                let noted = self.holds.get(&home).cloned().unwrap_or_default();
                let name = label(net, home.1);
                (noted != holds).then_some((name, noted, holds))
            })
            .collect()
    }
}
