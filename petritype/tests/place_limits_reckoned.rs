//! The engine's answers on nets with place limits, against a plain reckoning
//! of the rules: on many small random nets with capacities and minimums,
//! arcs of a number and of every token, filters, a reset arc's over all
//! among them, output arcs of every kind of count, firings reserved, in flight, landing and failing, and writes
//! from outside, every transition's standing (enabled, its enabling degree),
//! every place's holding, the tokens each firing takes, the room it reserves
//! and what it leaves behind are what the rules say, and no place goes over
//! its capacity or, once it has reached it, under its minimum. Any input
//! arcs may share a place, a reset taking what the take leaves and a read
//! arc holding the token it reads, in use to every arc that takes, so that a
//! transition may be enabled and wait for it. Output arcs may share a place,
//! one passing on a token beside new ones, a firing needing room for the sum
//! of their mosts there and a reset arc its share of it. A net is refused at
//! build exactly where the rules say: an arc that no firing could meet, its
//! transition never enabled, and the net drawn again.
//! Likewise for an arc that takes a bus,
//! a token carrying a net, and reaches a place there with a capacity or
//! none: which bus it takes and how many riders beside it, the room it
//! reserves in that bus and what it leaves behind, every bus's holding, and
//! why the transition is held back.

use std::collections::{HashMap, HashSet, VecDeque};
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use petritype::control::Value;
use petritype::{
    AskFiring, BuildError, Filter, Firing, FiringId, FiringInfo, Launch, LeftBehind, Lent, Limit,
    Net, NetBuilder, NetError, NetId, NotEnabledReason, Outcome, PassOn, PathStep, PlaceId,
    PlaceRef, Reach, ReadArc, ResetArc, RoomReserved, TakeArc, TokenId, TransitionId,
};

/// The firings whose functions may return: each transition function waits
/// until the test lets its firing go, so that no firing lands before the
/// test lands it.
#[derive(Clone, Default)]
struct Release(Arc<(Mutex<HashSet<FiringId>>, Condvar)>);

impl Release {
    fn let_go(&self, firing: FiringId) {
        let (set, changed) = &*self.0;
        set.lock().unwrap().insert(firing);
        changed.notify_all();
    }

    fn wait_for(&self, firing: FiringId) {
        let (set, changed) = &*self.0;
        let guard = set.lock().unwrap();
        let (_guard, timeout) = changed
            .wait_timeout_while(guard, Duration::from_secs(20), |set| !set.contains(&firing))
            .unwrap();
        assert!(!timeout.timed_out(), "never let go");
    }
}

/// A pseudo-random sequence, seeded, so that the cases repeat.
struct Seeded(u64);

impl Seeded {
    fn next(&mut self) -> u64 {
        // xorshift64
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn chance(&mut self, in_ten: u64) -> bool {
        self.below(10) < in_ten
    }

    /// One chance in two that leaves the sequence where it is, so that what
    /// is drawn after it stays the same.
    fn aside(&self) -> bool {
        self.0 >> 31 & 1 == 1
    }
}

#[derive(Debug)]
struct Broken;

impl std::fmt::Display for Broken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("broken")
    }
}

impl std::error::Error for Broken {}

fn odd(value: &u32) -> bool {
    value % 2 == 1
}

/// The odd tokens, as a filter over all is handed them.
fn odd_all<'a>(tokens: &[&'a u32]) -> Vec<&'a u32> {
    tokens.iter().copied().filter(|n| odd(n)).collect()
}

/// Whether a transition function fails, by the value of the token its arc
/// `a` took.
fn fails(a: u32) -> bool {
    a % 7 == 3
}

const PLACES: usize = 4;
const TRANSITIONS: usize = 3;

/// What every launching call here states: a thread for each firing the
/// auto-concurrency lets be in flight at once, up to two of each
/// transition, so that no launch waits for a thread.
const THREADS: Launch = Launch {
    threads: NonZeroUsize::new(2 * TRANSITIONS),
    wait: false,
};

/// What an output arc declares, and how many tokens the transition function
/// gives it.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Out {
    /// `count(n)`, and n given.
    Exactly(u32),
    /// `at_most(2)`, and one given.
    UpToTwo,
    /// `as_many_as("b")`, and as many given.
    AsB,
    /// `at_most_as_many_as("b")`, and half as many given.
    UpToB,
    /// `as_many_as("a")`: one.
    AsA,
}

impl Out {
    fn any(random: &mut Seeded) -> Out {
        match random.below(6) {
            0 => Out::Exactly(1),
            1 => Out::Exactly(2),
            2 => Out::UpToTwo,
            3 => Out::AsB,
            4 => Out::UpToB,
            _ => Out::AsA,
        }
    }

    /// The most it may carry, `b` the tokens arc `b` took.
    fn most(self, b: u32) -> u32 {
        match self {
            Out::Exactly(n) => n,
            Out::UpToTwo => 2,
            Out::AsB | Out::UpToB => b,
            Out::AsA => 1,
        }
    }

    /// How many the transition function gives it.
    fn given(self, b: u32) -> u32 {
        match self {
            Out::Exactly(n) => n,
            Out::UpToTwo | Out::AsA => 1,
            Out::AsB => b,
            Out::UpToB => b / 2,
        }
    }

    /// Whether its number follows arc `b`.
    fn follows_b(self) -> bool {
        matches!(self, Out::AsB | Out::UpToB)
    }

    /// The most it may carry where the build judges it: as many as an arc
    /// of every token at that arc's least.
    fn most_built(self, b: B) -> u32 {
        match (self, b) {
            (Out::AsB | Out::UpToB, B::All { at_least }) => at_least,
            (out, _) => out.most(2),
        }
    }
}

/// Arc `b`: two tokens, or every token with a least.
#[derive(Debug, Clone, Copy, PartialEq)]
enum B {
    Two,
    All { at_least: u32 },
}

#[derive(Debug, Clone)]
struct Shape {
    a: usize,
    a_odd: bool,
    b: usize,
    b_kind: B,
    b_odd: bool,
    /// Whether arc `b`, a reset arc, asks for the odd tokens through a
    /// filter over all, which is handed no token in use.
    b_over_all: bool,
    outs: [(usize, Out); 2],
    /// The place of `o2`, which passes on arc `a`'s token, at most one,
    /// and whether the transition function passes it on.
    q2: usize,
    pass_a: bool,
    /// The place of arc `c`, which reads one token, where there is one.
    c: Option<usize>,
    reserve: bool,
    auto_concurrency: u32,
}

impl Shape {
    /// The output arcs, `o0`, `o1` and `o2`, each with its place and its
    /// most, `b` the tokens arc `b` took.
    fn mosts(&self, b: u32) -> [(usize, u32); 3] {
        [
            (self.outs[0].0, self.outs[0].1.most(b)),
            (self.outs[1].0, self.outs[1].1.most(b)),
            (self.q2, 1),
        ]
    }

    /// The places its output arcs go into, each once, in the order of
    /// their first arcs.
    fn output_places(&self) -> Vec<usize> {
        let mut places = Vec::new();
        for q in [self.outs[0].0, self.outs[1].0, self.q2] {
            if !places.contains(&q) {
                places.push(q);
            }
        }
        places
    }
}

#[derive(Debug, Clone, Copy)]
struct Limits {
    capacity: Option<u32>,
    minimum: u32,
}

/// A firing as the reckoning keeps it.
struct Kept {
    firing: Firing,
    transition: usize,
    /// The tokens it took, by place.
    taken: Vec<(usize, u32)>,
    /// The room it holds, by place.
    room: Vec<(usize, u32)>,
    /// What it gives each output, or `None` where its transition function
    /// fails.
    gives: Option<[u32; 3]>,
    /// The token it reads, by value.
    read: Option<u32>,
    reserved: bool,
}

/// How many tokens an arc of every token left, in which place, and by
/// which limit.
type Left = (u32, usize, Limit);

/// One binding as the rules choose it: the positions arc `a` and arc `b`
/// take, and the room it reserves, by place.
#[derive(Debug, Clone, PartialEq)]
struct Bound {
    a: usize,
    b: Vec<usize>,
    c: Option<usize>,
    room: Vec<(usize, u32)>,
    /// For an arc of every token a limit bounds: how many it left, where,
    /// and which limit.
    left: Option<Left>,
}

struct Case {
    net: Net,
    release: Release,
    places: Vec<PlaceRef<u32>>,
    limits: Vec<Limits>,
    transitions: Vec<TransitionId>,
    shapes: Vec<Shape>,
    kept: Vec<Kept>,
    /// Whether each place has reached its minimum.
    reached: Vec<bool>,
    next: u32,
}

