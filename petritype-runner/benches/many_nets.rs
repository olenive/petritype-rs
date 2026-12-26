//! The many-nets benchmark: what a call on one net costs beside the many
//! others its place holds.
//!
//! A program that keeps many nets as the tokens of one place, a game's or a
//! simulation's, reaches them one at a time. What it pays for each call
//! should be what the call does, whatever the count of nets beside the one
//! it reaches. The net and the cases are described in
//! `dev-docs/BENCHMARK.md`, under "One net among many".
//!
//! It sits in this crate, rather than beside the firing benchmark, because
//! half its cases go through a [`Host`].
//!
//! `just bench-many-nets` runs it in release mode and prints a table of
//! nanoseconds per call; `--case NAME` runs one case, `--served WAY` one way
//! (`no`, `alone` or `watched`), `--nets N` one count of nets, `--calls C`
//! sets the calls of each sample and `--repeats R` how many samples are
//! timed: for a profile, one case repeated for long enough to sample.

use std::hint::black_box;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use petritype::{
    Lent, Nested, Net, NetBuilder, PlaceId, PlaceRef, Stepping, TakeArc, TokenId, TransitionId,
};
use petritype_runner::Host;

/// The counts of nets measured unless `--nets` names one.
const NETS: [usize; 2] = [3, 3000];
/// The calls timed in each sample unless `--calls` says otherwise.
const CALLS: usize = 300;
/// Samples made and not timed before the timed ones.
const WARM_UP: usize = 2;
/// Samples timed for each row unless `--repeats` says otherwise.
const REPEATS: usize = 11;

/// A token that carries one net, as a program's own type does.
struct Carrier {
    name: String,
    net: Net,
}

impl std::fmt::Debug for Carrier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.name)
    }
}

impl Nested for Carrier {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![(&self.name, &self.net)]
    }

    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        vec![(&self.name, &mut self.net)]
    }
}

/// What one call does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Case {
    Reach,
    Change,
    FireInside,
    Read,
    Put,
    Remove,
    Fire,
    FireAny,
    Move,
}

impl Case {
    const ALL: [Case; 9] = [
        Case::Reach,
        Case::Change,
        Case::FireInside,
        Case::Read,
        Case::Put,
        Case::Remove,
        Case::Fire,
        Case::FireAny,
        Case::Move,
    ];

    fn name(self) -> &'static str {
        match self {
            Case::Reach => "reach",
            Case::Change => "change",
            Case::FireInside => "fire-inside",
            Case::Read => "read",
            Case::Put => "put",
            Case::Remove => "remove",
            Case::Fire => "fire",
            Case::FireAny => "fire-any",
            Case::Move => "move",
        }
    }

    fn what(self) -> &'static str {
        match self {
            Case::Reach => "a scope on one net that changes nothing",
            Case::Change => "a scope that puts a token in and removes it",
            Case::FireInside => "a scope that puts a token in and fires on it",
            Case::Read => "reading a token's net",
            Case::Put => "a new net put into the place",
            Case::Remove => "a net removed from the place",
            Case::Fire => "a named fire of the outer net, of a number",
            Case::FireAny => "an unnamed fire of the outer net, of a number",
            Case::Move => "a named fire that takes a net and passes it back",
        }
    }
}

/// How the outer net is held.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Served {
    /// The program's own `Net`.
    No,
    /// Served through a [`Host`] nobody listens to.
    Alone,
    /// Served through a [`Host`] a viewer listens to.
    Watched,
}

impl Served {
    const ALL: [Served; 3] = [Served::No, Served::Alone, Served::Watched];

    fn name(self) -> &'static str {
        match self {
            Served::No => "no",
            Served::Alone => "alone",
            Served::Watched => "watched",
        }
    }
}

/// The outer net, as it is held.
enum Holder {
    Own(Box<Net>),
    Served(Box<Host>),
}

impl Holder {
    fn change<R>(&mut self, change: impl FnOnce(&mut Net) -> R) -> R {
        match self {
            Holder::Own(net) => change(net),
            Holder::Served(host) => {
                let (result, lines) = host.change(change);
                black_box(lines);
                result
            }
        }
    }

    fn net(&self) -> &Net {
        match self {
            Holder::Own(net) => net,
            Holder::Served(host) => host.net(),
        }
    }
}

/// The net of a carrier: `In`, its port, and `Work`, which takes a number
/// from it and puts it nowhere.
fn carried() -> Net {
    let mut b = NetBuilder::new();
    let into = b.place::<u32>("In");
    b.port(into);
    b.transition(
        "Work",
        (TakeArc::new(into).named("number"),),
        (),
        |_: Lent<u32>| {},
    )
    .inline();
    b.build().expect("the carried net builds")
}

