//! A started net takes a turn more where its turn fired nothing but its
//! choice ended a hold that kept a net from launching (`rules/firing.md` 4,
//! `rules/nets-inside-nets.md` 21), as the library's run goes on there, and
//! then stops as the library's run ends, as in the Python runner's test of
//! the same net. It never takes two such turns in a row, so a reading that
//! the next turn does not bear out stops the run rather than spins it.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use petritype::{
    Clock, ExternalState, Guard, Lent, ManualTime, Net, NetBuilder, Priority, ReadArc, TakeArc,
    Timing,
};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

use crate::gate;

use gate::{Gate, Wakes, settle};

/// The start of the simulated clock.
const START: &str = "2030-01-01T00:00:00.000Z";

/// How long `Work` waits between its tries.
const WAIT: Duration = Duration::from_secs(10);

fn start() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_893_456_000)
}

/// The job was not done.
#[derive(Debug)]
struct NotDone;

impl std::fmt::Display for NotDone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("not done")
    }
}

impl std::error::Error for NotDone {}

/// The box, on `Boxes`, which has the first turn: `Work`, on a thread, fails its first
/// try and tries again `WAIT` later, its second try waiting at the gate, so
/// that the call that launches that try returns with it in flight; `Note`, inline, takes
/// from `Notes`, asking what `note` says. `Check`, reserved, reads the
/// order `Ship` would take with the box. Every net exposed, real time read
/// on `hand`.
fn boxed(gate: &Gate, hand: &ManualTime, note: Note) -> Result<Net, LoadError> {
    let mut inner = NetBuilder::new();
    inner.exposed();
    let jobs = inner.place::<u32>("Jobs");
    let worked = inner.place::<u32>("Worked");
    let notes = inner.place::<u32>("Notes");
    let noted = inner.place::<u32>("Noted");
    for place in [jobs, worked, notes, noted] {
        inner.serializable(place);
    }
    inner.seed(jobs, [1]);
    let held = gate.clone();
    let tried = Arc::new(Mutex::new(false));
    inner
        .transition(
            "Work",
            (TakeArc::new(jobs).named("job"),),
            (worked.named("worked"),),
            move |job: Lent<u32>| -> Result<(u32,), NotDone> {
                let first = !std::mem::replace(
                    &mut *tried.lock().unwrap_or_else(PoisonError::into_inner),
                    true,
                );
                if first {
                    return Err(NotDone);
                }
                held.pass();
                Ok((*job,))
            },
        )
        .tries(2)
        .wait_between_tries(Timing::after(WAIT));
    let mut noting = inner.transition(
        "Note",
        (TakeArc::new(notes).named("note"),),
        (noted.named("noted").passing_on("note"),),
        |note: Lent<u32>| (note.pass_on(),),
    );
    noting.inline();
    match note {
        Note::Plain => {}
        Note::NanPriority => {
            noting.priority(Priority::function("torn", ("note",), |_: &u32| f64::NAN));
        }
        Note::PanickingGuard => {
            noting.guard(Guard::function("legible", ("note",), |_: &u32| -> bool {
                panic!("the note is torn")
            }));
        }
    }
    let inner = inner.build()?;

    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(Clock::real().source(hand.clone()));
    let orders = b.place::<u32>("Orders");
    let boxes = b.place_nested::<Net>("Boxes");
    let shipped = b.place::<u32>("Shipped");
    b.serializable(orders);
    b.serializable(shipped);
    b.seed(orders, [7]);
    b.seed(boxes, [inner]);
    b.transition(
        "Check",
        (ReadArc::new(orders).named("order"),),
        (),
        |_: &u32| {},
    )
    .inline()
    .waits_for_launch()
    .priority(2.0);
    b.transition(
        "Ship",
        (
            TakeArc::new(boxes).named("box"),
            TakeArc::new(orders).named("order"),
        ),
        (shipped.named("shipped").passing_on("order"),),
        |_: Lent<Net>, order: Lent<u32>| (order.pass_on(),),
    )
    .inline();
    let mut net = b.build()?;
    net.had_its_turn();
    Ok(net)
}

