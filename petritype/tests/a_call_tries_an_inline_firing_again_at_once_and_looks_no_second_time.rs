//! Where a try of an inline firing fails and its next is due at that
//! instant, no wait declared between them, the call that ran it runs the
//! next straight away, whether it launched the firing or found its try due;
//! and a call takes no second look for a try that came due, or free to
//! launch, while it worked, which waits for the next call that lands
//! (`rules/firing.md` 27). The same on a clock that stands still and on one
//! that moves, which here goes by a source each call of `Mine`'s function
//! moves on. No test sleeps or polls.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use petritype::control::Value;
use petritype::drivers::{self, Limits, Mode};
use petritype::{
    Clock, Command, DueKind, Event, FailureKind, Firing, Lent, ManualTime, Net, NetBuilder,
    Outcome, PlaceId, ReadArc, TakeArc, Timing, TransitionBuilder, TransitionId, Waiting,
};

/// 2026-12-22T09:00:00Z.
fn nine() -> SystemTime {
    SystemTime::UNIX_EPOCH + secs(1_797_930_000)
}

fn secs(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

/// `name`, inline, which takes the one token of its own place, `tokens` of
/// them there, `act` its function, handed the number of its call.
fn doing<'b>(
    b: &'b mut NetBuilder,
    name: &str,
    tokens: usize,
    act: impl Fn(u32) -> bool + Send + Sync + 'static,
) -> TransitionBuilder<'b> {
    let from = b.place::<u32>(format!("In {name}"));
    b.seed(from, vec![1; tokens]);
    let calls = AtomicU32::new(0);
    let mut built = b.transition(
        name,
        (TakeArc::new(from).named("x"),),
        (),
        move |_: Lent<u32>| {
            if act(calls.fetch_add(1, Ordering::SeqCst) + 1) {
                Ok(())
            } else {
                Err(std::io::Error::other("not yet"))
            }
        },
    );
    built.inline().real_time_limit(secs(600));
    built
}

/// What happened since: each transition and what became of it.
type Told = Arc<Mutex<Vec<String>>>;

fn listen(net: &mut Net) -> Told {
    let told = Told::default();
    let tells = Arc::clone(&told);
    net.observe(move |event, _, net| {
        let (transition, word) = match event {
            Event::Launched { transition, .. } => (transition, "launched"),
            Event::TryLaunched { transition, .. } => (transition, "try"),
            Event::TryFailed { transition, .. } => (transition, "failed try"),
            Event::Landed { transition, .. } => (transition, "landed"),
            Event::Failed { transition, .. } => (transition, "failed"),
            _ => return,
        };
        let (_, info) = net
            .transitions()
            .find(|(id, _)| id == transition)
            .expect("one of its own");
        let name = info.name;
        tells.lock().unwrap().push(format!("{name} {word}"));
    });
    told
}

fn take(told: &Told) -> Vec<String> {
    std::mem::take(&mut *told.lock().unwrap())
}

/// Each case a test goes through that told otherwise than expected, all of
/// them said at its end.
#[derive(Default)]
struct Cases(Vec<String>);

impl Cases {
    fn check(&mut self, case: &str, told: &[String], expected: &[&str]) {
        if told != expected {
            self.0
                .push(format!("{case}:\n  told {told:?}\n  not {expected:?}"));
        }
    }
}

impl Drop for Cases {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            assert!(self.0.is_empty(), "{}", self.0.join("\n"));
        }
    }
}

const LAUNCHED: [&str; 2] = ["Mine launched", "Mine failed try"];
const AGAIN: [&str; 4] = ["Mine try", "Mine failed try", "Mine try", "Mine landed"];
const OTHER: [&str; 2] = ["Other try", "Other landed"];

#[derive(Clone, Copy, Default)]
struct Make {
    moving: bool,
    /// How many seconds on `Mine`'s second try is due.
    first: u64,
    /// Whether a firing of `Mine` waits for its launch.
    booked: bool,
    /// Whether `Mine` is in the subnet `Shop`.
    inside: bool,
    /// Whether there is a firing of `Book` to reserve.
    booking: bool,
    /// Whether `Free`, inline, is enabled.
    free: bool,
}

