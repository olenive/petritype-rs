//! What reading a saved file refuses, and what it keeps:
//! a value no model, log or record could have written is refused with
//! where it was, rather than read into a state the lookups and the replays
//! cannot stand on; and a file an earlier version wrote, which its own
//! slips left a little untidy, still reads, tidied.

#![cfg(feature = "serde")]

use std::num::NonZeroUsize;
use std::sync::{Mutex, mpsc};
use std::time::Duration;

use petritype::style::Rgb;
use petritype::{
    Does, FiringId, InputToken, Launch, Lent, Net, NetBuilder, Outcome, PlaceId, TakeArc, TokenId,
    TransitionId,
};
use petritype_activity::{
    Activity, ActivitySettings, Delta, Entry, EventLog, Grid, Logged, Look, Record, Recorder,
    Roster, Standing, TransitionDelta,
};
use petritype_layout::Layout;
use serde_json::{Value, json};

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// `In -> Go -> Out`, laid out, and a record of three frames of it, one
/// bin each.
fn record() -> Record {
    let mut b = NetBuilder::new();
    let input = b.place::<u32>("In");
    let out = b.place::<u32>("Out");
    b.seed(input, [1, 2]);
    b.transition(
        "Go",
        (TakeArc::new(input).named("input"),),
        (out.named("out").passing_on("input"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    let mut net = b.build().expect("the net builds");
    net.record_events(true);
    let mut layout = Layout::default();
    layout.compute(&net);
    let grid = Grid::from_layout(&layout, &net.topology());
    let mut live = Activity::from_net(&net, ActivitySettings::default());
    let mut recorder = Recorder::new(ms(100), None, None);
    for _ in 0..3 {
        let fired = net.fire_with(None, Launch::WAIT).expect("a step");
        assert!(fired.is_none_or(|firing| firing.outcome().is_some_and(Outcome::landed)));
        for event in net.drain_events() {
            live.apply(&event);
        }
        live.tick(ms(100));
        recorder.observe(live.take_delta(), ms(100));
    }
    recorder.record(&grid, Some(live.settings()))
}

fn as_value(record: &Record) -> Value {
    let mut text = Vec::new();
    record.write_json(&mut text).expect("it writes");
    serde_json::from_slice(&text).expect("JSON")
}

fn read_record(value: &Value) -> std::io::Result<Record> {
    Record::read_json(value.to_string().as_bytes())
}

#[test]
fn a_fill_written_any_way_but_rrggbb_is_refused() {
    let read = |text: &str| serde_json::from_str::<Look>(text);
    assert_eq!(
        read(r##"{"label":"car","fill":"#c81e28"}"##)
            .expect("a fill")
            .fill,
        Some(Rgb(200, 30, 40))
    );
    assert_eq!(read(r#"{"label":"car"}"#).expect("no fill").fill, None);
    assert_eq!(
        read(r#"{"label":"car","fill":null}"#).expect("none").fill,
        None
    );
    for bad in ["red", "#12345", "c81e28", "#c81e2g", ""] {
        let text = json!({"label": "car", "fill": bad}).to_string();
        let error = read(&text).expect_err(bad).to_string();
        assert!(error.contains("#rrggbb"), "{bad}: {error}");
    }
}

#[test]
fn settings_refuse_a_number_that_is_negative_or_not_finite() {
    let read = |text: &str| serde_json::from_str::<ActivitySettings>(text);
    let layer = |jump: &str| {
        format!(
            r#"{{"pulse": {{"jump": {jump}, "clock": "wall", "half_life_secs": 0.3, "half_life_firings": 3}}}}"#
        )
    };
    for bad in [
        r#"{"flow_gain": -0.25}"#.to_owned(),
        r#"{"stale_half_life_secs": -1}"#.to_owned(),
        r#"{"stale_floor": -0.5}"#.to_owned(),
        r#"{"count_cap": -16}"#.to_owned(),
        layer("-1"),
        // An `f32` cannot hold 1e39: it reads as infinite.
        layer("1e39"),
    ] {
        let error = read(&bad).expect_err(&bad).to_string();
        assert!(
            error.contains("finite number of zero or more"),
            "{bad}: {error}"
        );
    }
    assert_eq!(
        read(r#"{"stale_half_life_secs": null}"#)
            .expect("no dim")
            .stale_half_life_secs,
        None
    );
    assert_eq!(read(r#"{"half_count": 0}"#).expect("zero").half_count, 0.0);
    assert!(read(&layer("0.5")).is_ok());
    let defaults = serde_json::to_string(&ActivitySettings::default()).expect("they write");
    assert_eq!(
        read(&defaults).expect("they read"),
        ActivitySettings::default()
    );
}

#[test]
fn a_delta_refuses_a_time_in_flight_below_zero() {
    let read = |text: &str| serde_json::from_str::<TransitionDelta>(text);
    assert!(read(r#"{"in_flight_ms": -1.0}"#).is_err());
    assert_eq!(
        read(r#"{"in_flight_ms": 2.5}"#)
            .expect("a time")
            .in_flight_ms,
        2.5
    );
    assert!(
        serde_json::from_str::<Delta>(r#"{"transitions": {"0": {"in_flight_ms": -3}}}"#).is_err()
    );
}

#[test]
fn a_record_refuses_a_bin_width_of_zero() {
    let mut value = as_value(&record());
    assert_eq!(value["bin_width_ms"], 100);
    value["bin_width_ms"] = json!(1);
    assert!(read_record(&value).is_ok());
    value["bin_width_ms"] = json!(0);
    let error = read_record(&value).expect_err("no width").to_string();
    assert!(error.contains("at least 1 ms"), "{error}");
}

#[test]
fn a_grid_too_large_to_draw_is_refused_whatever_its_size() {
    let good = as_value(&record());
    let back = read_record(&good).expect("the record reads");
    assert_eq!(back, record());
    // Columns times rows past a `u64`, past the cap, and at the cap's
    // square root plus one on each side.
    for (columns, rows) in [(1_u64 << 40, 1_u64 << 40), (3000, 3000), (2049, 2049)] {
        let mut value = good.clone();
        value["grid"]["columns"] = json!(columns);
        value["grid"]["rows"] = json!(rows);
        let error = read_record(&value).expect_err("too large").to_string();
        assert!(error.contains("positions"), "{columns} by {rows}: {error}");
    }
    assert_eq!(Grid::MAX_POSITIONS, 2048 * 2048);
}

#[test]
fn a_record_whose_grid_names_a_large_id_replays_on_a_model_as_small_as_its_cells() {
    let mut value = as_value(&record());
    // The grid's first cell, `In`, renamed to an id far past the others.
    let node = value["grid"]["cells"][0]["node"]
        .as_object_mut()
        .expect("a node");
    assert_eq!(node.get("place"), Some(&json!(0)));
    node.insert("place".to_owned(), json!(1_000_000));
    let record = read_record(&value).expect("a sparse grid reads");
    let model = record.model(ActivitySettings::default());
    assert_eq!(
        (model.place_count(), model.transition_count()),
        (2, 1),
        "a slot for each cell, and none for the ids between"
    );
    assert_eq!(model.place_named("In"), Some(PlaceId::new(1_000_000)));
    assert_eq!(model.place(PlaceId::new(0)), None);
    let mut replay = record.replay(ActivitySettings::default());
    while replay.next_bin().is_some() {}
    assert_eq!(replay.folded(), 3);
}

#[test]
fn a_standing_state_out_of_order_or_naming_an_id_twice_is_refused() {
    let read = |text: &str| serde_json::from_str::<Standing>(text);
    for bad in [
        r#"{"counts": [[1, 2], [0, 1]]}"#,
        r#"{"counts": [[0, 1], [0, 2]]}"#,
        r#"{"in_flight": [2, 1]}"#,
        r#"{"in_flight": [1, 1]}"#,
    ] {
        assert!(read(bad).is_err(), "{bad}");
    }
    // A place at 0 names nothing, and is left out.
    let zero = read(r#"{"counts": [[0, 0], [1, 2]], "in_flight": [0, 3]}"#).expect("it reads");
    assert_eq!(
        zero,
        read(r#"{"counts": [[1, 2]], "in_flight": [0, 3]}"#).unwrap()
    );
    assert_eq!(zero.count(PlaceId::new(1)), 2);
    assert!(zero.is_in_flight(TransitionId::new(3)));
    assert_eq!(read("{}").expect("empty"), Standing::default());
}

/// The launch of firing `firing` of transition `transition`, taking
/// `token` from place 0.
fn launched(firing: u64, transition: u32, token: u64) -> Entry {
    Entry::Launched {
        firing: FiringId::new(firing),
        transition: TransitionId::new(transition),
        tokens: Some(vec![InputToken {
            arc: 0,
            place: PlaceId::new(0),
            id: TokenId::new(token),
            does: Does::Take,
        }]),
        times: None,
    }
}

/// The landing of firing `firing` of transition `transition`, producing
/// nothing.
fn landed(firing: u64, transition: u32) -> Entry {
    Entry::Landed {
        firing: FiringId::new(firing),
        transition: TransitionId::new(transition),
        produced: Vec::new(),
        note: None,
    }
}

#[test]
fn a_standing_state_writes_its_firings_by_id_and_by_transition_and_reads_them_back() {
    let read = |text: &str| serde_json::from_str::<Standing>(text);
    // Transition 0 with two firings known by id and one known only by it,
    // 1 with two known only by it, and 2 with one, as written before.
    let mut standing = Standing::new([(PlaceId::new(0), 4)], (0..3).map(TransitionId::new));
    standing.advance(&Entry::InFlight {
        transition: TransitionId::new(1),
        on: true,
    });
    for (firing, transition) in [(7, 0), (5, 0)] {
        standing.advance(&launched(firing, transition, firing));
    }
    let text = serde_json::to_string(&standing).expect("it writes");
    assert_eq!(
        text,
        r#"{"counts":[[0,2]],"in_flight":[0,1,2],"firings":[[5,0],[7,0]],"unidentified":[[0,1]]}"#
    );
    assert_eq!(read(&text).expect("it reads"), standing);
    // Two firings known only by their transition, read off a snapshot.
    let (net, _firings) = two_in_flight();
    let snapshot = net.snapshot().expect("a snapshot");
    let two = Activity::from_snapshot(&snapshot, ActivitySettings::default()).standing_state();
    let text = serde_json::to_string(&two).expect("it writes");
    assert_eq!(
        text,
        r#"{"counts":[[0,1]],"in_flight":[0],"unidentified":[[0,2]]}"#
    );
    let mut two = read(&text).expect("it reads");
    for (firing, in_flight) in [(1, true), (2, false)] {
        two.advance(&landed(firing, 0));
        assert_eq!(two.is_in_flight(TransitionId::new(0)), in_flight);
    }
    // As written without firing ids: a transition in flight with one firing
    // known only by it, which a landing of any firing of it ends.
    let mut old = read(r#"{"in_flight": [0]}"#).expect("it reads");
    assert_eq!(old, Standing::new([], [TransitionId::new(0)]));
    old.advance(&landed(9, 0));
    assert!(!old.is_in_flight(TransitionId::new(0)));
    // A firing known by id is ended only by its own landing.
    let mut known = read(r#"{"in_flight": [0], "firings": [[3, 0]]}"#).expect("it reads");
    known.advance(&landed(9, 0));
    assert!(known.is_in_flight(TransitionId::new(0)));
    known.advance(&landed(3, 0));
    assert!(!known.is_in_flight(TransitionId::new(0)));
    for bad in [
        r#"{"in_flight": [0], "firings": [[7, 0], [5, 0]]}"#,
        r#"{"in_flight": [0, 1], "firings": [[5, 1], [7, 0]]}"#,
        r#"{"in_flight": [0, 1], "firings": [[5, 0], [5, 1]]}"#,
        r#"{"in_flight": [0], "firings": [[5, 1]]}"#,
        r#"{"in_flight": [0, 1], "unidentified": [[1, 1], [0, 1]]}"#,
        r#"{"in_flight": [0], "unidentified": [[0, 1], [0, 2]]}"#,
        r#"{"in_flight": [0], "unidentified": [[1, 1]]}"#,
        r#"{"in_flight": [0], "unidentified": [[0, 0]]}"#,
    ] {
        assert!(read(bad).is_err(), "{bad}");
    }
}

/// `In -Go-> Out`, `Go` with two firings in flight at once, both in
/// flight, and one token left in `In`.
fn two_in_flight() -> (petritype::Net, [petritype::Firing; 2]) {
    // The first transition function waits until the second has launched: a
    // launch lands what has returned first.
    let (go_on, gate) = mpsc::channel::<()>();
    let gate = Mutex::new(gate);
    let mut b = NetBuilder::new();
    let input = b.place::<u32>("In");
    let out = b.place::<u32>("Out");
    b.seed(input, [1, 2, 3]);
    let mut go = b.transition(
        "Go",
        (TakeArc::new(input).named("in"),),
        (out.named("out").passing_on("in"),),
        move |n: Lent<u32>| {
            if *n == 1 {
                gate.lock().unwrap().recv().expect("let go");
            }
            (n.pass_on(),)
        },
    );
    go.auto_concurrency(2);
    let go = go.id();
    let mut net = b.build().expect("the net builds");
    // Room for both calls at once.
    let two = Launch {
        threads: NonZeroUsize::new(2),
        wait: false,
    };
    let firings = [(); 2].map(|()| {
        net.fire_with(go, two)
            .expect("it launches")
            .expect("named, so launched")
    });
    // Its result waits with the net, which no call lands from here on.
    go_on.send(()).expect("the first function waits");
    (net, firings)
}

#[test]
fn a_roster_writes_what_each_firing_took_and_reads_it_back() {
    let read = |text: &str| serde_json::from_str::<Roster>(text);
    let mut roster = Roster::default();
    roster.set_place(
        PlaceId::new(0),
        [(TokenId::new(1), None), (TokenId::new(2), None)],
    );
    for (firing, token) in [(7, 2), (5, 1)] {
        roster.advance(&Logged {
            seq: 0,
            at_ms: 0,
            entry: launched(firing, 0, token),
            looks: Vec::new(),
        });
    }
    let text = serde_json::to_string(&roster).expect("it writes");
    assert_eq!(
        text,
        r#"{"places":[[0,[1,2]]],"looks":[],"flying":[],"firings":[[5,0,[[0,1]]],[7,0,[[0,2]]]]}"#
    );
    assert_eq!(read(&text).expect("it reads"), roster);
    for bad in [
        r#"{"firings": [[7, 0, []], [5, 0, []]]}"#,
        r#"{"firings": [[5, 1, []], [7, 0, []]]}"#,
        r#"{"firings": [[5, 0, []], [5, 1, []]]}"#,
    ] {
        assert!(read(bad).is_err(), "{bad}");
    }
}

#[test]
fn a_roster_out_of_order_is_refused_and_a_look_for_no_token_is_left_out() {
    let read = |text: &str| serde_json::from_str::<Roster>(text);
    for bad in [
        r#"{"places": [[1, [5]], [0, [6]]]}"#,
        r#"{"places": [[0, [5]], [0, [6]]]}"#,
        r#"{"places": [[0, [5, 6]]], "looks": [[0, 6, {"label": "b"}], [0, 5, {"label": "a"}]]}"#,
        r#"{"places": [[0, [5, 6]]], "looks": [[6, {"label": "b"}], [5, {"label": "a"}]]}"#,
        r#"{"flying": [[2, []], [1, []]]}"#,
    ] {
        assert!(read(bad).is_err(), "{bad}");
    }
    // An earlier version could leave a look for a token named nowhere.
    let roster = read(
        r#"{"places": [[0, [5]], [1, []]],
            "looks": [[5, {"label": "kept"}], [9, {"label": "nobody's"}]],
            "flying": [[0, [[2, 7]]]]}"#,
    )
    .expect("it reads");
    assert_eq!(roster.tokens(PlaceId::new(0)), [TokenId::new(5)]);
    assert_eq!(
        roster
            .look(PlaceId::new(0), TokenId::new(5))
            .map(|l| &l.label[..]),
        Some("kept")
    );
    for place in [0, 1, 2] {
        assert_eq!(roster.look(PlaceId::new(place), TokenId::new(9)), None);
    }
    assert_eq!(roster.places().count(), 1, "the empty place is left out");
}

/// `Orders`, a place of the net, and `Rack`, a port of its subnet place `Shelf`, each with
/// one token. A subnet counts its ids apart from the net around it, so both are token 1.
/// `Serve` takes the bottle from `Rack`, and `Restock` puts an order and a bottle down.
struct Shop {
    net: Net,
    orders: PlaceId,
    rack: PlaceId,
}

fn shop() -> Shop {
    let mut inner = NetBuilder::new();
    let rack = inner.place::<&'static str>("Rack");
    inner.port(rack);
    inner.seed(rack, ["bottle"]);
    let mut b = NetBuilder::new();
    let orders = b.place::<&'static str>("Orders");
    b.seed(orders, ["order"]);
    let deliveries = b.place::<&'static str>("Deliveries");
    b.seed(deliveries, ["crate"]);
    let shelf = b.subnet_place("Shelf", inner.build().expect("the shelf builds"));
    let rack = b.port_of::<&'static str>(shelf, "Rack");
    let bottle = TakeArc::new(rack).named("bottle");
    b.transition("Serve", (bottle,), (), |_: Lent<&'static str>| ())
        .inline();
    b.transition(
        "Restock",
        (TakeArc::new(deliveries).named("crate"),),
        (orders.named("order"), rack.named("bottle")),
        |_: Lent<&'static str>| ("order 2", "bottle 2"),
    )
    .inline();
    let mut net = b.build().expect("the shop builds");
    net.record_events(true);
    Shop {
        net,
        orders: orders.id(),
        rack: rack.id(),
    }
}

/// How a token looked, with its place and its id, as a logged entry holds it.
type Looked = (PlaceId, TokenId, Look);

impl Shop {
    /// The look of each token of `place` now, its value as its label, as a host reads it.
    fn looks(&self, place: PlaceId) -> Vec<(TokenId, Look)> {
        let tokens = self.net.tokens(place);
        tokens
            .map(|(id, value)| {
                let label = value.downcast_ref::<&'static str>().expect("a word");
                (id, Look::new(label, None, 200))
            })
            .collect()
    }

    /// The label of each token that `roster` names in `Orders` and in `Rack`.
    fn labels(&self, roster: &Roster) -> [Vec<Option<String>>; 2] {
        [self.orders, self.rack].map(|place| {
            let tokens = roster.tokens(place).into_iter();
            let look = |token| roster.look(place, token).map(|look| look.label.clone());
            tokens.map(look).collect()
        })
    }

    /// Fires `name` and gives what the log takes of it, with the look of each token put down.
    fn fires(&mut self, name: &str) -> Vec<(Entry, Vec<Looked>)> {
        let transition = self.net.transition_named(name).expect("declared");
        self.net.fire(transition).expect("it fires");
        let events: Vec<_> = self.net.drain_events().collect();
        let entries = events.iter().filter_map(Entry::from_event);
        entries
            .map(|entry| {
                let put = match &entry {
                    Entry::Landed { produced, .. } => produced.clone(),
                    _ => Vec::new(),
                };
                let looks = put.into_iter().map(|token| {
                    let looks = self.looks(token.place);
                    let (_, look) = looks
                        .into_iter()
                        .find(|(id, _)| *id == token.id)
                        .expect("put");
                    (token.place, token.id, look)
                });
                let looks = looks.collect();
                (entry, looks)
            })
            .collect()
    }
}

fn said<const N: usize>(labels: [&str; N]) -> Vec<Option<String>> {
    labels.map(|label| Some(label.to_owned())).to_vec()
}

/// Each of two tokens with one id keeps a look of its own, whichever leaves first, also
/// after the log has dropped its oldest entries, and once it is written and read back.
#[test]
fn a_port_s_token_and_one_of_the_net_with_its_id_keep_a_look_each() {
    let mut shop = shop();
    let mut start = Roster::default();
    for place in [shop.orders, shop.rack] {
        let looks = shop.looks(place).into_iter();
        start.set_place(place, looks.map(|(id, look)| (id, Some(look))));
    }
    assert_eq!(start.tokens(shop.orders), start.tokens(shop.rack), "one id");
    assert_eq!(shop.labels(&start), [said(["order"]), said(["bottle"])]);

    let activity = Activity::from_net(&shop.net, ActivitySettings::default());
    let mut log =
        EventLog::new(Some(1), None, activity.standing_state()).with_tokens(start.clone());
    let mut entries = shop.fires("Serve");
    entries.extend(shop.fires("Restock"));
    let mut told = Vec::new();
    for (seq, (entry, looks)) in (0..).zip(entries) {
        log.push_with(entry, seq, ms(seq), looks);
        let mut text = Vec::new();
        log.write_json(&mut text).expect("it writes");
        log = EventLog::read_json(text.as_slice()).expect("and reads back");
        let mut now = log.base_tokens().clone();
        now.advance(log.iter().next().expect("one is kept"));
        told.push(shop.labels(&now));
    }
    assert_eq!(log.dropped(), 3, "a launch and a landing of each");
    let served = [said(["order"]), said([])];
    let restocked = [said(["order", "order 2"]), said(["bottle 2"])];
    assert_eq!(told, [served.clone(), served.clone(), served, restocked]);

    // The order leaves, and the bottle stays as it is.
    start.advance(&Logged {
        seq: 0,
        at_ms: 0,
        entry: Entry::Removed {
            place: shop.orders,
            token: start.tokens(shop.orders)[0],
        },
        looks: Vec::new(),
    });
    assert_eq!(shop.labels(&start), [said([]), said(["bottle"])]);
    // A look of a token that its place does not name is not kept, though `Rack` names the id.
    let bottle = start.tokens(shop.rack)[0];
    let before = start.clone();
    start.advance(&Logged {
        seq: 1,
        at_ms: 0,
        entry: Entry::Mutated {
            place: shop.orders,
            token: bottle,
        },
        looks: vec![(shop.orders, bottle, Look::new("late", None, 200))],
    });
    assert_eq!(start, before);
}

/// A log written before a look was kept with its token's place still reads: such a look is
/// that of the one place that names the token, or of none where two do.
#[test]
fn a_look_written_without_its_place_is_read_where_one_place_names_the_token() {
    let (orders, rack) = (PlaceId::new(0), PlaceId::new(1));
    let label = |roster: &Roster, place, token| {
        let look = roster.look(place, TokenId::new(token));
        look.map(|look| look.label.clone())
    };
    let roster: Roster = serde_json::from_str(
        r#"{"places": [[0, [1, 2]], [1, [1, 3]]],
            "looks": [[1, {"label": "either"}], [2, {"label": "order"}], [3, {"label": "bottle"}]]}"#,
    )
    .expect("it reads");
    assert_eq!(label(&roster, orders, 2).as_deref(), Some("order"));
    assert_eq!(label(&roster, rack, 3).as_deref(), Some("bottle"));
    assert_eq!(label(&roster, orders, 1), None);
    assert_eq!(label(&roster, rack, 1), None);

    let put = |place, id| json!({"arc": 0, "place": place, "id": id});
    let logged = |produced: Value| -> Logged {
        let entry = json!({"event": "landed", "firing": 1, "transition": 0, "produced": produced});
        let looks = json!([[1, {"label": "new"}]]);
        serde_json::from_value(json!({"seq": 0, "at_ms": 0, "entry": entry, "looks": looks}))
            .expect("it reads")
    };
    let one = logged(json!([put(0, 2), put(1, 1)]));
    let new = Look::new("new", None, 200);
    assert_eq!(one.looks, [(rack, TokenId::new(1), new)]);
    assert_eq!(logged(json!([put(0, 1), put(1, 1)])).looks, []);
}

/// A log of `entries` mutations at positions 0, 1, 2 and so on, written.
fn log_value(entry_limit: Option<usize>, entries: u64) -> Value {
    let mut log = EventLog::new(entry_limit, None, Standing::default());
    for seq in 0..entries {
        log.push(
            Entry::Mutated {
                place: PlaceId::new(0),
                token: TokenId::new(seq),
            },
            seq,
            ms(seq),
        );
    }
    let mut text = Vec::new();
    log.write_json(&mut text).expect("it writes");
    serde_json::from_slice(&text).expect("JSON")
}

fn read_log(value: &Value) -> std::io::Result<EventLog> {
    EventLog::read_json(value.to_string().as_bytes())
}

#[test]
fn a_log_no_log_could_have_become_is_refused() {
    let good = log_value(Some(4), 6);
    let log = read_log(&good).expect("a ring reads");
    assert_eq!((log.first(), log.len()), (2, 4));

    let mut no_room = good.clone();
    no_room["entry_limit"] = json!(0);
    assert!(read_log(&no_room).is_err(), "an entry limit of 0");

    let mut overfull = good.clone();
    overfull["entry_limit"] = json!(3);
    assert!(read_log(&overfull).is_err(), "four kept in a ring of three");

    let mut back_in_time = good.clone();
    back_in_time["entries"][2]["seq"] = json!(1);
    let error = read_log(&back_in_time).expect_err("down").to_string();
    assert!(error.contains("go down"), "{error}");
    // Two entries of one moment share a position.
    let mut together = good.clone();
    together["entries"][2]["seq"] = together["entries"][1]["seq"].clone();
    assert!(read_log(&together).is_ok());

    let mut endless = good.clone();
    endless["dropped"] = json!(u64::MAX - 2);
    assert!(read_log(&endless).is_err(), "indices with no room to grow");

    let mut unsorted = good;
    unsorted["base"] = json!({"counts": [[3, 1], [2, 1]]});
    assert!(read_log(&unsorted).is_err(), "a base out of order");
}

#[test]
fn a_log_read_by_any_serde_reader_counts_what_it_holds() {
    let mut log = EventLog::new(None, None, Standing::default());
    log.push_with(
        Entry::Added {
            place: PlaceId::new(0),
            token: TokenId::new(1),
        },
        0,
        Duration::ZERO,
        vec![(
            PlaceId::new(0),
            TokenId::new(1),
            Look::new(&"x".repeat(300), None, 200),
        )],
    );
    let text = serde_json::to_string(&log).expect("it writes");
    let back: EventLog = serde_json::from_str(&text).expect("it reads");
    assert_eq!(back.bytes(), log.bytes());
    assert_eq!(back, log);
}

/// A stored record, which pins the saved form (0.3.0 wrote it, and it carries
/// the names of 0.5.0): a three-token queue run by
/// launches and steps, in a ring of eight bins, dated.
const STORED_RECORD: &str = r##"{"grid":{"columns":1,"rows":3,"cells":[{"column":0,"row":0,"node":{"place":0},"name":"Queue"},{"column":0,"row":2,"node":{"place":1},"name":"Done"},{"column":0,"row":1,"node":{"transition":0},"name":"Go"}]},"bin_width_ms":100,"start_unix_ms":1792499696789,"settings":{"pulse":{"jump":1.0,"clock":"wall","half_life_secs":0.3,"half_life_firings":3.0},"ember":{"jump":0.05,"clock":"wall","half_life_secs":20.0,"half_life_firings":50.0},"landing_hit":0.5,"stale_half_life_secs":30.0,"stale_floor":0.25,"glow":"peak","count_curve":"halving","half_count":1.0,"count_cap":16.0,"flow_gain":0.25,"hue":"kind","decay_in_drawing":true},"bins":[{"delta":{"firings":1,"lifted":true,"places":{"0":{"pulse_hits":1,"ember_hits":1,"balance":-1,"count":2},"1":{"pulse_hits":1,"ember_hits":1,"balance":1,"count":1}},"transitions":{"0":{"fires":1,"landings":1,"in_flight_ms":40.0}}}},{"delta":{"firings":1,"lifted":true,"places":{"0":{"pulse_hits":1,"ember_hits":1,"balance":-1,"count":1},"1":{"pulse_hits":1,"ember_hits":1,"balance":1,"count":2}},"transitions":{"0":{"fires":1}}},"log":[2,2]},{"delta":{"firings":1,"lifted":true,"places":{"0":{"pulse_hits":1,"ember_hits":1,"balance":-1},"1":{"pulse_hits":1,"ember_hits":1,"balance":1,"count":3}},"transitions":{"0":{"fires":1,"landings":1,"in_flight_ms":40.0}}},"log":[3,3]},{"log":[5,5]},{"log":[5,5]},{"log":[5,5]}]}"##;

/// A stored event log of the same run, pinned the same way (the form with
/// firing ids): a ring of five entries naming its tokens with their looks
/// and colours, a step's launch and landing at one position.
const STORED_LOG: &str = r##"{"entry_limit":5,"start_unix_ms":1792499696789,"base":{"counts":[[0,2]],"in_flight":[0]},"tokens":{"places":[[0,[2]]],"looks":[[0,0,{"label":"n0","fill":"#c81e28"}],[0,2,{"label":"n2","fill":"#c81e28"}]],"flying":[[0,[[0,0]]]]},"dropped":1,"entries":[{"seq":1,"at_ms":7,"entry":{"event":"landed","firing":1,"transition":0,"produced":[{"arc":0,"place":1,"id":3}]},"looks":[[1,3,{"label":"landed"}]]},{"seq":2,"at_ms":14,"entry":{"event":"launched","firing":2,"transition":0,"tokens":[{"arc":0,"place":0,"id":1,"does":"take"}]}},{"seq":2,"at_ms":14,"entry":{"event":"landed","firing":2,"transition":0,"produced":[{"arc":0,"place":1,"id":4}]},"looks":[[1,4,{"label":"landed"}]]},{"seq":3,"at_ms":21,"entry":{"event":"launched","firing":3,"transition":0,"tokens":[{"arc":0,"place":0,"id":2,"does":"take"}]}},{"seq":4,"at_ms":28,"entry":{"event":"landed","firing":3,"transition":0,"produced":[{"arc":0,"place":1,"id":5}]},"looks":[[1,5,{"label":"landed"}]]}]}"##;

/// The same log as a version before a look was kept with its token's place wrote it.
const STORED_LOG_WITHOUT_PLACES: &str = r##"{"entry_limit":5,"start_unix_ms":1792499696789,"base":{"counts":[[0,2]],"in_flight":[0]},"tokens":{"places":[[0,[2]]],"looks":[[0,{"label":"n0","fill":"#c81e28"}],[2,{"label":"n2","fill":"#c81e28"}]],"flying":[[0,[[0,0]]]]},"dropped":1,"entries":[{"seq":1,"at_ms":7,"entry":{"event":"landed","firing":1,"transition":0,"produced":[{"arc":0,"place":1,"id":3}]},"looks":[[3,{"label":"landed"}]]},{"seq":2,"at_ms":14,"entry":{"event":"launched","firing":2,"transition":0,"tokens":[{"arc":0,"place":0,"id":1,"does":"take"}]}},{"seq":2,"at_ms":14,"entry":{"event":"landed","firing":2,"transition":0,"produced":[{"arc":0,"place":1,"id":4}]},"looks":[[4,{"label":"landed"}]]},{"seq":3,"at_ms":21,"entry":{"event":"launched","firing":3,"transition":0,"tokens":[{"arc":0,"place":0,"id":2,"does":"take"}]}},{"seq":4,"at_ms":28,"entry":{"event":"landed","firing":3,"transition":0,"produced":[{"arc":0,"place":1,"id":5}]},"looks":[[5,{"label":"landed"}]]}]}"##;

#[test]
fn a_stored_record_and_a_stored_log_read_back_and_write_the_same() {
    let record = Record::read_json(STORED_RECORD.as_bytes()).expect("the record reads");
    assert_eq!((record.len(), record.bin_width_ms()), (6, 100));
    assert_eq!(record.start_unix_ms, Some(1_792_499_696_789));
    let mut text = Vec::new();
    record.write_json(&mut text).expect("it writes");
    assert_eq!(
        String::from_utf8(text).expect("JSON is text"),
        STORED_RECORD
    );

    let log = EventLog::read_json(STORED_LOG.as_bytes()).expect("the log reads");
    assert_eq!((log.entry_limit(), log.len()), (Some(5), 5));
    assert!(log.dropped() > 0);
    assert_eq!(
        log.base_tokens()
            .look(PlaceId::new(0), TokenId::new(2))
            .and_then(|look| look.fill),
        Some(Rgb(200, 30, 40))
    );
    let mut text = Vec::new();
    log.write_json(&mut text).expect("it writes");
    assert_eq!(String::from_utf8(text).expect("JSON is text"), STORED_LOG);
    let earlier = EventLog::read_json(STORED_LOG_WITHOUT_PLACES.as_bytes());
    assert_eq!(earlier.expect("the earlier form reads"), log);
}

/// A log saved with the `capacity` it had before its `entry_limit` is not
/// read, with or without a limit.
#[test]
fn a_log_saved_with_a_capacity_is_not_read() {
    for old in [
        STORED_LOG.replacen("\"entry_limit\":5", "\"capacity\":5", 1),
        STORED_LOG.replacen("\"entry_limit\":5", "\"capacity\":null", 1),
    ] {
        let refused = EventLog::read_json(old.as_bytes()).expect_err("the key it had before");
        assert!(refused.to_string().contains("entry_limit"), "{refused}");
    }
}
