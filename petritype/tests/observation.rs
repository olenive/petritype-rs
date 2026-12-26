//! Observation: an observer is called at every change of a net and of the
//! nets inside it, with the event, the way down and the net as the event
//! left it; and a net that nothing observes builds no event and makes no
//! text for one.

use std::error::Error;
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use petritype::drivers::{self, Limits, Mode, RunSignal};
use petritype::{
    Event, InhibitorArc, Inside, Lent, Nested, Net, NetBuilder, NetId, ObserverId, Observing,
    PathStep, PlaceRef, Reach, TakeArc, TransitionId,
};

use crate::support;
use support::Waiting;
use support::gate::{Deadline, Gate, within_patience};

// ----- what an observer saw ---------------------------------------------------

/// One call of an observer: the event, the way down, and how the net it
/// happened in stood then.
#[derive(Debug, Clone, PartialEq)]
struct Seen {
    event: Event,
    way: Vec<PathStep>,
    net: NetId,
    in_flight: Vec<TransitionId>,
    /// The count of every place of that net, in place order.
    counts: Vec<usize>,
}

type Log = Arc<Mutex<Vec<Seen>>>;

/// Attaches an observer that writes down every call.
fn watch(net: &mut Net, inside: Inside) -> (ObserverId, Log) {
    let log: Log = Arc::default();
    let kept = Arc::clone(&log);
    let id = net.observe_with(
        move |event, way, net| {
            kept.lock().unwrap().push(Seen {
                event: event.clone(),
                way: way.to_vec(),
                net: net.id(),
                in_flight: net.in_flight(),
                counts: net.places().map(|(_, info)| info.count).collect(),
            });
        },
        inside,
    );
    (id, log)
}

fn seen(log: &Log) -> Vec<Seen> {
    log.lock().unwrap().clone()
}

/// A firing's two moments, by kind, firing and transition, for the order.
fn moment(event: &Event) -> Option<(&'static str, u64, TransitionId)> {
    match event {
        Event::Launched {
            firing, transition, ..
        } => Some(("launched", firing.get(), *transition)),
        Event::Landed {
            firing, transition, ..
        } => Some(("landed", firing.get(), *transition)),
        _ => None,
    }
}

// ----- a token and an error that count how often they are written ------------

/// A token whose rendering counts its calls: its label is its `Debug`.
#[derive(Clone)]
struct Loud {
    renders: Arc<AtomicUsize>,
}

impl fmt::Debug for Loud {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.renders.fetch_add(1, Ordering::SeqCst);
        f.write_str("Loud")
    }
}

impl fmt::Display for Loud {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.renders.fetch_add(1, Ordering::SeqCst);
        f.write_str("Loud")
    }
}

/// A transition function's error whose text counts how often it is made.
#[derive(Debug)]
struct Told(Arc<AtomicUsize>);

impl fmt::Display for Told {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fetch_add(1, Ordering::SeqCst);
        f.write_str("the last stage refuses")
    }
}

impl Error for Told {}

/// A three-stage line of `Loud` tokens whose last stage fails: `Start` to
/// `Middle` to `End`, then `Refuse` takes from `End` and fails.
fn loud_line(tokens: usize, renders: &Arc<AtomicUsize>, texts: &Arc<AtomicUsize>) -> Net {
    line(tokens, renders, texts, true)
}

/// [`loud_line`], whose last stage fails if `fails`, else lets the token go.
fn line(tokens: usize, renders: &Arc<AtomicUsize>, texts: &Arc<AtomicUsize>, fails: bool) -> Net {
    let mut b = NetBuilder::new();
    let start = b.place::<Loud>("Start");
    let middle = b.place::<Loud>("Middle");
    let end = b.place::<Loud>("End");
    b.seed(
        start,
        (0..tokens).map(|_| Loud {
            renders: Arc::clone(renders),
        }),
    );
    b.transition(
        "Begin",
        (TakeArc::new(start).named("start"),),
        (middle.named("middle").passing_on("start"),),
        |token: Lent<Loud>| (token.pass_on(),),
    );
    b.transition(
        "Finish",
        (TakeArc::new(middle).named("middle"),),
        (end.named("end").passing_on("middle"),),
        |token: Lent<Loud>| (token.pass_on(),),
    );
    let texts = Arc::clone(texts);
    b.transition(
        "Refuse",
        (TakeArc::new(end).named("end"),),
        (),
        move |_: Lent<Loud>| -> Result<(), Told> {
            if fails {
                Err(Told(Arc::clone(&texts)))
            } else {
                Ok(())
            }
        },
    );
    b.build().expect("a line")
}

/// A net carrying a `loud_line` in a token, so that its firings are inside.
fn carrying(inner: Net) -> (Net, PlaceRef<Net>) {
    let mut b = NetBuilder::new();
    let yard = b.place_nested::<Net>("Yard");
    b.seed(yard, [inner]);
    (b.build().expect("a yard"), yard)
}

// ----- B. a net that nothing observes pays nothing ---------------------------

