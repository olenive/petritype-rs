//! The firing benchmark: what one firing of a small, ordinary net costs.
//!
//! The net and the cases are described in `dev-docs/BENCHMARK.md`, which
//! the Python library's benchmark follows too, so that the two can be set
//! side by side. Every case takes the net from `N` tokens to quiescence and,
//! before its time counts, checks that it fired `4N` times and ended in the
//! marking the document states.
//!
//! The small-net cases (`small-...`) time what a program that runs many
//! small nets pays: runs of the echo net, each from as many tokens as it
//! fires, 1 and 5, each checked as it ends. From the two sizes the report
//! works out what a run costs and what a firing costs.
//!
//! The carrying cases (`fire-...`, `run-...`) time a firing of the echo net
//! while a place beside it holds nets, in each of which firings are
//! reserved, so that what a call costs to look through the nets inside shows.
//!
//! The under-way cases (`under-way-...`) time one firing that takes one from
//! a place and puts one back, while N other firings, N 10 and 1,000, are
//! reserved there: what a place where many firings are under way costs shows.
//! The firings reserved take one each or, in `under-way-reads`, read one; the
//! firing timed is an inline one or, in `under-way-no-function`, one of a
//! transition with no transition function; in `under-way-named` its binding
//! function gives its amounts besides.
//!
//! The batch cases time one batch firing that does its transition N times:
//! `batch-amount` of an amount alone, N 10 and 1,000,000, which should cost the
//! same, and `batch-tokens` of tokens alone, N 10 and 200.
//!
//! The step cases (`step-...`) time one step that launches and lands one inline
//! firing: of nets with no place of nets, 3 transitions or 3 000, and of nets that
//! carry others, all at rest, one busy and held still, and one busy four deep and
//! held still: what holding nets still costs a net (`nets-inside-nets.md` 21), and
//! that it costs one without such a place nothing. The Python library measures the
//! same five nets by `just bench-holds`.
//!
//! `just bench` runs it in release mode and prints a table of nanoseconds
//! per firing; `just bench --json PATH` also writes the figures as JSON, a
//! relative path read from where `just` was started.
//! `--case NAME` runs one case, `--tokens N` one number of tokens of the
//! benchmark net, `--runs R` sets the runs of a small net in each sample
//! and `--repeats R` how many samples are timed: for a profile, the main
//! case alone, repeated for long enough to sample.

use std::fmt::Write as _;
use std::hint::black_box;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use petritype::drivers::{self, Limits, Mode, RunSummary};
use petritype::{
    AmountArc, BindingFunction, Event, FiringTask, Guard, Lent, Loan, Net, NetBuilder, NetError,
    PlaceRef, ReadArc, Spawner, Stepping, TakeArc, TransitionBuilder, TransitionId,
};

/// The one token of `Settings`, which `Scale` reads.
const FACTOR: u64 = 3;
/// Firings per token of `Source`: `Shift`, `Scale` and `Sort` once each,
/// `Pair` and `Halve` once for every two.
const FIRINGS_PER_TOKEN: u64 = 4;
/// The numbers of tokens measured unless `--tokens` names one.
const TOKENS: [u64; 2] = [1_000, 10_000];
/// The times of each firing of the batch case of an amount.
const TIMES: [u64; 2] = [10, 1_000_000];
/// The times of each firing of the batch case of tokens.
const TIMES_OF_TOKENS: [u64; 2] = [10, 200];
/// Runs made and not timed before the timed ones, for each case and number.
const WARM_UP: usize = 3;
/// Samples timed for each case and number unless `--repeats` says
/// otherwise.
const REPEATS: usize = 11;
/// The tokens, and so the firings, of each run of a small-net case: two
/// sizes, from which what a run costs and what a firing costs are worked
/// out.
const SMALL_TOKENS: [u64; 2] = [1, 5];
/// The runs of a small net in each sample unless `--runs` says otherwise.
const RUNS: usize = 200;
/// The tokens, and so the firings, of each run of a carrying case.
const CARRYING_TOKENS: [u64; 1] = [1_000];
/// The firings reserved at the place of the under-way cases.
const UNDER_WAY: [u64; 2] = [10, 1_000];
/// The firings timed in each run of an under-way case or a batch case.
const CALLS: u64 = 30;

/// The tokens a step case's firing takes.
const ONE_TOKEN: [u64; 1] = [1];
/// The steps timed in each run of a step case.
const STEPS: u64 = 300;
/// The transitions of `step-large`.
const MANY: usize = 3_000;
/// The nets `step-at-rest` and `step-held` carry.
const CARS: usize = 100;
/// How deep what is busy in `step-deep` is.
const DEPTH: usize = 4;

// The transition functions, which the net and the plain loop share.

fn shift(number: u64) -> u64 {
    number + 1
}

fn scale(number: u64, factor: u64) -> u64 {
    number * factor
}

/// Even numbers along the first output, odd ones along the second.
fn sort(number: u64) -> (Option<u64>, Option<u64>) {
    if number.is_multiple_of(2) {
        (Some(number), None)
    } else {
        (None, Some(number))
    }
}

fn pair(even: u64, odd: u64) -> u64 {
    even + odd
}

/// `Halve`'s guard: the sum of an even and an odd number is odd, so it
/// holds for every token this net makes, and is asked at every firing.
fn odd_total(total: u64) -> bool {
    !total.is_multiple_of(2)
}

fn halve(total: u64) -> u64 {
    (total - 1) / 2
}

/// The echo net's transition function: the number it takes, given back as
/// a list.
fn echo(value: u64) -> Vec<u64> {
    vec![value]
}

/// The ways the benchmark drives the net, the plain loop beside them, and
/// the small-net cases, which run the echo net.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Case {
    /// The main figure.
    Run,
    Step,
    Fire,
    Concurrent,
    Observed,
    Recorded,
    Threads,
    Plain,
    SmallInline,
    SmallThread,
    SmallAsync,
    SmallObserved,
    /// Named fires of the echo net beside the nets it carries.
    CarryingFire(Carried),
    /// Runs of it.
    CarryingRun(Carried),
    /// Named fires at a place of tokens where firings are reserved.
    UnderWayTokens,
    /// The same at a quantitative place.
    UnderWayAmount,
    /// The same, the firing timed having no transition function.
    UnderWayNoFunction,
    /// The same, where each firing reserved reads there.
    UnderWayReads,
    /// The same, of amounts a binding function gives and no transition function.
    UnderWayNamed,
    /// A batch firing of an amount alone.
    BatchAmount,
    /// A batch firing of tokens alone.
    BatchTokens,
    /// Steps of a net, one firing each.
    OneStep(Stepped),
}

/// The net of a step case.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stepped {
    /// Three transitions, no place of nets.
    Small,
    /// The same with 3 000.
    Large,
    /// A hundred carried nets, nothing in flight in them.
    AtRest,
    /// The same, one of them busy, and a transition that waits for it.
    Held,
    /// The same with one carried net, busy four deep.
    Deep,
}

/// The nets a carrying case's net carries, and the firings reserved in each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Carried {
    OneBy100,
    TenBy100,
    HundredBy10,
}

