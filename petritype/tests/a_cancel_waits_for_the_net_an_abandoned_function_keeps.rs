//! A cancel of all under way ends a firing whose function runs on, abandoned,
//! and still keeps the token it was handed: in the nets that token carries
//! nothing changes until the function has returned
//! (`rules/nets-inside-nets.md` 20). The cancel asks the cancel of each
//! firing reserved or between tries there and hands it back, and the first
//! call that lands once the function has returned ends it as cancelled
//! (`rules/firing.md` 23). It never tries again. No test sleeps or polls: the
//! clocks stand still or are moved by hand, and a function waits at a gate.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use petritype::control::Value;
use petritype::drivers::{self, Limits, Mode};
use petritype::{
    Clock, Event, FailureKind, Firing, Lent, Loan, ManualTime, Net, NetBuilder, NetError, PlaceId,
    ReadArc, ReadLoan, Reservation, Stepping, TakeArc, Timing, TokenId, TransitionId,
};

use crate::support;
use support::executors::Pool;
use support::gate::{Gate, Returns, patiently};
use support::held::{MINUTE, nine};

const CANCELLED: Option<FailureKind> = Some(FailureKind::Cancelled);

/// How `Move` holds the van: its function on a thread, or a task that blocks
/// at the gate in one step, so that a stop finds its code still running.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Moves {
    ThreadTakes,
    ThreadReads,
    AsyncTakes,
}

const MOVES: [Moves; 3] = [Moves::ThreadTakes, Moves::ThreadReads, Moves::AsyncTakes];

/// How `Charge` waits.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Waits {
    BetweenTries,
    Reserved,
}

const WAITS: [Waits; 2] = [Waits::BetweenTries, Waits::Reserved];

/// Which net `Charge` is in: the van's, `Depot`; `Yard`, a subnet of it; or
/// the net of a token that `Tow`, reserved in `Depot`, has taken.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Where {
    Depot,
    Subnet,
    TakenByTow,
}

const WHERE: [Where; 3] = [Where::Depot, Where::Subnet, Where::TakenByTow];

/// `Charge`, inline, which always declines, waits for its launch or has
/// three tries a minute apart.
fn charging(b: &mut NetBuilder, waits: Waits, tried: &Arc<AtomicU32>) {
    let orders = b.place::<u32>("Orders");
    b.seed(orders, [7]);
    let tried = Arc::clone(tried);
    let mut charge = b.transition(
        "Charge",
        (TakeArc::new(orders).named("order"),),
        (),
        move |_: Lent<u32>| {
            tried.fetch_add(1, Ordering::SeqCst);
            Err::<(), _>(std::io::Error::other("declined"))
        },
    );
    charge.inline();
    match waits {
        Waits::Reserved => charge.waits_for_launch(),
        Waits::BetweenTries => charge.tries(3).wait_between_tries(Timing::after(MINUTE)),
    };
}

/// `Ring`, inline, which has one bell to take.
fn ringing(b: &mut NetBuilder) {
    let bells = b.place::<u32>("Bells");
    b.seed(bells, [1]);
    b.transition(
        "Ring",
        (TakeArc::new(bells).named("x"),),
        (),
        |_: Lent<u32>| {},
    )
    .inline();
}

fn exposed() -> NetBuilder {
    let mut b = NetBuilder::new();
    b.exposed();
    b
}

/// A place of nets, passive, holding `nets`.
fn nets(b: &mut NetBuilder, name: &str, nets: Vec<Net>) -> petritype::PlaceRef<Net> {
    let place = b.place_nested::<Net>(name);
    b.stepping(place, Stepping::Passive);
    b.seed(place, nets);
    place
}

fn named(net: &Net, name: &str) -> TransitionId {
    net.transition_named(name).unwrap()
}

fn fire(net: &mut Net, name: &str) -> Firing {
    let transition = named(net, name);
    net.fire(transition).unwrap().expect("named")
}

fn name_of(net: &Net, transition: TransitionId) -> String {
    let mut all = net.transitions();
    let (_, info) = all.find(|(id, _)| *id == transition).unwrap();
    info.name.to_owned()
}