/// A net drawn: built, or refused at build as the rules say.
enum Drawn {
    Built(Box<Case>),
    /// A transition could never be enabled.
    NeverEnabled,
}

/// The first refusal the build owes the net, if any: by transition, each
/// arc a limit makes one no firing could meet, the input arcs, then the
/// output arcs one by one, and then the output arcs into one place
/// together, named by the first declared: the transition and the arc.
fn owed_refusal(shapes: &[Shape], limits: &[Limits]) -> Option<(usize, String)> {
    shapes.iter().enumerate().find_map(|(t, shape)| {
        // A take arc of `n`, or a reset arc of a least of `n`, leaves the
        // minimum, out of no more than the capacity.
        let takes_too_many = |place: usize, n: u32| {
            let Limits { capacity, minimum } = limits[place];
            capacity.is_some_and(|capacity| n + minimum > capacity)
        };
        let b_least = match shape.b_kind {
            B::Two => 2,
            B::All { at_least } => at_least,
        };
        // What arc `b` needs to take: its two, or its least, with arc `a`'s
        // one where they take from one place.
        let b_takes = b_least + u32::from(shape.a == shape.b);
        // Arc `c` reads one beside what the arcs before it take on its
        // place, and the place keeps the larger of the minimum and that one.
        let c_too_many = shape.c.is_some_and(|c| {
            let takes = u32::from(shape.a == c) + if shape.b == c { b_least } else { 0 };
            let Limits { capacity, minimum } = limits[c];
            takes > 0 && capacity.is_some_and(|capacity| takes + minimum.max(1) > capacity)
        });
        // A fixed count or most above the capacity has no room ever, as
        // many as an arc that takes a number being that number, and as many
        // as an arc of every token at least its least.
        let carries_too_many = |(place, out): (usize, Out)| {
            limits[place]
                .capacity
                .is_some_and(|capacity| out.most_built(shape.b_kind) > capacity)
        };
        // The output arcs into one place, together.
        let built = [
            (
                shape.outs[0].0,
                shape.outs[0].1.most_built(shape.b_kind),
                "o0",
            ),
            (
                shape.outs[1].0,
                shape.outs[1].1.most_built(shape.b_kind),
                "o1",
            ),
            (shape.q2, 1, "o2"),
        ];
        let together = shape.output_places().into_iter().find_map(|q| {
            let into: Vec<_> = built.iter().filter(|(at, _, _)| *at == q).collect();
            let sum: u32 = into.iter().map(|(_, most, _)| most).sum();
            (into.len() > 1 && limits[q].capacity.is_some_and(|capacity| sum > capacity))
                .then(|| into[0].2)
        });
        let arc = if takes_too_many(shape.a, 1) {
            "a"
        } else if takes_too_many(shape.b, b_takes) {
            "b"
        } else if c_too_many {
            "c"
        } else if carries_too_many(shape.outs[0]) {
            "o0"
        } else if carries_too_many(shape.outs[1]) {
            "o1"
        } else {
            together?
        };
        Some((t, arc.to_owned()))
    })
}

fn case(random: &mut Seeded) -> Drawn {
    let mut b = NetBuilder::new();
    b.exposed();
    let mut next = 1;
    let mut limits = Vec::new();
    let places: Vec<PlaceRef<u32>> = (0..PLACES)
        .map(|at| {
            let place = b.place::<u32>(format!("P{at}"));
            let capacity = random.chance(6).then(|| 1 + random.below(4) as u32);
            let mut minimum = if random.chance(5) {
                1 + random.below(2) as u32
            } else {
                0
            };
            if let Some(capacity) = capacity {
                minimum = minimum.min(capacity);
            }
            if let Some(capacity) = capacity {
                b.capacity(place, capacity);
            }
            if minimum > 0 {
                b.minimum(place, minimum);
            }
            let most = capacity.unwrap_or(5);
            let seeds = random.below(u64::from(most) + 1) as u32;
            b.seed(place, (0..seeds).map(|i| next + i));
            next += seeds;
            limits.push(Limits { capacity, minimum });
            place
        })
        .collect();
    let counter = Arc::new(AtomicU32::new(100_000));
    let release = Release::default();
    let mut shapes = Vec::new();
    let mut transitions = Vec::new();
    for index in 0..TRANSITIONS {
        let q0 = random.below(PLACES as u64) as usize;
        let q1 = (q0 + 1 + random.below(PLACES as u64 - 1) as usize) % PLACES;
        let shape = Shape {
            a: random.below(PLACES as u64) as usize,
            a_odd: random.chance(3),
            b: random.below(PLACES as u64) as usize,
            b_kind: if random.chance(5) {
                B::Two
            } else {
                B::All {
                    at_least: random.below(3) as u32,
                }
            },
            b_odd: random.chance(3),
            b_over_all: random.aside(),
            outs: [(q0, Out::any(random)), (q1, Out::any(random))],
            q2: random.below(PLACES as u64) as usize,
            pass_a: random.chance(5),
            c: random
                .chance(4)
                .then(|| random.below(PLACES as u64) as usize),
            reserve: random.chance(3),
            auto_concurrency: 1 + random.below(2) as u32,
        };
        let filtered = |arc: TakeArc<u32>, odd_only: bool| {
            if odd_only {
                arc.filter(Filter::function("odd", odd))
            } else {
                arc
            }
        };
        let a = filtered(TakeArc::new(places[shape.a]), shape.a_odd).named("a");
        let out = |(at, out): (usize, Out), name: &str| {
            let arc = places[at].named(name);
            match out {
                Out::Exactly(n) => arc.count(n),
                Out::UpToTwo => arc.at_most(2),
                Out::AsB => arc.as_many_as("b"),
                Out::UpToB => arc.at_most_as_many_as("b"),
                Out::AsA => arc.as_many_as("a"),
            }
        };
        let outputs = (
            out(shape.outs[0], "o0"),
            out(shape.outs[1], "o1"),
            places[shape.q2].named("o2").passing_on("a").at_least(0),
        );
        let gives = [shape.outs[0].1, shape.outs[1].1];
        let pass_a = shape.pass_a;
        let counter = Arc::clone(&counter);
        let held = release.clone();
        type Given = Result<(Vec<u32>, Vec<u32>, Vec<PassOn<u32>>), Broken>;
        let function = move |a: Lent<u32>, took: u32, firing: FiringInfo| -> Given {
            held.wait_for(firing.id());
            if fails(*a) {
                return Err(Broken);
            }
            let make = |out: Out| -> Vec<u32> {
                (0..out.given(took))
                    .map(|_| counter.fetch_add(1, Ordering::Relaxed))
                    .collect()
            };
            let passed = if pass_a {
                vec![a.pass_on()]
            } else {
                Vec::new()
            };
            Ok((make(gives[0]), make(gives[1]), passed))
        };
        let name = format!("T{index}");
        let b_arc = match shape.b_kind {
            B::Two => None,
            B::All { at_least } => {
                let arc = ResetArc::new(places[shape.b]).at_least(at_least);
                Some(match (shape.b_odd, shape.b_over_all) {
                    (false, _) => arc,
                    (true, false) => arc.filter(Filter::function("odd", odd)),
                    (true, true) => arc.filter_all("odd_all", odd_all),
                })
            }
        };
        let two = || {
            filtered(TakeArc::new(places[shape.b]), shape.b_odd)
                .list_of(2)
                .named("b")
        };
        let mut t = match (b_arc, shape.c) {
            (None, None) => b.transition(
                name,
                (a, two(), AskFiring),
                outputs,
                move |a: Lent<u32>, b: Vec<Lent<u32>>, firing: FiringInfo| {
                    function(a, b.len() as u32, firing)
                },
            ),
            (None, Some(c)) => b.transition(
                name,
                (a, two(), ReadArc::new(places[c]).named("c"), AskFiring),
                outputs,
                move |a: Lent<u32>, b: Vec<Lent<u32>>, _: &u32, firing: FiringInfo| {
                    function(a, b.len() as u32, firing)
                },
            ),
            (Some(arc), None) => b.transition(
                name,
                (a, arc.named("b"), AskFiring),
                outputs,
                move |a: Lent<u32>, b: Vec<Lent<u32>>, firing: FiringInfo| {
                    function(a, b.len() as u32, firing)
                },
            ),
            (Some(arc), Some(c)) => b.transition(
                name,
                (
                    a,
                    arc.named("b"),
                    ReadArc::new(places[c]).named("c"),
                    AskFiring,
                ),
                outputs,
                move |a: Lent<u32>, b: Vec<Lent<u32>>, _: &u32, firing: FiringInfo| {
                    function(a, b.len() as u32, firing)
                },
            ),
        };
        t.auto_concurrency(shape.auto_concurrency);
        if shape.reserve {
            t.waits_for_launch();
        }
        transitions.push(t.id());
        shapes.push(shape);
    }
    let built = b.build();
    let net = match (built, owed_refusal(&shapes, &limits)) {
        (Ok(net), None) => net,
        (
            Err(
                BuildError::InvalidCount {
                    transition, arc, ..
                }
                | BuildError::InvalidAtLeast {
                    transition, arc, ..
                }
                | BuildError::InvalidOutputCount {
                    transition, arc, ..
                },
            ),
            Some((t, owed)),
        ) if transition == format!("T{t}") && arc == owed => return Drawn::NeverEnabled,
        (built, owed) => panic!(
            "the build gave {:?} where the rules owe {owed:?}: {shapes:?} {limits:?}",
            built.map(drop)
        ),
    };
    let mut case = Case {
        net,
        release,
        places,
        limits,
        transitions,
        shapes,
        kept: Vec::new(),
        reached: vec![false; PLACES],
        next,
    };
    case.reached = (0..PLACES)
        .map(|p| case.present(p).len() as u32 >= case.limits[p].minimum)
        .collect();
    Drawn::Built(Box::new(case))
}