/// `Mine`, of four tries, the first two failing: its second due `first`
/// seconds after its first failed, every later one at once. `Other`, which
/// fails its first try, its second due 5 seconds on. On a clock that moves,
/// each call of `Mine`'s function takes 10 seconds of it.
struct Desk {
    net: Net,
    hand: ManualTime,
    moving: bool,
    shop: Option<PlaceId>,
}

fn desk(make: Make) -> Desk {
    let hand = ManualTime::new(nine());
    let mine = |b: &mut NetBuilder| {
        let moves = hand.clone();
        let mut mine = doing(b, "Mine", 1, move |call| {
            if make.moving {
                moves.move_on(secs(10));
            }
            call > 2
        });
        mine.tries(4).wait_between_tries(Timing::wait_function(
            "pause",
            (),
            move |start: SystemTime, number: u32| {
                start.checked_add(secs(if number == 1 { make.first } else { 0 }))
            },
        ));
        if make.booked {
            mine.waits_for_launch();
        }
    };
    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(
        Clock::simulated(nine())
            .rate(if make.moving { 1.0 } else { 0.0 })
            .source(hand.clone()),
    );
    let shop = if make.inside {
        let mut inner = NetBuilder::new();
        inner.exposed();
        mine(&mut inner);
        Some(b.subnet_place("Shop", inner.build().unwrap()).id())
    } else {
        mine(&mut b);
        None
    };
    doing(&mut b, "Other", 1, |call| call > 1)
        .tries(2)
        .wait_between_tries(Timing::after(secs(5)));
    doing(&mut b, "Free", usize::from(make.free), |_| true);
    doing(&mut b, "Book", usize::from(make.booking), |_| true).waits_for_launch();
    let mut net = b.build().unwrap();
    // So that the subnet has the first turn.
    net.had_its_turn();
    Desk {
        net,
        hand,
        moving: make.moving,
        shop,
    }
}

fn named(net: &Net, name: &str) -> TransitionId {
    net.transition_named(name).unwrap()
}

impl Desk {
    /// `act` on the net `Mine` is in.
    fn at_mine<R>(&mut self, act: impl FnOnce(&mut Net) -> R) -> R {
        match self.shop {
            Some(shop) => self.net.subnet_scope(shop, act).unwrap(),
            None => act(&mut self.net),
        }
    }

    /// `name` fired once, and between its tries.
    fn between(&mut self, name: &str) -> Firing {
        let fire = |net: &mut Net| net.fire(named(net, name)).unwrap().expect("named");
        let firing = if name == "Mine" {
            self.at_mine(fire)
        } else {
            fire(&mut self.net)
        };
        assert!(firing.is_between_tries());
        firing
    }

    fn on(&mut self, seconds: u64) {
        if self.moving {
            self.hand.move_on(secs(seconds));
        } else {
            let to = self.net.now() + secs(seconds);
            self.net.advance_to(to).unwrap();
        }
    }
}

// ----- a firing the call launches ------------------------------------------

