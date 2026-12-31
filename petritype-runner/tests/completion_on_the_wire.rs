//! Completion criteria and the key `completed` on the wire
//! (`rules/nets-inside-nets.md` 25, PROTOCOL.md §5.1 to §5.3, §7.2 and §13): the
//! topology gives each criterion, a state lists the key and gives it with each token
//! only at a place where an arc of the net filters on it, and the state of a
//! transition names a criterion that could not be judged, and a token whose nets
//! declare none. Every function is inline.

use std::time::Duration;

use petritype::{Filter, Lent, Net, NetBuilder, TakeArc};
use petritype_runner::protocol::{Request, Topology};
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

type Made = Result<Net, LoadError>;

fn exposed() -> NetBuilder {
    let mut b = NetBuilder::new();
    b.exposed();
    b
}

/// A van with four parcels delivered and these marks on those returned, completed
/// while none is lost, where `goal`.
fn van(delivered: usize, returned: &[&str], goal: bool) -> Made {
    let mut b = exposed();
    let to_deliver = b.place::<String>("To deliver");
    let done = b.place::<String>("Delivered");
    let back = b.place::<String>("Returned");
    for place in [to_deliver, done, back] {
        b.serializable(place);
        b.key(place, "mark", String::clone);
    }
    b.seed(done, vec![String::new(); delivered]);
    b.seed(back, returned.iter().map(|mark| (*mark).to_owned()));
    if goal {
        b.completion_criterion(done).at_least(4);
        b.completion_criterion(to_deliver).at_most(0);
        b.completion_criterion(back)
            .at_most(0)
            .filter(Filter::function("is lost", |mark: &String| match &**mark {
                "smudged" => panic!("the label cannot be read"),
                mark => mark == "lost",
            }));
    }
    Ok(b.build()?)
}

/// A depot with `vans`, whose `Park` takes a completed one, with what `more` declares.
fn depot(
    vans: Vec<Net>,
    more: impl FnOnce(&mut NetBuilder, petritype::PlaceRef<Net>) -> Result<(), LoadError>,
) -> Made {
    let mut b = exposed();
    let place = b.place_nested::<Net>("Vans");
    b.seed(place, vans);
    b.transition(
        "Park",
        (TakeArc::new(place)
            .filter(Filter::equal("completed", true))
            .named("van"),),
        (),
        |_: Lent<Net>| (),
    )
    .inline();
    more(&mut b, place)?;
    Ok(b.build()?)
}

struct H(Owner);

impl H {
    fn of(net: impl Fn() -> Made + Send + Sync + 'static) -> H {
        let nets = vec![NetEntry::new("a net", move |_: &Params| net())];
        let limit = Duration::from_secs(30);
        let mut h = H(Owner::new(nets, Default::default(), limit));
        let loaded = h.ask("load", json!({"net": "a net"}));
        assert_eq!(loaded["result"]["status"], "loaded");
        h
    }

    /// Every line written for a request.
    fn lines(&mut self, method: &str, params: Value) -> Vec<Value> {
        let request = Request {
            id: "1".into(),
            method: method.into(),
            params,
        };
        let written = self.0.handle(Input::Request(request));
        let lines = written.into_iter().filter_map(|outgoing| match outgoing {
            Outgoing::Line(line) => Some(serde_json::from_str::<Value>(&line).unwrap()),
            Outgoing::Exit => None,
        });
        lines.collect()
    }

    /// The answer to a request.
    fn ask(&mut self, method: &str, params: Value) -> Value {
        let mut lines = self.lines(method, params).into_iter();
        lines.rfind(|line| line["id"] == "1").expect("an answer")
    }

    fn state(&mut self) -> Value {
        self.ask("get_state", json!({}))["result"].clone()
    }
}

