//! No number names two firings: a save keeps the highest number its net has
//! given a firing, `highest_firing`, and a restored net and a duplicate each
//! number their next firing one more, each net inside by its own
//! (`rules/from-outside.md` 12, 15). A firing reserved, in flight or between
//! tries as the save was made is not in them, and its number is never given
//! again. A form that does not give the number is loaded as if it gave the
//! landed and failed firings its counts record. A net built in place of
//! another, as a runner builds one at a reset, goes on where the other
//! stopped. A net that lives and is loaded, a subnet by its entry in a
//! marking, goes on from the larger of its own next number and one more than
//! the number the form keeps.
#![cfg(feature = "serde")]

use std::time::Duration;

use petritype::{
    BuildError, CommandError, Launch, Lent, Marking, Net, NetBuilder, NetError, Params, Stepping,
    TakeArc, Templates, Timing,
};
use serde_json::{Value, json};

use crate::support::gate::Gate;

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

/// The ways a net is made again from what a save holds, each by its name.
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
            8,
            "{name}: the numbers of those reserved in it are not given again"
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
fn a_reservation_is_not_in_a_copy_and_its_number_is_never_given_again() {
    let templates = templates();
    for (name, again) in AGAIN {
        let mut net = build(&templates, "Shop");
        let numbers = ["Sell", "Weigh", "Sell"].map(|each| fired(&mut net, each));
        assert_eq!(numbers, [1, 2, 3], "2 waits for its launch");
        let mut twin = again(&templates, &net);
        let counts = twin.counts();
        assert_eq!((counts.reserved, counts.landed), (2, 2), "{name}");
        assert_eq!(fired(&mut twin, "Weigh"), 4, "{name}");
    }
}

/// A net whose firings end in each way: `Sell` lands at once, `Weigh` waits
/// for its launch, `Wipe` fails and is tried again an hour later, and `Air`
/// is in flight until `gate` opens.
fn equip(b: &mut NetBuilder, gate: &Gate) {
    let shelf = b.place::<i64>("Shelf");
    b.serializable(shelf);
    b.seed(shelf, [1, 2, 3, 4, 5, 6]);
    let jar = || (TakeArc::new(shelf).named("jar"),);
    b.transition("Sell", jar(), (), |_: Lent<i64>| ()).inline();
    b.transition("Weigh", jar(), (), |_: Lent<i64>| ())
        .waits_for_launch()
        .inline();
    b.transition("Wipe", jar(), (), |_: Lent<i64>| -> Result<(), _> {
        Err(std::io::Error::other("wet"))
    })
    .tries(2)
    .wait_between_tries(Timing::after(Duration::from_secs(3600)))
    .inline();
    let gate = gate.clone();
    b.transition("Air", jar(), (), move |_: Lent<i64>| gate.pass());
}

/// `Yard`: an equipped net, with another as a subnet and another in a token.
fn yard(gate: &Gate) -> Templates {
    let mut templates = Templates::new();
    let rack = gate.clone();
    templates.register("Rack", move |_: &Params| -> Result<Net, BuildError> {
        let mut b = NetBuilder::new();
        equip(&mut b, &rack);
        b.build()
    });
    let (racks, own) = (templates.clone(), gate.clone());
    templates.register("Yard", move |_: &Params| -> Result<Net, BuildError> {
        let new = || racks.build("Rack", &Params::new()).expect("a rack");
        let mut b = NetBuilder::new();
        b.templates(&racks);
        equip(&mut b, &own);
        b.subnet_place("Corner", new());
        let place = b.place_nested::<Net>("Shops");
        b.serializable(place);
        b.stepping(place, Stepping::Passive);
        b.seed(place, [new()]);
        b.build()
    });
    templates
}

/// The next number of the net itself, of its subnet and of the net its token
/// carries.
fn next_numbers(net: &Net) -> [u64; 3] {
    let corner = net.place_named("Corner").expect("declared");
    let shops = net.place_named("Shops").expect("declared");
    let (token, _) = net.tokens(shops).next().expect("a net");
    let carried = net.nested(shops, token).expect("nets")[0].1;
    let subnet = net.subnet(corner).expect("a subnet");
    [net, subnet, carried].map(|each| each.next_firing_id().get())
}