impl Carried {
    /// How many nets, and how many firings are reserved in each.
    fn counts(self) -> (usize, usize) {
        match self {
            Carried::OneBy100 => (1, 100),
            Carried::TenBy100 => (10, 100),
            Carried::HundredBy10 => (100, 10),
        }
    }
}

impl Case {
    const ALL: [Case; 30] = [
        Case::Run,
        Case::Step,
        Case::Fire,
        Case::Concurrent,
        Case::Observed,
        Case::Recorded,
        Case::Threads,
        Case::Plain,
        Case::SmallInline,
        Case::SmallThread,
        Case::SmallAsync,
        Case::SmallObserved,
        Case::CarryingFire(Carried::OneBy100),
        Case::CarryingFire(Carried::TenBy100),
        Case::CarryingFire(Carried::HundredBy10),
        Case::CarryingRun(Carried::OneBy100),
        Case::CarryingRun(Carried::TenBy100),
        Case::CarryingRun(Carried::HundredBy10),
        Case::UnderWayTokens,
        Case::UnderWayAmount,
        Case::UnderWayNoFunction,
        Case::UnderWayReads,
        Case::UnderWayNamed,
        Case::BatchAmount,
        Case::BatchTokens,
        Case::OneStep(Stepped::Small),
        Case::OneStep(Stepped::Large),
        Case::OneStep(Stepped::AtRest),
        Case::OneStep(Stepped::Held),
        Case::OneStep(Stepped::Deep),
    ];

    fn name(self) -> &'static str {
        match self {
            Case::Run => "run",
            Case::Step => "step",
            Case::Fire => "fire",
            Case::Concurrent => "concurrent",
            Case::Observed => "observed",
            Case::Recorded => "recorded",
            Case::Threads => "threads",
            Case::Plain => "plain",
            Case::SmallInline => "small-inline",
            Case::SmallThread => "small-thread",
            Case::SmallAsync => "small-async",
            Case::SmallObserved => "small-observed",
            Case::CarryingFire(Carried::OneBy100) => "fire-1x100",
            Case::CarryingFire(Carried::TenBy100) => "fire-10x100",
            Case::CarryingFire(Carried::HundredBy10) => "fire-100x10",
            Case::CarryingRun(Carried::OneBy100) => "run-1x100",
            Case::CarryingRun(Carried::TenBy100) => "run-10x100",
            Case::CarryingRun(Carried::HundredBy10) => "run-100x10",
            Case::UnderWayTokens => "under-way-tokens",
            Case::UnderWayAmount => "under-way-amount",
            Case::UnderWayNoFunction => "under-way-no-function",
            Case::UnderWayReads => "under-way-reads",
            Case::UnderWayNamed => "under-way-named",
            Case::BatchAmount => "batch-amount",
            Case::BatchTokens => "batch-tokens",
            Case::OneStep(Stepped::Small) => "step-small",
            Case::OneStep(Stepped::Large) => "step-large",
            Case::OneStep(Stepped::AtRest) => "step-at-rest",
            Case::OneStep(Stepped::Held) => "step-held",
            Case::OneStep(Stepped::Deep) => "step-deep",
        }
    }

    fn what(self) -> &'static str {
        match self {
            Case::Run => "sequential run, inline, unobserved",
            Case::Step => "step in a loop, inline",
            Case::Fire => "fire naming each transition, inline",
            Case::Concurrent => "concurrent run, inline",
            Case::Observed => "sequential run, inline, observer doing nothing",
            Case::Recorded => "sequential run, inline, events recorded",
            Case::Threads => "sequential run, each function on a thread",
            Case::Plain => "the same arithmetic in a plain loop, no net",
            Case::SmallInline => "runs of the echo net, inline",
            Case::SmallThread => "runs of the echo net, the function on a thread",
            Case::SmallAsync => "runs of the echo net, an async function",
            Case::SmallObserved => "runs of the echo net, inline, an observer keeping events",
            Case::CarryingFire(Carried::OneBy100) => "fire beside 1 net with 100 reservations",
            Case::CarryingFire(Carried::TenBy100) => {
                "fire beside 10 nets with 100 reservations each"
            }
            Case::CarryingFire(Carried::HundredBy10) => {
                "fire beside 100 nets with 10 reservations each"
            }
            Case::CarryingRun(Carried::OneBy100) => "run beside 1 net with 100 reservations",
            Case::CarryingRun(Carried::TenBy100) => "run beside 10 nets with 100 reservations each",
            Case::CarryingRun(Carried::HundredBy10) => {
                "run beside 100 nets with 10 reservations each"
            }
            Case::UnderWayTokens => "fire at a place of tokens where firings are reserved",
            Case::UnderWayAmount => "fire at a quantitative place where firings are reserved",
            Case::UnderWayNoFunction => "the same, of a transition with no transition function",
            Case::UnderWayReads => "the same, where each firing reserved reads there",
            Case::UnderWayNamed => {
                "the same, of amounts a binding function gives and no transition function"
            }
            Case::BatchAmount => "fire a batch transition that moves an amount, N times each",
            Case::BatchTokens => "fire a batch transition that moves tokens, N times each",
            Case::OneStep(Stepped::Small) => "one step of 3 transitions, no nets inside",
            Case::OneStep(Stepped::Large) => "the same of 3000 transitions",
            Case::OneStep(Stepped::AtRest) => "one step beside 100 carried nets at rest",
            Case::OneStep(Stepped::Held) => "the same, one of them busy and held still",
            Case::OneStep(Stepped::Deep) => "the same beside 1, what is busy four deep",
        }
    }

    /// Whether it times runs of the echo net.
    fn is_small(self) -> bool {
        matches!(
            self,
            Case::SmallInline | Case::SmallThread | Case::SmallAsync | Case::SmallObserved
        )
    }

    /// What its net carries, for a carrying case.
    fn carried(self) -> Option<Carried> {
        match self {
            Case::CarryingFire(carried) | Case::CarryingRun(carried) => Some(carried),
            _ => None,
        }
    }

    /// Whether it fires beside firings reserved at the same place.
    fn is_under_way(self) -> bool {
        matches!(
            self,
            Case::UnderWayTokens
                | Case::UnderWayAmount
                | Case::UnderWayNoFunction
                | Case::UnderWayReads
                | Case::UnderWayNamed
        )
    }

    /// Whether it times batch firings.
    fn is_batch(self) -> bool {
        matches!(self, Case::BatchAmount | Case::BatchTokens)
    }

    /// Its net, for a step case.
    fn stepped(self) -> Option<Stepped> {
        match self {
            Case::OneStep(stepped) => Some(stepped),
            _ => None,
        }
    }

    /// The firings of one run from `tokens` tokens.
    fn firings(self, tokens: u64) -> u64 {
        if self.is_under_way() || self.is_batch() {
            CALLS
        } else if self.stepped().is_some() {
            STEPS
        } else if self.is_small() || self.carried().is_some() {
            tokens
        } else {
            tokens * FIRINGS_PER_TOKEN
        }
    }

    fn named(name: &str) -> Option<Case> {
        Case::ALL.into_iter().find(|case| case.name() == name)
    }
}

