//! A load sets everything, in the net and in every net inside it, and only
//! then tells anyone (`rules/from-outside.md` 8, 9 and 13): an observer told
//! of it reads the whole loaded net, one that stops on failure leaves it
//! whole, at every depth, and its panic goes on to the caller, and every
//! other observer is told. So for each call that loads: a marking into a net
//! that lives, there or in a net inside another, a restore, the net a token
//! brings, and a duplicate, which is built and loaded as a restore is.
//!
//! An observer in Rust is handed the net it is told of and no net around it,
//! so what it reads is compared with that net's part of the form.
#![cfg(feature = "serde")]

use std::cell::Cell;
use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use petritype::{
    BuildError, Clock, Event, Guard, Inside, Lent, Marking, Nested, Net, NetBuilder, NetError,
    Observing, Params, PathStep, TakeArc, Templates, Timing,
};
use serde_json::{Value, json};

/// A token that carries a net, a `Shed`.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct Cart {
    shed: Net,
}

impl Nested for Cart {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![("shed", &self.shed)]
    }
    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        vec![("shed", &mut self.shed)]
    }
    fn duplicate(&self) -> Result<Self, NetError> {
        Ok(Cart {
            shed: self.shed.duplicate()?,
        })
    }
}

type Attach = Box<dyn Fn(&mut Net) + Send>;

/// What each template does to each net it builds from now on, by its name.
#[derive(Clone, Default)]
struct Attached(Arc<Mutex<HashMap<&'static str, Attach>>>);

impl Attached {
    fn at(&self, template: &'static str, attach: impl Fn(&mut Net) + Send + 'static) {
        held(&self.0).insert(template, Box::new(attach));
    }

    fn to(&self, template: &str, mut net: Net) -> Net {
        if let Some(attach) = held(&self.0).get(template) {
            attach(&mut net);
        }
        net
    }
}

/// What `shared` holds, also after a panic with it held.
fn held<T: ?Sized>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What every net here has, with `n` in its tray: a parameter, places, two
/// transitions to switch and count, and a place that holds nets.
fn parts(b: &mut NetBuilder, n: i64, params: &Params) {
    b.param("p", params.get("p").and_then(Value::as_i64).unwrap_or(1));
    let (tray, rack) = (b.place::<i64>("Tray"), b.place::<i64>("Rack"));
    let bin = b.place_nested::<Net>("Box");
    b.serializable(tray);
    b.serializable(rack);
    b.serializable(bin);
    b.seed(tray, [n]);
    for (name, from, to) in [("A", tray, rack), ("B", rack, tray)] {
        let taken = (TakeArc::new(from).named("n"),);
        b.transition(name, taken, (to.named("n"),), |n: Lent<i64>| (*n,))
            .inline();
    }
    b.exposed();
}

/// `Shelf`, `Shed`, which has a shelf in it, and `Yard`: two sibling sheds,
/// and a cart that carries a third.
fn templates() -> (Templates, Attached) {
    let attached = Attached::default();
    let mut templates = Templates::new();
    let attach = attached.clone();
    templates.register("Shelf", move |params: &Params| {
        let mut b = NetBuilder::new();
        parts(&mut b, 1, params);
        b.build().map(|net| attach.to("Shelf", net))
    });
    let (attach, inner) = (attached.clone(), templates.clone());
    templates.register("Shed", move |params: &Params| {
        let mut b = NetBuilder::new();
        b.templates(&inner);
        b.subnet_place("Shelf", built(&inner, "Shelf"));
        parts(&mut b, 2, params);
        b.build().map(|net| attach.to("Shed", net))
    });
    let (attach, inner) = (attached.clone(), templates.clone());
    templates.register("Yard", move |params: &Params| {
        let mut b = NetBuilder::new();
        b.templates(&inner);
        let carts = b.place_nested::<Cart>("Carts");
        b.serializable(carts);
        let shed = built(&inner, "Shed");
        b.seed(carts, [Cart { shed }]);
        b.subnet_place("North", built(&inner, "Shed"));
        b.subnet_place("South", built(&inner, "Shed"));
        parts(&mut b, 3, params);
        b.build().map(|net| attach.to("Yard", net))
    });
    (templates, attached)
}

fn built(templates: &Templates, name: &str) -> Net {
    templates.build(name, &Params::new()).expect("it builds")
}

/// `f` of the net at the end of `way`, the names of the subnet places and
/// places of one token that lead there from `net`.
fn within<R>(net: &mut Net, way: &[&str], f: impl FnOnce(&mut Net) -> R) -> R {
    let Some((name, rest)) = way.split_first() else {
        return f(net);
    };
    let place = net.place_named(name).expect("declared");
    if net.subnet(place).is_some() {
        return net
            .subnet_scope(place, |inner| within(inner, rest, f))
            .expect("free");
    }
    let (token, _) = net.tokens(place).next().expect("a token");
    net.nested_scope(place, token, |nets| within(nets[0].1, rest, f))
        .expect("free")
}

/// The nets of a yard's subnets and the yard, in the order a load tells them
/// `Resynced`: each net after those in its subnet places.
const TOLD: [&[&str]; 5] = [
    &["North", "Shelf"],
    &["North"],
    &["South", "Shelf"],
    &["South"],
    &[],
];
const CARRIED: [&[&str]; 2] = [&["Carts", "Shelf"], &["Carts"]];

/// `yard` with everything a save keeps changed, in it and in every net
/// inside it: another marking, parameter, switch and count, and, in every
/// second one, whether its box's nets are autonomous.
fn alter(yard: &mut Net, by: i64) {
    for (number, way) in (0..).zip(TOLD.iter().chain(&CARRIED)) {
        within(yard, way, |net| alter_one(net, by + number));
    }
}

fn alter_one(net: &mut Net, by: i64) {
    let fired = net.transition_named("A").expect("declared");
    net.fire(fired).expect("no failure").expect("enabled");
    let tray = net.place_ref::<i64>("Tray").expect("declared");
    net.extend(tray, [by, by + 1]);
    net.set_param("p", by).expect("declared");
    let (off, autonomous) = match by % 2 {
        0 => ("A", false),
        _ => ("B", true),
    };
    let off = net.transition_named(off).expect("declared");
    net.switch_off(off).expect("declared");
    let bin = net.place_named("Box").expect("declared");
    net.set_autonomous(bin, autonomous).expect("it holds nets");
}

fn saved(net: &Net) -> Value {
    net.to_json().expect("it saves")
}

/// The part of `form` that is of the net at `way`.
fn form_at<'f>(form: &'f Value, way: &[&str]) -> &'f Value {
    way.iter().fold(form, |form, name| {
        let entry = &form["marking"][name][0];
        entry.get("shed").unwrap_or(entry)
    })
}

