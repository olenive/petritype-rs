//! Readers and takers: a read holds a share of its token in the firing until it
//! lands, so readers overlap and every transition function runs off the
//! net; a taker passes over a token being read for the oldest free one; a
//! transition that fits only tokens being read is enabled and cannot
//! launch; and every act that needs a token alone passes over or refuses
//! one a reader holds, naming the firing.
//!
//! A firing stays in flight until a call that lands lands it, so one whose
//! function has returned holds its tokens across calls that land nothing; a
//! function whose firing must stay in flight across a `fire`, a `step` or a
//! `wait` waits at a gate until the test lets it through, never in a sleep.

use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use petritype::drivers::{self, Limits, Mode, RunSignal};
use petritype::{
    Command, CommandError, Does, Event, Filter, Firing, HolderState, InhibitorArc, Inputs, Launch,
    Lent, Net, NetBuilder, NetError, Outcome, PathStep, PlaceRef, ReadArc, ResetArc, Stepping,
    SurveyArc, TakeArc, TokenId, TokenUse, TransitionId, Waited,
};

use crate::support;
use support::Waiting;
use support::gate::{Gate, InTurn, PATIENCE, Returns};

/// Room for every transition function a test here holds in flight at once:
/// no test here is about the thread limit.
const ROOM: Launch = Launch {
    threads: NonZeroUsize::new(8),
    wait: false,
};

/// Waits for `firing`, which lands.
fn lands(net: &mut Net, firing: &Firing) {
    let outcomes = net
        .wait(std::slice::from_ref(firing))
        .expect("a firing of this net");
    assert!(outcomes[0].landed(), "{outcomes:?}");
}

/// A transition function's failure.
#[derive(Debug)]
struct Refused;

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("refused")
    }
}

impl std::error::Error for Refused {}

fn values(net: &Net, place: PlaceRef<u32>) -> Vec<u32> {
    net.tokens(place.id())
        .map(|(id, _)| *net.token::<u32>(place.id(), id).unwrap())
        .collect()
}

fn ids<T>(net: &Net, place: PlaceRef<T>) -> Vec<TokenId> {
    net.tokens(place.id()).map(|(id, _)| id).collect()
}

/// What the firing a `Launched` event names took.
fn launched(net: &mut Net) -> Vec<TokenId> {
    net.drain_events()
        .find_map(|event| match event {
            Event::Launched {
                tokens: Some(tokens),
                ..
            } => Some(
                tokens
                    .into_iter()
                    .filter(|token| token.does == Does::Take)
                    .map(|token| token.id)
                    .collect(),
            ),
            _ => None,
        })
        .expect("a launch")
}

/// Whether `error` is a [`NetError::TokensBeingRead`] of `transition` naming
/// `reader`.
fn cannot_launch(error: &NetError, transition: TransitionId, reader: TransitionId) -> bool {
    matches!(
        error,
        NetError::TokensBeingRead { transition: t, reader: Some((r, _)), .. }
            if *t == transition && *r == reader
    )
}

/// `Stock` of numbers, `Look` and `Peek`, which each take a ticket and read
/// the oldest number, each transition function waiting at its gate, and
/// `Take`, which takes one into `Out`. `Look` has one ticket, and `Peek`
/// none until the program puts one in `Peeks`. Exposed, so that the program
/// may write anywhere.
struct Shelf {
    net: Net,
    stock: PlaceRef<u32>,
    out: PlaceRef<u32>,
    look: TransitionId,
    looking: Gate,
    peeks: PlaceRef<()>,
    peek: TransitionId,
    peeking: Gate,
    take: TransitionId,
}

