//! What a fire that leaves the choice to the net hands back for a firing in a
//! net inside: the way down to that net, one step for a token's net and for a
//! subnet, both for a subnet inside a token's net; the net around as the
//! launch left it; and a failure that says where it is from the net asked.

use petritype::{Lent, Net, NetBuilder, NetId, Outcome, PathStep, PlaceId, TakeArc, TransitionId};

use crate::support;
use support::gate::{Gate, Returns};

/// A net with one job, `Todo -Work-> Done`, whose function waits at `gate`.
fn worker(gate: &Gate) -> (Net, TransitionId) {
    let gate = gate.clone();
    let mut b = NetBuilder::new();
    let todo = b.place::<u32>("Todo");
    let done = b.place::<u32>("Done");
    b.seed(todo, [1]);
    let work = b
        .transition(
            "Work",
            (TakeArc::new(todo).named("todo"),),
            (done.named("done").passing_on("todo"),),
            move |n: Lent<u32>| {
                gate.pass();
                (n.pass_on(),)
            },
        )
        .id();
    (b.build().expect("a worker"), work)
}

/// The one step down to the net of the one token of `place`, and that net's
/// id.
fn the_step(net: &Net, place: PlaceId) -> (PathStep, NetId) {
    let (token, _) = net.tokens(place).next().expect("a token");
    let (name, inner) = net.nested(place, token).expect("a place of nets")[0];
    let step = PathStep::Token {
        place,
        token,
        net: name.to_owned(),
    };
    (step, inner.id())
}

/// Fires `net`'s choice, `work` in the net that `path` and `ids` lead to,
/// which answers while its function runs; it lands once waited for.
fn fires_at(net: &mut Net, work: TransitionId, (path, ids): (&[PathStep], &[NetId]), gate: &Gate) {
    let firing = net.fire(None).unwrap().expect("a firing inside");
    assert_eq!(
        (firing.transition(), firing.path(), firing.nested_ids()),
        (work, path, ids)
    );
    assert_eq!(Some(&firing.net()), ids.last());
    assert!(firing.outcome().is_none(), "its function is at the gate");
    gate.open();
    assert!(net.wait(std::slice::from_ref(&firing)).unwrap()[0].landed());
    assert_eq!(net.fire(None).unwrap(), None, "that was the one job");
}

#[test]
fn a_firing_in_a_token_s_net_is_handed_back_with_the_way_down() {
    let gate = Gate::new();
    let (inner, work) = worker(&gate);
    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    b.seed(desk, [inner]);
    let mut net = b.build().unwrap();
    let (step, id) = the_step(&net, desk.id());
    fires_at(&mut net, work, (&[step], &[id]), &gate);
}

#[test]
fn a_firing_in_a_subnet_is_handed_back_one_level_down() {
    let gate = Gate::new();
    let (level, work) = worker(&gate);
    let id = level.id();
    let mut b = NetBuilder::new();
    let place = b.subnet_place("Level 1", level).id();
    let mut net = b.build().unwrap();
    let step = PathStep::Subnet { place };
    fires_at(&mut net, work, (&[step], &[id]), &gate);
}

#[test]
fn a_firing_in_a_subnet_inside_a_token_s_net_is_handed_back_with_both_levels() {
    let gate = Gate::new();
    let (hold, work) = worker(&gate);
    let hold_id = hold.id();
    let mut b = NetBuilder::new();
    let place = b.subnet_place("Hold", hold).id();
    let ship = b.build().unwrap();
    let mut b = NetBuilder::new();
    let quay = b.place_nested::<Net>("Quay");
    b.seed(quay, [ship]);
    let mut net = b.build().unwrap();
    let (step, ship_id) = the_step(&net, quay.id());
    let path = [step, PathStep::Subnet { place }];
    fires_at(&mut net, work, (&path, &[ship_id, hold_id]), &gate);
}

/// A transition of the net around that takes the token whose net has the
/// firing in flight waits for that token until the firing has landed.
#[test]
fn a_token_is_busy_while_a_firing_that_a_fire_launched_runs_in_its_net() {
    let gate = Gate::new();
    let (inner, _) = worker(&gate);
    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    b.seed(desk, [inner]);
    let unload = b
        .transition(
            "Unload",
            (TakeArc::new(desk).named("desk"),),
            (),
            |_: Lent<Net>| {},
        )
        .id();
    let mut net = b.build().unwrap();
    let waits = |net: &Net| {
        let status = net.transition_status(unload).unwrap();
        status.waiting_for_free_token
    };
    assert!(!waits(&net), "the desk is free");
    net.had_its_turn();
    let firing = net.fire(None).unwrap().expect("the desk's work");
    assert_eq!(firing.path().len(), 1, "inside");
    assert!(waits(&net), "the desk is busy as the fire answers");
    gate.open();
    net.wait(&[firing]).unwrap();
    assert!(!waits(&net), "free once the firing has landed");
}

/// The failure that a firing inside comes to says where it happened from the
/// net that was asked to fire, whether the firing fails within the call, as an
/// inline one does, or at a later one.
#[test]
fn a_firing_that_fails_inside_says_where_from_the_net_asked() {
    for inline in [true, false] {
        let mut b = NetBuilder::new();
        let bench = b.place::<u32>("Bench");
        b.seed(bench, [1]);
        let mut glaze = b.transition(
            "Glaze",
            (TakeArc::new(bench).named("bench"),),
            (),
            |_: Lent<u32>| Err::<(), _>(std::io::Error::other("cracked")),
        );
        if inline {
            glaze.inline();
        }
        let glaze = glaze.id();
        let kiln = b.build().unwrap();
        let mut b = NetBuilder::new();
        let shed = b.place_nested::<Net>("Shed");
        b.seed(shed, [kiln]);
        let mut net = b.build().unwrap();
        let returns = Returns::of(&mut net);
        let (step, id) = the_step(&net, shed.id());

        let firing = net.fire(None).unwrap().expect("a firing inside");
        if !inline {
            assert!(firing.outcome().is_none(), "nothing has landed it");
            returns.next();
            net.catch_up().unwrap();
        }
        let failed = firing.outcome().and_then(Outcome::failure).expect("Glaze");
        assert_eq!(failed.transition, glaze);
        assert_eq!(
            (&failed.path[..], &failed.nested_ids[..]),
            (&[step][..], &[id][..])
        );
        assert!(
            failed.to_string().contains("at place \"Shed\" carries"),
            "inline {inline}: {failed}"
        );
    }
}