/// The one token of `place`, at rest there or taken.
fn token(net: &Net, place: &str) -> (PlaceId, TokenId) {
    let id = net.place_named(place).unwrap();
    let token = net.tokens(id).next().map(|(token, _)| token);
    let taken = || {
        let held = net.firings_reserved().into_iter().flat_map(|it| it.tokens);
        held.filter(|input| input.place == id)
            .map(|it| it.id)
            .next()
    };
    (id, token.or_else(taken).expect("one token"))
}

/// `act` on the one net at rest in `place`.
fn within<R>(net: &mut Net, place: &str, act: impl FnOnce(&mut Net) -> R) -> R {
    let (place, token) = token(net, place);
    net.nested_scope(place, token, |nets| act(&mut *nets[0].1))
        .unwrap()
}

/// How `firing` failed, `None` while it is under way.
fn how(firing: &Firing) -> Option<FailureKind> {
    let outcome = firing.outcome()?;
    Some(outcome.failure().expect("failed").kind)
}

/// `event`, out of the nets it is told through.
fn innermost(event: &Event) -> &Event {
    match event {
        Event::Nested { event, .. } | Event::Subnet { event, .. } => innermost(event),
        event => event,
    }
}

/// `City`, on a clock that stands at nine, holds the van, whose net is
/// `Depot`. `Charge` waits in it or further in.
struct City {
    net: Net,
    waits: Waits,
    place: Where,
    gate: Gate,
    returns: Returns,
    tried: Arc<AtomicU32>,
    /// The transition and the kind of each failure told.
    failures: Arc<Mutex<Vec<(String, FailureKind)>>>,
    /// How many later tries were told launched.
    tries: Arc<AtomicU32>,
    _pool: Pool,
}

impl City {
    fn new(moves: Moves, waits: Waits, place: Where) -> City {
        let (gate, tried) = (Gate::new(), Arc::default());
        let mut depot = exposed();
        let mut inner = exposed();
        match place {
            Where::Depot => charging(&mut depot, waits, &tried),
            Where::Subnet => {
                charging(&mut inner, waits, &tried);
                depot.subnet_place("Yard", inner.build().unwrap());
            }
            Where::TakenByTow => {
                charging(&mut inner, waits, &tried);
                let cars = nets(&mut depot, "Cars", vec![inner.build().unwrap()]);
                depot
                    .transition(
                        "Tow",
                        (TakeArc::new(cars).named("car"),),
                        (cars.named("out").passing_on("car"),),
                        |car: Lent<Net>| (car.pass_on(),),
                    )
                    .inline()
                    .waits_for_launch();
            }
        }
        ringing(&mut depot);

        let mut b = exposed();
        b.clock(Clock::simulated(nine()));
        let vans = nets(&mut b, "Vans", vec![depot.build().unwrap()]);
        let out = vans.named("out").passing_on("van");
        let held = gate.clone();
        match moves {
            Moves::ThreadTakes => {
                let take = (TakeArc::new(vans).named("van"),);
                b.transition("Move", take, (out,), move |van: Lent<Net>| {
                    held.pass();
                    (van.pass_on(),)
                });
            }
            Moves::ThreadReads => {
                let read = (ReadArc::new(vans).named("van"),);
                b.transition("Move", read, (), move |_: &Net| held.pass());
            }
            Moves::AsyncTakes => {
                let take = (TakeArc::new(vans).named("van"),);
                b.transition_async("Move", take, (out,), move |van: Loan<Net>| {
                    let held = held.clone();
                    async move {
                        held.pass();
                        (van.pass_on(),)
                    }
                });
            }
        }
        ringing(&mut b);
        let mut net = b.build().unwrap();
        let pool = Pool::new(1);
        net.set_spawner(pool.spawner()).unwrap();
        let returns = Returns::of(&mut net);
        let failures: Arc<Mutex<Vec<_>>> = Arc::default();
        let tries: Arc<AtomicU32> = Arc::default();
        let (told, launched) = (Arc::clone(&failures), Arc::clone(&tries));
        net.observe(move |event, _, net| match innermost(event) {
            Event::Failed {
                transition, kind, ..
            } => told
                .lock()
                .unwrap()
                .push((name_of(net, *transition), *kind)),
            Event::TryLaunched { .. } => {
                launched.fetch_add(1, Ordering::SeqCst);
            }
            _ => {}
        });
        City {
            net,
            waits,
            place,
            gate,
            returns,
            tried,
            failures,
            tries,
            _pool: pool,
        }
    }