/// The call answers with the firing landed at its third try. `Other`'s try,
/// which on the clock that moves came due as `Mine` ran, is left to the next
/// call.
#[test]
fn a_call_runs_every_try_due_at_once_of_the_inline_firing_it_launched() {
    let mut cases = Cases::default();
    for moving in [false, true] {
        for (call, inside) in [
            ("a fire by name", false),
            ("a fire by name", true),
            ("a fire", false),
            ("a fire", true),
            ("a step", false),
            ("a launch", false),
        ] {
            let case = format!("{call}, inside {inside}, moving {moving}");
            let mut desk = desk(Make {
                moving,
                inside,
                booked: call == "a launch",
                ..Make::default()
            });
            desk.between("Other");
            let mine = desk.at_mine(|net| named(net, "Mine"));
            if call == "a launch" {
                desk.net.fire(mine).unwrap();
            }
            let told = listen(&mut desk.net);
            let firing = match call {
                "a fire by name" => desk.at_mine(|net| net.fire(mine).unwrap().unwrap()),
                "a fire" => desk.net.fire(None).unwrap().unwrap(),
                "a step" => desk.net.step().unwrap().remove(0),
                _ => desk.net.launch(mine, Value::None).unwrap(),
            };
            cases.check(&case, &take(&told), &[&LAUNCHED[..], &AGAIN].concat());
            let landed = firing.outcome().is_some_and(Outcome::landed);
            cases.check(&case, &[format!("landed {landed}")], &["landed true"]);
            if !moving {
                desk.on(5);
            }
            desk.net.catch_up().unwrap();
            cases.check(&format!("{case}, the next call"), &take(&told), &OTHER);
        }
    }
}

/// `Free`, launched in the step after `Mine`, has landed by the time `Mine`
/// is tried again.
#[test]
fn a_step_lands_all_its_inline_firings_and_then_tries_the_failed_one_again() {
    for moving in [false, true] {
        let mut desk = desk(Make {
            moving,
            free: true,
            ..Make::default()
        });
        desk.between("Other");
        let told = listen(&mut desk.net);
        desk.net.step().unwrap();
        assert_eq!(
            take(&told),
            [
                &[
                    "Mine launched",
                    "Free launched",
                    "Mine failed try",
                    "Free landed"
                ][..],
                &AGAIN
            ]
            .concat(),
            "moving {moving}"
        );
    }
}

/// Of two inline firings of a step that both fail, each ends its first try
/// before either is tried again; then the first is tried until it ends, and
/// then the second (`rules/firing.md` 27).
#[test]
fn a_step_of_two_inline_firings_that_fail_tries_each_until_it_ends() {
    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(Clock::simulated(nine()));
    for name in ["One", "Two"] {
        doing(&mut b, name, 1, |call| call > 2)
            .tries(3)
            .wait_between_tries(Timing::after(secs(0)));
    }
    let mut net = b.build().unwrap();
    let told = listen(&mut net);
    net.step().unwrap();
    assert_eq!(
        take(&told),
        [
            "One launched",
            "Two launched",
            "One failed try",
            "Two failed try",
            "One try",
            "One failed try",
            "One try",
            "One landed",
            "Two try",
            "Two failed try",
            "Two try",
            "Two landed",
        ]
    );
}

/// `Mine`'s next try is due a second after its first failed.
#[test]
fn a_call_leaves_an_inline_firing_whose_next_try_is_not_due_at_once_between_its_tries() {
    for moving in [false, true] {
        let mut desk = desk(Make {
            moving,
            first: 1,
            ..Make::default()
        });
        let told = listen(&mut desk.net);
        desk.between("Mine");
        assert_eq!(take(&told), LAUNCHED, "moving {moving}");
    }
}

/// "At once" is by what the wait answered: a wait of a second that has passed
/// by the time the call would try again, an observer of the failed try taking
/// its time, leaves the try to the next call.
#[test]
fn a_wait_that_has_passed_since_the_try_failed_is_not_at_once() {
    let mut desk = desk(Make {
        moving: true,
        first: 1,
        ..Make::default()
    });
    let told = listen(&mut desk.net);
    let moves = desk.hand.clone();
    desk.net.observe(move |event, _, _| {
        if matches!(event, Event::TryFailed { .. }) {
            moves.move_on(secs(2));
        }
    });
    desk.between("Mine");
    assert_eq!(take(&told), LAUNCHED);
    desk.net.catch_up().unwrap();
    assert_eq!(take(&told), AGAIN);
}

// ----- a try the call finds due --------------------------------------------

const FINDS: [&str; 8] = [
    "a catch-up",
    "a deep catch-up",
    "a fire by name",
    "a fire",
    "a step",
    "a launch",
    "a cancel",
    "a wait",
];

