//! How often the key of a token whose net a request changes is asked, and of
//! what: once, as the request ends, of the net as it left it, whatever calls
//! of the library the request makes (`rules/nets-and-tokens.md` 9), the
//! innermost first. A key that fails is told once, by the request's answer
//! or, where that is an error of its own or the request only landed what
//! failed the key, by a `key_failed` notification (PROTOCOL.md §13.1). A started net asks before each launch that follows a
//! change, since it launches nothing after a key that failed. No test sleeps
//! or polls: the clock stands still.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use petritype::{Lent, Net, NetBuilder, PlaceId, TakeArc, Timing};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

use crate::gate;

use gate::{Gate, Wakes, settle};

/// What the key functions were asked, in order, and the places whose key
/// functions panic.
#[derive(Clone, Default)]
struct Shared(Arc<Mutex<(Vec<String>, Vec<&'static str>)>>);

impl Shared {
    fn within<R>(&self, f: impl FnOnce(&mut (Vec<String>, Vec<&'static str>)) -> R) -> R {
        f(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// What was asked since the last take, taken.
    fn asked(&self) -> Vec<String> {
        self.within(|(asked, _)| std::mem::take(asked))
    }

    /// The places whose key functions panic from now on.
    fn fail(&self, places: &[&'static str]) {
        self.within(|(_, fails)| fails.extend(places));
    }

    /// `net` in a place `name` of `b`, keyed by what is done inside it.
    fn carried(&self, b: &mut NetBuilder, name: &'static str, net: Net) {
        let place = b.place_nested::<Net>(name);
        let shared = self.clone();
        b.key(place, "done", move |net: &Net| {
            let found = done_in(net);
            let fails = shared.within(|(asked, fails)| {
                asked.push(format!("{name}({found})"));
                fails.contains(&name)
            });
            assert!(!fails, "the {name} key broke");
            i64::try_from(found).expect("a count")
        });
        b.seed(place, [net]);
    }
}

/// The tokens in `net`'s `Loaded` and `Packed` and in the nets in its `Bays`.
fn done_in(net: &Net) -> usize {
    let count = |name| net.place_named(name).map_or(0, |place| net.count(place));
    let inside = |bays: PlaceId| -> usize {
        net.tokens(bays)
            .map(|(token, _)| done_in(net.nested(bays, token).expect("a bay")[0].1))
            .sum()
    };
    count("Loaded") + count("Packed") + net.place_named("Bays").map_or(0, inside)
}

/// `Load` in `b`, inline, whose first try is declined and whose next is due
/// 5 seconds on, as is its deadline with `late`.
fn load(b: &mut NetBuilder, late: bool) {
    b.exposed();
    let crates = b.place::<u32>("Crates");
    let loaded = b.place::<u32>("Loaded");
    b.seed(crates, [1]);
    let calls = AtomicU32::new(0);
    let in_5_seconds = || Timing::after(Duration::from_secs(5));
    let mut load = b.transition(
        "Load",
        (TakeArc::new(crates).named("crate"),),
        (loaded.named("out"),),
        move |crate_: Lent<u32>| {
            if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                return Err(std::io::Error::other("declined"));
            }
            Ok((*crate_,))
        },
    );
    load.inline().tries(2).wait_between_tries(in_5_seconds());
    if late {
        load.net_time_deadline(in_5_seconds());
    }
}

/// How [`docks`] is built: `Pack` on a thread, the deadlines of [`load`],
/// `Ring` on a thread, held at a gate, and the whole as the subnet of a net
/// around it.
#[derive(Clone, Default)]
struct Built {
    threaded: bool,
    late: bool,
    gate: Option<Gate>,
    in_a_subnet: bool,
}

/// A net whose `Docks` holds a dock whose `Bays` holds a bay, both keyed,
/// with a `Load` in each, a `Pack` in the bay that waits for its launch, and
/// `Ring` in the net itself.
fn docks(shared: &Shared, built: &Built) -> Net {
    let mut b = NetBuilder::new();
    load(&mut b, built.late);
    let boxes = b.place::<u32>("Boxes");
    let packed = b.place::<u32>("Packed");
    b.seed(boxes, [1]);
    let mut pack = b.transition(
        "Pack",
        (TakeArc::new(boxes).named("box"),),
        (packed.named("out"),),
        |each: Lent<u32>| (*each,),
    );
    pack.waits_for_launch();
    if !built.threaded {
        pack.inline();
    }
    let bay = b.build().expect("a bay");
    let mut b = NetBuilder::new();
    load(&mut b, built.late);
    shared.carried(&mut b, "Bays", bay);
    let mut dock = b.build().expect("a dock");
    dock.check_kept_answers(false);
    let mut b = NetBuilder::new();
    b.exposed();
    shared.carried(&mut b, "Docks", dock);
    let bells = b.place::<u32>("Bells");
    b.seed(bells, [1]);
    let gate = built.gate.clone();
    let inline = gate.is_none();
    let mut ring = b.transition(
        "Ring",
        (TakeArc::new(bells).named("bell"),),
        (),
        move |_: Lent<u32>| {
            if let Some(gate) = &gate {
                gate.pass();
            }
        },
    );
    if inline {
        ring.inline();
    }
    let ring = ring.id();
    let mut net = b.build().expect("docks");
    net.check_kept_answers(false);
    // Off until `Load` and `Pack` are begun.
    net.switch_off(ring).expect("declared");
    if built.in_a_subnet {
        let mut b = NetBuilder::new();
        b.exposed();
        b.subnet_place("Harbour", net);
        net = b.build().expect("a sea");
        net.check_kept_answers(false);
    }
    net
}

struct H {
    owner: Owner,
    wakes: Wakes,
    shared: Shared,
    /// The bay, as the wire names it.
    bay: String,
}

impl H {
    /// [`docks`] loaded, `Load` between tries in the dock and in the bay,
    /// and `Pack` reserved; with `due`, the tries due. A net loaded after it
    /// records what it asks nowhere.
    fn loaded(built: Built, due: bool) -> H {
        let shared = Shared::default();
        let (first, builds, how) = (shared.clone(), AtomicU32::new(0), built.clone());
        let entry = NetEntry::new("docks", move |_: &Params| {
            Ok(match builds.fetch_add(1, Ordering::SeqCst) {
                0 => docks(&first, &how),
                _ => docks(&Shared::default(), &how),
            })
        });
        let mut owner = Owner::new(vec![entry], Default::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        let mut h = H {
            owner,
            wakes,
            shared,
            bay: String::new(),
        };
        let clock = json!({"kind": "simulated", "start": "2030-01-01T00:00:00.000Z"});
        h.send(
            "load",
            json!({"net": "docks", "threads": 2, "clock": clock}),
        );
        for _ in 0..3 {
            h.send("fire", json!({}));
        }
        if !built.in_a_subnet {
            h.send("switch_on", json!({"transition": "Ring"}));
        }
        let mut at = json!({});
        if built.in_a_subnet {
            let state = h.send("get_state", at);
            let harbour = &state.last().unwrap()["result"]["marking"]["places"]["Harbour"];
            at = json!({"nested_id": harbour["subnet"]["nested_id"]});
        }
        for place in ["Docks", "Bays"] {
            let state = h.send("get_state", at);
            let places = &state.last().unwrap()["result"]["marking"]["places"];
            at = json!({"nested_id": places[place]["tokens"][0]["nets"][0]["nested_id"]});
        }
        h.bay = at["nested_id"].as_str().expect("the bay").to_owned();
        if due {
            h.send("advance", json!({"by": 5}));
        }
        h.shared.asked();
        h
    }

    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        let input = Input::Request(Request {
            id: "1".into(),
            method: method.into(),
            params,
        });
        settle(&mut self.owner, &self.wakes, input, false)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
                Outgoing::Exit => None,
            })
            .collect()
    }

    /// A request of `Pack`, in the bay.
    fn pack(&mut self, method: &str) -> Vec<Value> {
        let bay = self.bay.clone();
        self.send(method, json!({"transition": "Pack", "nested_id": bay}))
    }
}

/// Where `lines` tell a key that failed, in order, and the place of the key
/// each names: `answer`, or the method of the line.
fn keys_told(lines: &[Value]) -> Vec<(String, String)> {
    lines
        .iter()
        .filter_map(|line| {
            let (by, body) = match line["method"].as_str() {
                None => ("answer", &line["error"]),
                Some(method) => (method, &line["params"]),
            };
            let place = body.get("data")?.get("place")?.as_str()?;
            Some((by.to_owned(), place.to_owned()))
        })
        .collect()
}

/// What `asked` is of, `Bays` and `Docks` holding so many done.
fn once(bays: usize, docks: usize) -> [String; 2] {
    [format!("Bays({bays})"), format!("Docks({docks})")]
}

/// One request, and what it leaves done in the bay and in the dock.
type Case = (
    &'static str,
    fn(&mut H) -> Vec<Value>,
    Built,
    bool,
    [usize; 2],
);

/// The tries due in the dock and in the bay launch and land first, whatever
/// the request does then: the dock is asked once, after the bay, though it
/// changed first. A `launch` and a `cancel` in the bay reach it by calls of
/// their own, and the firing a `launch` puts on a thread there is in flight as
/// the request ends.
#[test]
fn a_request_asks_each_key_once_as_it_ends() {
    let threaded = || Built {
        threaded: true,
        ..Built::default()
    };
    let in_a_subnet = || Built {
        in_a_subnet: true,
        ..Built::default()
    };
    let cases: [Case; 10] = [
        (
            "a fire",
            |h| h.send("fire", json!({})),
            Built::default(),
            true,
            [1, 2],
        ),
        (
            "a named fire",
            |h| h.send("fire", json!({"transition": "Ring"})),
            Built::default(),
            true,
            [1, 2],
        ),
        (
            "a step",
            |h| h.send("step", json!({})),
            Built::default(),
            true,
            [1, 2],
        ),
        (
            "a launch",
            |h| h.pack("launch"),
            Built::default(),
            true,
            [2, 3],
        ),
        (
            "a launch on a thread",
            |h| h.pack("launch"),
            threaded(),
            true,
            [1, 2],
        ),
        (
            "a launch on a thread, nothing due",
            |h| h.pack("launch"),
            threaded(),
            false,
            [0, 0],
        ),
        (
            "a cancel",
            |h| h.pack("cancel"),
            Built::default(),
            true,
            [1, 2],
        ),
        (
            "a cancel, nothing due",
            |h| h.pack("cancel"),
            Built::default(),
            false,
            [0, 0],
        ),
        (
            "a launch in a subnet",
            |h| h.pack("launch"),
            in_a_subnet(),
            true,
            [2, 3],
        ),
        (
            "a cancel in a subnet",
            |h| h.pack("cancel"),
            in_a_subnet(),
            true,
            [1, 2],
        ),
    ];
    for (name, request, built, due, [bays, docks]) in cases {
        for (fails, first) in [
            (&[][..], None),
            (&["Bays", "Docks"], Some("Bays")),
            (&["Docks"], Some("Docks")),
        ] {
            let case = format!("{name}, {fails:?} failing");
            let mut h = H::loaded(built.clone(), due);
            h.shared.fail(fails);
            let lines = request(&mut h);
            assert_eq!(h.shared.asked(), once(bays, docks), "{case}");
            // A request that only launched the tries due left the change to
            // a notification, and has its result (PROTOCOL.md §13.1).
            let own = name.starts_with("a launch") || name.starts_with("a cancel");
            let by = if own { "answer" } else { "key_failed" };
            let told: Vec<_> = first
                .map(|place| (by.to_owned(), place.to_owned()))
                .into_iter()
                .collect();
            assert_eq!(keys_told(&lines), told, "{case}: {lines:#?}");
            let answer = lines.last().expect("an answer");
            let error = first
                .filter(|_| own)
                .map_or(Value::Null, |_| json!("key_failed"));
            assert_eq!(answer["error"]["code"], error, "{case}: {answer}");
        }
    }
}

/// What a refused `launch` landed first is its change all the same: the
/// answer is the refusal, after the one `key_failed` notification.
#[test]
fn a_refused_request_tells_the_key_its_change_failed_once() {
    let mut h = H::loaded(Built::default(), true);
    h.shared.fail(&["Bays", "Docks"]);
    let bay = h.bay.clone();
    let lines = h.send("launch", json!({"transition": "Load", "nested_id": bay}));
    assert_eq!(h.shared.asked(), once(1, 2));
    assert_eq!(
        keys_told(&lines),
        [("key_failed".to_owned(), "Bays".to_owned())]
    );
    let answer = lines.last().expect("an answer");
    assert_eq!(answer["error"]["code"], "not_reserved", "{answer}");
}

/// A started net asks once each due try has landed, before the next
/// launches, and launches none after a key that failed.
#[test]
fn a_started_net_asks_before_each_launch_that_follows_a_change() {
    let mut h = H::loaded(Built::default(), true);
    h.send("start", json!({}));
    assert_eq!(h.shared.asked(), ["Docks(1)", "Bays(1)", "Docks(2)"]);

    let mut h = H::loaded(Built::default(), true);
    h.shared.fail(&["Docks"]);
    let lines = h.send("start", json!({}));
    assert_eq!(h.shared.asked(), ["Docks(1)"]);
    assert_eq!(
        keys_told(&lines),
        [("execution_stopped".to_owned(), "Docks".to_owned())]
    );
}

/// A `reset` and a `load` end what waits in the net they replace: each
/// `Load` fails by its deadline and `Pack` is cancelled, and each key is
/// asked once for them all. One that fails is told once, before `reloaded`,
/// by a notification, in a running net too, whose run ends first
/// (PROTOCOL.md §6.3).
#[test]
fn a_reset_and_a_load_ask_each_key_of_the_net_they_replace_once() {
    for (request, params) in [("reset", json!({})), ("load", json!({"net": "docks"}))] {
        for running in [false, true] {
            for fails in [&[][..], &["Bays", "Docks"]] {
                let case = format!("{request}, running {running}, {fails:?} failing");
                let gate = running.then(Gate::new);
                let built = Built {
                    late: !running,
                    gate: gate.clone(),
                    ..Built::default()
                };
                let mut h = H::loaded(built, !running);
                if running {
                    h.send("start", json!({}));
                    h.shared.asked();
                }
                h.shared.fail(fails);
                let lines = h.send(request, params.clone());
                if let Some(gate) = gate {
                    gate.open();
                }
                assert_eq!(h.shared.asked(), once(0, 0), "{case}");
                let told: Vec<_> = fails
                    .first()
                    .map(|place| ("key_failed".to_owned(), (*place).to_owned()))
                    .into_iter()
                    .collect();
                assert_eq!(keys_told(&lines), told, "{case}: {lines:#?}");
                let failed = lines
                    .iter()
                    .filter(|line| line["params"]["event"]["method"] == "failed")
                    .count();
                assert_eq!(failed, 3, "{case}: each Load, and Pack");
                let methods: Vec<&Value> = lines.iter().map(|line| &line["method"]).collect();
                assert_eq!(
                    methods[methods.len() - 2..],
                    [&json!("reloaded"), &Value::Null],
                    "{case}"
                );
            }
        }
    }
}