#[test]
fn an_unobserved_net_makes_no_text_and_keeps_no_record_through_a_run() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let (renders, texts) = (Arc::default(), Arc::default());
        let mut net = loud_line(3, &renders, &texts);
        let failed = drivers::run(&mut net, mode, Limits::default());
        assert!(failed.is_err(), "the last stage fails");
        assert_eq!(
            renders.load(Ordering::SeqCst),
            0,
            "{mode:?}: no token was written"
        );
        assert_eq!(
            texts.load(Ordering::SeqCst),
            0,
            "{mode:?}: no failure's text was made"
        );
        assert_eq!(net.drain_events().count(), 0, "{mode:?}: nothing was kept");
        assert!(
            net.state_counter() > 0,
            "{mode:?}: every change still counts"
        );
        assert!(net.counts().launched > 0, "{mode:?}: and every firing");
    }
}

#[test]
fn the_nets_inside_an_unobserved_net_make_no_text_either() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let (renders, texts) = (Arc::default(), Arc::default());
        let (mut net, _) = carrying(loud_line(2, &renders, &texts));
        let failed = drivers::run(&mut net, mode, Limits::default());
        assert!(failed.is_err(), "the inner line's last stage fails");
        assert_eq!(renders.load(Ordering::SeqCst), 0, "{mode:?}");
        assert_eq!(texts.load(Ordering::SeqCst), 0, "{mode:?}");
        assert_eq!(net.drain_events().count(), 0, "{mode:?}");
        assert!(
            net.state_counter() > 0,
            "{mode:?}: an inner change counts outside"
        );
    }
}

#[test]
fn an_observed_net_makes_the_failure_s_text_once() {
    let (renders, texts) = (Arc::default(), Arc::default());
    let mut net = loud_line(1, &renders, &texts);
    net.record_events(true);
    assert!(drivers::run(&mut net, Mode::Sequential, Limits::default()).is_err());
    assert_eq!(texts.load(Ordering::SeqCst), 1, "for the `Failed` kept");
    assert!(net.drain_events().any(
        |event| matches!(event, Event::Failed { error, .. } if error == "the last stage refuses")
    ));
}

#[test]
fn the_version_and_the_counts_do_not_depend_on_observation() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        // A line that ends nothing early, so that what a concurrent run
        // does is the same whichever transition function comes home first.
        let run = |observed: bool| {
            let (renders, texts) = (Arc::default(), Arc::default());
            let (mut net, _) = carrying(line(3, &renders, &texts, false));
            if observed {
                net.record_events(true);
                watch(&mut net, Inside::Yes);
            }
            drivers::run(&mut net, mode, Limits::default()).expect("nothing fails");
            let recorded = net.drain_events().count() as u64;
            (net.state_counter(), net.counts(), recorded)
        };
        let (version, counts, _) = run(false);
        let (observed_version, observed_counts, recorded) = run(true);
        assert_eq!(version, observed_version, "{mode:?}");
        assert_eq!(counts, observed_counts, "{mode:?}");
        assert_eq!(
            recorded, version,
            "{mode:?}: the record holds one event per change"
        );
    }
}

#[test]
fn an_observer_attached_mid_run_sees_every_later_change_in_order_and_none_before() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let middle = b.place::<u32>("Middle");
        let out = b.place::<u32>("Out");
        b.seed(inbox, 0..8);
        b.transition(
            "Double",
            (TakeArc::new(inbox).named("inbox"),),
            (middle.named("middle"),),
            |n: Lent<u32>| (*n * 2,),
        );
        b.transition(
            "AddOne",
            (TakeArc::new(middle).named("middle"),),
            (out.named("out"),),
            |n: Lent<u32>| (*n + 1,),
        );
        let mut net = b.build().expect("a line");

        let bell = RunSignal::new();
        let mut rounds = 0;
        let mut attached = None;
        drivers::run_indefinitely(&mut net, mode, None, &bell, |net| {
            rounds += 1;
            if rounds == 3 {
                // From here on, both: the record is what the observer is
                // checked against.
                let (_, log) = watch(net, Inside::Yes);
                net.record_events(true);
                attached = Some((net.state_counter(), log));
            }
            if net.count(out.id()) == 8 && net.in_flight().is_empty() {
                bell.stop();
            }
        })
        .expect("nothing fails");

        let (version, log) = attached.expect("attached in the third round");
        let recorded: Vec<Event> = net.drain_events().collect();
        let told: Vec<Event> = seen(&log).into_iter().map(|seen| seen.event).collect();
        assert!(
            !told.is_empty(),
            "{mode:?}: changes came after the attachment"
        );
        assert_eq!(told, recorded, "{mode:?}: every one, in order");
        assert_eq!(
            told.len() as u64,
            net.state_counter() - version,
            "{mode:?}: one call per change since, none from before"
        );
    }
}

// ----- C. the purpose: every step a net takes, shown ---------------------------