fn carrier(number: usize) -> Carrier {
    Carrier {
        name: format!("n{number}"),
        net: carried(),
    }
}

/// The outer net, holding `count` carriers in `Nets`, and `calls` numbers in
/// `Numbers` and in `Moves`.
struct World {
    holder: Holder,
    nets: PlaceRef<Carrier>,
    tick: TransitionId,
    go_round: TransitionId,
    tokens: Vec<TokenId>,
}

fn world(count: usize, calls: usize, case: Case, served: Served) -> World {
    let mut b = NetBuilder::new();
    let nets = b.place_nested::<Carrier>("Nets");
    let numbers = b.place::<u32>("Numbers");
    let moves = b.place::<u32>("Moves");
    b.stepping(nets, Stepping::TakeTurns);
    b.port(nets);
    b.exposed();
    // Two more than are timed, which the unnamed fires begin with.
    let calls = u32::try_from(calls + 2).expect("a few calls");
    if matches!(case, Case::Fire | Case::FireAny) {
        b.seed(numbers, 0..calls);
    }
    if case == Case::Move {
        b.seed(moves, 0..calls);
    }
    let tick = b
        .transition(
            "Tick",
            (TakeArc::new(numbers).named("number"),),
            (),
            |_: Lent<u32>| {},
        )
        .inline()
        .id();
    let go_round = b
        .transition(
            "Go round",
            (
                TakeArc::new(moves).named("move"),
                TakeArc::new(nets).named("net"),
            ),
            (nets.named("net").passing_on("net"),),
            |_: Lent<u32>, net: Lent<Carrier>| (net.pass_on(),),
        )
        .inline()
        .id();
    let mut net = b.build().expect("the outer net builds");
    let tokens = (0..count)
        .map(|number| net.put(nets, carrier(number)))
        .collect();
    let holder = match served {
        Served::No => Holder::Own(Box::new(net)),
        Served::Alone | Served::Watched => {
            let mut host = Host::new("world", net);
            host.set_listening(served == Served::Watched);
            Holder::Served(Box::new(host))
        }
    };
    World {
        holder,
        nets,
        tick,
        go_round,
        tokens,
    }
}

/// `within` of the net of the token `token` of `nets`, reached by a scope.
fn reach<R>(net: &mut Net, nets: PlaceId, token: TokenId, within: impl FnOnce(&mut Net) -> R) -> R {
    net.nested_scope(nets, token, |inner| within(inner[0].1))
        .expect("nothing holds the net")
}

/// One sample: how long `calls` calls of `case` took, on a fresh outer net of
/// `count` carriers, each call timed by itself, since some undo it between.
/// The calls go over the nets in turn, in steps that reach every part of the
/// place.
fn sample(case: Case, served: Served, count: usize, calls: usize) -> Duration {
    let mut world = world(count, calls, case, served);
    let nets = world.nets;
    let mut elapsed = Duration::ZERO;
    // What the first call after a build works out once is not timed.
    let first = world.tokens[0];
    world
        .holder
        .change(|net| reach(net, nets.id(), first, put_and_remove));
    if case == Case::FireAny {
        // Its own turn, and then one that first asks every net inside.
        for _ in 0..2 {
            world.holder.change(|net| net.fire(None)).expect("Tick");
        }
    }
    let mut at = 0;
    for call in 0..calls {
        at = (at + 1009) % world.tokens.len();
        let token = world.tokens[at];
        let holder = &mut world.holder;
        match case {
            Case::Reach => {
                let started = Instant::now();
                black_box(
                    holder.change(|net| reach(net, nets.id(), token, |net| net.counts().landed)),
                );
                elapsed += started.elapsed();
            }
            Case::Change => {
                let started = Instant::now();
                holder.change(|net| reach(net, nets.id(), token, put_and_remove));
                elapsed += started.elapsed();
            }
            Case::FireInside => {
                let started = Instant::now();
                let landed = holder.change(|net| {
                    reach(net, nets.id(), token, |net| {
                        let into = net.place_ref::<u32>("In").expect("In");
                        net.put(into, 7);
                        let work = net.transition_named("Work").expect("Work");
                        let fired = net.fire(work).expect("nothing refuses it");
                        fired.is_some_and(|firing| {
                            firing.outcome().is_some_and(|outcome| outcome.landed())
                        })
                    })
                });
                elapsed += started.elapsed();
                assert!(landed, "it fired inside");
            }
            Case::Read => {
                let started = Instant::now();
                let inside = holder.net().nested(nets.id(), token);
                black_box(inside.map(|nets| nets[0].1.counts().landed));
                elapsed += started.elapsed();
            }
            Case::Put | Case::Remove => {
                let new = carrier(count + call);
                let started = Instant::now();
                let put = holder.change(|net| net.put(nets, new));
                if case == Case::Put {
                    elapsed += started.elapsed();
                }
                let started = Instant::now();
                holder
                    .change(|net| net.remove(nets.id(), token))
                    .expect("a net to remove");
                if case == Case::Remove {
                    elapsed += started.elapsed();
                }
                world.tokens[at] = put;
            }
            Case::Fire | Case::FireAny | Case::Move => {
                let named = match case {
                    Case::Fire => Some(world.tick),
                    Case::Move => Some(world.go_round),
                    _ => None,
                };
                let started = Instant::now();
                let fired = holder.change(|net| net.fire(named)).expect("not refused");
                elapsed += started.elapsed();
                assert!(
                    fired.is_some_and(|firing| firing
                        .outcome()
                        .is_some_and(|outcome| outcome.landed())),
                    "it fired"
                );
            }
        }
    }
    assert_eq!(world.holder.net().count(nets.id()), count, "{case:?}: Nets");
    elapsed
}