fn shelf(stock: &[u32]) -> Shelf {
    let (looking, peeking) = (Gate::new(), Gate::new());
    let (look_gate, peek_gate) = (looking.clone(), peeking.clone());
    let mut b = NetBuilder::new();
    b.exposed();
    let stock_place = b.place::<u32>("Stock");
    let tickets = b.place::<()>("Tickets");
    let peeks = b.place::<()>("Peeks");
    let out = b.place::<u32>("Out");
    let seen = b.place::<u32>("Seen");
    b.seed(stock_place, stock.iter().copied());
    b.seed(tickets, [()]);
    let look = b
        .transition(
            "Look",
            (
                TakeArc::new(tickets).named("ticket"),
                ReadArc::new(stock_place).named("stock"),
            ),
            (seen.named("seen"),),
            move |_: Lent<()>, n: &u32| {
                look_gate.pass();
                (*n,)
            },
        )
        .id();
    let peek = b
        .transition(
            "Peek",
            (
                TakeArc::new(peeks).named("peek"),
                ReadArc::new(stock_place).named("stock"),
            ),
            (seen.named("seen"),),
            move |_: Lent<()>, n: &u32| {
                peek_gate.pass();
                (*n,)
            },
        )
        .id();
    let take = b
        .transition(
            "Take",
            (TakeArc::new(stock_place).named("stock"),),
            (out.named("out").passing_on("stock"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .id();
    Shelf {
        net: b.build().expect("a shelf"),
        stock: stock_place,
        out,
        look,
        looking,
        peeks,
        peek,
        peeking,
        take,
    }
}

// ----- readers share, takers are alone -------------------------------------------

/// A taker passes over the token being read for the oldest free one, in a
/// fire that returns at launch, one that waits and the net's choice alike;
/// once only the token being read is left, it is enabled and cannot launch,
/// a new reader may still read it, and the taker launches once every
/// reader has landed.
#[test]
fn a_taker_passes_over_a_token_being_read_for_the_oldest_free_one() {
    let Shelf {
        mut net,
        stock,
        out,
        look,
        looking,
        peeks,
        peek,
        peeking,
        take,
    } = shelf(&[1, 2, 3, 4]);
    net.record_events(true);
    let [one, two, ..] = ids(&net, stock)[..] else {
        panic!("four numbers")
    };
    let reading = net.fire_with(look, ROOM).unwrap().expect("named");
    net.drain_events().for_each(drop);

    let taking = net.fire_with(take, ROOM).unwrap().expect("named");
    assert_eq!(launched(&mut net), [two], "fire passed over 1 for 2");
    lands(&mut net, &taking);
    let waited = Launch { wait: true, ..ROOM };
    let taking = net.fire_with(take, waited).unwrap().expect("named");
    assert!(taking.outcome().is_some_and(Outcome::landed), "it waited");
    assert_eq!(values(&net, out), [2, 3], "fire took 3");
    let chosen = net
        .fire_with(None, waited)
        .unwrap()
        .expect("the net's choice");
    assert_eq!(chosen.transition(), take, "the net's choice is Take");
    assert_eq!(values(&net, out), [2, 3, 4], "and it took 4");

    // Only 1 is left, and Look reads it.
    assert_eq!(values(&net, stock), [1]);
    assert!(
        net.transition_status(take).unwrap().enabled,
        "1 is still in its place"
    );
    assert!(cannot_launch(
        &net.fire(take).map(drop).unwrap_err(),
        take,
        look
    ));
    assert_eq!(net.step_one().unwrap(), None, "Take passed over");
    // Nothing holds a new reader back for the taker.
    net.put(peeks, ());
    let peeked = net
        .fire_with(peek, ROOM)
        .unwrap()
        .expect("a second reader of 1");
    looking.open();
    lands(&mut net, &reading);
    assert!(
        cannot_launch(&net.fire_and_wait(take).unwrap_err(), take, peek),
        "Peek reads 1 still"
    );
    peeking.open();
    lands(&mut net, &peeked);
    assert_eq!(net.step_one().unwrap(), Some(take));
    assert_eq!(values(&net, out), [2, 3, 4, 1]);
    assert_eq!(ids(&net, out)[3], one, "passed on, its id kept");
}

/// In the concurrent driver a reader holds its token while its transition
/// function runs on a worker, and a taker takes the next token meanwhile:
/// `Look` waits until `Take` has taken a number, which it could not do were
/// `Look` run inside its launch, or did `Take` wait for the front token.
#[test]
fn the_concurrent_driver_takes_the_next_token_while_a_reader_holds_the_first() {
    let (took, heard) = mpsc::channel::<u32>();
    let heard = Mutex::new(heard);
    let waited = Arc::new(Mutex::new(Vec::new()));
    let (looked, taken) = (Arc::clone(&waited), Arc::new(Mutex::new(Vec::new())));
    let mine = Arc::clone(&taken);
    let mut b = NetBuilder::new();
    let stock = b.place::<u32>("Stock");
    let tickets = b.place::<()>("Tickets");
    let out = b.place::<u32>("Out");
    b.seed(stock, [1, 2]);
    b.seed(tickets, [()]);
    b.transition(
        "Look",
        (
            TakeArc::new(tickets).named("ticket"),
            ReadArc::new(stock).named("stock"),
        ),
        (),
        move |_: Lent<()>, n: &u32| {
            let other = heard.lock().unwrap().recv_timeout(PATIENCE).ok();
            looked.lock().unwrap().push((*n, other));
        },
    );
    b.transition(
        "Take",
        (TakeArc::new(stock).named("stock"),),
        (out.named("out").passing_on("stock"),),
        move |n: Lent<u32>| {
            mine.lock().unwrap().push(*n);
            let _ = took.send(*n);
            (n.pass_on(),)
        },
    );
    let mut net = b.build().expect("a shelf");
    let threads = std::num::NonZeroUsize::new(2).unwrap();

    let summary = drivers::run(
        &mut net,
        Mode::ConcurrentWith { threads },
        Limits::default(),
    )
    .expect("nothing fails");

    assert!(summary.quiesced);
    assert_eq!(
        *waited.lock().unwrap(),
        [(1, Some(2))],
        "Look read 1 while Take took 2"
    );
    assert_eq!(*taken.lock().unwrap(), [2, 1], "1 once Look had landed");
    assert_eq!(values(&net, out), [2, 1]);
}

/// A reset arc waits while any token its filter accepts is being read, and
/// is enabled and firable meanwhile, so that its place holds none of them
/// once it has fired; a token its filter does not accept holds it back no
/// more than any other. A weighted take takes its count of the oldest free
/// tokens.
#[test]
fn a_reset_arc_waits_while_a_token_it_would_take_is_being_read() {
    let mut b = NetBuilder::new();
    b.exposed();
    let bin = b.place::<u32>("Bin");
    let looks = b.place::<()>("Looks");
    let out = b.place::<u32>("Out");
    let pairs = b.place::<u32>("Pairs");
    let small = || Filter::function("small", |n: &u32| *n < 10);
    b.seed(looks, [(), (), ()]);
    // One reader is in flight at a time, each transition function waiting
    // at the next gate in turn.
    let gates = [Gate::new(), Gate::new(), Gate::new()];
    let turns = InTurn::new(&gates);
    let (big_gate, look_gate) = (turns.clone(), turns);
    let look_big = b
        .transition(
            "Look Big",
            (
                TakeArc::new(looks).named("look"),
                ReadArc::new(bin)
                    .filter(Filter::function("big", |n: &u32| *n >= 10))
                    .named("bin"),
            ),
            (),
            move |_: Lent<()>, _: &u32| big_gate.pass(),
        )
        .id();
    let look = b
        .transition(
            "Look",
            (
                TakeArc::new(looks).named("look"),
                ReadArc::new(bin).named("bin"),
            ),
            (),
            move |_: Lent<()>, _: &u32| look_gate.pass(),
        )
        .id();
    let sweep = b
        .transition(
            "Sweep",
            (ResetArc::new(bin).filter(small()).at_least(1).named("bin"),),
            (out.named("out").passing_on("bin"),),
            |all: Vec<Lent<u32>>| (all.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
        )
        .id();
    let pair = b
        .transition(
            "Pair",
            (TakeArc::new(bin).list_of(2).named("bin"),),
            (pairs.named("pairs").passing_on("bin"),),
            |two: Vec<Lent<u32>>| (two.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
        )
        .id();
    let mut net = b.build().expect("a bin");
    net.switch_off(pair).unwrap();

    // A read token the filter does not accept holds nothing back.
    net.extend(bin, [1, 2, 30]);
    let big = net.fire_with(look_big, ROOM).unwrap().expect("named");
    let swept = net
        .fire_with(sweep, ROOM)
        .unwrap()
        .expect("30 is not small");
    lands(&mut net, &swept);
    assert_eq!(values(&net, out), [1, 2]);
    assert_eq!(values(&net, bin), [30]);
    gates[0].open();
    lands(&mut net, &big);

    // One it accepts does, until the reader lands.
    net.extend(bin, [4, 5]);
    let reading = net.fire(look).unwrap().expect("named");
    assert_eq!(values(&net, bin), [30, 4, 5]);
    // Look read the oldest, 30, which Sweep does not take; once 30 is gone,
    // it reads 4.
    gates[1].open();
    lands(&mut net, &reading);
    net.remove(bin.id(), ids(&net, bin)[0]).unwrap();
    let reading_four = net.fire(look).unwrap().expect("named");
    assert_eq!(values(&net, bin), [4, 5], "Look reads 4");
    assert!(
        net.transition_status(sweep).unwrap().enabled,
        "enabled meanwhile"
    );
    assert!(cannot_launch(
        &net.fire(sweep).map(drop).unwrap_err(),
        sweep,
        look
    ));
    assert_eq!(net.fire(None).unwrap(), None, "not the net's choice");

    // A weighted take passes over 4 too, and finds one free token, short of
    // two.
    net.switch_on(pair).unwrap();
    assert!(
        net.transition_status(pair).unwrap().enabled,
        "two tokens are there"
    );
    assert!(cannot_launch(
        &net.fire(pair).map(drop).unwrap_err(),
        pair,
        look
    ));
    net.put(bin, 6);
    let paired = net
        .fire_with(pair, ROOM)
        .unwrap()
        .expect("5 and 6 are free");
    lands(&mut net, &paired);
    assert_eq!(values(&net, pairs), [5, 6], "the two oldest free");
    net.switch_off(pair).unwrap();

    gates[2].open();
    lands(&mut net, &reading_four);
    let swept = net.fire(None).unwrap().expect("the net's choice");
    assert_eq!(swept.transition(), sweep);
    lands(&mut net, &swept);
    assert_eq!(values(&net, out), [1, 2, 4]);
    assert!(values(&net, bin).is_empty(), "none left once it fired");
}

/// A survey is handed the tokens other firings read too, and not a token
/// out with a taker; its list stands if that taker fails and the token is
/// back; it holds the tokens it was handed and not its place; and an
/// inhibitor arc in flight holds nothing.
#[test]
fn a_survey_holds_what_it_was_handed_and_an_inhibitor_arc_holds_nothing() {
    let surveyed = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&surveyed);
    let mut b = NetBuilder::new();
    b.exposed();
    let stock = b.place::<u32>("Stock");
    let gos = b.place::<()>("Gos");
    let out = b.place::<u32>("Out");
    b.seed(stock, [1, 2, 3]);
    b.seed(gos, [(), (), ()]);
    // Each transition function waits at a gate of its own, so that the
    // three are in flight at once and end in the order the test lets them.
    let (looking, fumbling, surveying) = (Gate::new(), Gate::new(), Gate::new());
    let (look_gate, fumble_gate, survey_gate) =
        (looking.clone(), fumbling.clone(), surveying.clone());
    let look = b
        .transition(
            "Look",
            (
                TakeArc::new(gos).named("go"),
                ReadArc::new(stock).named("stock"),
            ),
            (),
            move |_: Lent<()>, _: &u32| look_gate.pass(),
        )
        .id();
    let fumble = b
        .transition(
            "Fumble",
            (TakeArc::new(stock).named("stock"),),
            (out.named("out"),),
            move |_: Lent<u32>| -> Result<(u32,), Refused> {
                fumble_gate.pass();
                Err(Refused)
            },
        )
        .id();
    let survey = b
        .transition(
            "Survey",
            (
                TakeArc::new(gos).named("go"),
                SurveyArc::new(stock).named("stock"),
            ),
            (),
            move |_: Lent<()>, all: Vec<&u32>| {
                survey_gate.pass();
                seen.lock()
                    .unwrap()
                    .push(all.into_iter().copied().collect::<Vec<_>>());
            },
        )
        .id();
    let quiet = b
        .transition(
            "Quiet",
            (TakeArc::new(gos).named("go"),),
            (),
            |_: Lent<()>| {},
        )
        .inhibitor(InhibitorArc::new(stock).count(9).named("few"))
        .id();
    let mut net = b.build().expect("a stock");
    let [one, two, three] = ids(&net, stock)[..] else {
        panic!("three")
    };

    let reading = net.fire_with(look, ROOM).unwrap().expect("named");
    let fumbled = net.fire_with(fumble, ROOM).unwrap().expect("named");
    net.drain_events().for_each(drop);
    assert_eq!(values(&net, stock), [1, 3], "Fumble passed over 1 for 2");
    let surveyed_now = net.fire_with(survey, ROOM).unwrap().expect("named");
    // Fumble fails, and 2 is back where it was.
    fumbling.open();
    let outcomes = net.wait(&[fumbled]).unwrap();
    assert!(outcomes[0].failure().is_some(), "{outcomes:?}");
    assert_eq!(ids(&net, stock), [one, two, three]);
    // The survey holds 1 and 3, not 2, nor 4, which comes later.
    let four = net.put(stock, 4);
    for free in [two, four] {
        net.remove(stock.id(), free).expect("not surveyed");
    }
    for held in [one, three] {
        assert!(matches!(
            net.remove(stock.id(), held),
            Err(NetError::BeingRead { token, reader: Some((reader, _)), .. })
                if token == held && (reader == look || reader == survey)
        ));
    }
    surveying.open();
    lands(&mut net, &surveyed_now);
    assert_eq!(
        *surveyed.lock().unwrap(),
        [vec![1, 3]],
        "the list as it was at launch"
    );
    looking.open();
    lands(&mut net, &reading);

    // An inhibitor arc in flight holds nothing: Quiet's firing is in flight
    // until a call lands it, whether its transition function has returned
    // or not.
    let quieting = net.fire(quiet).unwrap().expect("named");
    net.remove(stock.id(), three)
        .expect("an inhibitor arc holds nothing");
    lands(&mut net, &quieting);
    assert_eq!(values(&net, stock), [1]);
}

// ----- the program's acts on a token being read --------------------------------------

/// The program may not remove or replace a token a reader holds, nor set
/// the tokens of its place, by a call or a command; each is refused with a
/// reason that names the firing, and the net is unchanged.
#[test]
fn the_program_may_not_remove_replace_or_set_a_token_being_read() {
    let Shelf {
        mut net,
        stock,
        look,
        looking,
        ..
    } = shelf(&[1, 2]);
    let [one, two] = ids(&net, stock)[..] else {
        panic!("two")
    };
    // Nothing here lands Look before the test waits for it.
    looking.open();
    let reading = net.fire(look).unwrap().expect("named");
    let before = net.state_counter();

    let removed = net.remove(stock.id(), one).unwrap_err();
    assert_eq!(
        removed.to_string(),
        format!(
            "cannot remove a token from place \"Stock\" ({:?}): token {one:?} is being read by \
             the firing of transition \"Look\", until its firing lands",
            stock.id()
        )
    );
    let refusals = [
        removed,
        net.replace(stock, one, 10).unwrap_err(),
        net.try_set_tokens(stock, [7]).unwrap_err(),
    ];
    for (refused, act) in refusals.iter().zip([
        "remove a token from",
        "replace a token in",
        "set the tokens of",
    ]) {
        assert!(
            matches!(
                refused,
                NetError::BeingRead { place, token, act: a, reader: Some((reader, _)), path, .. }
                    if *place == stock.id() && *token == one && *a == act
                        && *reader == look && path.is_empty()
            ),
            "{refused:?}"
        );
    }
    for command in [
        Command::remove(stock, one),
        Command::replace(stock, one, 10),
        Command::set_tokens(stock, [7]),
    ] {
        assert!(matches!(
            net.apply(command),
            Err(CommandError::Net(NetError::BeingRead { token, .. })) if token == one
        ));
    }
    let set = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        net.set_tokens(stock, [7]);
    }))
    .expect_err("set_tokens panics with the refusal");
    let message = set.downcast_ref::<String>().cloned().unwrap_or_default();
    assert!(message.contains("is being read by"), "{message}");
    assert_eq!(net.state_counter(), before, "nothing changed");
    assert_eq!(ids(&net, stock), [one, two]);

    // The token beside it is free.
    net.replace(stock, two, 20).unwrap();
    lands(&mut net, &reading);
    net.replace(stock, one, 10)
        .expect("free once Look has landed");
    assert_eq!(values(&net, stock), [10, 20]);
}

/// A wiring struct's field of `&'a T` holds its token in the firing as a
/// tuple's `&T` does, and its transition function runs on a thread other
/// than the caller's.
#[test]
fn a_wiring_field_that_reads_holds_its_token_until_the_firing_lands() {
    #[derive(Inputs)]
    struct Glance<'a> {
        ticket: Lent<'a, u32>,
        stock: &'a u32,
    }
    let mut b = NetBuilder::new();
    b.exposed();
    let stock = b.place::<u32>("Stock");
    let tickets = b.place::<u32>("Tickets");
    let seen = b.place::<u32>("Seen");
    b.seed(stock, [7]);
    b.seed(tickets, [0]);
    let caller = std::thread::current().id();
    let glance = b
        .transition(
            "Glance",
            (GlanceArcs {
                ticket: TakeArc::new(tickets),
                stock: ReadArc::new(stock),
            },),
            (seen.named("seen"),),
            move |x: Glance<'_>| {
                assert_ne!(std::thread::current().id(), caller, "another thread");
                (*x.stock + *x.ticket,)
            },
        )
        .id();
    let mut net = b.build().expect("a glance");
    let seven = ids(&net, stock)[0];
    let firing = net.fire(glance).unwrap().expect("named");
    assert!(matches!(
        net.remove(stock.id(), seven),
        Err(NetError::BeingRead { .. })
    ));
    lands(&mut net, &firing);
    assert_eq!(values(&net, seen), [7]);
    net.remove(stock.id(), seven).expect("free");
}