impl Case {
    fn present(&self, place: usize) -> Vec<u32> {
        self.net
            .tokens(self.places[place].id())
            .map(|(_, value)| *value.downcast_ref::<u32>().unwrap())
            .collect()
    }

    fn out(&self, place: usize) -> u32 {
        self.kept
            .iter()
            .flat_map(|kept| &kept.taken)
            .filter(|(at, _)| *at == place)
            .map(|(_, n)| n)
            .sum()
    }

    fn coming(&self, place: usize) -> u32 {
        self.kept
            .iter()
            .flat_map(|kept| &kept.room)
            .filter(|(at, _)| *at == place)
            .map(|(_, n)| n)
            .sum()
    }

    fn held(&self, place: usize) -> u32 {
        self.present(place).len() as u32 + self.out(place) + self.coming(place)
    }

    /// The room left in `place`, less `reserved` there; `None` for no
    /// capacity.
    fn room(&self, place: usize, reserved: &[(usize, u32)]) -> Option<u32> {
        let capacity = self.limits[place].capacity?;
        let set: u32 = reserved
            .iter()
            .filter(|(at, _)| *at == place)
            .map(|(_, n)| n)
            .sum();
        Some(
            capacity
                .saturating_sub(self.held(place))
                .saturating_sub(set),
        )
    }

    fn flights(&self, transition: usize) -> u32 {
        self.kept
            .iter()
            .filter(|kept| kept.transition == transition)
            .count() as u32
    }

    /// The tokens kept firings read, by value: in use to every arc that
    /// takes.
    fn in_use(&self) -> Vec<u32> {
        self.kept.iter().filter_map(|kept| kept.read).collect()
    }

    /// The binding of `transition` the rules choose, with the tokens at
    /// `aside` gone, the room at `reserved` held and the tokens of value
    /// `busy` in use to arcs that take: those an arc of a number passes
    /// over, and those a reset arc waits for. The arcs of a number choose in
    /// declaration order, going back where a later one, or the reset arc
    /// after them, finds nothing, or where a place lacks the room.
    fn binding(
        &self,
        transition: usize,
        aside: &[(usize, usize)],
        reserved: &[(usize, u32)],
        busy: &[u32],
    ) -> Option<Bound> {
        let shape = &self.shapes[transition];
        let marking: Vec<Vec<u32>> = (0..PLACES).map(|p| self.present(p)).collect();
        let free = |place: usize, odd_only: bool| -> Vec<usize> {
            (0..marking[place].len())
                .filter(|&at| !aside.contains(&(place, at)))
                .filter(|&at| !odd_only || odd(&marking[place][at]))
                .collect()
        };
        let free_to_take = |place: usize, odd_only: bool| -> Vec<usize> {
            free(place, odd_only)
                .into_iter()
                .filter(|&at| !busy.contains(&marking[place][at]))
                .collect()
        };
        let present = |place: usize| {
            marking[place].len() as u32 - aside.iter().filter(|(at, _)| *at == place).count() as u32
        };
        // The minimum of each place an arc of a number takes from.
        for (place, limits) in self.limits.iter().enumerate() {
            let mut taking = u32::from(shape.a == place);
            if shape.b == place && shape.b_kind == B::Two {
                taking += 2;
            }
            let minimum = limits.minimum;
            if taking > 0 && minimum > 0 && present(place) < minimum + taking {
                return None;
            }
        }
        // The most each other output arc into a place carries, beside those
        // whose number follows arc `b`.
        let beside = |q: usize| -> u32 {
            let others = shape
                .outs
                .iter()
                .filter(|&&(at, out)| at == q && !out.follows_b())
                .map(|&(_, out)| out.most(0))
                .sum::<u32>();
            others + u32::from(shape.q2 == q)
        };
        // Arc b's choice, given a's and c's, which it does not take.
        let choose_b = |chosen: &[(usize, usize)]| -> Option<(Vec<usize>, Option<Left>)> {
            let mine = |at: &usize| !chosen.contains(&(shape.b, *at));
            match shape.b_kind {
                B::Two => {
                    let candidates: Vec<usize> = free_to_take(shape.b, shape.b_odd)
                        .into_iter()
                        .filter(mine)
                        .collect();
                    (candidates.len() >= 2).then(|| (candidates[..2].to_vec(), None))
                }
                B::All { at_least } => {
                    // A filter over all is handed no token in use, so it
                    // waits while any token the other arcs leave is in use.
                    if shape.b_odd
                        && shape.b_over_all
                        && free(shape.b, false)
                            .into_iter()
                            .filter(mine)
                            .any(|at| busy.contains(&marking[shape.b][at]))
                    {
                        return None;
                    }
                    let mut candidates: Vec<usize> = free(shape.b, shape.b_odd)
                        .into_iter()
                        .filter(mine)
                        .collect();
                    let mut limit: Option<(u32, usize, Limit)> = None;
                    // The minimum is kept after arc `a` takes there too.
                    let minimum = self.limits[shape.b].minimum;
                    if minimum > 0 {
                        limit = Some((
                            present(shape.b)
                                .saturating_sub(minimum)
                                .saturating_sub(u32::from(shape.a == shape.b)),
                            shape.b,
                            Limit::Minimum,
                        ));
                    }
                    // The room in each place output arcs following it feed,
                    // with what arc `a` takes there, less what the others
                    // there carry, shared among those that follow it.
                    for q in shape.output_places() {
                        let along = shape
                            .outs
                            .iter()
                            .filter(|&&(at, out)| at == q && out.follows_b())
                            .count() as u32;
                        if along == 0 || q == shape.b {
                            continue;
                        }
                        let Some(room) = self.room(q, reserved) else {
                            continue;
                        };
                        let share =
                            (room + u32::from(shape.a == q)).saturating_sub(beside(q)) / along;
                        if limit.is_none_or(|(most, _, _)| share < most) {
                            limit = Some((share, q, Limit::Room));
                        }
                    }
                    let accepted = candidates.len() as u32;
                    if let Some((most, _, _)) = limit {
                        candidates.truncate(most as usize);
                    }
                    if (candidates.len() as u32) < at_least {
                        return None;
                    }
                    // It waits for a token it would take that is in use.
                    if candidates
                        .iter()
                        .any(|&at| busy.contains(&marking[shape.b][at]))
                    {
                        return None;
                    }
                    let left = limit.and_then(|(_, place, why)| {
                        let left = accepted - candidates.len() as u32;
                        (left > 0).then_some((left, place, why))
                    });
                    Some((candidates, left))
                }
            }
        };
        // Arc c reads a token no arc of the firing chose, in use or not.
        let read_candidates = |chosen: &[(usize, usize)]| -> Vec<Option<usize>> {
            match shape.c {
                None => vec![None],
                Some(c) => free(c, false)
                    .into_iter()
                    .filter(|at| !chosen.contains(&(c, *at)))
                    .map(Some)
                    .collect(),
            }
        };
        // Room for the sum of the mosts into each place, beyond what the
        // firing takes there, which arc `b` of every token takes by what the
        // others left it.
        let rooms = |took_b: u32| -> Option<Vec<(usize, u32)>> {
            let mut room = Vec::new();
            for q in shape.output_places() {
                let Some(left_room) = self.room(q, reserved) else {
                    continue;
                };
                let most: u32 = shape
                    .mosts(took_b)
                    .iter()
                    .filter(|(at, _)| *at == q)
                    .map(|(_, most)| most)
                    .sum();
                let taken = u32::from(shape.a == q) + if shape.b == q { took_b } else { 0 };
                let needs = most.saturating_sub(taken);
                if needs > left_room {
                    return None;
                }
                if needs > 0 {
                    room.push((q, needs));
                }
            }
            Some(room)
        };
        let (a, b, c, left, room) =
            free_to_take(shape.a, shape.a_odd)
                .into_iter()
                .find_map(|a| {
                    let chosen = [(shape.a, a)];
                    match shape.b_kind {
                        // Declared a, b, c: b chooses before c.
                        B::Two => {
                            let (b, left) = choose_b(&chosen)?;
                            let mut chosen = chosen.to_vec();
                            chosen.extend(b.iter().map(|&at| (shape.b, at)));
                            let c = read_candidates(&chosen).into_iter().next()?;
                            let room = rooms(b.len() as u32)?;
                            Some((a, b, c, left, room))
                        }
                        // A reset arc chooses after the arcs of a number.
                        B::All { .. } => read_candidates(&chosen).into_iter().find_map(|c| {
                            let mut with_c = chosen.to_vec();
                            with_c.extend(shape.c.zip(c));
                            let (b, left) = choose_b(&with_c)?;
                            let room = rooms(b.len() as u32)?;
                            Some((a, b, c, left, room))
                        }),
                    }
                })?;
        Some(Bound {
            a,
            b,
            c,
            room,
            left,
        })
    }

