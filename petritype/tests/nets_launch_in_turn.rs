//! A net and the autonomous nets directly inside it launch in turn, in a fire
//! that leaves the choice to the net and in both kinds of run, and a driven
//! net launches only for the program (`rules/nets-inside-nets.md` 1 and 20 to
//! 24).
//!
//! `Depot` has the places `Vans` and then `Lorries`, both of nets, and its own
//! transition `Check in`. Each vehicle carries a net whose transition is
//! `Load`. A test reads the names of the nets that launched, in the order they
//! did. Python's tests of the turns have the same names, with `test_` before
//! them.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use petritype::drivers::{self, Limits, Mode};
use petritype::{
    Clock, Event, ExternalState, FailureKind, Filter, Firing, Guard, InhibitorArc, Inside, Lent,
    ManualTime, Nested, Net, NetBuilder, NetError, NetId, PlaceId, PlaceRef, Reach, TakeArc,
    Timing, TokenId, TransitionBuilder, TransitionId,
};

use crate::support;
use support::gate::{Gate, patiently};

const MINUTE: Duration = Duration::from_secs(60);

/// More than any test here fires.
const MANY: u32 = 9;

/// 2026-12-30T09:00:00Z.
fn nine() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_798_621_200)
}

/// A token that carries `nets`, each under its name, in their order.
#[derive(Debug)]
struct Vehicle {
    nets: Vec<(&'static str, Net)>,
}

impl Vehicle {
    fn is(&self, name: &str) -> bool {
        self.nets.iter().any(|(each, _)| *each == name)
    }
}

impl Nested for Vehicle {
    fn nets(&self) -> Vec<(&str, &Net)> {
        self.nets.iter().map(|(name, net)| (*name, net)).collect()
    }

    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        let nets = self.nets.iter_mut();
        nets.map(|(name, net)| (*name, net)).collect()
    }
}

fn vehicle(name: &'static str, net: Net) -> Vehicle {
    Vehicle {
        nets: vec![(name, net)],
    }
}

/// A net with `boxes` in `Boxes`, a port, each of which `Load` takes;
/// `declares` says more of `Load`.
fn loading(boxes: u32, declares: impl FnOnce(&mut TransitionBuilder<'_>)) -> NetBuilder {
    let mut b = NetBuilder::new();
    b.exposed();
    let place = b.place::<u32>("Boxes");
    b.port(place);
    b.seed(place, 0..boxes);
    let mut load = b.transition(
        "Load",
        (TakeArc::new(place).named("box"),),
        (),
        |_: Lent<u32>| {},
    );
    declares(&mut load);
    b
}

fn inline(load: &mut TransitionBuilder<'_>) {
    load.inline();
}

fn carrying(boxes: u32) -> Net {
    loading(boxes, inline).build().unwrap()
}

/// A van's net, with `boxes`, that carries a trailer's.
fn trailing(boxes: u32) -> Net {
    let mut b = loading(boxes, inline);
    let hitch = b.place_nested::<Vehicle>("Hitch");
    b.seed(hitch, [vehicle("trailer", carrying(MANY))]);
    b.build().unwrap()
}

struct Depot {
    net: Net,
    vans: PlaceRef<Vehicle>,
    check_in: TransitionId,
}

/// The depot, with a `Check in` for each of `papers`; `declares` declares more
/// in it, given `Vans` and `Lorries`.
fn depot(
    vans: Vec<Vehicle>,
    lorries: Vec<Vehicle>,
    papers: u32,
    declares: impl FnOnce(&mut NetBuilder, [PlaceRef<Vehicle>; 2]),
) -> Depot {
    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(Clock::simulated(nine()));
    let places = ["Vans", "Lorries"].map(|name| b.place_nested::<Vehicle>(name));
    b.seed(places[0], vans);
    b.seed(places[1], lorries);
    let check_in = checks_in(&mut b, papers);
    declares(&mut b, places);
    Depot {
        net: b.build().unwrap(),
        vans: places[0],
        check_in,
    }
}

/// Declares `Check in`, inline, which takes one of `papers`.
fn checks_in(b: &mut NetBuilder, papers: u32) -> TransitionId {
    let place = b.place::<u32>("Papers");
    b.seed(place, 0..papers);
    b.transition(
        "Check in",
        (TakeArc::new(place).named("paper"),),
        (),
        |_: Lent<u32>| {},
    )
    .inline()
    .id()
}

fn van_1_and_2() -> Vec<Vehicle> {
    ["van 1", "van 2"]
        .map(|name| vehicle(name, carrying(MANY)))
        .into()
}

fn lorry_1() -> Vec<Vehicle> {
    vec![vehicle("lorry 1", carrying(MANY))]
}

fn fleet() -> Depot {
    depot(van_1_and_2(), lorry_1(), MANY, |_, _| {})
}

/// A depot whose places are subnet places, one for each net, those of the
/// vans driven unless they are `autonomous`.
fn in_subnet_places(nets: Vec<(&'static str, Net)>, autonomous: bool) -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    for (name, net) in nets {
        let place = b.subnet_place(name, net);
        b.autonomous(place, autonomous || name.starts_with("lorry"));
    }
    checks_in(&mut b, MANY);
    b.build().unwrap()
}

/// Adds to `into`, by their ids, `name` for `net` and the name of every net
/// inside it.
fn names_of(net: &Net, name: &str, into: &mut HashMap<NetId, String>) {
    into.insert(net.id(), name.to_owned());
    for (place, info) in net.places() {
        if let Some(subnet) = net.subnet(place) {
            names_of(subnet, info.name, into);
        }
        for (token, _) in net.tokens(place) {
            for (name, inner) in net.nested(place, token).unwrap_or_default() {
                names_of(inner, name, into);
            }
        }
    }
}

type Heard = Arc<Mutex<Vec<String>>>;

/// The name of each net that launches or reserves a firing from now on,
/// `then` called after each with how many there are.
fn listening_and(net: &mut Net, mut then: impl FnMut(usize) + Send + 'static) -> Heard {
    let mut names = HashMap::new();
    names_of(net, "Depot", &mut names);
    let heard = Heard::default();
    let hears = Arc::clone(&heard);
    net.observe_with(
        move |event, _, at| {
            if matches!(event, Event::Launched { .. } | Event::Reserved { .. }) {
                let mut heard = hears.lock().unwrap();
                heard.push(names[&at.id()].clone());
                then(heard.len());
            }
        },
        Inside::Yes,
    );
    heard
}

fn listening(net: &mut Net) -> Heard {
    listening_and(net, |_| {})
}

/// What was heard so far, forgotten once told.
fn told(heard: &Heard) -> Vec<String> {
    std::mem::take(&mut *heard.lock().unwrap())
}

/// A way to fire one firing at a time.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Way {
    /// Fires that leave the choice to the net.
    Fires,
    ARun,
}

const ONE_AT_A_TIME: [Way; 2] = [Way::Fires, Way::ARun];

impl Way {
    /// `firings` of them.
    fn go(self, net: &mut Net, firings: u64) {
        match self {
            Way::Fires => {
                for _ in 0..firings {
                    net.fire(None).unwrap();
                }
            }
            Way::ARun => run(net, Mode::Sequential, Some(firings)),
        }
    }
}

fn run(net: &mut Net, mode: Mode, stop_after_n_firings: Option<u64>) {
    let limits = Limits {
        stop_after_n_firings,
        ..Limits::default()
    };
    drivers::run(net, mode, limits).unwrap();
}

/// The token of `place` that carries a net named `name`.
fn token_of(net: &Net, place: PlaceRef<Vehicle>, name: &str) -> TokenId {
    let mut tokens = net.tokens(place.id()).map(|(token, _)| token);
    tokens
        .find(|token| {
            let nets = net.nested(place.id(), *token).unwrap();
            nets.iter().any(|(each, _)| *each == name)
        })
        .expect("the vehicle is there")
}

/// Calls `f` with the first net of the token of `place` that carries one
/// named `name`.
fn inside<R>(
    net: &mut Net,
    (place, name): (PlaceRef<Vehicle>, &str),
    f: impl FnOnce(&mut Net) -> R,
) -> R {
    let token = token_of(net, place, name);
    net.nested_scope(place.id(), token, |nets| f(nets[0].1))
        .unwrap()
}

fn transition(net: &Net, name: &str) -> TransitionId {
    net.transition_named(name).unwrap()
}

// ----- the order of turns, one firing at a time ----------------------------

#[test]
fn a_net_and_its_nets_launch_in_turn() {
    for way in ONE_AT_A_TIME {
        let mut depot = fleet();
        let heard = listening(&mut depot.net);
        way.go(&mut depot.net, 8);
        let round = ["Depot", "van 1", "van 2", "lorry 1"];
        assert_eq!(told(&heard), [round, round].concat(), "{way:?}");
    }
}

#[test]
fn several_nets_of_one_token_have_turns_in_the_order_the_token_gives() {
    for way in ONE_AT_A_TIME {
        let van_1 = Vehicle {
            nets: vec![("cab", carrying(MANY)), ("hold", carrying(MANY))],
        };
        let vans = vec![van_1, vehicle("van 2", carrying(MANY))];
        let mut depot = depot(vans, lorry_1(), MANY, |_, _| {});
        let heard = listening(&mut depot.net);
        way.go(&mut depot.net, 6);
        assert_eq!(
            told(&heard),
            ["Depot", "cab", "hold", "van 2", "lorry 1", "Depot"],
            "{way:?}"
        );
    }
}

