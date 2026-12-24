//! A firing's number is a count: a restored net and a duplicate each number
//! their next firing one more than the landed and failed firings their
//! counts record, summed over the net's transitions, each net inside by its
//! own counts (`rules/from-outside.md` 12, 15). A firing reserved, in flight
//! or between tries as the save was made was never made, so its number is
//! given again. A net built in place of another, as a runner builds one at a
//! reset, goes on where the other stopped. A net that lives, given counts by a
//! load, a subnet by its entry in a marking, goes on from the larger of its
//! own next number and one more than those counts record.
#![cfg(feature = "serde")]

use petritype::{
    BuildError, Launch, Lent, Marking, Net, NetBuilder, Params, Stepping, TakeArc, Templates,
};

/// `Sell` sells a jar and fails on a cracked one, one below 0; `Weigh` waits
/// for its launch.
fn shop() -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    let shelf = b.place::<i64>("Shelf");
    let sold = b.place::<i64>("Sold");
    let weighed = b.place::<i64>("Weighed");
    for place in [shelf, sold, weighed] {
        b.serializable(place);
    }
    b.seed(shelf, [1, 2, 3, -4, 5]);
    b.transition(
        "Sell",
        (TakeArc::new(shelf).named("jar"),),
        (sold.named("sold"),),
        |jar: Lent<i64>| match *jar {
            jar if jar < 0 => Err(std::io::Error::other("cracked")),
            jar => Ok((jar,)),
        },
    )
    .inline();
    b.transition(
        "Weigh",
        (TakeArc::new(sold).named("jar"),),
        (weighed.named("out").passing_on("jar"),),
        |jar: Lent<i64>| (jar.pass_on(),),
    )
    .waits_for_launch()
    .inline()
    .auto_concurrency(3);
    b.build()
}

/// The shop; `Stirred`, a shop whose factory sold two jars as it built it;
/// and `Street`, a shop as a subnet and another in a token, beside `Tick`.
fn templates() -> Templates {
    let mut templates = Templates::new();
    templates.register("Shop", |_: &Params| shop());
    templates.register("Stirred", |_: &Params| -> Result<Net, BuildError> {
        let mut net = shop()?;
        assert_eq!([fired(&mut net, "Sell"), fired(&mut net, "Sell")], [1, 2]);
        Ok(net)
    });
    let shops = templates.clone();
    templates.register("Street", move |_: &Params| -> Result<Net, BuildError> {
        let new = || shops.build("Shop", &Params::new()).expect("a shop");
        let mut b = NetBuilder::new();
        b.templates(&shops);
        b.subnet_place("Corner", new());
        let place = b.place_nested::<Net>("Shops");
        b.serializable(place);
        b.stepping(place, Stepping::Passive);
        b.seed(place, [new()]);
        let days = b.place::<i64>("Days");
        b.serializable(days);
        b.seed(days, [1, 2, 3]);
        b.transition(
            "Tick",
            (TakeArc::new(days).named("day"),),
            (),
            |_: Lent<i64>| (),
        )
        .inline();
        b.build()
    });
    templates
}

fn build(templates: &Templates, name: &str) -> Net {
    templates.build(name, &Params::new()).expect("it builds")
}

/// The number of a firing of `transition`, landed, failed or reserved.
fn fired(net: &mut Net, transition: &str) -> u64 {
    let transition = net.transition_named(transition).expect("declared");
    let firing = net.fire_with(transition, Launch::WAIT);
    firing.expect("it may fire").expect("named").id().get()
}

/// Launches the oldest reservation of `transition`, to its end.
fn launch(net: &mut Net, transition: &str) {
    let transition = net.transition_named(transition).expect("declared");
    net.launch_with(transition, petritype::control::Value::None, Launch::WAIT)
        .expect("reserved");
}

/// `f` with the subnet of `Corner`, and with the net the token of `Shops`
/// carries.
fn inside(net: &mut Net, mut f: impl FnMut(&mut Net)) {
    let corner = net.place_named("Corner").expect("declared");
    net.subnet_scope(corner, &mut f)
        .expect("no firing holds it");
    let shops = net.place_named("Shops").expect("declared");
    let (token, _) = net.tokens(shops).next().expect("a shop");
    net.nested_scope(shops, token, |nets| f(nets[0].1))
        .expect("no firing holds it");
}