/// A desk whose `Mine`, then `Other`, failed a first try, the clock `on`
/// seconds on since, and `call` made, with what it told and what it
/// launched or cancelled anew.
fn found_due(call: &str, make: Make, on: u64) -> (Desk, Told, &'static [&'static str]) {
    let booking = matches!(call, "a launch" | "a cancel");
    let mut desk = desk(Make {
        free: matches!(call, "a fire by name" | "a fire" | "a step"),
        booking,
        ..make
    });
    let (free, book) = (named(&desk.net, "Free"), named(&desk.net, "Book"));
    if booking {
        desk.net.fire(book).unwrap();
    }
    let mine = desk.between("Mine");
    let other = desk.between("Other");
    desk.on(on);
    let told = listen(&mut desk.net);
    let net = &mut desk.net;
    let new: &[&str] = match call {
        "a catch-up" => {
            net.catch_up().unwrap();
            &[]
        }
        "a deep catch-up" => {
            net.catch_up_deep().unwrap();
            &[]
        }
        "a fire by name" => {
            net.fire(free).unwrap();
            &["Free launched", "Free landed"]
        }
        "a fire" => {
            net.fire(None).unwrap();
            &["Free launched", "Free landed"]
        }
        "a step" => {
            net.step().unwrap();
            &["Free launched", "Free landed"]
        }
        "a launch" => {
            net.launch(book, Value::None).unwrap();
            &["Book launched", "Book landed"]
        }
        "a cancel" => {
            net.cancel(book).unwrap();
            &["Book failed"]
        }
        _ => {
            // A wait for `Mine` ends with it; one asked of the net around
            // ends at once, a firing of a net inside not waited for.
            let inside = desk.shop.is_some();
            drop(other);
            net.wait(&[mine]).unwrap();
            assert!(!inside || desk.shop.is_some());
            &[]
        }
    };
    (desk, told, new)
}

/// The call finds `Mine`'s second try due. On the clock that moves its
/// function takes 10 seconds, in which `Other`'s comes due: that is left to
/// the next call.
#[test]
fn a_call_that_finds_a_try_due_runs_every_one_due_at_once_after_it_and_looks_no_second_time() {
    let mut cases = Cases::default();
    for moving in [false, true] {
        for inside in [false, true] {
            for call in FINDS {
                let case = format!("{call}, inside {inside}, moving {moving}");
                let make = Make {
                    moving,
                    inside,
                    first: 1,
                    ..Make::default()
                };
                let (mut desk, told, new) = found_due(call, make, 1);
                cases.check(&case, &take(&told), &[&AGAIN[..], new].concat());
                if !moving {
                    desk.on(4);
                }
                desk.net.catch_up().unwrap();
                cases.check(&format!("{case}, the next call"), &take(&told), &OTHER);
            }
        }
    }
}

/// Both second tries were due as the call looked, `Mine`'s first: its later
/// ones run straight away, and `Other`'s then.
#[test]
fn a_try_due_at_once_goes_before_another_the_call_found_due_after_it() {
    let mut cases = Cases::default();
    for moving in [false, true] {
        for call in FINDS {
            let make = Make {
                moving,
                first: 5,
                ..Make::default()
            };
            let (_, told, new) = found_due(call, make, if moving { 6 } else { 5 });
            cases.check(
                &format!("{call}, moving {moving}"),
                &take(&told),
                &[&AGAIN[..], &OTHER, new].concat(),
            );
        }
    }
}