#[test]
fn a_net_inside_passes_its_turn_on_by_its_own_round() {
    for way in ONE_AT_A_TIME {
        let vans = vec![
            vehicle("van 1", trailing(MANY)),
            vehicle("van 2", carrying(MANY)),
        ];
        let mut depot = depot(vans, lorry_1(), MANY, |_, _| {});
        let heard = listening(&mut depot.net);
        way.go(&mut depot.net, 16);
        let first = ["Depot", "van 1", "van 2", "lorry 1"];
        let second = ["Depot", "trailer", "van 2", "lorry 1"];
        assert_eq!(
            told(&heard),
            [first, second, first, second].concat(),
            "{way:?}"
        );
    }
}

#[test]
fn a_net_inside_that_can_launch_nothing_itself_passes_its_turn_on() {
    for way in ONE_AT_A_TIME {
        let vans = vec![
            vehicle("van 1", trailing(0)),
            vehicle("van 2", carrying(MANY)),
        ];
        let mut depot = depot(vans, lorry_1(), MANY, |_, _| {});
        let heard = listening(&mut depot.net);
        way.go(&mut depot.net, 8);
        let round = ["Depot", "trailer", "van 2", "lorry 1"];
        assert_eq!(told(&heard), [round, round].concat(), "{way:?}");
    }
}

#[test]
fn a_member_that_can_launch_nothing_is_passed_over_and_keeps_its_place() {
    for way in ONE_AT_A_TIME {
        let vans = vec![
            vehicle("van 1", carrying(0)),
            vehicle("van 2", carrying(MANY)),
        ];
        let Depot { mut net, vans, .. } = depot(vans, lorry_1(), MANY, |_, _| {});
        let heard = listening(&mut net);
        way.go(&mut net, 3);
        assert_eq!(told(&heard), ["Depot", "van 2", "lorry 1"], "{way:?}");
        inside(&mut net, (vans, "van 1"), |van| {
            let boxes = van.place_ref::<u32>("Boxes").unwrap();
            for each in [1, 2] {
                van.put(boxes, each);
            }
        });
        way.go(&mut net, 3);
        assert_eq!(told(&heard), ["Depot", "van 1", "van 2"], "{way:?}");
    }
}

/// `Load` of van 1 is due a minute after nine.
fn not_yet_due(way: Way) -> Vec<String> {
    let van_1 = loading(MANY, |load| {
        load.inline().timing(Timing::after(MINUTE));
    });
    let vans = vec![
        vehicle("van 1", van_1.build().unwrap()),
        vehicle("van 2", carrying(MANY)),
    ];
    let Depot { mut net, .. } = depot(vans, lorry_1(), MANY, |_, _| {});
    let heard = listening(&mut net);
    way.go(&mut net, 3);
    net.advance_by(MINUTE).unwrap();
    way.go(&mut net, 3);
    told(&heard)
}

/// `Sweep`, in the driven net of `Yard`, has the one thread until lorry 1 has
/// launched.
fn short_of_a_thread(way: Way) -> Vec<String> {
    let gate = Gate::new();
    let mut sweeps = NetBuilder::new();
    let leaves = sweeps.place::<u32>("Leaves");
    sweeps.seed(leaves, [1]);
    let waits = gate.clone();
    sweeps.transition(
        "Sweep",
        (TakeArc::new(leaves).named("leaf"),),
        (),
        move |_: Lent<u32>| waits.pass(),
    );
    let sweeps = sweeps.build().unwrap();
    let van_1 = loading(MANY, |_| {});
    let vans = vec![
        vehicle("van 1", van_1.build().unwrap()),
        vehicle("van 2", carrying(MANY)),
    ];
    let mut place = None;
    let Depot { mut net, .. } = depot(vans, lorry_1(), MANY, |b, _| {
        let yard = b.place_nested::<Vehicle>("Yard");
        b.seed(yard, [vehicle("yard", sweeps)]);
        b.autonomous(yard, false);
        place = Some(yard);
    });
    net.set_thread_limit(std::num::NonZeroUsize::MIN);
    let yard = place.unwrap();
    let sweeping = inside(&mut net, (yard, "yard"), |yard| yard.fire(None).unwrap());
    let sweeping = sweeping.expect("there are leaves");
    let opens = gate.clone();
    let heard = listening_and(&mut net, move |launched| {
        if launched == 3 {
            opens.open();
        }
    });
    way.go(&mut net, 3);
    patiently("Sweep lands", &mut net, move |net| {
        inside(net, (yard, "yard"), |yard| {
            yard.wait(std::slice::from_ref(&sweeping)).unwrap()
        })
    });
    way.go(&mut net, 3);
    told(&heard)
}

/// `Scrap` waits for van 1, in which `Refuel` is in flight, and holds its net
/// still. It is switched off once lorry 1 has launched.
fn held_still(way: Way) -> Vec<String> {
    let gate = Gate::new();
    let waits = gate.clone();
    let mut van_1 = loading(MANY, inline);
    let tank = van_1.place::<u32>("Tank");
    van_1.seed(tank, [1]);
    let refuel = van_1
        .transition(
            "Refuel",
            (TakeArc::new(tank).named("tank"),),
            (),
            move |_: Lent<u32>| waits.pass(),
        )
        .id();
    let vans = vec![
        vehicle("van 1", van_1.build().unwrap()),
        vehicle("van 2", carrying(MANY)),
    ];
    let Depot { mut net, vans, .. } = depot(vans, lorry_1(), MANY, |b, [vans, _]| {
        let is_van_1 = Filter::function("is van 1", |van: &Vehicle| van.is("van 1"));
        b.transition(
            "Scrap",
            (TakeArc::new(vans).filter(is_van_1).named("van"),),
            (),
            |_: Lent<Vehicle>| {},
        )
        .inline();
    });
    let refuelling = inside(&mut net, (vans, "van 1"), |van| van.fire(refuel).unwrap());
    let refuelling = refuelling.expect("the tank is there");
    let opens = gate.clone();
    let heard = listening_and(&mut net, move |launched| {
        if launched == 3 {
            opens.open();
        }
    });
    way.go(&mut net, 3);
    net.switch_off(transition(&net, "Scrap")).unwrap();
    patiently("Refuel lands", &mut net, move |net| {
        inside(net, (vans, "van 1"), |van| {
            van.wait(std::slice::from_ref(&refuelling)).unwrap()
        })
    });
    way.go(&mut net, 3);
    told(&heard)
}

#[test]
fn a_net_that_is_held_or_waits_for_a_thread_or_its_time_is_passed_over() {
    type Launches = fn(Way) -> Vec<String>;
    let cases: [(&str, Launches); 3] = [
        ("held still", held_still),
        ("short of a thread", short_of_a_thread),
        ("not yet due", not_yet_due),
    ];
    for (case, launches) in cases {
        for way in ONE_AT_A_TIME {
            assert_eq!(
                launches(way),
                ["Depot", "van 2", "lorry 1", "Depot", "van 1", "van 2"],
                "{case}, {way:?}"
            );
        }
    }
}

/// `Scrap`, of the depot, waits for van 1 at the port `Bays` of the subnet
/// `Yard`, and so holds a net two levels down still. The turns of `Yard`, in
/// whose round that net is, go to van 2.
#[test]
fn a_net_held_from_two_levels_out_is_passed_over_in_its_own_round() {
    for mode in [None, Some(Mode::Sequential), Some(Mode::Concurrent)] {
        let van_1 = refuelling(MANY, inline);
        let mut yard = NetBuilder::new();
        yard.exposed();
        let bays = yard.place_nested::<Vehicle>("Bays");
        yard.port(bays);
        let van_2 = vehicle("van 2", carrying(MANY));
        yard.seed(bays, [vehicle("van 1", van_1.net), van_2]);
        let mut b = NetBuilder::new();
        b.exposed();
        let subnet = b.subnet_place("Yard", yard.build().unwrap());
        let port = b.port_of::<Vehicle>(subnet, "Bays");
        let place = subnet.id();
        checks_in(&mut b, 1);
        takes_the_van(&mut b, port, "Scrap", "van 1");
        let mut net = b.build().unwrap();
        let refuel = van_1.refuel;
        let refuelling = net.subnet_scope(place, |yard| {
            inside(yard, (bays, "van 1"), |van| van.fire(refuel).unwrap())
        });
        let refuelling = refuelling.unwrap().expect("the tank is there");
        Way::Fires.go(&mut net, 1);
        // A run lands what is in flight as it ends.
        let opens = van_1.gate.clone();
        let heard = listening_and(&mut net, move |launched| {
            if launched == 3 {
                opens.open();
            }
        });
        match mode {
            None => Way::Fires.go(&mut net, 3),
            Some(mode) => run(&mut net, mode, Some(3)),
        }
        assert_eq!(told(&heard), ["van 2"; 3], "{mode:?}");
        patiently("Refuel lands", &mut net, move |net| {
            net.subnet_scope(place, |yard| {
                inside(yard, (bays, "van 1"), |van| {
                    van.wait(&[refuelling]).unwrap()
                })
            })
            .unwrap()
        });
    }
}

// ----- a net that a fire's own offer lets go ------------------------------------

/// A van's net in which `Refuel`, once fired, waits at `gate`; `declares` says
/// more of its `Load`.
struct Refuelling {
    net: Net,
    refuel: TransitionId,
    gate: Gate,
}

