//! `Command`, `Net::apply`, and the JSON form of both.
//!
//! A command is the typed input API with the types forgotten, for a sender
//! that holds no `&mut Net`: the far side of a channel from a UI thread, a
//! decoder, or a control's function. So most of what is tested here is
//! sameness: the same marking, the same events and the same firing as the
//! typed method of the same name. The rest is what only the erased route
//! can get wrong (a token of the wrong type, an id or a handle from another
//! net) and the promise that getting it wrong changes nothing and says
//! nothing.

use std::any::Any;
use std::sync::mpsc;
use std::thread;

use petritype::control::Value as Pressing;

use crate::support;
use petritype::drivers::{self, Mode, RunSignal};
use petritype::{
    AskFiring, Command, CommandError, Event, FailureKind, FiringInfo, Launch, Lent, Net,
    NetBuilder, NetError, PlaceId, PlaceRef, TakeArc, TokenId, TransitionId,
};
use support::gate::patiently;
use support::timeless;

/// Reads a place back as plain values, oldest first.
fn values<T: Clone + Send + Sync + 'static>(net: &Net, place: PlaceId) -> Vec<T> {
    net.tokens(place)
        .map(|(_, value)| {
            value
                .downcast_ref::<T>()
                .expect("the place holds this type")
                .clone()
        })
        .collect()
}

fn ids(net: &Net, place: PlaceId) -> Vec<TokenId> {
    net.tokens(place).map(|(id, _)| id).collect()
}

/// `Inbox -> Double -> Out`: one place to put tokens in, a port, and one
/// transition to switch on and off.
fn net_with_a_transition() -> (Net, PlaceRef<u32>, PlaceRef<u32>, TransitionId) {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.port(inbox);
    let double = b
        .transition(
            "Double",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"),),
            |n: Lent<u32>| (*n * 2,),
        )
        .id();
    let net = b.build().expect("a well-formed net");
    (net, inbox, out, double)
}

/// A net with one `u32` place, a port, and nothing else.
fn small_net() -> (Net, PlaceRef<u32>) {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    b.port(inbox);
    let net = b.build().expect("a well-formed net");
    (net, inbox)
}