/// `Mine`, its try due, takes the clock past the deadlines of `Near`, whose
/// try was due as the call looked, and of `Far`, whose was not. `Near`
/// fails, launching no try; `Far` fails at the next call.
#[test]
fn a_deadline_passed_while_a_call_worked_fails_only_a_firing_whose_try_it_found_due() {
    let hand = ManualTime::new(nine());
    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
    let moves = hand.clone();
    doing(&mut b, "Mine", 1, move |call| {
        if call > 1 {
            moves.move_on(secs(20));
        }
        call > 1
    })
    .tries(2)
    .wait_between_tries(Timing::after(secs(1)));
    for (name, wait) in [("Near", 2), ("Far", 30)] {
        doing(&mut b, name, 1, |_| false)
            .tries(2)
            .wait_between_tries(Timing::after(secs(wait)))
            .net_time_deadline(Timing::after(secs(10)));
    }
    let mut net = b.build().unwrap();
    for name in ["Mine", "Near", "Far"] {
        let transition = named(&net, name);
        assert!(net.fire(transition).unwrap().unwrap().is_between_tries());
    }
    let told = listen(&mut net);
    hand.move_on(secs(3));
    let ended = net.catch_up().unwrap();
    let kinds: Vec<FailureKind> = ended
        .iter()
        .filter_map(|firing| Some(firing.outcome()?.failure()?.kind))
        .collect();
    assert_eq!(kinds, [FailureKind::DeadlinePassed]);
    assert_eq!(take(&told), ["Mine try", "Mine landed", "Near failed"]);
    net.catch_up().unwrap();
    assert_eq!(take(&told), ["Far failed"]);
}

// ----- a try let go of ------------------------------------------------------

/// `Peek`, reserved, reads the token that carries `Other`'s net, or with
/// `port` takes from a port of the subnet it is in; `Other`'s try has come
/// due meanwhile. The launch of `Peek`, or its cancel, looked for tries due
/// before that let go of the net: the next call launches it.
#[test]
fn a_try_a_call_s_own_firing_held_back_waits_for_the_next_call() {
    let mut cases = Cases::default();
    for moving in [false, true] {
        for port in [false, true] {
            for launch in [false, true] {
                let hand = ManualTime::new(nine());
                let mut inner = NetBuilder::new();
                inner.exposed();
                let door = inner.place::<u32>("Door");
                inner.seed(door, [1]);
                inner.port(door);
                doing(&mut inner, "Other", 1, |call| call > 1)
                    .tries(2)
                    .wait_between_tries(Timing::after(secs(5)));
                let inner = inner.build().unwrap();
                let mut b = NetBuilder::new();
                b.exposed();
                b.clock(
                    Clock::simulated(nine())
                        .rate(if moving { 1.0 } else { 0.0 })
                        .source(hand.clone()),
                );
                let (lot, peek) = if port {
                    let lot = b.subnet_place("Lot", inner);
                    let door = b.port_of::<u32>(lot, "Door");
                    let mut peek = b.transition(
                        "Peek",
                        (TakeArc::new(door).named("x"),),
                        (),
                        |_: Lent<u32>| {},
                    );
                    (lot.id(), peek.inline().waits_for_launch().id())
                } else {
                    let lot = b.place_nested::<Net>("Lot");
                    b.seed(lot, [inner]);
                    let mut peek =
                        b.transition("Peek", (ReadArc::new(lot).named("lot"),), (), |_: &Net| {});
                    (lot.id(), peek.inline().waits_for_launch().id())
                };
                let mut net = b.build().unwrap();
                let other = |net: &mut Net| {
                    let other = named(net, "Other");
                    assert!(net.fire(other).unwrap().unwrap().is_between_tries());
                };
                if port {
                    net.subnet_scope(lot, other).unwrap();
                } else {
                    let (token, _) = net.tokens(lot).next().unwrap();
                    net.nested_scope(lot, token, |nets| other(&mut *nets[0].1))
                        .unwrap();
                }
                net.fire(peek).unwrap();
                if moving {
                    hand.move_on(secs(6));
                } else {
                    net.advance_by(secs(5)).unwrap();
                }
                let told = listen(&mut net);
                let case = format!("moving {moving}, port {port}, launch {launch}");
                let ended: &[&str] = if launch {
                    net.launch(peek, Value::None).unwrap();
                    &["Peek launched", "Peek landed"]
                } else {
                    net.cancel(peek).unwrap();
                    &["Peek failed"]
                };
                cases.check(&case, &take(&told), ended);
                net.catch_up().unwrap();
                cases.check(&format!("{case}, the next call"), &take(&told), &OTHER);
            }
        }
    }
}