#[test]
fn a_round_that_launches_in_several_steps_is_told_launch_by_launch_and_landing_by_landing() {
    // `Free` waits, by an inhibitor arc, for `Gate` to be empty: the first
    // step of the round launches `Open`, which takes the gate's token, and
    // the second launches `Free` twice. All three land in the round's land
    // phase, in the order launched. The functions are inline, so all three
    // have come home by then, whatever the clock says.
    let mut b = NetBuilder::new();
    let gate = b.place::<u32>("Gate");
    let queue = b.place::<u32>("Queue");
    let out = b.place::<u32>("Out");
    b.seed(gate, [1]);
    b.seed(queue, [10, 20]);
    let open = b
        .transition(
            "Open",
            (TakeArc::new(gate).named("gate"),),
            (out.named("out").passing_on("gate"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .inline()
        .id();
    let free = b
        .transition(
            "Free",
            (TakeArc::new(queue).named("queue"),),
            (out.named("out").passing_on("queue"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .inhibitor(InhibitorArc::new(gate).named("gate_empty"))
        .inline()
        .auto_concurrency(2)
        .id();
    let mut net = b.build().expect("a gate");
    let (_, log) = watch(&mut net, Inside::Yes);

    drivers::run(&mut net, Mode::Concurrent, Limits::default()).expect("nothing fails");

    let seen = seen(&log);
    let order: Vec<_> = seen.iter().filter_map(|seen| moment(&seen.event)).collect();
    assert_eq!(
        order,
        [
            ("launched", 1, open),
            ("launched", 2, free),
            ("launched", 3, free),
            ("landed", 1, open),
            ("landed", 2, free),
            ("landed", 3, free),
        ],
        "each launch and each landing a call of its own"
    );
    // Gate, Queue, Out: each launch shows its firing in flight and its
    // token taken, and nothing landed yet.
    let at_launch: Vec<_> = seen
        .iter()
        .filter(|seen| matches!(seen.event, Event::Launched { .. }))
        .map(|seen| (seen.in_flight.clone(), seen.counts.clone()))
        .collect();
    assert_eq!(
        at_launch,
        [
            (vec![open], vec![0, 2, 0]),
            (vec![open, free], vec![0, 1, 0]),
            (vec![open, free], vec![0, 0, 0]),
        ]
    );
    let outs: Vec<usize> = seen
        .iter()
        .filter(|seen| matches!(seen.event, Event::Landed { .. }))
        .map(|seen| seen.counts[2])
        .collect();
    assert_eq!(outs, [1, 2, 3], "each landing shows its own token placed");
    assert!(
        seen.iter()
            .all(|seen| seen.way.is_empty() && seen.net == net.id())
    );
}

#[test]
fn a_run_one_firing_at_a_time_is_told_in_flight_and_landed() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1, 2]);
    let double = b
        .transition(
            "Double",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"),),
            |n: Lent<u32>| (*n * 2,),
        )
        .id();
    let mut net = b.build().expect("a net");
    let (_, log) = watch(&mut net, Inside::Yes);

    drivers::run(&mut net, Mode::Sequential, Limits::default()).expect("nothing fails");

    let told: Vec<_> = seen(&log)
        .into_iter()
        .map(|seen| (moment(&seen.event), seen.in_flight, seen.counts))
        .collect();
    assert_eq!(
        told,
        [
            (Some(("launched", 1, double)), vec![double], vec![1, 0]),
            (Some(("landed", 1, double)), vec![], vec![1, 1]),
            (Some(("launched", 2, double)), vec![double], vec![0, 1]),
            (Some(("landed", 2, double)), vec![], vec![0, 2]),
        ]
    );
}

/// A one-job worker net, its job seeded, for a token to carry.
fn worker() -> (Net, TransitionId) {
    let mut b = NetBuilder::new();
    let todo = b.place::<u32>("Todo");
    let done = b.place::<u32>("Done");
    b.seed(todo, [7]);
    let work = b
        .transition(
            "Work",
            (TakeArc::new(todo).named("todo"),),
            (done.named("done").passing_on("todo"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .id();
    (b.build().expect("a worker"), work)
}

/// A token carrying one net, named.
#[derive(Debug)]
struct Bus {
    cabin: Net,
}

impl Nested for Bus {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![("cabin", &self.cabin)]
    }
    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        vec![("cabin", &mut self.cabin)]
    }
}

#[test]
fn an_inner_firing_is_told_to_an_observer_inside_and_to_one_of_the_inner_net_alone() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let (cabin, work) = worker();
        let cabin_id = cabin.id();
        let mut b = NetBuilder::new();
        let yard = b.place_nested::<Bus>("Yard");
        b.seed(yard, [Bus { cabin }]);
        let mut net = b.build().expect("a yard");
        let (token, _) = net.tokens(yard.id()).next().expect("the bus");

        let (_, inside) = watch(&mut net, Inside::Yes);
        let (_, own) = watch(&mut net, Inside::No);
        let alone = net
            .nested_scope(yard.id(), token, |nets| watch(nets[0].1, Inside::No).1)
            .expect("the bus is there");

        drivers::run(&mut net, mode, Limits::default()).expect("nothing fails");

        let way = vec![PathStep::Token {
            place: yard.id(),
            token,
            net: "cabin".to_owned(),
        }];
        // Todo, Done in the cabin.
        let expected = |way: &Vec<PathStep>| {
            vec![
                (
                    Some(("launched", 1, work)),
                    way.clone(),
                    cabin_id,
                    vec![work],
                    vec![0, 0],
                ),
                (
                    Some(("landed", 1, work)),
                    way.clone(),
                    cabin_id,
                    vec![],
                    vec![0, 1],
                ),
            ]
        };
        let told = |log: &Log| -> Vec<_> {
            seen(log)
                .into_iter()
                .map(|seen| {
                    (
                        moment(&seen.event),
                        seen.way,
                        seen.net,
                        seen.in_flight,
                        seen.counts,
                    )
                })
                .collect()
        };
        assert_eq!(
            told(&inside),
            expected(&way),
            "{mode:?}: with the way down and the inner net"
        );
        assert_eq!(
            told(&alone),
            expected(&Vec::new()),
            "{mode:?}: its own, no way down"
        );
        assert!(
            seen(&own).is_empty(),
            "{mode:?}: the outer net itself fired nothing"
        );
    }
}

#[test]
fn a_subnet_s_firing_is_told_with_the_subnet_place_as_the_way_down() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let (level, work) = worker();
        let level_id = level.id();
        let mut b = NetBuilder::new();
        let room = b.subnet_place("Room", level);
        let mut net = b.build().expect("a house");
        let (_, inside) = watch(&mut net, Inside::Yes);
        let (_, own) = watch(&mut net, Inside::No);

        drivers::run(&mut net, mode, Limits::default()).expect("nothing fails");

        let told: Vec<_> = seen(&inside)
            .into_iter()
            .map(|seen| (moment(&seen.event), seen.way, seen.net))
            .collect();
        let way = vec![PathStep::Subnet { place: room.id() }];
        assert_eq!(
            told,
            [
                (Some(("launched", 1, work)), way.clone(), level_id),
                (Some(("landed", 1, work)), way, level_id),
            ],
            "{mode:?}"
        );
        assert!(seen(&own).is_empty(), "{mode:?}");
    }
}