    /// `Move` in flight, its function at the gate, `Tow` reserved where there
    /// is one, and `Charge` waiting.
    fn begun(&mut self) -> (Firing, Vec<Firing>) {
        let (waits, place) = (self.waits, self.place);
        let asked = within(&mut self.net, "Vans", |depot| {
            let charge = |net: &mut Net| fire(net, "Charge");
            match place {
                Where::Depot => vec![charge(depot)],
                Where::Subnet => {
                    let yard = depot.place_named("Yard").unwrap();
                    vec![depot.subnet_scope(yard, charge).unwrap()]
                }
                Where::TakenByTow => {
                    let charging = within(depot, "Cars", charge);
                    vec![fire(depot, "Tow"), charging]
                }
            }
        });
        let charge = asked.last().unwrap();
        assert!(match waits {
            Waits::Reserved => charge.is_reserved(),
            Waits::BetweenTries => charge.is_between_tries(),
        });
        let moving = fire(&mut self.net, "Move");
        self.gate.arrivals(1);
        (moving, asked)
    }

    /// `Move`'s abandoned function returns; no call on the net has looked.
    fn returned(&self) {
        self.gate.open();
        self.returns.next();
    }

    /// The names of what failed as told, in order; each was cancelled.
    fn cancelled(&self) -> Vec<String> {
        let told = self.failures.lock().unwrap();
        assert!(told.iter().all(|(_, kind)| Some(*kind) == CANCELLED));
        told.iter().map(|(name, _)| name.clone()).collect()
    }

    fn depot(&self) -> &Net {
        let (vans, van) = token(&self.net, "Vans");
        self.net.nested(vans, van).unwrap()[0].1
    }

    /// The net `Charge` is in.
    fn at(&self) -> &Net {
        let depot = self.depot();
        match self.place {
            Where::Depot => depot,
            Where::Subnet => depot.subnet(depot.place_named("Yard").unwrap()).unwrap(),
            Where::TakenByTow => {
                let (cars, car) = token(depot, "Cars");
                match depot.taken_token(cars, car) {
                    Some(taken) => taken.nested().unwrap()[0].1,
                    None => depot.nested(cars, car).unwrap()[0].1,
                }
            }
        }
    }

    fn orders(&self) -> usize {
        self.at().count(self.at().place_named("Orders").unwrap())
    }
}

/// What a cancel says it handed back: each firing's id and how it ended.
fn handed(firings: &[Firing]) -> Vec<(u64, Option<FailureKind>)> {
    firings
        .iter()
        .map(|each| (each.id().get(), how(each)))
        .collect()
}