/// The benchmark net, and what a case needs to drive and check it.
struct Bench {
    net: Net,
    settings: PlaceRef<u64>,
    done: PlaceRef<u64>,
    /// `Shift`, `Scale`, `Sort`, `Pair` and `Halve`, as declared.
    transitions: [TransitionId; 5],
}

/// The net of `dev-docs/BENCHMARK.md`, `tokens` tokens in `Source`, its
/// transition functions inline or each on a thread of its own.
fn build(tokens: u64, inline: bool) -> Bench {
    let declared = |mut transition: TransitionBuilder<'_>| {
        if inline {
            transition.inline();
        }
        transition.id()
    };

    let mut b = NetBuilder::new();
    let source = b.place::<u64>("Source");
    let settings = b.place::<u64>("Settings");
    let shifted = b.place::<u64>("Shifted");
    let scaled = b.place::<u64>("Scaled");
    let even = b.place::<u64>("Even");
    let odd = b.place::<u64>("Odd");
    let pairs = b.place::<u64>("Pairs");
    let done = b.place::<u64>("Done");
    b.seed(source, 0..tokens);
    b.seed(settings, [FACTOR]);

    let shifting = declared(b.transition(
        "Shift",
        (TakeArc::new(source).named("number"),),
        (shifted.named("shifted"),),
        |number: Lent<u64>| (shift(*number),),
    ));
    let scaling = declared(b.transition(
        "Scale",
        (
            TakeArc::new(shifted).named("number"),
            ReadArc::new(settings).named("factor"),
        ),
        (scaled.named("scaled"),),
        |number: Lent<u64>, factor: &u64| (scale(*number, *factor),),
    ));
    let sorting = declared(b.transition(
        "Sort",
        (TakeArc::new(scaled).named("number"),),
        (even.named("even").at_most(1), odd.named("odd").at_most(1)),
        |number: Lent<u64>| sort(*number),
    ));
    let pairing = declared(b.transition(
        "Pair",
        (
            TakeArc::new(even).named("even"),
            TakeArc::new(odd).named("odd"),
        ),
        (pairs.named("total"),),
        |even: Lent<u64>, odd: Lent<u64>| (pair(*even, *odd),),
    ));
    let mut halving = b.transition(
        "Halve",
        (TakeArc::new(pairs).named("total"),),
        (done.named("half"),),
        |total: Lent<u64>| (halve(*total),),
    );
    halving.guard(Guard::function("odd_total", ("total",), |total: &u64| {
        odd_total(*total)
    }));
    let halving = declared(halving);

    Bench {
        net: b.build().expect("the benchmark net builds"),
        settings,
        done,
        transitions: [shifting, scaling, sorting, pairing, halving],
    }
}

/// Drives the net to quiescence as `case` does.
fn drive(case: Case, bench: &mut Bench, tokens: u64) {
    let net = &mut bench.net;
    match case {
        Case::Run | Case::Observed | Case::Recorded | Case::Threads => {
            drivers::run(net, Mode::Sequential, Limits::default()).expect("the run fails nothing");
        }
        Case::Concurrent => {
            drivers::run(net, Mode::Concurrent, Limits::default()).expect("the run fails nothing");
        }
        Case::Step => while !net.step().expect("a step is refused nothing").is_empty() {},
        // In the order the sequential run fires them, so that the two differ
        // only in who chooses.
        Case::Fire => {
            let [shifting, scaling, sorting, pairing, halving] = bench.transitions;
            for (transition, times) in [
                (shifting, tokens),
                (scaling, tokens),
                (sorting, tokens),
                (pairing, tokens / 2),
                (halving, tokens / 2),
            ] {
                for _ in 0..times {
                    net.fire(transition)
                        .expect("a named fire is refused nothing");
                }
            }
        }
        Case::Plain => unreachable!("the plain loop has no net"),
        _ => unreachable!("a small-net or a carrying case drives the echo net"),
    }
}

/// The net's arithmetic as plain calls, a `Vec` for each place, in the order
/// the sequential run fires: what ends in `Done`, and how many calls of a
/// transition function were made.
fn plain(source: Vec<u64>, factor: u64) -> (Vec<u64>, u64) {
    let mut calls = 0;
    let mut shifted = Vec::new();
    for number in source {
        shifted.push(shift(number));
        calls += 1;
    }
    let mut scaled = Vec::new();
    for number in shifted {
        scaled.push(scale(number, factor));
        calls += 1;
    }
    let (mut even, mut odd) = (Vec::new(), Vec::new());
    for number in scaled {
        let (to_even, to_odd) = sort(number);
        even.extend(to_even);
        odd.extend(to_odd);
        calls += 1;
    }
    let mut pairs = Vec::new();
    for (even, odd) in even.into_iter().zip(odd) {
        pairs.push(pair(even, odd));
        calls += 1;
    }
    let mut done = Vec::new();
    for total in pairs {
        if odd_total(total) {
            done.push(halve(total));
            calls += 1;
        }
    }
    (done, calls)
}

/// What `Done` holds at the end: `6i - 2` for `i` from 1 to `tokens / 2`,
/// oldest first.
fn expected_done(tokens: u64) -> Vec<u64> {
    (1..=tokens / 2).map(|i| 6 * i - 2).collect()
}

/// A place's tokens, oldest first.
fn values(net: &Net, place: PlaceRef<u64>) -> Vec<u64> {
    net.tokens(place.id())
        .map(|(_, value)| *value.downcast_ref::<u64>().expect("a whole number"))
        .collect()
}

/// Panics unless the net ended as the document says: every firing landed
/// and none failed, nothing in flight or enabled, `Settings` holding the
/// factor, `Done` holding `expected`, and every other place empty.
fn check(case: Case, bench: &Bench, tokens: u64, expected: &[u64]) {
    let name = case.name();
    let net = &bench.net;
    let firings = tokens * FIRINGS_PER_TOKEN;
    let counts = net.counts();
    assert_eq!(counts.launched, firings, "{name}: firings launched");
    assert_eq!(counts.landed, firings, "{name}: firings landed");
    assert_eq!(counts.failed, 0, "{name}: firings failed");
    assert!(net.in_flight().is_empty(), "{name}: nothing is in flight");
    assert!(net.enabled().is_empty(), "{name}: nothing is enabled");
    for (_, place) in net.places() {
        let held = match place.name {
            "Settings" => 1,
            "Done" => expected.len(),
            _ => 0,
        };
        assert_eq!(place.count, held, "{name}: the tokens in {}", place.name);
    }
    assert_eq!(values(net, bench.settings), [FACTOR], "{name}: Settings");
    assert_eq!(values(net, bench.done), expected, "{name}: Done");
}

/// The echo net, the small net of the small-net cases.
struct Echo {
    net: Net,
    echo: TransitionId,
    inputs: PlaceRef<u64>,
    outputs: PlaceRef<u64>,
}