fn refuelling(boxes: u32, declares: impl FnOnce(&mut TransitionBuilder<'_>)) -> Refuelling {
    let gate = Gate::new();
    let waits = gate.clone();
    let mut b = loading(boxes, declares);
    let tank = b.place::<u32>("Tank");
    b.seed(tank, [1]);
    let refuel = b.transition(
        "Refuel",
        (TakeArc::new(tank).named("tank"),),
        (),
        move |_: Lent<u32>| waits.pass(),
    );
    let refuel = refuel.id();
    Refuelling {
        net: b.build().unwrap(),
        refuel,
        gate,
    }
}

/// Declares `name`, which takes the van named `van`.
fn takes_the_van(b: &mut NetBuilder, vans: PlaceRef<Vehicle>, name: &str, van: &'static str) {
    let one = Filter::function(format!("is {van}"), move |each: &Vehicle| each.is(van));
    b.transition(
        name,
        (TakeArc::new(vans).filter(one).named("van"),),
        (),
        |_: Lent<Vehicle>| {},
    )
    .inline();
}

/// Calls `f` with the depot: `net` itself, or the net at its place `depots`.
fn the_depot<R>(
    net: &mut Net,
    depots: Option<PlaceRef<Vehicle>>,
    f: impl FnOnce(&mut Net) -> R,
) -> R {
    match depots {
        Some(depots) => inside(net, (depots, "Depot"), f),
        None => f(net),
    }
}

/// `fires` fires that leave the choice to `net`, with `Refuel` in flight in the
/// van `held` of the depot. The first launches in the depot itself, whose
/// `scrap` holds the van still from then on. `Refuel` then lands and `scrap` is
/// switched off, so that only the next offer of the depot is left to let go of
/// the van.
fn hold(
    net: &mut Net,
    depots: Option<PlaceRef<Vehicle>>,
    (vans, held): (PlaceRef<Vehicle>, &'static str),
    (refuel, gate): (TransitionId, &Gate),
    scrap: &str,
    fires: u64,
) {
    let refuelling = the_depot(net, depots, |depot| {
        inside(depot, (vans, held), |van| van.fire(refuel).unwrap())
    });
    let refuelling = refuelling.expect("the tank is there");
    Way::Fires.go(net, fires);
    the_depot(net, depots, |depot| {
        let refused = inside(depot, (vans, held), |van| van.fire(None).unwrap_err());
        assert!(matches!(refused, NetError::NetHeld(_)), "{refused}");
    });
    gate.open();
    patiently("Refuel lands", net, move |net| {
        the_depot(net, depots, |depot| {
            inside(depot, (vans, held), |van| {
                van.wait(std::slice::from_ref(&refuelling)).unwrap()
            })
        })
    });
    the_depot(net, depots, |depot| {
        depot.switch_off(transition(depot, scrap)).unwrap();
    });
}

/// The depot around the subnet `Yard`, whose port `Bays` has vans. `Lorries`
/// comes before the yard in the round, with `lorries` in it.
struct AroundAYard {
    net: Net,
    yard: PlaceId,
    bays: PlaceRef<Vehicle>,
}

/// `yard` declares more in the yard, and `declares` in the depot, given `Bays`
/// as the depot has it, and `Vans`, the last in its round, with `vans` in it.
fn around_a_yard(
    [lorries, bays, vans]: [Vec<Vehicle>; 3],
    yard: impl FnOnce(&mut NetBuilder),
    declares: impl FnOnce(&mut NetBuilder, [PlaceRef<Vehicle>; 2]),
) -> AroundAYard {
    let mut inner = NetBuilder::new();
    inner.exposed();
    let place = inner.place_nested::<Vehicle>("Bays");
    inner.port(place);
    inner.seed(place, bays);
    yard(&mut inner);
    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(Clock::simulated(nine()));
    let before = b.place_nested::<Vehicle>("Lorries");
    b.seed(before, lorries);
    let subnet = b.subnet_place("Yard", inner.build().unwrap());
    let port = b.port_of::<Vehicle>(subnet, "Bays");
    let after = b.place_nested::<Vehicle>("Vans");
    b.seed(after, vans);
    checks_in(&mut b, 1);
    declares(&mut b, [port, after]);
    AroundAYard {
        net: b.build().unwrap(),
        yard: subnet.id(),
        bays: place,
    }
}

impl AroundAYard {
    /// Calls `f` with the net of the van `name` of the yard.
    fn van<R>(&mut self, name: &str, f: impl FnOnce(&mut Net) -> R) -> R {
        let bays = self.bays;
        let within = |yard: &mut Net| inside(yard, (bays, name), f);
        self.net.subnet_scope(self.yard, within).unwrap()
    }

    /// Launches `Refuel` in the van `name` of the yard, which waits at its
    /// gate.
    fn refuel(&mut self, name: &str, refuel: TransitionId) -> Firing {
        let refuelling = self.van(name, |van| van.fire(refuel).unwrap());
        refuelling.expect("the tank is there")
    }

    /// Opens `gate` and waits for `refuelling`, of the van `name` of the yard.
    fn refuelled(&mut self, name: &str, refuelling: Firing, gate: &Gate) {
        gate.open();
        let (yard, bays) = (self.yard, self.bays);
        let name = name.to_owned();
        patiently("Refuel lands", &mut self.net, move |net| {
            net.subnet_scope(yard, |yard| {
                inside(yard, (bays, &name), |van| van.wait(&[refuelling]).unwrap())
            })
            .unwrap()
        });
    }

    fn assert_held(&mut self, name: &str) {
        let refused = self.van(name, |van| van.fire(None).unwrap_err());
        assert!(matches!(refused, NetError::NetHeld(_)), "{refused}");
    }

    /// [`hold`], for a van of the yard.
    fn hold(&mut self, name: &str, van: (TransitionId, &Gate), scrap: &str, fires: u64) {
        let refuelling = self.refuel(name, van.0);
        Way::Fires.go(&mut self.net, fires);
        self.assert_held(name);
        self.refuelled(name, refuelling, van.1);
        let scrap = transition(&self.net, scrap);
        self.net.switch_off(scrap).unwrap();
    }
}

/// `Scrap` waits for the van at the port of the yard, and nothing else is left to launch
/// but `Load` in that van, which would load for ever: each round of the yard comes to it.
#[test]
fn a_transition_that_waits_for_a_net_at_a_port_holds_that_net_still() {
    for way in [Some(Way::Fires), Some(Way::ARun), None] {
        let van_1 = refuelling(MANY, inline);
        let bays = vec![vehicle("van 1", van_1.net)];
        let mut depot = around_a_yard(
            [vec![], bays, vec![]],
            |_| {},
            |b, [bays, _]| {
                takes_the_van(b, bays, "Scrap", "van 1");
            },
        );
        let refuelling = depot.refuel("van 1", van_1.refuel);
        let heard = listening(&mut depot.net);
        depot.net.fire(None).unwrap();
        depot.assert_held("van 1");
        assert!(depot.net.fire(None).unwrap().is_none(), "{way:?}");
        depot.refuelled("van 1", refuelling, &van_1.gate);
        match way {
            Some(way) => way.go(&mut depot.net, 1),
            None => run(&mut depot.net, Mode::Concurrent, Some(1)),
        }
        assert_eq!(told(&heard), ["Depot", "Depot"], "{way:?}");
    }
}

/// The depot comes after van 1 in the round and has nothing to launch itself.
/// The turn is van 1's, so the depot has the next one. The wire has the test of
/// this name for a `fire` of the runner.
#[test]
fn a_fire_launches_in_a_net_that_its_own_first_offer_let_go() {
    for way in ONE_AT_A_TIME {
        for two_levels in [false, true] {
            let van_1 = refuelling(MANY, inline);
            let depot = depot(
                vec![vehicle("van 1", van_1.net)],
                vec![],
                1,
                |b, [vans, _]| {
                    takes_the_van(b, vans, "Scrap", "van 1");
                },
            );
            let (mut net, mut depots) = (depot.net, None);
            if two_levels {
                let mut b = NetBuilder::new();
                b.exposed();
                let place = b.place_nested::<Vehicle>("Depots");
                b.seed(place, [vehicle("Depot", net)]);
                (net, depots) = (b.build().unwrap(), Some(place));
            }
            let held = (depot.vans, "van 1");
            hold(
                &mut net,
                depots,
                held,
                (van_1.refuel, &van_1.gate),
                "Scrap",
                1,
            );
            let heard = listening(&mut net);
            way.go(&mut net, 1);
            the_depot(&mut net, depots, |depot| {
                let papers = depot.place_ref::<u32>("Papers").unwrap();
                depot.put(papers, 2);
            });
            way.go(&mut net, 1);
            let case = format!("{way:?}, two levels {two_levels}");
            assert_eq!(told(&heard), ["van 1", "Depot"], "{case}");
        }
    }
}

/// Van 1 had the last turn, so the round goes on with van 2, then the depot, then
/// van 1. The offer of the depot, which has nothing to launch, lets go of van 2.
#[test]
fn a_net_let_go_launches_before_the_nets_behind_the_net_around_it() {
    for way in ONE_AT_A_TIME {
        let van_2 = refuelling(MANY, inline);
        let vans = vec![
            vehicle("van 1", carrying(MANY)),
            vehicle("van 2", van_2.net),
        ];
        let Depot { mut net, vans, .. } = depot(vans, vec![], 1, |b, [vans, _]| {
            takes_the_van(b, vans, "Scrap", "van 2");
        });
        let held = (vans, "van 2");
        hold(
            &mut net,
            None,
            held,
            (van_2.refuel, &van_2.gate),
            "Scrap",
            2,
        );
        let heard = listening(&mut net);
        way.go(&mut net, 2);
        assert_eq!(told(&heard), ["van 2", "van 1"], "{way:?}");
    }
}

/// `Scrap`, of the depot, takes van 1 from the port `Bays` of the subnet
/// `Yard`, which comes first in the round and passes van 1 over. The turn is the
/// yard's in the depot's round, and van 1's in the yard's: the depot has the
/// next one, and then van 2. The wire has the test of this name for a `fire` of
/// the runner.
#[test]
fn a_fire_launches_in_a_net_two_levels_down_that_its_offer_let_go() {
    for way in ONE_AT_A_TIME {
        let van_1 = refuelling(MANY, inline);
        let bays = vec![vehicle("van 1", van_1.net), vehicle("van 2", carrying(0))];
        let mut depot = around_a_yard(
            [vec![], bays, vec![]],
            |_| {},
            |b, [bays, _]| takes_the_van(b, bays, "Scrap", "van 1"),
        );
        depot.hold("van 1", (van_1.refuel, &van_1.gate), "Scrap", 1);
        let heard = listening(&mut depot.net);
        way.go(&mut depot.net, 1);
        let papers = depot.net.place_ref::<u32>("Papers").unwrap();
        depot.net.put(papers, 2);
        depot.van("van 2", |van| {
            let boxes = van.place_ref::<u32>("Boxes").unwrap();
            van.put(boxes, 1);
        });
        way.go(&mut depot.net, 2);
        assert_eq!(told(&heard), ["van 1", "Depot", "van 2"], "{way:?}");
    }
}

/// Lorry 1 had the last turn, so the round goes on with the yard, van 3, the
/// depot, and then lorry 1. The offer of the depot lets go of van 1 and van 2,
/// both in the yard, whose round goes on after van 1, and of van 3.
#[test]
fn nets_let_go_two_levels_down_launch_in_the_order_of_every_round() {
    for way in ONE_AT_A_TIME {
        let [van_1, van_2, van_3] = [(); 3].map(|()| refuelling(MANY, inline));
        let bays = vec![vehicle("van 1", van_1.net), vehicle("van 2", van_2.net)];
        let mut depot = around_a_yard(
            [lorry_1(), bays, vec![vehicle("van 3", van_3.net)]],
            |_| {},
            |b, [bays, vans]| {
                takes_the_van(b, bays, "Scrap", "van 1");
                takes_the_van(b, bays, "Tow", "van 2");
                takes_the_van(b, vans, "Sell", "van 3");
            },
        );
        let vans = depot.net.place_ref::<Vehicle>("Vans").unwrap();
        let refuel_1 = depot.refuel("van 1", van_1.refuel);
        let refuel_2 = depot.refuel("van 2", van_2.refuel);
        let refuel_3 = inside(&mut depot.net, (vans, "van 3"), |van| {
            van.fire(van_3.refuel)
        });
        let refuel_3 = refuel_3.unwrap().expect("the tank is there");
        // The depot, lorry 1, van 1 and van 3 have a turn each before the
        // depot holds the vans, and lorry 1 has one more.
        let sales = ["Scrap", "Tow", "Sell"].map(|name| transition(&depot.net, name));
        for sale in sales {
            depot.net.switch_off(sale).unwrap();
        }
        Way::Fires.go(&mut depot.net, 4);
        for sale in sales {
            depot.net.switch_on(sale).unwrap();
        }
        Way::Fires.go(&mut depot.net, 1);
        depot.assert_held("van 1");
        depot.assert_held("van 2");
        let refused = inside(&mut depot.net, (vans, "van 3"), |van| van.fire(None));
        assert!(matches!(refused, Err(NetError::NetHeld(_))), "{refused:?}");
        depot.refuelled("van 1", refuel_1, &van_1.gate);
        depot.refuelled("van 2", refuel_2, &van_2.gate);
        van_3.gate.open();
        patiently("Refuel lands", &mut depot.net, move |net| {
            inside(net, (vans, "van 3"), |van| van.wait(&[refuel_3]).unwrap())
        });
        for sale in sales {
            depot.net.switch_off(sale).unwrap();
        }
        let heard = listening(&mut depot.net);
        way.go(&mut depot.net, 5);
        let order = ["van 2", "van 3", "lorry 1", "van 1", "van 3"];
        assert_eq!(told(&heard), order, "{way:?}");
    }
}

/// `Tow` waits for van 1 as `Scrap` did, and `Refuel` is still in flight there.
#[test]
fn a_net_two_levels_down_that_is_still_held_is_passed_over_again() {
    for way in ONE_AT_A_TIME {
        let van_1 = refuelling(MANY, inline);
        let bays = vec![vehicle("van 1", van_1.net)];
        let mut depot = around_a_yard(
            [lorry_1(), bays, vec![]],
            |_| {},
            |b, [bays, _]| {
                takes_the_van(b, bays, "Scrap", "van 1");
                takes_the_van(b, bays, "Tow", "van 1");
            },
        );
        let refuelling = depot.refuel("van 1", van_1.refuel);
        Way::Fires.go(&mut depot.net, 2);
        let scrap = transition(&depot.net, "Scrap");
        depot.net.switch_off(scrap).unwrap();
        // A run lands what is in flight as it ends.
        let opens = van_1.gate.clone();
        let heard = listening_and(&mut depot.net, move |launched| {
            if launched == 2 {
                opens.open();
            }
        });
        way.go(&mut depot.net, 2);
        assert_eq!(told(&heard), ["lorry 1"; 2], "{way:?}");
        depot.assert_held("van 1");
        depot.refuelled("van 1", refuelling, &van_1.gate);
    }
}

/// `Load` of every van, and `Sweep` of the yard, read outside state, so the
/// library keeps no answer of their guards. The yard and van 1 can launch
/// nothing, van 2 is let go and can launch nothing either, and van 3 stays held.
#[test]
fn a_fire_asks_no_net_twice_though_a_net_two_levels_down_is_let_go() {
    let asked = Heard::default();
    let weather = |name: &'static str| {
        let asked = Arc::clone(&asked);
        Guard::function("the weather allows it", ("box",), move |_: &u32| {
            asked.lock().unwrap().push(name.to_owned());
            false
        })
    };
    let outside = || ExternalState::new().what("the weather");
    let asks = |name: &'static str| {
        let weather = weather(name);
        move |load: &mut TransitionBuilder<'_>| {
            load.inline().reads_external_state(outside()).guard(weather);
        }
    };
    let van_1 = loading(1, asks("van 1")).build().unwrap();
    let van_2 = refuelling(1, asks("van 2"));
    let van_3 = refuelling(1, asks("van 3"));
    let bays = vec![
        vehicle("van 1", van_1),
        vehicle("van 2", van_2.net),
        vehicle("van 3", van_3.net),
    ];
    let lorry_1 = loading(1, asks("lorry 1")).build().unwrap();
    let mut depot = around_a_yard(
        [vec![], bays, vec![vehicle("lorry 1", lorry_1)]],
        |yard| {
            let dust = yard.place::<u32>("Dust");
            yard.seed(dust, [1]);
            let arcs = (TakeArc::new(dust).named("box"),);
            let mut sweep = yard.transition("Sweep", arcs, (), |_: Lent<u32>| {});
            sweep.inline().reads_external_state(outside());
            sweep.guard(weather("Yard"));
        },
        |b, [bays, _]| {
            takes_the_van(b, bays, "Scrap", "van 2");
            takes_the_van(b, bays, "Tow", "van 3");
        },
    );
    let refuel_3 = depot.refuel("van 3", van_3.refuel);
    depot.hold("van 2", (van_2.refuel, &van_2.gate), "Scrap", 1);
    told(&asked);
    assert_eq!(depot.net.fire(None).unwrap(), None);
    // Whether the yard is to be entered at all is asked of all its nets.
    let each_once = ["Yard", "van 1", "van 2", "van 3", "lorry 1"];
    assert_eq!(told(&asked), each_once);
    depot.refuelled("van 3", refuel_3, &van_3.gate);
}