    fn enabled(&self, transition: usize) -> bool {
        self.flights(transition) < self.shapes[transition].auto_concurrency
            && self.binding(transition, &[], &[], &[]).is_some()
    }

    /// Whether it may launch now: enabled, and a binding that takes no
    /// token in use.
    fn launchable(&self, transition: usize) -> bool {
        self.enabled(transition) && self.binding(transition, &[], &[], &self.in_use()).is_some()
    }

    /// The firings that may launch at once: each found with what the earlier
    /// ones take set aside, their room reserved, and what they read in use.
    fn degree(&self, transition: usize) -> u32 {
        let room = self.shapes[transition]
            .auto_concurrency
            .saturating_sub(self.flights(transition));
        let (mut aside, mut reserved, mut busy) = (Vec::new(), Vec::new(), self.in_use());
        let mut degree = 0;
        while degree < room {
            let Some(bound) = self.binding(transition, &aside, &reserved, &busy) else {
                break;
            };
            degree += 1;
            let shape = &self.shapes[transition];
            aside.push((shape.a, bound.a));
            aside.extend(bound.b.iter().map(|&at| (shape.b, at)));
            reserved.extend(bound.room);
            if let (Some(c), Some(at)) = (shape.c, bound.c) {
                busy.push(self.present(c)[at]);
            }
        }
        degree
    }

    /// Every transition's standing and every place's holding, the engine's
    /// against the reckoning's, and the limits kept.
    fn check(&mut self, what: &str) {
        for place in 0..PLACES {
            let holding = self.net.holding(self.places[place].id());
            let present = self.present(place).len() as u32;
            let expected = (
                present,
                self.out(place),
                self.coming(place),
                self.held(place),
                self.room(place, &[]),
            );
            assert_eq!(
                (
                    holding.present,
                    holding.out,
                    holding.coming,
                    holding.held,
                    holding.room
                ),
                expected,
                "{what}: P{place}"
            );
            if let Some(capacity) = self.limits[place].capacity {
                assert!(
                    holding.held <= capacity,
                    "{what}: P{place} over its capacity"
                );
            }
            if self.reached[place] {
                assert!(
                    present >= self.limits[place].minimum,
                    "{what}: P{place} under its minimum"
                );
            }
            self.reached[place] |= present >= self.limits[place].minimum;
        }
        for transition in 0..TRANSITIONS {
            let id = self.transitions[transition];
            let status = self.net.transition_status(id).unwrap();
            assert_eq!(
                status.enabled,
                self.enabled(transition),
                "{what}: T{transition} {:?} {:?}",
                self.shapes[transition],
                self.limits
            );
            assert_eq!(
                status.enabling_degree,
                self.degree(transition),
                "{what}: T{transition} {:?} {:?}",
                self.shapes[transition],
                self.limits
            );
        }
    }

    /// Fires `transition`, launchable, and checks what it took, read,
    /// reserved and left behind: whether it reserved room, and whether it
    /// left tokens behind.
    fn fire(&mut self, transition: usize) -> (bool, bool) {
        let shape = self.shapes[transition].clone();
        let bound = self
            .binding(transition, &[], &[], &self.in_use())
            .expect("launchable");
        let marking: Vec<Vec<u32>> = (0..PLACES).map(|p| self.present(p)).collect();
        let a = marking[shape.a][bound.a];
        let b: Vec<u32> = bound.b.iter().map(|&at| marking[shape.b][at]).collect();
        let c: Option<u32> = shape.c.zip(bound.c).map(|(c, at)| marking[c][at]);
        let firing = self
            .net
            .fire_with(self.transitions[transition], THREADS)
            .expect("enabled")
            .expect("named");
        let (tokens, room, left) = if shape.reserve {
            let reserved = self.net.firings_reserved();
            let each = reserved
                .iter()
                .find(|each| each.firing == firing.id())
                .unwrap();
            (
                each.tokens.clone(),
                each.room_reserved.clone(),
                each.left_behind.clone(),
            )
        } else {
            let in_flight = self.net.firings_in_flight();
            let each = in_flight
                .iter()
                .find(|each| each.firing == firing.id())
                .unwrap();
            (
                each.tokens.clone(),
                each.room_reserved.clone(),
                each.left_behind.clone(),
            )
        };
        let value = |token: &petritype::InputToken| {
            *self
                .net
                .taken_token(token.place, token.id)
                .unwrap()
                .value::<u32>()
                .unwrap()
        };
        let took_a: Vec<u32> = tokens.iter().filter(|t| t.arc == 0).map(value).collect();
        let took_b: Vec<u32> = tokens.iter().filter(|t| t.arc == 1).map(value).collect();
        let read_c: Vec<u32> = tokens
            .iter()
            .filter(|t| t.arc == 2)
            .map(|token| *self.net.token::<u32>(token.place, token.id).unwrap())
            .collect();
        assert_eq!(
            (took_a, took_b, read_c),
            (vec![a], b.clone(), c.into_iter().collect::<Vec<_>>()),
            "T{transition} took and read"
        );
        let place_of = |id: PlaceId| self.places.iter().position(|p| p.id() == id).unwrap();
        let room_told: Vec<(usize, u32)> = room
            .iter()
            .map(|each| (place_of(each.place), each.room))
            .collect();
        assert_eq!(room_told, bound.room, "T{transition} reserved");
        let left_told: Vec<(u32, usize, Limit)> = left
            .iter()
            .map(|each| (each.left, place_of(each.place), each.limit))
            .collect();
        assert_eq!(
            left_told,
            bound.left.into_iter().collect::<Vec<_>>(),
            "left"
        );
        let mut taken = vec![(shape.a, 1)];
        if !b.is_empty() {
            taken.push((shape.b, b.len() as u32));
        }
        let took = b.len() as u32;
        let told = (!bound.room.is_empty(), bound.left.is_some());
        self.kept.push(Kept {
            firing,
            transition,
            taken,
            room: bound.room,
            gives: (!fails(a)).then(|| {
                [
                    shape.outs[0].1.given(took),
                    shape.outs[1].1.given(took),
                    u32::from(shape.pass_a),
                ]
            }),
            read: c,
            reserved: shape.reserve,
        });
        told
    }

    /// Lands the kept firing at `at`, launched first if reserved, and
    /// checks where its tokens went.
    fn land(&mut self, at: usize) {
        let mut kept = self.kept.remove(at);
        let before: Vec<usize> = (0..PLACES).map(|p| self.present(p).len()).collect();
        if kept.reserved {
            // Launched, it keeps what it holds: put back for the launch.
            kept.reserved = false;
            let firing = self
                .net
                .launch_with(kept.firing.id(), Value::None, THREADS)
                .unwrap();
            kept.firing = firing;
            self.kept.insert(at, kept);
            return;
        }
        self.release.let_go(kept.firing.id());
        let waited = self.net.wait(&[kept.firing]).unwrap();
        let mut after = before.clone();
        match (&kept.gives, waited[0].outcome()) {
            (Some(gives), Some(Outcome::Landed { .. })) => {
                let shape = &self.shapes[kept.transition];
                for (q, &n) in [shape.outs[0].0, shape.outs[1].0, shape.q2]
                    .iter()
                    .zip(gives)
                {
                    after[*q] += n as usize;
                }
            }
            (None, Some(Outcome::Failed(_))) => {
                for &(place, n) in &kept.taken {
                    after[place] += n as usize;
                }
            }
            (gives, outcome) => panic!("gives {gives:?}, but {outcome:?}"),
        }
        let now: Vec<usize> = (0..PLACES).map(|p| self.present(p).len()).collect();
        assert_eq!(now, after, "T{} landed", kept.transition);
    }