/// A yard that lives, its templates, and the form of another to load.
fn a_yard() -> (Net, Value, Templates, Attached) {
    let (templates, attached) = templates();
    let (mut yard, mut other) = (built(&templates, "Yard"), built(&templates, "Yard"));
    alter(&mut yard, 10);
    alter(&mut other, 101);
    (yard, saved(&other), templates, attached)
}

fn load(net: &mut Net, form: &Value) {
    let marking: Marking = serde_json::from_value(form["marking"].clone()).expect("a marking");
    net.import_marking(&marking).expect("it loads");
}

/// What a net that saves as `before` saves as once the marking of `form`
/// alone is loaded into it.
fn marked(before: &Value, form: &Value) -> Value {
    let mut whole = before.clone();
    whole["marking"] = form["marking"].clone();
    whole
}

/// The message a caught panic carried.
fn panics<R>(act: impl FnOnce() -> R) -> String {
    let Err(payload) = catch_unwind(AssertUnwindSafe(act)) else {
        panic!("it was to panic");
    };
    let text = payload.downcast_ref::<String>().cloned();
    text.or_else(|| payload.downcast_ref::<&str>().map(|text| (*text).into()))
        .expect("words")
}

type Log<T> = Arc<Mutex<Vec<T>>>;

fn taken<T>(log: &Log<T>) -> Vec<T> {
    std::mem::take(&mut *held(log))
}

/// The names of the places on `way`, in a yard.
fn names(way: &[PathStep]) -> Vec<&'static str> {
    let (templates, _) = templates();
    let (yard, shed) = (built(&templates, "Yard"), built(&templates, "Shed"));
    let mut names = Vec::new();
    for step in way {
        let net = if names.is_empty() { &yard } else { &shed };
        let name = ["North", "South", "Carts", "Shelf"]
            .into_iter()
            .find(|name| net.place_named(name) == Some(step.place()));
        names.push(name.expect("a place that holds nets"));
    }
    names
}