#[test]
fn a_net_that_arrives_after_the_observer_is_observed_from_its_arrival_on() {
    let mut b = NetBuilder::new();
    let yard = b.place_nested::<Bus>("Yard");
    b.port(yard);
    let mut net = b.build().expect("an empty yard");
    let (_, log) = watch(&mut net, Inside::Yes);

    let (cabin, work) = worker();
    let cabin_id = cabin.id();
    let token = net.put(yard, Bus { cabin });
    net.fire_choice_and_wait()
        .expect("nothing fails")
        .expect("the cabin works");

    let told: Vec<_> = seen(&log)
        .into_iter()
        .map(|seen| (moment(&seen.event), seen.way.len(), seen.net))
        .collect();
    assert_eq!(
        told,
        [
            (None, 0, net.id()),
            (Some(("launched", 1, work)), 1, cabin_id),
            (Some(("landed", 1, work)), 1, cabin_id),
        ]
    );
    assert!(matches!(seen(&log)[0].event, Event::Added { token: added, .. } if added == token));
}

#[test]
fn a_write_through_a_scope_is_told_with_the_inner_net_as_it_left_it() {
    let mut b = NetBuilder::new();
    let todo = b.place::<u32>("Todo");
    b.place::<u32>("Done");
    b.port(todo);
    b.seed(todo, [7]);
    let cabin = b.build().expect("a cabin");
    let mut b = NetBuilder::new();
    let yard = b.place_nested::<Bus>("Yard");
    b.seed(yard, [Bus { cabin }]);
    b.exposed();
    let mut net = b.build().expect("a yard");
    let (token, _) = net.tokens(yard.id()).next().expect("the bus");
    let (_, log) = watch(&mut net, Inside::Yes);

    net.nested_scope(yard.id(), token, |nets| {
        let todo = nets[0].1.place_ref::<u32>("Todo").expect("a todo");
        nets[0].1.put(todo, 8);
        nets[0].1.put(todo, 9);
    })
    .expect("the bus is there");

    let told: Vec<_> = seen(&log)
        .into_iter()
        .map(|seen| (seen.way.len(), seen.counts))
        .collect();
    assert_eq!(
        told,
        [(1, vec![2, 0]), (1, vec![3, 0])],
        "each put told as it was made"
    );
}

#[test]
fn a_function_s_writes_into_a_net_it_carries_are_told_before_its_landing_where_the_token_landed() {
    let mut b = NetBuilder::new();
    let bay = b.place::<String>("Bay");
    b.port(bay);
    let garage = b.build().expect("a garage");
    let garage_id = garage.id();

    let mut b = NetBuilder::new();
    let street = b.place::<String>("Street");
    let garages = b.place_nested::<Net>("Garages");
    let parked = b.place_nested::<Net>("Parked");
    b.seed(street, ["a car".to_owned()]);
    b.seed(garages, [garage]);
    b.transition(
        "Park",
        (
            TakeArc::new(street).named("car"),
            TakeArc::new(garages)
                .reaching([Reach::new("Bay").passing_on("car")])
                .named("garage"),
        ),
        (parked.named("garage").passing_on("garage"),),
        |car: Lent<String>, garage: Lent<Net>| {
            let bay = garage
                .place_ref::<String>("Bay")
                .expect("a garage has a bay");
            garage.net().put_lent(bay, car)?;
            Ok::<_, petritype::NetError>((garage.pass_on(),))
        },
    );
    let mut net = b.build().expect("a street");
    let (_, log) = watch(&mut net, Inside::Yes);
    net.step_one().expect("parks");

    let (token, _) = net.tokens(parked.id()).next().expect("parked");
    let seen = seen(&log);
    let kinds: Vec<_> = seen
        .iter()
        .map(|seen| match &seen.event {
            Event::Launched { .. } => "launched",
            Event::Added { .. } => "added",
            Event::Landed { .. } => "landed",
            _ => "other",
        })
        .collect();
    assert_eq!(kinds, ["launched", "added", "landed"]);
    assert_eq!(
        (&seen[1].way, seen[1].net, &seen[1].counts),
        (
            &vec![PathStep::Token {
                place: parked.id(),
                token,
                net: String::new()
            }],
            garage_id,
            &vec![1]
        ),
        "the car in the bay, told under where the garage landed"
    );
}