    /// A caller's put into `place`, refused exactly where there is no room.
    fn put(&mut self, place: usize) {
        let full = self.room(place, &[]) == Some(0);
        let value = self.next;
        self.next += 1;
        match self.net.try_put(self.places[place], value) {
            Ok(_) => assert!(!full, "P{place} took a token with no room"),
            Err(NetError::PlaceFull { .. }) => assert!(full, "P{place} refused with room"),
            Err(other) => panic!("{other:?}"),
        }
    }

    /// A caller's removal of the oldest token of `place`, refused exactly
    /// where it would leave fewer than the minimum, or where a firing reads
    /// it.
    fn remove(&mut self, place: usize) {
        let id = self.places[place].id();
        let Some((token, _)) = self.net.tokens(id).next() else {
            return;
        };
        let present = self.present(place);
        let read = self.in_use().contains(&present[0]);
        let keeps = present.len() as u32 - 1 < self.limits[place].minimum;
        match self.net.remove(id, token) {
            Ok(()) => assert!(
                !keeps && !read,
                "P{place} gave a token below its minimum or read"
            ),
            Err(NetError::BelowMinimum { .. }) => assert!(keeps, "P{place} refused above it"),
            Err(NetError::BeingRead { .. }) => assert!(read, "P{place} refused a token not read"),
            Err(other) => panic!("{other:?}"),
        }
    }
}

#[test]
fn the_engine_keeps_to_the_limits_as_a_plain_reckoning_does() {
    let mut random = Seeded(0x0000_11ac_e50f_be55);
    let (mut built, mut fired, mut landed, mut held_back, mut refused) = (0, 0, 0, 0, 0);
    let (mut with_room, mut left_behind, mut never_enabled, mut beside) = (0, 0, 0, 0);
    let (mut reads, mut waited, mut handed, mut shared_room) = (0, 0, 0, 0);
    for _ in 0..3000 {
        // A net the build refuses for a transition that could never be
        // enabled is drawn again.
        let mut drawn = case(&mut random);
        while let Drawn::NeverEnabled = drawn {
            never_enabled += 1;
            drawn = case(&mut random);
        }
        let Drawn::Built(mut case) = drawn else {
            continue;
        };
        built += 1;
        case.check("built");
        for step in 0..30 {
            let what = format!("step {step}");
            match random.below(10) {
                0..=3 => {
                    let enabled: Vec<usize> =
                        (0..TRANSITIONS).filter(|&t| case.enabled(t)).collect();
                    let transition = if !enabled.is_empty() && random.chance(7) {
                        enabled[random.below(enabled.len() as u64) as usize]
                    } else {
                        random.below(TRANSITIONS as u64) as usize
                    };
                    if case.launchable(transition) {
                        let shape = &case.shapes[transition];
                        beside += usize::from(
                            shape.a == shape.b && matches!(shape.b_kind, B::All { .. }),
                        );
                        reads += usize::from(shape.c.is_some());
                        let shared = shape.output_places().len() < 3;
                        let (room, left) = case.fire(transition);
                        with_room += usize::from(room);
                        shared_room += usize::from(room && shared);
                        left_behind += usize::from(left);
                        fired += 1;
                    } else if case.enabled(transition) {
                        waited += 1;
                        // Named by the first arc that holds a token in use: a
                        // token it would take, else, for a filter over all, one
                        // it would hand its filter.
                        let bound = case.binding(transition, &[], &[], &[]).expect("enabled");
                        let shape = &case.shapes[transition];
                        let busy = case.in_use();
                        let read =
                            |place: usize, at: usize| busy.contains(&case.present(place)[at]);
                        let takes =
                            read(shape.a, bound.a) || bound.b.iter().any(|&at| read(shape.b, at));
                        handed += usize::from(!takes);
                        let refusal = case.net.fire_with(case.transitions[transition], THREADS);
                        assert!(
                            matches!(
                                refusal,
                                Err(NetError::TokensBeingRead { takes: told, .. }) if told == takes
                            ),
                            "{what}: T{transition} {shape:?}, takes {takes}: {refusal:?}"
                        );
                    } else {
                        held_back += 1;
                        let refusal = case.net.fire_with(case.transitions[transition], THREADS);
                        assert!(
                            matches!(refusal, Err(NetError::NotEnabled { .. })),
                            "{refusal:?}"
                        );
                    }
                }
                4..=6 if !case.kept.is_empty() => {
                    let at = random.below(case.kept.len() as u64) as usize;
                    case.land(at);
                    landed += 1;
                }
                7 | 8 => {
                    let place = random.below(PLACES as u64) as usize;
                    let room = case.room(place, &[]);
                    case.put(place);
                    refused += usize::from(room == Some(0));
                }
                _ => {
                    let place = random.below(PLACES as u64) as usize;
                    case.remove(place);
                }
            }
            case.check(&what);
        }
        // Everything lands in the end, and the room is all given back.
        while !case.kept.is_empty() {
            case.land(0);
            case.check("draining");
        }
        for place in 0..PLACES {
            assert_eq!(case.coming(place), 0);
            assert_eq!(case.net.holding(case.places[place].id()).coming, 0);
        }
    }
    eprintln!(
        "{built} built, {never_enabled} never enabled, {fired} fired, {with_room} with room, \
         {left_behind} left behind, {landed} landed, {held_back} held back, {refused} refused, \
         {beside} beside a take, {reads} reading, {waited} waiting for a token read, \
         {handed} of them for one only a filter over all would be handed, \
         {shared_room} with room in a place two output arcs share"
    );
    // Enough of each that the comparison means something.
    assert!(built > 1500, "{built} nets built");
    assert!(
        never_enabled > 1000,
        "{never_enabled} nets refused for a transition never enabled"
    );
    assert!(fired > 2500, "{fired} firings");
    assert!(with_room > 1000, "{with_room} firings that reserved room");
    assert!(
        left_behind > 500,
        "{left_behind} arcs of every token held back"
    );
    assert!(beside > 200, "{beside} reset arcs beside a take fired");
    assert!(reads > 500, "{reads} firings that read");
    assert!(waited > 50, "{waited} transitions waiting for a token read");
    assert!(
        handed > 5,
        "{handed} waiting for a token read that only a filter over all would be handed"
    );
    assert!(
        shared_room > 200,
        "{shared_room} firings with room in a place two output arcs share"
    );
    assert!(landed > 2500, "{landed} landings and launches");
    assert!(held_back > 5000, "{held_back} transitions held back");
    assert!(refused > 1000, "{refused} puts refused");
}

// ----- Room in a carried net -------------------------------------------------------

/// What the arc that takes a bus reaches the bus's `Seats` with, and the arc
/// beside it that takes riders.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Entry {
    /// `passing_on("rider")`, beside a take arc of one rider, whom the
    /// transition function seats.
    Rider,
    /// `at_most(m)`, beside a take arc of one rider: the transition
    /// function seats up to m new tokens, and the rider is gone. For 0 the
    /// entry states a removal alone, `removes_at_most_any()`, and so puts
    /// none: it seats none and reserves nothing, so a full bus is taken.
    AtMost(u32),
    /// `passing_on("riders")`, beside a reset arc with the least `least`:
    /// the transition function seats every rider taken. With `own_least`,
    /// the entry declares a least of 0 of its own; with `riders_first`, the
    /// reset arc is declared before the bus arc.
    Every {
        least: u32,
        own_least: bool,
        riders_first: bool,
    },
}

impl Entry {
    /// The room a bus's `Seats` must have for the bus to be taken.
    fn needs(self) -> u32 {
        match self {
            Entry::Rider => 1,
            Entry::AtMost(most) => most,
            Entry::Every { least, .. } => least,
        }
    }

    /// The fewest riders a firing takes.
    fn fewest(self) -> u32 {
        match self {
            Entry::Rider | Entry::AtMost(_) => 1,
            Entry::Every { least, .. } => least,
        }
    }

    /// The positions of the riders' arc and of the bus arc.
    fn arcs(self) -> (usize, usize) {
        match self {
            Entry::Every {
                riders_first: false,
                ..
            } => (1, 0),
            _ => (0, 1),
        }
    }
}

