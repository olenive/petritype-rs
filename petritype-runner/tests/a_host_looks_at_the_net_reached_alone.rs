//! A host keeps something of every net inside the one it serves, and after
//! a change of one net among many looks at that net and not at the others,
//! listened to or not; and what it knows is what it would had it looked at
//! them all.
//!
//! What a change looks at is counted, not timed: every look at the nets of a
//! token goes through its type's `Nested`, which here counts it.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use petritype::{
    Lent, Nested, Net, NetBuilder, PlaceRef, Stepping, TakeArc, TokenId, TransitionId,
};
use petritype_runner::Host;
use serde_json::{Value, json};

/// The counts of nets compared: a change costs the same looks among each.
const FEW: usize = 3;
const MANY: usize = 3000;

/// A token that carries one net and counts each look at it.
struct Carrier {
    net: Net,
    looks: Arc<AtomicUsize>,
}

impl std::fmt::Debug for Carrier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Carrier")
    }
}

impl Nested for Carrier {
    fn nets(&self) -> Vec<(&str, &Net)> {
        self.looks.fetch_add(1, Ordering::Relaxed);
        vec![("net", &self.net)]
    }

    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        self.looks.fetch_add(1, Ordering::Relaxed);
        vec![("net", &mut self.net)]
    }
}

/// A net to carry: `In`, its port, `Work`, which takes a number from it, and
/// `Deeper`, a port for nets inside it. Exposed, so that a scope on it may
/// write in those.
fn carried() -> Net {
    let mut b = NetBuilder::new();
    let into = b.place::<u32>("In");
    b.port(into);
    let deeper = b.place_nested::<Net>("Deeper");
    b.port(deeper);
    b.exposed();
    b.transition(
        "Work",
        (TakeArc::new(into).named("number"),),
        (),
        |_: Lent<u32>| {},
    )
    .inline();
    b.build().expect("the carried net builds")
}

/// `Nets`, whose nets take turns with the net around; `Away`, where `Leave`
/// puts the oldest of them, with `Back`, which brings it back; and `Tick`.
struct World {
    host: Host,
    nets: PlaceRef<Carrier>,
    tick: TransitionId,
    leave: TransitionId,
    back: TransitionId,
    tokens: Vec<TokenId>,
    looks: Arc<AtomicUsize>,
}

fn world(count: usize, listening: bool) -> World {
    let mut b = NetBuilder::new();
    let nets = b.place_nested::<Carrier>("Nets");
    let away = b.place_nested::<Carrier>("Away");
    let numbers = b.place::<u32>("Numbers");
    b.stepping(nets, Stepping::TakeTurns);
    b.seed(numbers, 0..100);
    b.exposed();
    let tick = b
        .transition(
            "Tick",
            (TakeArc::new(numbers).named("number"),),
            (),
            |_: Lent<u32>| {},
        )
        .inline()
        .id();
    let mut moves = |name: &str, from: PlaceRef<Carrier>, to: PlaceRef<Carrier>| {
        b.transition(
            name,
            (TakeArc::new(from).named("net"),),
            (to.named("net").passing_on("net"),),
            |net: Lent<Carrier>| (net.pass_on(),),
        )
        .inline()
        .id()
    };
    let leave = moves("Leave", nets, away);
    let back = moves("Back", away, nets);
    let mut net = b.build().expect("the world builds");
    let looks = Arc::new(AtomicUsize::new(0));
    let tokens = (0..count)
        .map(|_| net.put(nets, carrier(carried(), &looks)))
        .collect();
    let mut host = Host::new("world", net);
    host.set_listening(listening);
    World {
        host,
        nets,
        tick,
        leave,
        back,
        tokens,
        looks,
    }
}

fn carrier(net: Net, looks: &Arc<AtomicUsize>) -> Carrier {
    Carrier {
        net,
        looks: Arc::clone(looks),
    }
}

impl World {
    /// `within` of the net of the token `token`, lent by a scope of a change
    /// of the host, with the lines that tell it.
    fn reach<R>(&mut self, token: TokenId, within: impl FnOnce(&mut Net) -> R) -> (R, Vec<Value>) {
        let nets = self.nets.id();
        self.change(|net| {
            net.nested_scope(nets, token, |nets| within(nets[0].1))
                .expect("nothing holds the net")
        })
    }

    fn change<R>(&mut self, change: impl FnOnce(&mut Net) -> R) -> (R, Vec<Value>) {
        let (result, lines) = self.host.change(change);
        let lines = lines
            .iter()
            .map(|line| serde_json::from_str(line).expect("a line is JSON"))
            .collect();
        (result, lines)
    }

