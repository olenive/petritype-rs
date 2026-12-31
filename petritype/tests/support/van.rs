//! The delivery van and its depot, for the tests of completion criteria and of the
//! key `completed` (`rules/nets-inside-nets.md` 25).
//!
//! A van's net has the places `To deliver`, `Delivered` and `Returned`, and
//! `Deliver`, which moves one parcel from the first to the second. The depot around
//! it holds vans in `Vans`, and `Park` takes one whose key `completed` is true. The
//! clock stands still, and a function that is held waits at a gate: nothing here
//! waits by time.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime};

use petritype::control::Value;
use petritype::{
    Clock, Filter, Firing, KeyValue, Lent, Net, NetBuilder, Outcome, PlaceId, PlaceRef, Query,
    TakeArc, Timing, TokenId, TransitionBuilder, TransitionStatus,
};

use super::gate::Gate;

/// A parcel, with what is written on it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Parcel {
    pub mark: String,
}

pub fn parcel(mark: &str) -> Parcel {
    Parcel {
        mark: mark.to_owned(),
    }
}

/// How a firing stays under way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    Reserved,
    InFlight,
    BetweenTries,
}

pub const WAYS: [Way; 3] = [Way::Reserved, Way::InFlight, Way::BetweenTries];

/// What a first try fails with.
#[derive(Debug)]
pub struct NobodyAtHome;

impl std::fmt::Display for NobodyAtHome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("nobody is at home")
    }
}

impl std::error::Error for NobodyAtHome {}

/// What keeps a firing under way until the test ends it.
#[derive(Clone)]
pub struct Held {
    pub way: Way,
    gate: Gate,
    calls: Arc<AtomicU32>,
}

impl Held {
    pub fn new(way: Way) -> Held {
        Held {
            way,
            gate: Gate::new(),
            calls: Arc::default(),
        }
    }

    /// The transition function's part in it: the first try fails, or it waits at the
    /// gate.
    pub fn pass(&self) -> Result<(), NobodyAtHome> {
        let first = self.calls.fetch_add(1, Ordering::Relaxed) == 0;
        match self.way {
            Way::BetweenTries if first => return Err(NobodyAtHome),
            Way::InFlight => self.gate.pass(),
            _ => {}
        }
        Ok(())
    }

    /// Waits until the transition function of a firing in flight waits at the gate.
    pub fn arrived(&self) {
        self.gate.arrivals(1);
    }

    /// Lets the transition function of a firing in flight go on.
    pub fn let_go(&self) {
        self.gate.open();
    }

    /// What a transition with this function declares.
    pub fn declare(&self, mut transition: TransitionBuilder<'_>) {
        self.declared(&mut transition);
    }

    /// [`declare`](Held::declare), for a transition that declares more after it.
    pub fn declared(&self, transition: &mut TransitionBuilder<'_>) {
        match self.way {
            Way::Reserved => {
                transition.inline().waits_for_launch();
            }
            Way::InFlight => {}
            Way::BetweenTries => {
                transition
                    .inline()
                    .tries(2)
                    .wait_between_tries(Timing::after(Duration::from_secs(60)));
            }
        }
    }

    /// A firing of `transition`, whose function this is, under way in `net`.
    pub fn begin(&self, net: &mut Net, transition: &str) -> Firing {
        let transition = net.transition_named(transition).unwrap();
        let firing = net.fire(transition).unwrap().expect("it launches");
        assert!(firing.outcome().is_none(), "{:?}", self.way);
        firing
    }

    /// `firing`, of the net that `within` leads to from `outermost`, lands.
    pub fn end(
        &self,
        outermost: &mut Net,
        within: impl Fn(&mut Net, &mut dyn FnMut(&mut Net)),
        firing: &Firing,
    ) {
        match self.way {
            Way::Reserved => within(outermost, &mut |net| {
                net.launch(firing.id(), Value::None).unwrap();
            }),
            Way::InFlight => self.gate.open(),
            Way::BetweenTries => {
                outermost.advance().unwrap();
                within(outermost, &mut |net| {
                    net.catch_up().unwrap();
                });
            }
        }
        outermost.wait(std::slice::from_ref(firing)).unwrap();
        assert!(
            matches!(firing.outcome(), Some(Outcome::Landed { .. })),
            "{:?}: {firing:?}",
            self.way
        );
    }
}

