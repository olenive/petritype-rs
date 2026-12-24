//! An error answered to a `fire`, a `step`, a `launch`, a `cancel` or a press
//! of one takes the request's number wherever the request's own change
//! stands: once it has launched, reserved or cancelled a firing itself,
//! whatever the error's code. Sent again under that number, it is refused
//! `overtaken` and changes nothing. A `net_function_failed` says what the
//! request had done, `after 2 reservations` or `after the cancel` say
//! (PROTOCOL.md §3, §6.3, §6.7).

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use petritype::control::Control;
use petritype::{
    Command, Event, Guard, Inside, Lent, Loan, Net, NetBuilder, Observing, TakeArc, TieBreak,
    Timing,
};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

/// Which event the observer panics at, in the loaded net or inside it.
type Told = fn(&Event) -> bool;

const FAILED: Told = |event| matches!(event, Event::Failed { .. });
const RESERVED: Told = |event| matches!(event, Event::Reserved { .. });
const LAUNCHED: Told = |event| matches!(event, Event::Launched { .. });
const NOTHING: Told = |_| false;

/// `File` waits for its launch, its guard panicking for the paper
/// `breaks_at`, with a control that fires it, one that launches it and two
/// that cancel it.
fn filing(breaks_at: u32) -> NetBuilder {
    let mut b = NetBuilder::new();
    b.exposed();
    let papers = b.place::<u32>("Papers");
    let filed = b.place::<u32>("Filed");
    b.seed(papers, [1, 2, 3]);
    let file = b
        .transition(
            "File",
            (TakeArc::new(papers).named("paper"),),
            (filed.named("filed"),),
            |paper: Lent<u32>| (*paper,),
        )
        .guard(Guard::function("fits", ("paper",), move |paper: &u32| {
            assert!(*paper != breaks_at, "the guard broke");
            true
        }))
        .auto_concurrency(3)
        .waits_for_launch()
        .inline()
        .id();
    b.control(Control::fire("file", "File", file));
    b.control(Control::launch("file it", "File it", file));
    b.control(Control::cancel("cancel", "Cancel", file));
    b.control(Control::button("cancel 1", "Cancel 1", |_, _| {
        Ok(Some(Command::cancel(petritype::FiringId::new(1))))
    }));
    b
}

/// The net `b` builds, not checking what it keeps, which would ask the guard
/// too, with an observer, told of the nets inside too, that panics as it is
/// told of what `told` picks.
fn watched(b: NetBuilder, told: Told) -> Result<Net, LoadError> {
    let mut net = b.build()?;
    net.check_kept_answers(false);
    net.observe_with(
        move |event, _, _| {
            let event = match event {
                Event::Subnet { event, .. } => event,
                event => event,
            };
            assert!(!told(event), "the observer broke");
        },
        Observing {
            inside: Inside::Yes,
            stop_on_failure: true,
        },
    );
    Ok(net)
}

/// [`filing`] in the subnet place `Hall`.
fn in_a_hall(told: Told) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    b.exposed();
    let mut inner = filing(0).build()?;
    inner.check_kept_answers(false);
    b.subnet_place("Hall", inner);
    watched(b, told)
}

struct H {
    owner: Owner,
    next: u64,
}