const STOPS: Observing = Observing {
    inside: Inside::Yes,
    stop_on_failure: true,
};
const STOPS_HERE: Observing = Observing {
    inside: Inside::No,
    stop_on_failure: true,
};

/// Notes in `log` the way to each net told of and its save as it is told,
/// each event a `Resynced`.
fn watching(
    log: &Log<(Vec<&'static str>, Value)>,
) -> impl FnMut(&Event, &[PathStep], &Net) + use<> {
    let log = Arc::clone(log);
    move |event, way, net| {
        assert_eq!(*event, Event::Resynced);
        held(&log).push((names(way), saved(net)));
    }
}

// ----- into a net that lives ---------------------------------------------------

#[test]
fn an_observer_reads_each_whole_loaded_net_as_it_is_told() {
    let (mut yard, form, ..) = a_yard();
    let whole = marked(&saved(&yard), &form);
    let seen = Log::default();
    yard.observe(watching(&seen));
    load(&mut yard, &form);
    for ((way, read), expected) in taken(&seen).iter().zip(TOLD) {
        assert_eq!(way, expected);
        assert_eq!(read, form_at(&whole, expected), "of {expected:?}");
    }
    assert_eq!(saved(&yard), whole);
}

#[test]
fn an_observer_of_a_net_inside_reads_that_whole_loaded_net() {
    let (mut yard, form, ..) = a_yard();
    let seen = Log::default();
    for way in &TOLD[..4] {
        within(&mut yard, way, |net| {
            net.observe_with(watching(&seen), Inside::No);
        });
    }
    load(&mut yard, &form);
    let expected: Vec<_> = TOLD[..4]
        .iter()
        .map(|way| (vec![], form_at(&form, way).clone()))
        .collect();
    assert_eq!(taken(&seen), expected);
}

/// At each net of the yard in turn, an observer that stops on failure fails
/// between two that count: the load is whole, both others are told of all of
/// it, and the panic goes on.
#[test]
fn an_observer_that_stops_on_failure_leaves_the_load_whole_at_every_depth() {
    for at in TOLD {
        let (mut yard, form, ..) = a_yard();
        let whole = marked(&saved(&yard), &form);
        let (before, after) = (Log::default(), Log::default());
        yard.observe(watching(&before));
        within(&mut yard, at, |net| {
            net.observe_with(|_, _, _| panic!("a mistake"), STOPS_HERE);
        });
        yard.observe(watching(&after));
        assert_eq!(panics(|| load(&mut yard, &form)), "a mistake");
        let ways = |log| -> Vec<_> { taken(log).into_iter().map(|(way, _)| way).collect() };
        assert_eq!(ways(&before), TOLD, "failing at {at:?}");
        assert_eq!(ways(&after), TOLD, "failing at {at:?}");
        assert_eq!(saved(&yard), whole, "failing at {at:?}");
        assert_eq!(
            within(&mut yard, at, |net| net.observer_failures()),
            1,
            "failing at {at:?}"
        );
    }
}

/// One that fails at every net is called for each, though it failed for the
/// first, and its first panic goes on.
#[test]
fn the_first_panic_goes_on_once_everyone_is_told() {
    let (mut yard, form, ..) = a_yard();
    let whole = marked(&saved(&yard), &form);
    yard.observe_with(|_, way, _| panic!("{:?}", names(way)), STOPS);
    assert_eq!(
        panics(|| load(&mut yard, &form)),
        r#"["North", "Shelf"]"#,
        "the first"
    );
    assert_eq!(yard.observer_failures(), 5);
    assert_eq!(saved(&yard), whole);
}

#[test]
fn an_observer_that_fails_by_default_leaves_the_load_whole_and_raises_nothing() {
    let (mut yard, form, ..) = a_yard();
    let whole = marked(&saved(&yard), &form);
    yard.observe(|_, _, _| panic!("a mistake"));
    load(&mut yard, &form);
    assert_eq!((saved(&yard), yard.observer_failures()), (whole, 5));
}

/// A net a token carries and a subnet, each loaded through a scope.
#[test]
fn a_load_into_a_net_inside_another_is_whole_too() {
    for way in [&["Carts"][..], &["North"]] {
        let (mut yard, form, ..) = a_yard();
        let part = form_at(&form, way);
        let whole = marked(form_at(&saved(&yard), way), part);
        let seen = Log::default();
        yard.observe(watching(&seen));
        yard.observe_with(|_, _, _| panic!("a mistake"), STOPS);
        let shown = panics(|| within(&mut yard, way, |net| load(net, part)));
        assert_eq!(shown, "a mistake");
        let shelf = (vec![way[0], "Shelf"], form_at(&whole, &["Shelf"]).clone());
        assert_eq!(taken(&seen), [shelf, (way.to_vec(), whole.clone())]);
        assert_eq!(*form_at(&saved(&yard), way), whole);
    }
}

/// The version an observer reads is the one the call leaves: a change of the
/// net and one of each net in its subnet places.
#[test]
fn a_net_is_at_its_last_version_as_it_is_told() {
    let (mut yard, form, ..) = a_yard();
    let seen = Log::default();
    let log = Arc::clone(&seen);
    yard.observe(move |_, _, net| held(&log).push(net.state_counter()));
    let version = |yard: &mut Net| TOLD.map(|way| within(yard, way, |net| net.state_counter()));
    let before = version(&mut yard);
    load(&mut yard, &form);
    let left = version(&mut yard);
    assert_eq!(taken(&seen), left);
    let moved: Vec<_> = left
        .iter()
        .zip(before)
        .map(|(now, was)| now - was)
        .collect();
    assert_eq!(moved, [1, 2, 1, 2, 5]);
}

/// The record holds what it held: a `Resynced` of each net, inner first.
#[test]
fn the_record_holds_a_load_as_it_was_told() {
    let (mut yard, form, ..) = a_yard();
    yard.record_events(true);
    load(&mut yard, &form);
    let told: Vec<_> = yard
        .drain_events()
        .map(|mut event| {
            let mut way = Vec::new();
            while let Event::Subnet {
                place,
                event: inner,
                ..
            } = event
            {
                way.push(PathStep::Subnet { place });
                event = *inner;
            }
            assert_eq!(event, Event::Resynced);
            names(&way)
        })
        .collect();
    assert_eq!(told, TOLD);
}

/// Every change of the load was told, so the token's next move announces
/// nothing of it.
#[test]
fn a_net_loaded_where_it_rests_is_not_told_again_as_its_token_moves() {
    let (templates, _) = templates();
    let mut b = NetBuilder::new();
    b.templates(&templates);
    b.exposed();
    let (here, there) = (
        b.place_nested::<Cart>("Here"),
        b.place_nested::<Cart>("There"),
    );
    let shed = built(&templates, "Shed");
    b.seed(here, [Cart { shed }]);
    let taken_here = (TakeArc::new(here).named("cart"),);
    let put_there = (there.named("there").passing_on("cart"),);
    let roll = b
        .transition("Roll", taken_here, put_there, |cart: Lent<Cart>| {
            (cart.pass_on(),)
        })
        .inline()
        .id();
    let mut net = b.build().expect("it builds");
    let mut other = built(&templates, "Shed");
    alter_one(&mut other, 7);
    let seen = Log::default();
    let log = Arc::clone(&seen);
    net.observe(move |event, way, _| held(&log).push((event.clone(), way.len())));
    within(&mut net, &["Here"], |shed| load(shed, &saved(&other)));
    assert_eq!(taken(&seen), [(Event::Resynced, 2), (Event::Resynced, 1)]);
    net.fire(roll).expect("no failure").expect("enabled");
    let told = taken(&seen);
    assert!(
        matches!(
            told[..],
            [(Event::Launched { .. }, 0), (Event::Landed { .. }, 0)]
        ),
        "{told:?}"
    );
}

// ----- what a load runs of a designer's, and when --------------------------------

/// A token that says when its key is read and when it is let go of, and
/// fails as it is let go of where it says so.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct Slip {
    n: i64,
    #[serde(skip)]
    log: Option<Log<String>>,
    #[serde(skip)]
    fails: bool,
}