/// `Inputs`, holding `0, 1, … tokens - 1`; `Outputs`; and `Echo`, which
/// takes one number from `Inputs` and gives it back as a list along its arc
/// to `Outputs`: inline, on a thread, or async on `spawner`'s executor, as
/// `case` says.
fn echo_net(tokens: u64, case: Case, spawner: Option<&Spawner>) -> Echo {
    let mut b = NetBuilder::new();
    let inputs = b.place::<u64>("Inputs");
    let outputs = b.place::<u64>("Outputs");
    b.seed(inputs, 0..tokens);
    b.assert_acyclic();
    let arcs = (TakeArc::new(inputs).named("value"),);
    let along = (outputs.named("echoed").at_most_any(),);
    if let Some(carried) = case.carried() {
        let (nets, reserved) = carried.counts();
        let desks = b.place_nested::<Net>("Desks");
        b.seed(desks, (0..nets).map(|_| desk(reserved)));
    }
    let echo = match case {
        Case::SmallAsync => b
            .transition_async("Echo", arcs, along, |value: Loan<u64>| async move {
                (echo(*value),)
            })
            .id(),
        Case::SmallThread => b
            .transition("Echo", arcs, along, |value: Lent<u64>| (echo(*value),))
            .id(),
        _ => b
            .transition("Echo", arcs, along, |value: Lent<u64>| (echo(*value),))
            .inline()
            .id(),
    };
    let mut net = b.build().expect("the echo net builds");
    if let Some(spawner) = spawner {
        net.set_spawner(spawner.clone())
            .expect("the echo net is outermost");
    }
    Echo {
        net,
        echo,
        inputs,
        outputs,
    }
}

/// A net the echo net of a carrying case carries: `Forms`, holding `reserved`
/// tokens, and `Sign`, which takes one, waits for its launch and may have a
/// firing for each at once.
fn desk(reserved: usize) -> Net {
    let mut b = NetBuilder::new();
    let forms = b.place::<u64>("Forms");
    b.seed(forms, 0..reserved as u64);
    b.transition(
        "Sign",
        (TakeArc::new(forms).named("form"),),
        (),
        |_: Lent<u64>| {},
    )
    .auto_concurrency(u32::try_from(reserved).expect("a few"))
    .waits_for_launch()
    .inline();
    b.build().expect("the desk builds")
}

/// Reserves, by a step of each net in `Desks` of `net`, the firings of its
/// `Sign`: a net with one is seeded in no place.
fn reserve(net: &mut Net) {
    let desks = net.place_named("Desks").expect("Desks");
    let tokens: Vec<_> = net.tokens(desks).map(|(token, _)| token).collect();
    for token in tokens {
        net.nested_scope(desks, token, |nets| {
            nets[0].1.step().expect("a step is refused nothing");
        })
        .expect("nothing holds a desk");
    }
}

/// One run of a carrying case, a fresh net from `tokens` tokens, checked: how
/// long its fires or its run took. What the carried nets hold reserved stays
/// so.
fn time_carrying(case: Case, carried: Carried, tokens: u64) -> Duration {
    let name = case.name();
    let mut bench = echo_net(tokens, case, None);
    reserve(&mut bench.net);
    let started = Instant::now();
    if matches!(case, Case::CarryingFire(_)) {
        for _ in 0..tokens {
            bench
                .net
                .fire(bench.echo)
                .expect("a named fire is refused nothing");
        }
    } else {
        drivers::run(&mut bench.net, Mode::Sequential, Limits::default())
            .expect("the run fails nothing");
    }
    let elapsed = started.elapsed();
    let counts = bench.net.counts();
    assert_eq!((counts.landed, counts.failed), (tokens, 0), "{name}");
    let echoed: Vec<u64> = (0..tokens).collect();
    assert_eq!(values(&bench.net, bench.outputs), echoed, "{name}: Outputs");
    let (nets, reserved) = carried.counts();
    let held = bench.net.in_flight_summary().reserved;
    assert_eq!(held, nets * reserved, "{name}: firings reserved");
    elapsed
}

/// The net of the under-way cases: `Tank`, with a capacity it is one short of
/// reaching; `Hold`, whose firings take one from it, or read one there, and wait for their
/// launch, `reserved` of them made here; and `Turn`, which takes one and puts
/// one back.
fn under_way_net(case: Case, reserved: u64) -> (Net, TransitionId) {
    let most = u32::try_from(reserved).expect("a few");
    let mut b = NetBuilder::new();
    let (hold, turn) = if case == Case::UnderWayTokens {
        let tank = b.place::<u64>("Tank");
        b.capacity(tank, most + 2);
        b.seed(tank, 0..=reserved);
        let taken = || (TakeArc::new(tank).named("taken"),);
        let hold = b
            .transition("Hold", taken(), (), |_: Lent<u64>| {})
            .auto_concurrency(most)
            .waits_for_launch()
            .inline()
            .id();
        let turn = b
            .transition("Turn", taken(), (tank.named("back"),), |one: Lent<u64>| {
                (*one,)
            })
            .inline()
            .id();
        (hold, turn)
    } else {
        let tank = b.quantitative_place::<f64>("Tank");
        b.capacity(tank, f64::from(most + 2));
        b.seed_amount(tank, f64::from(most + 1));
        let hold = b
            .transition("Hold", (), (), || {})
            .amount_arc(match case {
                Case::UnderWayReads => tank.read(1.0).named("read"),
                _ => tank.take(1.0).named("taken"),
            })
            .auto_concurrency(most)
            .waits_for_launch()
            .inline()
            .id();
        let (taken, back) = (tank.take(1.0).named("taken"), tank.put(1.0).named("back"));
        let turn = if case == Case::UnderWayNamed {
            let one = |taken: &AmountArc<f64>| Some((taken.level.available.min(taken.at_most?),));
            let taken = tank.take_named("x").at_most(1.0).named("taken");
            b.transition_no_function("Turn")
                .amount_arc(taken)
                .amount_arc(tank.put_named("x").named("back"))
                .binding_function(BindingFunction::function("one", ("taken",), ("x",), one))
                .id()
        } else if case == Case::UnderWayNoFunction {
            let mut turn = b.transition_no_function("Turn");
            turn.amount_arc(taken).amount_arc(back).id()
        } else {
            let mut turn = b.transition("Turn", (), (), || {});
            turn.amount_arc(taken).amount_arc(back).inline().id()
        };
        (hold, turn)
    };
    let mut net = b.build().expect("the tank builds");
    for _ in 0..reserved {
        net.fire(hold).expect("Hold is reserved");
    }
    (net, turn)
}

/// One run of an under-way case beside `reserved` firings, checked: how long
/// `CALLS` firings of `Turn` took.
fn time_under_way(case: Case, reserved: u64) -> Duration {
    let name = case.name();
    let (mut net, turn) = under_way_net(case, reserved);
    let started = Instant::now();
    for _ in 0..CALLS {
        net.fire(turn).expect("a named fire is refused nothing");
    }
    let elapsed = started.elapsed();
    let counts = net.counts();
    assert_eq!((counts.landed, counts.failed), (CALLS, 0), "{name}");
    let held = net.in_flight_summary().reserved as u64;
    assert_eq!(held, reserved, "{name}: firings reserved");
    elapsed
}

