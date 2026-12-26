//! What a reader is told of the firings in flight, read from the library
//! alone: each firing with its launch and its tokens, a token a firing took
//! read where the net keeps it, the firings that hold a token or a net,
//! what outranks a transition, an abandoned function's why and since when,
//! a transition function's write told with its firing, the words of a
//! firing out of time, a function of a replaced net listed whatever the new
//! net has, and the summary a heartbeat tells. None of these readings asks
//! a guard, a key or a priority function of its own.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

use petritype::{
    AskFiring, Clock, Does, Event, FailureKind, Filter, FiringId, FiringInfo, Guard, Holder,
    KeyValue, Launch, Lent, ManualTime, Net, NetBuilder, NetError, NetId, Outranker, PathStep,
    Priority, Query, Reach, ReadArc, TakeArc, TimedOut, TransitionId,
};

use crate::support;
use support::Waiting;
use support::gate::{Gate, Returns};

/// Room for every transition function a test here holds at once.
const ROOM: Launch = Launch {
    threads: std::num::NonZeroUsize::new(8),
    wait: false,
};

/// `Receiving -Sort-> Sorted`, `Sort` reading `Rates` too, up to two
/// firings in flight, each transition function waiting at `gate`.
/// `Receiving` is keyed by the parcel's weight, its key function counting
/// its calls in `keyed`.
struct Sorting {
    net: Net,
    sort: TransitionId,
    receiving: petritype::PlaceRef<u32>,
    rates: petritype::PlaceRef<f64>,
    keyed: Arc<AtomicUsize>,
}

fn sorting(gate: &Gate) -> Sorting {
    let keyed = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&keyed);
    let gate = gate.clone();
    let mut b = NetBuilder::new();
    let receiving = b.place::<u32>("Receiving");
    let rates = b.place::<f64>("Rates");
    let sorted = b.place::<u32>("Sorted");
    b.key(receiving, "weight", move |parcel: &u32| {
        counted.fetch_add(1, Ordering::SeqCst);
        i64::from(*parcel)
    });
    b.seed(receiving, [7, 9]);
    b.seed(rates, [1.5]);
    let sort = b
        .transition(
            "Sort",
            (
                TakeArc::new(receiving).named("parcel"),
                ReadArc::new(rates).named("rate"),
            ),
            (sorted.named("sorted").passing_on("parcel"),),
            move |parcel: Lent<u32>, _rate: &f64| {
                gate.pass();
                (parcel.pass_on(),)
            },
        )
        .auto_concurrency(2)
        .id();
    Sorting {
        net: b.build().expect("the sorting office builds"),
        sort,
        receiving,
        rates,
        keyed,
    }
}

fn ids<T>(net: &Net, place: petritype::PlaceRef<T>) -> Vec<petritype::TokenId> {
    net.tokens(place.id()).map(|(id, _)| id).collect()
}

/// The firings that hold a token or a net, as `(firing, transition, net)`.
fn held(holders: Vec<Holder>) -> Vec<(FiringId, TransitionId, NetId)> {
    holders
        .into_iter()
        .map(|each| (each.firing, each.transition, each.net))
        .collect()
}

/// Two firings in flight: each is listed with its id, its transition, when
/// it launched, on a clock a `ManualTime` moves a second between the two,
/// and its tokens in arc order, taken and read; a token taken is read where its place keeps it, its keys
/// as they were read when it was taken; the token both read is held by
/// both, oldest first; and once both land, nothing is in flight and nothing
/// held.
#[test]
fn each_firing_in_flight_is_told_with_its_launch_and_its_tokens() {
    let gate = Gate::new();
    let Sorting {
        mut net,
        sort,
        receiving,
        rates,
        keyed,
    } = sorting(&gate);
    let at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    let hand = ManualTime::new(at);
    net.set_clock(Clock::real().source(hand.clone())).unwrap();
    let (parcels, rate) = (ids(&net, receiving), ids(&net, rates)[0]);
    let first = net.fire_with(sort, ROOM).unwrap().expect("named");
    hand.move_on(Duration::from_secs(1));
    let second = net.fire_with(sort, ROOM).unwrap().expect("named");
    gate.arrivals(2);

    let in_flight = net.firings_in_flight();
    assert_eq!(
        in_flight
            .iter()
            .map(|each| (each.firing, each.transition))
            .collect::<Vec<_>>(),
        [(first.id(), sort), (second.id(), sort)],
        "in the order of their ids"
    );
    assert_eq!(
        in_flight
            .iter()
            .map(|each| each.launched_at)
            .collect::<Vec<_>>(),
        [at, at + Duration::from_secs(1)],
        "each at the clock's reading as it launched"
    );
    for (each, parcel) in in_flight.iter().zip(&parcels) {
        let told: Vec<(usize, petritype::PlaceId, petritype::TokenId, Does)> = each
            .tokens
            .iter()
            .map(|token| (token.arc, token.place, token.id, token.does))
            .collect();
        assert_eq!(
            told,
            [
                (0, receiving.id(), *parcel, Does::Take),
                (1, rates.id(), rate, Does::Read)
            ],
            "as its launch listed them"
        );
    }

    let calls = keyed.load(Ordering::SeqCst);
    let taken = net
        .taken_token(receiving.id(), parcels[0])
        .expect("taken by the first");
    assert_eq!(taken.value::<u32>(), Some(&7));
    assert_eq!(taken.value::<String>(), None, "another type");
    assert_eq!(
        (taken.label(), taken.debug()),
        ("7".to_owned(), "7".to_owned())
    );
    assert_eq!(
        taken.keys().and_then(|keys| keys.get("weight").cloned()),
        Some(KeyValue::Int(7))
    );
    assert!(taken.nested().is_none(), "a plain place carries no nets");
    let weighs = |weight: i64| Query::new().with_filter(Filter::equal("weight", weight));
    assert_eq!(
        (
            net.matches(&weighs(7), receiving.id(), parcels[0]).unwrap(),
            net.matches(&weighs(9), receiving.id(), parcels[0]).unwrap()
        ),
        (true, false),
        "a filter judges a token taken as it was taken"
    );
    assert_eq!(
        keyed.load(Ordering::SeqCst),
        calls,
        "its keys as read at the take, no key function asked"
    );
    assert!(
        net.taken_token(rates.id(), rate).is_none(),
        "a token read stays in its place"
    );
    assert_eq!(net.count(receiving.id()), 0, "taken, in no place");

    assert_eq!(
        held(net.token_held_by(rates.id(), rate)),
        [(first.id(), sort, net.id()), (second.id(), sort, net.id())],
        "readers share a token, oldest first"
    );
    assert!(net.token_held_by(receiving.id(), parcels[0]).is_empty());

    gate.open();
    net.wait(&[first, second]).expect("both land");
    assert!(net.firings_in_flight().is_empty());
    assert!(net.token_held_by(rates.id(), rate).is_empty(), "free");
    assert!(net.taken_token(receiving.id(), parcels[0]).is_none());
}