// ----- A. attaching, detaching, recording ----------------------------------

#[test]
fn an_observer_is_called_until_it_is_taken_off() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    b.port(inbox);
    let mut net = b.build().expect("a net");
    let (id, log) = watch(&mut net, Inside::Yes);
    net.put(inbox, 1);
    assert!(net.unobserve(id));
    net.put(inbox, 2);
    assert_eq!(seen(&log).len(), 1, "the second put was not told");
    assert!(!net.unobserve(id), "taken off already");

    let mut other = NetBuilder::new().build().expect("another net");
    let (theirs, _) = watch(&mut other, Inside::Yes);
    assert!(!net.unobserve(theirs), "another net's observer");
    assert!(other.unobserve(theirs));
}

#[test]
fn the_record_is_kept_while_asked_and_holds_what_it_kept_until_read() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    b.port(inbox);
    let mut net = b.build().expect("a net");
    assert!(!net.records_events(), "off unless asked");
    net.put(inbox, 1);
    net.record_events(true);
    assert!(net.records_events());
    let second = net.put(inbox, 2);
    net.record_events(false);
    net.put(inbox, 3);
    assert_eq!(
        net.drain_events().collect::<Vec<_>>(),
        [Event::Added {
            place: inbox.id(),
            token: second,
            firing: None,
        }],
        "only what happened while it was on, kept after it was switched off"
    );
    assert_eq!(net.state_counter(), 3);
}

/// `Inbox`, a port seeded with 1 and 2, and `Double`, inline if `inline`,
/// putting each token doubled into `Out` once it has passed `gate`, with an observer that counts its
/// calls and panics at each launch, attached to stop if `stop`, and another
/// after it that counts its own.
fn doubling_watched_by_a_panic(
    inline: bool,
    stop: bool,
    gate: &Gate,
) -> (
    Net,
    PlaceRef<u32>,
    PlaceRef<u32>,
    TransitionId,
    Arc<AtomicUsize>,
    Arc<AtomicUsize>,
) {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.port(inbox);
    b.seed(inbox, [1, 2]);
    let gate = gate.clone();
    let mut double = b.transition(
        "Double",
        (TakeArc::new(inbox).named("inbox"),),
        (out.named("out"),),
        move |n: Lent<u32>| {
            gate.pass();
            (*n * 2,)
        },
    );
    if inline {
        double.inline();
    }
    let double = double.id();
    let mut net = b.build().expect("a net");
    net.record_events(true);
    let (calls, others) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let counted = Arc::clone(&calls);
    let how = Observing {
        inside: Inside::Yes,
        stop_on_failure: stop,
    };
    net.observe_with(
        move |event, _, _| {
            counted.fetch_add(1, Ordering::SeqCst);
            if matches!(event, Event::Launched { .. }) {
                panic!("the observer's own");
            }
        },
        how,
    );
    let counted = Arc::clone(&others);
    net.observe(move |_, _, _| {
        counted.fetch_add(1, Ordering::SeqCst);
    });
    (net, inbox, out, double, calls, others)
}

/// An observer's panic never disturbs the change it was told of: the firing
/// is launched whole and stays in flight while its function runs, the
/// record holds the launch, the observer after it is still called, and the panic of one
/// attached to stop goes on to the caller once the launch is whole. The
/// firing lands at a later call, here a run, which lets the observer's next
/// panic go on too, once what it launched has landed.
#[test]
fn an_observer_that_panics_at_a_launch_goes_on_once_the_launch_is_whole() {
    let gate = Gate::new();
    let (mut net, inbox, out, double, calls, others) =
        doubling_watched_by_a_panic(false, true, &gate);

    let fired = catch_unwind(AssertUnwindSafe(|| net.fire(None)));
    assert!(fired.is_err(), "the panic went on");
    assert_eq!(
        net.in_flight(),
        [double],
        "the firing launched whole, and in flight"
    );
    assert_eq!(
        (net.count(inbox.id()), net.count(out.id())),
        (1, 0),
        "its token taken, its result not landed"
    );
    assert_eq!(
        (calls.load(Ordering::SeqCst), others.load(Ordering::SeqCst)),
        (1, 1),
        "the observer after the one that panicked was told too"
    );
    let record: Vec<Event> = net.drain_events().collect();
    assert!(
        matches!(&record[..], [Event::Launched { transition, .. }] if *transition == double),
        "the record holds the launch: {record:?}"
    );

    net.put(inbox, 3);
    assert_eq!(
        (calls.load(Ordering::SeqCst), others.load(Ordering::SeqCst)),
        (2, 2),
        "and called again at the next change"
    );

    gate.open();
    let ran = catch_unwind(AssertUnwindSafe(|| {
        drivers::run(&mut net, Mode::Concurrent, Limits::default())
    }));
    assert!(ran.is_err(), "a run lets it go too");
    assert!(
        net.in_flight().is_empty(),
        "once what it launched has landed"
    );
    assert_eq!(
        (net.count(inbox.id()), net.transition_counts(double).landed),
        (1, 2),
        "the firing in flight before the run landed in it, then the one it launched"
    );
}

