//! An observer that writes down only what it is told knows, whatever happens out of
//! its sight, what every net of a tree that is on the road holds
//! (`rules/from-outside.md` 8).
//!
//! Two taverns come to an observed town's road and leave it. Each has a till, a cellar
//! as its subnet with jobs and a keg, and a shelf of small nets, each carried by a
//! token. Any of the nets is changed on the road and off it: by its own firing, by one
//! of the net around it, by one that fails, by a put or a load. The one gap: a net
//! nobody changed since it was built says nothing as it arrives, so the observer reads
//! it then. A tavern that nothing changed off the road says nothing as it comes back.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use proptest::prelude::*;

use petritype::control::Value;
use petritype::{
    Lent, Net, NetBuilder, NetError, NetId, PlaceId, PlaceRef, QuantityRef, Reach, Stepping,
    TakeArc,
};

use crate::common::seeded;
use crate::support::notebook::{Notebook, nets_inside};

/// What happens to one of the two taverns.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Act {
    ComeOrGo,
    /// A firing of the cellar's own, and one of its own that fails.
    Tap,
    Stick,
    /// A firing of the tavern's at the cellar's ports, one that fails, and one that
    /// waits for its launch.
    Pour,
    Spill,
    Order,
    /// A transition function takes a bottle from a crate its firing took.
    Uncork,
    /// A firing of a crate's own.
    Drink,
    Pay,
    Deliver,
    Load,
    /// A crate moves to the other tavern.
    CrateMoves,
}

fn act() -> impl Strategy<Value = Act> {
    use Act::*;
    prop_oneof![
        4 => Just(ComeOrGo),
        8 => prop::sample::select(vec![
            Tap, Stick, Pour, Spill, Order, Uncork, Drink, Pay, Deliver, Load, CrateMoves,
        ]),
    ]
}

type Stuck = Result<(), std::fmt::Error>;

fn crate_of_bottles() -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    let bottles = b.place::<u32>("Bottles");
    b.seed(bottles, 0..30);
    let bottle = (TakeArc::new(bottles).named("bottle"),);
    b.transition("Drink", bottle, (), |_: Lent<u32>| ())
        .inline();
    b.build().expect("a crate")
}

/// `Name`, which takes a job and 1 from the keg, and fails where `fails`.
fn draws(
    b: &mut NetBuilder,
    name: &str,
    (jobs, keg): (PlaceRef<u32>, QuantityRef<i64>),
    fails: bool,
    waits: bool,
) {
    let job = (TakeArc::new(jobs).named("job"),);
    let mut draws = b.transition(name, job, (), move |_: Lent<u32>| -> Stuck {
        if fails { Err(std::fmt::Error) } else { Ok(()) }
    });
    draws
        .inline()
        .switched_off_when_failed(false)
        .amount_arc(keg.take(1).named("beer"));
    if waits {
        draws.waits_for_launch();
    }
}

fn cellar() -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    let jobs = b.place::<u32>("Jobs");
    b.port(jobs);
    #[cfg(feature = "serde")]
    b.serializable(jobs);
    b.seed(jobs, 0..90);
    let keg = b.quantitative_place::<i64>("Keg");
    b.port(keg);
    b.seed_amount(keg, 90);
    draws(&mut b, "Tap", (jobs, keg), false, false);
    draws(&mut b, "Stick", (jobs, keg), true, false);
    b.build().expect("a cellar")
}

#[derive(Debug, Clone, Copy)]
struct Tavern {
    id: NetId,
    till: PlaceRef<u32>,
    cellar: PlaceId,
    jobs: PlaceRef<u32>,
    shelf: PlaceRef<Net>,
}