#[test]
fn a_firing_in_a_kept_net_ends_once_the_function_has_returned() {
    for moves in MOVES {
        for waits in WAITS {
            for place in WHERE {
                let case = format!("{moves:?}, {waits:?}, {place:?}");
                let mut city = City::new(moves, waits, place);
                let (moving, asked) = city.begun();
                let tried = city.tried.load(Ordering::SeqCst);
                let mut expected = vec![moving.clone()];
                expected.extend(asked.iter().cloned());
                assert_eq!(city.net.cancel_in_flight(), expected, "{case}");
                // As the cancel leaves it, and as calls and the clock go on.
                for _look in 0..3 {
                    assert_eq!(how(&moving), CANCELLED, "{case}");
                    assert!(asked.iter().all(|each| how(each).is_none()), "{case}");
                    assert_eq!(city.cancelled(), ["Move"], "{case}");
                    assert_eq!(city.orders(), 0, "{case}");
                    let holders = city.net.net_held_by(city.at().id());
                    let move_ = named(&city.net, "Move");
                    assert!(holders.iter().any(|it| it.transition == move_), "{case}");
                    if waits == Waits::BetweenTries {
                        city.net.advance_to(nine() + MINUTE).unwrap();
                    }
                    assert_eq!(city.net.catch_up_deep().unwrap(), [], "{case}");
                }
                city.returned();
                assert!(asked.iter().all(|each| how(each).is_none()), "{case}");
                let ended = city.net.catch_up_deep().unwrap();
                assert_eq!(ended, asked, "{case}");
                assert!(asked.iter().all(|each| how(each) == CANCELLED), "{case}");
                assert_eq!(city.orders(), 1, "{case}: its token is back");
                let words = asked.last().unwrap().outcome().unwrap().failure().unwrap();
                assert_eq!(
                    words.error.to_string(),
                    "the firing was cancelled before it landed",
                    "{case}"
                );
                let names: &[&str] = match place {
                    Where::TakenByTow => &["Move", "Tow", "Charge"],
                    _ => &["Move", "Charge"],
                };
                assert_eq!(city.cancelled(), names, "{case}");
                city.net.catch_up_deep().unwrap();
                assert_eq!(city.tried.load(Ordering::SeqCst), tried, "{case}");
                assert_eq!(city.tries.load(Ordering::SeqCst), 0, "{case}");
            }
        }
    }
}

/// An async function that the stop finds between steps is dropped at once,
/// and its task done: the one call ends both.
#[test]
fn an_async_function_stopped_at_once_keeps_no_net() {
    for waits in WAITS {
        let mut b = exposed();
        b.clock(Clock::simulated(nine()));
        let mut depot = exposed();
        charging(&mut depot, waits, &Arc::default());
        let vans = nets(&mut b, "Vans", vec![depot.build().unwrap()]);
        let signal = support::executors::Signal::new();
        let waited = signal.clone();
        b.transition_async(
            "Move",
            (TakeArc::new(vans).named("van"),),
            (vans.named("out").passing_on("van"),),
            move |van: Loan<Net>| {
                let waited = waited.clone();
                async move {
                    waited.wait().await;
                    (van.pass_on(),)
                }
            },
        );
        let mut net = b.build().unwrap();
        let hand = support::executors::ByHand::new();
        net.set_spawner(hand.spawner()).unwrap();
        let charge = within(&mut net, "Vans", |depot| fire(depot, "Charge"));
        let moving = fire(&mut net, "Move");
        hand.run_until_stalled();
        assert_eq!(signal.arrived(), 1);
        let ended = net.cancel_in_flight();
        assert_eq!(ended, [moving, charge], "{waits:?}");
        assert!(ended.iter().all(|each| how(each) == CANCELLED), "{waits:?}");
    }
}

/// Each call that lands, on the net around; one on `Depot` is refused until
/// a call has told the return.
const LANDS: [&str; 8] = [
    "a catch-up",
    "a cancel",
    "a cancel of one",
    "a fire",
    "a step",
    "a wait",
    "a sequential run",
    "a concurrent run",
];

/// `call` on `net`, and what a cancel of all hands back.
fn lands(net: &mut Net, call: &'static str) -> Vec<Firing> {
    match call {
        "a catch-up" => drop(net.catch_up().unwrap()),
        "a cancel" => return net.cancel_in_flight(),
        "a cancel of one" => {
            let move_ = named(net, "Move");
            net.cancel(Reservation::Oldest(move_)).unwrap_err();
        }
        "a fire" => drop(net.fire(None).unwrap()),
        "a step" => drop(net.step().unwrap()),
        "a wait" => drop(net.wait(&[]).unwrap()),
        _ => {
            let mode = match call {
                "a sequential run" => Mode::Sequential,
                _ => Mode::Concurrent,
            };
            patiently(call, net, move |net| {
                drivers::run(net, mode, Limits::default()).unwrap();
            });
        }
    }
    Vec::new()
}