/// The net of the batch cases: `Syrup`, which holds `times`, and `Bottled`, with
/// room for as much; `Bottle`, a batch transition whose every time moves one from
/// `Syrup` into `Bottled`; and `Empty`, which moves it back.
fn batch_net(case: Case, times: u64) -> (Net, [TransitionId; 2]) {
    let mut b = NetBuilder::new();
    let moving = |b: &mut NetBuilder| {
        if case == Case::BatchAmount {
            let whole = i64::try_from(times).expect("a few");
            let places = ["Syrup", "Bottled"].map(|name| b.quantitative_place::<i64>(name));
            let [syrup, bottled] = places;
            for place in places {
                b.capacity(place, whole);
            }
            b.seed_amount(syrup, whole);
            [("Bottle", syrup, bottled), ("Empty", bottled, syrup)].map(|(name, from, into)| {
                b.transition(name, (), (), || {})
                    .amount_arc(from.take(1).named("taken"))
                    .amount_arc(into.put(1).named("put"))
                    .batch()
                    .inline()
                    .id()
            })
        } else {
            let whole = u32::try_from(times).expect("a few");
            let places = ["Syrup", "Bottled"].map(|name| b.place::<u64>(name));
            let [syrup, bottled] = places;
            for place in places {
                b.capacity(place, whole);
            }
            b.seed(syrup, 0..times);
            [("Bottle", syrup, bottled), ("Empty", bottled, syrup)].map(|(name, from, into)| {
                let taken = (TakeArc::new(from).list_of(1).named("taken"),);
                let put = (into.named("put").count(1),);
                b.transition(name, taken, put, |taken: Vec<Lent<u64>>| {
                    (taken.iter().map(|taken| **taken).collect::<Vec<u64>>(),)
                })
                .batch()
                .inline()
                .id()
            })
        }
    };
    let moving = moving(&mut b);
    (b.build().expect("the bottles build"), moving)
}

/// One run of a batch case, checked: how long `CALLS` firings took, each of
/// which does its transition `times` times, `Bottle` and `Empty` in turn.
fn time_batches(case: Case, times: u64) -> Duration {
    let name = case.name();
    let (mut net, moving) = batch_net(case, times);
    let started = Instant::now();
    for &transition in moving.iter().cycle().take(CALLS as usize) {
        net.fire(transition).expect("it moves all there is");
    }
    let elapsed = started.elapsed();
    let counts = net.counts();
    assert_eq!((counts.landed, counts.failed), (CALLS, 0), "{name}");
    let [bottle, _] = moving;
    let status = net.transition_status(bottle).expect("its status");
    assert!(status.enabled == CALLS.is_multiple_of(2), "{name}");
    elapsed
}

/// `Wheel` of this number, holding a token or none, and `Turn`, inline, which
/// takes it and puts it back.
fn turning(b: &mut NetBuilder, number: usize, tokens: Option<u64>) {
    let wheel = b.place::<u64>(format!("Wheel {number}"));
    b.seed(wheel, tokens);
    b.transition(
        format!("Turn {number}"),
        (TakeArc::new(wheel).named("x"),),
        (wheel.named("y"),),
        |x: Lent<u64>| (*x,),
    )
    .inline();
}

/// What `Work` of a car waits for: that the benchmark drops the other end.
type Finish = Arc<Mutex<mpsc::Receiver<()>>>;

/// A car's net: `Jobs`, holding two, and `Work`, on a thread, which takes one and,
/// given `finish`, waits for it.
fn car(finish: Option<&Finish>) -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    let jobs = b.place::<u64>("Jobs");
    let done = b.place::<u64>("Done");
    b.seed(jobs, [1, 2]);
    let finish = finish.cloned();
    b.transition(
        "Work",
        (TakeArc::new(jobs).named("job"),),
        (done.named("done"),),
        move |job: Lent<u64>| {
            if let Some(finish) = &finish {
                let finish = finish.lock().unwrap_or_else(PoisonError::into_inner);
                let _ = finish.recv();
            }
            (*job,)
        },
    )
    .real_time_limit(Duration::from_secs(3_600));
    b.build().expect("the car builds")
}

/// A net whose one place, `Hold`, passive, holds `inner`.
fn holding(inner: Net) -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    let hold = b.place_nested::<Net>("Hold");
    b.stepping(hold, Stepping::Passive);
    b.seed(hold, [inner]);
    b.build().expect("the net around builds")
}

/// `act` done in the first net in the place `name` of `net`.
fn in_the_first<R>(net: &mut Net, name: &str, act: impl FnOnce(&mut Net) -> R) -> R {
    let place = net.place_named(name).expect("the place");
    let token = net.tokens(place).next().expect("a net").0;
    net.nested_scope(place, token, |nets| act(&mut *nets[0].1))
        .expect("no firing holds it")
}

/// Fires `Work` in `net`, or in the net in its `Hold`, at any depth.
fn work(net: &mut Net) {
    if let Some(work) = net.transition_named("Work") {
        net.fire(work).expect("a job is there");
    } else {
        in_the_first(net, "Hold", work);
    }
}

/// The net of a step case, one step of it made. Where it carries nets, `Lot` and
/// `Bay`, passive, hold them, and `Crush`, inline, takes the one at `Bay` and an
/// operator; the operator is there where that net is busy.
fn step_net(stepped: Stepped, finish: &Finish) -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    let (lot, bay) = match stepped {
        Stepped::Small | Stepped::Large => {
            let transitions = if stepped == Stepped::Small { 3 } else { MANY };
            for number in 0..transitions {
                turning(&mut b, number, (number == 0).then_some(1));
            }
            return b.build().expect("the wheels build");
        }
        Stepped::AtRest => (CARS - 1, car(None)),
        Stepped::Held => (CARS - 1, car(Some(finish))),
        Stepped::Deep => (0, (1..DEPTH).fold(car(Some(finish)), |net, _| holding(net))),
    };
    let busy = stepped != Stepped::AtRest;
    let cars = ["Lot", "Bay"].map(|name| b.place_nested::<Net>(name));
    for place in cars {
        b.stepping(place, Stepping::Passive);
    }
    b.seed(cars[0], (0..lot).map(|_| car(None)));
    b.seed(cars[1], [bay]);
    let operators = b.place::<u64>("Operators");
    let scrap = b.place::<u64>("Scrap");
    b.seed(operators, busy.then_some(1));
    b.transition(
        "Crush",
        (
            TakeArc::new(cars[1]).named("car"),
            TakeArc::new(operators).named("operator"),
        ),
        (scrap.named("scrap"),),
        |_: Lent<Net>, _: Lent<u64>| (1,),
    )
    .inline();
    turning(&mut b, 0, Some(1));
    let mut net = b.build().expect("the yard builds");
    if busy {
        in_the_first(&mut net, "Bay", work);
    }
    net.step().expect("a step is refused nothing");
    net
}