impl H {
    fn loaded(factory: impl Fn() -> Result<Net, LoadError> + Send + Sync + 'static) -> H {
        let entry = NetEntry::new("net", move |_: &Params| factory());
        let mut h = H {
            owner: Owner::new(vec![entry], Default::default(), Duration::from_secs(30)),
            next: 0,
        };
        let clock = json!({"kind": "simulated", "start": "2026-12-23T09:00:00.000Z"});
        h.send("load", json!({"net": "net", "clock": clock}));
        h
    }

    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        self.owner
            .handle(Input::Request(Request {
                id: self.next.to_string(),
                method: method.into(),
                params,
            }))
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
                Outgoing::Exit => None,
            })
            .collect()
    }

    /// The highest number applied from the viewer `anna`, 0 for none.
    fn highest(&mut self) -> u64 {
        let mut last = 0;
        while let Some(applied) =
            self.send("stop", numbered(last + 1, json!({})))[0]["error"]["data"]["last_applied"]
                .as_u64()
        {
            last = applied;
        }
        last
    }

    /// Sends `method` numbered 1 and checks that it is answered `error`; and
    /// sent again so, that it is overtaken and changes nothing. Gives the
    /// lines before the answer.
    fn applied_once(&mut self, method: &str, params: &Value, error: Value) -> Vec<Value> {
        let mut lines = self.send(method, numbered(1, params.clone()));
        let answer = lines.pop().expect("an answer");
        assert_eq!(answer["error"], error, "{method} {params}: {lines:#?}");
        let before = self.send("get_state", json!({}))[0]["result"].clone();
        let again = self.send(method, numbered(1, params.clone()));
        assert_eq!(again.len(), 1, "{method} {params}: {again:#?}");
        assert_eq!(again[0]["error"]["code"], "overtaken", "{method} {params}");
        let after = self.send("get_state", json!({}))[0]["result"].clone();
        assert_eq!(after, before, "{method} {params}");
        lines
    }

    /// The ids of the firings of `File` reserved in the net at `path`.
    fn reserved(&mut self, path: Value) -> Vec<u64> {
        let state = self.send("get_state", json!({ "path": path }));
        state[0]["result"]["transitions"]["File"]["reserved"]
            .as_array()
            .expect("a list")
            .iter()
            .map(|each| each["firing"].as_u64().expect("an id"))
            .collect()
    }
}

fn numbered(number: u64, mut params: Value) -> Value {
    params["viewer"] = "anna".into();
    params["request_number"] = number.into();
    params
}

fn met(act: &str, when: &str, said: &str) -> Value {
    json!({
        "message": format!("{act} met an error {when}: the net's own code panicked: {said}"),
        "code": "net_function_failed",
    })
}

/// The methods of `lines`, those of a net inside by their own.
fn methods(lines: &[Value]) -> Vec<&str> {
    lines
        .iter()
        .filter_map(|line| match line["method"].as_str()? {
            "nested" => line["params"]["event"]["method"].as_str(),
            method => Some(method),
        })
        .collect()
}

/// Told after its own lines, and sent again it cancels no other reservation.
#[test]
fn a_cancel_an_observer_met_takes_its_number_and_is_applied_once() {
    for (method, params, act) in [
        (
            "cancel",
            json!({"transition": "File"}),
            "cancelling \"File\"",
        ),
        ("cancel", json!({"firing": 1}), "cancelling firing 1"),
        (
            "press",
            json!({"control": "cancel"}),
            "a press of \"cancel\"",
        ),
        (
            "press",
            json!({"control": "cancel 1"}),
            "a press of \"cancel 1\"",
        ),
    ] {
        let mut h = H::loaded(|| watched(filing(0), FAILED));
        h.send("fire", json!({"transition": "File"}));
        h.send("fire", json!({"transition": "File"}));
        let error = met(act, "after the cancel", "the observer broke");
        let lines = h.applied_once(method, &params, error);
        assert_eq!(methods(&lines), ["failed", "enabled"], "{act}");
        assert_eq!(lines[0]["params"]["firing"], 1);
        assert_eq!(h.reserved(Value::Null), [2], "{act}");
    }
}

#[test]
fn a_cancel_in_a_net_inside_that_an_observer_met_is_applied_once() {
    let mut h = H::loaded(|| in_a_hall(FAILED));
    h.send("fire", json!({}));
    h.send("fire", json!({}));
    let hall = json!([{"place": "Hall"}]);
    assert_eq!(h.reserved(hall.clone()), [1, 2]);
    let error = met(
        "cancelling \"File\"",
        "after the cancel",
        "the observer broke",
    );
    let lines = h.applied_once(
        "cancel",
        &json!({"transition": "File", "path": hall.clone()}),
        error,
    );
    assert_eq!(methods(&lines), ["failed", "enabled"]);
    assert_eq!(h.reserved(hall), [2]);
}

/// `Retry`, inline, fails its first try, the next due 10 seconds after, its
/// deadline 5 seconds after its launch; `File` as in [`filing`].
fn late() -> NetBuilder {
    let mut b = filing(0);
    let jobs = b.place::<u32>("Jobs");
    b.seed(jobs, [7]);
    b.transition(
        "Retry",
        (TakeArc::new(jobs).named("job"),),
        (),
        |_: Lent<u32>| Err::<(), _>(std::io::Error::other("declined")),
    )
    .tries(2)
    .wait_between_tries(Timing::after(Duration::from_secs(10)))
    .net_time_deadline(Timing::after(Duration::from_secs(5)))
    .inline();
    b
}