/// 1 landed, 2 reserved, in flight or between tries, and 3 landed gives 4 as
/// the next; without the third, 3. In the net itself, in a subnet and in the
/// net a token carries; restored, loaded into a net that lives, duplicated.
#[test]
fn the_number_of_a_firing_under_way_is_never_given_again_at_any_depth() {
    let loaded: Again = |templates, net| {
        let mut living = build(templates, "Yard");
        let form = net.to_json().expect("it saves");
        living.load_saved(&form).expect("it loads");
        living
    };
    for under_way in ["Weigh", "Wipe", "Air"] {
        for landed_after in [true, false] {
            let gate = Gate::new();
            let templates = yard(&gate);
            let mut net = build(&templates, "Yard");
            let work = |net: &mut Net| {
                assert_eq!(fired(net, "Sell"), 1);
                let second = net.transition_named(under_way).expect("declared");
                let firing = net.fire(second).expect("it may").expect("enabled");
                assert_eq!(firing.id().get(), 2);
                if landed_after {
                    assert_eq!(fired(net, "Sell"), 3);
                }
            };
            work(&mut net);
            inside(&mut net, work);
            let next = if landed_after { 4 } else { 3 };
            for (name, again) in AGAIN.into_iter().chain([("a load", loaded)]) {
                let mut twin = again(&templates, &net);
                let said = format!("{under_way}, {landed_after}, {name}");
                assert_eq!(next_numbers(&twin), [next; 3], "{said}");
                assert_eq!(twin.counts().landed, next - 2, "{said}: the counts stay");
                assert_eq!(fired(&mut twin, "Sell"), next, "{said}");
            }
            gate.open();
        }
    }
}

/// Beside the counts, last; 0 for a net that has given none; each net inside
/// by its own.
#[test]
fn a_save_keeps_the_highest_number_each_net_has_given() {
    let mut net = build(&templates(), "Street");
    let corner = net.place_named("Corner").expect("declared");
    let given = net.subnet_scope(corner, |shop| [fired(shop, "Sell"), fired(shop, "Weigh")]);
    assert_eq!(given.expect("free"), [1, 2]);
    let saved = net.to_json().expect("it saves");
    assert_eq!(saved["highest_firing"], json!(0));
    let entry = &saved["marking"]["Corner"][0];
    assert_eq!(entry["highest_firing"], json!(2));
    assert_eq!(entry["counts"], json!({"Sell": {"landed": 1, "failed": 0}}));
    assert_eq!(saved["marking"]["Shops"][0]["highest_firing"], json!(0));
    let text = serde_json::to_string(&net).expect("it saves");
    assert!(
        text.ends_with(r#""counts":{},"highest_firing":0}"#),
        "{text}"
    );
}

/// Of its own next number and one more than the highest the save keeps,
/// which counts one landed.
#[test]
fn a_net_loaded_into_goes_on_from_the_larger_of_its_own_and_the_highest_the_save_keeps() {
    for (before, highest, next) in [(0, 7, 8), (3, 7, 8), (3, 2, 4), (3, 3, 4), (2, 4, 5)] {
        let mut net = shop().expect("a shop");
        for _ in 0..before {
            fired(&mut net, "Sell");
        }
        let mut form = shop().expect("a shop").to_json().expect("it saves");
        form["counts"] = json!({"Sell": {"landed": 1, "failed": 0}});
        form["highest_firing"] = json!(highest);
        net.load_saved(&form).expect("it loads");
        assert_eq!(fired(&mut net, "Sell"), next, "{before} {highest}");
        let saved = net.to_json().expect("it saves");
        assert_eq!(saved["highest_firing"], json!(next), "given since");
    }
}

#[test]
fn each_net_inside_a_net_loaded_into_goes_on_by_its_own() {
    let templates = templates();
    let mut net = build(&templates, "Street");
    let corner = net.place_named("Corner").expect("declared");
    let sold = net.subnet_scope(corner, |shop| [fired(shop, "Sell"), fired(shop, "Sell")]);
    assert_eq!(sold.expect("free"), [1, 2]);
    let fresh = build(&templates, "Street").to_json().expect("it saves");
    let mut load = |own: u64, subnet: u64, carried: u64| {
        let mut form = fresh.clone();
        form["highest_firing"] = json!(own);
        form["marking"]["Corner"][0]["highest_firing"] = json!(subnet);
        form["marking"]["Shops"][0]["highest_firing"] = json!(carried);
        net.load_saved(&form).expect("it loads");
        next_numbers(&net)
    };
    assert_eq!(load(4, 1, 9), [5, 3, 10]);
    assert_eq!(load(2, 6, 0), [5, 7, 1], "the token's net is a new one");
}

/// The entry a load gives a subnet that lives, in a marking alone, is one
/// that keeps a number too.
#[test]
fn a_marking_alone_moves_a_subnet_s_number_by_its_entry() {
    let mut net = build(&templates(), "Street");
    let mut marking = net.export_marking().expect("it exports");
    let mut entry = marking.get("Corner").expect("a corner")[0].clone();
    entry["highest_firing"] = json!(6);
    marking.insert("Corner", vec![entry]);
    net.import_marking(&marking).expect("it loads");
    assert_eq!(next_numbers(&net), [1, 7, 1]);
}

/// 4 landed and 1 failed: no whole number from 0, or fewer than those.
#[test]
fn a_highest_number_that_cannot_be_is_malformed() {
    const NO_NUMBER: &str = "highest_firing must be a whole number from 0, the highest number \
                             the saved net has given a firing, not ";
    let templates = templates();
    let mut form = build(&templates, "Shop").to_json().expect("it saves");
    form["counts"] = json!({
        "Sell": {"landed": 3, "failed": 1}, "Weigh": {"landed": 1, "failed": 0},
    });
    for (given, words) in [
        (json!(-1), format!("{NO_NUMBER}-1")),
        (json!(1.5), format!("{NO_NUMBER}1.5")),
        (json!(3.0), format!("{NO_NUMBER}3.0")),
        (json!(true), format!("{NO_NUMBER}true")),
        (json!("3"), format!("{NO_NUMBER}\"3\"")),
        (json!(null), format!("{NO_NUMBER}null")),
        (
            json!(4),
            "highest_firing is 4, less than the 5 firings that counts says landed or failed, \
             each of which had a number of its own"
                .to_owned(),
        ),
    ] {
        form["highest_firing"] = given;
        let mut net = shop().expect("a shop");
        let refused = net.load_saved(&form).expect_err("malformed");
        let CommandError::Net(NetError::MalformedSave { what, why, also }) = &refused else {
            panic!("{refused:?}")
        };
        assert_eq!((what.as_str(), why), ("highest_firing", &words));
        assert!(also.is_empty(), "{also:?}");
        let restored = templates.restore(form.clone()).expect_err("malformed");
        assert!(restored.to_string().contains(&words), "{restored}");
    }
    form["highest_firing"] = json!(5);
    let mut net = templates.restore(form).expect("it restores");
    assert_eq!(fired(&mut net, "Sell"), 6);
}

/// After the counts, compared with those of them that can be read; in a
/// subnet too, whose reasons follow those of the net around it.
#[test]
fn a_highest_number_that_cannot_be_is_told_with_the_other_faults() {
    let mut net = build(&templates(), "Street");
    let mut form = net.to_json().expect("it saves");
    form["counts"] = json!({"Tick": {"landed": 1, "failed": 0}});
    let entry = &mut form["marking"]["Corner"][0];
    entry["marking"]["Shelf"] = json!(["x"]);
    entry["counts"] = json!({"Sell": 5});
    entry["highest_firing"] = json!(-2);
    let refused = net.load_saved(&form).expect_err("malformed");
    let CommandError::Net(first) = &refused else {
        panic!("{refused:?}")
    };
    let told: Vec<_> = first.reasons().map(ToString::to_string).collect();
    let words = [
        "\"Shelf\"",
        "highest_firing is 0, less than the 1 firing that counts says landed or failed, which had a \
         number of its own",
        "counts must be an object",
        "highest_firing must be a whole number from 0",
    ];
    assert_eq!(told.len(), words.len(), "{told:#?}");
    for (told, words) in told.iter().zip(words) {
        assert!(told.contains(words), "{words}: {told}");
    }
    assert_eq!(next_numbers(&net), [1; 3], "nothing changed");
}

/// The factory leaves the counter at 3: what it fired counts where the save
/// records it, and only there.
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
    saved["counts"] = json!({});
    let next = |saved: &Value| {
        let mut restored = templates.restore(saved.clone()).expect("it restores");
        fired(&mut restored, "Weigh")
    };
    assert_eq!(next(&saved), 3, "the numbers were given all the same");
    saved["highest_firing"] = json!(0);
    assert_eq!(next(&saved), 1, "a save that has given none");
    let keys = saved.as_object_mut().expect("an object");
    keys.remove("highest_firing").expect("written");
    assert_eq!(next(&saved), 1, "nor does one that keeps and counts none");
}