// ----- tokens that carry nets ------------------------------------------------------

/// A net with work to do: `Todo -Work-> Done`, `Todo` its port.
fn worker(jobs: u32, started: Option<Arc<AtomicBool>>) -> Net {
    let mut b = NetBuilder::new();
    let todo = b.place::<u32>("Todo");
    let done = b.place::<u32>("Done");
    b.port(todo);
    b.seed(todo, 0..jobs);
    b.transition(
        "Work",
        (TakeArc::new(todo).named("todo"),),
        (done.named("done").passing_on("todo"),),
        move |n: Lent<u32>| {
            if let Some(started) = &started {
                started.store(true, Ordering::SeqCst);
            }
            (n.pass_on(),)
        },
    );
    b.build().expect("a worker")
}

/// [`worker`], `Work`'s function passing `gate` first.
fn held_worker(jobs: u32, gate: &Gate) -> Net {
    let mut b = NetBuilder::new();
    let todo = b.place::<u32>("Todo");
    let done = b.place::<u32>("Done");
    b.port(todo);
    b.seed(todo, 0..jobs);
    let gate = gate.clone();
    b.transition(
        "Work",
        (TakeArc::new(todo).named("todo"),),
        (done.named("done").passing_on("todo"),),
        move |n: Lent<u32>| {
            gate.pass();
            (n.pass_on(),)
        },
    );
    b.build().expect("a worker")
}

fn count(net: &Net, place: &str) -> usize {
    net.count(net.place_named(place).expect("the place"))
}

/// `Yard`, a take-turns place of one worker net with a job to do, and
/// `Look`, which reads it, its transition function waiting at `gate`.
fn yard(gate: Gate) -> (Net, PlaceRef<Net>, TransitionId) {
    let mut b = NetBuilder::new();
    b.exposed();
    let yard = b.place_nested::<Net>("Yard");
    let tickets = b.place::<()>("Tickets");
    b.seed(yard, [worker(1, None)]);
    b.seed(tickets, [()]);
    b.stepping(yard, Stepping::TakeTurns);
    let look = b
        .transition(
            "Look",
            (
                TakeArc::new(tickets).named("ticket"),
                ReadArc::new(yard).named("yard"),
            ),
            (),
            move |_: Lent<()>, net: &Net| {
                gate.pass();
                assert_eq!(count(net, "Todo"), 1, "read as it was");
            },
        )
        .id();
    (b.build().expect("a yard"), yard, look)
}

/// The program may not reach into a carrier a reader holds: a scope is
/// refused naming the firing. The net's choice passes over its net, which
/// does not fire while it is held, and fires it once the reader has landed.
#[test]
fn a_carrier_a_reader_holds_is_not_reached_into_nor_stepped() {
    let looking = Gate::new();
    let (mut net, yard, look) = yard(looking.clone());
    let ship = ids(&net, yard)[0];
    let reading = net.fire(look).unwrap().expect("named");

    let refused = net
        .nested_scope(yard.id(), ship, |nets| count(nets[0].1, "Todo"))
        .unwrap_err();
    assert!(
        matches!(
            &refused,
            NetError::BeingRead { act: "reach into a token of", reader: Some((reader, _)), .. }
                if *reader == look
        ),
        "{refused:?}"
    );
    assert!(
        refused
            .to_string()
            .starts_with("cannot reach into a token of place \"Yard\"")
    );
    assert_eq!(
        net.fire_choice_and_wait().unwrap(),
        None,
        "its net passed over"
    );
    assert!(
        !net.is_quiescent_deep(),
        "holding changes nothing about quiescence"
    );

    looking.open();
    lands(&mut net, &reading);
    assert!(
        net.nested_scope(yard.id(), ship, |_| ()).is_ok(),
        "free again"
    );
    let step = net.fire_choice_and_wait().unwrap();
    assert!(
        matches!(
            step.as_ref().map(Firing::path),
            Some([PathStep::Token { place, token, .. }]) if *place == yard.id() && *token == ship
        ),
        "{step:?}"
    );
    assert_eq!(count(net.nested(yard.id(), ship).unwrap()[0].1, "Done"), 1);
}