/// A bus: `Seats`, a port, with `capacity` where given and `seated` tokens
/// in it.
fn bus(capacity: Option<u32>, seated: u32) -> Net {
    let mut b = NetBuilder::new();
    let seats = b.place::<String>("Seats");
    b.port(seats);
    if let Some(capacity) = capacity {
        b.capacity(seats, capacity);
    }
    b.seed(seats, (0..seated).map(|at| format!("seated {at}")));
    b.build().unwrap()
}

/// A capacity of 1 to 4 or none, and as many seated as it allows, up to 3
/// where there is none.
fn any_bus(random: &mut Seeded) -> (Option<u32>, u32) {
    let capacity = random.chance(7).then(|| 1 + random.below(4) as u32);
    let seated = random.below(u64::from(capacity.unwrap_or(3)) + 1) as u32;
    (capacity, seated)
}

/// The `Seats` of a bus.
fn seats(bus: &Net) -> PlaceId {
    bus.place_named("Seats").expect("a bus has seats")
}

/// Seats the riders taken in the bus, and passes the bus on.
fn seat_all(riders: Vec<Lent<String>>, bus: Lent<Net>) -> Result<(PassOn<Net>,), NetError> {
    let seats = bus.place_ref::<String>("Seats").expect("seats");
    for rider in riders {
        bus.net().put_lent(seats, rider)?;
    }
    Ok((bus.pass_on(),))
}

/// How many new tokens the transition function of `firing` seats where the
/// entry is `at_most(most)`.
fn puts(firing: FiringId, most: u32) -> u32 {
    (firing.get() % u64::from(most + 1)) as u32
}

/// A bus as the reckoning keeps it.
#[derive(Debug, Clone, Copy)]
struct Bus {
    capacity: Option<u32>,
    seated: u32,
    /// When it arrived at the stop: passed back on there, it keeps its
    /// place.
    arrival: usize,
}

/// A firing of `Board` as the reckoning keeps it.
struct Boarding {
    firing: Firing,
    /// The bus it took, and the bus's token in `Stop`.
    bus: NetId,
    token: TokenId,
    /// How many riders it took.
    riders: u32,
    /// The room it holds in the bus's `Seats`.
    room: u32,
    reserved: bool,
    /// The room it told it reserved, and what it told it left behind.
    told: (Vec<RoomReserved>, Vec<LeftBehind>),
}

/// A binding as the rules choose it: the bus, how many riders, the room it
/// reserves in the bus's `Seats`, and how many riders it leaves behind for
/// want of room there.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Choice {
    bus: NetId,
    riders: u32,
    room: u32,
    left: u32,
}

/// A stop: riders in `Queue`, buses in `Stop`, and `Board`, which takes
/// riders and a bus its arc reaches into and passes the bus back on to
/// `Stop`; with the reckoning beside it.
struct BusStop {
    net: Net,
    release: Release,
    queue: PlaceRef<String>,
    stop: PlaceRef<Net>,
    board: TransitionId,
    entry: Entry,
    auto_concurrency: u32,
    reserve: bool,
    /// The riders in `Queue`, oldest first.
    riders: VecDeque<String>,
    /// The buses in `Stop`, oldest first.
    order: Vec<NetId>,
    /// Every bus, at the stop or out.
    buses: HashMap<NetId, Bus>,
    boardings: Vec<Boarding>,
    /// The number of the next rider.
    next: u32,
}

/// What the runs met, so that the comparison means something.
#[derive(Default)]
struct Met {
    fired: usize,
    concurrent: usize,
    /// Firings that took a full bus, where the entry puts none.
    full_taken: usize,
    passed_over: usize,
    passed_over_for_the_least: usize,
    reserved_room: usize,
    left_behind: usize,
    no_room: usize,
    no_binding: usize,
    concurrency_reached: usize,
    launched: usize,
    landed: usize,
    unseated: usize,
}

impl BusStop {
    fn draw(random: &mut Seeded) -> BusStop {
        let entry = match random.below(3) {
            0 => Entry::Rider,
            1 => Entry::AtMost(random.below(4) as u32),
            _ => Entry::Every {
                least: random.below(3) as u32,
                own_least: random.chance(5),
                riders_first: random.chance(5),
            },
        };
        let auto_concurrency = 1 + random.below(2) as u32;
        let reserve = random.chance(3);
        let mut b = NetBuilder::new();
        let queue = b.place::<String>("Queue");
        let stop = b.place_nested::<Net>("Stop");
        b.exposed();
        let riders: VecDeque<String> = (0..random.below(6))
            .map(|at| format!("rider {at}"))
            .collect();
        b.seed(queue, riders.iter().cloned());
        let drawn: Vec<(Option<u32>, u32)> =
            (0..1 + random.below(4)).map(|_| any_bus(random)).collect();
        let nets: Vec<Net> = drawn
            .iter()
            .map(|&(capacity, seated)| bus(capacity, seated))
            .collect();
        let order: Vec<NetId> = nets.iter().map(Net::id).collect();
        let buses = order
            .iter()
            .zip(&drawn)
            .enumerate()
            .map(|(arrival, (&id, &(capacity, seated)))| {
                let bus = Bus {
                    capacity,
                    seated,
                    arrival,
                };
                (id, bus)
            })
            .collect();
        b.seed(stop, nets);
        let release = Release::default();
        let held = release.clone();
        let bus_arc = |reach: Reach| TakeArc::new(stop).reaching([reach]).named("bus");
        let back = (stop.named("bus").passing_on("bus"),);
        let mut t = match entry {
            Entry::Rider => b.transition(
                "Board",
                (
                    TakeArc::new(queue).named("rider"),
                    bus_arc(Reach::new("Seats").passing_on("rider")),
                    AskFiring,
                ),
                back,
                move |rider: Lent<String>, bus: Lent<Net>, firing: FiringInfo| {
                    held.wait_for(firing.id());
                    seat_all(vec![rider], bus)
                },
            ),
            Entry::AtMost(most) => b.transition(
                "Board",
                (
                    TakeArc::new(queue).named("rider"),
                    bus_arc(if most == 0 {
                        Reach::new("Seats").removes_at_most_any()
                    } else {
                        Reach::new("Seats").at_most(most)
                    }),
                    AskFiring,
                ),
                back,
                move |_: Lent<String>,
                      bus: Lent<Net>,
                      firing: FiringInfo|
                      -> Result<(PassOn<Net>,), NetError> {
                    held.wait_for(firing.id());
                    let seats = bus.place_ref::<String>("Seats").expect("seats");
                    for at in 0..puts(firing.id(), most) {
                        bus.net().put(seats, format!("new {at}"))?;
                    }
                    Ok((bus.pass_on(),))
                },
            ),
            Entry::Every {
                least,
                own_least,
                riders_first,
            } => {
                let reach = Reach::new("Seats").passing_on("riders");
                let reach = if own_least { reach.at_least(0) } else { reach };
                let riders = ResetArc::new(queue).at_least(least).named("riders");
                if riders_first {
                    b.transition(
                        "Board",
                        (riders, bus_arc(reach), AskFiring),
                        back,
                        move |riders: Vec<Lent<String>>, bus: Lent<Net>, firing: FiringInfo| {
                            held.wait_for(firing.id());
                            seat_all(riders, bus)
                        },
                    )
                } else {
                    b.transition(
                        "Board",
                        (bus_arc(reach), riders, AskFiring),
                        back,
                        move |bus: Lent<Net>, riders: Vec<Lent<String>>, firing: FiringInfo| {
                            held.wait_for(firing.id());
                            seat_all(riders, bus)
                        },
                    )
                }
            }
        };
        t.auto_concurrency(auto_concurrency);
        if reserve {
            t.waits_for_launch();
        }
        let board = t.id();
        BusStop {
            net: b.build().unwrap(),
            release,
            queue,
            stop,
            board,
            entry,
            auto_concurrency,
            reserve,
            next: riders.len() as u32,
            riders,
            order,
            buses,
            boardings: Vec::new(),
        }
    }

    /// The buses in `Stop`, oldest first: each one's token and net.
    fn at_stop(&self) -> Vec<(TokenId, NetId)> {
        self.net
            .tokens(self.stop.id())
            .map(|(token, _)| (token, self.bus_at(token).id()))
            .collect()
    }

    /// The net the token `token` in `Stop` carries.
    fn bus_at(&self, token: TokenId) -> &Net {
        self.net.nested(self.stop.id(), token).expect("a bus")[0].1
    }

    /// The token in `Stop` of the bus `bus`.
    fn token_of(&self, bus: NetId) -> TokenId {
        self.at_stop()
            .into_iter()
            .find(|&(_, net)| net == bus)
            .expect("at the stop")
            .0
    }

