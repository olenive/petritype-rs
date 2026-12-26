//! A program may take the oldest tokens out of a place, `take` and
//! `try_take`, checked whole and refused whole as a removal of each would
//! be. A token whose net has a firing reserved or in flight, at any depth,
//! stays where it is: no take, removal, replacement or set sends it away,
//! by the program or by a command. And a net leaves its tree only with its
//! token: `nested_scope` refuses a closure that puts another net in the
//! place of one it was handed.

use std::panic::{AssertUnwindSafe, catch_unwind};

use petritype::control::Value;
use petritype::{
    Command, CommandError, Event, Firing, Lent, Net, NetBuilder, NetError, PathStep, PlaceRef,
    ReadArc, TakeArc, TokenId, TransitionId,
};

use crate::support;
use support::gate::Gate;

/// The ids of the tokens of `place`, oldest first.
fn ids<T>(net: &Net, place: PlaceRef<T>) -> Vec<TokenId> {
    net.tokens(place.id()).map(|(token, _)| token).collect()
}

/// A net, exposed, whose `Queue` holds `1, 2, 3`.
fn queue() -> (Net, PlaceRef<u32>) {
    let mut b = NetBuilder::new();
    let queue = b.place::<u32>("Queue");
    b.seed(queue, [1, 2, 3]);
    b.exposed();
    (b.build().unwrap(), queue)
}

/// A take hands back the oldest tokens, oldest first, and tells a removal
/// of each, in order; the tokens left keep their ids. A take of none takes
/// and tells nothing.
#[test]
fn a_take_hands_back_the_oldest_tokens_and_tells_a_removal_of_each() {
    let (mut net, queue) = queue();
    let before = ids(&net, queue);
    net.record_events(true);
    assert_eq!(net.take(queue, 2), [1, 2], "the oldest, oldest first");
    let removed = |token| Event::Removed {
        place: queue.id(),
        token,
        firing: None,
    };
    assert_eq!(
        net.drain_events().collect::<Vec<_>>(),
        [removed(before[0]), removed(before[1])]
    );
    assert_eq!(
        ids(&net, queue),
        [before[2]],
        "the newest stays, with its id"
    );
    assert!(net.try_take(queue, 0).unwrap().is_empty());
    assert_eq!(net.drain_events().count(), 0, "nothing taken, nothing told");
}

/// A token a firing took is out of its place, and not taken: a take counts
/// and takes only the tokens the place holds.
#[test]
fn a_token_a_firing_took_is_not_taken() {
    let mut b = NetBuilder::new();
    let queue = b.place::<u32>("Queue");
    let out = b.place::<u32>("Out");
    b.seed(queue, [1, 2, 3]);
    b.exposed();
    let work = b
        .transition(
            "Work",
            (TakeArc::new(queue).named("job"),),
            (out.named("out").passing_on("job"),),
            |job: Lent<u32>| (job.pass_on(),),
        )
        .waits_for_launch()
        .id();
    let mut net = b.build().unwrap();
    net.fire(work).unwrap().expect("reserved, its token taken");
    assert!(matches!(
        net.try_take(queue, 3),
        Err(NetError::TooFewTokens {
            holds: 2,
            count: 3,
            ..
        })
    ));
    assert_eq!(net.take(queue, 1), [2], "the oldest the place holds");
    net.cancel_in_flight();
    assert_eq!(net.take(queue, 2), [1, 3], "1 is back where it was");
}