    /// What the host answers of the net `id`: its state, or why there is
    /// none.
    fn state(&mut self, id: &str) -> Result<Value, Value> {
        let request = json!({"id": "1", "method": "get_state", "params": {"nested_id": id}});
        let answer = self.host.request(&request.to_string());
        let answer: Value = serde_json::from_str(&answer[0]).expect("a line is JSON");
        match answer.get("error") {
            Some(error) => Err(error["code"].clone()),
            None => Ok(answer["result"].clone()),
        }
    }

    /// The marking stamp the host keeps of the net `id`.
    fn stamp(&mut self, id: &str) -> u64 {
        let state = self.state(id).expect("a live net");
        state["marking_stamp"].as_u64().expect("a stamp")
    }
}

fn put_and_remove(net: &mut Net) {
    let into = net.place_ref::<u32>("In").expect("In");
    let put = net.put(into, 7);
    net.remove(into.id(), put).expect("the token just put");
}

/// Checks that each of a few changes `call` makes looks at as many nets among
/// many as among a few, on a host nobody listens to and on one listened to,
/// once two of them have worked out what is worked out once. A net that
/// checks what it keeps works it all out afresh, so nothing is compared
/// there.
fn looks_alike(call: &mut dyn FnMut(&mut World, usize)) {
    for listening in [false, true] {
        let mut looks = [FEW, MANY].map(|count| {
            let mut world = world(count, listening);
            let spread = |turn: usize| (turn * 1009 + 1) % count;
            for turn in 0..2 {
                call(&mut world, spread(turn));
            }
            let looks: Vec<usize> = (2..8)
                .map(|turn| {
                    let before = world.looks.load(Ordering::Relaxed);
                    call(&mut world, spread(turn));
                    world.looks.load(Ordering::Relaxed) - before
                })
                .collect();
            (looks, world.host.net().checks_kept_answers())
        });
        let [(few, checks), (many, _)] = &mut looks;
        assert!(
            *checks || few == many,
            "looks at a token's nets by each change, listening: {listening}, among {FEW} nets \
             {few:?} and among {MANY} {many:?}"
        );
    }
}

#[test]
fn a_change_in_a_scope_looks_at_the_net_it_reaches_alone() {
    looks_alike(&mut |world, at| {
        world.reach(world.tokens[at], put_and_remove);
    });
}

/// Nets reached and left as they were cost the next change nothing.
#[test]
fn a_change_after_scopes_that_changed_nothing_looks_at_one_net_alone() {
    looks_alike(&mut |world, at| {
        for reached in 0..20 {
            let token = world.tokens[(at + reached * 7) % world.tokens.len()];
            world.reach(token, |net| net.counts().landed);
        }
        world.reach(world.tokens[at], put_and_remove);
    });
}

#[test]
fn a_firing_in_a_scope_looks_at_the_net_it_reaches_alone() {
    looks_alike(&mut |world, at| {
        world.reach(world.tokens[at], |net| {
            let into = net.place_ref::<u32>("In").expect("In");
            net.put(into, 7);
            let work = net.transition_named("Work").expect("Work");
            net.fire(work).unwrap().expect("named");
        });
    });
}

#[test]
fn a_put_and_a_remove_look_at_the_net_that_comes_or_goes_alone() {
    looks_alike(&mut |world, at| {
        let (nets, new) = (world.nets, carrier(carried(), &world.looks));
        let (put, _) = world.change(|net| net.put(nets, new));
        let gone = std::mem::replace(&mut world.tokens[at], put);
        world.change(|net| net.remove(nets.id(), gone)).0.unwrap();
    });
}

#[test]
fn a_fire_of_the_net_around_looks_at_no_net_inside() {
    looks_alike(&mut |world, _| {
        let tick = world.tick;
        world
            .change(|net| net.fire(tick))
            .0
            .unwrap()
            .expect("named");
        world.change(|net| net.fire(None)).0.unwrap().expect("Tick");
    });
}

#[test]
fn a_firing_that_moves_a_net_looks_at_that_net_alone() {
    looks_alike(&mut |world, _| {
        for moves in [world.leave, world.back] {
            world
                .change(|net| net.fire(moves))
                .0
                .unwrap()
                .expect("named");
        }
    });
}

/// A net changed and then removed in one change is told of and is gone.
#[test]
fn a_net_changed_as_it_leaves_is_not_looked_for_among_the_others() {
    looks_alike(&mut |world, at| {
        let (nets, new) = (world.nets, carrier(carried(), &world.looks));
        let gone = world.tokens[at];
        let (put, _) = world.change(|net| {
            net.nested_scope(nets.id(), gone, |nets| put_and_remove(nets[0].1))
                .unwrap();
            net.remove(nets.id(), gone).unwrap();
            net.put(nets, new)
        });
        world.tokens[at] = put;
    });
}