/// One run of a step case, checked: how long `STEPS` steps took, each of which
/// launched and landed one firing.
fn time_steps(case: Case, stepped: Stepped) -> Duration {
    let name = case.name();
    let (finished, finish) = mpsc::channel();
    let mut net = step_net(stepped, &Arc::new(Mutex::new(finish)));
    let before = net.counts().landed;
    let started = Instant::now();
    for _ in 0..STEPS {
        net.step().expect("a step is refused nothing");
    }
    let elapsed = started.elapsed();
    assert_eq!(net.counts().landed - before, STEPS, "{name}: landed");
    if matches!(stepped, Stepped::Held | Stepped::Deep) {
        let refused = in_the_first(&mut net, "Bay", Net::step);
        assert!(matches!(refused, Err(NetError::NetHeld(_))), "{name}: held");
    }
    drop(finished);
    elapsed
}

/// The spawner of a Tokio runtime with threads of its own, for the async
/// functions of the `small-async` case.
fn spawner_of(runtime: &tokio::runtime::Runtime) -> Spawner {
    let handle = runtime.handle().clone();
    Spawner::on_own_threads(move |task: FiringTask| {
        drop(handle.spawn(task));
        Ok(())
    })
}

/// Panics unless a run of the echo net ended as it should: quiesced, having
/// reserved, launched and landed `tokens` firings and failed none, nothing
/// left reserved, in flight, between tries or abandoned, `Inputs` empty
/// and `Outputs` holding `0, 1, …` in that order; and, for `events`
/// observed, holding one launch and one landing for each firing.
fn check_echo(
    case: Case,
    echo: &Echo,
    summary: &RunSummary,
    tokens: u64,
    events: Option<&[Event]>,
) {
    let name = case.name();
    assert!(summary.quiesced, "{name}: the run quiesced");
    let counts = &summary.counts;
    assert_eq!(
        (
            counts.reserved,
            counts.launched,
            counts.landed,
            counts.failed
        ),
        (tokens, tokens, tokens, 0),
        "{name}: firings reserved, launched, landed and failed"
    );
    let held = echo.net.in_flight_summary();
    assert_eq!(
        (
            held.reserved,
            held.in_flight,
            held.between_tries,
            held.abandoned
        ),
        (0, 0, 0, 0),
        "{name}: firings reserved, in flight, between tries and abandoned"
    );
    assert_eq!(echo.net.count(echo.inputs.id()), 0, "{name}: Inputs");
    let echoed: Vec<u64> = (0..tokens).collect();
    assert_eq!(values(&echo.net, echo.outputs), echoed, "{name}: Outputs");
    if let Some(events) = events {
        let launched = events
            .iter()
            .filter(|event| matches!(event, Event::Launched { .. }))
            .count();
        let landed = events
            .iter()
            .filter(|event| matches!(event, Event::Landed { .. }))
            .count();
        let firings = tokens as usize;
        assert_eq!(
            (launched, landed),
            (firings, firings),
            "{name}: the launches and landings observed"
        );
    }
}

/// `runs` runs of the echo net, each a fresh net from `tokens` tokens,
/// checked as it ends: how long they took together, each from just before
/// its run to the end of it. Building the nets, attaching an observer and
/// checking are not timed.
fn time_small(case: Case, tokens: u64, runs: usize, spawner: Option<&Spawner>) -> Duration {
    let mut echoes: Vec<Echo> = (0..runs).map(|_| echo_net(tokens, case, spawner)).collect();
    let mut elapsed = Duration::ZERO;
    for echo in &mut echoes {
        let kept: Option<Arc<Mutex<Vec<Event>>>> = (case == Case::SmallObserved).then(|| {
            let kept = Arc::new(Mutex::new(Vec::new()));
            let keeping = Arc::clone(&kept);
            echo.net.observe(move |event, _, _| {
                keeping
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(event.clone());
            });
            kept
        });
        let started = Instant::now();
        let summary = drivers::run(&mut echo.net, Mode::Sequential, Limits::default())
            .expect("the run fails nothing");
        elapsed += started.elapsed();
        let events = kept
            .map(|kept| std::mem::take(&mut *kept.lock().unwrap_or_else(PoisonError::into_inner)));
        check_echo(case, echo, &summary, tokens, events.as_deref());
    }
    elapsed
}

/// One run of `case` from `tokens` tokens, checked: how long the drive took.
/// Building the net, attaching an observer and checking are not timed.
fn time_once(case: Case, tokens: u64, expected: &[u64]) -> Duration {
    if case == Case::Plain {
        let source: Vec<u64> = (0..tokens).collect();
        let started = Instant::now();
        let (done, calls) = plain(black_box(source), black_box(FACTOR));
        let elapsed = started.elapsed();
        assert_eq!(calls, tokens * FIRINGS_PER_TOKEN, "plain: calls");
        assert_eq!(done, expected, "plain: Done");
        return elapsed;
    }
    let mut bench = build(tokens, case != Case::Threads);
    match case {
        Case::Observed => {
            bench.net.observe(|_, _, _| {});
        }
        Case::Recorded => bench.net.record_events(true),
        _ => {}
    }
    let started = Instant::now();
    drive(case, &mut bench, tokens);
    let elapsed = started.elapsed();
    check(case, &bench, tokens, expected);
    if case == Case::Recorded {
        let (mut launched, mut landed) = (0, 0);
        for event in bench.net.drain_events() {
            match event {
                Event::Launched { .. } => launched += 1,
                Event::Landed { .. } => landed += 1,
                _ => {}
            }
        }
        let firings = tokens * FIRINGS_PER_TOKEN;
        assert_eq!((launched, landed), (firings, firings), "recorded: events");
    }
    elapsed
}

/// The figures of one case at one number of tokens, in nanoseconds per
/// firing: `runs` runs in each sample.
struct Row {
    case: Case,
    tokens: u64,
    runs: usize,
    samples: Vec<f64>,
}

impl Row {
    /// The firings of each run.
    fn firings(&self) -> u64 {
        self.case.firings(self.tokens)
    }

    fn sorted(&self) -> Vec<f64> {
        let mut sorted = self.samples.clone();
        sorted.sort_by(f64::total_cmp);
        sorted
    }

    fn median(&self) -> f64 {
        let sorted = self.sorted();
        let middle = sorted.len() / 2;
        if sorted.len() % 2 == 1 {
            sorted[middle]
        } else {
            (sorted[middle - 1] + sorted[middle]) / 2.0
        }
    }

    fn min(&self) -> f64 {
        self.sorted()[0]
    }

    fn max(&self) -> f64 {
        self.sorted()[self.samples.len() - 1]
    }
}

/// Warms up, then times `repeats` samples of `case` from `tokens` tokens,
/// each one run, or `runs` runs of a small net, its async functions on
/// `spawner`'s executor.
fn measure(case: Case, tokens: u64, repeats: usize, runs: usize, spawner: Option<&Spawner>) -> Row {
    let expected = expected_done(tokens);
    let runs = if case.is_small() { runs } else { 1 };
    let sample = || {
        if case.is_small() {
            time_small(case, tokens, runs, spawner)
        } else if let Some(carried) = case.carried() {
            time_carrying(case, carried, tokens)
        } else if case.is_under_way() {
            time_under_way(case, tokens)
        } else if case.is_batch() {
            time_batches(case, tokens)
        } else if let Some(stepped) = case.stepped() {
            time_steps(case, stepped)
        } else {
            time_once(case, tokens, &expected)
        }
    };
    for _ in 0..WARM_UP {
        sample();
    }
    let firings = (case.firings(tokens) * runs as u64) as f64;
    let samples = (0..repeats)
        .map(|_| sample().as_nanos() as f64 / firings)
        .collect();
    Row {
        case,
        tokens,
        runs,
        samples,
    }
}