    /// The room in the `Seats` of `bus`, at the stop; `None` for no
    /// capacity.
    fn room(&self, bus: NetId) -> Option<u32> {
        let Bus {
            capacity, seated, ..
        } = self.buses[&bus];
        capacity.map(|capacity| capacity.saturating_sub(seated))
    }

    /// The firings of `Board` in flight or reserved.
    fn flights(&self) -> u32 {
        self.boardings.len() as u32
    }

    /// The binding the rules choose, with the buses `aside` and the `taken`
    /// oldest riders set aside: the oldest bus whose `Seats` has the room
    /// the entry needs, and the oldest riders, as many as the riders' arc
    /// takes, an arc of every rider no more than the room in that bus.
    fn choose(&self, aside: &[NetId], taken: u32) -> Option<Choice> {
        let free = self.riders.len() as u32 - taken;
        if free < self.entry.fewest() {
            return None;
        }
        let needs = self.entry.needs();
        let bus = self
            .order
            .iter()
            .copied()
            .filter(|bus| !aside.contains(bus))
            .find(|&bus| self.room(bus).is_none_or(|room| room >= needs))?;
        let room = self.room(bus);
        let (riders, most, left) = match self.entry {
            Entry::Rider => (1, 1, 0),
            Entry::AtMost(most) => (1, most, 0),
            Entry::Every { .. } => {
                let riders = room.map_or(free, |room| free.min(room));
                (riders, riders, free - riders)
            }
        };
        Some(Choice {
            bus,
            riders,
            room: if room.is_some() { most } else { 0 },
            left,
        })
    }

    fn enabled(&self) -> bool {
        self.flights() < self.auto_concurrency && self.choose(&[], 0).is_some()
    }

    /// The choice made again with what the earlier choices took set aside,
    /// up to the auto-concurrency less the firings in flight or reserved.
    fn degree(&self) -> u32 {
        let room = self.auto_concurrency - self.flights();
        let (mut aside, mut taken) = (Vec::new(), 0);
        let mut degree = 0;
        while degree < room {
            let Some(choice) = self.choose(&aside, taken) else {
                break;
            };
            degree += 1;
            aside.push(choice.bus);
            taken += choice.riders;
        }
        degree
    }

    /// Why `Board` is held back: its auto-concurrency reached; else, where
    /// there are riders enough and a bus, the room in the oldest bus, the
    /// one it would take were no room looked at; else no binding.
    fn why(&self) -> Option<NotEnabledReason> {
        if self.enabled() {
            return None;
        }
        if self.flights() == self.auto_concurrency {
            return Some(NotEnabledReason::AutoConcurrencyReached {
                auto_concurrency: self.auto_concurrency,
            });
        }
        let oldest = self
            .order
            .first()
            .filter(|_| self.riders.len() as u32 >= self.entry.fewest());
        let Some(&oldest) = oldest else {
            return Some(NotEnabledReason::NoBinding);
        };
        let token = self.token_of(oldest);
        Some(NotEnabledReason::NoRoomInCarriedNet {
            arc: "bus".into(),
            from: self.stop.id(),
            from_name: "Stop".into(),
            token,
            net: oldest,
            // A bus built by no template is named by its id.
            net_name: format!("{oldest:?}"),
            place: seats(self.bus_at(token)),
            name: "Seats".into(),
            room: self
                .room(oldest)
                .expect("a bus with no capacity has the room"),
            needs: self.entry.needs(),
        })
    }

    /// The present, out, coming, held and room of the `Seats` of `bus`, the
    /// firing that took it holding `coming` there.
    fn holding(&self, bus: NetId, coming: u32) -> (u32, u32, u32, u32, Option<u32>) {
        let Bus {
            capacity, seated, ..
        } = self.buses[&bus];
        let held = seated + coming;
        (
            seated,
            0,
            coming,
            held,
            capacity.map(|capacity| capacity.saturating_sub(held)),
        )
    }

    /// The riders waiting, the buses at the stop, every bus's `Seats`, at
    /// the stop or out, and the standing of `Board`: the engine's against
    /// the reckoning's.
    fn check(&self, what: &str) {
        let queue: Vec<String> = self
            .net
            .tokens(self.queue.id())
            .map(|(_, value)| value.downcast_ref::<String>().unwrap().clone())
            .collect();
        assert_eq!(queue, Vec::from(self.riders.clone()), "{what}: the queue");
        let at_stop = self.at_stop();
        let order: Vec<NetId> = at_stop.iter().map(|&(_, bus)| bus).collect();
        assert_eq!(order, self.order, "{what}: the buses at the stop");
        let told = |bus: &Net| {
            let holding = bus.holding(seats(bus));
            (
                holding.present,
                holding.out,
                holding.coming,
                holding.held,
                holding.room,
            )
        };
        for &(token, bus) in &at_stop {
            assert_eq!(
                told(self.bus_at(token)),
                self.holding(bus, 0),
                "{what}: {bus:?} at the stop"
            );
        }
        for boarding in &self.boardings {
            let taken = self
                .net
                .taken_token(self.stop.id(), boarding.token)
                .expect("out with its firing");
            let nets = taken.nested().expect("a bus");
            assert_eq!(nets[0].1.id(), boarding.bus, "{what}: the bus out");
            assert_eq!(
                told(nets[0].1),
                self.holding(boarding.bus, boarding.room),
                "{what}: {:?} out",
                boarding.bus
            );
        }
        let status = self.net.transition_status(self.board).unwrap();
        let standing = (
            status.enabled,
            status.enabling_degree,
            self.net.why_held_back(self.board),
        );
        assert_eq!(
            standing,
            (self.enabled(), self.degree(), self.why()),
            "{what}: {:?}, auto-concurrency {}",
            self.entry,
            self.auto_concurrency
        );
    }

    /// Fires `Board`, enabled, and checks the bus and riders it took, the
    /// room it reserved and what it left behind.
    fn fire(&mut self, met: &mut Met) {
        let choice = self.choose(&[], 0).expect("enabled");
        let token = self.token_of(choice.bus);
        let seats = seats(self.bus_at(token));
        met.passed_over += usize::from(choice.bus != self.order[0]);
        met.full_taken +=
            usize::from(self.entry == Entry::AtMost(0) && self.room(choice.bus) == Some(0));
        if let Entry::Every {
            least,
            own_least: true,
            ..
        } = self.entry
        {
            met.passed_over_for_the_least += usize::from(choice.bus != self.order[0] && least > 0);
        }
        met.concurrent += usize::from(!self.boardings.is_empty());
        let firing = self
            .net
            .fire_with(self.board, THREADS)
            .expect("enabled")
            .expect("named");
        assert_eq!(firing.is_reserved(), self.reserve);
        let (tokens, room, left) = if self.reserve {
            let each = self
                .net
                .firings_reserved()
                .into_iter()
                .find(|each| each.firing == firing.id())
                .unwrap();
            (each.tokens, each.room_reserved, each.left_behind)
        } else {
            let each = self
                .net
                .firings_in_flight()
                .into_iter()
                .find(|each| each.firing == firing.id())
                .unwrap();
            (each.tokens, each.room_reserved, each.left_behind)
        };
        let (riders_arc, bus_arc) = self.entry.arcs();
        let buses: Vec<(PlaceId, TokenId)> = tokens
            .iter()
            .filter(|each| each.arc == bus_arc)
            .map(|each| (each.place, each.id))
            .collect();
        assert_eq!(
            buses,
            [(self.stop.id(), token)],
            "{:?}: the bus",
            self.entry
        );
        let riders: Vec<String> = tokens
            .iter()
            .filter(|each| each.arc == riders_arc)
            .map(|each| {
                let taken = self.net.taken_token(self.queue.id(), each.id).unwrap();
                taken.value::<String>().unwrap().clone()
            })
            .collect();
        let owed: Vec<String> = self
            .riders
            .iter()
            .take(choice.riders as usize)
            .cloned()
            .collect();
        assert_eq!(riders, owed, "{:?}: the riders", self.entry);
        let path = vec![PathStep::Token {
            place: self.stop.id(),
            token,
            net: String::new(),
        }];
        let room_told: Vec<(PlaceId, u32, Vec<PathStep>)> = room
            .iter()
            .map(|each| (each.place, each.room, each.path.clone()))
            .collect();
        let room_owed = match choice.room {
            0 => Vec::new(),
            room => vec![(seats, room, path.clone())],
        };
        assert_eq!(room_told, room_owed, "{:?}: the room reserved", self.entry);
        let left_told: Vec<(&str, u32, PlaceId, Limit, Vec<PathStep>)> = left
            .iter()
            .map(|each| {
                let path = each.path.clone();
                (each.arc.as_str(), each.left, each.place, each.limit, path)
            })
            .collect();
        let left_owed = match choice.left {
            0 => Vec::new(),
            left => vec![("riders", left, seats, Limit::Room, path)],
        };
        assert_eq!(left_told, left_owed, "{:?}: left behind", self.entry);
        met.fired += 1;
        met.reserved_room += usize::from(!room.is_empty());
        met.left_behind += usize::from(!left.is_empty());
        self.order.retain(|&bus| bus != choice.bus);
        self.riders.drain(..choice.riders as usize);
        self.boardings.push(Boarding {
            firing,
            bus: choice.bus,
            token,
            riders: choice.riders,
            room: choice.room,
            reserved: self.reserve,
            told: (room, left),
        });
    }