/// The cancel of a firing between tries, by its id, stands as one of a
/// reservation does.
#[test]
fn a_cancel_of_a_firing_between_tries_that_an_observer_met_is_applied() {
    let mut h = H::loaded(|| watched(late(), FAILED));
    h.send("fire", json!({"transition": "Retry"}));
    let error = met(
        "cancelling firing 1",
        "after the cancel",
        "the observer broke",
    );
    h.applied_once("cancel", &json!({"firing": 1}), error);
}

/// The request finds a firing past its deadline and fails it, the observer
/// panicking at that: it cancelled nothing yet, and sent again it does.
#[test]
fn an_error_met_before_the_cancel_takes_no_number() {
    for (method, params, act) in [
        (
            "cancel",
            json!({"transition": "File"}),
            "cancelling \"File\"",
        ),
        (
            "press",
            json!({"control": "cancel"}),
            "a press of \"cancel\"",
        ),
    ] {
        let first: Told = |event| {
            matches!(event, Event::Failed { kind, .. }
                if *kind == petritype::FailureKind::DeadlinePassed)
        };
        let mut h = H::loaded(move || watched(late(), first));
        h.send("fire", json!({"transition": "File"}));
        h.send("fire", json!({"transition": "Retry"}));
        h.send("advance", json!({"by": 5}));
        let lines = h.send(method, numbered(1, params.clone()));
        assert_eq!(methods(&lines)[0], "failed", "{act}: {lines:#?}");
        assert_eq!(
            lines.last().unwrap()["error"],
            met(act, "before any launch", "the observer broke")
        );
        assert_eq!(h.reserved(Value::Null), [1], "{act}");

        let lines = h.send(method, numbered(1, params));
        assert!(
            lines.last().unwrap().get("result").is_some(),
            "{act}: {lines:#?}"
        );
        assert!(h.reserved(Value::Null).is_empty(), "{act}");
        assert_eq!(h.highest(), 1, "{act}");
    }
}

#[test]
fn a_reservation_an_observer_met_takes_its_number_and_is_made_once() {
    let alone = || watched(filing(0), RESERVED);
    let inside = || in_a_hall(RESERVED);
    type Factory = fn() -> Result<Net, LoadError>;
    for (factory, path, method, params, act) in [
        (
            alone as Factory,
            Value::Null,
            "fire",
            json!({"transition": "File"}),
            "firing \"File\" by name",
        ),
        (alone, Value::Null, "fire", json!({}), "a firing"),
        (
            inside,
            json!([{"place": "Hall"}]),
            "fire",
            json!({}),
            "a firing",
        ),
        (alone, Value::Null, "step", json!({}), "a step"),
        (
            alone,
            Value::Null,
            "press",
            json!({"control": "file"}),
            "a press of \"file\"",
        ),
    ] {
        let mut h = H::loaded(factory);
        let error = met(act, "after 1 reservation", "the observer broke");
        let lines = h.applied_once(method, &params, error);
        assert_eq!(methods(&lines), ["reserved", "enabled"], "{act}");
        assert_eq!(h.reserved(path), [1], "{act}");
    }
}

/// No observer: the step reserves a firing for each paper before the one its
/// guard panics for.
#[test]
fn a_step_whose_guard_failed_after_a_reservation_takes_its_number() {
    for (breaks_at, when) in [(2, "after 1 reservation"), (3, "after 2 reservations")] {
        let mut h = H::loaded(move || watched(filing(breaks_at), NOTHING));
        h.applied_once("step", &json!({}), met("a step", when, "the guard broke"));
        let made: Vec<u64> = (1..u64::from(breaks_at)).collect();
        assert_eq!(h.reserved(Value::Null), made);
    }
    let mut h = H::loaded(|| watched(filing(1), NOTHING));
    let lines = h.send("step", numbered(1, json!({})));
    assert_eq!(
        lines.last().unwrap()["error"],
        met("a step", "before any launch", "the guard broke")
    );
    assert!(h.reserved(Value::Null).is_empty());
    assert_eq!(h.highest(), 0);
}