fn van_and_trailer() -> Made {
    let mut t = exposed();
    let hold = t.place::<String>("Hold");
    t.port(hold);
    t.key(hold, "mark", String::clone);
    let fuel = t.quantitative_place::<f64>("Fuel");
    t.port(fuel);
    let trailer = t.build()?;
    let mut b = exposed();
    let delivered = b.place::<String>("Delivered");
    b.key(delivered, "mark", String::clone);
    let trailer = b.subnet_place("Trailer", trailer);
    let hold = b.port_of::<String>(trailer, "Hold");
    let fuel = b.quantitative_port_of::<f64>(trailer, "Fuel");
    let tank = b.quantitative_place::<f64>("Tank");
    let boxes = b.quantitative_place::<i64>("Boxes");
    b.completion_criterion(delivered).at_least(4).at_most(9);
    b.completion_criterion(hold)
        .at_most(0)
        .filter(Filter::function("is lost", |mark: &String| mark == "lost"));
    b.completion_criterion(tank).at_least(10.0);
    b.completion_criterion(delivered)
        .at_most(1)
        .filter(Filter::equal("mark", "late"));
    b.completion_criterion(fuel).at_most(2.0);
    b.completion_criterion(boxes).at_least(-3);
    Ok(b.build()?)
}

#[test]
fn the_topology_gives_the_criteria() {
    let topology = H::of(van_and_trailer).state()["topology"].clone();
    // As text, which tells 10.0 from 10 and gives the order of the fields.
    let each = topology["completion_criteria"].as_array().unwrap();
    let each: Vec<String> = each.iter().map(ToString::to_string).collect();
    let expected = [
        json!({"place": "Delivered", "at_least": 4, "at_most": 9}),
        json!({"place": "Trailer", "port": "Hold", "at_most": 0, "filter": {"function": "is lost"}}),
        json!({"place": "Tank", "at_least": 10.0}),
        json!({"place": "Delivered", "at_most": 1,
               "filter": {"function": "equal", "key": "mark", "value": "late"}}),
        json!({"place": "Trailer", "port": "Fuel", "at_most": 2.0}),
        json!({"place": "Boxes", "at_least": -3}),
    ];
    assert_eq!(each, expected.map(|criterion| criterion.to_string()));
    // Read back, and written again, it is the same.
    let read: Topology = serde_json::from_value(topology.clone()).unwrap();
    assert_eq!(serde_json::to_value(&read).unwrap(), topology);

    let plain = H::of(|| van(4, &[], false)).state();
    assert!(plain["topology"].get("completion_criteria").is_none());
}

#[test]
fn a_topology_whose_criteria_no_net_declares_is_refused() {
    let mut topology = H::of(van_and_trailer).state()["topology"].clone();
    topology["completion_criteria"] = json!([
        {"place": "Delivered"},
        {"place": "Delivered", "at_least": 5, "at_most": 2},
        {"place": "Delivered", "at_least": -1},
        {"place": "Delivered", "at_most": 2.5},
        {"place": "Boxes", "at_least": 1.5},
        {"place": "Trailer", "port": "Fuel", "at_most": 2, "filter": {"function": "is lost"}},
        {"place": "Tank", "at_least": 3, "at_most": 1},
    ]);
    let refused = serde_json::from_value::<Topology>(topology).unwrap_err();
    let on = "completion criterion on ";
    let told = refused.to_string();
    let expected = [
        "\"Delivered\" declares neither at_least nor at_most; declare one of them, or both",
        "\"Delivered\" has at_least 5 above its at_most 2, so no number meets it",
        "\"Delivered\" has at_least -1; a number of tokens is 0 or more",
        "\"Delivered\" has at_most 2.5; a number of tokens is a whole number",
        "\"Boxes\": its at_least is 1.5, ",
        "port \"Fuel\" of \"Trailer\" has a filter, but a quantitative place holds an amount and no \
         tokens for it to choose among",
        "\"Tank\" has at_least 3.0 above its at_most 1.0, so no number meets it",
    ];
    let mut faults = told.split("; also, ");
    for expected in expected {
        let fault = faults.next().unwrap_or_default();
        assert!(fault.starts_with(&format!("{on}{expected}")), "{told}");
    }
}

/// The key of each token of `Vans`, as its state gives it.
fn shown(state: &Value) -> Vec<Value> {
    let tokens = state["marking"]["places"]["Vans"]["tokens"].as_array();
    tokens
        .unwrap()
        .iter()
        .map(|token| token["keys"].clone())
        .collect()
}