/// What a try the call found due held back goes with it, due by then too:
/// `Hold`'s first try took from a port of `Lot`, so that `Other`'s, due in
/// there before it, waits; once `Hold`'s second has landed, the same look
/// launches it.
#[test]
fn a_look_goes_on_to_a_due_try_that_one_it_launched_had_held_back() {
    let hand = ManualTime::new(nine());
    let mut inner = NetBuilder::new();
    inner.exposed();
    let door = inner.place::<u32>("Door");
    inner.seed(door, [1]);
    inner.port(door);
    doing(&mut inner, "Other", 1, |call| call > 1)
        .tries(2)
        .wait_between_tries(Timing::after(secs(4)));
    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
    let lot = b.subnet_place("Lot", inner.build().unwrap());
    let door = b.port_of::<u32>(lot, "Door");
    let calls = AtomicU32::new(0);
    b.transition(
        "Hold",
        (TakeArc::new(door).named("x"),),
        (),
        move |_: Lent<u32>| match calls.fetch_add(1, Ordering::SeqCst) {
            0 => Err(std::io::Error::other("not yet")),
            _ => Ok(()),
        },
    )
    .inline()
    .tries(2)
    .wait_between_tries(Timing::after(secs(5)));
    let mut net = b.build().unwrap();
    net.subnet_scope(lot.id(), |lot| lot.fire(named(lot, "Other")))
        .unwrap()
        .unwrap();
    let hold = named(&net, "Hold");
    net.fire(hold).unwrap();
    hand.move_on(secs(6));
    let told = listen(&mut net);
    net.catch_up().unwrap();
    assert_eq!(
        take(&told),
        [&["Hold try", "Hold landed"][..], &OTHER].concat()
    );
}

// ----- a run ----------------------------------------------------------------

/// A run looks again as it goes on: `Other`'s try, which came due while
/// `Mine` ran, launches in it, but after every try due at once of `Mine`,
/// whether the run launched `Mine` or found its try due. A concurrent round
/// first lands every inline firing it launched.
#[test]
fn a_run_tries_an_inline_firing_again_at_once_and_looks_again_as_it_goes_on() {
    let mut cases = Cases::default();
    for mode in [Mode::Sequential, Mode::Concurrent] {
        for inside in [false, true] {
            for (found, on) in [(false, 0), (false, 6), (true, 1), (true, 6)] {
                for free in [false, true] {
                    let case = format!("{mode:?}, inside {inside}, found {found}, {on}, {free}");
                    let mut desk = desk(Make {
                        moving: true,
                        first: u64::from(found),
                        inside,
                        free,
                        ..Make::default()
                    });
                    if found {
                        desk.between("Mine");
                    }
                    desk.between("Other");
                    desk.on(on);
                    let told = listen(&mut desk.net);
                    let summary = drivers::run(&mut desk.net, mode, Limits::default()).unwrap();
                    assert!(summary.quiesced, "{case}");
                    // `Free`, where it is enabled: a sequential run looks
                    // again for tries due before it chooses anything new; a
                    // concurrent round launches it as it launched the tries
                    // it found due, with `Mine` in the net's own step, else
                    // once the subnet is at rest.
                    let free = |shown: bool| match (free, shown) {
                        (true, true) => &["Free launched", "Free landed"][..],
                        _ => &[],
                    };
                    let concurrent = mode == Mode::Concurrent;
                    let expected = if found {
                        let before = concurrent && on == 1;
                        [&AGAIN[..], free(before), &OTHER, free(!before)].concat()
                    } else {
                        let step = concurrent && !free(true).is_empty();
                        // `Free`, of the net around, lands before `Mine`, of
                        // the net inside.
                        let landing = match inside {
                            true => ["Free landed", "Mine failed try"],
                            false => ["Mine failed try", "Free landed"],
                        };
                        let both = [["Mine launched", "Free launched"], landing].concat();
                        let launched = if step { &both[..] } else { &LAUNCHED[..] };
                        let (first, then) = if on == 6 {
                            (&OTHER[..], &[][..])
                        } else {
                            (&[][..], &OTHER[..])
                        };
                        [first, launched, &AGAIN, then, free(!step)].concat()
                    };
                    let told = take(&told);
                    cases.check(&case, &told, &expected);
                }
            }
        }
    }
}