/// The same of a subnet, whose factory runs as the net around it is built.
#[test]
fn a_subnet_made_again_goes_by_its_save_whatever_its_factory_fired() {
    let mut templates = templates();
    let shops = templates.clone();
    templates.register("Stirred Street", move |_: &Params| {
        let mut b = NetBuilder::new();
        let shop = shops.build("Stirred", &Params::new()).expect("a shop");
        b.subnet_place("Corner", shop);
        b.build()
    });
    let corner = |net: &Net| {
        let place = net.place_named("Corner").expect("declared");
        net.subnet(place).expect("a shop").next_firing_id().get()
    };
    let mut saved = build(&templates, "Stirred Street")
        .to_json()
        .expect("it saves");
    let entry = &mut saved["marking"]["Corner"][0];
    assert_eq!(entry["highest_firing"], json!(2));
    entry["counts"] = json!({});
    entry["highest_firing"] = json!(0);
    let restored = templates.restore(saved).expect("it restores");
    assert_eq!(corner(&restored), 1);
    assert_eq!(corner(&restored.duplicate().expect("it duplicates")), 1);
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
/// firings of `Sell` and no highest number, or, `None`, left out.
fn street_with(net: &Net, corner: Option<(u64, u64)>) -> Marking {
    let mut marking = net.export_marking().expect("it exports");
    let mut entry = marking.get("Corner").expect("a corner")[0].clone();
    if let Some((landed, failed)) = corner {
        entry["marking"]["Shelf"] = serde_json::json!([1, 2]);
        entry["counts"] = serde_json::json!({
            "Sell": {"landed": landed, "failed": 0}, "Weigh": {"landed": 0, "failed": failed},
        });
        let keys = entry.as_object_mut().expect("an object");
        keys.remove("highest_firing");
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
/// numbered by its save; and a refused load moves none.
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