/// The ways a net is made again from its counts, each by its name.
type Again = fn(&Templates, &Net) -> Net;

const AGAIN: [(&str, Again); 2] = [
    ("a restore", |templates, net| {
        templates
            .restore(net.to_json().expect("it saves"))
            .expect("it restores")
    }),
    ("a duplicate", |_, net| {
        net.duplicate().expect("it duplicates")
    }),
];

/// Three sold, one weighed and one that failed: the next is 6.
#[test]
fn the_next_number_is_one_more_than_the_landed_and_the_failed() {
    let templates = templates();
    for (name, again) in AGAIN {
        let mut net = build(&templates, "Shop");
        assert_eq!([(); 3].map(|()| fired(&mut net, "Sell")), [1, 2, 3]);
        assert_eq!(fired(&mut net, "Weigh"), 4);
        launch(&mut net, "Weigh");
        assert_eq!(fired(&mut net, "Sell"), 5);
        assert_eq!((net.counts().landed, net.counts().failed), (4, 1));
        let mut twin = again(&templates, &net);
        assert_eq!(twin.next_firing_id().get(), 6, "{name}");
        assert_eq!([(); 2].map(|()| fired(&mut twin, "Weigh")), [6, 7]);
        assert_eq!(fired(&mut net, "Weigh"), 6, "{name}: it goes on as it was");
        assert_eq!(
            fired(&mut again(&templates, &twin), "Weigh"),
            6,
            "{name}: those reserved in it were never made"
        );
    }
}

#[test]
fn a_net_that_never_fired_begins_at_one() {
    let templates = templates();
    for (name, again) in AGAIN {
        let mut twin = again(&templates, &build(&templates, "Shop"));
        assert_eq!(fired(&mut twin, "Sell"), 1, "{name}");
    }
}

#[test]
fn a_reservation_was_never_made_so_its_number_is_given_again() {
    let templates = templates();
    for (name, again) in AGAIN {
        let mut net = build(&templates, "Shop");
        let numbers = ["Sell", "Weigh", "Sell"].map(|each| fired(&mut net, each));
        assert_eq!(numbers, [1, 2, 3], "2 waits for its launch");
        assert_eq!(fired(&mut again(&templates, &net), "Weigh"), 3, "{name}");
    }
}

/// The factory leaves the counter at 3: what it fired counts where the
/// counts record it, and only there.
#[test]
fn what_a_factory_fired_as_it_built_the_net_is_not_counted_again() {
    let templates = templates();
    for (name, again) in AGAIN {
        let mut net = build(&templates, "Stirred");
        assert_eq!(fired(&mut net, "Weigh"), 3);
        launch(&mut net, "Weigh");
        assert_eq!(fired(&mut again(&templates, &net), "Weigh"), 4, "{name}");
    }
    let mut saved = build(&templates, "Stirred").to_json().expect("it saves");
    saved["counts"] = serde_json::json!({});
    let mut restored = templates.restore(saved).expect("it restores");
    assert_eq!(fired(&mut restored, "Weigh"), 1, "a save that records none");
}

#[test]
fn each_net_inside_goes_by_its_own_counts() {
    let templates = templates();
    for (name, again) in AGAIN {
        let mut net = build(&templates, "Street");
        assert_eq!(fired(&mut net, "Tick"), 1);
        let mut sales = 1..;
        inside(&mut net, |shop| {
            for _ in 0..sales.next().expect("without end") + 1 {
                fired(shop, "Sell");
            }
        });
        let mut twin = again(&templates, &net);
        assert_eq!(fired(&mut twin, "Tick"), 2, "{name}");
        let mut next = Vec::new();
        inside(&mut twin, |shop| next.push(fired(shop, "Weigh")));
        assert_eq!(next, [3, 4], "{name}: the subnet, then the token's net");
    }
}

/// Over a chain of saves, each net's next number is one more than what its
/// counts say was launched, so no net gives one twice.
#[test]
fn no_number_is_given_twice_over_a_chain_of_saves() {
    let templates = templates();
    for (name, again) in AGAIN {
        let mut net = build(&templates, "Shop");
        let mut last = 0;
        for _ in 0..4 {
            let number = fired(&mut net, "Sell");
            assert_eq!(number, last + 1, "{name}");
            last = number;
            net = again(&templates, &net);
            assert_eq!(net.next_firing_id().get(), net.counts().launched + 1);
        }
    }
}

