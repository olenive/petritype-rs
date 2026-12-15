//! A transition handle records the net it is of, as a place handle does: a
//! fire, a launch, a cancel, a switch and a command given another net's
//! transition are refused with `NetError::UnknownTransition`, the twin of a
//! place handle's `NoSuchPlace`, and act on nothing, where they acted on
//! this net's transition of the same index. An id made by
//! `TransitionId::new` records no net and is judged by its index alone. The
//! record is no part of the id: it compares, hashes and prints by its index.

use petritype::control::Value;
use petritype::{
    Command, CommandError, Launch, Lent, Net, NetBuilder, NetError, TakeArc, TransitionId,
};

/// A net whose first transition, `Go`, moves a number from `In` to `Out`,
/// waiting for its launch when `reserved`; `In` holds two.
fn net_with(name: &str, reserved: bool) -> (Net, TransitionId) {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("In");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1, 2]);
    let mut go = b.transition(
        name,
        (TakeArc::new(inbox).named("n"),),
        (out.named("out").passing_on("n"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    go.inline();
    if reserved {
        go.waits_for_launch();
    }
    let id = go.id();
    (b.build().unwrap(), id)
}

fn unknown<T: std::fmt::Debug>(refused: Result<T, NetError>) -> TransitionId {
    match refused {
        Err(NetError::UnknownTransition { transition }) => transition,
        other => panic!("expected UnknownTransition, got {other:?}"),
    }
}

fn unknown_command<T: std::fmt::Debug>(refused: Result<T, CommandError>) -> TransitionId {
    match refused {
        Err(CommandError::Net(NetError::UnknownTransition { transition })) => transition,
        other => panic!("expected UnknownTransition, got {other:?}"),
    }
}

/// Every act given another net's transition is refused, and this net's
/// transition of the same index is neither fired, switched, launched nor
/// cancelled.
#[test]
fn an_act_given_another_net_s_transition_is_refused() {
    let (mut net, go) = net_with("Go", false);
    let (other, foreign) = net_with("Other", false);
    assert_eq!(foreign.index(), go.index(), "the same index");
    net.record_events(true);

    assert_eq!(unknown(net.fire(foreign)), foreign);
    assert_eq!(unknown(net.fire_with(foreign, Launch::WAIT)), foreign);
    assert_eq!(unknown(net.switch_off(foreign)), foreign);
    assert_eq!(unknown(net.switch_on(foreign)), foreign);
    assert_eq!(unknown(net.set_switched_on(foreign, false)), foreign);
    assert_eq!(unknown(net.launch(foreign, Value::None)), foreign);
    assert_eq!(unknown(net.cancel(foreign)), foreign);
    for command in [
        Command::fire(foreign),
        Command::switch_off(foreign),
        Command::switch_on(foreign),
        Command::launch(foreign, Value::None),
        Command::cancel(foreign),
    ] {
        assert_eq!(unknown_command(net.apply(command)), foreign);
    }
    assert_eq!(
        NetError::UnknownTransition {
            transition: foreign
        }
        .to_string(),
        "no such transition: TransitionId(0)"
    );
    assert_eq!(net.drain_events().count(), 0, "nothing happened");
    assert!(net.is_switched_on(go));
    assert_eq!(net.count(net.place_named("In").unwrap()), 2);

    // An id the other net hands out is of that net too.
    for handed in [
        other.transition_named("Other").unwrap(),
        other.enabled()[0],
        other.transitions().next().unwrap().0,
    ] {
        assert_eq!(unknown(net.fire(handed)), handed);
    }
    // Its own handles act.
    net.fire_with(go, Launch::WAIT).unwrap().expect("named");
    let own = net.transition_named("Go").unwrap();
    net.fire_with(own, Launch::WAIT).unwrap().expect("named");
    assert_eq!(net.count(net.place_named("Out").unwrap()), 2);
}

/// A reservation of another net's transition, launched or cancelled by its
/// transition here, is refused, and this net's reservation stands.
#[test]
fn a_launch_or_a_cancel_of_another_net_s_transition_leaves_the_reservation() {
    let (mut net, go) = net_with("Go", true);
    let (mut other, foreign) = net_with("Other", true);
    let reserved = net.fire(go).unwrap().expect("reserved");
    other.fire(foreign).unwrap().expect("reserved there");
    assert_eq!(unknown(net.launch(foreign, Value::None)), foreign);
    assert_eq!(unknown(net.cancel(foreign)), foreign);
    assert_eq!(net.firings_reserved().len(), 1, "it stands");
    // A firing of the other net names its transition, which is that net's.
    let theirs = other.firings_reserved()[0].transition;
    assert_eq!(unknown(net.cancel(theirs)), theirs);
    assert!(net.cancel(go).is_ok_and(|cancelled| cancelled == reserved));
}

/// An id made by `TransitionId::new` names a transition by its index in
/// any net; the record of a net is no part of an id's equality, hash or
/// print.
#[test]
fn an_id_made_from_its_index_is_judged_by_its_index_alone() {
    let (mut net, go) = net_with("Go", false);
    let (_, foreign) = net_with("Other", false);
    let bare = TransitionId::new(0);
    assert_eq!(bare, go);
    assert_eq!(bare, foreign, "one index, whatever net it records");
    assert_eq!(format!("{foreign:?}"), "TransitionId(0)");
    let hashed: std::collections::HashSet<TransitionId> = [go, foreign, bare].into();
    assert_eq!(hashed.len(), 1);
    let fired = net.fire_with(bare, Launch::WAIT).unwrap().expect("named");
    assert_eq!(fired.transition(), go);
    assert!(fired.outcome().is_some_and(|outcome| outcome.landed()));
}

/// The JSON form of a command is made against a net, which refuses
/// another net's transition as it refuses another net's place.
#[cfg(feature = "serde")]
#[test]
fn a_command_s_json_form_refuses_another_net_s_transition() {
    let (net, go) = net_with("Go", false);
    let (_, foreign) = net_with("Other", false);
    assert!(Command::fire(go).to_json(&net).is_ok());
    assert_eq!(
        unknown_command(Command::fire(foreign).to_json(&net)),
        foreign
    );
    assert_eq!(
        unknown_command(Command::switch_off(foreign).to_json(&net)),
        foreign
    );
}