/// A take is refused whole, the net unchanged, by what refuses a removal of
/// each of its tokens, in the same order, and by one more where the place
/// holds too few: another net's place, then the rule of encapsulated nets,
/// then too few, then a minimum, then a token being read.
#[test]
fn a_take_is_refused_whole_in_the_order_a_removal_is() {
    let (other, foreign) = queue();
    drop(other);
    let mut b = NetBuilder::new();
    let shelf = b.place::<u32>("Shelf");
    let kept = b.place::<u32>("Kept");
    let inside = b.place::<u32>("Inside");
    b.port(shelf);
    b.port(kept);
    b.seed(shelf, [1, 2]);
    b.seed(kept, [3, 4]);
    b.seed(inside, [5]);
    b.minimum(kept, 2);
    let look = b
        .transition(
            "Look",
            (ReadArc::new(shelf).named("shelf"),),
            (),
            |_: &u32| (),
        )
        .waits_for_launch()
        .id();
    let mut net = b.build().unwrap();
    let shelved = ids(&net, shelf);

    assert!(matches!(
        net.try_take(foreign, 1),
        Err(NetError::NoSuchPlace { .. })
    ));
    assert!(
        matches!(
            net.try_take(inside, 9),
            Err(NetError::EncapsulatedNet { .. })
        ),
        "an encapsulated net gives tokens up at its ports alone, before too few"
    );
    let refused = net.try_take(kept, 3).unwrap_err();
    assert!(
        matches!(
            refused,
            NetError::TooFewTokens {
                holds: 2,
                count: 3,
                ..
            }
        ),
        "too few before the minimum: {refused}"
    );
    assert!(
        refused.to_string().contains("\"Kept\"")
            && refused.to_string().ends_with("holds 2 tokens, not 3"),
        "{refused}"
    );
    assert!(matches!(
        net.try_take(kept, 1),
        Err(NetError::BelowMinimum { .. })
    ));
    net.fire(look)
        .unwrap()
        .expect("reserved, reading the oldest");
    let refused = net.try_take(shelf, 2).unwrap_err();
    assert!(
        matches!(refused, NetError::BeingRead { token, .. } if token == shelved[0]),
        "{refused}"
    );
    assert_eq!(
        (
            ids(&net, shelf),
            net.count(kept.id()),
            net.count(inside.id())
        ),
        (shelved, 2, 1),
        "nothing taken"
    );
}

/// The plain form panics with the refusal's message.
#[test]
#[should_panic(expected = "holds 3 tokens, not 4")]
fn take_panics_where_try_take_is_refused() {
    let (mut net, queue) = queue();
    let _ = net.take(queue, 4);
}

/// A take works on a net inside, lent by a scope, at its ports, as a put
/// does: an encapsulated net gives tokens up at its ports alone.
#[test]
fn a_take_reaches_a_net_inside_through_a_scope_at_its_ports() {
    let mut b = NetBuilder::new();
    let door = b.place::<u32>("Door");
    let hall = b.place::<u32>("Hall");
    b.port(door);
    b.seed(door, [1, 2]);
    b.seed(hall, [3]);
    let inner = b.build().unwrap();
    let mut b = NetBuilder::new();
    let dock = b.place_nested::<Net>("Dock");
    b.seed(dock, [inner]);
    b.exposed();
    let mut net = b.build().unwrap();
    let token = ids(&net, dock)[0];

    let (taken, refused) = net
        .nested_scope(dock.id(), token, |nets| {
            (nets[0].1.try_take(door, 1), nets[0].1.try_take(hall, 1))
        })
        .unwrap();
    assert_eq!(taken.unwrap(), [1]);
    assert!(matches!(refused, Err(NetError::EncapsulatedNet { .. })));
}

/// A net, `Worker`, whose `Work` takes from `In`, holding one token, and
/// waits for its launch; its transition function waits at `gate`.
fn worker(gate: &Gate) -> (Net, TransitionId) {
    let held = gate.clone();
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("In");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1]);
    let work = b
        .transition(
            "Work",
            (TakeArc::new(inbox).named("job"),),
            (out.named("out").passing_on("job"),),
            move |job: Lent<u32>| {
                held.pass();
                (job.pass_on(),)
            },
        )
        .waits_for_launch()
        .id();
    (b.build().unwrap(), work)
}

/// Whether `refused` is the refusal of a busy carrier: `Work` reserved, or
/// in flight, down `path`.
fn busy(refused: &NetError, path: &[PathStep], reserved: bool) -> bool {
    matches!(
        refused,
        NetError::InFlight { name, path: found, reserved: was, .. }
            if name == "Work" && found == path && *was == reserved
    )
}