/// What `Note` of [`boxed`] asks before it fires.
#[derive(Clone, Copy, Debug)]
enum Note {
    /// Nothing.
    Plain,
    /// A priority function that answers NaN, so that its net's choice
    /// cannot be made once it has a note.
    NanPriority,
    /// A guard that panics.
    PanickingGuard,
}

/// A box on `Boxes`, which has the first turn, whose `Fades` and `Goes`, inline, are
/// enabled from the first and due once `WAIT` and twice `WAIT` have passed.
/// Each reads external state, its guard saying yes only until it is due:
/// the turn in which it comes due, having asked it before, reads that a
/// turn more would fire it, and that turn's choice, asking again, does not
/// bear it out. `Peek`, of the net around, asked once the box had its turn,
/// says no, and moves real time, read on `hand`, on by `WAIT` at each of
/// its next `armed` calls.
fn fading(hand: &ManualTime, armed: &Arc<AtomicUsize>) -> Result<Net, LoadError> {
    let lit = |b: &mut NetBuilder, name: &str, guard: Guard, timing: Option<Timing>| {
        let light = b.place::<u32>(format!("{name} from"));
        b.seed(light, [1]);
        let mut made = b.transition(
            name,
            (TakeArc::new(light).named("light"),),
            (),
            |_: Lent<u32>| {},
        );
        made.inline()
            .reads_external_state(ExternalState::new().what("the light"))
            .guard(guard);
        if let Some(timing) = timing {
            made.timing(timing);
        }
    };
    let mut inner = NetBuilder::new();
    for (name, waits) in [("Fades", WAIT), ("Goes", 2 * WAIT)] {
        let hand = hand.clone();
        let until_due = Guard::function("lit", ("light",), move |_: &u32| hand.elapsed() < waits);
        lit(&mut inner, name, until_due, Some(Timing::after(waits)));
    }
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let boxes = b.place_nested::<Net>("Boxes");
    b.seed(boxes, [inner.build()?]);
    let (hand, armed) = (hand.clone(), Arc::clone(armed));
    let looked = Guard::function("looked", ("light",), move |_: &u32| {
        let left = armed.load(Ordering::SeqCst);
        if left > 0 {
            armed.store(left - 1, Ordering::SeqCst);
            hand.move_on(WAIT);
        }
        false
    });
    lit(&mut b, "Peek", looked, None);
    let mut net = b.build()?;
    net.had_its_turn();
    Ok(net)
}

struct H {
    owner: Owner,
    wakes: Wakes,
    gate: Gate,
    hand: ManualTime,
    moving: bool,
    next: u64,
}

impl H {
    /// [`boxed`], loaded on a simulated clock that stands still, or moves
    /// at rate 1 on real time the test moves by hand.
    fn boxed(moving: bool, note: Note) -> H {
        let gate = Gate::new();
        let hand = ManualTime::new(start());
        let (held, source) = (gate.clone(), hand.clone());
        H::load(
            NetEntry::new("boxed", move |_: &Params| boxed(&held, &source, note)),
            gate,
            hand,
            moving,
        )
    }

    /// [`fading`], loaded as [`boxed`](H::boxed) is, on a clock that moves.
    fn fading(armed: &Arc<AtomicUsize>) -> H {
        let hand = ManualTime::new(start());
        let (source, arming) = (hand.clone(), Arc::clone(armed));
        H::load(
            NetEntry::new("fading", move |_: &Params| fading(&source, &arming)),
            Gate::new(),
            hand,
            true,
        )
    }