/// A launch's event carries the time the net keeps for the firing, which
/// `firings_in_flight` gives: in the loaded net, and lifted out of a net
/// inside, so that a reader that follows the events and one that joins
/// from the state read the same time.
#[test]
fn a_launch_tells_the_time_the_net_keeps_for_it() {
    let gate = Gate::new();
    let Sorting { mut net, sort, .. } = sorting(&gate);
    net.record_events(true);
    let first = net.fire_with(sort, ROOM).unwrap().expect("named");
    let second = net.fire_with(sort, ROOM).unwrap().expect("named");
    let kept: Vec<(FiringId, SystemTime)> = net
        .firings_in_flight()
        .iter()
        .map(|each| (each.firing, each.launched_at))
        .collect();
    let told: Vec<(FiringId, SystemTime)> = net
        .drain_events()
        .filter_map(|event| match event {
            Event::Launched {
                firing,
                launched_at,
                ..
            } => Some((firing, launched_at)),
            _ => None,
        })
        .collect();
    assert_eq!(told, kept);
    assert_eq!(told.len(), 2);

    let inner_gate = gate.clone();
    let mut b = NetBuilder::new();
    let todo = b.place::<u32>("Todo");
    b.seed(todo, [1]);
    let work = b
        .transition(
            "Work",
            (TakeArc::new(todo).named("todo"),),
            (),
            move |_: Lent<u32>| inner_gate.pass(),
        )
        .id();
    let desk = b.build().expect("a desk");
    let mut b = NetBuilder::new();
    let desks = b.place_nested::<Net>("Desks");
    b.seed(desks, [desk]);
    let mut office = b.build().expect("an office");
    office.record_events(true);
    let (token, _) = office.tokens(desks.id()).next().expect("a desk");
    let inner = office
        .nested_scope(desks.id(), token, |nets| {
            nets[0].1.fire_with(work, ROOM).unwrap().expect("named")
        })
        .expect("the program reaches in");
    let nets = office.nested(desks.id(), token).expect("a nested place");
    let kept = nets[0].1.firings_in_flight()[0].launched_at;
    let told: Vec<SystemTime> = office
        .drain_events()
        .filter_map(|event| match event {
            Event::Nested { event, .. } => match *event {
                Event::Launched { launched_at, .. } => Some(launched_at),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(told, [kept], "lifted with its time");

    gate.open();
    net.wait(&[first, second]).expect("both land");
    office
        .nested_scope(desks.id(), token, |nets| nets[0].1.wait(&[inner]).map(drop))
        .expect("the program reaches in")
        .expect("lands");
}

/// A firing cancelled while its function runs fails saying so, and its
/// abandoned function is listed with why and since when; it holds the token
/// its firing read and the one put back, under that firing's id, until the
/// net logs its return.
#[test]
fn an_abandoned_function_holds_what_its_firing_read_and_put_back_until_it_returns() {
    let gate = Gate::new();
    let Sorting {
        mut net,
        sort,
        receiving,
        rates,
        ..
    } = sorting(&gate);
    net.record_events(true);
    let returns = Returns::of(&mut net);
    let (parcel, rate) = (ids(&net, receiving)[0], ids(&net, rates)[0]);
    let firing = net.fire_with(sort, ROOM).unwrap().expect("named");
    gate.arrivals(1);
    let launched_at = net.firings_in_flight()[0].launched_at;
    net.drain_events().for_each(drop);

    net.cancel_in_flight();
    let failed: Vec<(FailureKind, bool)> = net
        .drain_events()
        .filter_map(|event| match event {
            Event::Failed {
                kind, abandoned, ..
            } => Some((kind, abandoned)),
            _ => None,
        })
        .collect();
    assert_eq!(failed, [(FailureKind::Cancelled, true)]);
    let abandoned = net.abandoned();
    assert_eq!(abandoned.len(), 1);
    assert_eq!(
        (
            abandoned[0].firing,
            abandoned[0].net,
            abandoned[0].kind,
            abandoned[0].launched_at
        ),
        (firing.id(), net.id(), FailureKind::Cancelled, launched_at),
        "why, and since when"
    );
    let holder = [(firing.id(), sort, net.id())];
    assert_eq!(held(net.token_held_by(rates.id(), rate)), holder, "read");
    assert_eq!(
        held(net.token_held_by(receiving.id(), parcel)),
        holder,
        "put back"
    );

    gate.open();
    returns.next();
    assert_eq!(
        held(net.token_held_by(rates.id(), rate)),
        holder,
        "held until the net is next called"
    );
    assert_eq!(
        (net.in_flight_summary().abandoned, net.abandoned().len()),
        (1, 1),
        "counted as listed, until its return is told"
    );
    net.catch_up().unwrap();
    assert_eq!(
        (net.in_flight_summary().abandoned, net.abandoned().len()),
        (0, 0)
    );
    assert!(net.drain_events().any(
        |event| matches!(event, Event::FunctionReturned { firing: id, .. } if id == firing.id())
    ));
    assert!(net.token_held_by(rates.id(), rate).is_empty());
    assert!(net.token_held_by(receiving.id(), parcel).is_empty());
}

/// `Jobs -Work-> Done`, `Work`'s transition function asking for its firing
/// and doing what `function` does with it, its real-time limit `limit`.
fn timed(
    function: impl Fn(&FiringInfo) + Send + Sync + 'static,
    limit: Duration,
) -> (Net, TransitionId) {
    let mut b = NetBuilder::new();
    let jobs = b.place::<u32>("Jobs");
    let done = b.place::<u32>("Done");
    b.seed(jobs, [1]);
    let work = b
        .transition(
            "Work",
            (TakeArc::new(jobs).named("job"), AskFiring),
            (done.named("done").passing_on("job"),),
            move |job: Lent<u32>, firing: FiringInfo| {
                function(&firing);
                (job.pass_on(),)
            },
        )
        .real_time_limit(limit)
        .id();
    (b.build().expect("one transition"), work)
}

/// The failure of a firing out of time says whether its function was
/// abandoned, in the Python library's words, and its `Failed` says so with
/// `abandoned`: true for a transition function still held when its time was
/// up, false for one that came back late, which leaves nothing running.
#[test]
fn a_firing_out_of_time_says_whether_its_function_was_abandoned() {
    let gate = Gate::new();
    let held = gate.clone();
    let (mut net, work) = timed(move |_| held.pass(), Duration::from_millis(20));
    net.record_events(true);
    let firing = net.fire_with(work, ROOM).unwrap().expect("named");
    let outcome = net.wait(std::slice::from_ref(&firing)).unwrap();
    let failure = outcome[0].failure().expect("out of time");
    let timed_out = failure
        .error
        .downcast_ref::<TimedOut>()
        .expect("a TimedOut");
    assert!(timed_out.abandoned);
    assert_eq!(
        failure.error.to_string(),
        format!(
            "firing {} of transition \"Work\" ran out of its real_time_limit of 0.02 s: its \
             function, abandoned, has not returned, and no net launches beside it until it returns",
            firing.id()
        )
    );
    let told: Vec<(FailureKind, bool)> = net
        .drain_events()
        .filter_map(|event| match event {
            Event::Failed {
                kind, abandoned, ..
            } => Some((kind, abandoned)),
            _ => None,
        })
        .collect();
    assert_eq!(told, [(FailureKind::TimedOut, true)]);
    assert_eq!(net.abandoned()[0].kind, FailureKind::TimedOut);
    gate.open();

    // A transition function that waits until its time is up and then
    // returns: late.
    let (mut net, work) = timed(
        |firing| {
            while !firing.real_time_left().is_zero() {
                std::thread::yield_now();
            }
        },
        Duration::from_millis(5),
    );
    net.record_events(true);
    let returns = Returns::of(&mut net);
    let firing = net.fire_with(work, ROOM).unwrap().expect("named");
    returns.next();
    net.catch_up().unwrap();
    let failure = firing
        .outcome()
        .and_then(petritype::Outcome::failure)
        .expect("late");
    assert_eq!(
        failure.error.to_string(),
        format!(
            "firing {} of transition \"Work\" ran out of its real_time_limit of 0.005 s: it ended \
             late, and its result is refused",
            firing.id()
        )
    );
    assert!(
        net.drain_events().any(|event| matches!(
            event,
            Event::Failed {
                kind: FailureKind::TimedOut,
                abandoned: false,
                ..
            }
        )),
        "nothing left running"
    );
    assert!(net.abandoned().is_empty());
}

/// A garage with a bay at its port, and `inner`, a net of its own at its
/// port `Lot`, to be held at a depth.
fn garage(inner: Net) -> Net {
    let mut b = NetBuilder::new();
    let bay = b.place::<String>("Bay");
    let lot = b.place_nested::<Net>("Lot");
    b.port(bay);
    b.port(lot);
    b.seed(lot, [inner]);
    b.build().expect("a garage")
}

/// A net of nothing, to be carried.
fn empty_net() -> Net {
    let mut b = NetBuilder::new();
    b.place::<u32>("Nothing");
    b.build().expect("an empty net")
}

/// A net held by a firing in flight is named with the firing that holds
/// it, its transition and the net it is a firing of: one carried by a
/// token taken, at any depth, and one carried by a token read. It is read
/// through the token taken as it was at the launch, and is free once the
/// firing lands.
#[test]
fn a_net_a_firing_holds_is_named_with_the_firings_that_hold_it() {
    let gate = Gate::new();
    let (taking, reading) = (gate.clone(), gate.clone());
    let deep = empty_net();
    let deep_id = deep.id();
    let parked = garage(deep);
    let parked_id = parked.id();
    let watched = garage(empty_net());
    let watched_id = watched.id();
    let mut b = NetBuilder::new();
    let street = b.place_nested::<Net>("Street");
    let yard = b.place_nested::<Net>("Yard");
    let tower = b.place_nested::<Net>("Tower");
    b.seed(street, [parked]);
    b.seed(tower, [watched]);
    let tow = b
        .transition(
            "Tow",
            (TakeArc::new(street).named("garage"),),
            (yard.named("garage").passing_on("garage"),),
            move |garage: Lent<Net>| {
                taking.pass();
                (garage.pass_on(),)
            },
        )
        .id();
    let watch = b
        .transition(
            "Watch",
            (ReadArc::new(tower).named("garage"),),
            (),
            move |_: &Net| reading.pass(),
        )
        .id();
    let mut net = b.build().expect("the street builds");
    let towed = net.fire_with(tow, ROOM).unwrap().expect("named");
    let watching = net.fire_with(watch, ROOM).unwrap().expect("named");
    gate.arrivals(2);

    let held_by = |net: &Net, id| -> Vec<(FiringId, TransitionId, petritype::NetId)> {
        net.net_held_by(id)
            .into_iter()
            .map(|each: Holder| (each.firing, each.transition, each.net))
            .collect()
    };
    let outer = net.id();
    assert_eq!(held_by(&net, parked_id), [(towed.id(), tow, outer)]);
    assert_eq!(
        held_by(&net, deep_id),
        [(towed.id(), tow, outer)],
        "a net inside the net taken is held too"
    );
    assert_eq!(held_by(&net, watched_id), [(watching.id(), watch, outer)]);
    assert!(
        held_by(&net, net.id()).is_empty(),
        "nothing holds the net asked"
    );

    let taken = net.firings_in_flight()[0].tokens[0];
    let nets = net
        .taken_token(taken.place, taken.id)
        .and_then(|token| token.nested())
        .expect("the garage carries itself");
    assert_eq!(nets.len(), 1);
    assert_eq!(nets[0].1.id(), parked_id);

    gate.open();
    net.wait(&[towed, watching]).expect("both land");
    assert!(held_by(&net, parked_id).is_empty());
    assert!(held_by(&net, watched_id).is_empty());
}

/// A net carried by a token that rests at a subnet's port is held by a
/// firing of the net around that reads the token through the port, or
/// takes it, as `net_held_by` names it; and the library refuses a write
/// into the net it reads.
#[test]
fn a_net_at_a_port_is_held_by_a_firing_of_the_net_around() {
    let gate = Gate::new();
    let (looking, hauling) = (gate.clone(), gate.clone());
    let watched = empty_net();
    let watched_id = watched.id();
    let hauled = empty_net();
    let hauled_id = hauled.id();
    let mut b = NetBuilder::new();
    let quay = b.place_nested::<Net>("Quay");
    let east = b.subnet_place("East", garage(watched));
    let west = b.subnet_place("West", garage(hauled));
    let east_lot = b.port_of::<Net>(east, "Lot");
    let west_lot = b.port_of::<Net>(west, "Lot");
    let look = b
        .transition(
            "Look",
            (ReadArc::new(east_lot).named("lot"),),
            (),
            move |_: &Net| looking.pass(),
        )
        .id();
    let haul = b
        .transition(
            "Haul",
            (TakeArc::new(west_lot).named("lot"),),
            (quay.named("lot").passing_on("lot"),),
            move |lot: Lent<Net>| {
                hauling.pass();
                (lot.pass_on(),)
            },
        )
        .id();
    let mut net = b.build().expect("a harbour");
    let looked = net.fire_with(look, ROOM).unwrap().expect("named");
    let hauling = net.fire_with(haul, ROOM).unwrap().expect("named");
    gate.arrivals(2);

    let outer = net.id();
    assert_eq!(
        held(net.net_held_by(watched_id)),
        [(looked.id(), look, outer)],
        "read at the port"
    );
    assert_eq!(
        held(net.net_held_by(hauled_id)),
        [(hauling.id(), haul, outer)],
        "taken from the port"
    );
    let (token, _) = net.tokens(east_lot.id()).next().expect("the lot's net");
    let written = net.subnet_scope(east.id(), |garage| {
        let lot = garage.place_named("Lot").expect("its port");
        garage.nested_scope(lot, token, |nets| {
            let nothing = nets[0].1.place_ref::<u32>("Nothing").expect("a place");
            nets[0].1.put(nothing, 1)
        })
    });
    assert!(
        !matches!(written, Ok(Ok(_))),
        "a net read is not written: {written:?}"
    );

    gate.open();
    net.wait(&[looked, hauling]).expect("both land");
    assert!(net.net_held_by(watched_id).is_empty());
    assert!(net.net_held_by(hauled_id).is_empty());
}

/// A token at a port is held from both sides: asked of the net around, it
/// names the firing of the subnet that reads it and its own, oldest
/// launched first, each with its net; asked of the subnet, the subnet's
/// alone.
#[test]
fn a_port_token_is_held_by_the_firings_of_both_nets() {
    let gate = Gate::new();
    let (checking, looking) = (gate.clone(), gate.clone());
    let mut b = NetBuilder::new();
    let bay = b.place::<u32>("Bay");
    b.port(bay);
    b.seed(bay, [5]);
    let check = b
        .transition(
            "Check",
            (ReadArc::new(bay).named("bay"),),
            (),
            move |_: &u32| checking.pass(),
        )
        .id();
    let dock = b.build().expect("a dock");
    let dock_id = dock.id();
    let mut b = NetBuilder::new();
    let warm = b.place::<u32>("Warm");
    b.seed(warm, [1]);
    let warm = b
        .transition(
            "Warm",
            (TakeArc::new(warm).named("warm"),),
            (),
            |_: Lent<u32>| {},
        )
        .id();
    let harbour = b.subnet_place("Harbour", dock);
    let window = b.port_of::<u32>(harbour, "Bay");
    // A clock that stands still, moved between the launches: a net's clock
    // counts whole milliseconds, and the real one may launch both in one.
    b.clock(Clock::simulated(SystemTime::UNIX_EPOCH));
    let look = b
        .transition(
            "Look",
            (ReadArc::new(window).named("bay"),),
            (),
            move |_: &u32| looking.pass(),
        )
        .id();
    let mut net = b.build().expect("a harbour");
    let place = harbour.id();
    // A firing of the net around first, so that its next has a later id
    // than the subnet's first.
    net.fire_and_wait(warm).expect("Warm fires");
    let checked = net
        .subnet_scope(place, |dock| dock.fire_with(check, ROOM))
        .expect("the program reaches in")
        .unwrap()
        .expect("named");
    gate.arrivals(1);
    net.advance_by(Duration::from_millis(1)).expect("simulated");
    let looked = net.fire_with(look, ROOM).unwrap().expect("named");
    gate.arrivals(2);

    let (token, _) = net.tokens(window.id()).next().expect("the port's token");
    let outer = net.id();
    assert_eq!(
        held(net.token_held_by(window.id(), token)),
        [(checked.id(), check, dock_id), (looked.id(), look, outer)],
        "both nets, oldest launched first"
    );
    let subnet = net.subnet(place).expect("the dock");
    let port = subnet.place_named("Bay").expect("its port");
    assert_eq!(
        held(subnet.token_held_by(port, token)),
        [(checked.id(), check, dock_id)],
        "the subnet sees its own"
    );

    gate.open();
    net.wait(&[looked]).expect("lands");
    net.subnet_scope(place, move |dock| dock.wait(&[checked]).map(drop))
        .expect("the program reaches in")
        .expect("lands");
    assert!(net.token_held_by(window.id(), token).is_empty());
}

/// A function abandoned while its firing read a token carrying a net, or
/// had taken one and put it back, holds that net until its return is
/// told: `net_held_by` names it, as the library keeps the net still.
#[test]
fn an_abandoned_function_holds_the_nets_its_tokens_carry() {
    let gate = Gate::new();
    let (taking, reading) = (gate.clone(), gate.clone());
    let towed = garage(empty_net());
    let towed_id = towed.id();
    let watched = garage(empty_net());
    let watched_id = watched.id();
    let mut b = NetBuilder::new();
    let street = b.place_nested::<Net>("Street");
    let yard = b.place_nested::<Net>("Yard");
    let tower = b.place_nested::<Net>("Tower");
    b.seed(street, [towed]);
    b.seed(tower, [watched]);
    let tow = b
        .transition(
            "Tow",
            (TakeArc::new(street).named("garage"),),
            (yard.named("garage").passing_on("garage"),),
            move |garage: Lent<Net>| {
                taking.pass();
                (garage.pass_on(),)
            },
        )
        .id();
    let watch = b
        .transition(
            "Watch",
            (ReadArc::new(tower).named("garage"),),
            (),
            move |_: &Net| reading.pass(),
        )
        .id();
    let mut net = b.build().expect("the street builds");
    let returns = Returns::of(&mut net);
    let towing = net.fire_with(tow, ROOM).unwrap().expect("named");
    let watching = net.fire_with(watch, ROOM).unwrap().expect("named");
    gate.arrivals(2);
    net.cancel_in_flight();
    assert_eq!(net.abandoned().len(), 2, "both functions run on");

    let outer = net.id();
    assert_eq!(
        held(net.net_held_by(towed_id)),
        [(towing.id(), tow, outer)],
        "taken, put back, and kept"
    );
    assert_eq!(
        held(net.net_held_by(watched_id)),
        [(watching.id(), watch, outer)],
        "read, and kept"
    );
    let (token, _) = net.tokens(tower.id()).next().expect("the garage");
    assert!(
        matches!(
            net.nested_scope(tower.id(), token, |_| ()),
            Err(NetError::BeingRead { .. })
        ),
        "the library keeps it still"
    );

    gate.open();
    returns.take(2);
    net.catch_up().unwrap();
    assert!(net.net_held_by(towed_id).is_empty());
    assert!(net.net_held_by(watched_id).is_empty());
}

/// `High` at priority 2 and `Low` at 0, each taking from a place of its
/// own, its transition function waiting at `gate`; and `Odd`, whose
/// priority function answers NaN, its own place empty until `odd` is put
/// in.
fn ranked(
    gate: &Gate,
) -> (
    Net,
    [TransitionId; 3],
    petritype::PlaceRef<u32>,
    Arc<AtomicUsize>,
) {
    let asked = Arc::new(AtomicUsize::new(0));
    let mut b = NetBuilder::new();
    let mut ids = Vec::new();
    for (name, priority) in [("High", 2.0), ("Low", 0.0)] {
        let place = b.place::<u32>(name);
        b.seed(place, [1]);
        let gate = gate.clone();
        ids.push(
            b.transition(
                name,
                (TakeArc::new(place).named("token"),),
                (),
                move |_: Lent<u32>| gate.pass(),
            )
            .priority(priority)
            .id(),
        );
    }
    let odd = b.place::<u32>("Odd");
    b.port(odd);
    let counted = Arc::clone(&asked);
    ids.push(
        b.transition(
            "Odd",
            (TakeArc::new(odd).named("token"),),
            (),
            |_: Lent<u32>| {},
        )
        .priority(Priority::function("odd", ("token",), move |_: &u32| {
            counted.fetch_add(1, Ordering::SeqCst);
            f64::NAN
        }))
        .id(),
    );
    (
        b.build().expect("three transitions"),
        ids.try_into().unwrap(),
        odd,
        asked,
    )
}

/// What outranks an enabled transition is the transition the `Outranked`
/// refusal names, with its priority: a firable one, and once it is in
/// flight, its firing. A transition whose priority function fails says so,
/// and nothing outranks it. Each reading is the same in `transition_statuses`.
#[test]
fn what_outranks_is_what_the_refusal_names() {
    let gate = Gate::new();
    let (mut net, [high, low, odd], odd_place, _) = ranked(&gate);
    let told = |outranker: Option<Outranker>| {
        outranker.map(|each| (each.transition, each.priority, each.firing))
    };
    let firable = Some((high, 2.0, None));
    assert_eq!(
        told(net.transition_status(low).unwrap().outranked_by),
        firable
    );
    assert_eq!(
        net.transition_status(high).unwrap().outranked_by,
        None,
        "firable"
    );
    assert_eq!(
        net.transition_status(odd).unwrap().outranked_by,
        None,
        "not enabled"
    );
    let NetError::Outranked(refused) = net.fire(low).unwrap_err() else {
        panic!("outranked");
    };
    assert_eq!(
        (refused.by, refused.by_priority, refused.in_flight),
        (high, 2.0, false)
    );
    assert_eq!(told(net.transition_statuses()[1].outranked_by), firable);

    let flying = net.fire_with(high, ROOM).unwrap().expect("named");
    let by_firing = Some((high, 2.0, Some(flying.id())));
    assert_eq!(
        told(net.transition_status(low).unwrap().outranked_by),
        by_firing
    );
    let NetError::Outranked(refused) = net.fire(low).unwrap_err() else {
        panic!("outranked");
    };
    assert_eq!((refused.by, refused.in_flight), (high, true));

    net.put(odd_place, 1);
    let status = net.transition_status(odd).unwrap();
    assert!(status.priority_failed);
    assert_eq!(status.outranked_by, None, "its priority failed");
    assert!(
        !net.transition_status(low).unwrap().priority_failed
            && !net.transition_status(high).unwrap().priority_failed
    );
    let statuses = net.transition_statuses();
    assert!(statuses[2].priority_failed && statuses[2].outranked_by.is_none());
    assert_eq!(
        told(statuses[1].outranked_by),
        by_firing,
        "a failed priority holds nothing back"
    );
    gate.open();
    net.wait(&[flying]).expect("High lands");
}

/// The readings ask no guard, filter, key or priority function of their
/// own: once the net has worked its answers out, reading what is in flight,
/// what holds a token or a net, what outranks, whether a priority failed,
/// and the summary a heartbeat tells asks none again.
#[test]
fn the_readings_ask_no_function_of_their_own() {
    let gate = Gate::new();
    let guarded = Arc::new(AtomicUsize::new(0));
    let ranked_calls = Arc::new(AtomicUsize::new(0));
    let (g, r) = (Arc::clone(&guarded), Arc::clone(&ranked_calls));
    let held = gate.clone();
    let mut b = NetBuilder::new();
    let jobs = b.place::<u32>("Jobs");
    let rules = b.place::<u32>("Rules");
    b.seed(jobs, [1, 2, 3]);
    b.seed(rules, [0]);
    let work = b
        .transition(
            "Work",
            (
                TakeArc::new(jobs).named("job"),
                ReadArc::new(rules).named("rule"),
            ),
            (),
            move |_: Lent<u32>, _: &u32| held.pass(),
        )
        .guard(Guard::function("sane", ("job",), move |_: &u32| {
            g.fetch_add(1, Ordering::SeqCst);
            true
        }))
        .priority(Priority::function("rank", ("job",), move |job: &u32| {
            r.fetch_add(1, Ordering::SeqCst);
            f64::from(*job)
        }))
        .auto_concurrency(2)
        .id();
    let mut net = b.build().expect("one transition");
    // Counted as the net keeps its answers, not as the check asks afresh.
    net.check_kept_answers(false);
    let firing = net.fire_with(work, ROOM).unwrap().expect("named");
    gate.arrivals(1);
    let rule = ids(&net, rules)[0];
    // Every answer worked out once.
    let _ = net.transition_statuses();
    let before = (
        guarded.load(Ordering::SeqCst),
        ranked_calls.load(Ordering::SeqCst),
    );
    for _ in 0..3 {
        let _ = net.firings_in_flight();
        let _ = net.token_held_by(rules.id(), rule);
        let _ = net.net_held_by(net.id());
        let _ = net.transition_status(work);
        let _ = net.transition_statuses();
        let _ = net.in_flight_summary();
    }
    assert_eq!(
        (
            guarded.load(Ordering::SeqCst),
            ranked_calls.load(Ordering::SeqCst)
        ),
        before,
        "nothing asked again"
    );
    gate.open();
    net.wait(&[firing]).expect("lands");
}

/// A transition function's write into a net its token carries is told,
/// inside the net, as that firing's: its `Added` and `Removed` carry the
/// firing's id, a firing of the net that holds the token, whose `Landed`
/// follows. A program's write carries none.
#[test]
fn a_transition_function_s_write_into_a_carried_net_is_told_with_its_firing() {
    let mut b = NetBuilder::new();
    let bay = b.place::<String>("Bay");
    b.port(bay);
    b.seed(bay, ["old car".to_owned()]);
    let garage = b.build().expect("a garage");
    let mut b = NetBuilder::new();
    let street = b.place::<String>("Street");
    let garages = b.place_nested::<Net>("Garages");
    let parked = b.place_nested::<Net>("Parked");
    b.exposed();
    b.seed(street, ["a car".to_owned()]);
    b.seed(garages, [garage]);
    let park = b
        .transition(
            "Park",
            (
                TakeArc::new(street).named("car"),
                TakeArc::new(garages)
                    .reaching([Reach::new("Bay").passing_on("car").removes(1)])
                    .named("garage"),
            ),
            (parked.named("garage").passing_on("garage"),),
            |car: Lent<String>, garage: Lent<Net>| {
                let bay = garage.place_ref::<String>("Bay").expect("a bay");
                let old = garage.tokens(bay.id()).next().expect("the old car").0;
                garage.net().remove(bay, old)?;
                garage.net().put_lent(bay, car)?;
                Ok::<_, NetError>((garage.pass_on(),))
            },
        )
        .id();
    let mut net = b.build().expect("the street builds");
    net.record_events(true);
    let firing = net.fire_with(park, Launch::WAIT).unwrap().expect("named");
    let events: Vec<Event> = net.drain_events().collect();
    let inner: Vec<(&str, Option<FiringId>)> = events
        .iter()
        .filter_map(|event| match event {
            Event::Nested { event, .. } => match **event {
                Event::Added { firing, .. } => Some(("added", firing)),
                Event::Removed { firing, .. } => Some(("removed", firing)),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(
        inner,
        [("removed", Some(firing.id())), ("added", Some(firing.id()))],
        "{events:?}"
    );
    let landed = events
        .iter()
        .position(|event| matches!(event, Event::Landed { .. }))
        .expect("landed");
    assert!(
        events[..landed]
            .iter()
            .any(|event| matches!(event, Event::Nested { .. })),
        "told before its landing"
    );

    let (token, _) = net.tokens(parked.id()).next().expect("parked");
    net.nested_scope(parked.id(), token, |nets| {
        let garage = &mut *nets[0].1;
        let bay = garage.place_ref::<String>("Bay").expect("a bay");
        garage.put(bay, "a bike".to_owned());
    })
    .expect("the program reaches in");
    let program: Vec<Option<FiringId>> = net
        .drain_events()
        .filter_map(|event| match event {
            Event::Nested { event, .. } => match *event {
                Event::Added { firing, .. } => Some(firing),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(program, [None], "a program's write is no firing's");
}

/// A net that replaces another of a different make lists the function the
/// old one abandoned, under the old net's firing and transition, though it
/// has no transition of that name, refuses to launch while it runs, and
/// logs its return, naming the old net.
#[test]
fn a_function_of_a_replaced_net_is_listed_whatever_the_new_net_has() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut b = NetBuilder::new();
    let dough = b.place::<u32>("Dough");
    b.seed(dough, [1]);
    let bake = b
        .transition(
            "Bake",
            (TakeArc::new(dough).named("dough"),),
            (),
            move |_: Lent<u32>| {
                held.pass();
            },
        )
        .id();
    let mut before = b.build().expect("a bakery");
    let firing = before.fire_with(bake, ROOM).unwrap().expect("named");
    gate.arrivals(1);
    before.cancel_in_flight();
    let launched_at = before.abandoned()[0].launched_at;
    let old = before.id();

    let mut b = NetBuilder::new();
    let wool = b.place::<u32>("Wool");
    b.seed(wool, [1]);
    let spin = b
        .transition(
            "Spin",
            (TakeArc::new(wool).named("wool"),),
            (),
            |_: Lent<u32>| {},
        )
        .id();
    let mut after = b.build().expect("a spinner");
    after.record_events(true);
    let returns = Returns::of(&mut after);
    after.continue_abandoned(&before);
    drop(before);
    let listed: Vec<_> = after
        .abandoned()
        .into_iter()
        .map(|each| {
            (
                each.firing,
                each.transition,
                each.net,
                each.kind,
                each.launched_at,
            )
        })
        .collect();
    assert_eq!(
        listed,
        [(firing.id(), bake, old, FailureKind::Cancelled, launched_at)]
    );
    assert!(
        after.transition_named("Bake").is_none(),
        "the new net has no Bake"
    );
    assert!(matches!(
        after.fire(spin),
        Err(NetError::FunctionStillRunning(_))
    ));
    assert_eq!(after.in_flight_summary().abandoned, 1);

    gate.open();
    returns.next();
    after.catch_up().unwrap();
    assert!(after.drain_events().any(|event| event
        == Event::FunctionReturned {
            firing: firing.id(),
            transition: bake,
            net: old,
            error: None,
        }));
    assert!(after.abandoned().is_empty());
    assert!(after.fire(spin).unwrap().is_some(), "launches again");
}

/// The summary a heartbeat tells counts the firings in flight in the whole
/// tree, a net inside included, and the abandoned functions, and names the
/// firing launched earliest, with the way to its net when it is inside.
#[test]
fn the_summary_counts_the_tree_and_names_the_firing_launched_earliest() {
    let gate = Gate::new();
    let (inner_gate, outer_gate) = (gate.clone(), gate.clone());
    let mut b = NetBuilder::new();
    let todo = b.place::<u32>("Todo");
    b.seed(todo, [1]);
    let work = b
        .transition(
            "Work",
            (TakeArc::new(todo).named("todo"),),
            (),
            move |_: Lent<u32>| {
                inner_gate.pass();
            },
        )
        .id();
    let desk = b.build().expect("a desk");
    let desk_id = desk.id();
    let mut b = NetBuilder::new();
    let desks = b.place_nested::<Net>("Desks");
    let inbox = b.place::<u32>("Inbox");
    b.seed(desks, [desk]);
    b.seed(inbox, [1, 2]);
    let file = b
        .transition(
            "File",
            (TakeArc::new(inbox).named("letter"),),
            (),
            move |_: Lent<u32>| {
                outer_gate.pass();
            },
        )
        .auto_concurrency(2)
        .id();
    // A clock that stands still, moved between the launches: a net's clock
    // counts whole milliseconds, and the real one may launch all in one.
    b.clock(Clock::simulated(SystemTime::UNIX_EPOCH));
    let mut net = b.build().expect("an office");
    let empty = net.in_flight_summary();
    assert_eq!(
        (empty.in_flight, empty.abandoned, empty.longest),
        (0, 0, None)
    );

    let (token, _) = net.tokens(desks.id()).next().expect("a desk");
    let inner = net
        .nested_scope(desks.id(), token, |nets| {
            nets[0].1.fire_with(work, ROOM).unwrap().expect("named")
        })
        .expect("the program reaches in");
    gate.arrivals(1);
    net.advance_by(Duration::from_millis(1)).expect("simulated");
    let first = net.fire_with(file, ROOM).unwrap().expect("named");
    let second = net.fire_with(file, ROOM).unwrap().expect("named");
    gate.arrivals(3);
    let summary = net.in_flight_summary();
    assert_eq!((summary.in_flight, summary.abandoned), (3, 0), "the tree");
    let longest = summary.longest.expect("three in flight");
    assert_eq!(
        (
            longest.firing,
            longest.transition,
            longest.nested_ids.clone()
        ),
        (inner.id(), work, vec![desk_id]),
        "the inner firing, launched first"
    );
    assert_eq!(
        longest.path,
        [PathStep::Token {
            place: desks.id(),
            token,
            net: String::new()
        }]
    );

    net.cancel_in_flight();
    let summary = net.in_flight_summary();
    assert_eq!(
        (summary.in_flight, summary.abandoned, summary.longest),
        (0, 3, None),
        "an abandoned function has its count, and is never the longest"
    );
    gate.open();
    drop((first, second));
}