/// An inline transition function runs within its launch: an observer
/// attached to stop that panics at the launch goes on once the firing has
/// landed.
#[test]
fn an_observer_that_panics_at_an_inline_launch_goes_on_once_the_firing_has_landed() {
    let (mut net, inbox, out, double, calls, others) =
        doubling_watched_by_a_panic(true, true, &Gate::opened());

    let fired = catch_unwind(AssertUnwindSafe(|| net.fire(double)));
    assert!(fired.is_err(), "the panic went on");
    assert!(
        net.in_flight().is_empty(),
        "but only once the firing had landed"
    );
    assert_eq!((net.count(inbox.id()), net.count(out.id())), (1, 1));
    assert_eq!(
        (calls.load(Ordering::SeqCst), others.load(Ordering::SeqCst)),
        (2, 2),
        "each told of the launch and the landing"
    );
    let record: Vec<Event> = net.drain_events().collect();
    assert!(
        matches!(&record[..], [Event::Launched { .. }, Event::Landed { .. }]),
        "{record:?}"
    );
}

/// By default an observer's failure disturbs nothing and the net carries
/// on: the call returns, the change is whole, the other observer is
/// told, the net counts the failure and keeps its words, and the observer
/// stays attached, told of the next change and counted again when it fails
/// again.
#[test]
fn by_default_the_net_carries_on_and_counts_an_observer_s_failure() {
    let (mut net, inbox, _, double, calls, others) =
        doubling_watched_by_a_panic(false, false, &Gate::opened());
    assert_eq!(
        (net.observer_failures(), net.last_observer_failure()),
        (0, None)
    );

    let firing = net
        .fire(None)
        .expect("the call carried on")
        .expect("Double");
    assert_eq!(net.in_flight(), [double], "launched whole, in flight");
    assert_eq!(
        (calls.load(Ordering::SeqCst), others.load(Ordering::SeqCst)),
        (1, 1)
    );
    let record: Vec<Event> = net.drain_events().collect();
    assert!(
        matches!(&record[..], [Event::Launched { .. }]),
        "{record:?}"
    );
    assert_eq!(net.observer_failures(), 1);
    let words = net.last_observer_failure().expect("its words");
    for said in [
        &format!("{:?}", net.id())[..],
        "Launched",
        "the observer's own",
        "may be wrong",
    ] {
        assert!(words.contains(said), "{said:?} in {words:?}");
    }

    net.wait(&[firing]).unwrap();
    net.put(inbox, 3);
    assert_eq!(
        calls.load(Ordering::SeqCst),
        3,
        "still attached: the landing and the put"
    );
    assert_eq!(net.observer_failures(), 1, "and neither failed");
    net.fire_with(None, petritype::Launch::WAIT).unwrap();
    assert_eq!(
        net.observer_failures(),
        2,
        "the next launch failed it again"
    );
}

/// By default an observer's failure does not end a run: it lands all, and
/// the net counts each failure. An observer of the net around fails for an
/// event of a net inside it, and the net around counts it.
#[test]
fn by_default_an_observer_s_failure_does_not_end_a_run() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let mut inner = NetBuilder::new();
        let todo = inner.place::<u32>("Todo");
        let done = inner.place::<u32>("Done");
        inner.seed(todo, [1, 2]);
        inner.transition(
            "Work",
            (TakeArc::new(todo).named("todo"),),
            (done.named("done").passing_on("todo"),),
            |n: Lent<u32>| (n.pass_on(),),
        );
        let inner = inner.build().expect("an inner net");
        let mut b = NetBuilder::new();
        let desk = b.place_nested::<Net>("Desk");
        let inbox = b.place::<u32>("Inbox");
        let out = b.place::<u32>("Out");
        b.seed(desk, [inner]);
        b.seed(inbox, [1, 2, 3]);
        b.transition(
            "Double",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"),),
            |n: Lent<u32>| (*n * 2,),
        );
        let mut net = b.build().expect("a net");
        net.observe(|event, _, _| {
            if matches!(event, Event::Landed { .. }) {
                panic!("a landing it cannot draw");
            }
        });

        let summary = drivers::run(&mut net, mode, Limits::default()).expect("no failure");
        assert!(summary.quiesced, "{mode:?}");
        assert_eq!(net.count(out.id()), 3, "{mode:?}");
        assert_eq!(
            net.observer_failures(),
            5,
            "{mode:?}: three landings here and two inside, each counted by the net around"
        );
    }
}

