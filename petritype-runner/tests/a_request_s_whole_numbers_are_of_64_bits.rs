//! A whole number in a request that 64 bits cannot hold is refused as
//! `invalid_params`, its field named, as one below its least is (PROTOCOL.md
//! §6): the pages of `get_place_tokens`, `get_log`, `get_state` and `query`,
//! and `load`'s `threads`.

use petritype::NetBuilder;
use serde_json::{Value, json};

use crate::served::{Served, error, result};

/// Each page, with the params it needs beside it.
const PAGES: [(&str, &str, &str); 6] = [
    ("get_place_tokens", r#""place": "In", "#, "limit"),
    ("get_place_tokens", r#""place": "In", "#, "offset"),
    ("get_log", "", "after"),
    ("get_log", "", "limit"),
    ("get_state", "", "token_limit"),
    ("query", "", "token_limit"),
];

fn ferry() -> Served {
    Served::new(|| {
        let mut b = NetBuilder::new();
        let place = b.place::<u32>("In");
        b.seed(place, [1, 2]);
        b.build().expect("a ferry")
    })
}

/// The lines of a request of `method` with `params`, as its text.
fn ask(net: &mut Served, method: &str, params: &str) -> Vec<Value> {
    net.line(&format!(
        r#"{{"id": "1", "method": {method:?}, "params": {{{params}}}}}"#
    ))
}

#[test]
fn a_page_past_64_bits_is_refused_and_the_largest_of_64_bits_is_taken() {
    let mut net = ferry();
    for (method, beside, field) in PAGES {
        for number in ["18446744073709551616", "1e300", "-1"] {
            let lines = ask(&mut net, method, &format!("{beside}{field:?}: {number}"));
            let refused = error(&lines);
            assert_eq!(refused["code"], "invalid_params", "{method} {number}");
            assert_eq!(
                refused["message"],
                format!("{field:?} must be a non-negative integer"),
                "{method} {number}"
            );
        }
        let largest = format!("{beside}{field:?}: 18446744073709551615");
        result(&ask(&mut net, method, &largest));
    }
}

#[test]
fn a_thread_limit_past_64_bits_is_refused_and_the_net_loaded_stands() {
    let mut net = ferry();
    let load = |net: &mut Served, threads: &str| {
        ask(
            net,
            "load",
            &format!(r#""net": "net", "threads": {threads}"#),
        )
    };
    let lines = load(&mut net, "18446744073709551616");
    assert_eq!(error(&lines)["code"], "invalid_params");
    let words = error(&lines)["message"].as_str().expect("words").to_owned();
    assert!(words.starts_with("\"threads\" is a whole number of threads, 1 or more, not "));
    let limit = net.state()["threads"]["limit"].clone();
    result(&load(&mut net, "18446744073709551615"));
    assert_ne!(net.state()["threads"]["limit"], limit);
    assert_eq!(net.state()["threads"]["limit"], json!(u64::MAX));
}