/// The one call ends `Tow` and then `Charge`, in the net whose token `Tow`
/// had.
#[test]
fn the_first_call_that_lands_once_the_function_has_returned_ends_it() {
    for call in LANDS {
        for waits in WAITS {
            for place in [Where::Depot, Where::TakenByTow] {
                let case = format!("{call}, {waits:?}, {place:?}");
                let mut city = City::new(Moves::ThreadReads, waits, place);
                let (_, asked) = city.begun();
                city.net.cancel_in_flight();
                let move_ = named(&city.net, "Move");
                city.net.switch_off(move_).unwrap();
                city.returned();
                let (vans, van) = token(&city.net, "Vans");
                let refused = city
                    .net
                    .nested_scope(vans, van, |nets| nets[0].1.cancel_in_flight());
                assert!(matches!(refused, Err(NetError::BeingRead { .. })), "{case}");
                let handed = lands(&mut city.net, call);
                assert!(asked.iter().all(|each| how(each) == CANCELLED), "{case}");
                if call == "a cancel" {
                    assert_eq!(handed, asked, "{case}");
                }
                assert_eq!(city.cancelled().len(), 1 + asked.len(), "{case}");
            }
        }
    }
}

/// `Hold` is reserved in each of four nets, and in three has the token that
/// carries the next.
#[test]
fn one_call_ends_each_in_turn_that_had_the_token_of_the_next_net() {
    fn nest(depth: u32) -> Net {
        let mut b = exposed();
        if depth == 0 {
            let within = b.place::<u32>("In");
            b.seed(within, [1]);
            b.transition(
                "Hold",
                (TakeArc::new(within).named("x"),),
                (),
                |_: Lent<u32>| {},
            )
            .inline()
            .waits_for_launch();
        } else {
            let within = nets(&mut b, "In", vec![nest(depth - 1)]);
            let take = TakeArc::new(within).cancels_reserved().named("x");
            b.transition("Hold", (take,), (), |_: Lent<Net>| {})
                .inline()
                .waits_for_launch();
        }
        b.build().unwrap()
    }
    /// `Hold` reserved in each, the innermost first; the outermost first.
    fn hold(net: &mut Net, depth: u32) -> Vec<Firing> {
        let inner = match depth {
            0 => Vec::new(),
            _ => within(net, "In", |inner| hold(inner, depth - 1)),
        };
        let mut holds = vec![fire(net, "Hold")];
        holds.extend(inner);
        holds
    }
    for call in LANDS {
        let gate = Gate::new();
        let mut b = exposed();
        let vans = nets(&mut b, "Vans", vec![nest(3)]);
        let held = gate.clone();
        let read = (ReadArc::new(vans).named("van"),);
        b.transition("Move", read, (), move |_: &Net| held.pass());
        ringing(&mut b);
        let mut net = b.build().unwrap();
        let returns = Returns::of(&mut net);
        let holds = within(&mut net, "Vans", |first| hold(first, 3));
        let moving = fire(&mut net, "Move");
        gate.arrivals(1);
        let asked = net.cancel_in_flight();
        assert_eq!(asked[0], moving, "{call}");
        assert_eq!(asked[1..], holds, "{call}");
        assert!(holds.iter().all(|each| how(each).is_none()), "{call}");
        for name in ["Move", "Ring"] {
            // So that nothing but these ends gives a run a round more.
            let transition = named(&net, name);
            if name == "Move" || call.ends_with("run") {
                net.switch_off(transition).unwrap();
            }
        }
        gate.open();
        returns.next();
        lands(&mut net, call);
        assert!(holds.iter().all(|each| how(each) == CANCELLED), "{call}");
    }
}

#[test]
fn each_cancel_that_asks_hands_back_what_none_has_ended() {
    for waits in WAITS {
        let mut city = City::new(Moves::ThreadTakes, waits, Where::Depot);
        city.begun();
        let id = 1;
        let ended = city.net.cancel_in_flight();
        assert_eq!(handed(&ended), [(1, CANCELLED), (id, None)], "{waits:?}");
        assert_eq!(handed(&city.net.cancel_in_flight()), [(id, None)]);
        city.returned();
        assert_eq!(handed(&city.net.cancel_in_flight()), [(id, CANCELLED)]);
        assert_eq!(city.net.cancel_in_flight(), []);
    }
}