/// An observer's failure for an event of a net inside names that net in
/// double quotes, as every message names a net.
#[test]
fn an_observer_s_failure_inside_names_the_net_in_quotes() {
    let mut inner = NetBuilder::new();
    let todo = inner.place::<u32>("Todo");
    inner.seed(todo, [1]);
    inner.transition(
        "Work",
        (TakeArc::new(todo).named("todo"),),
        (),
        |_: Lent<u32>| (),
    );
    let inner = inner.build().expect("an inner net");
    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    b.seed(desk, [inner]);
    let mut net = b.build().expect("a net");
    let token = net.tokens(desk.id()).next().expect("a net at the desk").0;
    let inside = net.nested(desk.id(), token).expect("its net")[0].1.id();
    net.observe(|_, path, _| {
        assert!(path.is_empty(), "an event inside it cannot draw");
    });
    net.fire_with(None, petritype::Launch::WAIT)
        .expect("the net carries on");
    let words = net.last_observer_failure().expect("its words");
    assert!(
        words.contains(&format!(" in the net \"{inside:?}\" inside it")),
        "{words}"
    );
}

// ----- a run notices the input its own code made -----------------------------

#[test]
fn a_round_whose_each_round_changed_the_net_is_followed_by_the_next_at_once() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let out = b.place::<u32>("Out");
        b.port(inbox);
        b.transition(
            "Double",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"),),
            |n: Lent<u32>| (*n * 2,),
        );
        let mut net = b.build().expect("a net");

        // A guard against a run that would wait for good: it stops the
        // bell long after a run that does not wait has ended, and the run
        // is then found short of its tokens.
        let bell = RunSignal::new();
        let deadline = Deadline::on(&bell);
        // A token every other round, in a round in which nothing fired, and
        // never a ring. Bounded beside the guard: a stop ends no wait of a
        // sequential round for its firing.
        let (run, net) = within_patience("the run", move || {
            let mut calls = 0;
            let mut sent = 0;
            let run = drivers::run_indefinitely(&mut net, mode, None, &bell, |net| {
                calls += 1;
                if calls % 2 == 0 && sent < 3 {
                    net.put(inbox, sent);
                    sent += 1;
                } else if sent == 3 && net.count(out.id()) == 3 && net.in_flight().is_empty() {
                    bell.stop();
                }
            });
            (run, net)
        });
        run.expect("nothing fails");
        drop(deadline);
        assert_eq!(
            net.count(out.id()),
            3,
            "{mode:?}: every token went through, unrung"
        );
    }
}

// ----- a net that comes to be inside an observed net -------------------------

/// A cabin: `Todo`, a port, and `Seats`, a port holding seat nets.
fn cabin() -> (Net, PlaceRef<u32>, PlaceRef<Net>) {
    let mut b = NetBuilder::new();
    let todo = b.place::<u32>("Todo");
    let seats = b.place_nested::<Net>("Seats");
    b.port(todo);
    b.port(seats);
    (b.build().expect("a cabin"), todo, seats)
}

/// A seat: `Belt`, a port.
fn seat() -> (Net, PlaceRef<u32>) {
    let mut b = NetBuilder::new();
    let belt = b.place::<u32>("Belt");
    b.port(belt);
    (b.build().expect("a seat"), belt)
}

/// A yard of buses, a port, and a shop a firing moves them to.
fn depot() -> (Net, PlaceRef<Bus>, PlaceRef<Bus>, TransitionId) {
    let mut b = NetBuilder::new();
    let yard = b.place_nested::<Bus>("Yard");
    let shop = b.place_nested::<Bus>("Shop");
    b.port(yard);
    b.exposed();
    let drive = b
        .transition(
            "Drive",
            (TakeArc::new(yard).named("yard"),),
            (shop.named("shop").passing_on("yard"),),
            |bus: Lent<Bus>| (bus.pass_on(),),
        )
        .id();
    (b.build().expect("a depot"), yard, shop, drive)
}

