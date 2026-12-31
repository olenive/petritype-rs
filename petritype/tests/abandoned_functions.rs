//! A transition function that runs out of its real-time limit cannot be
//! stopped: it is abandoned, runs on, and its writes are refused. Until it
//! returns, the net it ran in, every net around it and every net inside
//! them launch nothing; reads and puts work. A reset, which builds a new
//! net, does not lift that. Its return is logged as `FunctionReturned` at
//! the net's next call that changes it. It reads a net it was handed as it
//! was handed it, since nothing reaches into that net or takes it away
//! until the function returns, and a net it built is its own.
//!
//! A function that runs out of its limit here waits at a gate until the test
//! opens it, so that it runs on for as long as the test needs.

use std::sync::mpsc;
use std::time::{Duration, SystemTime};

use petritype::control::{Control, Value};
use petritype::drivers::{self, DriverError, Limits, Mode};
use petritype::{
    Abandoned, Clock, Event, FailureKind, FunctionStillRunning, Launch, Lent, ManualTime, Net,
    NetBuilder, NetError, Outcome, PassOn, PathStep, PlaceRef, PressError, Reach, TakeArc, Timing,
    TransitionId,
};

use crate::support;
use support::Waiting;
use support::gate::{Gate, PATIENCE, Returns};

const SHORT: Duration = Duration::from_millis(30);

struct Shop {
    net: Net,
    slow: TransitionId,
    other: TransitionId,
    slow_in: PlaceRef<u32>,
    other_in: PlaceRef<u32>,
}