    /// The net of `entry`, loaded with a thread limit of 2 on a simulated
    /// clock that stands still, or moves at rate 1 on `hand`.
    fn load(entry: NetEntry, gate: Gate, hand: ManualTime, moving: bool) -> H {
        let name = entry.name();
        let mut owner = Owner::new(vec![entry], Default::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        let mut h = H {
            owner,
            wakes,
            gate,
            hand,
            moving,
            next: 0,
        };
        let mut clock = json!({"kind": "simulated", "start": START});
        if moving {
            clock["rate"] = json!(1);
        }
        let lines = h.send("load", json!({"net": name, "threads": 2, "clock": clock}));
        assert_eq!(lines.last().unwrap()["result"]["status"], "loaded");
        h
    }

    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        let input = Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        });
        lines(settle(&mut self.owner, &self.wakes, input, false))
    }

    fn result(&mut self, method: &str, params: Value) -> Value {
        let lines = self.send(method, params);
        let last = lines.last().expect("an answer");
        assert!(last.get("result").is_some(), "{method}: {lines:#?}");
        last["result"].clone()
    }

    /// The labels of the tokens of `place` in the net `of`.
    fn values(&mut self, of: &Value, place: &str) -> Vec<Value> {
        let state = self.result("get_state", json!({"nested_id": of}));
        state["marking"]["places"][place]["tokens"]
            .as_array()
            .expect("a place")
            .iter()
            .map(|token| token["label"].clone())
            .collect()
    }

    /// The nested id of the net on `Boxes`.
    fn the_box(&mut self) -> Value {
        let state = self.result("get_state", json!({}));
        state["marking"]["places"]["Boxes"]["tokens"][0]["nets"][0]["nested_id"].clone()
    }

    /// `start`, then each tick the run asks for, each a turn, until it
    /// asks for none: what was told, and how many ticks it asked for. Fails
    /// past three, where the run spins.
    fn start_counting(&mut self, case: &str) -> (Vec<Value>, usize) {
        self.next += 1;
        let start = Input::Request(Request {
            id: self.next.to_string(),
            method: "start".into(),
            params: json!({}),
        });
        let mut told = lines(self.owner.handle(start));
        let mut ticks = 0;
        while self.owner.wants_tick() {
            ticks += 1;
            assert!(ticks <= 3, "{case}: the run spins: {told:#?}");
            told.extend(lines(self.owner.handle(Input::Tick)));
        }
        (told, ticks)
    }
}

/// [`boxed`], `Check` reserved and `Work`'s second try landed, the box
/// still held for `Ship`, with a note in `Notes`: the box's nested id.
fn landed_with_the_box_held(h: &mut H, case: &str) -> Value {
    let the_box = h.the_box();
    let reserved = h.result("fire", json!({"transition": "Check"}));
    assert_eq!(
        reserved["reserved"],
        json!([{"firing": 1, "transition": "Check"}]),
        "{case}"
    );
    // The firing that the fire launches inside fails its first try and waits
    // between tries, ended by nothing.
    let tried = h.result("fire", json!({}));
    let fired = &tried["firings"][0];
    assert_eq!(
        (&fired["firing"], &fired["transition"], &fired["nested_id"]),
        (&json!(1), &json!("Work"), &the_box),
        "{case}: {tried}"
    );
    h.wakes.take(1);
    lines(h.owner.handle(Input::Returned));
    if h.moving {
        h.hand.move_on(WAIT);
    } else {
        h.result("advance", json!({}));
    }
    // The step launches the try due first, and holds the box.
    let stepped = h.result("step", json!({}));
    assert_eq!(
        stepped["firings"],
        json!([]),
        "{case}: the choice holds the box"
    );
    h.gate.arrivals(1);
    h.result(
        "inject",
        json!({"place": "Notes", "token": 1, "nested_id": the_box}),
    );
    h.wakes.all_taken();
    h.gate.open();
    h.wakes.take(1);
    settle(&mut h.owner, &h.wakes, Input::Returned, false);
    assert_eq!(
        h.values(&the_box, "Worked"),
        [json!("1")],
        "{case}: Work landed before the run began"
    );
    the_box
}

fn lines(outgoing: Vec<Outgoing>) -> Vec<Value> {
    outgoing
        .into_iter()
        .filter_map(|outgoing| match outgoing {
            Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
            Outgoing::Exit => None,
        })
        .collect()
}

