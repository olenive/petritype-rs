//! A refusal that speaks of a firing in a net inside the net asked names
//! the way down to it by name, as `CarrierBusy` does: the net the firing is
//! in, the net the way's first step leads to where that is another, and the
//! place the way leaves the net asked by, a token's id with it, a reader's,
//! a failure's, a held subnet's, a thread's and an abandoned function's
//! alike. A net is
//! named by the template that built it, or by its id's `Debug` form. The
//! import's refusal and the hold's are pinned in `import_in_flight.rs` and
//! `fire_and_step.rs`, and a failure's through subnets in `subnet.rs`.

use crate::support;

use petritype::{BuildError, Lent, Net, NetBuilder, NetError, ReadArc, TakeArc};
use support::gate::Gate;

/// A worker: `Todo`, holding 1, and `Work`, which waits for its launch.
fn worker() -> Net {
    let mut b = NetBuilder::new();
    let todo = b.place::<u32>("Todo");
    b.seed(todo, [1]);
    b.transition(
        "Work",
        (TakeArc::new(todo).named("todo"),),
        (),
        |_: Lent<u32>| {},
    )
    .waits_for_launch();
    b.build().unwrap()
}

/// A net given to a place with a firing reserved in a net inside it is
/// refused, the way from the net given named.
#[test]
fn a_net_given_with_a_firing_reserved_inside_names_the_way_to_it() {
    let mut b = NetBuilder::new();
    let seats = b.place_nested::<Net>("Seats");
    b.seed(seats, [worker()]);
    b.exposed();
    let mut bus = b.build().unwrap();
    let (token, _) = bus.tokens(seats.id()).next().unwrap();
    let inner = bus
        .nested_scope(seats.id(), token, |nets| {
            let work = nets[0].1.transition_named("Work").unwrap();
            nets[0].1.fire(work).unwrap().expect("reserved");
            nets[0].1.id()
        })
        .unwrap();

    let mut b = NetBuilder::new();
    let depot = b.place_nested::<Net>("Depot");
    b.seed(depot, [bus]);
    let refused = b.build().expect_err("a firing reserved inside");
    assert!(matches!(
        &refused,
        BuildError::InFlight { place, path, reserved: true, .. } if place == "Depot" && path.len() == 1
    ));
    assert_eq!(
        refused.to_string(),
        format!(
            "place \"Depot\" is given a net that cannot come under this net's clock: transition \
             \"Work\" (TransitionId(0)) is reserved in net \"{inner:?}\", which token {token} at \
             place \"Seats\" carries"
        )
    );
}

/// A take of a port's token that a firing of the subnet reads names the
/// subnet and its place.
#[test]
fn a_take_of_a_token_a_subnet_s_firing_reads_names_the_subnet() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut level = NetBuilder::new();
    let lobby = level.place::<u32>("Lobby");
    level.port(lobby);
    level.seed(lobby, [1]);
    let look = level
        .transition(
            "Look",
            (ReadArc::new(lobby).named("guest"),),
            (),
            move |_: &u32| held.pass(),
        )
        .id();
    let mut b = NetBuilder::new();
    let level_1 = b.subnet_place("Level 1", level.build().unwrap());
    let door = b.port_of::<u32>(level_1, "Lobby");
    let leave = b
        .transition(
            "Leave",
            (TakeArc::new(door).named("guest"),),
            (),
            |_: Lent<u32>| {},
        )
        .id();
    let mut net = b.build().unwrap();
    let looking = net
        .subnet_scope(level_1.id(), |level| level.fire(look))
        .unwrap()
        .unwrap()
        .expect("named");
    let refused = net.fire(leave).unwrap_err();
    assert!(matches!(
        &refused,
        NetError::TokensBeingRead { path, firing: Some(firing), abandoned: None, .. }
            if path.len() == 1 && *firing == looking.id()
    ));
    assert_eq!(
        refused.to_string(),
        format!(
            "transition \"Leave\" waits for a free token: firing {} of transition \"Look\" in \
             net \"{:?}\", the subnet of place \"Level 1\", reads a token it would take, until it \
             lands, and a firing that takes a token needs it alone, and one being read is held, \
             shared, until its firing lands. Fire it again once that firing has landed",
            looking.id(),
            net.subnet(level_1.id()).unwrap().id()
        )
    );
    gate.open();
    net.subnet_scope(level_1.id(), |level| level.wait(&[looking]))
        .unwrap()
        .unwrap();
}