/// Van 1 had the last turn, and `Load` is due in both vans at one instant. The
/// next offer of the depot lets go of van 2, whose turn then comes before van
/// 1's: the depot waits for van 2's `Load`, the one that a run fires first, or
/// for `Close`, its own, where that is due then too.
#[test]
fn a_net_waits_first_for_what_is_due_in_the_net_that_its_next_offer_lets_go() {
    for (way, closes) in [
        (Way::Fires, false),
        (Way::ARun, false),
        (Way::Fires, true),
        (Way::ARun, true),
    ] {
        let timed = |load: &mut TransitionBuilder<'_>| {
            load.inline().timing(Timing::after(MINUTE));
        };
        let mut van_1 = loading(MANY, timed);
        let horn = van_1.place::<u32>("Horn");
        van_1.seed(horn, [1]);
        let arcs = (TakeArc::new(horn).named("horn"),);
        van_1
            .transition("Hoot", arcs, (), |_: Lent<u32>| {})
            .inline();
        let van_2 = refuelling(MANY, timed);
        let vans = vec![
            vehicle("van 1", van_1.build().unwrap()),
            vehicle("van 2", van_2.net),
        ];
        let Depot { mut net, vans, .. } = depot(vans, vec![], 1, |b, [vans, _]| {
            takes_the_van(b, vans, "Scrap", "van 2");
            if closes {
                let door = b.place::<u32>("Door");
                b.seed(door, [1]);
                let arcs = (TakeArc::new(door).named("door"),);
                let mut close = b.transition("Close", arcs, (), |_: Lent<u32>| {});
                close.inline().timing(Timing::after(MINUTE));
            }
        });
        let held = (vans, "van 2");
        hold(
            &mut net,
            None,
            held,
            (van_2.refuel, &van_2.gate),
            "Scrap",
            2,
        );
        let words = net
            .waiting()
            .expect("both are due later")
            .words()
            .to_owned();
        let (first, says) = if closes {
            ("Depot", "Close")
        } else {
            ("van 2", "van 2")
        };
        assert!(words.contains(says), "{words}");
        net.advance_by(MINUTE).unwrap();
        let heard = listening(&mut net);
        way.go(&mut net, 1);
        assert_eq!(told(&heard), [first], "{way:?}");
    }
}