fn tavern() -> (Net, Tavern) {
    let mut b = NetBuilder::new();
    b.exposed();
    let till = b.place::<u32>("Till");
    b.seed(till, [7]);
    let cellar = b.subnet_place("Cellar", cellar());
    let jobs = b.port_of::<u32>(cellar, "Jobs");
    let keg = b.quantitative_port_of::<i64>(cellar, "Keg");
    let shelf = b.place_nested::<Net>("Shelf");
    b.stepping(shelf, Stepping::Passive);
    b.seed(shelf, [crate_of_bottles(), crate_of_bottles()]);
    draws(&mut b, "Pour", (jobs, keg), false, false);
    draws(&mut b, "Spill", (jobs, keg), true, false);
    draws(&mut b, "Order", (jobs, keg), false, true);
    let taken = TakeArc::new(shelf).reaching([Reach::new("Bottles").removes(1)]);
    let back = shelf.named("same").passing_on("crate");
    let uncork = |taken: Lent<Net>| {
        let bottles = taken.place_ref::<u32>("Bottles").expect("its bottles");
        let (oldest, _) = taken.tokens(bottles.id()).next().expect("a bottle");
        taken.net().remove(bottles, oldest)?;
        Ok::<_, NetError>((taken.pass_on(),))
    };
    b.transition("Uncork", (taken.named("crate"),), (back,), uncork)
        .inline();
    let net = b.build().expect("a tavern");
    let ways = Tavern {
        id: net.id(),
        till,
        cellar: cellar.id(),
        jobs,
        shelf,
    };
    (net, ways)
}

/// Fires `name`, if it can launch; whether it then fails is its own.
fn fire(net: &mut Net, name: &str) {
    let transition = net.transition_named(name).expect("a transition");
    let _ = net.fire(transition);
}

/// Makes `act` in the tavern `net`, and gives the crate it took out, for the other.
fn makes(net: &mut Net, ways: &Tavern, act: Act) -> Option<Net> {
    let first = net.tokens(ways.shelf.id()).next().map(|(token, _)| token);
    match act {
        Act::ComeOrGo => unreachable!("made on the road"),
        Act::Tap | Act::Stick => {
            let name = if act == Act::Tap { "Tap" } else { "Stick" };
            net.subnet_scope(ways.cellar, |cellar| fire(cellar, name))
                .expect("nothing holds it");
        }
        Act::Pour => fire(net, "Pour"),
        Act::Spill => fire(net, "Spill"),
        Act::Order => {
            fire(net, "Order");
            let order = net.transition_named("Order").expect("a transition");
            net.launch(order, Value::None).expect("it is reserved");
        }
        Act::Uncork if first.is_some() => fire(net, "Uncork"),
        Act::Drink => {
            if let Some(token) = first {
                net.nested_scope(ways.shelf.id(), token, |nets| fire(nets[0].1, "Drink"))
                    .expect("nothing holds it");
            }
        }
        Act::Pay => drop(net.put(ways.till, 1)),
        Act::Deliver => drop(net.put(ways.jobs, 1)),
        #[cfg(feature = "serde")]
        Act::Load => net
            .subnet_scope(ways.cellar, |cellar| {
                let marking = cellar.export_marking().expect("it can be saved");
                cellar.import_marking(&marking).expect("it is its own");
            })
            .expect("nothing holds it"),
        Act::CrateMoves if first.is_some() => return net.take(ways.shelf, 1).pop(),
        _ => {}
    }
    None
}

struct Town {
    net: Net,
    road: PlaceRef<Net>,
    notes: Arc<Mutex<Notebook>>,
    /// The net of each event told.
    told: Arc<Mutex<Vec<NetId>>>,
}

impl Town {
    fn new() -> Town {
        let mut b = NetBuilder::new();
        b.exposed();
        let road = b.place_nested::<Net>("Road");
        b.stepping(road, Stepping::Passive);
        let mut net = b.build().expect("a town");
        let notes = Arc::new(Mutex::new(Notebook::default()));
        let told = Arc::new(Mutex::new(Vec::new()));
        let (writes, counts) = (Arc::clone(&notes), Arc::clone(&told));
        net.observe(move |event, _, net| {
            writes.lock().unwrap().write(event, net);
            counts.lock().unwrap().push(net.id());
        });
        Town {
            net,
            road,
            notes,
            told,
        }
    }