/// Two readers of one carrier in flight at once, each lent the net: each
/// transition function waits at the gate until both have launched.
#[test]
fn two_readers_of_one_carrier_overlap() {
    let gate = Gate::new();
    let mut b = NetBuilder::new();
    let yard = b.place_nested::<Net>("Yard");
    let tickets = b.place::<()>("Tickets");
    let peeks = b.place::<()>("Peeks");
    b.seed(yard, [worker(2, None)]);
    b.seed(tickets, [()]);
    b.seed(peeks, [()]);
    let mut readers = Vec::new();
    for (name, place) in [("Look", tickets), ("Peek", peeks)] {
        let gate = gate.clone();
        readers.push(
            b.transition(
                name,
                (
                    TakeArc::new(place).named("ticket"),
                    ReadArc::new(yard).named("yard"),
                ),
                (),
                move |_: Lent<()>, net: &Net| {
                    gate.pass();
                    assert_eq!(count(net, "Todo"), 2);
                },
            )
            .id(),
        );
    }
    b.stepping(yard, Stepping::Passive);
    let mut net = b.build().expect("a yard");
    let firings: Vec<Firing> = readers
        .iter()
        .map(|&reader| {
            net.fire_with(reader, ROOM)
                .expect("a reader of the yard")
                .expect("named")
        })
        .collect();
    assert_eq!(net.in_flight(), readers, "both at once");
    gate.open();
    let outcomes = net.wait(&firings).unwrap();
    assert!(outcomes.iter().all(Waited::landed), "{outcomes:?}");
}

/// In the concurrent driver a net in a token a reader holds launches
/// nothing until the reader lands: `Look` reads the yard's worker and waits
/// until the field's worker has worked, which it could not do had it run
/// inside its launch; the yard's worker has not started by then.
#[test]
fn the_concurrent_driver_passes_over_a_net_a_reader_holds() {
    let yard_started = Arc::new(AtomicBool::new(false));
    let (worked, heard) = mpsc::channel::<()>();
    let heard = Mutex::new(heard);
    let saw = Arc::new(Mutex::new(None));
    let (looked, started) = (Arc::clone(&saw), Arc::clone(&yard_started));

    let mut field = NetBuilder::new();
    let todo = field.place::<u32>("Todo");
    let done = field.place::<u32>("Done");
    field.seed(todo, [0]);
    field.transition(
        "Work",
        (TakeArc::new(todo).named("todo"),),
        (done.named("done").passing_on("todo"),),
        move |n: Lent<u32>| {
            let _ = worked.send(());
            (n.pass_on(),)
        },
    );
    let field = field.build().expect("a field");

    let mut b = NetBuilder::new();
    let yard = b.place_nested::<Net>("Yard");
    let fields = b.place_nested::<Net>("Fields");
    let tickets = b.place::<()>("Tickets");
    b.seed(yard, [worker(1, Some(Arc::clone(&yard_started)))]);
    b.seed(fields, [field]);
    b.seed(tickets, [()]);
    b.stepping(yard, Stepping::TakeTurns);
    b.stepping(fields, Stepping::TakeTurns);
    b.transition(
        "Look",
        (
            TakeArc::new(tickets).named("ticket"),
            ReadArc::new(yard).named("yard"),
        ),
        (),
        move |_: Lent<()>, _: &Net| {
            let other = heard.lock().unwrap().recv_timeout(PATIENCE).is_ok();
            *looked.lock().unwrap() = Some((other, started.load(Ordering::SeqCst)));
        },
    );
    let mut net = b.build().expect("a yard and a field");
    let threads = std::num::NonZeroUsize::new(4).unwrap();

    let summary = drivers::run(
        &mut net,
        Mode::ConcurrentWith { threads },
        Limits::default(),
    )
    .expect("nothing fails");

    assert!(summary.quiesced);
    assert_eq!(
        *saw.lock().unwrap(),
        Some((true, false)),
        "the field worked while Look held the yard, whose net waited"
    );
    assert!(yard_started.load(Ordering::SeqCst), "and worked once free");
    let ship = ids(&net, yard)[0];
    assert_eq!(count(net.nested(yard.id(), ship).unwrap()[0].1, "Done"), 1);
}

/// A ship whose `Inspect` reads its `Cargo` port, and a yard the program
/// may write anywhere in, whose `Unload` takes the ship and removes the
/// cargo through its reach.
struct Harbour {
    net: Net,
    yard: PlaceRef<Net>,
    docked: PlaceRef<Net>,
    cargo: PlaceRef<u32>,
    inspect: TransitionId,
    unload: TransitionId,
}

/// [`Harbour`], `Inspect`'s function passing `gate` first.
fn harbour(gate: &Gate) -> Harbour {
    let mut inner = NetBuilder::new();
    let cargo = inner.place::<u32>("Cargo");
    let checks = inner.place::<()>("Checks");
    inner.port(cargo);
    inner.seed(cargo, [7]);
    inner.seed(checks, [()]);
    let inspect = inner
        .transition(
            "Inspect",
            (
                TakeArc::new(checks).named("check"),
                ReadArc::new(cargo).named("cargo"),
            ),
            (),
            {
                let gate = gate.clone();
                move |_: Lent<()>, _: &u32| gate.pass()
            },
        )
        .id();
    let ship = inner.build().expect("a ship");

    let mut b = NetBuilder::new();
    b.exposed();
    let yard = b.place_nested::<Net>("Yard");
    let docked = b.place_nested::<Net>("Docked");
    b.seed(yard, [ship]);
    b.stepping(yard, Stepping::Passive);
    b.stepping(docked, Stepping::Passive);
    let unload = b
        .transition(
            "Unload",
            (TakeArc::new(yard)
                .reaching([petritype::Reach::new("Cargo").removes_at_most_any()])
                .named("ship"),),
            (docked.named("docked").passing_on("ship"),),
            move |ship: Lent<Net>| {
                let carried = ship.net();
                let (token, _) = carried.tokens(cargo.id()).next().expect("the cargo");
                let _ = carried.remove(cargo, token);
                (ship.pass_on(),)
            },
        )
        .id();
    Harbour {
        net: b.build().expect("a yard"),
        yard,
        docked,
        cargo,
        inspect,
        unload,
    }
}