/// A limit on launches counts no later try: the run's one firing is tried
/// until it lands, in both modes.
#[test]
fn a_run_whose_limit_on_launches_is_spent_tries_its_last_firing_again_at_once() {
    let mut cases = Cases::default();
    for mode in [Mode::Sequential, Mode::Concurrent] {
        for moving in [false, true] {
            for inside in [false, true] {
                let mut desk = desk(Make {
                    moving,
                    inside,
                    free: true,
                    ..Make::default()
                });
                let told = listen(&mut desk.net);
                let limits = Limits {
                    stop_after_n_firings: Some(1),
                    ..Limits::default()
                };
                let summary = drivers::run(&mut desk.net, mode, limits).unwrap();
                let case = format!("{mode:?}, moving {moving}, inside {inside}");
                assert_eq!(
                    (summary.counts.launched, summary.counts.landed),
                    (1, 1),
                    "{case}"
                );
                cases.check(&case, &take(&told), &[&LAUNCHED[..], &AGAIN].concat());
            }
        }
    }
}

/// `Mine`'s tries end 10, 20 and 30 seconds past nine, each next one due
/// then: one due exactly at the run's instant launches, and one due after it
/// does not. `Other`'s try, due at 5, waits until `Mine` has gone as far as
/// it may, and is named, the instant having come and gone meanwhile.
#[test]
fn a_run_given_an_instant_tries_its_inline_firing_again_at_once_until_that_has_passed() {
    let mut cases = Cases::default();
    for mode in [Mode::Sequential, Mode::Concurrent] {
        for inside in [false, true] {
            for (until, tried) in [(9, 0), (10, 1), (19, 1), (20, 2)] {
                let mut desk = desk(Make {
                    moving: true,
                    inside,
                    ..Make::default()
                });
                desk.between("Other");
                let told = listen(&mut desk.net);
                let limits = Limits {
                    until: Some(nine() + secs(until)),
                    ..Limits::default()
                };
                let summary = drivers::run(&mut desk.net, mode, limits).unwrap();
                let case = format!("{mode:?}, inside {inside}, until {until}");
                let expected = [&LAUNCHED[..], &AGAIN].concat();
                cases.check(&case, &take(&told), &expected[..2 + 2 * tried]);
                let Some(Waiting::Clock(clock)) = &summary.waiting else {
                    panic!("{case}: {:?}", summary.waiting);
                };
                assert!(matches!(clock.what, DueKind::Try(_)), "{case}");
                assert_eq!(clock.name, "Other", "{case}");
            }
        }
    }
}

/// On a clock that stands still, `Mine`'s next try due a second after its
/// first failed: the run leaves it between its tries, and waits for it.
#[test]
fn a_run_leaves_an_inline_firing_whose_next_try_is_not_due_at_once_between_its_tries() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        for inside in [false, true] {
            let mut desk = desk(Make {
                first: 1,
                inside,
                ..Make::default()
            });
            let told = listen(&mut desk.net);
            let summary = drivers::run(&mut desk.net, mode, Limits::default()).unwrap();
            let mut told = take(&told);
            told.retain(|word| word.starts_with("Mine"));
            assert_eq!(told, LAUNCHED, "{mode:?}, inside {inside}");
            let Some(Waiting::Clock(clock)) = &summary.waiting else {
                panic!("{:?}", summary.waiting);
            };
            assert_eq!(clock.name, "Mine");
        }
    }
}

