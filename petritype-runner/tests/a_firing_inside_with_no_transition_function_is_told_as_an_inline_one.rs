//! A firing of a transition with no transition function takes no thread and
//! lands as an inline one does (PROTOCOL.md §5.1), in a net inside as in the
//! loaded net: its `launched` and its `landed` stand together, and `enabled`
//! is told once, after the last change (§7.2), of the net it is in and of
//! the nets around it.

use petritype::{Lent, Net, NetBuilder, TakeArc};
use serde_json::{Value, json};

use crate::served::{Served, moves, waits};

/// `Sump` holds 1.0, and `Mop` takes 0.5 a firing, one after another: with no
/// transition function, or with an inline one that does nothing.
fn puddle(function: bool) -> Net {
    let mut b = NetBuilder::new();
    let sump = b.quantitative_place::<f64>("Sump");
    b.seed_amount(sump, 1.0);
    let drip = sump.take(0.5).named("drip");
    if function {
        moves(&mut b, "Mop").amount_arc(drip);
    } else {
        b.transition_no_function("Mop")
            .auto_concurrency(9)
            .amount_arc(drip);
    }
    b.build().unwrap()
}

/// `puddle` as the subnet `Cellar`.
fn cellar(function: bool) -> Net {
    let mut b = NetBuilder::new();
    b.subnet_place("Cellar", puddle(function));
    b.build().unwrap()
}

/// `puddle` on a token of `Quay`, which `Sail` takes once the net inside has
/// nothing more to do.
fn quay(function: bool) -> Net {
    let mut b = NetBuilder::new();
    let quay = b.place_nested::<Net>("Quay");
    b.seed(quay, [puddle(function)]);
    b.transition(
        "Sail",
        (TakeArc::new(quay).named("ship"),),
        (),
        |_: Lent<Net>| {},
    )
    .inline();
    b.build().unwrap()
}

/// What each line tells: its name, inside `nested` or not, and an
/// `enabled`'s entries.
fn said(lines: &[Value]) -> Vec<String> {
    let of = |line: &Value| {
        let entries = &line["params"]["transitions"];
        match line["method"].as_str() {
            None if line["error"].is_null() => "answer".to_owned(),
            None => panic!("{line}"),
            Some("enabled") => format!("enabled {entries}"),
            Some(method) => method.to_owned(),
        }
    };
    let told = |line: &Value| match line["method"] == "nested" {
        true => format!("nested {}", of(&line["params"]["event"])),
        false => of(line),
    };
    lines.iter().map(told).collect()
}

/// The names of `said`, an `enabled`'s entries left out.
fn names(said: &[String]) -> Vec<&str> {
    let short = |each: &'_ String| each.find(" {").unwrap_or(each.len());
    said.iter().map(|each| &each[..short(each)]).collect()
}

/// `fire` with no name, until nothing is enabled inside, and a run to its
/// end tell the same lines as with an inline function.
#[test]
fn it_is_told_as_an_inline_function_s_firing_is() {
    for (net, build) in [
        ("a subnet", cellar as fn(bool) -> Net),
        ("a net a token carries", quay),
    ] {
        let told = |function: bool, requests: &[&str]| -> Vec<Vec<String>> {
            let mut served = Served::new(move || build(function));
            requests
                .iter()
                .map(|method| said(&served.ask(method, json!({}))))
                .collect()
        };
        for requests in [&["fire", "fire"][..], &["start"]] {
            assert_eq!(
                told(false, requests),
                told(true, requests),
                "{net}: {requests:?}"
            );
        }
    }
}

/// So is one that waited for its launch, launched there by address.
#[test]
fn so_is_a_reserved_one_launched_inside() {
    let told = |function: bool| {
        let mut served = Served::new(move || {
            let mut inner = NetBuilder::new();
            let sump = inner.quantitative_place::<f64>("Sump");
            inner.seed_amount(sump, 1.0);
            let drip = sump.take(0.5).named("drip");
            if function {
                waits(&mut inner, "Mop").amount_arc(drip);
            } else {
                inner
                    .transition_no_function("Mop")
                    .auto_concurrency(9)
                    .amount_arc(drip)
                    .waits_for_launch();
            }
            let mut b = NetBuilder::new();
            b.subnet_place("Cellar", inner.build().unwrap());
            b.build().unwrap()
        });
        served.ask("fire", json!({}));
        let there = json!({"transition": "Mop", "path": [{"place": "Cellar"}]});
        said(&served.ask("launch", there))
    };
    let lines = told(false);
    assert_eq!(names(&lines)[..2], ["nested launched", "nested landed"]);
    assert_eq!(lines, told(true));
}

/// The lines themselves, for a firing in a subnet.
#[test]
fn enabled_follows_its_landed_and_never_stands_before_it() {
    let mut served = Served::new(|| cellar(false));
    let told = said(&served.ask("fire", json!({})));
    assert_eq!(
        names(&told),
        [
            "nested launched",
            "nested landed",
            "nested enabled",
            "answer"
        ],
        "{told:#?}"
    );
}

/// The net around a carried one is never told that `Sail` waits for the
/// token whose net fired: nothing was in flight there when the call was over.
#[test]
fn the_net_around_is_not_told_that_a_token_was_waited_for() {
    let mut served = Served::new(|| quay(false));
    for method in ["fire", "fire"] {
        let told = said(&served.ask(method, json!({})));
        assert!(names(&told).contains(&"nested landed"), "{told:#?}");
        for each in told {
            let waited = r#""waiting_for_free_token":true"#;
            assert!(!each.contains(waited), "{each}");
        }
    }
}