/// A take passes over a carrier whose net has a firing in flight that the
/// program launched through a scope, as it does in the concurrent driver:
/// `Unload` stays enabled, at degree 0, waiting for a free token, cannot
/// launch, and `fire` says why, naming the net and the firing; the net's
/// choice goes no further, and says so, while the inner firing's function
/// is held. Once it has returned, a fire of `Unload` around lands it first
/// (`firing.md` 2), then takes the ship, and its removal lands. A run takes
/// the inner firing over instead, lands it and goes on to `Unload`.
#[test]
fn a_take_passes_over_a_carrier_whose_net_has_a_firing_the_program_launched() {
    let gate = Gate::new();
    let Harbour {
        mut net,
        yard,
        docked,
        cargo,
        inspect,
        unload,
    } = harbour(&gate);
    let carrier = ids(&net, yard)[0];
    let ship = net.nested(yard.id(), carrier).unwrap()[0].1.id();
    let inspecting = net
        .nested_scope(yard.id(), carrier, |nets| nets[0].1.fire(inspect))
        .expect("the ship")
        .expect("Inspect is enabled")
        .expect("named");

    assert_eq!(net.enabled(), [unload], "the ship is in its place");
    let status = net.transition_status(unload).unwrap();
    assert_eq!(status.enabling_degree, 0, "and its net is firing");
    assert!(status.waiting_for_free_token);
    let refused = net.fire(unload).unwrap_err();
    assert!(
        matches!(
            &refused,
            NetError::CarrierBusy { transition, net: n, busy, path, .. }
                if *transition == unload && *n == ship && *busy == inspect
                    && path == &[PathStep::Token { place: yard.id(), token: carrier, net: String::new() }]
        ),
        "{refused:?}"
    );
    assert!(refused.to_string().contains("\"Inspect\""), "{refused}");
    assert!(matches!(
        net.fire_and_wait(unload),
        Err(NetError::CarrierBusy { .. })
    ));
    assert_eq!(net.step_one().unwrap(), None);
    let Some(petritype::Waiting::FreeToken(free)) = net.waiting() else {
        panic!("Unload waits")
    };
    assert_eq!(
        (
            free.transition,
            free.token_use,
            free.token.as_ref().unwrap().place,
            free.token.as_ref().unwrap().id
        ),
        (unload, TokenUse::Take, yard.id(), carrier)
    );
    let holder = free.holder.expect("Inspect holds the ship");
    assert_eq!(
        (holder.transition, holder.state, holder.path),
        (
            inspect,
            HolderState::InFlight,
            Some(vec![PathStep::Token {
                place: yard.id(),
                token: carrier,
                net: String::new()
            }])
        )
    );
    assert_eq!(ids(&net, yard), [carrier], "nothing moved");
    assert!(inspecting.outcome().is_none(), "Inspect is in flight still");

    let returns = Returns::of(&mut net);
    gate.open();
    returns.next();
    assert!(
        net.transition_status(unload)
            .unwrap()
            .waiting_for_free_token,
        "Inspect returned, not landed"
    );
    net.fire_and_wait(unload)
        .expect("the fire lands Inspect, and the ship is free");
    assert!(inspecting.outcome().is_some_and(Outcome::landed));
    let docked_ship = ids(&net, docked)[0];
    let nets = net.nested(docked.id(), docked_ship).unwrap();
    assert_eq!(nets[0].1.count(cargo.id()), 0, "the cargo removed");

    // A run lands the firing in flight in the ship's net as it starts,
    // counting it as landed and not as launched, and goes on.
    let Harbour {
        mut net,
        yard,
        docked,
        cargo,
        inspect,
        ..
    } = harbour(&Gate::opened());
    let carrier = ids(&net, yard)[0];
    let inspecting = net
        .nested_scope(yard.id(), carrier, |nets| nets[0].1.fire(inspect))
        .expect("the ship")
        .expect("Inspect is enabled")
        .expect("named");
    let summary = drivers::run(&mut net, Mode::Sequential, Limits::default()).unwrap();
    assert!(summary.quiesced && summary.waiting.is_none(), "{summary:?}");
    assert_eq!(
        (summary.counts.launched, summary.counts.landed),
        (1, 2),
        "Unload launched and landed, and Inspect landed"
    );
    assert!(inspecting.outcome().is_some_and(Outcome::landed));
    let docked_ship = ids(&net, docked)[0];
    let nets = net.nested(docked.id(), docked_ship).unwrap();
    assert_eq!(nets[0].1.count(cargo.id()), 0, "the cargo removed");
}