    /// Fires `Board`, not enabled, and checks the refusal's reason.
    fn refuse(&mut self, met: &mut Met) {
        let why = self.why().expect("not enabled");
        match &why {
            NotEnabledReason::NoRoomInCarriedNet { .. } => met.no_room += 1,
            NotEnabledReason::NoBinding => met.no_binding += 1,
            NotEnabledReason::AutoConcurrencyReached { .. } => met.concurrency_reached += 1,
            other => unreachable!("the reckoning gives no {other:?}"),
        }
        match self.net.fire_with(self.board, THREADS) {
            Err(NetError::NotEnabled { reason, .. }) => assert_eq!(*reason, why),
            other => panic!("not enabled, not {other:?}"),
        }
    }

    /// Launches the reserved firing at `at`: it holds the bus and the room
    /// it held, and tells what it told.
    fn launch(&mut self, at: usize) {
        let boarding = &mut self.boardings[at];
        let firing = self
            .net
            .launch_with(boarding.firing.id(), Value::None, THREADS)
            .unwrap();
        let each = self
            .net
            .firings_in_flight()
            .into_iter()
            .find(|each| each.firing == firing.id())
            .unwrap();
        assert!(
            each.tokens
                .iter()
                .any(|taken| (taken.place, taken.id) == (self.stop.id(), boarding.token))
        );
        assert_eq!((each.room_reserved, each.left_behind), boarding.told);
        boarding.firing = firing;
        boarding.reserved = false;
    }

    /// Lets the transition function of the firing in flight at `at` go and
    /// lands it: the bus back at the stop in the place it had there, with
    /// what the function seated.
    fn land(&mut self, at: usize) {
        let boarding = self.boardings.remove(at);
        assert!(!boarding.reserved);
        let id = boarding.firing.id();
        self.release.let_go(id);
        let waited = self.net.wait(&[boarding.firing]).unwrap();
        assert!(
            matches!(waited[0].outcome(), Some(Outcome::Landed { .. })),
            "{:?}",
            waited[0].outcome()
        );
        let seated = match self.entry {
            Entry::AtMost(most) => puts(id, most),
            Entry::Rider | Entry::Every { .. } => boarding.riders,
        };
        let bus = self.buses.get_mut(&boarding.bus).unwrap();
        bus.seated += seated;
        let arrival = bus.arrival;
        let at = self
            .order
            .partition_point(|other| self.buses[other].arrival < arrival);
        self.order.insert(at, boarding.bus);
    }

    fn add_rider(&mut self) {
        let rider = format!("rider {}", self.next);
        self.next += 1;
        self.net.try_put(self.queue, rider.clone()).unwrap();
        self.riders.push_back(rider);
    }

    /// Takes the oldest seated token off the bus at `at` in `Stop`, from
    /// outside, through the outer net; false for a bus with none seated.
    fn unseat(&mut self, at: usize) -> bool {
        let bus = self.order[at];
        if self.buses[&bus].seated == 0 {
            return false;
        }
        let token = self.token_of(bus);
        let seats = seats(self.bus_at(token));
        self.net
            .nested_scope(self.stop.id(), token, |nets| {
                let (seated, _) = nets[0].1.tokens(seats).next().expect("seated");
                nets[0].1.remove(seats, seated)
            })
            .unwrap()
            .unwrap();
        self.buses.get_mut(&bus).unwrap().seated -= 1;
        true
    }

    fn add_bus(&mut self, random: &mut Seeded) {
        let (capacity, seated) = any_bus(random);
        let net = bus(capacity, seated);
        let id = net.id();
        self.net.try_put(self.stop, net).unwrap();
        self.order.push(id);
        let arrival = self.buses.len();
        let bus = Bus {
            capacity,
            seated,
            arrival,
        };
        self.buses.insert(id, bus);
    }
}

/// On many small random stops whose buses have a capacity at `Seats`, or
/// none, `Board` takes the oldest bus with the room its reach needs there,
/// passing over those without it, and a full one where the reach puts none; an arc of every rider takes no more than
/// the room in that bus, and tells the rest left behind; the firing reserves
/// the room in the bus until it lands; and the transition's standing, its
/// enabling degree, why it is held back and every bus's holding are what a
/// plain reckoning of the rules says.
#[test]
fn the_engine_keeps_to_the_room_in_carried_nets_as_a_plain_reckoning_does() {
    let mut random = Seeded(0x0000_5ea7_b0a2_d1e5);
    let mut met = Met::default();
    let stops = 2000;
    for _ in 0..stops {
        let mut stop = BusStop::draw(&mut random);
        stop.check("built");
        for step in 0..25 {
            let what = format!("step {step}");
            let (reserved, in_flight): (Vec<usize>, Vec<usize>) =
                (0..stop.boardings.len()).partition(|&at| stop.boardings[at].reserved);
            match random.below(20) {
                7 | 8 if !reserved.is_empty() => {
                    stop.launch(reserved[random.below(reserved.len() as u64) as usize]);
                    met.launched += 1;
                }
                9..=13 if !in_flight.is_empty() => {
                    stop.land(in_flight[random.below(in_flight.len() as u64) as usize]);
                    met.landed += 1;
                }
                14..=16 => stop.add_rider(),
                17 | 18 if !stop.order.is_empty() => {
                    let at = random.below(stop.order.len() as u64) as usize;
                    met.unseated += usize::from(stop.unseat(at));
                }
                19 => stop.add_bus(&mut random),
                _ if stop.enabled() => stop.fire(&mut met),
                _ => stop.refuse(&mut met),
            }
            stop.check(&what);
        }
        // Everything lands in the end, and the room is all given back.
        while !stop.boardings.is_empty() {
            if stop.boardings[0].reserved {
                stop.launch(0);
            }
            stop.land(0);
            stop.check("draining");
        }
        for (token, _) in stop.at_stop() {
            let bus = stop.bus_at(token);
            assert_eq!(bus.holding(seats(bus)).coming, 0);
        }
    }
    let Met {
        fired,
        concurrent,
        full_taken,
        passed_over,
        passed_over_for_the_least,
        reserved_room,
        left_behind,
        no_room,
        no_binding,
        concurrency_reached,
        launched,
        landed,
        unseated,
    } = met;
    eprintln!(
        "{stops} stops, {fired} fired, {concurrent} beside another, {full_taken} taking a full \
         bus, {passed_over} passing a bus over, {passed_over_for_the_least} for the reset arc's least alone, {reserved_room} \
         with room, {left_behind} left behind, {no_room} held back for room, {no_binding} with \
         no binding, {concurrency_reached} at the auto-concurrency, {launched} launched, \
         {landed} landed, {unseated} unseated"
    );
    // Enough of each that the comparison means something.
    assert!(fired > 4500, "{fired} firings");
    assert!(concurrent > 900, "{concurrent} firings beside another");
    assert!(
        full_taken > 90,
        "{full_taken} full buses taken where the reach puts none"
    );
    assert!(
        passed_over > 1300,
        "{passed_over} firings passing a bus over"
    );
    assert!(
        passed_over_for_the_least > 120,
        "{passed_over_for_the_least} passing a bus over for the reset arc's least alone"
    );
    assert!(
        reserved_room > 2000,
        "{reserved_room} firings that reserved room"
    );
    assert!(
        left_behind > 500,
        "{left_behind} reset arcs held to the room"
    );
    assert!(no_room > 2500, "{no_room} refusals for room in a bus");
    assert!(no_binding > 4000, "{no_binding} refusals for no binding");
    assert!(
        concurrency_reached > 4000,
        "{concurrency_reached} refusals at the auto-concurrency"
    );
    assert!(launched > 600, "{launched} launches");
    assert!(landed > 3500, "{landed} landings");
    assert!(unseated > 2000, "{unseated} tokens unseated");
}