#[test]
fn a_net_that_arrives_with_changes_never_told_is_told_as_it_is_at_every_depth() {
    let (mut cabin, todo, seats) = cabin();
    let cabin_id = cabin.id();
    let first = cabin.put(todo, 1);
    let second = cabin.put(todo, 2);
    cabin.remove(todo.id(), first).expect("the first job");
    let (mut belted, belt) = seat();
    let belted_id = belted.id();
    let strap = belted.put(belt, 5);
    let seated = cabin.put(seats, belted);
    let changes = cabin.state_counter();

    let (mut net, yard, _, _) = depot();
    net.record_events(true);
    let (_, log) = watch(&mut net, Inside::Yes);
    let bus = net.put(yard, Bus { cabin });

    let in_cabin = PathStep::Token {
        place: yard.id(),
        token: bus,
        net: "cabin".to_owned(),
    };
    let in_seat = PathStep::Token {
        place: seats.id(),
        token: seated,
        net: String::new(),
    };
    let told: Vec<_> = seen(&log)
        .into_iter()
        .map(|seen| (seen.event, seen.way, seen.net))
        .collect();
    assert_eq!(
        told,
        [
            (
                Event::Added {
                    place: yard.id(),
                    token: bus,
                    firing: None,
                },
                vec![],
                net.id()
            ),
            (
                Event::Added {
                    place: todo.id(),
                    token: second,
                    firing: None,
                },
                vec![in_cabin.clone()],
                cabin_id
            ),
            (
                Event::Added {
                    place: seats.id(),
                    token: seated,
                    firing: None,
                },
                vec![in_cabin.clone()],
                cabin_id
            ),
            (
                Event::Added {
                    place: belt.id(),
                    token: strap,
                    firing: None,
                },
                vec![in_cabin, in_seat],
                belted_id
            ),
        ],
        "what it holds now, in order, and none of how it came to hold it"
    );
    assert_eq!(net.drain_events().count(), 4, "the record holds the same");
    assert_eq!(
        net.state_counter(),
        1 + changes,
        "the version moves by the changes made, not by the tokens told"
    );

    // Told once: a step inside tells only what it changes.
    net.nested_scope(yard.id(), bus, |nets| {
        nets[0].1.put(todo, 3);
    })
    .expect("the bus is there");
    assert_eq!(net.drain_events().count(), 1);
}

#[test]
fn a_net_whose_changes_were_all_told_is_not_told_again_as_it_moves() {
    let (cabin, todo, _) = cabin();
    let (mut net, yard, shop, drive) = depot();
    net.record_events(true);
    let bus = net.put(yard, Bus { cabin });
    // Changed while the depot is observed: told as it happens.
    net.nested_scope(yard.id(), bus, |nets| {
        nets[0].1.put(todo, 1);
    })
    .expect("the bus is there");
    net.drain_events().for_each(drop);

    net.fire_and_wait(drive).expect("it drives");
    let told: Vec<Event> = net.drain_events().collect();
    assert!(
        matches!(told[..], [Event::Launched { .. }, Event::Landed { .. }]),
        "no `Added` again for what the cabin holds: {told:?}"
    );
    let (moved, _) = net.tokens(shop.id()).next().expect("in the shop");
    assert_eq!(moved, bus, "passed on, the bus keeps its id");
}

#[test]
fn a_net_changed_before_observation_began_is_read_with_it_and_not_told_again() {
    let (cabin, todo, _) = cabin();
    let (mut net, yard, _, drive) = depot();
    let bus = net.put(yard, Bus { cabin });
    net.nested_scope(yard.id(), bus, |nets| {
        nets[0].1.put(todo, 1);
    })
    .expect("the bus is there");
    // A record that starts now reads the depot as it is, the cabin with it.
    net.record_events(true);

    net.fire_and_wait(drive).expect("it drives");
    let told: Vec<Event> = net.drain_events().collect();
    assert!(
        matches!(told[..], [Event::Launched { .. }, Event::Landed { .. }]),
        "{told:?}"
    );
}

#[test]
fn a_net_that_arrives_holding_nothing_tells_nothing() {
    let (mut cabin, todo, _) = cabin();
    let job = cabin.put(todo, 1);
    cabin.remove(todo.id(), job).expect("the job");
    let (mut net, yard, _, _) = depot();
    net.record_events(true);
    let bus = net.put(yard, Bus { cabin });
    assert_eq!(
        net.drain_events().collect::<Vec<_>>(),
        [Event::Added {
            place: yard.id(),
            token: bus,
            firing: None,
        }]
    );
}

#[test]
fn a_net_told_before_and_changed_unseen_since_is_resynced_as_it_comes_back() {
    // The owner's open case: `Added` alone would leave a mirror with the
    // tokens it was told before. The net says `Resynced`: read its marking
    // again.
    let (mut cabin, todo, _) = cabin();
    let cabin_id = cabin.id();
    cabin.put(todo, 1);
    let (mut net, yard, _, _) = depot();
    net.record_events(true);
    net.put(yard, Bus { cabin });
    assert_eq!(net.drain_events().count(), 2, "its bus, and its one job");

    // Unobserved for a while: the cabin is taken out, changed, and back.
    net.record_events(false);
    let Bus { mut cabin } = net.take(yard, 1).pop().expect("the bus is there");
    cabin.put(todo, 2);
    net.record_events(true);
    let (_, log) = watch(&mut net, Inside::Yes);
    let again = net.put(yard, Bus { cabin });

    let told: Vec<_> = seen(&log)
        .into_iter()
        .map(|seen| (seen.event, seen.way.len(), seen.net, seen.counts))
        .collect();
    assert_eq!(
        told,
        [
            (
                Event::Added {
                    place: yard.id(),
                    token: again,
                    firing: None,
                },
                0,
                net.id(),
                vec![1, 0]
            ),
            (Event::Resynced, 1, cabin_id, vec![2, 0]),
        ],
        "the cabin as it is, both jobs, to be read again"
    );
    assert_eq!(net.drain_events().count(), 2, "the record holds the same");
}