/// `Slow`, which runs out of its limit, held at the gate handed back with the
/// shop until the test opens it, and `Other`, which is quick, each with a
/// token, and a control `other` that fires `Other`.
fn shop() -> (Shop, Gate) {
    let gate = Gate::new();
    let held = gate.clone();
    let mut b = NetBuilder::new();
    let slow_in = b.place::<u32>("SlowIn");
    let other_in = b.place::<u32>("OtherIn");
    let out = b.place::<u32>("Out");
    b.port(other_in);
    b.seed(slow_in, [1]);
    b.seed(other_in, [2]);
    let slow = b
        .transition(
            "Slow",
            (TakeArc::new(slow_in).named("in"),),
            (out.named("out").passing_on("in"),),
            move |n: Lent<u32>| {
                held.pass();
                (n.pass_on(),)
            },
        )
        .real_time_limit(SHORT)
        .id();
    let other = b
        .transition(
            "Other",
            (TakeArc::new(other_in).named("in"),),
            (out.named("out").passing_on("in"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .id();
    b.control(Control::fire("other", "Other", other));
    let shop = Shop {
        net: b.build().unwrap(),
        slow,
        other,
        slow_in,
        other_in,
    };
    (shop, gate)
}

/// Waits for the abandoned function to return, heard through `returns`,
/// and has the net notice it.
fn until_returned(net: &mut Net, returns: &Returns) {
    returns.next();
    net.catch_up().unwrap();
    assert!(net.abandoned().is_empty(), "the function has returned");
}

/// Whether `refused` names a firing of `transition`, `Slow`.
fn names(refused: &FunctionStillRunning, transition: TransitionId) -> bool {
    refused.transition == transition && refused.name == "Slow"
}

#[test]
fn while_an_abandoned_function_runs_the_net_launches_nothing() {
    let (mut s, gate) = shop();
    s.net.record_events(true);
    let returns = Returns::of(&mut s.net);
    assert!(s.net.fire_and_wait(s.slow).is_err(), "out of time");
    let firing = s.net.abandoned()[0].firing;
    let listed: Vec<(_, _)> = s
        .net
        .abandoned()
        .iter()
        .map(
            |Abandoned {
                 firing, transition, ..
             }| (*firing, *transition),
        )
        .collect();
    assert_eq!(listed, [(firing, s.slow)]);
    assert!(names(&s.net.function_still_running().unwrap(), s.slow));

    let refused = |error: NetError| match error {
        NetError::FunctionStillRunning(refused) => names(&refused, s.slow),
        _ => false,
    };
    assert!(refused(s.net.fire(s.other).unwrap_err()));
    assert!(refused(s.net.fire_with(s.other, Launch::WAIT).unwrap_err()));
    assert!(refused(s.net.fire(None).unwrap_err()));
    assert!(refused(s.net.step().unwrap_err()));
    assert!(matches!(
        s.net.press("other", Value::None),
        Err(PressError::Fire(NetError::FunctionStillRunning(_)))
    ));
    for mode in [Mode::Sequential, Mode::Concurrent] {
        assert!(matches!(
            drivers::run(&mut s.net, mode, Limits::default()),
            Err(DriverError::FunctionStillRunning { .. })
        ));
    }
    assert_eq!(s.net.counts().launched, 1, "nothing more launched");

    // Reads and puts work.
    assert_eq!(s.net.count(s.slow_in.id()), 1, "Slow's token is back");
    s.net.put(s.other_in, 3);
    assert_eq!(s.net.count(s.other_in.id()), 2);

    s.net.drain_events().for_each(drop);
    gate.open();
    until_returned(&mut s.net, &returns);
    let returned: Vec<Event> = s
        .net
        .drain_events()
        .filter(|event| matches!(event, Event::FunctionReturned { .. }))
        .collect();
    assert_eq!(
        returned,
        [Event::FunctionReturned {
            firing,
            transition: s.slow,
            net: s.net.id(),
            error: None,
        }]
    );
    assert!(s.net.function_still_running().is_none());
    s.net.fire_and_wait(s.other).expect("launches again");
}

/// A function abandoned on a worker of a concurrent run is found returned
/// once it returns, as one on a thread of its own is, and its token is
/// free again.
#[test]
fn a_function_abandoned_on_a_run_s_worker_is_found_returned() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut b = NetBuilder::new();
    let slow_in = b.place::<u32>("SlowIn");
    let out = b.place::<u32>("Out");
    b.seed(slow_in, [1]);
    let slow = b
        .transition(
            "Slow",
            (TakeArc::new(slow_in).named("in"),),
            (out.named("out").passing_on("in"),),
            move |n: Lent<u32>| {
                held.pass();
                (n.pass_on(),)
            },
        )
        .real_time_limit(SHORT)
        .id();
    let mut net = b.build().unwrap();
    let returns = Returns::of(&mut net);
    let ran = drivers::run(&mut net, Mode::Concurrent, Limits::default());
    assert!(ran.is_err(), "Slow ran out of time: {ran:?}");
    assert!(names(&net.function_still_running().unwrap(), slow));
    assert_eq!(
        net.transition_status(slow).unwrap().enabling_degree,
        0,
        "its token is in use"
    );

    gate.open();
    until_returned(&mut net, &returns);
    assert!(net.function_still_running().is_none());
    assert_eq!(
        net.transition_status(slow).unwrap().enabling_degree,
        1,
        "its token is free"
    );
}

/// A token put back after a time-out is in use until the abandoned function
/// that was handed it returns: `Slow` is enabled at degree 0, waiting for a
/// free token, and has degree 1 once the function has returned.
#[test]
fn a_token_put_back_after_a_time_out_is_not_free_until_its_function_returns() {
    let (mut s, gate) = shop();
    let returns = Returns::of(&mut s.net);
    assert!(s.net.fire_and_wait(s.slow).is_err(), "out of time");
    assert_eq!(s.net.count(s.slow_in.id()), 1, "its token is back");
    let status = s.net.transition_status(s.slow).unwrap();
    assert!(status.enabled);
    assert_eq!(status.enabling_degree, 0);
    assert!(status.waiting_for_free_token);

    gate.open();
    until_returned(&mut s.net, &returns);
    let status = s.net.transition_status(s.slow).unwrap();
    assert_eq!(status.enabling_degree, 1);
    assert!(!status.waiting_for_free_token);
}

/// The refusal covers the whole tree: a function abandoned in a net inside
/// the net keeps the net around it from launching, and one abandoned in
/// the net keeps a net inside it, lent by a scope, from launching.
#[test]
fn the_refusal_covers_the_net_and_every_net_inside_it() {
    let (inner, inner_gate) = shop();
    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(desk, [inner.net]);
    b.seed(inbox, [1]);
    let outer = b
        .transition(
            "Outer",
            (TakeArc::new(inbox).named("in"),),
            (out.named("out").passing_on("in"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .id();
    let mut net = b.build().unwrap();
    let returns = Returns::of(&mut net);

    // The net inside has the turn: its `Slow` fires, and runs out of time.
    net.had_its_turn();
    let firing = net.fire_with(None, Launch::WAIT).unwrap();
    let firing = firing.expect("the inner Slow");
    let failed = firing
        .outcome()
        .and_then(petritype::Outcome::failure)
        .expect("ended, out of time");
    assert_eq!(failed.transition, inner.slow);
    let (token, _) = net.tokens(desk.id()).next().unwrap();
    assert!(net.abandoned().is_empty(), "the outer net's own are none");
    let refused = net.fire(outer).unwrap_err();
    let NetError::FunctionStillRunning(refused) = refused else {
        panic!("{refused}");
    };
    assert!(names(&refused, inner.slow) && !refused.around);
    assert_eq!(
        refused.path,
        [PathStep::Token {
            place: desk.id(),
            token,
            net: String::new()
        }]
    );
    inner_gate.open();
    net.nested_scope(desk.id(), token, |nets| {
        until_returned(nets[0].1, &returns);
    })
    .unwrap();
    net.fire_and_wait(outer).expect("launches again");

    // The other way: the outer net's own abandoned function keeps a net
    // inside it, lent by a scope, from launching.
    let (s, _) = shop();
    let gate = Gate::new();
    let held = gate.clone();
    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    let slow_in = b.place::<u32>("SlowIn");
    b.seed(desk, [s.net]);
    b.seed(slow_in, [1]);
    let slow = b
        .transition(
            "Slow",
            (TakeArc::new(slow_in).named("in"),),
            (slow_in.named("back").passing_on("in"),),
            move |n: Lent<u32>| {
                held.pass();
                (n.pass_on(),)
            },
        )
        .real_time_limit(SHORT)
        .id();
    let mut net = b.build().unwrap();
    let returns = Returns::of(&mut net);
    assert!(net.fire_and_wait(slow).is_err());
    let (token, _) = net.tokens(desk.id()).next().unwrap();
    let inside = net
        .nested_scope(desk.id(), token, |nets| nets[0].1.fire_and_wait(s.other))
        .unwrap()
        .unwrap_err();
    assert!(matches!(inside, NetError::FunctionStillRunning(ref refused) if refused.around));
    gate.open();
    until_returned(&mut net, &returns);
    net.nested_scope(desk.id(), token, |nets| nets[0].1.fire_and_wait(s.other))
        .unwrap()
        .expect("launches again");
}

/// A function abandoned in one subnet, refused a launch in its sibling, is
/// said to be outside the net asked and the nets inside it, as the Python
/// library says: it is in no net around the sibling, nor in one it
/// replaced. So too, asked of a subnet, the function of the net around.
#[test]
fn a_function_outside_the_net_asked_is_said_to_be_outside_it_and_its_nets() {
    let why = "has not returned, and neither its net, the nets around it nor the nets inside \
               them launch anything until it returns: it was abandoned when its firing was \
               cancelled";
    for (abandoned, name) in [("First", "Work"), ("the net around", "Own")] {
        let gate = Gate::new();
        let room = |held: Option<Gate>| {
            let mut b = NetBuilder::new();
            let jobs = b.place::<u32>("Jobs");
            b.seed(jobs, [1]);
            let work = b
                .transition(
                    "Work",
                    (TakeArc::new(jobs).named("job"),),
                    (),
                    move |_: Lent<u32>| {
                        if let Some(held) = &held {
                            held.pass();
                        }
                    },
                )
                .id();
            (b.build().unwrap(), work)
        };
        let (working, work) = room(Some(gate.clone()));
        let (idle, other) = room(None);
        let mut b = NetBuilder::new();
        let first = b.subnet_place("First", working);
        let second = b.subnet_place("Second", idle);
        let jobs = b.place::<u32>("Jobs");
        b.seed(jobs, [1]);
        let held = gate.clone();
        let own = b
            .transition(
                "Own",
                (TakeArc::new(jobs).named("job"),),
                (),
                move |_: Lent<u32>| held.pass(),
            )
            .id();
        let mut net = b.build().unwrap();
        let returns = Returns::of(&mut net);
        if name == "Work" {
            net.subnet_scope(first.id(), |room| room.fire(work).unwrap().expect("named"))
                .unwrap();
        } else {
            net.fire(own).unwrap().expect("named");
        }
        gate.arrivals(1);
        net.cancel_in_flight();
        let refused = net
            .subnet_scope(second.id(), |room| room.fire(other))
            .unwrap()
            .unwrap_err();
        let NetError::FunctionStillRunning(refused) = refused else {
            panic!("{abandoned}: refused for the function: {refused}")
        };
        assert!(
            refused.around && refused.path.is_empty() && refused.also.is_empty(),
            "{abandoned}: {refused:?}"
        );
        assert_eq!(
            refused.to_string(),
            format!(
                "the function of firing 1 of transition \"{name}\" (outside this net and the \
                 nets inside it) {why}"
            ),
            "{abandoned}"
        );
        gate.open();
        until_returned(&mut net, &returns);
    }
}

/// A tower whose `Tower` holds a keeper's net, whose `Rooms` holds a room
/// whose `Watch` takes the lamp, its function waiting at the gate handed
/// back: launched in the room and cancelled there, so that it runs on,
/// abandoned. With the tower, the tokens of `Tower` and of `Rooms`.
fn tower_with_a_function_abandoned_in_a_room() -> (Net, Gate, PlaceRef<Net>, PlaceRef<Net>) {
    let gate = Gate::new();
    let held = gate.clone();
    let mut room = NetBuilder::new();
    let lamp = room.place::<u32>("Lamp");
    room.seed(lamp, [1]);
    room.transition(
        "Watch",
        (TakeArc::new(lamp).named("lamp"),),
        (),
        move |_: Lent<u32>| held.pass(),
    );
    let mut keeper = NetBuilder::new();
    let rooms = keeper.place_nested::<Net>("Rooms");
    keeper.seed(rooms, [room.build().unwrap()]);
    let mut b = NetBuilder::new();
    let tower = b.place_nested::<Net>("Tower");
    b.seed(tower, [keeper.build().unwrap()]);
    let mut net = b.build().unwrap();
    in_room(&mut net, tower, rooms, |room| {
        let watch = room.transition_named("Watch").expect("Watch");
        room.fire(watch).unwrap().expect("named");
        // Cancelled once its function has come to the gate, so that it
        // runs on.
        gate.arrivals(1);
        room.cancel_in_flight();
        assert_eq!(room.abandoned().len(), 1, "its function runs on");
    });
    (net, gate, tower, rooms)
}

/// `f` with the keeper's net of `tower`, lent by a scope.
fn in_keeper<R>(net: &mut Net, tower: PlaceRef<Net>, f: impl FnOnce(&mut Net) -> R) -> R {
    let (token, _) = net.tokens(tower.id()).next().expect("a keeper");
    net.nested_scope(tower.id(), token, |nets| f(&mut *nets[0].1))
        .expect("the keeper's net")
}

/// `f` with the room's net, lent by a scope of the keeper's.
fn in_room<R>(
    net: &mut Net,
    tower: PlaceRef<Net>,
    rooms: PlaceRef<Net>,
    f: impl FnOnce(&mut Net) -> R,
) -> R {
    in_keeper(net, tower, |keeper| {
        let (token, _) = keeper.tokens(rooms.id()).next().expect("a room");
        keeper
            .nested_scope(rooms.id(), token, |nets| f(&mut *nets[0].1))
            .expect("the room's net")
    })
}

/// A net lent by a scope is refused a launch, and counts a function in
/// flight, for a function abandoned inside it as for one of its own:
/// named from it with the way down to it, or as its own, and counted once,
/// where the scope's list of the functions around it had it too.
#[test]
fn a_function_abandoned_inside_a_lent_net_is_named_from_it_as_inside() {
    let (mut net, gate, tower, rooms) = tower_with_a_function_abandoned_in_a_room();
    let returns = Returns::of(&mut net);
    let (room, room_token) = in_keeper(&mut net, tower, |keeper| {
        let (token, _) = keeper.tokens(rooms.id()).next().expect("a room");
        let room = keeper
            .nested_scope(rooms.id(), token, |nets| nets[0].1.id())
            .expect("the room's net");
        (room, token)
    });

    // From the keeper's net, the function is in the room, a net inside it.
    let refused =
        in_keeper(&mut net, tower, |keeper| keeper.function_still_running()).expect("refused");
    assert!(!refused.around, "{refused}");
    assert_eq!(
        refused.path,
        [PathStep::Token {
            place: rooms.id(),
            token: room_token,
            net: String::new()
        }]
    );
    assert_eq!(
        refused.to_string(),
        format!(
            "the function of firing 1 of transition \"Watch\" in \
             net \"{room:?}\", which token {room_token} at place \"Rooms\" carries, has not returned, and neither its net, the nets around it nor the nets inside them launch anything until it returns: it was abandoned when its firing was cancelled"
        )
    );
    let ended =
        in_keeper(&mut net, tower, |keeper| keeper.function_ending_runs()).expect("a run ends");
    assert!(
        ended.also.is_empty() && !ended.around && ended.path == refused.path,
        "{ended}"
    );
    let counted = in_keeper(&mut net, tower, |keeper| {
        keeper.in_flight_summary().abandoned
    });
    assert_eq!(counted, 1, "counted once");

    // From the room's net, lent by the keeper's scope, it is the room's own.
    let refused =
        in_room(&mut net, tower, rooms, |room| room.function_still_running()).expect("refused");
    assert!(!refused.around && refused.path.is_empty(), "{refused}");
    assert_eq!(
        in_room(&mut net, tower, rooms, |room| room
            .in_flight_summary()
            .abandoned),
        1,
        "counted once"
    );

    gate.open();
    in_room(&mut net, tower, rooms, |room| {
        until_returned(room, &returns)
    });
}

/// A net that replaces another, as a runner's reset does, keeps the
/// refusal until the function returns, lists it as its own, and logs its
/// return.
#[test]
fn a_rebuilt_net_keeps_the_refusal_until_the_function_returns() {
    let (mut before, gate) = shop();
    // Heard through the net that launched it, which the function keeps.
    let returns = Returns::of(&mut before.net);
    assert!(before.net.fire_and_wait(before.slow).is_err());
    let firing = before.net.abandoned()[0].firing;
    let (old, slow) = (before.net.id(), before.slow);

    let (mut after, _) = shop();
    after.net.record_events(true);
    after.net.continue_firing_ids(&before.net);
    after.net.continue_abandoned(&before.net);
    drop(before);
    let carried = after.net.abandoned()[0];
    assert_eq!(
        (carried.firing, carried.transition, carried.net),
        (firing, slow, old),
        "listed as the firing of the net it ran in"
    );
    assert!(matches!(
        after.net.fire(None),
        Err(NetError::FunctionStillRunning(_))
    ));
    gate.open();
    until_returned(&mut after.net, &returns);
    assert!(after.net.drain_events().any(|event| event
        == Event::FunctionReturned {
            firing,
            transition: slow,
            net: old,
            error: None,
        }));
    after
        .net
        .fire_and_wait(after.other)
        .expect("launches again");
}

/// The garage a transition function writes into, through its port `Bay`.
fn garage() -> Net {
    let mut b = NetBuilder::new();
    let bay = b.place::<String>("Bay");
    b.port(bay);
    b.build().unwrap()
}

/// A transition function that runs out of its limit and then writes into the
/// net it took is refused, as its result is.
#[test]
fn a_write_by_an_abandoned_transition_function_is_refused() {
    let (told, heard) = mpsc::channel();
    let gate = Gate::new();
    let held = gate.clone();
    let mut b = NetBuilder::new();
    let garages = b.place_nested::<Net>("Garages");
    b.seed(garages, [garage()]);
    let park = b
        .transition(
            "Park",
            (TakeArc::new(garages).reaching(["Bay"]).named("garage"),),
            (garages.named("back").passing_on("garage"),),
            move |garage: Lent<Net>| -> (PassOn<Net>,) {
                let bay = garage.place_ref::<String>("Bay").unwrap();
                held.pass();
                told.send(garage.net().put(bay, "car".to_owned())).unwrap();
                (garage.pass_on(),)
            },
        )
        .real_time_limit(SHORT)
        .id();
    let mut net = b.build().unwrap();
    let returns = Returns::of(&mut net);
    let failed = net.fire_and_wait(park).unwrap_err();
    assert!(matches!(failed, NetError::FiringFailed(_)));
    let firing = net.abandoned()[0].firing;
    gate.open();
    let refused = heard.recv_timeout(PATIENCE).unwrap();
    assert!(
        matches!(
            refused,
            Err(NetError::FiringAbandoned { firing: refused, transition, kind: FailureKind::TimedOut, .. })
                if refused == firing && transition == park
        ),
        "{refused:?}"
    );
    until_returned(&mut net, &returns);
    let (token, _) = net.tokens(garages.id()).next().unwrap();
    let inside = net.nested(garages.id(), token).unwrap()[0].1;
    assert_eq!(
        inside.count(inside.place_named("Bay").unwrap()),
        0,
        "nothing landed"
    );
}

/// A write by an abandoned transition function says why its firing was
/// abandoned, as the firing's failure does, and names the write, the place
/// and the net written to, and the firing and its transition: past its
/// real-time limit, past its deadline, or cancelled. Past either limit
/// before any call has noticed, on a clock that stands still or one that
/// moves, the write is refused at once, and the firing then fails by that
/// limit alone: the refusal follows from what ends the firing, and is not
/// told.
#[test]
fn a_write_by_an_abandoned_transition_function_says_why_it_was_abandoned() {
    for (how, kind, why) in [
        (
            "limit",
            FailureKind::TimedOut,
            "ran out of time and was abandoned",
        ),
        (
            "deadline",
            FailureKind::DeadlinePassed,
            "passed its deadline and was abandoned",
        ),
        (
            "cancel",
            FailureKind::Cancelled,
            "was cancelled and abandoned",
        ),
        (
            "unnoticed",
            FailureKind::TimedOut,
            "ran out of time and was abandoned",
        ),
        (
            "unnoticed deadline",
            FailureKind::DeadlinePassed,
            "passed its deadline and was abandoned",
        ),
    ] {
        let unnoticed = how.starts_with("unnoticed");
        let start = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        let hand = ManualTime::new(start);
        let (told, heard) = mpsc::channel();
        let gate = Gate::new();
        let held = gate.clone();
        let mut b = NetBuilder::new();
        // For a deadline that passes unnoticed, a clock that moves with real
        // time, and a real-time limit past the deadline.
        let (clock, limit) = if how == "unnoticed deadline" {
            (
                Clock::simulated(start).rate(1.0).source(hand.clone()),
                Duration::from_secs(300),
            )
        } else {
            (
                Clock::simulated(start).source(hand.clone()),
                Duration::from_secs(5),
            )
        };
        b.clock(clock);
        let garages = b.place_nested::<Net>("Garages");
        b.seed(garages, [garage()]);
        let park = b
            .transition(
                "Park",
                (TakeArc::new(garages).reaching(["Bay"]).named("garage"),),
                (garages.named("back").passing_on("garage"),),
                move |garage: Lent<Net>| -> (PassOn<Net>,) {
                    let bay = garage.place_ref::<String>("Bay").unwrap();
                    held.pass();
                    told.send(garage.net().put(bay, "car".to_owned())).unwrap();
                    (garage.pass_on(),)
                },
            )
            .real_time_limit(limit)
            .net_time_deadline(Timing::after(Duration::from_secs(60)))
            .id();
        let mut net = b.build().unwrap();
        net.record_events(true);
        let (token, _) = net.tokens(garages.id()).next().unwrap();
        let inside = net.nested(garages.id(), token).unwrap()[0].1;
        let (garage_id, bay) = (inside.id(), inside.place_named("Bay").unwrap());
        let returns = Returns::of(&mut net);
        let firing = net.fire(park).unwrap().expect("named");
        gate.arrivals(1);
        match how {
            "limit" | "unnoticed" => hand.move_on(Duration::from_secs(5)),
            "deadline" => drop(net.advance().unwrap()),
            "unnoticed deadline" => hand.move_on(Duration::from_secs(60)),
            _ => {}
        }
        if !unnoticed {
            let ended = if how == "cancel" {
                net.cancel_in_flight()
            } else {
                net.catch_up().unwrap()
            };
            assert_eq!(ended, std::slice::from_ref(&firing), "{how}");
        }
        if how == "cancel" {
            // Its limit passing once it was cancelled changes nothing.
            hand.move_on(Duration::from_secs(5));
        }
        gate.open();
        let refused = heard.recv_timeout(PATIENCE).unwrap().unwrap_err();
        assert!(
            matches!(
                &refused,
                NetError::FiringAbandoned { firing: refused, transition, name, kind: told, act, place, place_name, net, net_name }
                    if *refused == firing.id() && *transition == park && &**name == "Park"
                        && *told == kind && *act == "put a token into" && *place == bay
                        && &**place_name == "Bay" && *net == garage_id
                        && **net_name == format!("{garage_id:?}")
            ),
            "{how}: {refused:?}"
        );
        assert_eq!(
            refused.to_string(),
            format!(
                "cannot put a token into \"Bay\" of net \"{garage_id:?}\" from a transition \
                 function: firing {} of transition \"Park\" {why}, and a write by its transition \
                 function is refused, since what it writes was to land with its firing, which will \
                 not land",
                firing.id()
            ),
            "{how}"
        );
        if unnoticed {
            assert!(firing.outcome().is_none(), "{how}: no call has looked yet");
        }
        returns.next();
        net.catch_up().unwrap();
        let failed = firing.outcome().and_then(Outcome::failure).expect("failed");
        assert_eq!(
            failed.kind, kind,
            "{how}: the firing failed as its write says"
        );
        if unnoticed {
            assert!(failed.later.is_none(), "{how}: the refusal is not told");
            assert_eq!(
                failed.error_text(),
                failed.error.to_string(),
                "{how}: the limit's words alone"
            );
            let ends: Vec<String> = net
                .drain_events()
                .filter_map(|event| match event {
                    Event::Launched { .. } => Some("launched".to_owned()),
                    Event::Failed { error, .. } => Some(error),
                    Event::Nested { .. } => None,
                    other => Some(format!("{other:?}")),
                })
                .collect();
            assert_eq!(ends, ["launched".to_owned(), failed.error_text()], "{how}");
        }
        let inside = net.nested(garages.id(), token).unwrap()[0].1;
        assert_eq!(inside.count(bay), 0, "{how}: nothing landed");
    }
}

/// The room a firing reserved in a net it took is given back as the firing
/// fails, within that call, also when its function is abandoned and runs
/// on: the net stays held by the function until it returns, and the net's
/// own transition that puts there is free again from the failure on.
#[test]
fn an_abandoned_function_gives_back_the_room_it_reserved_in_a_net_as_its_firing_fails() {
    let mut b = NetBuilder::new();
    let seats = b.place::<String>("Seats");
    let spare = b.place::<String>("Spare");
    b.port(seats);
    b.capacity(seats, 2);
    b.seed(seats, ["Cy".to_owned()]);
    b.seed(spare, ["Di".to_owned()]);
    let squeeze = b
        .transition(
            "Squeeze",
            (TakeArc::new(spare).named("rider"),),
            (seats.named("seat").passing_on("rider"),),
            |rider: Lent<String>| (rider.pass_on(),),
        )
        .id();
    let bus = b.build().unwrap();
    let gate = Gate::new();
    let held = gate.clone();
    let mut b = NetBuilder::new();
    let queue = b.place::<String>("Queue");
    let stop = b.place_nested::<Net>("Stop");
    b.exposed();
    b.seed(queue, ["Ada".to_owned()]);
    b.seed(stop, [bus]);
    let board = b
        .transition(
            "Board",
            (
                TakeArc::new(queue).named("rider"),
                TakeArc::new(stop)
                    .reaching([Reach::new("Seats").passing_on("rider")])
                    .named("bus"),
            ),
            (stop.named("bus").passing_on("bus"),),
            move |_: Lent<String>, bus: Lent<Net>| -> Result<(PassOn<Net>,), NetError> {
                held.pass();
                Ok((bus.pass_on(),))
            },
        )
        .real_time_limit(SHORT)
        .id();
    let mut net = b.build().unwrap();
    let returns = Returns::of(&mut net);
    let (token, _) = net.tokens(stop.id()).next().unwrap();
    let bus = |net: &Net| {
        net.nested(stop.id(), token).expect("the bus, back")[0]
            .1
            .id()
    };
    let bus_id = bus(&net);
    let own = |net: &Net| {
        let nets = net.nested(stop.id(), token).expect("the bus, back");
        let bus = nets[0].1;
        (
            bus.holding(seats.id()).coming,
            bus.transition_status(squeeze).unwrap().enabling_degree,
        )
    };

    assert!(net.fire_and_wait(board).is_err(), "out of time");
    assert_eq!(net.abandoned().len(), 1, "its function runs on");
    assert_eq!(
        own(&net),
        (0, 1),
        "the room is back as the firing fails, though the function runs on"
    );
    let holders: Vec<TransitionId> = net
        .net_held_by(bus_id)
        .iter()
        .map(|holder| holder.transition)
        .collect();
    assert_eq!(holders, [board], "held by the function until it returns");

    gate.open();
    until_returned(&mut net, &returns);
    assert!(net.net_held_by(bus_id).is_empty());
    assert_eq!(own(&net), (0, 1), "nothing more changes as it returns");
    assert_eq!(bus(&net), bus_id);
}

/// The cars in the bay of `garage`.
fn cars(garage: &Net) -> Vec<String> {
    let bay = garage.place_named("Bay").expect("a garage has a bay");
    garage
        .tokens(bay)
        .map(|(_, car)| car.downcast_ref::<String>().expect("a car").clone())
        .collect()
}

/// A net a transition function builds for itself, `Parts -(Fit)-> Fitted`:
/// it puts a part in, fires `Fit` and answers how many parts are fitted.
fn fit_a_part_in_a_workshop_of_its_own() -> Result<usize, NetError> {
    let mut b = NetBuilder::new();
    let parts = b.place::<u32>("Parts");
    let fitted = b.place::<u32>("Fitted");
    b.port(parts);
    let fit = b
        .transition(
            "Fit",
            (TakeArc::new(parts).named("part"),),
            (fitted.named("fitted").passing_on("part"),),
            |part: Lent<u32>| (part.pass_on(),),
        )
        .id();
    let mut workshop = b.build().expect("a workshop");
    workshop.try_put(parts, 1)?;
    workshop.fire_and_wait(fit)?;
    Ok(workshop.count(fitted.id()))
}

/// What an abandoned function did once the test let it go on.
struct Went {
    /// The garage it was handed, as it read it when it was called.
    handed: Vec<String>,
    /// As it read it once abandoned, the tree having gone on.
    read: Vec<String>,
    /// What its put into that garage came to.
    wrote: Result<(), NetError>,
    /// What a net it built came to.
    fitted: Result<usize, NetError>,
}

/// An abandoned function reads the net it was handed as it was handed it:
/// the token that carries the net is back in its place, and the program
/// goes on, putting tokens into the net around, but nothing reaches into
/// that net or takes it away until the function returns. Its own write
/// into the net is refused, and a net it built is its own, to change, fire
/// and read. Abandoned by a cancel and by its real-time limit.
#[test]
fn an_abandoned_function_reads_the_net_as_it_was_handed_and_changes_one_it_built() {
    for (how, kind) in [
        ("cancel", FailureKind::Cancelled),
        ("limit", FailureKind::TimedOut),
    ] {
        let start = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        let hand = ManualTime::new(start);
        let (told, heard) = mpsc::channel();
        let gate = Gate::new();
        let held = gate.clone();
        let mut b = NetBuilder::new();
        b.clock(Clock::simulated(start).source(hand.clone()));
        let garages = b.place_nested::<Net>("Garages");
        let notes = b.place::<u32>("Notes");
        b.exposed();
        let mut parked = garage();
        let bay = parked.place_ref::<String>("Bay").unwrap();
        parked.put(bay, "Old car".to_owned());
        b.seed(garages, [parked]);
        let park = b
            .transition(
                "Park",
                (TakeArc::new(garages).reaching(["Bay"]).named("garage"),),
                (garages.named("back").passing_on("garage"),),
                move |garage: Lent<Net>| -> (PassOn<Net>,) {
                    let handed = cars(&garage);
                    held.pass();
                    let went = Went {
                        handed,
                        read: cars(&garage),
                        wrote: garage.net().put(bay, "Its car".to_owned()),
                        fitted: fit_a_part_in_a_workshop_of_its_own(),
                    };
                    told.send(went).unwrap();
                    (garage.pass_on(),)
                },
            )
            .real_time_limit(Duration::from_secs(5))
            .id();
        let mut net = b.build().unwrap();
        let returns = Returns::of(&mut net);
        let firing = net.fire(park).unwrap().expect("named");
        // Abandoned once its function has come to the gate, so that it
        // runs on.
        gate.arrivals(1);
        let ended = if how == "cancel" {
            net.cancel_in_flight()
        } else {
            hand.move_on(Duration::from_secs(5));
            net.catch_up().unwrap()
        };
        assert_eq!(ended, std::slice::from_ref(&firing), "{how}");
        assert_eq!(net.abandoned().len(), 1, "{how}: its function runs on");

        // From outside the tree goes on, as far as the garage.
        let (token, _) = net.tokens(garages.id()).next().expect("the garage, back");
        net.put(notes, 7);
        assert_eq!(net.count(notes.id()), 1, "{how}");
        let park_a_new_car = |net: &mut Net| {
            net.nested_scope(garages.id(), token, |nets| {
                nets[0].1.put(bay, "New car".to_owned());
            })
        };
        let reached = park_a_new_car(&mut net).expect_err("held by the function");
        assert!(
            matches!(&reached, NetError::BeingRead { token: read, .. } if *read == token),
            "{how}: {reached}"
        );
        let taken = net.try_take(garages, 1).expect_err("held by the function");
        assert!(
            matches!(&taken, NetError::BeingRead { token: read, .. } if *read == token),
            "{how}: {taken}"
        );

        gate.open();
        let went = heard.recv_timeout(PATIENCE).unwrap();
        assert_eq!(went.handed, ["Old car"], "{how}");
        assert_eq!(went.read, went.handed, "{how}: as it was handed it");
        assert!(
            matches!(
                &went.wrote,
                Err(NetError::FiringAbandoned { firing: refused, kind: told, .. })
                    if *refused == firing.id() && *told == kind
            ),
            "{how}: {:?}",
            went.wrote
        );
        assert!(
            matches!(went.fitted, Ok(1)),
            "{how}: a net it built is its own: {:?}",
            went.fitted
        );

        // Once it has returned, the garage is the program's to change, and
        // holds nothing of the function's.
        until_returned(&mut net, &returns);
        park_a_new_car(&mut net).expect("free again");
        let garage = net.nested(garages.id(), token).unwrap()[0].1;
        assert_eq!(cars(garage), ["Old car", "New car"], "{how}");
    }
}