#[derive(Debug)]
struct Broken;

impl std::fmt::Display for Broken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("broken")
    }
}

impl std::error::Error for Broken {}

/// A run that stops on a failure in a net a token carries names the way to
/// it, whichever way the run goes; so does an unnamed fire.
#[test]
fn a_failure_inside_names_the_way_to_its_net_in_a_run_and_a_fire() {
    use petritype::drivers::{self, DriverError, Limits, Mode};
    use petritype::{Launch, Outcome, Stepping};

    let build = || {
        let mut inner = NetBuilder::new();
        let todo = inner.place::<u32>("Todo");
        inner.seed(todo, [1]);
        inner.transition(
            "Break",
            (TakeArc::new(todo).named("todo"),),
            (),
            |_: Lent<u32>| -> Result<(), Broken> { Err(Broken) },
        );
        let inner = inner.build().unwrap();
        let mut b = NetBuilder::new();
        let yard = b.place_nested::<Net>("Yard");
        b.stepping(yard, Stepping::InnerFirst);
        b.seed(yard, [inner]);
        let net = b.build().unwrap();
        let (token, _) = net.tokens(yard.id()).next().unwrap();
        let inner = net.nested(yard.id(), token).unwrap()[0].1.id();
        let words = format!(
            "transition \"Break\" (TransitionId(0)) in net \"{inner:?}\", which token {token} at \
             place \"Yard\" carries, failed: broken"
        );
        (net, words)
    };
    for mode in [
        Mode::Sequential,
        Mode::ConcurrentWith {
            threads: std::num::NonZeroUsize::new(2).unwrap(),
        },
    ] {
        let (mut net, words) = build();
        match drivers::run(&mut net, mode, Limits::default()) {
            Err(DriverError::FiringFailed { error, .. }) => {
                assert_eq!(error.to_string(), words, "{mode:?}");
            }
            other => panic!("{mode:?}: the failure, not {other:?}"),
        }
    }
    let (mut net, words) = build();
    let fired = net.fire_with(None, Launch::WAIT).unwrap().expect("Break");
    let Some(Outcome::Failed(failed)) = fired.outcome() else {
        panic!("failed, not {:?}", fired.outcome());
    };
    assert_eq!(failed.to_string(), words);
}

/// A launch refused while a function abandoned in a net a token carries
/// still runs names the way to that net.
#[test]
fn a_function_still_running_inside_names_the_way_to_its_net() {
    use petritype::Stepping;

    let gate = Gate::new();
    let held = gate.clone();
    let mut inner = NetBuilder::new();
    let todo = inner.place::<u32>("Todo");
    inner.seed(todo, [1]);
    inner.transition(
        "Slow",
        (TakeArc::new(todo).named("todo"),),
        (),
        move |_: Lent<u32>| held.pass(),
    );
    let inner = inner.build().unwrap();
    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    b.stepping(desk, Stepping::InnerFirst);
    b.seed(desk, [inner]);
    let mut net = b.build().unwrap();
    let (token, _) = net.tokens(desk.id()).next().unwrap();
    let inner = net.nested(desk.id(), token).unwrap()[0].1.id();
    let slow = net
        .nested_scope(desk.id(), token, |nets| {
            let slow = nets[0].1.transition_named("Slow").unwrap();
            nets[0].1.fire(slow)
        })
        .unwrap()
        .unwrap()
        .expect("named");
    gate.arrivals(1);
    assert_eq!(
        net.cancel_in_flight().len(),
        1,
        "cancelled, its function running"
    );
    let refused = net.fire(None).unwrap_err();
    assert!(
        matches!(&refused, NetError::FunctionStillRunning(_)),
        "{refused:?}"
    );
    assert_eq!(
        refused.to_string(),
        format!(
            "the function of firing {} of transition \"Slow\" in \
             net \"{inner:?}\", which token {token} at place \"Desk\" carries, has not returned, and neither its net, the nets around it nor the nets inside them launch anything until it returns: it was abandoned when its firing was cancelled",
            slow.id()
        )
    );
    gate.open();
}
