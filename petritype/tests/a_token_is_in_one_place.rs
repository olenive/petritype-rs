//! A token is in one place at a time, or held by one firing. Designers and
//! users may rely on it.
//!
//! A net a token carries is carried by that token alone. A program moves a
//! net by taking it out of its place first; whoever wants the same data in
//! two places puts a copy. A firing moves a net it took by passing its
//! token on.
//!
//! Rust holds the rule by ownership: `put` and `extend` take a token by
//! value, and a transition function is lent what its firing took. So most
//! of the rule is what does not compile, shown by the cases of `tests/ui`:
//!
//! - `fail_a_token_put_into_a_place_is_moved`: a net put into a place has
//!   moved there, and is neither put again nor given twice in one call; a
//!   value that is no net is gone from the program all the same;
//! - `fail_a_lent_net_is_not_kept_or_moved`: a transition function keeps
//!   no borrow of a net it was lent past its call, and moves no net out of
//!   its loan;
//! - `fail_a_lent_net_is_not_cloned`: nor clones it, a `Net` not being
//!   `Clone`;
//! - `fail_lent_passed_on_twice`: it passes a token on once;
//! - `fail_carried_net_only_reads_and_writes_ports`: and swaps no other net
//!   into the place of the one it was lent.
//!
//! The cases here are the ways that do compile. A crate, a net, goes into
//! stores, whose places hold nets; nothing fires but what a test fires.

use petritype::{Lent, Net, NetBuilder, NetError, NetId, PlaceRef, TakeArc, TransitionId};

use crate::support;
use support::ended;
use support::gate::Gate;

/// A crate: a net of one place, `Items`, with one item.
fn crate_of_items() -> Net {
    let mut b = NetBuilder::new();
    let items = b.place::<u32>("Items");
    b.seed(items, [1]);
    b.build().expect("a crate")
}

struct Store {
    net: Net,
    racks: PlaceRef<Net>,
    shelves: PlaceRef<Net>,
    shelve: TransitionId,
}

/// A store: `Racks -(Shelve)-> Shelves`, both places of nets, `racked` at
/// `Racks`. `Shelve` takes a crate, waits at `gate` and passes the crate
/// on.
fn store(racked: impl IntoIterator<Item = Net>, gate: &Gate) -> Store {
    let gate = gate.clone();
    let mut b = NetBuilder::new();
    let racks = b.place_nested::<Net>("Racks");
    let shelves = b.place_nested::<Net>("Shelves");
    b.seed(racks, racked);
    b.exposed();
    let shelve = b
        .transition(
            "Shelve",
            (TakeArc::new(racks).named("crate"),),
            (shelves.named("shelf").passing_on("crate"),),
            move |held: Lent<Net>| {
                gate.pass();
                (held.pass_on(),)
            },
        )
        .id();
    Store {
        net: b.build().expect("a store"),
        racks,
        shelves,
        shelve,
    }
}

/// The nets at `place` of `net`, each by its id and the items it holds.
fn crates(net: &Net, place: PlaceRef<Net>) -> Vec<(NetId, usize)> {
    net.tokens(place.id())
        .map(|(token, _)| {
            let held = net.nested(place.id(), token).expect("a place of nets")[0].1;
            let items = held.place_named("Items").expect("a crate has items");
            (held.id(), held.count(items))
        })
        .collect()
}

#[test]
fn a_net_taken_out_of_its_place_may_be_put_into_another() {
    let held = crate_of_items();
    let id = held.id();
    let mut home = store([held], &Gate::opened());
    let mut other = store([], &Gate::opened());

    let held = home.net.take(home.racks, 1).pop().expect("the crate");
    other.net.put(other.racks, held);

    assert_eq!(crates(&other.net, other.racks), [(id, 1)], "the same net");
    assert!(crates(&home.net, home.racks).is_empty(), "in one place");
}

/// The library's copy of a net is `Net::duplicate`, with the `serde`
/// feature, for a net a template built: a new net with the same marking. A
/// token type that owns nets copies itself by `Nested::duplicate`.
#[cfg(feature = "serde")]
#[test]
fn a_copy_may_be_put() {
    use petritype::{Params, Templates};

    let mut templates = Templates::new();
    templates.register("Crate", |_: &Params| {
        let mut b = NetBuilder::new();
        let items = b.place::<u32>("Items");
        b.serializable(items);
        b.seed(items, [1]);
        b.build()
    });
    let held = templates.build("Crate", &Params::new()).expect("a crate");
    let id = held.id();
    let home = store([held], &Gate::opened());
    let mut other = store([], &Gate::opened());

    let (token, _) = home.net.tokens(home.racks.id()).next().expect("the crate");
    let copy = home.net.nested(home.racks.id(), token).expect("its net")[0]
        .1
        .duplicate()
        .expect("a net a template built");
    let copied = copy.id();
    other.net.put(other.racks, copy);

    assert_ne!(copied, id, "a new net");
    assert_eq!(crates(&other.net, other.racks), [(copied, 1)]);
    assert_eq!(crates(&home.net, home.racks), [(id, 1)], "the net stays");
}

/// A net a firing took is the firing's until it lands: in no place
/// meanwhile, so the program cannot take it. The firing moves it by passing
/// its token on.
#[test]
fn a_firing_holds_the_net_it_took_and_moves_it_by_passing_its_token_on() {
    let held = crate_of_items();
    let id = held.id();
    let gate = Gate::new();
    let mut home = store([held], &gate);

    let firing = home
        .net
        .fire(home.shelve)
        .expect("launched")
        .expect("named");
    gate.arrivals(1);
    assert!(
        crates(&home.net, home.racks).is_empty(),
        "the firing has it"
    );
    assert!(crates(&home.net, home.shelves).is_empty());
    let refused = home.net.try_take(home.racks, 1).expect_err("in no place");
    assert!(
        matches!(refused, NetError::TooFewTokens { holds: 0, .. }),
        "{refused}"
    );

    gate.open();
    home.net
        .wait(std::slice::from_ref(&firing))
        .expect("waited");
    ended(&firing).expect("Shelve lands");
    assert_eq!(crates(&home.net, home.shelves), [(id, 1)], "the same net");
    assert!(crates(&home.net, home.racks).is_empty(), "in one place");
}