/// A net built in place of another goes on from the larger of the two.
#[test]
fn a_net_built_in_place_of_another_goes_on_from_the_larger() {
    for (before, built, next) in [(3, 1, 4), (1, 3, 4), (0, 0, 1)] {
        let sold = |times: usize| {
            let mut net = shop().expect("a shop");
            for _ in 0..times {
                fired(&mut net, "Sell");
            }
            net
        };
        let (before, mut built) = (sold(before), sold(built));
        built.continue_firing_ids(&before);
        assert_eq!(built.next_firing_id().get(), next);
    }
}

/// The street's marking, its corner shop given these landed and failed
/// firings of `Sell`, or, `None`, left out.
fn street_with(net: &Net, corner: Option<(u64, u64)>) -> Marking {
    let mut marking = net.export_marking().expect("it exports");
    let mut entry = marking.get("Corner").expect("a corner")[0].clone();
    if let Some((landed, failed)) = corner {
        entry["marking"]["Shelf"] = serde_json::json!([1, 2]);
        entry["counts"] = serde_json::json!({
            "Sell": {"landed": landed, "failed": 0}, "Weigh": {"landed": 0, "failed": failed},
        });
        marking.insert("Corner", vec![entry]);
        return marking;
    }
    let all = serde_json::to_value(&marking).expect("JSON");
    let mut all = all.as_object().expect("an object").clone();
    all.remove("Corner");
    serde_json::from_value(all.into()).expect("a marking")
}

/// Of a subnet that lives: the larger of its own next number and one more
/// than the landed and the failed it is given, summed over its transitions.
#[test]
fn a_subnet_that_lives_goes_on_from_the_larger() {
    let templates = templates();
    for (before, landed, failed, next) in [
        (0, 20, 0, 21),
        (3, 1, 0, 4),
        (3, 2, 1, 4),
        (2, 1, 2, 4),
        (1, 0, 0, 2),
    ] {
        let mut net = build(&templates, "Street");
        let corner = net.place_named("Corner").expect("declared");
        net.subnet_scope(corner, |shop| {
            for _ in 0..before {
                fired(shop, "Sell");
            }
        })
        .expect("free");
        let marking = street_with(&net, Some((landed, failed)));
        net.import_marking(&marking).expect("it loads");
        let given = net.subnet(corner).expect("a shop").next_firing_id().get();
        assert_eq!(given, next, "{before} {landed} {failed}");
        let sold = net.subnet_scope(corner, |shop| fired(shop, "Sell"));
        assert_eq!(sold.expect("free"), next);
    }
}

/// A marking alone moves no number of its net, nor of a subnet it leaves
/// out, whose counts stay too; the net a loaded token carries is a new net,
/// numbered by the counts of its save; and a refused load moves none.
#[test]
fn a_load_moves_no_number_it_gives_no_counts_for() {
    let templates = templates();
    let mut net = build(&templates, "Street");
    assert_eq!(fired(&mut net, "Tick"), 1);
    inside(&mut net, |shop| {
        assert_eq!([fired(shop, "Sell"), fired(shop, "Sell")], [1, 2]);
    });
    let corner = net.place_named("Corner").expect("declared");
    let left_out = street_with(&net, None);
    net.import_marking(&left_out).expect("it loads");
    let shop = net.subnet(corner).expect("a shop");
    assert_eq!((shop.counts().landed, shop.next_firing_id().get()), (2, 3));
    assert_eq!(net.next_firing_id().get(), 2);
    let shops = net.place_named("Shops").expect("declared");
    let (token, _) = net.tokens(shops).next().expect("a shop");
    let carried = &net.nested(shops, token).expect("a net")[0].1;
    assert_eq!(carried.next_firing_id().get(), 3);

    let mut refused = street_with(&net, Some((9, 0)));
    refused.insert("Days", vec!["x".into()]);
    assert!(net.import_marking(&refused).is_err());
    let shop = net.subnet(corner).expect("a shop");
    assert_eq!(shop.next_firing_id().get(), 3);
}