/// The places of a van.
#[derive(Clone, Copy)]
pub struct Places {
    pub to_deliver: PlaceRef<Parcel>,
    pub delivered: PlaceRef<Parcel>,
    pub returned: PlaceRef<Parcel>,
}

/// So many parcels, or those with these marks.
pub enum Stock<'a> {
    Plain(usize),
    Marked(&'a [&'a str]),
}

impl From<usize> for Stock<'_> {
    fn from(count: usize) -> Self {
        Stock::Plain(count)
    }
}

impl<'a> From<&'a [&'a str]> for Stock<'a> {
    fn from(marks: &'a [&'a str]) -> Self {
        Stock::Marked(marks)
    }
}

impl<'a, const N: usize> From<&'a [&'a str; N]> for Stock<'a> {
    fn from(marks: &'a [&'a str; N]) -> Self {
        Stock::Marked(marks)
    }
}

impl Stock<'_> {
    fn parcels(self) -> Vec<Parcel> {
        match self {
            Stock::Plain(count) => vec![parcel(""); count],
            Stock::Marked(marks) => marks.iter().map(|mark| parcel(mark)).collect(),
        }
    }
}

/// 2026-12-31T09:00:00Z.
fn nine() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_798_707_600)
}

/// A builder of an exposed net on a clock that stands still.
pub fn still() -> NetBuilder {
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()).rate(0.0));
    b.exposed();
    b
}

/// The places of a van in `b`, so stocked, with `Deliver`.
pub fn van_in<'a>(
    b: &mut NetBuilder,
    to_deliver: impl Into<Stock<'a>>,
    delivered: impl Into<Stock<'a>>,
    returned: impl Into<Stock<'a>>,
) -> Places {
    let mut stocked = |name: &str, stock: Stock<'_>| {
        let place = b.place::<Parcel>(name);
        #[cfg(feature = "serde")]
        b.serializable(place);
        b.key(place, "mark", |parcel: &Parcel| parcel.mark.clone());
        b.seed(place, stock.parcels());
        place
    };
    let places = Places {
        to_deliver: stocked("To deliver", to_deliver.into()),
        delivered: stocked("Delivered", delivered.into()),
        returned: stocked("Returned", returned.into()),
    };
    b.transition(
        "Deliver",
        (TakeArc::new(places.to_deliver).named("parcel"),),
        (places.delivered.named("delivered").passing_on("parcel"),),
        |parcel: Lent<Parcel>| (parcel.pass_on(),),
    )
    .inline();
    places
}

/// What a van declares unless a test says otherwise: `Delivered` at least 4, and
/// `To deliver` at most 0.
pub fn goal(b: &mut NetBuilder, places: Places) {
    b.completion_criterion(places.delivered).at_least(4);
    b.completion_criterion(places.to_deliver).at_most(0);
}

/// A van so stocked, with what `more` declares.
pub fn van_with<'a>(
    to_deliver: impl Into<Stock<'a>>,
    delivered: impl Into<Stock<'a>>,
    returned: impl Into<Stock<'a>>,
    more: impl FnOnce(&mut NetBuilder, Places),
) -> Net {
    let mut b = still();
    let places = van_in(&mut b, to_deliver, delivered, returned);
    more(&mut b, places);
    b.build().unwrap()
}

/// A van with the two criteria.
pub fn van(to_deliver: usize, delivered: usize) -> Net {
    van_with(to_deliver, delivered, 0, goal)
}

pub fn is_completed() -> Filter {
    Filter::equal("completed", true)
}