/// The clock moves as the depot asks the guard of `Weigh`, so that `Load` comes
/// due in van 2, which had nothing to launch as the yard's round came to it. The
/// fire comes back to the yard for van 1 alone; van 2 has the next turn there.
#[test]
fn a_net_that_had_nothing_to_launch_waits_for_the_next_fire_though_something_came_due() {
    for way in ONE_AT_A_TIME {
        let hand = ManualTime::new(nine());
        let armed = Arc::new(AtomicBool::new(false));
        let van_1 = refuelling(MANY, inline);
        let van_2 = loading(MANY, |load| {
            load.inline().timing(Timing::after(MINUTE));
        });
        let bays = vec![
            vehicle("van 2", van_2.build().unwrap()),
            vehicle("van 1", van_1.net),
        ];
        let mut depot = around_a_yard(
            [vec![], bays, vec![]],
            |_| {},
            |b, [bays, _]| {
                b.clock(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
                takes_the_van(b, bays, "Scrap", "van 1");
                let scale = b.place::<u32>("Scale");
                b.seed(scale, [1]);
                let arcs = (TakeArc::new(scale).named("load"),);
                let armed = Arc::clone(&armed);
                let passes = Guard::function("it is light", ("load",), move |_: &u32| {
                    if armed.swap(false, Ordering::SeqCst) {
                        hand.move_on(MINUTE);
                    }
                    false
                });
                let mut weigh = b.transition("Weigh", arcs, (), |_: Lent<u32>| {});
                weigh.inline().guard(passes);
                weigh.reads_external_state(ExternalState::new().what("the scale"));
            },
        );
        depot.hold("van 1", (van_1.refuel, &van_1.gate), "Scrap", 1);
        let heard = listening(&mut depot.net);
        armed.store(true, Ordering::SeqCst);
        way.go(&mut depot.net, 2);
        assert!(!armed.load(Ordering::SeqCst), "the guard was asked");
        assert_eq!(told(&heard), ["van 1", "van 2"], "{way:?}");
    }
}

/// `Load` is due in van 1 and lorry 1 at one instant, and in van 2 where that is
/// `also` due. Lorry 1 had the last turn. The next offer of the depot lets go of
/// van 1, in the subnet `Yard`, whose turn then comes after van 2's and the
/// depot's own, and before lorry 1's.
#[test]
fn a_net_waits_first_for_what_is_due_two_levels_down_by_the_order_of_turns() {
    let cases = [
        (None, "van 1"),
        (Some("van 2"), "van 2"),
        (Some("Depot"), "Depot"),
    ];
    for (way, vans_first) in [
        (Way::Fires, false),
        (Way::Fires, true),
        (Way::ARun, false),
        (Way::ARun, true),
    ] {
        for (also, first) in cases {
            let timed = |load: &mut TransitionBuilder<'_>| {
                load.inline().timing(Timing::after(MINUTE));
            };
            let hooting = |boxes: u32| {
                let mut b = loading(boxes, timed);
                let horn = b.place::<u32>("Horn");
                b.seed(horn, [1]);
                let arcs = (TakeArc::new(horn).named("horn"),);
                b.transition("Hoot", arcs, (), |_: Lent<u32>| {}).inline();
                b.build().unwrap()
            };
            let van_1 = refuelling(MANY, timed);
            let van_2 = loading(u32::from(also == Some("van 2")), timed);
            let bays = vec![
                vehicle("van 1", van_1.net),
                vehicle("van 2", van_2.build().unwrap()),
            ];
            let lorries = vec![vehicle("lorry 1", hooting(MANY))];
            let mut depot = around_a_yard(
                [lorries, bays, vec![]],
                |_| {},
                |b, [bays, _]| {
                    takes_the_van(b, bays, "Scrap", "van 1");
                    let door = b.place::<u32>("Door");
                    b.seed(door, (also == Some("Depot")).then_some(1));
                    let arcs = (TakeArc::new(door).named("door"),);
                    let mut close = b.transition("Close", arcs, (), |_: Lent<u32>| {});
                    close.inline().timing(Timing::after(MINUTE));
                },
            );
            depot.hold("van 1", (van_1.refuel, &van_1.gate), "Scrap", 2);
            // The vans come before the yard's own turn, or after it.
            if vans_first {
                let yard = depot.yard;
                depot.net.subnet_scope(yard, Net::had_its_turn).unwrap();
            }
            let waiting = depot.net.waiting().expect("they are due later");
            let words = waiting.words().to_owned();
            let says = if first == "Depot" { "Close" } else { first };
            assert!(words.contains(says), "{says}: {words}");
            depot.net.advance_by(MINUTE).unwrap();
            let heard = listening(&mut depot.net);
            way.go(&mut depot.net, 1);
            assert_eq!(told(&heard), [first], "{way:?}");
        }
    }
}

#[test]
fn nets_let_go_by_one_offer_launch_in_the_order_of_the_round() {
    for way in ONE_AT_A_TIME {
        let (van_1, van_2) = (refuelling(MANY, inline), refuelling(MANY, inline));
        let vans = vec![vehicle("van 1", van_1.net), vehicle("van 2", van_2.net)];
        let Depot { mut net, vans, .. } = depot(vans, vec![], 1, |b, [vans, _]| {
            takes_the_van(b, vans, "Scrap", "van 1");
            takes_the_van(b, vans, "Tow", "van 2");
        });
        let refuel_2 = inside(&mut net, (vans, "van 2"), |van| van.fire(van_2.refuel));
        let refuel_2 = refuel_2.unwrap().expect("the tank is there");
        let held = (vans, "van 1");
        hold(
            &mut net,
            None,
            held,
            (van_1.refuel, &van_1.gate),
            "Scrap",
            1,
        );
        let refused = inside(&mut net, (vans, "van 2"), |van| van.fire(None).unwrap_err());
        assert!(matches!(refused, NetError::NetHeld(_)), "{refused}");
        van_2.gate.open();
        patiently("Refuel lands", &mut net, move |net| {
            inside(net, (vans, "van 2"), |van| van.wait(&[refuel_2]).unwrap())
        });
        net.switch_off(transition(&net, "Tow")).unwrap();
        let heard = listening(&mut net);
        way.go(&mut net, 2);
        assert_eq!(told(&heard), ["van 1", "van 2"], "{way:?}");
    }
}

#[test]
fn a_net_that_lets_another_go_and_can_launch_itself_has_its_turn() {
    for way in ONE_AT_A_TIME {
        let van_1 = refuelling(MANY, inline);
        let vans = vec![vehicle("van 1", van_1.net)];
        let Depot { mut net, vans, .. } = depot(vans, vec![], MANY, |b, [vans, _]| {
            takes_the_van(b, vans, "Scrap", "van 1");
        });
        let held = (vans, "van 1");
        hold(
            &mut net,
            None,
            held,
            (van_1.refuel, &van_1.gate),
            "Scrap",
            1,
        );
        let heard = listening(&mut net);
        way.go(&mut net, 2);
        assert_eq!(told(&heard), ["Depot", "van 1"], "{way:?}");
    }
}

/// `Load` of every van reads outside state, so the library keeps no answer of its
/// guard. Van 1 can launch nothing, van 2 is let go and can launch nothing
/// either, and van 3 stays held.
#[test]
fn a_fire_asks_no_net_twice_though_its_offer_lets_another_go() {
    let asked = Heard::default();
    let asks = |name: &'static str| {
        let asked = Arc::clone(&asked);
        move |load: &mut TransitionBuilder<'_>| {
            let weather = Guard::function("the weather allows it", ("box",), move |_: &u32| {
                asked.lock().unwrap().push(name.to_owned());
                false
            });
            load.inline()
                .reads_external_state(ExternalState::new().what("the weather"))
                .guard(weather);
        }
    };
    let van_1 = loading(1, asks("van 1")).build().unwrap();
    let van_2 = refuelling(1, asks("van 2"));
    let van_3 = refuelling(1, asks("van 3"));
    let vans = vec![
        vehicle("van 1", van_1),
        vehicle("van 2", van_2.net),
        vehicle("van 3", van_3.net),
    ];
    let Depot { mut net, vans, .. } = depot(vans, vec![], 1, |b, [vans, _]| {
        takes_the_van(b, vans, "Scrap", "van 2");
        takes_the_van(b, vans, "Tow", "van 3");
    });
    let refuel_3 = inside(&mut net, (vans, "van 3"), |van| van.fire(van_3.refuel));
    let refuel_3 = refuel_3.unwrap().expect("the tank is there");
    let held = (vans, "van 2");
    hold(
        &mut net,
        None,
        held,
        (van_2.refuel, &van_2.gate),
        "Scrap",
        1,
    );
    told(&asked);
    assert_eq!(net.fire(None).unwrap(), None);
    assert_eq!(told(&asked), ["van 1", "van 2"]);
    van_3.gate.open();
    patiently("Refuel lands", &mut net, move |net| {
        inside(net, (vans, "van 3"), |van| van.wait(&[refuel_3]).unwrap())
    });
}