/// The params of the one `execution_stopped` of `lines`.
fn stopped(lines: &[Value]) -> Value {
    let found: Vec<&Value> = lines
        .iter()
        .filter(|line| line["method"] == "execution_stopped")
        .map(|line| &line["params"])
        .collect();
    assert_eq!(found.len(), 1, "{lines:#?}");
    found[0].clone()
}

/// `Work`'s second try lands before the run's first turn, the box still
/// held; that turn's choice ends the hold and fires nothing, `Ship` waiting
/// only for the reservation. A turn more fires `Note`, so the run takes it,
/// and then stops waiting for `Check`'s launch, as the library's run ends.
#[test]
fn a_started_net_fires_in_a_net_whose_hold_its_turn_ended_where_the_landing_came_first() {
    for moving in [false, true] {
        let case = format!("the clock moving: {moving}");
        let mut h = H::boxed(moving, Note::Plain);
        let the_box = landed_with_the_box_held(&mut h, &case);

        let found = stopped(&h.send("start", json!({})));
        assert_eq!(
            h.values(&the_box, "Noted"),
            [json!("1")],
            "{case}: the run stopped before the launch its turn's choice let: {found}"
        );
        assert_eq!(
            (
                &found["reason"],
                &found["waiting"]["kind"],
                &found["waiting"]["transition"]
            ),
            (&json!("waiting"), &json!("launch"), &json!("Check")),
            "{case}: {found}"
        );
    }
}

/// `Fades` comes due in the box as the run's first turn looks, and `Goes`
/// as its second does. The first turn fires nothing and reads that a turn
/// more would fire `Fades`, so it takes one; that turn fires nothing
/// either, and reads the same of `Goes`, but the run stops there rather
/// than going on again: one turn more, never two in a row.
#[test]
fn a_turn_more_that_launches_nothing_stops_the_started_net() {
    let armed = Arc::new(AtomicUsize::new(0));
    let mut h = H::fading(&armed);
    armed.store(2, Ordering::SeqCst);
    let (told, ticks) = h.start_counting("fading");
    assert_eq!(ticks, 1, "one turn more: {told:#?}");
    assert_eq!(armed.load(Ordering::SeqCst), 0, "each turn looked");
    let found = stopped(&told);
    assert_eq!(
        (&found["reason"], found.get("waiting")),
        (&json!("no_enabled_transitions"), None),
        "{found}"
    );
}

/// As the first test, but `Note` cannot be asked: its priority function
/// answers NaN, or its guard panics. The turn whose choice ended the hold
/// meets that as it reads whether a turn more would launch something, and
/// the run stops there, as the next turn's choice would stop it and saying
/// the same: it takes no turn more to meet it.
#[test]
fn a_started_net_stops_where_a_turn_more_would_meet_a_choice_that_fails() {
    for (note, error_type, said) in [
        (
            Note::NanPriority,
            "selection",
            "the priority of transition \"Note\" inside the net with nested_id {} is NaN",
        ),
        (
            Note::PanickingGuard,
            "panic",
            "the net's own code panicked: the note is torn",
        ),
    ] {
        for moving in [false, true] {
            let case = format!("{note:?}, the clock moving: {moving}");
            let mut h = H::boxed(moving, note);
            let the_box = landed_with_the_box_held(&mut h, &case);
            let (told, ticks) = h.start_counting(&case);
            assert_eq!(ticks, 0, "{case}: no turn more: {told:#?}");
            let found = stopped(&told);
            assert_eq!(
                (&found["reason"], &found["error_type"]),
                (&json!("transition_failed"), &json!(error_type)),
                "{case}: {found}"
            );
            let said = format!(
                "the run's next firing met an error before any launch: {}",
                said.replace("{}", the_box.as_str().expect("a nested id"))
            );
            let message = found["message"].as_str().expect("a message");
            assert!(message.starts_with(&said), "{case}: {message}");
            assert_eq!(h.values(&the_box, "Noted"), Vec::<Value>::new(), "{case}");
        }
    }
}