#[test]
fn a_state_shows_the_key_completed_only_where_an_arc_filters_on_it() {
    let mut h = H::of(|| {
        let vans = vec![van(4, &[], true)?, van(0, &[], true)?, van(4, &[], false)?];
        depot(vans, |b, _| {
            let shed = b.place_nested::<Net>("Shed");
            b.seed(shed, [van(4, &[], true)?]);
            b.completion_criterion(shed)
                .at_least(1)
                .filter(Filter::equal("completed", true));
            Ok(())
        })
    });
    let state = h.state();
    let places = state["topology"]["places"].as_array().unwrap();
    let listed = json!([{"name": "completed", "kind": "boolean", "optional": true}]);
    assert_eq!(places[0]["keys"], listed);
    assert!(places[1].get("keys").is_none());
    assert_eq!(
        shown(&state),
        [
            json!({"completed": true}),
            json!({"completed": false}),
            json!({})
        ]
    );
    let shed = &state["marking"]["places"]["Shed"]["tokens"][0];
    assert!(shed.get("keys").is_none());

    let asks = json!({"function": "equal", "key": "completed", "value": true});
    let found = h.ask("query", json!({"filter": asks}));
    let found: Vec<&Value> = found["result"]["matches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|each| &each["place"])
        .collect();
    assert_eq!(found, ["Vans", "Shed"]);
    let values = h.ask("distinct", json!({"key": "completed"}));
    assert_eq!(values["result"]["values"], json!([true, false]));
}

/// The `added`, `removed` and `hidden` lines of the loaded net's own.
fn told(lines: &[Value]) -> Vec<(String, Value)> {
    let own = lines.iter().filter(|line| {
        let method = line["method"].as_str().unwrap_or_default();
        ["added", "removed", "hidden"].contains(&method)
            && line["params"].get("nested_id").is_none()
    });
    own.map(|line| {
        let method = line["method"].as_str().unwrap().to_owned();
        (method, line["params"]["id"].clone())
    })
    .collect()
}

/// A depot whose vans deliver what is put into `To deliver`, and have a key of the
/// depot's own, `waiting`: whether more than one parcel waits there. `Arrive` brings
/// another van.
fn depot_that_waits() -> Made {
    let delivering = || {
        let mut b = exposed();
        let to_deliver = b.place::<String>("To deliver");
        b.serializable(to_deliver);
        b.transition(
            "Deliver",
            (TakeArc::new(to_deliver).named("parcel"),),
            (),
            |_: Lent<String>| (),
        );
        b.completion_criterion(to_deliver).at_most(0);
        b.build()
    };
    let (first, second) = (delivering()?, delivering()?);
    depot(vec![first], |b, vans| {
        b.key(vans, "waiting", |van: &Net| {
            let on = van.place_named("To deliver").unwrap();
            van.count(on) > 1
        });
        let road = b.place_nested::<Net>("Road");
        b.seed(road, [second]);
        b.transition(
            "Arrive",
            (TakeArc::new(road).named("van"),),
            (vans.named("van").passing_on("van"),),
            |van: Lent<Net>| (van.pass_on(),),
        )
        .inline();
        Ok(())
    })
}

/// A token that comes into a view, or goes out of it, because one of the library's keys
/// has turned is told by no line, and each read lists what matches as it is answered
/// (PROTOCOL.md §13.4). One that a key of the net's own takes out of the view is told.
#[test]
fn no_line_tells_that_one_of_the_library_s_keys_has_turned() {
    let is_true = |key| json!({"function": "equal", "key": key, "value": true});
    for (part, stays) in [
        (is_true("completed"), false),
        (is_true("quiescent"), false),
        (json!({"function": "present", "key": "completed"}), true),
    ] {
        let mut h = H::of(depot_that_waits);
        let calm = json!({"function": "equal", "key": "waiting", "value": false});
        let asks = json!({"function": "all_of", "filters": [part, calm]});
        h.ask("set_filter", json!({"filter": asks}));
        // The second van arrives once the view is set.
        h.ask("fire", json!({"transition": "Arrive", "wait": true}));
        let page = h.ask("get_place_tokens", json!({"place": "Vans"}));
        let ids: Vec<Value> = page["result"]["tokens"]
            .as_array()
            .unwrap()
            .iter()
            .map(|token| token["id"].clone())
            .collect();
        assert_eq!(ids.len(), 2, "{part}");
        for (at, id) in ids.iter().enumerate() {
            let path = json!([{"place": "Vans", "token": id, "net": ""}]);
            let to = json!({"path": path, "place": "To deliver", "token": "a book"});
            assert_eq!(told(&h.lines("inject", to.clone())), [], "{part}");
            let page = h.ask("get_place_tokens", json!({"place": "Vans"}));
            let left = if stays { 2 - at } else { 1 - at };
            assert_eq!(page["result"]["matching"], left, "{part}");
            // With a second parcel the van waits.
            let expected = stays.then(|| ("removed".to_owned(), id.clone()));
            let expected: Vec<_> = expected.into_iter().collect();
            assert_eq!(told(&h.lines("inject", to)), expected, "{part}");
        }
    }
}

#[test]
fn the_wire_names_a_criterion_that_could_not_be_judged() {
    let mut h = H::of(|| depot(vec![van(4, &["smudged"], true)?], |_, _| Ok(())));
    let state = h.state();
    let token = &state["marking"]["places"]["Vans"]["tokens"][0];
    let id = &token["id"];
    assert_eq!(
        state["transitions"]["Park"]["failure_inside"],
        json!({
            "key": "completed", "place": "Vans", "token": id,
            "path": [{"place": "Vans", "token": id, "net": ""}],
            "nested_id": token["nets"][0]["nested_id"], "criterion": {"place": "Returned"},
            "error_type": "panic", "message": "the label cannot be read",
        })
    );
    let refused = h.ask("fire", json!({"transition": "Park"}));
    assert_eq!(refused["error"]["code"], "not_enabled");
    let ending = format!(
        "; key \"completed\" of token {} at place \"Vans\" is false because the completion \
         criterion on \"Returned\" in its net could not be judged: panicked: the label cannot be \
         read",
        id.as_str().unwrap()
    );
    let words = refused["error"]["message"].as_str().unwrap();
    assert!(words.ends_with(&ending), "{words}");
}

#[test]
fn the_wire_tells_that_the_key_is_absent() {
    let mut h = H::of(|| depot(vec![van(4, &[], false)?], |_, _| Ok(())));
    let state = h.state();
    let id = &state["marking"]["places"]["Vans"]["tokens"][0]["id"];
    let park = &state["transitions"]["Park"];
    let absent = json!({"place": "Vans", "id": id});
    assert_eq!(park["no_completion_criteria"], absent);
    assert!(park.get("failure_inside").is_none());
    let refused = h.ask("fire", json!({"transition": "Park"}));
    assert_eq!(refused["error"]["code"], "not_enabled");
    let words = refused["error"]["message"].as_str().unwrap();
    let ending = format!(
        "; key \"completed\" of token {} at place \"Vans\" is absent: its nets declare no \
         completion criteria",
        id.as_str().unwrap()
    );
    assert!(words.ends_with(&ending), "{words}");
}

#[test]
fn an_enabled_line_tells_that_the_key_is_absent() {
    let mut h = H::of(|| {
        depot(Vec::new(), |b, vans| {
            let road = b.place_nested::<Net>("Road");
            b.autonomous(road, false);
            b.seed(road, [van(4, &[], false)?]);
            b.transition(
                "Arrive",
                (TakeArc::new(road).named("van"),),
                (vans.named("van").passing_on("van"),),
                |van: Lent<Net>| (van.pass_on(),),
            )
            .inline();
            Ok(())
        })
    });
    let before = h.state();
    let park = &before["transitions"]["Park"];
    assert!(park.get("no_completion_criteria").is_none());
    let lines = h.lines("fire", json!({"transition": "Arrive"}));
    let entries: Vec<&Value> = lines
        .iter()
        .filter(|line| line["method"] == "enabled")
        .filter_map(|line| line["params"]["transitions"].get("Park"))
        .collect();
    assert_eq!(entries.len(), 1, "{lines:?}");
    let absent = &entries[0]["no_completion_criteria"];
    assert_eq!(absent["place"], "Vans");
    assert_eq!(entries[0]["enabling_degree"], 0);
}