/// `Late` and `Soon`, which decline once and wait nine minutes, with
/// deadlines a minute and two on.
fn waiting_depot() -> Net {
    let mut b = exposed();
    for (name, minutes) in [("Late", 1), ("Soon", 2)] {
        let place = b.place::<u32>(&format!("{name} in"));
        b.seed(place, [1]);
        let take = (TakeArc::new(place).named("x"),);
        b.transition(name, take, (), |_: Lent<u32>| {
            Err::<(), _>(std::io::Error::other("declined"))
        })
        .inline()
        .tries(2)
        .wait_between_tries(Timing::after(9 * MINUTE))
        .net_time_deadline(Timing::after(minutes * MINUTE));
    }
    b.build().unwrap()
}

/// The cancel asks no cancel of `Late`, which had failed, and does not hand
/// it back; `Soon`, asked, is cancelled though its deadline passes while the
/// function runs.
#[test]
fn a_firing_past_its_deadline_as_the_cancel_asks_fails_by_it() {
    let gate = Gate::new();
    let mut b = exposed();
    let hand = ManualTime::new(nine());
    b.clock(Clock::real().source(hand.clone()));
    let vans = nets(&mut b, "Vans", vec![waiting_depot()]);
    let held = gate.clone();
    let read = (ReadArc::new(vans).named("van"),);
    b.transition("Move", read, (), move |_: &Net| held.pass());
    let mut net = b.build().unwrap();
    let returns = Returns::of(&mut net);
    let (late, soon) = within(&mut net, "Vans", |depot| {
        (fire(depot, "Late"), fire(depot, "Soon"))
    });
    let moving = fire(&mut net, "Move");
    gate.arrivals(1);
    hand.move_on(MINUTE);
    for _again in 0..2 {
        let asked = net.cancel_in_flight();
        assert!(asked.contains(&soon) && !asked.contains(&late), "{asked:?}");
    }
    assert_eq!(how(&moving), CANCELLED);
    assert_eq!((how(&late), how(&soon)), (None, None));
    hand.move_on(MINUTE);
    assert_eq!(net.cancel_in_flight(), std::slice::from_ref(&soon));
    gate.open();
    returns.next();
    net.catch_up().unwrap();
    assert_eq!(
        (how(&late), how(&soon)),
        (Some(FailureKind::DeadlinePassed), CANCELLED)
    );
    let words = late.outcome().unwrap().failure().unwrap().error_text();
    assert!(
        words.contains("the function of firing 1 of transition \"Move\""),
        "it names what held its net: {words}"
    );
}

/// The kept net lists what waits there and says whose function keeps it. It
/// waits for none of it: nothing there launches again.
#[test]
fn the_kept_net_says_what_waits_there_and_what_keeps_it() {
    for waits in WAITS {
        let mut city = City::new(Moves::ThreadTakes, waits, Where::Depot);
        within(&mut city.net, "Vans", |depot| {
            let ring = named(depot, "Ring");
            depot.switch_off(ring).unwrap();
        });
        let (moving, asked) = city.begun();
        city.net.cancel_in_flight();
        let holders = city.net.net_held_by(city.depot().id());
        assert_eq!(holders.len(), 1, "{waits:?}");
        assert_eq!(holders[0].firing, moving.id());
        let charge = asked[0].id();
        match waits {
            Waits::Reserved => {
                assert_eq!(city.depot().waiting(), None);
                assert_eq!(city.depot().firings_reserved()[0].firing, charge);
            }
            Waits::BetweenTries => {
                // It launches no next try, which is so due nowhere.
                assert_eq!(city.depot().next_due(), None);
                assert_eq!(city.depot().firings_between_tries()[0].firing, charge);
            }
        }
    }
}