/// Input reaches a run through its program's `each_round`, whose call runs
/// `Mine` to its end within itself, before the run launches `Other`'s try,
/// which came due meanwhile.
#[test]
fn an_inline_firing_a_run_s_input_launches_goes_before_all_the_run_launches() {
    let mut cases = Cases::default();
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let mut desk = desk(Make {
            moving: true,
            booked: true,
            ..Make::default()
        });
        desk.between("Other");
        let mine = named(&desk.net, "Mine");
        desk.net.fire(mine).unwrap();
        let told = listen(&mut desk.net);
        let signal = drivers::RunSignal::new();
        let stops = signal.clone();
        let mut input = Some(Command::launch(mine, Value::None));
        let ended = Arc::clone(&told);
        drivers::run_indefinitely(&mut desk.net, mode, None, &signal, |net: &mut Net| {
            if let Some(command) = input.take() {
                net.apply(command).unwrap();
            }
            if ended.lock().unwrap().iter().any(|word| word == OTHER[1]) {
                stops.stop();
            }
        })
        .unwrap();
        cases.check(
            &format!("{mode:?}"),
            &take(&told),
            &[&LAUNCHED[..], &AGAIN, &OTHER].concat(),
        );
    }
}

/// Two inline firings of one step fail, the clock going on in each: a
/// concurrent round lands both, then tries the first until it lands, then
/// the second.
#[test]
fn a_concurrent_round_lands_what_it_launched_and_then_tries_each_inline_firing_again() {
    let hand = ManualTime::new(nine());
    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
    for name in ["One", "Two"] {
        let moves = hand.clone();
        doing(&mut b, name, 1, move |call| {
            moves.move_on(secs(1));
            call > 2
        })
        .tries(3)
        .wait_between_tries(Timing::after(secs(0)));
    }
    let mut net = b.build().unwrap();
    let told = listen(&mut net);
    let summary = drivers::run(&mut net, Mode::Concurrent, Limits::default()).unwrap();
    assert!(summary.quiesced);
    let round = [
        "One launched",
        "Two launched",
        "One failed try",
        "Two failed try",
    ];
    let words = ["try", "failed try", "try", "landed"];
    let mut expected = round.map(str::to_owned).to_vec();
    for name in ["One", "Two"] {
        expected.extend(words.map(|word| format!("{name} {word}")));
    }
    assert_eq!(take(&told), expected);
}

/// `Mill`, on a thread, takes 10 seconds and fails, its next try due then:
/// `Other`'s, due at 5, goes first.
#[test]
fn a_run_s_firing_on_a_thread_is_tried_again_in_its_turn() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let hand = ManualTime::new(nine());
        let mut b = NetBuilder::new();
        b.exposed();
        b.clock(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
        doing(&mut b, "Other", 1, |call| call > 1)
            .tries(2)
            .wait_between_tries(Timing::after(secs(5)));
        let mills = b.place::<u32>("In Mill");
        b.seed(mills, [1]);
        let calls = AtomicU32::new(0);
        b.transition(
            "Mill",
            (TakeArc::new(mills).named("x"),),
            (),
            move |_: Lent<u32>| {
                if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                    hand.move_on(secs(10));
                    return Err(std::io::Error::other("not yet"));
                }
                Ok(())
            },
        )
        .real_time_limit(secs(600))
        .tries(2)
        .wait_between_tries(Timing::after(secs(0)));
        let mut net = b.build().unwrap();
        let other = named(&net, "Other");
        net.fire(other).unwrap();
        let told = listen(&mut net);
        drivers::run(&mut net, mode, Limits::default()).unwrap();
        let tries: Vec<String> = take(&told)
            .into_iter()
            .filter(|word| word.ends_with(" try") && !word.ends_with("failed try"))
            .collect();
        assert_eq!(tries, ["Other try", "Mill try"], "{mode:?}");
    }
}