/// Two worker nets in a passive yard, the older with its one job launched
/// by the program and held: a read arc passes it over for the other, a
/// survey leaves it out of its list, a reset arc waits for it, and an
/// inhibitor arc counts it, as `enabled` does. Once the job has returned,
/// a fire of the reset arc's transition lands it first and takes both.
#[test]
fn arcs_that_read_and_one_that_says_how_many_it_passes_on_pass_over_a_carrier_at_work() {
    let gate = Gate::new();
    let looked = Arc::new(Mutex::new(Vec::new()));
    let (seen, listed) = (Arc::clone(&looked), Arc::clone(&looked));
    let mut b = NetBuilder::new();
    b.exposed();
    let yard = b.place_nested::<Net>("Yard");
    let tickets = b.place::<()>("Tickets");
    let swept = b.place_nested::<Net>("Swept");
    b.seed(yard, [held_worker(1, &gate), worker(2, None)]);
    b.seed(tickets, [(), (), ()]);
    b.stepping(yard, Stepping::Passive);
    b.stepping(swept, Stepping::Passive);
    let look = b
        .transition(
            "Look",
            (
                TakeArc::new(tickets).named("ticket"),
                ReadArc::new(yard).named("yard"),
            ),
            (),
            move |_: Lent<()>, net: &Net| seen.lock().unwrap().push(vec![count(net, "Todo")]),
        )
        .id();
    let survey = b
        .transition(
            "Survey",
            (
                TakeArc::new(tickets).named("ticket"),
                SurveyArc::new(yard).named("yard"),
            ),
            (),
            move |_: Lent<()>, nets: Vec<&Net>| {
                listed
                    .lock()
                    .unwrap()
                    .push(nets.into_iter().map(|net| count(net, "Todo")).collect());
            },
        )
        .id();
    let sweep = b
        .transition(
            "Sweep",
            (ResetArc::new(yard).at_least(1).named("yard"),),
            (swept.named("swept").passing_on("yard").as_many_as("yard"),),
            |all: Vec<Lent<Net>>| (all.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
        )
        .id();
    let quiet = b
        .transition(
            "Quiet",
            (TakeArc::new(tickets).named("ticket"),),
            (),
            |_: Lent<()>| {},
        )
        .inhibitor(InhibitorArc::new(yard).count(2).named("few"))
        .id();
    let mut net = b.build().expect("a yard");
    let [older, _] = ids(&net, yard)[..] else {
        panic!("two")
    };
    let work = net.nested(yard.id(), older).unwrap()[0]
        .1
        .transition_named("Work")
        .unwrap();
    // Held, so that Work stays in flight across the calls around.
    let working = net
        .nested_scope(yard.id(), older, |nets| nets[0].1.fire_with(work, ROOM))
        .expect("the older worker")
        .expect("Work is enabled")
        .expect("named");

    let reading = net
        .fire_with(look, ROOM)
        .expect("the younger worker is free")
        .expect("named");
    let surveying = net.fire_with(survey, ROOM).unwrap().expect("named");
    for firing in [reading, surveying] {
        lands(&mut net, &firing);
    }
    assert_eq!(
        *looked.lock().unwrap(),
        [vec![2], vec![2]],
        "the older, its job out, passed over by both"
    );
    assert!(
        net.transition_status(sweep).unwrap().enabled,
        "both workers are in their place"
    );
    assert!(
        !net.transition_status(quiet).unwrap().enabled,
        "the inhibitor arc counts both"
    );
    assert!(matches!(
        net.fire(sweep),
        Err(NetError::CarrierBusy { busy, ref path, .. })
            if busy == work && path[0] == PathStep::Token { place: yard.id(), token: older, net: String::new() }
    ));

    let returns = Returns::of(&mut net);
    gate.open();
    returns.next();
    net.fire_and_wait(sweep)
        .expect("the fire lands Work, and both are at rest");
    assert!(working.outcome().is_some_and(Outcome::landed));
    assert_eq!(net.count(swept.id()), 2);
}

/// Workers with 1, 3 and 2 jobs in a passive yard, `Work` launched by the
/// program, taking a job, in the first, and in the second where it is `busy`
/// too. `Sweep`'s reset arc has a filter over all that returns the workers
/// with two jobs to do: its filter is handed no token in use, so it cannot
/// say it would not take the first, and `Sweep` waits for it, refused for the
/// firing in its net, a token its filter would be handed. Where the second,
/// then with two to do, is busy too, the refusal names it first, a token it
/// would take. The firings are held meanwhile. Once they have returned,
/// a fire of `Sweep` lands them first and takes those with two to do.
#[test]
fn a_reset_arc_whose_filter_is_over_all_waits_for_a_carrier_it_would_not_take() {
    for busy in [&[0][..], &[0, 1]] {
        let gate = Gate::new();
        let mut b = NetBuilder::new();
        b.exposed();
        let yard = b.place_nested::<Net>("Yard");
        let swept = b.place_nested::<Net>("Swept");
        b.seed(
            yard,
            [
                held_worker(1, &gate),
                held_worker(3, &gate),
                held_worker(2, &gate),
            ],
        );
        b.stepping(yard, Stepping::Passive);
        b.stepping(swept, Stepping::Passive);
        let sweep = b
            .transition(
                "Sweep",
                (ResetArc::new(yard)
                    .filter_all("two_to_do", |nets: &[&Net]| {
                        nets.iter()
                            .copied()
                            .filter(|net| count(net, "Todo") == 2)
                            .collect()
                    })
                    .named("yard"),),
                (swept.named("swept").passing_on("yard").as_many_as("yard"),),
                |all: Vec<Lent<Net>>| (all.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
            )
            .id();
        let mut net = b.build().expect("a yard");
        let workers = ids(&net, yard);
        let mut working = Vec::new();
        for &at in busy {
            let inner = net.nested(yard.id(), workers[at]).unwrap()[0].1;
            let work = inner.transition_named("Work").unwrap();
            let firing = net
                .nested_scope(yard.id(), workers[at], |nets| {
                    nets[0].1.fire_with(work, ROOM)
                })
                .expect("the worker")
                .expect("Work is enabled")
                .expect("named");
            working.push((workers[at], work, firing));
        }

        let status = net.transition_status(sweep).unwrap();
        assert!(status.enabled, "{busy:?}");
        assert!(status.waiting_for_free_token, "{busy:?}");
        let refused = net.fire(sweep).unwrap_err();
        let (named, would) = if busy.len() == 1 {
            (workers[0], false)
        } else {
            (workers[1], true)
        };
        let work = working[usize::from(would)].1;
        assert!(
            matches!(
                &refused,
                NetError::CarrierBusy { busy, path, token_use, reserved: false, .. }
                    if *busy == work
                        && path[0] == PathStep::Token { place: yard.id(), token: named, net: String::new() }
                        && *token_use == if would { TokenUse::Take } else { TokenUse::Handed }
            ),
            "{busy:?}: {refused:?}"
        );
        let inner = net.nested(yard.id(), named).unwrap()[0].1.id();
        let (what, why) = if would {
            (
                "a token it would take",
                "a token whose net, at any depth, has a firing in flight is taken only by an arc \
                 that only passes its tokens on, of a transition that has one try and does not \
                 wait for its launch",
            )
        } else {
            (
                "a token its filter would be handed",
                "its filter is handed every token the other arcs leave, none in use, so it waits \
                 while one is",
            )
        };
        assert_eq!(
            refused.to_string(),
            format!(
                "transition \"Sweep\" waits for a free token: a firing of transition \"Work\" is in \
                 flight in net \"{inner:?}\", which {what} at place \"Yard\" carries, until it \
                 lands, and {why}. Fire it again once that firing has landed"
            ),
            "{busy:?}: why it waits"
        );

        let returns = Returns::of(&mut net);
        gate.open();
        returns.take(working.len());
        net.fire_and_wait(sweep)
            .expect("the fire lands each Work, and every worker is at rest");
        for (_, _, firing) in &working {
            assert!(firing.outcome().is_some_and(Outcome::landed), "{busy:?}");
        }
        let left = if busy.len() == 1 {
            &workers[..2]
        } else {
            &workers[..1]
        };
        assert_eq!(
            ids(&net, yard),
            left,
            "{busy:?}: those with two to do are taken"
        );
    }
}

/// Workers with 1, 3 and 2 jobs in a passive yard, `Work` reserved in the
/// first. `Sweep`'s reset arc, which passes on nothing, has a filter over
/// all that returns those with two to do: it is handed no token in use, so
/// it waits for the first, refused for the firing reserved there, saying
/// why it waits and when to fire again. Once the reservation is cancelled,
/// `Sweep` takes the third alone.
#[test]
fn a_reset_arc_whose_filter_is_over_all_waits_for_a_reserved_carrier_saying_why() {
    let reserving = |jobs: u32| {
        let mut b = NetBuilder::new();
        let todo = b.place::<u32>("Todo");
        let done = b.place::<u32>("Done");
        b.port(todo);
        b.seed(todo, 0..jobs);
        b.transition(
            "Work",
            (TakeArc::new(todo).named("todo"),),
            (done.named("done").passing_on("todo"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .waits_for_launch();
        b.build().expect("a worker")
    };
    let mut b = NetBuilder::new();
    b.exposed();
    let yard = b.place_nested::<Net>("Yard");
    let swept = b.place::<u32>("Swept");
    b.seed(yard, [reserving(1), reserving(3), reserving(2)]);
    b.stepping(yard, Stepping::Passive);
    let sweep = b
        .transition(
            "Sweep",
            (ResetArc::new(yard)
                .filter_all("two_to_do", |nets: &[&Net]| {
                    nets.iter()
                        .copied()
                        .filter(|net| count(net, "Todo") == 2)
                        .collect()
                })
                .named("yard"),),
            (swept.named("n"),),
            |all: Vec<Lent<Net>>| (u32::try_from(all.len()).unwrap(),),
        )
        .id();
    let mut net = b.build().expect("a yard");
    let workers = ids(&net, yard);
    let first = net.nested(yard.id(), workers[0]).unwrap()[0].1.id();
    net.nested_scope(yard.id(), workers[0], |nets| {
        let work = nets[0].1.transition_named("Work").unwrap();
        assert!(nets[0].1.fire(work).unwrap().unwrap().is_reserved());
    })
    .expect("the first worker");

    let refused = net.fire(sweep).unwrap_err();
    assert!(
        matches!(
            &refused,
            NetError::CarrierBusy { token_use: TokenUse::Handed, reserved: true, path, .. }
                if path[0] == PathStep::Token { place: yard.id(), token: workers[0], net: String::new() }
        ),
        "{refused:?}"
    );
    assert_eq!(
        refused.to_string(),
        format!(
            "transition \"Sweep\" waits for a free token: a firing of transition \"Work\" is reserved \
             in net \"{first:?}\", which a token its filter would be handed at place \"Yard\" \
             carries, until it lands or is cancelled, and its filter is handed every token the \
             other arcs leave, none in use, so it waits while one is. Fire it again once that \
             firing has landed or has been cancelled"
        )
    );
    net.nested_scope(yard.id(), workers[0], |nets| {
        let work = nets[0].1.transition_named("Work").unwrap();
        nets[0].1.cancel(work).expect("the reservation");
    })
    .expect("the first worker");
    net.fire_and_wait(sweep).expect("at rest");
    assert_eq!(ids(&net, yard), workers[..2], "the third taken");
}

// ----- the first token in use ------------------------------------------------------

/// A post whose `File` takes a letter from its port `Inbox`, which holds
/// one, into `Ledger`, its transition function waiting at `gate`.
fn letter_post(gate: Gate) -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    let inbox = b.place::<String>("Inbox");
    let ledger = b.place::<String>("Ledger");
    b.port(inbox);
    b.seed(inbox, ["x".to_owned()]);
    b.transition(
        "File",
        (TakeArc::new(inbox).named("letter"),),
        (ledger.named("ledger").passing_on("letter"),),
        move |letter: Lent<String>| {
            gate.pass();
            (letter.pass_on(),)
        },
    );
    b.build().expect("a post")
}

/// The net around `count` posts in a passive place, and its handles.
struct PostRoom {
    net: Net,
    posts: PlaceRef<Net>,
    look: TransitionId,
    more: Vec<TransitionId>,
}

/// `count` posts in the passive place `Posts`, each `File` waiting at
/// `release`; `Look`, which reads a post and takes `G`'s token, one where
/// `look`, its transition function waiting at `release`; and the
/// transitions `more` declares, handed `Posts` and `Out`.
fn post_room(
    count: usize,
    look: bool,
    release: &Gate,
    more: impl FnOnce(&mut NetBuilder, PlaceRef<Net>, PlaceRef<u32>) -> Vec<TransitionId>,
) -> PostRoom {
    let mut b = NetBuilder::new();
    b.exposed();
    let posts = b.place_nested::<Net>("Posts");
    let g = b.place::<u32>("G");
    let out = b.place::<u32>("Out");
    b.stepping(posts, Stepping::Passive);
    b.seed(posts, (0..count).map(|_| letter_post(release.clone())));
    if look {
        b.seed(g, [1]);
    }
    let held = release.clone();
    let look = b
        .transition(
            "Look",
            (
                ReadArc::new(posts).named("post"),
                TakeArc::new(g).named("g"),
            ),
            (out.named("out").passing_on("g"),),
            move |_: &Net, g: Lent<u32>| {
                held.pass();
                (g.pass_on(),)
            },
        )
        .id();
    let more = more(&mut b, posts, out);
    PostRoom {
        net: b.build().expect("a post room"),
        posts,
        look,
        more,
    }
}

/// Launches the first post's `File`, in flight until its gate opens: the
/// firing, the post's token, the post's net and `File` there.
fn filed(room: &mut PostRoom) -> (Firing, TokenId, petritype::NetId, TransitionId) {
    let place = room.posts.id();
    let token = ids(&room.net, room.posts)[0];
    room.net
        .nested_scope(place, token, |nets| {
            let post = &mut *nets[0].1;
            let file = post.transition_named("File").unwrap();
            let firing = post.fire_with(file, ROOM).unwrap().expect("named");
            (firing, token, post.id(), file)
        })
        .expect("the first post")
}

/// Lands `firing` in the post the token `token` at `Posts` carries.
fn lands_in_post(room: &mut PostRoom, token: TokenId, firing: &Firing) {
    room.net
        .nested_scope(room.posts.id(), token, |nets| lands(nets[0].1, firing))
        .expect("the post");
}

const BUSY_WHY: &str = "a token whose net, at any depth, has a firing in flight is taken only by \
                        an arc that only passes its tokens on, of a transition that has one try \
                        and does not wait for its launch. Fire it again once that firing has \
                        landed";

/// `Pair` takes two posts: the first has `File` in flight, and `Look`,
/// which passes over it, reads the second. A fire of `Pair` by name is
/// refused for the first token in use as the search meets them, arcs in
/// declaration order and each arc's tokens oldest first: the busy carrier,
/// not the post being read.
#[test]
fn a_take_of_two_is_refused_for_the_first_of_its_tokens_in_use_a_busy_carrier_before_one_being_read()
 {
    let release = Gate::new();
    let mut room = post_room(2, true, &release, |b, posts, out| {
        vec![
            b.transition(
                "Pair",
                (TakeArc::new(posts).list_of(2).named("posts"),),
                (out.named("n"),),
                |posts: Vec<Lent<Net>>| (u32::try_from(posts.len()).unwrap(),),
            )
            .id(),
        ]
    });
    let pair = room.more[0];
    let (filing, first, busy, file) = filed(&mut room);
    let reading = room.net.fire_with(room.look, ROOM).unwrap().expect("named");
    assert!(!reading.is_reserved());
    let second = ids(&room.net, room.posts)[1];
    assert!(
        room.net.token_held_by(room.posts.id(), second).len() == 1,
        "Look reads the second"
    );

    let refused = room.net.fire(pair).unwrap_err();
    assert!(
        matches!(
            &refused,
            NetError::CarrierBusy { busy: b, token_use: TokenUse::Take, path, .. }
                if *b == file
                    && path[0] == PathStep::Token { place: room.posts.id(), token: first, net: String::new() }
        ),
        "{refused:?}"
    );
    assert_eq!(
        refused.to_string(),
        format!(
            "transition \"Pair\" waits for a free token: a firing of transition \"File\" is in flight \
             in net \"{busy:?}\", which a token it would take at place \"Posts\" carries, until it \
             lands, and {BUSY_WHY}"
        )
    );
    release.open();
    lands_in_post(&mut room, first, &filing);
    lands(&mut room.net, &reading);
}

/// `Stamp` reads the post, which has `File` in flight, and then takes the
/// ticket `Check` reads. A fire of `Stamp` by name is refused for the post,
/// its first arc's, though that arc reads and the other takes.
#[test]
fn a_refusal_names_the_first_token_in_use_by_its_arcs_in_declaration_order_a_read_arc_first() {
    let release = Gate::new();
    let checked = release.clone();
    let mut room = post_room(1, false, &release, move |b, posts, out| {
        let tickets = b.place::<u32>("Tickets");
        let stamped = b.place::<u32>("Stamped");
        b.seed(tickets, [5]);
        let check = b
            .transition(
                "Check",
                (ReadArc::new(tickets).named("ticket"),),
                (out.named("n"),),
                move |ticket: &u32| {
                    checked.pass();
                    (*ticket,)
                },
            )
            .id();
        let stamp = b
            .transition(
                "Stamp",
                (
                    ReadArc::new(posts).named("post"),
                    TakeArc::new(tickets).named("ticket"),
                ),
                (stamped.named("n").passing_on("ticket"),),
                |_: &Net, ticket: Lent<u32>| (ticket.pass_on(),),
            )
            .id();
        vec![check, stamp]
    });
    let [check, stamp] = room.more[..] else {
        panic!("Check and Stamp")
    };
    let (filing, first, busy, file) = filed(&mut room);
    let checking = room.net.fire_with(check, ROOM).unwrap().expect("named");
    assert!(!checking.is_reserved());

    let refused = room.net.fire(stamp).unwrap_err();
    assert!(
        matches!(
            &refused,
            NetError::CarrierBusy { busy: b, token_use: TokenUse::Read, .. } if *b == file
        ),
        "{refused:?}"
    );
    assert!(
        refused.to_string().contains(&format!(
            "a firing of transition \"File\" is in flight in net \"{busy:?}\", which a token it \
             would read at place \"Posts\" carries, until it lands"
        )),
        "{refused}"
    );
    release.open();
    lands_in_post(&mut room, first, &filing);
    lands(&mut room.net, &checking);
}

/// `Count` surveys three posts, at least one, with a filter over all that,
/// handed three, returns all but the oldest, and else none. With the first
/// post busy, `Count` is enabled on the other two, which are free; but a
/// launch is handed those two alone, and its filter returns none. A fire by
/// name is refused for the busy post, a token at its place, though no token
/// it would read is in use, and `waiting` names it too.
#[test]
fn a_survey_whose_filter_over_all_answers_otherwise_without_a_busy_carrier_is_refused_naming_it() {
    let release = Gate::new();
    let mut room = post_room(3, false, &release, |b, posts, out| {
        vec![
            b.transition(
                "Count",
                (SurveyArc::new(posts)
                    .at_least(1)
                    .filter_all("all_but_the_oldest_of_three", |posts: &[&Net]| {
                        if posts.len() == 3 {
                            posts[1..].to_vec()
                        } else {
                            Vec::new()
                        }
                    })
                    .named("posts"),),
                (out.named("n"),),
                |posts: Vec<&Net>| (u32::try_from(posts.len()).unwrap(),),
            )
            .id(),
        ]
    });
    let count = room.more[0];
    let (filing, first, busy, file) = filed(&mut room);
    let status = room.net.transition_status(count).unwrap();
    assert!(status.enabled);
    assert!(status.waiting_for_free_token);

    let refused = room.net.fire(count).unwrap_err();
    assert!(
        matches!(
            &refused,
            NetError::CarrierBusy { busy: b, token_use: TokenUse::AtPlace, reserved: false, path, .. }
                if *b == file
                    && path[0] == PathStep::Token { place: room.posts.id(), token: first, net: String::new() }
        ),
        "{refused:?}"
    );
    let said = format!(
        "transition \"Count\" waits for a free token: a firing of transition \"File\" is in flight in \
         net \"{busy:?}\", which a token at place \"Posts\" carries, until it lands, and \
         {BUSY_WHY}"
    );
    assert_eq!(refused.to_string(), said);
    let Some(petritype::Waiting::FreeToken(free)) = room.net.waiting() else {
        panic!("a run ending there says so")
    };
    assert_eq!(
        (
            free.token_use,
            free.token.as_ref().unwrap().id,
            free.holder.map(|holder| holder.transition)
        ),
        (TokenUse::AtPlace, first, Some(file))
    );
    assert_eq!(
        free.words,
        format!(
            "transition \"Count\" waits for a free token: a firing of transition \"File\" is in \
             flight in net \"{busy:?}\", which a token at place \"Posts\" carries, until it lands, \
             and {BUSY_WHY}"
        )
    );
    release.open();
    lands_in_post(&mut room, first, &filing);
}

/// `Grab`'s guard reads external state: it refuses the post, and would
/// accept it if asked again. Its one answer stands, and nothing at its
/// place is in use, so a fire by name is refused as not enabled, no
/// binding, without asking it again.
#[test]
fn a_fire_whose_guard_answers_otherwise_when_asked_again_with_nothing_in_use_is_not_enabled() {
    let answers = Arc::new(Mutex::new(std::collections::VecDeque::from([false, true])));
    let asked = Arc::clone(&answers);
    let mut b = NetBuilder::new();
    let posts = b.place_nested::<Net>("Posts");
    let out = b.place::<u32>("Out");
    b.stepping(posts, Stepping::Passive);
    b.seed(posts, [letter_post(Gate::opened())]);
    let grab = b
        .transition(
            "Grab",
            (TakeArc::new(posts).named("post"),),
            (out.named("n"),),
            |_: Lent<Net>| (1u32,),
        )
        .guard(petritype::Guard::function(
            "door",
            ("post",),
            move |_: &Net| asked.lock().unwrap().pop_front().unwrap_or(true),
        ))
        .reads_external_state(petritype::ExternalState::new())
        .id();
    let mut net = b.build().expect("a post room");
    let refused = net.fire(grab).unwrap_err();
    assert!(
        matches!(
            &refused,
            NetError::NotEnabled { reason, .. } if **reason == petritype::NotEnabledReason::NoBinding
        ),
        "{refused:?}"
    );
    assert_eq!(
        refused.to_string(),
        "transition \"Grab\" is not enabled: no binding"
    );
    assert_eq!(
        answers.lock().unwrap().len(),
        1,
        "the first answer stands: the guard is asked once"
    );
    assert_eq!(net.count(out.id()), 0);
}

/// `each_round` cannot start a reader of a carrier inside which the
/// concurrent driver has a firing in flight, so the firing always has its
/// way home: `Look`, launched by `each_round` while the worker works, is
/// refused, the work lands, and the driver launches `Look` once the worker
/// is at rest. The worker's transition function rings the bell as it
/// starts, so that the run, waiting for it, has a round in which to try.
#[test]
fn each_round_cannot_start_a_reader_of_a_carrier_the_driver_works_in() {
    let started = Arc::new(AtomicBool::new(false));
    let release = Gate::new();
    let released = release.clone();
    let started_too = Arc::clone(&started);
    let bell = RunSignal::new();
    let rings = bell.clone();
    let mut todo = NetBuilder::new();
    let jobs = todo.place::<u32>("Todo");
    let done = todo.place::<u32>("Done");
    todo.seed(jobs, [0]);
    todo.transition(
        "Work",
        (TakeArc::new(jobs).named("todo"),),
        (done.named("done").passing_on("todo"),),
        move |n: Lent<u32>| {
            started_too.store(true, Ordering::SeqCst);
            rings.wake();
            released.pass();
            (n.pass_on(),)
        },
    );
    let worker = todo.build().expect("a worker");

    let looks = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&looks);
    let mut b = NetBuilder::new();
    b.exposed();
    let yard = b.place_nested::<Net>("Yard");
    let tickets = b.place::<()>("Tickets");
    b.seed(yard, [worker]);
    b.stepping(yard, Stepping::TakeTurns);
    let look = b
        .transition(
            "Look",
            (
                TakeArc::new(tickets).named("ticket"),
                ReadArc::new(yard).named("yard"),
            ),
            (),
            move |_: Lent<()>, net: &Net| seen.lock().unwrap().push(count(net, "Done")),
        )
        .id();
    let mut net = b.build().expect("a yard");
    let mut refused = None;
    let threads = std::num::NonZeroUsize::new(2).unwrap();

    let summary = drivers::run_indefinitely(
        &mut net,
        Mode::ConcurrentWith { threads },
        None,
        &bell,
        |net| {
            if started.load(Ordering::SeqCst) && refused.is_none() {
                net.put(tickets, ());
                bell.wake();
                refused = Some(net.fire(look).map(drop));
                release.open();
            }
            if !looks.lock().unwrap().is_empty() {
                bell.stop();
            }
        },
    )
    .expect("nothing fails");

    assert!(
        matches!(refused, Some(Err(NetError::CarrierBusy { .. }))),
        "{refused:?}"
    );
    assert_eq!(*looks.lock().unwrap(), [1], "Look read the worker at rest");
    assert!(net.is_quiescent_deep(), "{summary:?}");
    let carrier = ids(&net, yard)[0];
    assert_eq!(
        count(net.nested(yard.id(), carrier).unwrap()[0].1, "Done"),
        1,
        "the work landed"
    );
}

// ----- a run that cannot go further ------------------------------------------------

/// While a transition is enabled whose tokens are being read, the net's
/// choice is nothing, and `waiting` says why. A run takes over the firing
/// in flight and lands it, which it does not count as its own: one stopped
/// at once ends once it has, launching nothing, and the next goes on and
/// quiesces.
#[test]
fn a_run_takes_over_a_reader_in_flight_and_goes_on() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let Shelf {
            mut net,
            out,
            look,
            looking,
            take,
            ..
        } = shelf(&[1]);
        let reading = net.fire(look).unwrap().expect("named");
        assert_eq!(net.step_one().unwrap(), None, "{mode:?}");
        let Some(petritype::Waiting::FreeToken(free)) = net.waiting() else {
            panic!("Take waits")
        };
        assert_eq!(
            free.words,
            "transition \"Take\" waits for a free token: firing 1 of transition \"Look\" reads a \
             token it would take, until it lands, and a firing that takes a token needs it alone, \
             and one being read is held, shared, until its firing lands. Fire it again once that \
             firing has landed"
        );
        let holder = free.holder.expect("Look holds the token");
        assert_eq!(
            (holder.transition, holder.state),
            (look, HolderState::Reads)
        );

        looking.open();
        let bell = RunSignal::new();
        let summary =
            drivers::run_indefinitely(&mut net, mode, None, &bell, |_| bell.stop()).unwrap();
        assert!(
            reading.outcome().is_some_and(Outcome::landed),
            "{mode:?}: the run landed Look"
        );
        assert_eq!(summary.counts.launched, 0, "{mode:?}: {summary:?}");
        assert!(values(&net, out).is_empty(), "{mode:?}: stopped at once");
        assert_eq!(net.waiting(), None, "Take can launch");
        let summary = drivers::run(&mut net, mode, Limits::default()).unwrap();
        assert!(summary.quiesced && summary.waiting.is_none(), "{summary:?}");
        assert_eq!(values(&net, out), [1]);
        assert!(!net.transition_status(take).unwrap().enabled);
        assert_eq!(net.waiting(), None, "nothing is enabled");
    }
}

/// Through a window: a firing of the net around that reads a token of a
/// subnet's port holds the subnet still, a removal at the port refused for
/// that (`SubnetHeld`), and a token a firing of the subnet reads is refused
/// to the net around it, the refusal naming that firing and the way to it.
#[test]
fn a_port_token_being_read_is_refused_through_the_window_too() {
    let mut level = NetBuilder::new();
    let lobby = level.place::<String>("Lobby");
    let watches = level.place::<()>("Watches");
    level.port(lobby);
    level.seed(watches, [()]);
    let patrol = level
        .transition(
            "Patrol",
            (
                TakeArc::new(watches).named("watch"),
                ReadArc::new(lobby).named("lobby"),
            ),
            (),
            |_: Lent<()>, _: &String| {},
        )
        .id();
    let level = level.build().expect("a level");

    let mut b = NetBuilder::new();
    b.exposed();
    let level_1 = b.subnet_place("Level 1", level);
    let door = b.port_of::<String>(level_1, "Lobby");
    let greets = b.place::<()>("Greets");
    b.seed(greets, [()]);
    let greet = b
        .transition(
            "Greet",
            (
                TakeArc::new(greets).named("greet"),
                ReadArc::new(door).named("door"),
            ),
            (),
            |_: Lent<()>, _: &String| {},
        )
        .id();
    let mut world = b.build().expect("a world");
    let ada = world.put(door, "Ada".to_owned());

    let greeting = world.fire(greet).unwrap().expect("named");
    assert!(matches!(
        world.remove(door.id(), ada),
        Err(NetError::SubnetHeld { transition, .. }) if transition == greet
    ));
    assert!(matches!(
        world.subnet_scope(level_1.id(), |_| ()),
        Err(NetError::SubnetHeld { transition, .. }) if transition == greet
    ));
    lands(&mut world, &greeting);

    // Nothing here lands a firing before the test waits for it.
    let patrolling = world
        .subnet_scope(level_1.id(), |level| level.fire(patrol))
        .expect("the level")
        .expect("Patrol is enabled")
        .expect("named");
    let refused = world.remove(door.id(), ada).unwrap_err();
    assert!(
        matches!(
            &refused,
            NetError::BeingRead { reader: Some((reader, _)), path, .. }
                if *reader == patrol && **path == [PathStep::Subnet { place: level_1.id() }]
        ),
        "{refused:?}"
    );
    let level = world.subnet(level_1.id()).unwrap().id();
    assert!(
        refused.to_string().ends_with(&format!(
            "is being read by the firing of transition \"Patrol\" in net \"{level:?}\", the \
             subnet of place \"Level 1\", until its firing lands"
        )),
        "{refused}"
    );
    world
        .subnet_scope(level_1.id(), |level| lands(level, &patrolling))
        .expect("the level");
    world.remove(door.id(), ada).expect("free");
}

/// An import waits for the readers to land, as for any firing in flight.
#[cfg(feature = "serde")]
#[test]
fn an_import_is_refused_while_a_reader_is_in_flight() {
    let mut b = NetBuilder::new();
    let stock = b.place::<u32>("Stock");
    let tickets = b.place::<()>("Tickets");
    b.serializable(stock);
    b.serializable(tickets);
    b.seed(stock, [1]);
    b.seed(tickets, [()]);
    let look = b
        .transition(
            "Look",
            (
                TakeArc::new(tickets).named("ticket"),
                ReadArc::new(stock).named("stock"),
            ),
            (),
            |_: Lent<()>, _: &u32| {},
        )
        .id();
    let mut net = b.build().expect("a shelf");
    let reading = net.fire(look).unwrap().expect("named");
    assert!(matches!(
        net.import_marking(&petritype::Marking::new()),
        Err(CommandError::Net(NetError::InFlight { transition, .. })) if transition == look
    ));
    lands(&mut net, &reading);
    net.import_marking(&petritype::Marking::new())
        .expect("no reader now");
}