impl Drop for Slip {
    fn drop(&mut self) {
        if let Some(log) = &self.log {
            held(log).push(format!("let go of {}", self.n));
        }
        if self.fails && !std::thread::panicking() {
            panic!("slip {}", self.n);
        }
    }
}

/// `Desk`: slips with a key, and `Go`, guarded and timed by the parameter
/// `p` in minutes, each function noting in `log` that it is asked.
fn desk(log: &Log<String>, params: &Params) -> Result<Net, BuildError> {
    let p = params.get("p").and_then(Value::as_i64).unwrap_or(1);
    let note = |what: &'static str| {
        let log = Arc::clone(log);
        move |n: i64| held(&log).push(format!("{what} {n}"))
    };
    let (key, guard, timing) = (note("key"), note("guard"), note("timing"));
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(SystemTime::UNIX_EPOCH));
    b.exposed();
    b.param("p", p);
    let slips = b.place::<Slip>("Slips");
    b.serializable(slips);
    b.key(slips, "n", move |slip: &Slip| {
        key(slip.n);
        slip.n
    });
    b.transition(
        "Go",
        (TakeArc::new(slips).named("slip"),),
        (),
        |_: Lent<Slip>| {},
    )
    .guard(Guard::function("noted", ("slip",), move |slip: &Slip| {
        guard(slip.n);
        true
    }))
    .timing(Timing::function(
        "p minutes",
        ("p",),
        move |start: SystemTime, p: &i64| {
            timing(*p);
            start.checked_add(minutes(*p))
        },
    ));
    let mut net = b.build()?;
    // What it asks is counted here, so the check, which asks again, is off.
    net.check_kept_answers(false);
    Ok(net)
}