/// A loan `Lend`'s function gave away keeps the van in use, and `City`
/// launches meanwhile: `Look` reads the van between its two tries. The
/// catch-up whose due try ends `Look` ends `Charge` in the same call.
#[test]
fn let_go_within_a_call_by_a_due_try_it_ends_in_that_call() {
    for waits in WAITS {
        let kept: Arc<Mutex<Option<ReadLoan<Net>>>> = Arc::default();
        let tried = Arc::default();
        let mut depot = exposed();
        charging(&mut depot, waits, &tried);
        let mut b = exposed();
        b.clock(Clock::simulated(nine()));
        let vans = nets(&mut b, "Vans", vec![depot.build().unwrap()]);
        let keeps = Arc::clone(&kept);
        let once = b.place::<u32>("Once");
        b.seed(once, [1]);
        b.transition_async(
            "Lend",
            (
                ReadArc::new(vans).named("van"),
                TakeArc::new(once).named("once"),
            ),
            (),
            move |van: ReadLoan<Net>, _: Loan<u32>| {
                *keeps.lock().unwrap() = Some(van);
                async { Err::<(), _>(std::io::Error::other("kept")) }
            },
        );
        let looks = AtomicU32::new(0);
        b.transition(
            "Look",
            (ReadArc::new(vans).named("van"),),
            (),
            move |_: &Net| match looks.fetch_add(1, Ordering::SeqCst) {
                0 => Err(std::io::Error::other("not yet")),
                _ => Ok(()),
            },
        )
        .inline()
        .tries(2)
        .wait_between_tries(Timing::after(MINUTE));
        let mut net = b.build().unwrap();
        let charge = within(&mut net, "Vans", |depot| fire(depot, "Charge"));
        let hand = support::executors::ByHand::new();
        net.set_spawner(hand.spawner()).unwrap();
        let lending = fire(&mut net, "Lend");
        hand.run_until_stalled();
        net.catch_up().unwrap();
        assert_eq!(how(&lending), Some(FailureKind::TransitionFunction));
        assert_eq!(handed(&net.cancel_in_flight()), [(1, None)], "{waits:?}");
        let looking = fire(&mut net, "Look");
        assert!(looking.is_between_tries());
        drop(kept.lock().unwrap().take());
        net.catch_up().unwrap();
        assert_eq!(how(&charge), None, "{waits:?}: held by Look");
        net.advance_to(nine() + MINUTE).unwrap();
        net.catch_up().unwrap();
        assert!(looking.outcome().is_some());
        assert_eq!(how(&charge), CANCELLED, "{waits:?}");
    }
}

/// A launch that names it once the function has returned lands first, and so
/// ends it.
#[test]
fn a_reservation_whose_cancel_was_asked_is_never_launched() {
    for by_id in [true, false] {
        let mut city = City::new(Moves::ThreadReads, Waits::Reserved, Where::Depot);
        let (_, asked) = city.begun();
        city.net.cancel_in_flight();
        city.returned();
        city.net.catch_up().unwrap();
        let refused = within(&mut city.net, "Vans", |depot| {
            let named: Reservation = match by_id {
                true => asked[0].id().into(),
                false => named(depot, "Charge").into(),
            };
            depot.launch(named, Value::None).unwrap_err()
        });
        assert!(matches!(refused, NetError::NotReserved(_)), "{refused}");
        assert_eq!(city.tried.load(Ordering::SeqCst), 0);
    }
}

/// What a runner calls as it replaces the net tells each to the observers of
/// the net it is in and of the nets around, once, and sets its outcome, under
/// the running function; the kept net itself does not change.
#[test]
fn a_net_about_to_be_replaced_ends_what_the_cancel_left() {
    for waits in WAITS {
        for place in WHERE {
            let case = format!("{waits:?}, {place:?}");
            let mut city = City::new(Moves::ThreadReads, waits, place);
            let heard: Arc<Mutex<Vec<String>>> = Arc::default();
            let hears = Arc::clone(&heard);
            within(&mut city.net, "Vans", |depot| {
                depot.observe(move |event, _, net| {
                    if let Event::Failed { transition, .. } = innermost(event) {
                        hears.lock().unwrap().push(name_of(net, *transition));
                    }
                });
            });
            let (_, asked) = city.begun();
            city.net.cancel_in_flight();
            city.net.end_left();
            assert!(asked.iter().all(|each| how(each) == CANCELLED), "{case}");
            let told = city.cancelled();
            assert_eq!(told.len(), 1 + asked.len(), "{case}: {told:?}");
            assert_eq!(*heard.lock().unwrap(), told[1..], "{case}");
            assert_eq!(city.orders(), 0, "{case}: its function reads it still");
        }
    }
}