/// A second net with more places and transitions than the ones above, purely
/// as a source of ids that are out of range there. The inner index of a
/// `PlaceId` is private, so an out-of-range id has to be borrowed from a
/// bigger net rather than made up.
fn bigger_net() -> (Net, PlaceRef<u32>, TransitionId) {
    let mut b = NetBuilder::new();
    let first = b.place::<u32>("First");
    let second = b.place::<u32>("Second");
    let third = b.place::<u32>("Third");
    b.port(third);
    b.transition(
        "One",
        (TakeArc::new(first).named("first"),),
        (second.named("second").passing_on("first"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    let two = b
        .transition(
            "Two",
            (TakeArc::new(second).named("second"),),
            (third.named("third").passing_on("second"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .id();
    let net = b.build().expect("a well-formed net");
    (net, third, two)
}

// ----- the typed constructors ---------------------------------------------

#[test]
fn put_appends_one_token_with_one_added_event() {
    let (mut net, inbox) = small_net();
    net.record_events(true);

    net.apply(Command::put(inbox, 7)).expect("a u32 place");

    assert_eq!(values::<u32>(&net, inbox.id()), [7]);
    assert_eq!(net.state_counter(), 1, "one event, one tick");
    let token = ids(&net, inbox.id())[0];
    assert_eq!(
        net.drain_events().collect::<Vec<_>>(),
        [Event::Added {
            place: inbox.id(),
            token,
            firing: None,
        }],
    );
}

#[test]
fn extend_appends_in_order_with_one_event_per_token() {
    let (mut net, inbox) = small_net();
    net.record_events(true);

    net.apply(Command::extend(inbox, [1, 2, 3]))
        .expect("a u32 place");

    assert_eq!(values::<u32>(&net, inbox.id()), [1, 2, 3]);
    let tokens = ids(&net, inbox.id());
    let events: Vec<Event> = net.drain_events().collect();
    assert_eq!(
        events,
        tokens
            .iter()
            .map(|&token| Event::Added {
                place: inbox.id(),
                token,
                firing: None,
            })
            .collect::<Vec<_>>(),
    );
    assert_eq!(net.state_counter(), 3);
}

#[test]
fn set_tokens_replaces_everything_and_an_empty_batch_clears() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    b.port(inbox);
    b.seed(inbox, [1, 2]);
    let mut net = b.build().expect("a well-formed net");
    net.record_events(true);
    let seeded = ids(&net, inbox.id());

    net.apply(Command::set_tokens(inbox, [9]))
        .expect("a u32 place");

    assert_eq!(values::<u32>(&net, inbox.id()), [9]);
    let fresh = ids(&net, inbox.id())[0];
    assert!(!seeded.contains(&fresh), "new tokens, new ids");
    assert_eq!(
        net.drain_events().collect::<Vec<_>>(),
        [
            Event::Removed {
                place: inbox.id(),
                token: seeded[0],
                firing: None,
            },
            Event::Removed {
                place: inbox.id(),
                token: seeded[1],
                firing: None,
            },
            Event::Added {
                place: inbox.id(),
                token: fresh,
                firing: None,
            },
        ],
    );

    // An empty batch is how a command clears a place.
    net.apply(Command::set_tokens(inbox, Vec::new()))
        .expect("a u32 place");
    assert_eq!(net.count(inbox.id()), 0);
    assert_eq!(
        net.drain_events().collect::<Vec<_>>(),
        [Event::Removed {
            place: inbox.id(),
            token: fresh,
            firing: None,
        }],
    );
}

#[test]
fn remove_takes_one_token_by_id_and_refuses_an_unknown_one() {
    let (mut net, inbox) = small_net();
    net.record_events(true);
    net.apply(Command::extend(inbox, [1, 2]))
        .expect("a u32 place");
    let tokens = ids(&net, inbox.id());
    let _ = net.drain_events();

    net.apply(Command::remove(inbox, tokens[0]))
        .expect("a token that is there");

    assert_eq!(values::<u32>(&net, inbox.id()), [2]);
    assert_eq!(
        net.drain_events().collect::<Vec<_>>(),
        [Event::Removed {
            place: inbox.id(),
            token: tokens[0],
            firing: None,
        }],
    );

    // The retired id is not there any more.
    let counter = net.state_counter();
    let rejected = net.apply(Command::remove(inbox, tokens[0]));
    assert!(matches!(
        rejected,
        Err(CommandError::Net(NetError::NoSuchToken { .. })),
    ));
    assert_eq!(values::<u32>(&net, inbox.id()), [2], "untouched");
    assert_eq!(net.state_counter(), counter, "and silent");
    assert_eq!(net.drain_events().count(), 0);
}

#[test]
fn replace_keeps_the_id_and_refuses_the_wrong_type() {
    let (mut net, inbox) = small_net();
    net.record_events(true);
    net.apply(Command::extend(inbox, [1, 2]))
        .expect("a u32 place");
    let tokens = ids(&net, inbox.id());
    let _ = net.drain_events();

    net.apply(Command::replace(inbox, tokens[0], 42))
        .expect("a token that is there");

    assert_eq!(values::<u32>(&net, inbox.id()), [42, 2]);
    assert_eq!(ids(&net, inbox.id()), tokens, "the same tokens as before");
    assert_eq!(
        net.drain_events().collect::<Vec<_>>(),
        [Event::Mutated {
            place: inbox.id(),
            token: tokens[0],
            firing: None,
        }],
    );

    // Only an erased sender can get this wrong: the typed constructor above
    // would not compile with a `&str`.
    let counter = net.state_counter();
    let value: Box<dyn Any + Send + Sync> = Box::new("nope");
    let rejected = net.apply(Command::Replace {
        place: inbox.id(),
        token: tokens[0],
        value,
        net: None,
    });
    match rejected {
        Err(CommandError::Net(NetError::TypeMismatch {
            place,
            expected,
            found,
            ..
        })) => {
            assert_eq!(place, inbox.id());
            assert_eq!(expected, "u32");
            assert_eq!(found, "<erased>", "a dyn Any knows its TypeId, not a name");
        }
        other => panic!("expected a type mismatch, got {other:?}"),
    }
    assert_eq!(values::<u32>(&net, inbox.id()), [42, 2], "untouched");
    assert_eq!(net.state_counter(), counter, "and silent");
}

#[test]
fn switch_on_and_switch_off_work_the_switch() {
    let (mut net, inbox, _out, double) = net_with_a_transition();
    net.record_events(true);
    net.put(inbox, 21);
    let _ = net.drain_events();

    net.apply(Command::switch_off(double))
        .expect("a transition");
    assert!(!net.is_switched_on(double));
    assert_eq!(
        net.drain_events().collect::<Vec<_>>(),
        [Event::Switched {
            transition: double,
            switched_on: false
        }],
    );

    net.apply(Command::switch_on(double)).expect("a transition");
    assert!(net.is_switched_on(double));
    assert_eq!(
        net.drain_events().collect::<Vec<_>>(),
        [Event::Switched {
            transition: double,
            switched_on: true
        }],
    );

    // An id from a net with more transitions is out of range here.
    let (_bigger, _place, foreign) = bigger_net();
    let counter = net.state_counter();
    assert!(matches!(
        net.apply(Command::switch_on(foreign)),
        Err(CommandError::Net(NetError::UnknownTransition { .. })),
    ));
    assert_eq!(net.state_counter(), counter);
    assert_eq!(net.drain_events().count(), 0);
}

// ----- a firing, a launch and a cancel ------------------------------------

/// `Inbox -> Ship -> Out`, `Ship` waiting for its launch and handing its
/// transition function the launch value, two at a time; `Inbox`, a port,
/// holds 1, 2 and 3.
fn shipping() -> (Net, PlaceRef<u32>, PlaceRef<(u32, String)>, TransitionId) {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<(u32, String)>("Out");
    b.port(inbox);
    b.seed(inbox, [1, 2, 3]);
    let ship = b
        .transition(
            "Ship",
            (TakeArc::new(inbox).named("inbox"), AskFiring),
            (out.named("out"),),
            |n: Lent<u32>, firing: FiringInfo| ((*n, format!("{:?}", firing.launch_value())),),
        )
        .waits_for_launch()
        .auto_concurrency(2)
        .id();
    (b.build().expect("a well-formed net"), inbox, out, ship)
}

/// A `Fire`, a `Launch` and a `Cancel` hand back the firing, as `fire`,
/// `launch` and `cancel` do, a `Launch` with its value and judged against
/// its launch; any other command hands back none.
#[test]
fn fire_launch_and_cancel_hand_back_their_firing() {
    let (mut net, inbox, out, ship) = shipping();
    let first = net
        .apply(Command::fire(ship))
        .expect("Ship can reserve")
        .expect("a fire's firing");
    assert!(first.is_reserved(), "Ship waits for its launch");
    let second = net
        .apply(Command::fire(ship))
        .expect("two at a time")
        .expect("a fire's firing");

    let launched = net
        .apply_with(
            Command::launch(second.id(), Pressing::Text("express".into())),
            Launch::WAIT,
        )
        .expect("reserved")
        .expect("a launch's firing");
    assert_eq!(launched, second, "the firing named");
    assert!(launched.outcome().is_some_and(|outcome| outcome.landed()));
    assert_eq!(
        values::<(u32, String)>(&net, out.id()),
        [(2, "Text(\"express\")".to_owned())]
    );

    let cancelled = net
        .apply(Command::cancel(ship))
        .expect("reserved")
        .expect("a cancel's firing");
    assert_eq!(cancelled, first, "the oldest");
    assert_eq!(
        cancelled
            .outcome()
            .and_then(|o| o.failure())
            .map(|f| f.kind),
        Some(FailureKind::Cancelled)
    );
    assert_eq!(values::<u32>(&net, inbox.id()), [1, 3], "its token back");

    assert!(matches!(
        net.apply(Command::launch(ship, Pressing::None)),
        Err(CommandError::Net(NetError::NotReserved(_)))
    ));
    assert!(matches!(
        net.apply(Command::cancel(ship)),
        Err(CommandError::Net(NetError::NotReserved(_)))
    ));
    assert!(matches!(
        net.apply(Command::launch(ship, Pressing::Number(f64::NAN))),
        Err(CommandError::Net(NetError::LaunchValueNotFinite { .. }))
    ));
    net.apply(Command::switch_off(ship))
        .map(|none| assert!(none.is_none(), "a switch hands back no firing"))
        .expect("a transition");
    assert!(matches!(
        net.apply(Command::fire(ship)),
        Err(CommandError::Net(NetError::NotEnabled { .. }))
    ));
    let (_bigger, _place, foreign) = bigger_net();
    assert!(matches!(
        net.apply(Command::fire(foreign)),
        Err(CommandError::Net(NetError::UnknownTransition { .. }))
    ));
    assert_eq!(
        net.apply(Command::put(inbox, 4)).expect("a u32 place"),
        None,
        "a write hands back no firing"
    );
}

/// A `Fire` is `fire`, down to the events and the firing it hands back.
#[test]
fn a_fire_command_is_a_fire() {
    let (mut typed, _, _, ship) = shipping();
    let (mut applied, _, _, applied_ship) = shipping();
    typed.record_events(true);
    applied.record_events(true);
    let fired = typed.fire(ship).expect("reserved").expect("named");
    let firing = applied
        .apply(Command::fire(applied_ship))
        .expect("reserved")
        .expect("a fire's firing");
    assert_eq!((firing.id(), firing.is_reserved()), (fired.id(), true));
    typed.launch(ship, Pressing::Bool(true)).expect("reserved");
    applied
        .apply(Command::launch(applied_ship, Pressing::Bool(true)))
        .expect("reserved");
    typed.wait(&[fired]).expect("it lands");
    applied.wait(&[firing]).expect("it lands");
    assert_eq!(
        timeless(typed.drain_events()),
        timeless(applied.drain_events())
    );
}

// ----- what only the erased route can get wrong ---------------------------

#[test]
fn a_batch_with_one_bad_token_adds_none_of_them_and_emits_nothing() {
    let (mut net, inbox) = small_net();
    net.record_events(true);
    net.apply(Command::put(inbox, 1)).expect("a u32 place");
    let _ = net.drain_events();
    let counter = net.state_counter();

    // The second of three is a `&str`: what an untyped sender can build and
    // the typed constructors cannot.
    let tokens: Vec<Box<dyn Any + Send + Sync>> =
        vec![Box::new(10_u32), Box::new("two"), Box::new(30_u32)];
    let rejected = net.apply(Command::Extend {
        place: inbox.id(),
        tokens,
        net: None,
    });

    assert!(matches!(
        rejected,
        Err(CommandError::Net(NetError::TypeMismatch { .. })),
    ));
    assert_eq!(
        values::<u32>(&net, inbox.id()),
        [1],
        "not even the token before the bad one",
    );
    assert_eq!(net.state_counter(), counter);
    assert_eq!(net.drain_events().count(), 0);
}

#[test]
fn a_rejected_set_tokens_does_not_clear_the_place_on_its_way_out() {
    let (mut net, inbox) = small_net();
    net.record_events(true);
    net.apply(Command::extend(inbox, [1, 2]))
        .expect("a u32 place");
    let tokens = ids(&net, inbox.id());
    let _ = net.drain_events();
    let counter = net.state_counter();

    let batch: Vec<Box<dyn Any + Send + Sync>> = vec![Box::new(String::from("nope"))];
    let rejected = net.apply(Command::SetTokens {
        place: inbox.id(),
        tokens: batch,
        net: None,
    });

    assert!(matches!(
        rejected,
        Err(CommandError::Net(NetError::TypeMismatch { .. })),
    ));
    assert_eq!(values::<u32>(&net, inbox.id()), [1, 2]);
    assert_eq!(ids(&net, inbox.id()), tokens);
    assert_eq!(net.state_counter(), counter);
    assert_eq!(net.drain_events().count(), 0);
}

#[test]
fn a_place_id_this_net_does_not_have_is_rejected() {
    let (mut net, inbox) = small_net();
    net.record_events(true);
    let (mut bigger, foreign, _transition) = bigger_net();
    let foreign_token = bigger.put(foreign, 1);

    let counter = net.state_counter();
    assert!(matches!(
        net.apply(Command::put(foreign, 7)),
        Err(CommandError::Net(NetError::NoSuchPlace { .. })),
    ));
    assert!(matches!(
        net.apply(Command::remove(foreign, foreign_token)),
        Err(CommandError::Net(NetError::NoSuchPlace { .. })),
    ));
    // Made by hand with no net, the id is out of range here.
    assert!(matches!(
        net.apply(Command::Remove {
            place: foreign.id(),
            token: foreign_token,
            net: None
        }),
        Err(CommandError::Net(NetError::NoSuchPlace { .. })),
    ));

    assert_eq!(net.count(inbox.id()), 0);
    assert_eq!(net.state_counter(), counter);
    assert_eq!(net.drain_events().count(), 0);
}

/// A command made from a handle carries the handle's net, and another net
/// refuses it as `try_put` refuses a foreign handle, though a place of its
/// own has the same index and type: each typed constructor, the window of a
/// subnet's port among them. One made by hand with no net is judged by the
/// index alone, the type check its one guard.
#[test]
fn a_command_made_for_another_net_is_refused_not_landed_by_index() {
    let (mut net_a, inbox_a) = small_net();
    let token_a = net_a.put(inbox_a, 1);
    let (mut net_b, inbox_b) = small_net();
    let token_b = net_b.put(inbox_b, 2);
    net_b.record_events(true);
    let counter = net_b.state_counter();

    for command in [
        Command::put(inbox_a, 7),
        Command::extend(inbox_a, [7, 8]),
        Command::set_tokens(inbox_a, []),
        Command::remove(inbox_a, token_b),
        Command::replace(inbox_a, token_b, 7),
    ] {
        let shown = format!("{command:?}");
        assert!(
            matches!(
                net_b.apply(command),
                Err(CommandError::Net(NetError::NoSuchPlace { place })) if place == inbox_b.id()
            ),
            "{shown}"
        );
    }
    let refused = net_b.apply(Command::put(inbox_a, 7)).unwrap_err();
    assert_eq!(
        refused.to_string(),
        net_b.try_put(inbox_a, 7).unwrap_err().to_string(),
        "as try_put refuses a foreign handle"
    );
    assert_eq!(values::<u32>(&net_b, inbox_b.id()), [2], "untouched");
    assert_eq!(net_b.state_counter(), counter, "and silent");
    assert_eq!(net_b.drain_events().count(), 0);
    net_a
        .apply(Command::replace(inbox_a, token_a, 3))
        .expect("its own net");

    // A window onto a subnet's port is a place of the net around it.
    let mut level = NetBuilder::new();
    let lobby = level.place::<u32>("Lobby");
    level.port(lobby);
    let mut b = NetBuilder::new();
    b.exposed();
    let level = b.subnet_place("Level", level.build().expect("a level"));
    let door = b.port_of::<u32>(level, "Lobby");
    let mut world = b.build().expect("a world");
    world.apply(Command::put(door, 4)).expect("its own window");
    assert!(matches!(
        net_b.apply(Command::put(door, 4)),
        Err(CommandError::Net(NetError::NoSuchPlace { .. }))
    ));

    // By hand, with no net: the index alone, here a place of `u32`.
    let unstamped = |value: Box<dyn Any + Send + Sync>| Command::Extend {
        place: inbox_a.id(),
        tokens: vec![value],
        net: None,
    };
    net_b
        .apply(unstamped(Box::new(7_u32)))
        .expect("place #0 of net B also holds u32");
    assert_eq!(values::<u32>(&net_b, inbox_b.id()), [2, 7]);
    assert!(matches!(
        net_b.apply(unstamped(Box::new("seven"))),
        Err(CommandError::Net(NetError::TypeMismatch { .. })),
    ));
}

// ----- sameness -----------------------------------------------------------

#[test]
fn the_erased_route_and_the_typed_methods_agree() {
    let (mut typed, typed_inbox) = small_net();
    typed.record_events(true);
    let (mut applied, applied_inbox) = small_net();
    applied.record_events(true);

    typed.put(typed_inbox, 1);
    typed.extend(typed_inbox, [2, 3]);
    typed.set_tokens(typed_inbox, [4, 5]);
    let victim = ids(&typed, typed_inbox.id())[0];
    typed.replace(typed_inbox, victim, 6).expect("it is there");
    typed.remove(typed_inbox.id(), victim).expect("it is there");

    applied
        .apply(Command::put(applied_inbox, 1))
        .expect("a u32 place");
    applied
        .apply(Command::extend(applied_inbox, [2, 3]))
        .expect("a u32 place");
    applied
        .apply(Command::set_tokens(applied_inbox, [4, 5]))
        .expect("a u32 place");
    let same_victim = ids(&applied, applied_inbox.id())[0];
    assert_eq!(same_victim, victim, "ids are minted in the same order");
    applied
        .apply(Command::replace(applied_inbox, same_victim, 6))
        .expect("it is there");
    applied
        .apply(Command::remove(applied_inbox, same_victim))
        .expect("it is there");

    assert_eq!(
        values::<u32>(&typed, typed_inbox.id()),
        values::<u32>(&applied, applied_inbox.id()),
    );
    assert_eq!(
        ids(&typed, typed_inbox.id()),
        ids(&applied, applied_inbox.id()),
    );
    assert_eq!(typed.state_counter(), applied.state_counter());
    assert_eq!(
        typed.drain_events().collect::<Vec<_>>(),
        applied.drain_events().collect::<Vec<_>>(),
    );
}

#[test]
fn a_command_crosses_a_thread_and_debugs_without_its_contents() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Command>();

    let (mut net, inbox, _out, double) = net_with_a_transition();
    let token = net.put(inbox, 1);
    let made_for = format!("Some({:?})", inbox.net());

    assert_eq!(
        format!("{:?}", Command::extend(inbox, [1, 2, 3])),
        format!("Extend {{ place: PlaceId(0), tokens: 3, net: {made_for} }}"),
    );
    assert_eq!(
        format!("{:?}", Command::put(inbox, 7)),
        format!("Extend {{ place: PlaceId(0), tokens: 1, net: {made_for} }}"),
        "a put is an extend of one",
    );
    assert_eq!(
        format!("{:?}", Command::set_tokens(inbox, Vec::new())),
        format!("SetTokens {{ place: PlaceId(0), tokens: 0, net: {made_for} }}"),
    );
    assert_eq!(
        format!("{:?}", Command::remove(inbox, token)),
        format!("Remove {{ place: PlaceId(0), token: {token:?}, net: {made_for} }}"),
    );
    assert_eq!(
        format!("{:?}", Command::replace(inbox, token, 99_u32)),
        format!("Replace {{ place: PlaceId(0), token: {token:?}, net: {made_for}, .. }}"),
        "the new value is erased, so it is not printed",
    );
    assert_eq!(
        format!("{:?}", Command::switch_off(double)),
        "SwitchOff { transition: TransitionId(0) }",
    );
    assert_eq!(
        format!("{:?}", Command::fire(double)),
        "Fire { transition: TransitionId(0) }",
    );
    assert_eq!(
        format!("{:?}", Command::launch(double, Pressing::Number(2.0))),
        "Launch { reserved: Oldest(TransitionId(0)), value: Number(2.0) }",
    );
    assert_eq!(
        format!("{:?}", Command::cancel(petritype::FiringId::new(3))),
        "Cancel { reserved: Firing(FiringId(3)) }",
    );

    // And it really does travel.
    let sent = thread::spawn(move || Command::put(inbox, 7))
        .join()
        .expect("no panic");
    assert_eq!(
        format!("{sent:?}"),
        format!("Extend {{ place: PlaceId(0), tokens: 1, net: {made_for} }}"),
    );
}

/// The sender rings the run's bell after each command, which wakes a run
/// that waits.
#[test]
fn a_driver_applies_commands_from_its_each_round_hook() {
    let (mut net, inbox, out, _double) = net_with_a_transition();
    let (sender, receiver) = mpsc::channel::<Command>();
    let bell = RunSignal::new();
    let rings = bell.clone();

    let feeder = thread::spawn(move || {
        for n in [1_u32, 2, 3] {
            sender
                .send(Command::put(inbox, n))
                .expect("the driver holds the receiver");
            rings.wake();
        }
    });

    // Should a wake be lost, the run would wait for good.
    let summary = patiently("the run", &mut net, move |net| {
        drivers::run_indefinitely(net, Mode::Sequential, None, &bell, |net| {
            // DESIGN §9: channels are the caller's concern, and this hook is
            // where a driver drains one.
            for command in receiver.try_iter() {
                net.apply(command).expect("a u32 command for a u32 place");
            }
            if net.count(out.id()) == 3 {
                bell.stop();
            }
        })
    })
    .expect("nothing fails");

    feeder.join().expect("no panic");
    assert_eq!(summary.counts.landed, 3, "one firing per command");
    assert_eq!(values::<u32>(&net, out.id()), [2, 4, 6]);
    assert_eq!(net.count(inbox.id()), 0);
}

/// A command sent to a running net and refused is refused to the program's
/// own `each_round`, which applies it, and to nobody else: no observer is
/// told and the record holds nothing of it, since nothing changed. The run
/// goes on, and takes the next command.
#[test]
fn a_refused_command_of_a_run_is_told_to_the_program_alone() {
    let (mut net, inbox, out, double) = net_with_a_transition();
    net.record_events(true);
    let (told, observed) = mpsc::channel::<Event>();
    net.observe(move |event, _, _| told.send(event.clone()).expect("the test listens"));
    let (sender, receiver) = mpsc::channel::<Command>();
    for command in [
        Command::put(out, 5),
        Command::SetTokens {
            place: inbox.id(),
            tokens: vec![Box::new("not a u32")],
            net: Some(net.id()),
        },
        Command::cancel(double),
        Command::set_param("speed", 3_u32),
        Command::put(inbox, 7),
    ] {
        sender.send(command).expect("held here");
    }
    let bell = RunSignal::new();
    let mut refused = Vec::new();
    let summary = drivers::run_indefinitely(&mut net, Mode::Sequential, None, &bell, |net| {
        for command in receiver.try_iter() {
            refused.extend(net.apply(command).err());
        }
        if net.count(out.id()) == 1 {
            bell.stop();
        }
    })
    .expect("a refusal ends no run");
    assert!(
        matches!(
            refused.as_slice(),
            [
                CommandError::Net(NetError::EncapsulatedNet { .. }),
                CommandError::Net(NetError::TypeMismatch { .. }),
                CommandError::Net(NetError::NotReserved(_)),
                CommandError::Net(NetError::NoSuchParam { .. }),
            ]
        ),
        "{refused:?}"
    );
    assert_eq!(summary.counts.landed, 1);
    assert_eq!(values::<u32>(&net, out.id()), [14]);
    let told: Vec<Event> = observed.try_iter().collect();
    assert!(
        matches!(
            told.as_slice(),
            [
                Event::Added { .. },
                Event::Launched { .. },
                Event::Landed { .. }
            ]
        ),
        "of the last command alone: {told:?}"
    );
    assert_eq!(net.drain_events().collect::<Vec<_>>(), told);
}

// ----- the JSON form ------------------------------------------------------

#[cfg(feature = "serde")]
mod json {
    use super::*;

    use petritype::JsonCommand;
    use petritype::serde_json::{self, Value};

    /// `Counts` is serialisable and a port, `Notes` deliberately is not
    /// serialisable.
    fn json_net() -> (Net, PlaceRef<u32>, PlaceRef<String>, TransitionId) {
        let mut b = NetBuilder::new();
        let counts = b.place::<u32>("Counts");
        let notes = b.place::<String>("Notes");
        let seen = b.place::<u32>("Seen");
        b.serializable(counts);
        b.port(counts);
        let tally = b
            .transition(
                "Tally",
                (TakeArc::new(counts).named("counts"),),
                (seen.named("seen").passing_on("counts"),),
                |n: Lent<u32>| (n.pass_on(),),
            )
            .id();
        let net = b.build().expect("a well-formed net");
        (net, counts, notes, tally)
    }

    /// A `TokenId` with no net to get one from: the only public way to make
    /// one, which is itself part of the JSON form tested here.
    fn token_id(id: u64) -> TokenId {
        serde_json::from_str::<TokenId>(&id.to_string()).expect("a bare number")
    }

    /// A malformed command is refused the same way, to the program that
    /// reads or applies it: one that is no command as it is read, before
    /// any net is asked, and one whose names or values do not fit the net
    /// as it is applied. No observer is told of either.
    #[test]
    fn a_malformed_command_of_a_run_is_told_to_the_program_alone() {
        let (mut net, counts, _, _) = json_net();
        let (told, observed) = mpsc::channel::<Event>();
        net.observe(move |event, _, _| told.send(event.clone()).expect("the test listens"));
        let mut lines = [
            r#"{"command":"explode"}"#,
            r#"{"command":"extend","place":"Nowhere","tokens":[1]}"#,
            r#"{"command":"extend","place":"Counts","tokens":["one"]}"#,
            r#"{"command":"cancel"}"#,
            r#"{"command":"extend","place":"Counts","tokens":[1]}"#,
        ]
        .into_iter();
        let bell = RunSignal::new();
        let (mut unread, mut refused) = (Vec::new(), Vec::new());
        let summary = drivers::run_indefinitely(&mut net, Mode::Sequential, None, &bell, |net| {
            for line in lines.by_ref() {
                match serde_json::from_str::<JsonCommand>(line) {
                    Ok(command) => refused.extend(net.apply_json(command).err()),
                    Err(error) => unread.push(error.to_string()),
                }
            }
            if net.counts().landed == 1 {
                bell.stop();
            }
        })
        .expect("a refusal ends no run");
        assert!(
            matches!(unread.as_slice(), [line] if line.contains("unknown variant `explode`")),
            "{unread:?}"
        );
        assert!(
            matches!(
                refused.as_slice(),
                [
                    CommandError::NoSuchPlaceName { .. },
                    CommandError::Net(NetError::InvalidToken { .. }),
                    CommandError::NotOneReservation { .. },
                ]
            ),
            "{refused:?}"
        );
        assert_eq!((summary.counts.landed, net.count(counts.id())), (1, 0));
        assert_eq!(observed.try_iter().count(), 3, "added, launched, landed");
    }

    #[test]
    fn the_wire_shape_is_a_tagged_object() {
        let extend = JsonCommand::Extend {
            place: String::from("Inbox"),
            tokens: vec![Value::from(1), Value::from(2), Value::from(3)],
        };
        let text = serde_json::to_string(&extend).expect("plain data");
        assert_eq!(
            text,
            r#"{"command":"extend","place":"Inbox","tokens":[1,2,3]}"#,
        );
        assert_eq!(
            serde_json::from_str::<JsonCommand>(&text).expect("it round-trips"),
            extend,
        );

        let switch_off = JsonCommand::SwitchOff {
            transition: String::from("Double"),
        };
        let text = serde_json::to_string(&switch_off).expect("plain data");
        assert_eq!(text, r#"{"command":"switch_off","transition":"Double"}"#);
        assert_eq!(
            serde_json::from_str::<JsonCommand>(&text).expect("it round-trips"),
            switch_off,
        );

        // Multi-word variants are `snake_case`, and a `TokenId` is a bare
        // number rather than a wrapper.
        assert_eq!(
            serde_json::to_string(&JsonCommand::SetTokens {
                place: String::from("Inbox"),
                tokens: Vec::new(),
            })
            .expect("plain data"),
            r#"{"command":"set_tokens","place":"Inbox","tokens":[]}"#,
        );
        assert_eq!(
            serde_json::to_string(&JsonCommand::Replace {
                place: String::from("Inbox"),
                token: token_id(4),
                value: Value::from(9),
            })
            .expect("plain data"),
            r#"{"command":"replace","place":"Inbox","token":4,"value":9}"#,
        );
    }

    #[test]
    fn apply_json_lands_tokens_in_a_serializable_place() {
        let (mut net, counts, _notes, _tally) = json_net();
        net.record_events(true);

        let command: JsonCommand =
            serde_json::from_str(r#"{"command":"extend","place":"Counts","tokens":[1,2,3]}"#)
                .expect("the documented shape");
        net.apply_json(command).expect("Counts is serializable");

        assert_eq!(values::<u32>(&net, counts.id()), [1, 2, 3]);
        let tokens = ids(&net, counts.id());
        assert_eq!(
            net.drain_events().collect::<Vec<_>>(),
            tokens
                .iter()
                .map(|&token| Event::Added {
                    place: counts.id(),
                    token,
                    firing: None,
                })
                .collect::<Vec<_>>(),
        );
        assert_eq!(
            net.json(counts.id(), tokens[2]).expect("serializable"),
            Ok(Value::from(3)),
        );
    }

    #[test]
    fn a_place_that_is_not_serializable_has_no_decoder() {
        let (mut net, _counts, notes, _tally) = json_net();
        net.record_events(true);

        let rejected = Command::from_json(
            &net,
            JsonCommand::Extend {
                place: String::from("Notes"),
                tokens: vec![Value::from("hello")],
            },
        );
        match rejected {
            Err(CommandError::NotSerializable { place, .. }) => assert_eq!(place, notes.id()),
            other => panic!("expected NotSerializable, got {other:?}"),
        }

        // And nothing reached the net.
        assert_eq!(net.count(notes.id()), 0);
        assert_eq!(net.state_counter(), 0);
        assert_eq!(net.drain_events().count(), 0);
    }

    #[test]
    fn unknown_names_are_rejected_before_the_net_is_asked() {
        let (net, _counts, _notes, _tally) = json_net();

        let rejected = Command::from_json(
            &net,
            JsonCommand::Extend {
                place: String::from("Nowhere"),
                tokens: vec![Value::from(1)],
            },
        );
        match rejected {
            Err(CommandError::NoSuchPlaceName { name }) => assert_eq!(name, "Nowhere"),
            other => panic!("expected NoSuchPlaceName, got {other:?}"),
        }

        let rejected = Command::from_json(
            &net,
            JsonCommand::SwitchOff {
                transition: String::from("Nothing"),
            },
        );
        match rejected {
            Err(CommandError::NoSuchTransitionName { name }) => assert_eq!(name, "Nothing"),
            other => panic!("expected NoSuchTransitionName, got {other:?}"),
        }
    }

    #[test]
    fn a_token_that_does_not_parse_is_rejected_and_nothing_is_applied() {
        let (mut net, counts, _notes, _tally) = json_net();
        net.record_events(true);

        let rejected = net.apply_json(JsonCommand::Extend {
            place: String::from("Counts"),
            tokens: vec![Value::from(1), Value::from("seven")],
        });
        match rejected {
            Err(CommandError::Net(NetError::InvalidToken {
                place, expected, ..
            })) => {
                assert_eq!(place, counts.id());
                assert_eq!(expected, "u32");
            }
            other => panic!("expected InvalidToken, got {other:?}"),
        }

        assert_eq!(net.count(counts.id()), 0, "not even the token before it");
        assert_eq!(net.state_counter(), 0);
        assert_eq!(net.drain_events().count(), 0);
    }

    #[test]
    fn to_json_is_the_way_back_out() {
        let (net, counts, notes, tally) = json_net();

        assert_eq!(
            Command::extend(counts, [1, 2])
                .to_json(&net)
                .expect("Counts is serializable"),
            JsonCommand::Extend {
                place: String::from("Counts"),
                tokens: vec![Value::from(1), Value::from(2)],
            },
        );
        assert_eq!(
            Command::switch_off(tally)
                .to_json(&net)
                .expect("a transition"),
            JsonCommand::SwitchOff {
                transition: String::from("Tally"),
            },
        );

        // A place with no encoder cannot be put on a wire either.
        let rejected = Command::put(notes, String::from("hi")).to_json(&net);
        match rejected {
            Err(CommandError::NotSerializable { place, .. }) => assert_eq!(place, notes.id()),
            other => panic!("expected NotSerializable, got {other:?}"),
        }
    }

    /// A token, or a parameter value, whose own `Serialize` refuses.
    #[derive(Debug, Clone)]
    struct Unwritable;

    impl serde::Serialize for Unwritable {
        fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
            Err(serde::ser::Error::custom("an unwritable token"))
        }
    }

    impl<'de> serde::Deserialize<'de> for Unwritable {
        fn deserialize<D: serde::Deserializer<'de>>(_: D) -> Result<Self, D::Error> {
            Ok(Unwritable)
        }
    }

    /// What cannot be written is an error, where its error's text was
    /// written as the token or the value.
    #[test]
    fn to_json_refuses_what_cannot_be_written() {
        let mut b = NetBuilder::new();
        let odd = b.place::<Unwritable>("Odd");
        b.serializable(odd);
        b.param("fraction", 0.5_f64);
        let net = b.build().expect("a well-formed net");

        let refused = Command::put(odd, Unwritable).to_json(&net);
        match refused {
            Err(CommandError::CannotEncodeToken { place, name, .. }) => {
                assert_eq!((place, name.as_str()), (odd.id(), "Odd"));
            }
            other => panic!("expected CannotEncodeToken, got {other:?}"),
        }
        let refused = Command::set_param("fraction", f64::NAN).to_json(&net);
        match refused {
            Err(CommandError::CannotEncodeParam { param, .. }) => assert_eq!(param, "fraction"),
            other => panic!("expected CannotEncodeParam, got {other:?}"),
        }
    }

    /// A command at a window onto a subnet's port is refused: a JSON
    /// command names its place by name, and a port's name alone named
    /// another place of the net around it, or none, when read back.
    #[test]
    fn to_json_refuses_a_window_onto_a_port() {
        let mut level = NetBuilder::new();
        let lobby = level.place::<u32>("Lobby");
        level.serializable(lobby);
        level.port(lobby);
        let level = level.build().expect("a level");
        let mut b = NetBuilder::new();
        let own_lobby = b.place::<u32>("Lobby");
        b.serializable(own_lobby);
        let level_3 = b.subnet_place("Level 3", level);
        let door = b.port_of::<u32>(level_3, "Lobby");
        let net = b.build().expect("a world");

        let refused = Command::put(door, 7).to_json(&net);
        match refused {
            Err(CommandError::PortNotNamed {
                place,
                subnet,
                port,
            }) => {
                assert_eq!(
                    (place, subnet.as_str(), port.as_str()),
                    (door.id(), "Level 3", "Lobby")
                );
            }
            other => panic!("expected PortNotNamed, got {other:?}"),
        }
        assert_eq!(
            Command::put(own_lobby, 7)
                .to_json(&net)
                .expect("its own place"),
            JsonCommand::Extend {
                place: String::from("Lobby"),
                tokens: vec![Value::from(7)],
            },
        );
    }

    #[test]
    fn replace_through_json_keeps_the_id() {
        let (mut net, counts, _notes, _tally) = json_net();
        net.record_events(true);
        net.apply_json(JsonCommand::Extend {
            place: String::from("Counts"),
            tokens: vec![Value::from(1)],
        })
        .expect("Counts is serializable");
        let token = ids(&net, counts.id())[0];
        let _ = net.drain_events();

        net.apply_json(JsonCommand::Replace {
            place: String::from("Counts"),
            token,
            value: Value::from(99),
        })
        .expect("the token is there");

        assert_eq!(ids(&net, counts.id()), [token], "the same token");
        assert_eq!(
            net.drain_events().collect::<Vec<_>>(),
            [Event::Mutated {
                place: counts.id(),
                token,
                firing: None,
            }],
        );
        assert_eq!(
            net.json(counts.id(), token).expect("serializable"),
            Ok(Value::from(99)),
        );
    }

    /// A `fire`, a `launch` and a `cancel` on the wire: a launch or a
    /// cancel names a transition's oldest reservation or a firing, exactly
    /// one, and a launch its value, none when left out.
    #[test]
    fn fire_launch_and_cancel_travel_by_name_or_firing() {
        let shapes = [
            (
                r#"{"command":"fire","transition":"Ship"}"#,
                JsonCommand::Fire {
                    transition: "Ship".into(),
                },
            ),
            (
                r#"{"command":"launch","transition":"Ship","value":2.0}"#,
                JsonCommand::Launch {
                    transition: Some("Ship".into()),
                    firing: None,
                    value: Pressing::Number(2.0),
                },
            ),
            (
                r#"{"command":"launch","firing":7}"#,
                JsonCommand::Launch {
                    transition: None,
                    firing: Some(petritype::FiringId::new(7)),
                    value: Pressing::None,
                },
            ),
            (
                r#"{"command":"cancel","firing":7}"#,
                JsonCommand::Cancel {
                    transition: None,
                    firing: Some(petritype::FiringId::new(7)),
                },
            ),
        ];
        for (text, command) in shapes {
            assert_eq!(serde_json::to_string(&command).unwrap(), text);
            assert_eq!(serde_json::from_str::<JsonCommand>(text).unwrap(), command);
        }
        let read = |text: &str| serde_json::from_str::<JsonCommand>(text);
        assert_eq!(
            read(r#"{"command":"launch","transition":"Ship","value":"fast"}"#).unwrap(),
            JsonCommand::Launch {
                transition: Some("Ship".into()),
                firing: None,
                value: Pressing::Text("fast".into()),
            }
        );
        assert_eq!(
            read(r#"{"command":"launch","firing":1,"value":null}"#).unwrap(),
            read(r#"{"command":"launch","firing":1}"#).unwrap(),
        );
        assert!(read(r#"{"command":"launch","firing":1,"value":[1]}"#).is_err());

        let (mut net, _inbox, _out, ship) = shipping();
        let reserved = net
            .apply_json(read(r#"{"command":"fire","transition":"Ship"}"#).unwrap())
            .expect("Ship reserves")
            .expect("a fire's firing");
        let launched = net
            .apply_json(read(r#"{"command":"launch","transition":"Ship","value":true}"#).unwrap())
            .expect("reserved")
            .expect("a launch's firing");
        assert_eq!(launched, reserved);
        net.wait(&[launched]).expect("it lands");
        let reserved = net.fire(ship).expect("reserves").expect("named");
        let text = format!(r#"{{"command":"cancel","firing":{}}}"#, reserved.id());
        assert_eq!(
            net.apply_json(read(&text).unwrap())
                .expect("reserved")
                .expect("a cancel's firing"),
            reserved
        );

        for (command, name) in [
            (Command::fire(ship), "fire"),
            (Command::launch(ship, Pressing::Bool(false)), "launch"),
            (Command::cancel(reserved.id()), "cancel"),
        ] {
            let json = command.to_json(&net).expect("named");
            assert_eq!(serde_json::to_value(&json).unwrap()["command"], name);
            let back = Command::from_json(&net, json.clone()).expect("it reads back");
            assert_eq!(back.to_json(&net).expect("named"), json);
        }

        for (transition, firing, command) in [
            (Some("Ship"), Some(1), "launch"),
            (None, None, "launch"),
            (Some("Ship"), Some(1), "cancel"),
            (None, None, "cancel"),
        ] {
            let transition = transition.map(str::to_owned);
            let firing = firing.map(petritype::FiringId::new);
            let json = if command == "launch" {
                JsonCommand::Launch {
                    transition,
                    firing,
                    value: Pressing::None,
                }
            } else {
                JsonCommand::Cancel { transition, firing }
            };
            match Command::from_json(&net, json) {
                Err(error @ CommandError::NotOneReservation { .. }) => assert_eq!(
                    error.to_string(),
                    format!("a JSON {command} names a \"transition\" or a \"firing\", exactly one")
                ),
                other => panic!("expected NotOneReservation, got {other:?}"),
            }
        }
        assert!(matches!(
            Command::from_json(
                &net,
                JsonCommand::Launch {
                    transition: Some("Nowhere".into()),
                    firing: None,
                    value: Pressing::None,
                }
            ),
            Err(CommandError::NoSuchTransitionName { .. })
        ));
    }

    /// A command decoded against one net is made for it: another net
    /// refuses it, and does not read it back out either.
    #[test]
    fn a_command_decoded_for_one_net_is_that_net_s() {
        let (one, counts, _notes, _tally) = json_net();
        let (mut other, other_counts, _, _) = json_net();
        let decoded = Command::from_json(
            &one,
            JsonCommand::Extend {
                place: "Counts".into(),
                tokens: vec![Value::from(1)],
            },
        )
        .expect("Counts is serializable");
        assert!(matches!(
            decoded.to_json(&other),
            Err(CommandError::Net(NetError::NoSuchPlace { .. }))
        ));
        assert!(matches!(
            other.apply(decoded),
            Err(CommandError::Net(NetError::NoSuchPlace { .. }))
        ));
        assert_eq!(other.count(other_counts.id()), 0);
        assert_eq!(one.count(counts.id()), 0);
    }

    #[test]
    fn ids_are_bare_numbers_on_a_wire() {
        let (net, counts, notes, tally) = json_net();

        assert_eq!(
            serde_json::to_string(&counts.id()).expect("a newtype over u32"),
            "0",
        );
        assert_eq!(
            serde_json::to_string(&tally).expect("a newtype over u32"),
            "0",
        );
        assert_eq!(
            serde_json::to_string(&token_id(12)).expect("a newtype over u64"),
            "12",
        );
        assert_eq!(
            serde_json::from_str::<PlaceId>("1").expect("a bare number"),
            notes.id(),
        );
        assert_eq!(
            serde_json::from_str::<TransitionId>("0").expect("a bare number"),
            net.transition_named("Tally").expect("it is there"),
        );
    }
}