/// A depot with `vans`, whose `Park` has the arc's `filter` and counts its firings
/// in `Parked`, and with what `more` declares.
pub fn depot_with(
    vans: Vec<Net>,
    filter: Option<Filter>,
    more: impl FnOnce(&mut NetBuilder, PlaceRef<Net>, PlaceRef<u32>),
) -> Net {
    let mut b = still();
    let place = b.place_nested::<Net>("Vans");
    b.seed(place, vans);
    let parked = b.place::<u32>("Parked");
    let mut arc = TakeArc::new(place);
    if let Some(filter) = filter {
        arc = arc.filter(filter);
    }
    b.transition(
        "Park",
        (arc.named("van"),),
        (parked.named("parked"),),
        |_: Lent<Net>| (1_u32,),
    )
    .inline();
    more(&mut b, place, parked);
    b.build().unwrap()
}

pub fn depot(vans: impl IntoIterator<Item = Net>) -> Net {
    depot_with(
        vans.into_iter().collect(),
        Some(is_completed()),
        |_, _, _| {},
    )
}

pub fn place(net: &Net, name: &str) -> PlaceId {
    net.place_named(name).unwrap()
}

pub fn ids(net: &Net, name: &str) -> Vec<TokenId> {
    net.tokens(place(net, name)).map(|(id, _)| id).collect()
}

/// Calls `f` with the net that the first token of `name` carries.
pub fn within<R>(net: &mut Net, name: &str, f: impl FnOnce(&mut Net) -> R) -> R {
    let (on, token) = (place(net, name), ids(net, name)[0]);
    net.nested_scope(on, token, |nets| f(nets[0].1)).unwrap()
}

/// Calls `f` with the first van of a depot.
pub fn in_van(depot: &mut Net, f: &mut dyn FnMut(&mut Net)) {
    within(depot, "Vans", |van| f(van));
}

/// Whether the first van of a depot is completed.
pub fn van_completed(depot: &Net) -> Option<bool> {
    let (on, token) = (place(depot, "Vans"), ids(depot, "Vans")[0]);
    depot.nested(on, token).unwrap()[0].1.completed()
}

/// The key `completed` of each token of `name`, oldest first, by queries: `None`
/// where it is absent.
pub fn keys(net: &Net, name: &str) -> Vec<Option<bool>> {
    let on = place(net, name);
    let having = |filter: Filter| {
        let query = Query::new().in_places([on]).with_filter(filter);
        net.query_ids(&query).unwrap()
    };
    let yes = having(is_completed());
    let no = having(Filter::equal("completed", false));
    let absent = having(Filter::absent("completed"));
    ids(net, name)
        .into_iter()
        .map(|id| {
            let has = [&yes, &no, &absent].map(|found| found.contains(&(on, id)));
            match has {
                [true, false, false] => Some(true),
                [false, true, false] => Some(false),
                [false, false, true] => None,
                other => panic!("token {id} has one value of the key, not {other:?}"),
            }
        })
        .collect()
}

pub fn status(net: &Net, transition: &str) -> TransitionStatus {
    let transition = net.transition_named(transition).unwrap();
    net.transition_status(transition).unwrap()
}

pub fn may_park(depot: &Net) -> bool {
    status(depot, "Park").enabled
}

pub fn parked(depot: &Net) -> usize {
    depot.count(place(depot, "Parked"))
}

pub fn fire(net: &mut Net, transition: &str) -> Firing {
    let transition = net.transition_named(transition).unwrap();
    net.fire(transition).unwrap().expect("it is named")
}

/// Puts a parcel with this mark into the place called `name`.
pub fn put(net: &mut Net, name: &str, mark: &str) {
    let on = net.place_ref::<Parcel>(name).unwrap();
    net.put(on, parcel(mark));
}

/// The value of a token's key, as text.
pub fn text(value: Option<&KeyValue>) -> Option<String> {
    value.map(ToString::to_string)
}