/// What a run and a firing of a small-net case cost, in microseconds,
/// worked out from the medians of its rows at two sizes: the time of a run
/// at each, and the straight line through the two.
struct SmallNetCost {
    case: Case,
    runs: usize,
    tokens: (u64, u64),
    per_run: f64,
    per_firing: f64,
}

/// For each small-net case with rows at two sizes, what a run and a firing
/// cost.
fn small_net_costs(rows: &[Row]) -> Vec<SmallNetCost> {
    let mut costs = Vec::new();
    for case in Case::ALL.into_iter().filter(|case| case.is_small()) {
        let sized: Vec<&Row> = rows.iter().filter(|row| row.case == case).collect();
        let [one, other] = sized[..] else {
            continue;
        };
        let (fewer, more) = if one.tokens < other.tokens {
            (one, other)
        } else {
            (other, one)
        };
        let run_of = |row: &Row| row.median() * row.firings() as f64;
        let per_firing = (run_of(more) - run_of(fewer)) / (more.firings() - fewer.firings()) as f64;
        costs.push(SmallNetCost {
            case,
            runs: fewer.runs,
            tokens: (fewer.tokens, more.tokens),
            per_run: (run_of(fewer) - per_firing * fewer.firings() as f64) / 1000.0,
            per_firing: per_firing / 1000.0,
        });
    }
    costs
}

/// Where and with what the figures were made.
struct Setting {
    cpu: String,
    os: &'static str,
    arch: &'static str,
    logical_cpus: usize,
    rustc: String,
    commit: String,
    uncommitted_changes: bool,
    date: String,
}

impl Setting {
    fn here() -> Setting {
        let rustc = std::env::var("RUSTC").unwrap_or_else(|_| String::from("rustc"));
        Setting {
            cpu: cpu(),
            os: std::env::consts::OS,
            arch: std::env::consts::ARCH,
            logical_cpus: std::thread::available_parallelism().map_or(0, usize::from),
            rustc: output(&rustc, &["--version"]).unwrap_or_else(|| String::from("unknown")),
            commit: output("git", &["rev-parse", "--short", "HEAD"])
                .unwrap_or_else(|| String::from("unknown")),
            uncommitted_changes: output("git", &["status", "--porcelain", "--untracked-files=no"])
                .is_some(),
            date: utc_now(),
        }
    }
}

/// What a program printed, trimmed, if it ran, succeeded and printed
/// anything.
fn output(program: &str, args: &[&str]) -> Option<String> {
    let ran = Command::new(program).args(args).output().ok()?;
    let text = String::from_utf8_lossy(&ran.stdout).trim().to_owned();
    (ran.status.success() && !text.is_empty()).then_some(text)
}

/// The processor's name, where the system says it.
fn cpu() -> String {
    output("sysctl", &["-n", "machdep.cpu.brand_string"])
        .or_else(|| {
            let info = std::fs::read_to_string("/proc/cpuinfo").ok()?;
            let line = info.lines().find(|line| line.starts_with("model name"))?;
            Some(line.split_once(':')?.1.trim().to_owned())
        })
        .unwrap_or_else(|| String::from("unknown"))
}

/// Now, in UTC, as `YYYY-MM-DDTHH:MM:SSZ`.
fn utc_now() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let (year, month, day) = civil_from_days((seconds / 86_400) as i64);
    let time = seconds % 86_400;
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        time / 3_600,
        time % 3_600 / 60,
        time % 60
    )
}

/// The date of a count of days since 1970-01-01, by Howard Hinnant's
/// `civil_from_days`.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let of_era = days.rem_euclid(146_097);
    let year_of_era = (of_era - of_era / 1_460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * of_year + 2) / 153;
    let day = of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

fn print_header(setting: &Setting, repeats: usize, runs: usize) {
    println!(
        "petritype firing benchmark: nanoseconds per firing, the median of {repeats} samples \
         after {WARM_UP} not timed, each one run, or {runs} runs of a small net"
    );
    println!(
        "{} ({} {}, {} logical CPUs); {}; commit {}{}; {}",
        setting.cpu,
        setting.os,
        setting.arch,
        setting.logical_cpus,
        setting.rustc,
        setting.commit,
        if setting.uncommitted_changes {
            " with uncommitted changes"
        } else {
            ""
        },
        setting.date
    );
    println!();
    println!(
        "{:<16} {:<56} {:>7} {:>8} {:>5} {:>9} {:>9} {:>9}",
        "case", "how", "tokens", "firings", "runs", "median", "min", "max"
    );
}

fn print_row(row: &Row) {
    println!(
        "{:<16} {:<56} {:>7} {:>8} {:>5} {:>9.1} {:>9.1} {:>9.1}",
        row.case.name(),
        row.case.what(),
        row.tokens,
        row.firings(),
        row.runs,
        row.median(),
        row.min(),
        row.max()
    );
}

/// What a run and a firing of each small-net case cost; nothing for none.
fn print_small_net_costs(costs: &[SmallNetCost]) {
    let Some(first) = costs.first() else {
        return;
    };
    println!();
    println!(
        "small nets: what a run and a firing cost, in microseconds, from the medians at {} and \
         {} firings a run",
        first.tokens.0, first.tokens.1
    );
    println!(
        "{:<14} {:<56} {:>5} {:>9} {:>10}",
        "case", "how", "runs", "per run", "per firing"
    );
    for cost in costs {
        println!(
            "{:<14} {:<56} {:>5} {:>9.1} {:>10.1}",
            cost.case.name(),
            cost.case.what(),
            cost.runs,
            cost.per_run,
            cost.per_firing
        );
    }
}

/// A string as a JSON string.
fn quoted(text: &str) -> String {
    let mut quoted = String::from("\"");
    for character in text.chars() {
        match character {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            character if u32::from(character) < 0x20 => {
                let _ = write!(quoted, "\\u{:04x}", u32::from(character));
            }
            character => quoted.push(character),
        }
    }
    quoted.push('"');
    quoted
}