fn minutes(n: i64) -> Duration {
    Duration::from_secs(60 * n.unsigned_abs())
}

/// An `Office` of two desks, `One` and `Two`, each holding an old slip.
fn office(log: &Log<String>, fails: bool) -> (Net, Templates) {
    let mut templates = Templates::new();
    let noted = Arc::clone(log);
    templates.register("Desk", move |params: &Params| desk(&noted, params));
    let inner = templates.clone();
    templates.register("Office", move |_: &Params| {
        let mut b = NetBuilder::new();
        b.templates(&inner);
        b.clock(Clock::simulated(SystemTime::UNIX_EPOCH));
        b.exposed();
        b.subnet_place("One", built(&inner, "Desk"));
        b.subnet_place("Two", built(&inner, "Desk"));
        b.build()
    });
    let mut office = built(&templates, "Office");
    for (n, name) in [(-1, "One"), (-2, "Two")] {
        within(&mut office, &[name], |desk| {
            let slips = desk.place_ref::<Slip>("Slips").expect("declared");
            let log = Some(Arc::clone(log));
            desk.put(slips, Slip { n, log, fails });
        });
    }
    taken(log);
    (office, templates)
}

fn desk_form(n: i64) -> Value {
    json!([{
        "template": "Desk", "marking": {"Slips": [{"n": n}]}, "params": {"p": n},
        "built_with": {"p": 1}, "switched_on": {"Go": true}, "autonomous": {}, "counts": {},
        "highest_firing": 0,
    }])
}

fn office_form() -> Value {
    json!({
        "template": "Office", "marking": {"One": desk_form(5), "Two": desk_form(6)},
        "params": {}, "switched_on": {}, "autonomous": {}, "counts": {},
    })
}

/// Notes in `log`, as each net is told, the due instant of its `Go`.
fn reading_due(log: &Log<String>) -> impl FnMut(&Event, &[PathStep], &Net) + use<> {
    let log = Arc::clone(log);
    move |_, _, net| {
        let due = net.transition_named("Go").map(|go| {
            let due = net.transition_status(go).expect("declared").due;
            let due = due.expect("enabled").duration_since(SystemTime::UNIX_EPOCH);
            due.expect("after the start").as_secs() / 60
        });
        held(&log).push(format!("observer: due {due:?}"));
    }
}

/// A token's key before anything changes; the guards and timings once every
/// net is whole; then the observers, who read the due instants of the loaded
/// nets; and the tokens replaced are let go of last.
#[test]
fn a_designer_s_functions_are_asked_before_a_load_changes_anything_or_once_it_is_whole() {
    let log = Log::default();
    let (mut office, _) = office(&log, false);
    office.observe(reading_due(&log));
    load(&mut office, &office_form());
    assert_eq!(
        taken(&log),
        [
            "key 5",
            "key 6",
            "guard 5",
            "timing 5",
            "guard 6",
            "timing 6",
            "observer: due Some(5)",
            "observer: due Some(6)",
            "observer: due None",
            "let go of -1",
            "let go of -2",
        ]
    );
}