/// The calls that land look for a firing a cancel left only while one waits
/// in their tree: its net leaves the tree by no program's call while it
/// waits, once the function has returned too, and enters no other.
#[test]
fn a_net_in_which_a_cancel_left_a_firing_stays_in_its_tree() {
    for (place, moves) in WHERE
        .into_iter()
        .flat_map(|place| MOVES.map(|moves| (place, moves)))
    {
        let case = format!("{place:?}, {moves:?}");
        let mut city = City::new(moves, Waits::Reserved, place);
        city.begun();
        city.net.cancel_in_flight();
        city.returned();
        let (vans, van) = token(&city.net, "Vans");
        let refused = city.net.remove(vans, van);
        assert!(
            matches!(
                refused,
                Err(NetError::CarrierBusy { .. } | NetError::BeingRead { .. })
            ),
            "{case}: {refused:?}"
        );
        let mut sea = exposed();
        let cities = nets(&mut sea, "Cities", Vec::new());
        let mut sea = sea.build().unwrap();
        let refused = sea.try_put(cities, std::mem::replace(&mut city.net, waiting_depot()));
        assert!(refused.is_err(), "{case}: {refused:?}");
    }
}

/// Once the calls look, a firing no cancel asked waits on: one reserved in
/// the same net after the first has ended.
#[test]
fn a_firing_reserved_after_one_a_cancel_left_has_ended_waits_on() {
    let mut city = City::new(Moves::ThreadReads, Waits::Reserved, Where::Depot);
    let (_, asked) = city.begun();
    city.net.cancel_in_flight();
    city.returned();
    city.net.catch_up_deep().unwrap();
    assert_eq!(how(&asked[0]), CANCELLED);
    let again = within(&mut city.net, "Vans", |depot| fire(depot, "Charge"));
    for _ in 0..2 {
        city.net.catch_up_deep().unwrap();
        assert!(again.is_reserved(), "{again:?}");
    }
    let ended = city.net.cancel_in_flight();
    assert_eq!(handed(&ended), handed(std::slice::from_ref(&again)));
    assert_eq!(how(&again), CANCELLED);
}

/// A catch-up and a cancel of everything are refused in a net that an abandoned
/// function keeps as a fire there is, though nothing else is under way in the tree:
/// the net is lent to no call (`rules/nets-inside-nets.md` 20).
#[test]
fn a_catch_up_and_a_cancel_of_a_kept_net_are_refused_as_a_fire_is() {
    let gate = support::gate::Gate::new();
    let mut depot = exposed();
    ringing(&mut depot);
    let mut b = exposed();
    let vans = nets(&mut b, "Vans", vec![depot.build().unwrap()]);
    let waits = gate.clone();
    b.transition(
        "Move",
        (ReadArc::new(vans).named("van"),),
        (),
        move |_: &Net| waits.pass(),
    );
    let mut net = b.build().unwrap();
    let moving = fire(&mut net, "Move");
    gate.arrivals(1);
    assert_eq!(net.cancel_in_flight(), [moving]);
    let (vans, van) = token(&net, "Vans");
    let mut refused = |act: fn(&mut Net)| {
        let refused = net.nested_scope(vans, van, |nets| act(nets[0].1));
        let refused = refused.expect_err("an abandoned function keeps the net");
        assert!(
            matches!(
                &refused,
                NetError::BeingRead {
                    abandoned: Some(_),
                    loan: false,
                    ..
                }
            ),
            "{refused:?}"
        );
        refused.to_string()
    };
    let fired = refused(|depot| drop(depot.fire(None)));
    assert_eq!(refused(|depot| drop(depot.catch_up())), fired);
    assert_eq!(refused(|depot| drop(depot.cancel_in_flight())), fired);
    gate.open();
}