fn json(setting: &Setting, repeats: usize, rows: &[Row]) -> String {
    let mut text = String::from("{\n");
    let _ = writeln!(text, "  \"benchmark\": \"firing\",");
    let _ = writeln!(text, "  \"library\": \"petritype\",");
    let _ = writeln!(text, "  \"language\": \"Rust\",");
    let _ = writeln!(
        text,
        "  \"version\": {},",
        quoted(env!("CARGO_PKG_VERSION"))
    );
    let _ = writeln!(
        text,
        "  \"machine\": {{\"cpu\": {}, \"os\": {}, \"arch\": {}, \"logical_cpus\": {}}},",
        quoted(&setting.cpu),
        quoted(setting.os),
        quoted(setting.arch),
        setting.logical_cpus
    );
    let _ = writeln!(text, "  \"toolchain\": {},", quoted(&setting.rustc));
    let _ = writeln!(text, "  \"commit\": {},", quoted(&setting.commit));
    let _ = writeln!(
        text,
        "  \"uncommitted_changes\": {},",
        setting.uncommitted_changes
    );
    let _ = writeln!(text, "  \"date\": {},", quoted(&setting.date));
    let _ = writeln!(text, "  \"warm_up\": {WARM_UP},");
    let _ = writeln!(text, "  \"repeats\": {repeats},");
    let _ = writeln!(text, "  \"unit\": \"nanoseconds per firing\",");
    text.push_str("  \"results\": [\n");
    for (index, row) in rows.iter().enumerate() {
        let samples: Vec<String> = row.samples.iter().map(|ns| format!("{ns:.1}")).collect();
        let _ = write!(
            text,
            "    {{\"case\": {}, \"how\": {}, \"tokens\": {}, \"firings\": {}, \"runs\": {}, \
             \"median\": {:.1}, \"min\": {:.1}, \"max\": {:.1}, \"samples\": [{}]}}",
            quoted(row.case.name()),
            quoted(row.case.what()),
            row.tokens,
            row.firings(),
            row.runs,
            row.median(),
            row.min(),
            row.max(),
            samples.join(", ")
        );
        text.push_str(if index + 1 < rows.len() { ",\n" } else { "\n" });
    }
    text.push_str("  ],\n  \"small_nets\": [\n");
    let costs = small_net_costs(rows);
    for (index, cost) in costs.iter().enumerate() {
        let _ = write!(
            text,
            "    {{\"case\": {}, \"how\": {}, \"runs\": {}, \"tokens\": [{}, {}], \
             \"us_per_run\": {:.2}, \"us_per_firing\": {:.2}}}",
            quoted(cost.case.name()),
            quoted(cost.case.what()),
            cost.runs,
            cost.tokens.0,
            cost.tokens.1,
            cost.per_run,
            cost.per_firing
        );
        text.push_str(if index + 1 < costs.len() { ",\n" } else { "\n" });
    }
    text.push_str("  ]\n}\n");
    text
}

/// What the command line asked for.
struct Asked {
    cases: Vec<Case>,
    tokens: Vec<u64>,
    runs: usize,
    repeats: usize,
    json: Option<String>,
}

const USAGE: &str = "usage: firing [--case NAME] [--tokens N] [--runs R] [--repeats R] [--json PATH]\n\
     cases: run, step, fire, concurrent, observed, recorded, threads, plain, small-inline,\n\
     small-thread, small-async, small-observed, fire-1x100, fire-10x100, fire-100x10,\n\
     run-1x100, run-10x100, run-100x10, under-way-tokens,\n\
     under-way-amount, under-way-no-function, under-way-reads,\n\
     under-way-named, batch-amount, batch-tokens,\n\
     step-small, step-large, step-at-rest, step-held, step-deep\n\
     N, the benchmark net's tokens, is even and at least 2; R is at least 1";

fn asked(arguments: impl IntoIterator<Item = String>) -> Result<Asked, String> {
    let mut asked = Asked {
        cases: Case::ALL.to_vec(),
        tokens: TOKENS.to_vec(),
        runs: RUNS,
        repeats: REPEATS,
        json: None,
    };
    let mut arguments = arguments.into_iter();
    while let Some(argument) = arguments.next() {
        let mut value = || {
            arguments
                .next()
                .ok_or_else(|| format!("{argument} needs a value"))
        };
        match argument.as_str() {
            // What `cargo bench` adds for a benchmark without a harness.
            "--bench" => {}
            "--case" => {
                let name = value()?;
                let case = Case::named(&name).ok_or_else(|| format!("no case {name:?}"))?;
                asked.cases = vec![case];
            }
            "--tokens" => {
                let tokens = value()?;
                match tokens.parse::<u64>() {
                    Ok(tokens) if tokens >= 2 && tokens.is_multiple_of(2) => {
                        asked.tokens = vec![tokens];
                    }
                    _ => return Err(format!("--tokens {tokens}: an even number, 2 or more")),
                }
            }
            "--runs" => {
                let runs = value()?;
                match runs.parse::<usize>() {
                    Ok(runs) if runs >= 1 => asked.runs = runs,
                    _ => return Err(format!("--runs {runs}: a number, 1 or more")),
                }
            }
            "--repeats" => {
                let repeats = value()?;
                match repeats.parse::<usize>() {
                    Ok(repeats) if repeats >= 1 => asked.repeats = repeats,
                    _ => return Err(format!("--repeats {repeats}: a number, 1 or more")),
                }
            }
            "--json" => asked.json = Some(value()?),
            _ => return Err(format!("unknown argument {argument:?}")),
        }
    }
    Ok(asked)
}

fn main() -> ExitCode {
    let asked = match asked(std::env::args().skip(1)) {
        Ok(asked) => asked,
        Err(error) => {
            eprintln!("{error}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let setting = Setting::here();
    print_header(&setting, asked.repeats, asked.runs);
    // The executor of the async functions, made once and not timed.
    let runtime = asked
        .cases
        .contains(&Case::SmallAsync)
        .then(|| tokio::runtime::Builder::new_multi_thread().build())
        .transpose();
    let runtime = match runtime {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("could not start a Tokio runtime: {error}");
            return ExitCode::FAILURE;
        }
    };
    let spawner = runtime.as_ref().map(spawner_of);
    let mut rows = Vec::new();
    for &case in &asked.cases {
        let tokens: &[u64] = if case.is_small() {
            &SMALL_TOKENS
        } else if case.carried().is_some() {
            &CARRYING_TOKENS
        } else if case.is_under_way() {
            &UNDER_WAY
        } else if case == Case::BatchAmount {
            &TIMES
        } else if case == Case::BatchTokens {
            &TIMES_OF_TOKENS
        } else if case.stepped().is_some() {
            &ONE_TOKEN
        } else {
            &asked.tokens
        };
        for &tokens in tokens {
            let spawner = spawner.as_ref().filter(|_| case == Case::SmallAsync);
            let row = measure(case, tokens, asked.repeats, asked.runs, spawner);
            print_row(&row);
            rows.push(row);
        }
    }
    print_small_net_costs(&small_net_costs(&rows));
    if let Some(path) = asked.json {
        let path = from_invocation(&path);
        if let Err(error) = std::fs::write(&path, json(&setting, asked.repeats, &rows)) {
            eprintln!("could not write {}: {error}", path.display());
            return ExitCode::FAILURE;
        }
        println!("\nwritten to {}", path.display());
    }
    ExitCode::SUCCESS
}

/// A relative path read from the folder `just bench` was started in, which
/// it names in `INVOCATION_DIRECTORY`, rather than from the package's
/// folder, where `cargo bench` runs the program.
fn from_invocation(path: &str) -> PathBuf {
    let path = Path::new(path);
    match std::env::var_os("INVOCATION_DIRECTORY") {
        Some(folder) if path.is_relative() => Path::new(&folder).join(path),
        _ => path.to_path_buf(),
    }
}