/// The keys of the token that carries the net loaded are worked out last, as
/// the call that reached into it ends, from the loaded net.
#[test]
fn the_keys_of_the_token_that_carries_the_net_are_worked_out_once_the_load_is_told() {
    let log = Log::default();
    let (_, templates) = office(&log, false);
    let mut b = NetBuilder::new();
    b.templates(&templates);
    b.clock(Clock::simulated(SystemTime::UNIX_EPOCH));
    b.exposed();
    let carts = b.place_nested::<Cart>("Carts");
    let noted = Arc::clone(&log);
    b.key(carts, "p", move |cart: &Cart| {
        let p = *cart.shed.param::<i64>("p").expect("declared");
        held(&noted).push(format!("carrier's key {p}"));
        p
    });
    let shed = built(&templates, "Desk");
    b.seed(carts, [Cart { shed }]);
    let mut net = b.build().expect("it builds");
    net.check_kept_answers(false);
    net.observe(reading_due(&log));
    taken(&log);
    within(&mut net, &["Carts"], |desk| {
        // A marking alone, beside a parameter set first, for the key to read.
        desk.set_param("p", 9_i64).expect("declared");
        taken(&log);
        load(desk, &desk_form(8)[0]);
    });
    assert_eq!(
        taken(&log),
        [
            "key 8",
            "guard 8",
            "timing 9",
            "observer: due Some(9)",
            "carrier's key 9",
        ]
    );
}

/// So of a restore, whose template attaches the observer: the net was timed
/// by the parameter it was built with, until the form's was set.
#[test]
fn an_observer_of_a_restore_reads_the_due_instants_of_the_loaded_net() {
    let log = Log::default();
    let mut templates = Templates::new();
    let noted = Arc::clone(&log);
    templates.register("Desk", move |params: &Params| {
        let mut net = desk(&noted, params)?;
        let slips = net.place_ref::<Slip>("Slips").expect("declared");
        let log = Some(Arc::clone(&noted));
        net.put(
            slips,
            Slip {
                n: -1,
                log,
                fails: false,
            },
        );
        taken(&noted);
        net.observe(reading_due(&noted));
        Ok::<_, BuildError>(net)
    });
    templates
        .restore(desk_form(7)[0].clone())
        .expect("it loads");
    assert_eq!(
        taken(&log),
        [
            "key 7",
            "guard 7",
            "timing 7",
            "observer: due Some(7)",
            "let go of -1"
        ]
    );
}

/// A token's `Drop` is the designer's too: one that panics does so once the
/// load is whole and told, and every other token is let go of.
#[test]
fn a_token_that_fails_as_it_is_let_go_of_leaves_the_load_whole() {
    let log = Log::default();
    let (mut office, _) = office(&log, true);
    office.observe(reading_due(&log));
    assert_eq!(panics(|| load(&mut office, &office_form())), "slip -1");
    let noted = taken(&log);
    assert_eq!(
        noted[6..9],
        [
            "observer: due Some(5)",
            "observer: due Some(6)",
            "observer: due None"
        ]
    );
    assert_eq!(noted[9..], ["let go of -1", "let go of -2"]);
    assert_eq!(saved(&office)["marking"], office_form()["marking"]);
}

/// So beside an observer that stops on failure, whose panic came first.
#[test]
fn an_observer_s_panic_goes_on_before_a_token_s() {
    let log = Log::default();
    let (mut office, _) = office(&log, true);
    office.observe_with(|_, _, _| panic!("a mistake"), STOPS);
    assert_eq!(panics(|| load(&mut office, &office_form())), "a mistake");
    assert_eq!(taken(&log)[6..], ["let go of -1", "let go of -2"]);
    assert_eq!(saved(&office)["marking"], office_form()["marking"]);
}

/// A parameter whose old value notes that it is let go of.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Rate {
    n: i64,
    #[serde(skip)]
    log: Option<Log<String>>,
}

impl Drop for Rate {
    fn drop(&mut self) {
        if let Some(log) = &self.log {
            held(log).push(format!("let go of rate {}", self.n));
        }
    }
}

#[test]
fn a_parameter_s_old_value_is_let_go_of_once_the_load_is_told() {
    let mut templates = Templates::new();
    templates.register("Meter", |_: &Params| {
        let mut b = NetBuilder::new();
        b.param("rate", Rate { n: 1, log: None });
        b.build()
    });
    let log: Log<String> = Log::default();
    let mut b = NetBuilder::new();
    b.templates(&templates);
    b.exposed();
    b.subnet_place("Meter", built(&templates, "Meter"));
    let mut net = b.build().expect("it builds");
    within(&mut net, &["Meter"], |meter| {
        let log = Some(Arc::clone(&log));
        meter.set_param("rate", Rate { n: 2, log }).expect("data");
    });
    taken(&log);
    let told = Arc::clone(&log);
    net.observe(move |_, _, _| held(&told).push("told".into()));
    let form = json!({"marking": {"Meter": [{
        "template": "Meter", "marking": {}, "params": {"rate": {"n": 3}},
        "built_with": {"rate": {"n": 1}}, "switched_on": {}, "autonomous": {}, "counts": {},
    }]}});
    load(&mut net, &form);
    assert_eq!(taken(&log), ["told", "told", "let go of rate 2"]);
}