/// A put and a remove in the net reached: a change, and the same marking
/// after.
fn put_and_remove(net: &mut Net) {
    let into = net.place_ref::<u32>("In").expect("In");
    let put = net.put(into, 7);
    net.remove(into.id(), put).expect("the token just put");
}

/// The median of the nanoseconds a call took, over `repeats` samples.
fn measure(case: Case, served: Served, count: usize, calls: usize, repeats: usize) -> f64 {
    for _ in 0..WARM_UP {
        sample(case, served, count, calls);
    }
    let mut samples: Vec<f64> = (0..repeats)
        .map(|_| sample(case, served, count, calls).as_nanos() as f64 / calls as f64)
        .collect();
    samples.sort_by(f64::total_cmp);
    samples[samples.len() / 2]
}

/// What the command line asked for.
struct Asked {
    cases: Vec<Case>,
    served: Vec<Served>,
    nets: Vec<usize>,
    calls: usize,
    repeats: usize,
}

const USAGE: &str = "usage: many_nets [--case NAME] [--served WAY] [--nets N] [--calls C] [--repeats R]\n\
     cases: reach, change, fire-inside, read, put, remove, fire, fire-any, move\n\
     ways: no, alone, watched\n\
     N, C and R are at least 1";

fn asked(arguments: impl IntoIterator<Item = String>) -> Result<Asked, String> {
    let mut asked = Asked {
        cases: Case::ALL.to_vec(),
        served: Served::ALL.to_vec(),
        nets: NETS.to_vec(),
        calls: CALLS,
        repeats: REPEATS,
    };
    let mut arguments = arguments.into_iter();
    while let Some(argument) = arguments.next() {
        // What `cargo bench` adds for a benchmark without a harness.
        if argument == "--bench" {
            continue;
        }
        let value = arguments
            .next()
            .ok_or_else(|| format!("{argument} needs a value"))?;
        let number = || match value.parse::<usize>() {
            Ok(number) if number >= 1 => Ok(number),
            _ => Err(format!("{argument} {value}: a number, 1 or more")),
        };
        match argument.as_str() {
            "--case" => {
                let case = Case::ALL.into_iter().find(|case| case.name() == value);
                asked.cases = vec![case.ok_or_else(|| format!("no case {value:?}"))?];
            }
            "--served" => {
                let served = Served::ALL.into_iter().find(|way| way.name() == value);
                asked.served = vec![served.ok_or_else(|| format!("no way {value:?}"))?];
            }
            "--nets" => asked.nets = vec![number()?],
            "--calls" => asked.calls = number()?,
            "--repeats" => asked.repeats = number()?,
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
    println!(
        "petritype many-nets benchmark: nanoseconds per call, the median of {} samples of {} \
         calls after {WARM_UP} not timed",
        asked.repeats, asked.calls
    );
    println!();
    print!(
        "{:<12} {:<50} {:<8}",
        "case", "what one call does", "served"
    );
    for nets in &asked.nets {
        print!(" {:>12}", format!("{nets} nets"));
    }
    println!();
    for &case in &asked.cases {
        for &served in &asked.served {
            // Reading goes through no change, so it is one case served or
            // not.
            if case == Case::Read && served != Served::No && asked.served.len() > 1 {
                continue;
            }
            print!(
                "{:<12} {:<50} {:<8}",
                case.name(),
                case.what(),
                served.name()
            );
            for &nets in &asked.nets {
                let each = measure(case, served, nets, asked.calls, asked.repeats);
                print!(" {each:>12.0}");
            }
            println!();
        }
    }
    ExitCode::SUCCESS
}