/// A token whose net has a firing reserved or in flight, at any depth,
/// stays where it is: a take, a removal, a replacement and a set of its
/// place's tokens are refused, by the program and by a command alike,
/// naming the firing and the way down to it from the net written to.
/// Once the firing is gone, the token may be taken.
#[test]
fn a_busy_carrier_stays_where_it_is() {
    let gate = Gate::new();
    let (inner, work) = worker(&gate);
    let mut b = NetBuilder::new();
    let seats = b.place_nested::<Net>("Seats");
    b.seed(seats, [inner]);
    b.exposed();
    let middle = b.build().unwrap();
    let mut b = NetBuilder::new();
    let dock = b.place_nested::<Net>("Dock");
    b.seed(dock, [middle]);
    b.exposed();
    let mut net = b.build().unwrap();
    let token = ids(&net, dock)[0];
    let seat = net.nested(dock.id(), token).unwrap()[0]
        .1
        .tokens(seats.id())
        .next()
        .unwrap()
        .0;
    let path = [
        PathStep::Token {
            place: dock.id(),
            token,
            net: String::new(),
        },
        PathStep::Token {
            place: seats.id(),
            token: seat,
            net: String::new(),
        },
    ];
    // Down two tokens, `Work` reserved, then launched, its transition
    // function held.
    let inside = |net: &mut Net, act: &mut dyn FnMut(&mut Net) -> Firing| {
        net.nested_scope(dock.id(), token, |nets| {
            nets[0]
                .1
                .nested_scope(seats.id(), seat, |nets| act(&mut *nets[0].1))
        })
        .unwrap()
        .unwrap()
    };
    inside(&mut net, &mut |worker| {
        worker.fire(work).unwrap().expect("reserved")
    });
    let mut launched = None;
    for (case, reserved) in [("reserved", true), ("in flight", false)] {
        if !reserved {
            launched = Some(inside(&mut net, &mut |worker| {
                worker.launch(work, Value::None).expect("launched")
            }));
        }
        let refusals = [
            net.try_take(dock, 1).map(drop).unwrap_err(),
            net.remove(dock.id(), token).unwrap_err(),
            net.replace(dock, token, NetBuilder::new().build().unwrap())
                .unwrap_err(),
            net.try_set_tokens(dock, Vec::<Net>::new()).unwrap_err(),
        ];
        for refused in &refusals {
            assert!(busy(refused, &path, reserved), "{case}: {refused}");
        }
        let commands = [
            Command::remove(dock, token),
            Command::replace(dock, token, NetBuilder::new().build().unwrap()),
            Command::set_tokens(dock, Vec::<Net>::new()),
        ];
        for command in commands {
            match net.apply(command) {
                Err(CommandError::Net(refused)) => {
                    assert!(busy(&refused, &path, reserved), "{case}: {refused}");
                }
                other => panic!("{case}: refused, not {other:?}"),
            }
        }
        assert_eq!(ids(&net, dock), [token], "{case}: it stays");
    }

    // Landed, the firing is gone and the carrier free to go.
    gate.open();
    let launched = launched.expect("launched");
    inside(&mut net, &mut |worker| {
        assert!(worker.wait(std::slice::from_ref(&launched)).unwrap()[0].landed());
        launched.clone()
    });
    assert_eq!(net.take(dock, 1).len(), 1);
}

/// A net leaves its tree only with its token, taken out: a closure that
/// puts another net in the place of one a scope handed it panics, as one
/// that puts another net in the place of a subnet does.
#[test]
#[should_panic(expected = "put another net in the place of the net")]
fn a_scope_keeps_the_nets_of_its_token() {
    let mut b = NetBuilder::new();
    let dock = b.place_nested::<Net>("Dock");
    b.seed(dock, [NetBuilder::new().build().unwrap()]);
    b.exposed();
    let mut net = b.build().unwrap();
    let token = ids(&net, dock)[0];
    let _ = net.nested_scope(dock.id(), token, |nets| {
        *nets[0].1 = NetBuilder::new().build().expect("another net");
    });
}

/// A closure that panics after putting another net in place panics with
/// the scope's message instead.
#[test]
fn a_scope_that_panics_after_swapping_a_net_says_so() {
    let mut b = NetBuilder::new();
    let dock = b.place_nested::<Net>("Dock");
    b.seed(dock, [NetBuilder::new().build().unwrap()]);
    b.exposed();
    let mut net = b.build().unwrap();
    let token = ids(&net, dock)[0];
    let payload = catch_unwind(AssertUnwindSafe(|| {
        net.nested_scope(dock.id(), token, |nets| {
            *nets[0].1 = NetBuilder::new().build().expect("another net");
            panic!("the closure panics");
        })
    }))
    .unwrap_err();
    let said = payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| {
            payload
                .downcast_ref::<&str>()
                .map(|said| (*said).to_owned())
        })
        .unwrap_or_default();
    assert!(
        said.contains("the closure put another net in the place of the net"),
        "{said}"
    );
}