// ----- where a round resumes -------------------------------------------------

#[test]
fn a_round_begins_with_the_net_itself_when_the_member_of_the_last_turn_has_left() {
    for way in ONE_AT_A_TIME {
        let mut depot = fleet();
        let heard = listening(&mut depot.net);
        way.go(&mut depot.net, 2);
        assert!(depot.net.take(depot.vans, 1)[0].is("van 1"));
        way.go(&mut depot.net, 3);
        assert_eq!(
            told(&heard),
            ["Depot", "van 1", "Depot", "van 2", "lorry 1"],
            "{way:?}"
        );
    }
}

#[test]
fn a_round_resumes_after_a_member_that_moved() {
    for way in ONE_AT_A_TIME {
        let Depot { mut net, .. } = depot(van_1_and_2(), lorry_1(), MANY, |b, [vans, lorries]| {
            b.transition(
                "Move",
                (TakeArc::new(vans).named("van"),),
                (lorries.named("van").passing_on("van"),),
                |van: Lent<Vehicle>| (van.pass_on(),),
            )
            .inline();
        });
        let moves = transition(&net, "Move");
        net.switch_off(moves).unwrap();
        let heard = listening(&mut net);
        way.go(&mut net, 2);
        assert_eq!(told(&heard), ["Depot", "van 1"]);
        net.switch_on(moves).unwrap();
        net.fire(moves).unwrap().expect("van 1 moves");
        net.switch_off(moves).unwrap();
        assert_eq!(told(&heard), ["Depot"], "a fire that names its transition");
        way.go(&mut net, 5);
        assert_eq!(
            told(&heard),
            ["Depot", "van 2", "lorry 1", "van 1", "Depot"],
            "{way:?}"
        );
    }
}

/// Van 1 has loaded its one box and moved. A fire then finds nothing to launch
/// anywhere, so that later fires need not ask van 1's net. It still says where
/// the round goes on: with the bike, whose place is after `Lorries`.
#[test]
fn a_round_resumes_after_a_member_that_moved_and_has_nothing_left_to_launch() {
    for way in ONE_AT_A_TIME {
        let vans = vec![vehicle("van 1", carrying(1))];
        let lorries = vec![vehicle("lorry 1", carrying(0))];
        let mut places = None;
        let Depot { mut net, .. } = depot(vans, lorries, 1, |b, [vans, lorries]| {
            let bikes = b.place_nested::<Vehicle>("Bikes");
            b.seed(bikes, [vehicle("bike", carrying(0))]);
            places = Some((lorries, bikes));
            b.transition(
                "Move",
                (TakeArc::new(vans).named("van"),),
                (lorries.named("van").passing_on("van"),),
                |van: Lent<Vehicle>| (van.pass_on(),),
            )
            .inline();
        });
        let (lorries, bikes) = places.unwrap();
        let moves = transition(&net, "Move");
        net.switch_off(moves).unwrap();
        way.go(&mut net, 2);
        net.switch_on(moves).unwrap();
        net.fire(moves).unwrap().expect("van 1 moves");
        let heard = listening(&mut net);
        way.go(&mut net, 1);
        assert!(told(&heard).is_empty(), "{way:?}");
        for named in [(lorries, "lorry 1"), (bikes, "bike")] {
            inside(&mut net, named, |vehicle| {
                let boxes = vehicle.place_ref::<u32>("Boxes").unwrap();
                vehicle.put(boxes, 1);
            });
        }
        let papers = net.place_ref::<u32>("Papers").unwrap();
        net.put(papers, 1);
        way.go(&mut net, 3);
        assert_eq!(told(&heard), ["bike", "Depot", "lorry 1"], "{way:?}");
    }
}

#[test]
fn a_firing_that_fails_has_used_its_turn() {
    for way in ONE_AT_A_TIME {
        let mut failing = NetBuilder::new();
        let boxes = failing.place::<u32>("Boxes");
        failing.seed(boxes, 0..MANY);
        let load = failing
            .transition(
                "Load",
                (TakeArc::new(boxes).named("box"),),
                (),
                |_: Lent<u32>| -> Result<(), std::fmt::Error> { Err(std::fmt::Error) },
            )
            .inline()
            .id();
        let vans = vec![
            vehicle("van 1", failing.build().unwrap()),
            vehicle("van 2", carrying(MANY)),
        ];
        let Depot { mut net, vans, .. } = depot(vans, lorry_1(), MANY, |_, _| {});
        let heard = listening(&mut net);
        match way {
            Way::Fires => way.go(&mut net, 2),
            Way::ARun => {
                let ended = drivers::run(&mut net, Mode::Sequential, Limits::default());
                assert!(ended.is_err(), "the failure ends the run");
            }
        }
        let counts = inside(&mut net, (vans, "van 1"), |van| van.transition_counts(load));
        assert_eq!(counts.failed, 1);
        way.go(&mut net, 1);
        assert_eq!(told(&heard), ["Depot", "van 1", "van 2"], "{way:?}");
    }
}

#[test]
fn a_firing_that_is_reserved_has_used_its_turn() {
    for way in ONE_AT_A_TIME {
        let van_1 = loading(MANY, |load| {
            load.inline().waits_for_launch();
        });
        let vans = vec![
            vehicle("van 1", van_1.build().unwrap()),
            vehicle("van 2", carrying(MANY)),
        ];
        let mut depot = depot(vans, lorry_1(), MANY, |_, _| {});
        let heard = listening(&mut depot.net);
        // A run's limit counts launches, and a reservation is none.
        way.go(&mut depot.net, if way == Way::ARun { 2 } else { 3 });
        assert_eq!(told(&heard), ["Depot", "van 1", "van 2"], "{way:?}");
    }
}

#[test]
fn a_step_and_a_fire_by_name_take_no_turn() {
    for way in ONE_AT_A_TIME {
        let Depot {
            mut net, check_in, ..
        } = fleet();
        let heard = listening(&mut net);
        way.go(&mut net, 2);
        assert_eq!(net.step().unwrap().len(), 1);
        net.fire(check_in).unwrap().expect("named");
        way.go(&mut net, 1);
        assert_eq!(
            told(&heard),
            ["Depot", "van 1", "Depot", "Depot", "van 2"],
            "{way:?}"
        );
    }
}

#[test]
fn a_fire_and_both_kinds_of_run_continue_one_record() {
    let mut depot = fleet();
    let heard = listening(&mut depot.net);
    Way::Fires.go(&mut depot.net, 1);
    Way::ARun.go(&mut depot.net, 1);
    run(&mut depot.net, Mode::Concurrent, Some(3));
    Way::Fires.go(&mut depot.net, 1);
    assert_eq!(
        told(&heard),
        ["Depot", "van 1", "van 2", "lorry 1", "Depot", "van 1"]
    );
}

// ----- a concurrent run ------------------------------------------------------

/// `Check out` is in the maximal step beside `Check in`.
#[test]
fn a_round_of_a_concurrent_run_gives_every_member_a_turn() {
    let vans = ["van 1", "van 2"].map(|name| vehicle(name, carrying(1)));
    let lorries = vec![vehicle("lorry 1", carrying(1))];
    let Depot { mut net, .. } = depot(vans.into(), lorries, 2, |b, _| {
        let keys = b.place::<u32>("Keys");
        b.seed(keys, [1, 2]);
        b.transition(
            "Check out",
            (TakeArc::new(keys).named("key"),),
            (),
            |_: Lent<u32>| {},
        )
        .inline();
    });
    let check_out = transition(&net, "Check out");
    net.switch_off(check_out).unwrap();
    Way::Fires.go(&mut net, 1);
    net.switch_on(check_out).unwrap();
    let heard = listening(&mut net);
    run(&mut net, Mode::Concurrent, None);
    assert_eq!(
        told(&heard),
        ["van 1", "van 2", "lorry 1", "Depot", "Depot", "Depot"]
    );
}