thread_local! {
    /// How many more times a crate lists its nets on this thread before it
    /// panics; `None` for never.
    static LISTINGS: Cell<Option<usize>> = const { Cell::new(None) };
}

fn list() {
    if let Some(left) = LISTINGS.get() {
        assert!(left > 0, "a crate does not list its nets");
        LISTINGS.set(Some(left - 1));
    }
}

/// A token whose listing of its nets, the designer's code, may fail.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct Crate {
    shed: Net,
}

impl Nested for Crate {
    fn nets(&self) -> Vec<(&str, &Net)> {
        list();
        vec![("shed", &self.shed)]
    }
    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        list();
        vec![("shed", &mut self.shed)]
    }
    fn duplicate(&self) -> Result<Self, NetError> {
        unreachable!("not duplicated here")
    }
}

/// Wherever in a load a token fails to list its nets, the net is as it was
/// or as loaded, in both its subnets: none is asked between two writes.
#[test]
fn a_token_that_fails_to_list_its_nets_leaves_no_load_half_made() {
    let (mut templates, _) = templates();
    let inner = templates.clone();
    templates.register("Store", move |params: &Params| {
        let mut b = NetBuilder::new();
        b.templates(&inner);
        let crates = b.place_nested::<Crate>("Crates");
        b.serializable(crates);
        let shed = built(&inner, "Shed");
        b.seed(crates, [Crate { shed }]);
        parts(&mut b, 4, params);
        b.build()
    });
    let street = || {
        let mut b = NetBuilder::new();
        b.templates(&templates);
        b.clock(Clock::simulated(SystemTime::UNIX_EPOCH));
        b.exposed();
        b.subnet_place("Left", built(&templates, "Store"));
        b.subnet_place("Right", built(&templates, "Store"));
        b.build().expect("it builds")
    };
    let marking = |street: &Net| street.export_marking().expect("it saves");
    let mut other = street();
    for (by, name) in [(20, "Left"), (31, "Right")] {
        within(&mut other, &[name], |store| alter_one(store, by));
    }
    let (before, loaded) = (marking(&street()), marking(&other));
    let mut failed = 0;
    for listings in 0.. {
        let mut net = street();
        LISTINGS.set(Some(listings));
        let made = catch_unwind(AssertUnwindSafe(|| net.import_marking(&loaded)));
        LISTINGS.set(None);
        let now = marking(&net);
        if made.is_ok() {
            assert_eq!(now, loaded);
            let read = within(&mut net, &["Left", "Crates"], |shed| shed.now());
            assert_eq!(read, SystemTime::UNIX_EPOCH, "it goes by the tree's clock");
            break;
        }
        failed += 1;
        assert!(
            now == before || now == loaded,
            "half made after {listings} listings"
        );
    }
    assert!(failed > 0, "a load lists the nets of its tokens");
}

// ----- a new net ------------------------------------------------------------------

/// What an observer a template attaches reads as each net is told of: the
/// whole net restored, new, its next firing numbered by its save.
#[test]
fn an_observer_a_template_attaches_reads_the_whole_restored_net() {
    let (_, form, templates, attached) = a_yard();
    let (seen, numbers) = (Log::default(), Log::default());
    let (log, noted) = (Arc::clone(&seen), Arc::clone(&numbers));
    attached.at("Yard", move |net| {
        for name in ["A", "B", "A", "B"] {
            let fired = net.transition_named(name).expect("declared");
            net.fire(fired).expect("no failure").expect("enabled");
        }
        net.record_events(true);
        net.observe(watching(&log));
        let noted = Arc::clone(&noted);
        net.observe(move |_, _, net| {
            held(&noted).push((net.state_counter(), net.next_firing_id().get()));
        });
    });
    let mut net = templates.restore(form.clone()).expect("it loads");
    let expected: Vec<_> = TOLD
        .iter()
        .map(|way| (way.to_vec(), form_at(&form, way).clone()))
        .collect();
    assert_eq!(taken(&seen), expected);
    assert_eq!(taken(&numbers), [(0, 2); 5], "one firing landed in each");
    assert_eq!(saved(&net), form);
    assert_eq!(
        net.drain_events().count(),
        0,
        "a new net has nothing to tell"
    );
}