    fn tavern(&self, id: NetId) -> Option<&Net> {
        let mut there = nets_inside(&self.net).into_iter();
        there.find(|net| net.id() == id)
    }

    /// Runs `act` on the tavern `ways`, which is on the road or in `off`.
    fn with<R>(
        &mut self,
        off: &mut Option<Net>,
        ways: &Tavern,
        act: impl FnOnce(&mut Net) -> R,
    ) -> R {
        if let Some(net) = off {
            return act(net);
        }
        let mut tokens = self.net.tokens(self.road.id());
        let (token, _) = tokens
            .find(|(_, net)| net.downcast_ref::<Net>().expect("a net").id() == ways.id)
            .expect("on the road");
        drop(tokens);
        let went = self
            .net
            .nested_scope(self.road.id(), token, |nets| act(nets[0].1));
        went.expect("nothing holds it")
    }
}

/// Each net of the tree of `net`, with how many changes it counts.
fn versions(net: &Net) -> Vec<(NetId, u64)> {
    let mut found = vec![(net.id(), net.state_counter())];
    found.extend(nets_inside(net).into_iter().flat_map(versions));
    found
}

proptest! {
    #![proptest_config(seeded(200))]

    #[test]
    fn what_it_wrote_down_is_what_every_net_on_the_road_holds(
        story in prop::collection::vec((act(), 0..2_usize), 1..30),
    ) {
        let mut town = Town::new();
        let ((one, first), (two, second)) = (tavern(), tavern());
        let (mut off, ways) = ([Some(one), Some(two)], [first, second]);
        let mut left_at: [Option<Vec<(NetId, u64)>>; 2] = [None, None];
        // The nets something was changed in, those around included.
        let mut changed: HashSet<NetId> = HashSet::new();
        for (act, which) in story {
            let other = 1 - which;
            town.told.lock().unwrap().clear();
            if act == Act::ComeOrGo {
                if let Some(net) = off[which].take() {
                    town.notes.lock().unwrap().starts_afresh(&net);
                    let since = left_at[which].take();
                    let same = since.is_some_and(|versions_then| versions_then == versions(&net));
                    let unchanged = same || versions(&net).iter().all(|(_, version)| *version == 0);
                    town.net.put(town.road, net);
                    if unchanged {
                        prop_assert_eq!(town.told.lock().unwrap().len(), 1, "only that it came");
                    }
                } else {
                    // The oldest there leaves, whichever was named.
                    let net = town.net.take(town.road, 1).pop().expect("one is there");
                    let which = usize::from(net.id() == ways[1].id);
                    left_at[which] = Some(versions(&net));
                    off[which] = Some(net);
                }
            } else {
                let moved = town.with(&mut off[which], &ways[which], |net| {
                    let before = versions(net);
                    let moved = makes(net, &ways[which], act);
                    let after = versions(net).into_iter();
                    changed.extend(after.filter(|at| !before.contains(at)).map(|(id, _)| id));
                    moved
                });
                if let Some(moved) = moved {
                    town.notes.lock().unwrap().starts_afresh(&moved);
                    changed.insert(ways[other].id);
                    town.with(&mut off[other], &ways[other], |net| {
                        net.put(ways[other].shelf, moved);
                    });
                }
            }
            for tavern in &ways {
                let Some(net) = town.tavern(tavern.id) else { continue };
                let mut notes = town.notes.lock().unwrap();
                let inner = nets_inside(net);
                // Something told of a net inside is told of the one around it.
                let told = town.told.lock().unwrap();
                if inner.iter().any(|inner| told.contains(&inner.id())) {
                    notes.told_of(net.id());
                }
                for there in inner.into_iter().chain([net]) {
                    if !notes.knows(there) {
                        prop_assert!(!changed.contains(&there.id()), "{:?} by {:?}", there.id(), act);
                        notes.read(there);
                    }
                    let wrong = notes.wrong(there);
                    prop_assert!(wrong.is_empty(), "after {:?}: {:?}", act, wrong);
                }
            }
        }
    }
}