/// `Close gate` waits until no lorry has a box left, so the launch of lorry
/// 1's last `Load` lets it launch, in the next visit of the round. It is the
/// net around that shows this: two nets inside share no place, so a launch in
/// one lets nothing launch in the other.
#[test]
fn a_round_of_a_concurrent_run_visits_again_until_nothing_launches() {
    let lorries = vec![vehicle("lorry 1", carrying(1))];
    let Depot { mut net, .. } = depot(vec![], lorries, 0, |b, [_, lorries]| {
        let gate = b.place::<u32>("Gate");
        b.seed(gate, [1]);
        let has_a_box = Filter::function("has a box", |lorry: &Vehicle| {
            let (_, net) = &lorry.nets[0];
            net.count(net.place_named("Boxes").unwrap()) > 0
        });
        b.transition(
            "Close gate",
            (TakeArc::new(gate).named("gate"),),
            (),
            |_: Lent<u32>| {},
        )
        .inhibitor(InhibitorArc::new(lorries).filter(has_a_box).named("loaded"))
        .inline();
    });
    let seen = Heard::default();
    let sees = Arc::clone(&seen);
    net.observe_with(
        move |event, _, at| {
            let (kind, transition) = match event {
                Event::Launched { transition, .. } => ("launched", transition),
                Event::Landed { transition, .. } => ("landed", transition),
                _ => return,
            };
            let (_, info) = at.transitions().find(|(id, _)| id == transition).unwrap();
            let name = &info.name;
            sees.lock().unwrap().push(format!("{name} {kind}"));
        },
        Inside::Yes,
    );
    run(&mut net, Mode::Concurrent, None);
    assert_eq!(
        told(&seen),
        [
            "Load launched",
            "Close gate launched",
            "Close gate landed",
            "Load landed"
        ]
    );
}

/// `Scrap` waits for van 1 and lorry 1, in each of which `Refuel` is in flight,
/// and holds both nets still. It is switched off, so that `Depot`, whose turn
/// comes last in the round, lets both go and launches nothing. One thread is
/// left, and the next visit gives it to van 1, the first in the round's order,
/// though van 2 launched last.
#[test]
fn a_round_of_a_concurrent_run_keeps_its_order_at_every_visit() {
    let gate = Gate::new();
    let refuelling = || {
        let waits = gate.clone();
        let mut b = loading(1, |_| {});
        let tank = b.place::<u32>("Tank");
        b.seed(tank, [1]);
        let refuel = b.transition(
            "Refuel",
            (TakeArc::new(tank).named("tank"),),
            (),
            move |_: Lent<u32>| waits.pass(),
        );
        let refuel = refuel.id();
        (b.build().unwrap(), refuel)
    };
    let ((van_1, refuel), (lorry_1, refuel_1)) = (refuelling(), refuelling());
    let vans = vec![vehicle("van 1", van_1), vehicle("van 2", carrying(1))];
    let mut lot = None;
    let Depot { mut net, vans, .. } = depot(
        vans,
        vec![vehicle("lorry 1", lorry_1)],
        0,
        |b, [vans, lorries]| {
            lot = Some(lorries);
            let is_van_1 = Filter::function("is van 1", |van: &Vehicle| van.is("van 1"));
            b.transition(
                "Scrap",
                (
                    TakeArc::new(vans).filter(is_van_1).named("van"),
                    TakeArc::new(lorries).named("lorry"),
                ),
                (),
                |_: Lent<Vehicle>, _: Lent<Vehicle>| {},
            )
            .inline();
        },
    );
    net.set_thread_limit(std::num::NonZeroUsize::new(3).unwrap());
    let lorries = lot.unwrap();
    inside(&mut net, (vans, "van 1"), |van| van.fire(refuel).unwrap()).unwrap();
    inside(&mut net, (lorries, "lorry 1"), |lorry| {
        lorry.fire(refuel_1).unwrap()
    })
    .unwrap();
    assert_eq!(net.step().unwrap(), [], "both nets are held still");
    net.switch_off(transition(&net, "Scrap")).unwrap();
    net.had_its_turn();
    let opens = gate.clone();
    let heard = listening_and(&mut net, move |launched| {
        if launched == 2 {
            opens.open();
        }
    });
    patiently("the run", &mut net, |net| {
        run(net, Mode::Concurrent, None);
    });
    assert_eq!(told(&heard), ["van 2", "van 1", "lorry 1"]);
}

/// `Drive off`, of the net around, launches first and takes van 1, which stands
/// before van 2: van 2 has its turn all the same, in its place in the round.
/// Van 3, which then stands where van 2 stood, has nothing to load.
#[test]
fn a_net_keeps_its_turn_in_a_round_whose_launch_takes_a_token_before_it() {
    let vans = [("van 1", 1), ("van 2", 1), ("van 3", 0)]
        .map(|(name, boxes)| vehicle(name, carrying(boxes)));
    let lorries = vec![vehicle("lorry 1", carrying(1))];
    let Depot { mut net, .. } = depot(vans.into(), lorries, 0, |b, [vans, _]| {
        let orders = b.place::<u32>("Orders");
        b.seed(orders, [1]);
        b.transition(
            "Drive off",
            (
                TakeArc::new(vans).named("van"),
                TakeArc::new(orders).named("order"),
            ),
            (),
            |_: Lent<Vehicle>, _: Lent<u32>| {},
        )
        .inline();
    });
    let heard = listening(&mut net);
    run(&mut net, Mode::Concurrent, None);
    assert_eq!(told(&heard), ["Depot", "van 2", "lorry 1"]);
}

#[test]
fn a_net_inside_that_never_rests_does_not_starve_the_net_around_it() {
    for way in [Some(Way::Fires), Some(Way::ARun), None] {
        let mut van_1 = NetBuilder::new();
        let wheel = van_1.place::<u32>("Wheel");
        van_1.seed(wheel, [0]);
        van_1
            .transition(
                "Load",
                (TakeArc::new(wheel).named("box"),),
                (wheel.named("box").passing_on("box"),),
                |turn: Lent<u32>| (turn.pass_on(),),
            )
            .inline();
        let vans = vec![vehicle("van 1", van_1.build().unwrap())];
        let Depot {
            mut net, check_in, ..
        } = depot(vans, vec![], 3, |_, _| {});
        let heard = listening(&mut net);
        match way {
            Some(way) => way.go(&mut net, 6),
            None => run(&mut net, Mode::Concurrent, Some(6)),
        }
        let round = ["Depot", "van 1"];
        assert_eq!(told(&heard), [round, round, round].concat(), "{way:?}");
        assert_eq!(net.transition_counts(check_in).landed, 3, "{way:?}");
    }
}

// ----- driven nets -------------------------------------------------------------

/// No fire that leaves the choice to `net`, no step and no run fires van 1 or
/// its trailer. Fires on van 1's net, which `van` gives, do.
fn only_the_program_fires(mut net: Net, van: impl Fn(&mut Net, &mut dyn FnMut(&mut Net))) {
    let heard = listening(&mut net);
    Way::Fires.go(&mut net, 3);
    net.step().unwrap();
    Way::ARun.go(&mut net, 3);
    run(&mut net, Mode::Concurrent, Some(3));
    let launched = told(&heard);
    assert_eq!(launched.len(), 10);
    assert!(
        launched
            .iter()
            .all(|name| ["Depot", "lorry 1"].contains(&&**name)),
        "{launched:?}"
    );
    for _ in 0..3 {
        van(&mut net, &mut |van| {
            van.fire(None).unwrap().expect("the program fires it");
        });
    }
    assert_eq!(
        told(&heard),
        ["van 1", "trailer", "van 1"],
        "its own round, by a fire that leaves the choice to it"
    );
}

#[test]
fn a_driven_net_and_the_nets_inside_it_fire_only_for_the_program() {
    let vans = vec![vehicle("van 1", trailing(MANY))];
    let Depot { net, vans, .. } = depot(vans, lorry_1(), MANY, |b, [vans, _]| {
        b.autonomous(vans, false);
    });
    only_the_program_fires(net, |net, f| inside(net, (vans, "van 1"), f));
}

/// Van 1's first try fails, its second is due after a minute, and its deadline
/// passes half a minute later, before the third is due.
#[test]
fn a_try_or_a_deadline_in_a_driven_net_is_served() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let mut van_1 = NetBuilder::new();
        let boxes = van_1.place::<u32>("Boxes");
        van_1.seed(boxes, [1]);
        van_1
            .transition(
                "Load",
                (TakeArc::new(boxes).named("box"),),
                (),
                |_: Lent<u32>| -> Result<(), std::fmt::Error> { Err(std::fmt::Error) },
            )
            .inline()
            .tries(3)
            .wait_between_tries(Timing::after(MINUTE))
            .net_time_deadline(Timing::after(MINUTE * 3 / 2))
            .switched_off_when_failed(true);
        let vans = vec![vehicle("van 1", van_1.build().unwrap())];
        let Depot { mut net, vans, .. } = depot(vans, vec![], 0, |b, [vans, _]| {
            b.autonomous(vans, false);
        });
        inside(&mut net, (vans, "van 1"), |van| van.fire(None).unwrap())
            .expect("the program fires it");
        let seen = Heard::default();
        let sees = Arc::clone(&seen);
        net.observe_with(
            move |event, _, _| {
                let what = match event {
                    Event::TryLaunched { .. } => "a try",
                    Event::Failed {
                        kind: FailureKind::DeadlinePassed,
                        ..
                    } => "deadline passed",
                    Event::Failed { .. } => "failed otherwise",
                    _ => return,
                };
                sees.lock().unwrap().push(what.to_owned());
            },
            Inside::Yes,
        );
        for (minutes, seen_by_then) in [(1, "a try"), (2, "deadline passed")] {
            let limits = Limits {
                until: Some(nine() + minutes * MINUTE),
                ..Limits::default()
            };
            drivers::run(&mut net, mode, limits).unwrap();
            assert_eq!(told(&seen), [seen_by_then], "{mode:?}");
        }
    }
}