/// The caller gets the panic and no net; every observer was told first, of
/// the whole net.
#[test]
fn a_restore_an_observer_stops_was_whole_as_it_was_told() {
    let (_, form, templates, attached) = a_yard();
    let seen = Log::default();
    let log = Arc::clone(&seen);
    attached.at("Yard", move |net| {
        net.observe_with(|_, _, _| panic!("a mistake"), STOPS);
        net.observe(watching(&log));
    });
    let shown = panics(|| templates.restore(form.clone()));
    assert_eq!(shown, "a mistake");
    let expected: Vec<_> = TOLD
        .iter()
        .map(|way| (way.to_vec(), form_at(&form, way).clone()))
        .collect();
    assert_eq!(taken(&seen), expected);
}

/// The net a token brings is made as the form is read, before the load
/// changes anything: its template's observer reads it whole, and one that
/// stops there leaves the net loaded into as it was.
#[test]
fn a_net_a_token_brings_is_whole_as_its_template_s_observer_is_told() {
    let (mut yard, form, _, attached) = a_yard();
    let before = saved(&yard);
    let seen = Log::default();
    let log = Arc::clone(&seen);
    attached.at("Shed", move |net| {
        let log = Arc::clone(&log);
        net.observe(move |_, way, net| held(&log).push((way.len(), saved(net))));
    });
    load(&mut yard, &form);
    let carried = form_at(&form, &["Carts"]);
    let shelf = form_at(carried, &["Shelf"]);
    assert_eq!(taken(&seen), [(1, shelf.clone()), (0, carried.clone())]);

    let (mut yard, form, _, attached) = a_yard();
    attached.at("Shed", |net| {
        net.observe_with(|_, _, _| panic!("a mistake"), STOPS);
    });
    assert_eq!(panics(|| load(&mut yard, &form)), "a mistake");
    assert_eq!(saved(&yard), before);
}

/// A duplicate is built by the template too, whose observer reads it whole.
#[test]
fn an_observer_a_template_attaches_reads_the_whole_duplicate() {
    let (yard, _, _, attached) = a_yard();
    let seen = Log::default();
    let log = Arc::clone(&seen);
    // To the nets it builds from here on: the original was built before.
    attached.at("Yard", move |net| {
        net.record_events(true);
        net.observe(watching(&log));
    });
    let whole = saved(&yard);
    let mut copy = yard.duplicate().expect("it duplicates");
    let expected: Vec<_> = TOLD
        .iter()
        .map(|way| (way.to_vec(), form_at(&whole, way).clone()))
        .collect();
    assert_eq!(taken(&seen), expected);
    assert_eq!((saved(&copy), copy.state_counter()), (whole, 0));
    assert_eq!(
        copy.drain_events().count(),
        0,
        "a new net has nothing to tell"
    );
}

/// A token whose net does something as it is read.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct Busy {
    #[serde(deserialize_with = "read_busy")]
    shelf: Net,
}

fn read_busy<'de, D: serde::Deserializer<'de>>(form: D) -> Result<Net, D::Error> {
    let mut shelf: Net = serde::Deserialize::deserialize(form)?;
    shelf.record_events(true);
    alter_one(&mut shelf, 50);
    Ok(shelf)
}

impl Nested for Busy {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![("shelf", &self.shelf)]
    }
    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        vec![("shelf", &mut self.shelf)]
    }
    fn duplicate(&self) -> Result<Self, NetError> {
        unreachable!("not duplicated here")
    }
}

/// What a net did as its token was read is setup: nothing of it is told.
#[test]
fn what_a_net_did_as_its_token_was_read_is_not_told() {
    let (templates, _) = templates();
    let mut b = NetBuilder::new();
    b.templates(&templates);
    b.exposed();
    let busy = b.place_nested::<Busy>("Busy");
    b.serializable(busy);
    let mut net = b.build().expect("it builds");
    let shelf = saved(&built(&templates, "Shelf"));
    load(&mut net, &json!({"marking": {"Busy": [{"shelf": shelf}]}}));
    let kept = within(&mut net, &["Busy"], |shelf| shelf.drain_events().count());
    assert_eq!(kept, 0);
}