/// A step that launches `Post` between two reservations says both, and so does the
/// turn of a run, of itself.
#[test]
fn an_error_after_a_launch_and_a_reservation_says_both() {
    let factory = || {
        let mut b = filing(3);
        b.tie_break(TieBreak::RoundRobin);
        let letters = b.place::<u32>("Letters");
        b.seed(letters, [7]);
        b.transition(
            "Post",
            (TakeArc::new(letters).named("letter"),),
            (),
            |_: Lent<u32>| {},
        )
        .inline();
        watched(b, NOTHING)
    };
    let mut h = H::loaded(factory);
    let error = met(
        "a step",
        "after 1 launch and 2 reservations",
        "the guard broke",
    );
    h.applied_once("step", &json!({}), error);

    let mut h = H::loaded(|| watched(filing(0), RESERVED));
    let lines = h.send("start", json!({}));
    let stopped = &lines.last().expect("a stop")["params"];
    assert_eq!(
        stopped["message"],
        met(
            "the run's next firing",
            "after 1 reservation",
            "the observer broke"
        )["message"],
        "{lines:#?}"
    );
}

/// `Post`, inline, launches, or `File` is reserved, before the step comes to
/// `Send`, async, which no executor takes: a refusal by its code, though
/// what the step did before stands.
#[test]
fn a_refusal_after_the_request_s_own_change_takes_its_number() {
    for reserves in [false, true] {
        let mut h = H::loaded(move || {
            let mut b = NetBuilder::new();
            let letters = b.place::<u32>("Letters");
            let mails = b.place::<u32>("Mails");
            b.seed(letters, [7]);
            b.seed(mails, [8]);
            let mut post = b.transition(
                "Post",
                (TakeArc::new(letters).named("letter"),),
                (),
                |_: Lent<u32>| {},
            );
            post.inline();
            if reserves {
                post.waits_for_launch();
            }
            b.transition_async(
                "Send",
                (TakeArc::new(mails).named("mail"),),
                (),
                |_: Loan<u32>| async {},
            );
            watched(b, NOTHING)
        });
        let lines = h.send("step", numbered(1, json!({})));
        let [first, .., answer] = &lines[..] else {
            panic!("{lines:#?}");
        };
        let told = if reserves { "reserved" } else { "launched" };
        assert_eq!(first["method"], told);
        assert_eq!(answer["error"]["code"], "no_spawner");
        assert_eq!(h.highest(), 1);
    }
}

/// `File` is not reserved: refused, a `launch` or a `cancel` takes no number
/// though a try it found due launched, the observer's panic at a launch that
/// is its own taking it.
#[test]
fn a_try_a_request_found_due_is_not_its_own_change() {
    let factory = |told| {
        move || {
            let mut b = filing(0);
            let jobs = b.place::<u32>("Jobs");
            b.seed(jobs, [7]);
            let failed = AtomicBool::new(false);
            b.transition(
                "Retry",
                (TakeArc::new(jobs).named("job"),),
                (),
                move |_: Lent<u32>| assert!(failed.swap(true, Ordering::SeqCst), "declined"),
            )
            .tries(2)
            .wait_between_tries(Timing::after(Duration::from_secs(1)))
            .inline();
            watched(b, told)
        }
    };
    for method in ["launch", "cancel"] {
        let mut h = H::loaded(factory(NOTHING));
        h.send("fire", json!({"transition": "Retry"}));
        h.send("switch_off", json!({"transition": "Retry"}));
        h.send("advance", json!({"by": 1}));
        h.send("switch_on", json!({"transition": "Retry"}));
        let lines = h.send(method, numbered(1, json!({"transition": "File"})));
        assert_eq!(methods(&lines)[0], "try_launched", "{method}: {lines:#?}");
        assert_eq!(lines.last().unwrap()["error"]["code"], "not_reserved");
        assert_eq!(h.highest(), 0, "{method}");
    }

    let mut h = H::loaded(factory(LAUNCHED));
    h.send("fire", json!({"transition": "File"}));
    let error = met("launching \"File\"", "after 1 launch", "the observer broke");
    h.applied_once("launch", &json!({"transition": "File"}), error);
}