/// Van 1 leaves the round as its place becomes driven, so the round begins
/// with `Depot`.
#[test]
fn whether_nets_are_autonomous_is_changed_while_the_net_lives() {
    for way in ONE_AT_A_TIME {
        let Depot { mut net, vans, .. } = fleet();
        let heard = listening(&mut net);
        way.go(&mut net, 2);
        assert_eq!(told(&heard), ["Depot", "van 1"]);
        net.set_autonomous(vans.id(), false).unwrap();
        way.go(&mut net, 4);
        assert_eq!(
            told(&heard),
            ["Depot", "lorry 1", "Depot", "lorry 1"],
            "{way:?}"
        );
        net.set_autonomous(vans.id(), true).unwrap();
        way.go(&mut net, 3);
        assert_eq!(told(&heard), ["Depot", "van 1", "van 2"], "{way:?}");
    }
}

/// Where no turn is taken while its place is driven, the round goes on after
/// the net that had the last one.
#[test]
fn a_net_driven_for_a_while_in_which_no_turn_is_taken_keeps_its_place_in_the_round() {
    for way in ONE_AT_A_TIME {
        let Depot { mut net, vans, .. } = fleet();
        let heard = listening(&mut net);
        way.go(&mut net, 2);
        net.set_autonomous(vans.id(), false).unwrap();
        net.set_autonomous(vans.id(), true).unwrap();
        way.go(&mut net, 1);
        assert_eq!(told(&heard), ["Depot", "van 1", "van 2"], "{way:?}");
    }
}

/// A transition function has no way to say it, nor to set a parameter: `ui`
/// has the case where each does not compile
/// (`fail_carried_net_only_reads_and_writes_ports`). Whoever else may set a
/// parameter of a net may say it, and the net of a token that a firing reads
/// is lent for neither.
#[test]
fn a_change_of_autonomous_is_refused_where_a_parameter_is() {
    let gate = Gate::new();
    let waits = gate.clone();
    let mut van_1 = loading(0, inline);
    van_1.param("speed", 1_u32);
    let hitch = van_1.place_nested::<Vehicle>("Hitch");
    let vans = vec![vehicle("van 1", van_1.build().unwrap())];
    let Depot { mut net, vans, .. } = depot(vans, vec![], 0, |b, [vans, _]| {
        b.transition(
            "Weigh",
            (petritype::ReadArc::new(vans).named("van"),),
            (),
            move |_: &Vehicle| waits.pass(),
        );
    });
    let token = token_of(&net, vans, "van 1");
    let weighing = net.fire(None).unwrap().expect("Weigh");
    let mut refused = |f: &mut dyn FnMut(&mut Net)| {
        let refusal = net.nested_scope(vans.id(), token, |nets| f(nets[0].1));
        let refusal = refusal.expect_err("a firing reads the van");
        assert!(matches!(refusal, NetError::BeingRead { .. }), "{refusal}");
        refusal.to_string()
    };
    let parameter = refused(&mut |van| van.set_param("speed", 2_u32).unwrap());
    let autonomous = refused(&mut |van| van.set_autonomous(hitch.id(), false).unwrap());
    assert_eq!(parameter, autonomous);
    gate.open();
    patiently("Weigh lands", &mut net, move |net| {
        net.wait(&[weighing]).unwrap()
    });
    inside(&mut net, (vans, "van 1"), |van| {
        van.set_param("speed", 2_u32).unwrap();
        van.set_autonomous(hitch.id(), false).unwrap();
        assert_eq!(van.autonomous(hitch.id()), Some(false));
    });
}

#[test]
fn a_place_that_holds_no_nets_declares_nothing_of_the_kind() {
    for autonomous in [true, false] {
        let mut b = NetBuilder::new();
        let papers = b.place::<u32>("Papers");
        let water = b.quantitative_place::<f64>("Water");
        b.seed_amount(water, 1.0);
        b.capacity(papers, 0);
        b.autonomous(papers, autonomous);
        b.autonomous(water, autonomous);
        let refused = b.build().map(|_| ()).unwrap_err();
        let said = refused.to_string();
        for place in ["Papers", "Water"] {
            let words = format!(
                "place {place:?} holds no nets, so it cannot say whether they are autonomous"
            );
            assert!(said.contains(&words), "{said}");
        }
        assert!(
            said.contains("capacity"),
            "beside every other fault: {said}"
        );
    }
    let mut b = NetBuilder::new();
    let papers = b.place::<u32>("Papers");
    let mut net = b.build().unwrap();
    assert_eq!(net.autonomous(papers.id()), None);
    let refused = net.set_autonomous(papers.id(), true).unwrap_err();
    assert!(matches!(refused, NetError::NotNested { .. }), "{refused}");
}

// ----- subnet places -----------------------------------------------------------

#[test]
fn a_subnet_place_has_turns_as_a_place_of_nets_does() {
    for way in ONE_AT_A_TIME {
        for (van_1, second) in [(carrying(MANY), "van 1"), (trailing(MANY), "trailer")] {
            let nets = vec![
                ("van 1", van_1),
                ("van 2", carrying(MANY)),
                ("lorry 1", carrying(MANY)),
            ];
            let mut net = in_subnet_places(nets, true);
            let heard = listening(&mut net);
            way.go(&mut net, 8);
            let rounds = [
                ["Depot", "van 1", "van 2", "lorry 1"],
                ["Depot", second, "van 2", "lorry 1"],
            ];
            assert_eq!(told(&heard), rounds.concat(), "{way:?}");
        }
    }
}

#[test]
fn a_driven_subnet_and_the_nets_inside_it_fire_only_for_the_program() {
    let nets = vec![("van 1", trailing(MANY)), ("lorry 1", carrying(MANY))];
    let net = in_subnet_places(nets, false);
    let place = net.place_named("van 1").unwrap();
    only_the_program_fires(net, |net, f| net.subnet_scope(place, f).unwrap());
}

// ----- who waits for whom, said by an arc ----------------------------------------

/// Steps of `net` and of the net of van 1, until nothing launches.
fn steps(net: &mut Net, vans: PlaceRef<Vehicle>) {
    loop {
        let mut launched = net.step().unwrap().len();
        if net.count(vans.id()) > 0 {
            launched += inside(net, (vans, "van 1"), |van| van.step().unwrap().len());
        }
        if launched == 0 {
            return;
        }
    }
}

#[test]
fn an_arc_on_quiescent_lets_the_net_inside_finish_first() {
    for way in ["fires", "a run", "a concurrent run", "steps"] {
        let left = Arc::new(Mutex::new(Vec::new()));
        let leaves = Arc::clone(&left);
        let vans = vec![vehicle("van 1", carrying(3))];
        let Depot { mut net, vans, .. } = depot(vans, vec![], 0, |b, [vans, _]| {
            let finished = TakeArc::new(vans).filter(Filter::equal("quiescent", true));
            b.transition(
                "Drive off",
                (finished.named("van"),),
                (),
                move |van: Lent<Vehicle>| {
                    let (_, net) = &van.nets[0];
                    let boxes = net.count(net.place_named("Boxes").unwrap());
                    let loaded = net.counts().landed;
                    leaves.lock().unwrap().push((boxes, loaded));
                },
            )
            .inline();
        });
        match way {
            "fires" => Way::Fires.go(&mut net, u64::from(MANY)),
            "a run" => run(&mut net, Mode::Sequential, None),
            "a concurrent run" => run(&mut net, Mode::Concurrent, None),
            _ => steps(&mut net, vans),
        }
        assert_eq!(*left.lock().unwrap(), [(0, 3)], "{way}");
    }
}

/// `Send off`, of the lowest priority, puts the token that `Load` needs into
/// the van's net.
#[test]
fn a_go_on_token_lets_the_net_around_finish_first() {
    for way in [Some(Way::Fires), Some(Way::ARun), None] {
        let mut van_1 = NetBuilder::new();
        let boxes = van_1.place::<u32>("Boxes");
        let go_on = van_1.place::<u32>("Go on");
        van_1.port(go_on);
        van_1.seed(boxes, [1, 2]);
        van_1
            .transition(
                "Load",
                (
                    TakeArc::new(boxes).named("box"),
                    TakeArc::new(go_on).named("go"),
                ),
                (go_on.named("go").passing_on("go"),),
                |_: Lent<u32>, go: Lent<u32>| (go.pass_on(),),
            )
            .inline();
        let vans = vec![vehicle("van 1", van_1.build().unwrap())];
        let Depot { mut net, .. } = depot(vans, vec![], 3, |b, [vans, _]| {
            let orders = b.place::<u32>("Orders");
            b.seed(orders, [1]);
            b.transition(
                "Send off",
                (
                    TakeArc::new(vans)
                        .reaching([Reach::new("Go on").at_most(1)])
                        .named("van"),
                    TakeArc::new(orders).named("order"),
                ),
                (vans.named("van").passing_on("van"),),
                move |van: Lent<Vehicle>, _: Lent<u32>| {
                    van.nets()[0].1.put(go_on, 1).unwrap();
                    (van.pass_on(),)
                },
            )
            .inline()
            .priority(-1.0);
        });
        let heard = listening(&mut net);
        match way {
            Some(way) => way.go(&mut net, u64::from(MANY)),
            None => run(&mut net, Mode::Concurrent, None),
        }
        assert_eq!(
            told(&heard),
            ["Depot", "Depot", "Depot", "Depot", "van 1", "van 1"],
            "{way:?}"
        );
    }
}