// ----- what the host knows is what a walk would find ------------------------

/// The id of the net the token `token` carries, as the wire writes it.
fn id_of(world: &World, token: TokenId) -> String {
    let nets = world.host.net().nested(world.nets.id(), token);
    nets.expect("a nested place")[0].1.id().to_string()
}

/// A net keeps its stamp for as long as it is in the tree, wherever it
/// moves, and starts afresh if it left and came back.
#[test]
fn a_net_keeps_its_record_until_it_leaves_the_tree() {
    for listening in [false, true] {
        let mut world = world(20, listening);
        let nets = world.nets;
        let (first, other) = (world.tokens[0], world.tokens[7]);
        let (id, other_id) = (id_of(&world, first), id_of(&world, other));
        world.reach(first, put_and_remove);
        world.reach(other, put_and_remove);
        assert_eq!((world.stamp(&id), world.stamp(&other_id)), (2, 2));

        // Moved to another place and back by firings.
        let (leave, back) = (world.leave, world.back);
        world
            .change(|net| net.fire(leave))
            .0
            .unwrap()
            .expect("named");
        // A firing that takes hold of a net and lets it go raises its stamp.
        assert_eq!(world.stamp(&id), 4, "in another place");
        world
            .change(|net| net.fire(back))
            .0
            .unwrap()
            .expect("named");
        assert_eq!(world.stamp(&id), 6, "and back");

        // Taken out and put back within one change: never seen gone.
        world.change(|net| {
            let carrier = net.take(nets, 1).pop().expect("the oldest net");
            net.put(nets, carrier);
        });
        // Taken out in one change, known gone, and put back in another.
        let id = id_of(&world, world.tokens[2]);
        world.reach(world.tokens[2], put_and_remove);
        assert_eq!(world.stamp(&id), 2);
        let (taken, _) = world.change(|net| net.take(nets, 1).pop().expect("the oldest"));
        assert_eq!(world.state(&id), Err(json!("unknown_net")));
        let (put, _) = world.change(|net| net.put(nets, taken));
        assert_eq!(id_of(&world, put), id);
        assert_eq!(world.stamp(&id), 0, "a net that came is known afresh");
        assert_eq!(world.stamp(&other_id), 2, "the others stand");
    }
}

/// A net deep inside goes with the net around it, and stays if it moved out
/// of it first.
#[test]
fn a_net_inside_a_net_that_leaves_goes_with_it_unless_it_moved_out() {
    let mut world = world(20, true);
    let nets = world.nets;
    let token = world.tokens[0];
    let ((stays, goes), _) = world.reach(token, |net| {
        let deeper = net.place_ref::<Net>("Deeper").expect("Deeper");
        let each = [carried(), carried()].map(|inner| {
            let id = inner.id().to_string();
            (net.put(deeper, inner), id)
        });
        let [stays, goes] = each;
        for (token, _) in [&stays, &goes] {
            net.nested_scope(deeper.id(), *token, |nets| put_and_remove(nets[0].1))
                .unwrap();
        }
        (stays, goes)
    });
    assert_eq!((world.stamp(&stays.1), world.stamp(&goes.1)), (2, 2));
    let looks = Arc::clone(&world.looks);
    world.change(|net| {
        let moved = net
            .nested_scope(nets.id(), token, |nets| {
                let net = &mut *nets[0].1;
                let deeper = net.place_ref::<Net>("Deeper").expect("Deeper");
                net.take(deeper, 1).pop().expect("the first put in")
            })
            .unwrap();
        net.put(nets, carrier(moved, &looks));
        net.remove(nets.id(), token).unwrap();
    });
    assert_eq!(world.stamp(&stays.1), 2, "it moved out first");
    assert_eq!(world.state(&goes.1), Err(json!("unknown_net")));
}

/// A net put in is known from then on: what is enabled in it is taken as
/// known, and its first `enabled` tells what changed since.
#[test]
fn a_net_put_in_among_many_is_known_as_it_stands() {
    let mut world = world(20, true);
    let nets = world.nets;
    let mut new = carried();
    let into = new.place_ref::<u32>("In").expect("In");
    new.put(into, 1);
    let new = carrier(new, &world.looks);
    let (token, lines) = world.change(|net| net.put(nets, new));
    let tells_enabled = |line: &Value| line["params"]["event"]["method"] == "enabled";
    assert!(
        !lines.iter().any(tells_enabled),
        "taken silently: {lines:#?}"
    );
    let (_, lines) = world.reach(token, |net| {
        let work = net.transition_named("Work").expect("Work");
        net.fire(work).unwrap().expect("named");
    });
    assert!(lines.iter().any(tells_enabled), "what changed: {lines:#?}");
}
