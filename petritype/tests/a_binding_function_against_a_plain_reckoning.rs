//! A binding function that picks at random among its candidates, held to a
//! plain reckoning of the limits (`rules/enabling.md` 16 to 20,
//! `places.md` 11 to 13).
//!
//! `T` takes all from `A` along `a`, at least `least`, which its binding
//! function decides, and at most `most`, each limit a number or a net
//! parameter; optionally one token along `x`, which the engine
//! picks, from `A` itself or from `X`, through a filter; and optionally all
//! from `D` along `d`, left to the default. It puts a new token into `C`,
//! which has a capacity, for `x`, and passes `a` and `d` on into it. `A`
//! and `D` may keep a minimum. The function picks a subset of its
//! candidates, in an order of its own, or says nothing can move, by a seed
//! and what it is handed alone, the arc's limits among it, so the reckoning asks it the same.
//!
//! The reckoning tries the engine's choices for `x` oldest first; for each,
//! it hands the function the tokens of `A` its filter accepts that `x` did
//! not take, with the level of `A` as `x` leaves it, unless they are fewer
//! than `least`, and judges the answer: below `least` is no binding, a take
//! above `most` holds `T` back, or is cut to its first tokens where the
//! function is given with `cut_to_limits`; a take that would leave `A` below its minimum or a firing with no room in `C`
//! is held back, never cut; then `d` takes the oldest tokens that fit
//! beside the answer. The first choice
//! that passes is the binding. The engine and the reckoning must agree,
//! firing after firing, on whether `T` is enabled, on what holds it back,
//! and on every place's tokens. The cases are drawn from a seeded
//! sequence, so that they repeat.

use petritype::{
    BindingFunction, Candidates, Filter, Lent, Level, Net, NetBuilder, NotEnabledReason, Parameter,
    PlaceRef, ResetArc, TakeArc, TransitionId,
};

/// A pseudo-random sequence, seeded, so that the cases repeat.
struct Seeded(u64);

impl Seeded {
    fn next(&mut self) -> u64 {
        // xorshift64*
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn chance(&mut self, in_hundred: u64) -> bool {
        self.below(100) < in_hundred
    }
}

/// The figures of a level, in the order the rules name them.
type Figures = [Option<i64>; 7];

fn figures(level: &Level<i64>) -> Figures {
    [
        Some(level.amount),
        Some(level.out),
        Some(level.coming),
        Some(level.minimum),
        level.capacity,
        Some(level.available),
        level.room,
    ]
}

/// The limits of an arc, its least and its most.
type Limits = (u32, Option<u32>);

/// A sequence seeded by `seed` and what the function is handed alone: its
/// candidates, the figures of their place's level and the arc's limits.
fn chooser(seed: u64, candidates: &[u32], level: &Figures, limits: Limits) -> Seeded {
    // FNV-1a over everything handed.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |value: u64| {
        for byte in value.to_le_bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    };
    mix(seed);
    mix(candidates.len() as u64);
    for &token in candidates {
        mix(u64::from(token));
    }
    for figure in level {
        mix(figure.map_or(u64::MAX, i64::cast_unsigned));
    }
    mix(u64::from(limits.0));
    mix(limits.1.map_or(u64::MAX, u64::from));
    Seeded(hash | 1)
}

/// A random subset of `candidates`, in a random order, or `None`: by
/// `seed` and what the function is handed alone.
fn pick(seed: u64, candidates: &[u32], level: &Figures, limits: Limits) -> Option<Vec<u32>> {
    let mut chooser = chooser(seed, candidates, level, limits);
    if chooser.chance(15) {
        return None;
    }
    let mut chosen: Vec<u32> = candidates
        .iter()
        .copied()
        .filter(|_| chooser.chance(60))
        .collect();
    for at in (1..chosen.len()).rev() {
        let other = usize::try_from(chooser.below(at as u64 + 1)).unwrap_or(0);
        chosen.swap(at, other);
    }
    Some(chosen)
}

fn even(token: &u32) -> bool {
    token.is_multiple_of(2)
}

fn small(token: &u32) -> bool {
    !token.is_multiple_of(3)
}

/// Where `x` takes from, if it is there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum XOn {
    None,
    A,
    X,
}

#[derive(Debug, Clone)]
struct Shape {
    a: Vec<u32>,
    x: XOn,
    xs: Vec<u32>,
    d: bool,
    ds: Vec<u32>,
    c: Vec<u32>,
    capacity: u32,
    a_minimum: u32,
    d_minimum: u32,
    /// The limits of `a`, and whether each is a net parameter.
    limits: Limits,
    parameters: bool,
    /// The most of `d`.
    d_most: Option<u32>,
    /// Whether the answer is cut to the limits.
    cut: bool,
    filtered: bool,
    seed: u64,
}

fn shape(random: &mut Seeded) -> Shape {
    let x = match random.below(3) {
        0 => XOn::None,
        1 => XOn::A,
        _ => XOn::X,
    };
    let count = |random: &mut Seeded, most: u64| u32::try_from(random.below(most + 1)).unwrap_or(0);
    let a = 10..10 + count(random, 6);
    let xs = 30..30 + count(random, 3);
    let d = random.chance(50);
    let ds = 50..50 + count(random, 4);
    let c = 70..70 + count(random, 3);
    Shape {
        a: a.collect(),
        x,
        xs: if x == XOn::X {
            xs.collect()
        } else {
            Vec::new()
        },
        d,
        ds: ds.collect(),
        c: c.collect(),
        capacity: 3 + count(random, 5),
        a_minimum: count(random, 2),
        d_minimum: count(random, 1),
        limits: {
            let least = count(random, 2);
            let most = random.chance(60).then(|| least.max(1) + count(random, 2));
            (least, most)
        },
        parameters: random.chance(50),
        d_most: random.chance(40).then(|| 1 + count(random, 2)),
        cut: random.chance(50),
        filtered: random.chance(50),
        seed: random.next(),
    }
}

struct Built {
    net: Net,
    t: TransitionId,
    places: [PlaceRef<u32>; 4],
}

fn build(shape: &Shape) -> Built {
    let mut b = NetBuilder::new();
    let a = b.place::<u32>("A");
    let x = b.place::<u32>("X");
    let d = b.place::<u32>("D");
    let c = b.place::<u32>("C");
    b.minimum(a, shape.a_minimum);
    b.minimum(d, shape.d_minimum);
    b.capacity(c, shape.capacity);
    b.seed(a, shape.a.iter().copied());
    b.seed(x, shape.xs.iter().copied());
    b.seed(d, shape.ds.iter().copied());
    b.seed(c, shape.c.iter().copied());
    let seed = shape.seed;
    let chooses = deciding(move |handed: Candidates<'_, u32>| {
        let values: Vec<u32> = handed.iter().map(|token| **token).collect();
        let limits = (handed.at_least, handed.at_most);
        let chosen = pick(seed, &values, &figures(handed.level()), limits)?;
        Some((chosen
            .iter()
            .map(|token| handed[values.iter().position(|value| value == token).unwrap_or(0)])
            .collect(),))
    });
    let chooses = if shape.cut {
        BindingFunction::cut_to_limits("chooses", ("a",), ("a",), chooses)
    } else {
        BindingFunction::function("chooses", ("a",), ("a",), chooses)
    };
    let (least, most) = shape.limits;
    let mut arc_a = ResetArc::new(a);
    if shape.parameters {
        b.param("few", least);
        arc_a = arc_a.at_least(Parameter::named("few"));
        if let Some(most) = most {
            b.param("load", most);
            arc_a = arc_a.at_most(Parameter::named("load"));
        }
    } else {
        arc_a = arc_a.at_least(least);
        if let Some(most) = most {
            arc_a = arc_a.at_most(most);
        }
    }
    let arc_d = || match shape.d_most {
        Some(most) => ResetArc::new(d).at_most(most).named("d"),
        None => ResetArc::new(d).named("d"),
    };
    if shape.filtered {
        arc_a = arc_a.filter(Filter::function("even", even));
    }
    let arc_a = arc_a.named("a");
    let arc_x = |place: PlaceRef<u32>| {
        TakeArc::new(place)
            .filter(Filter::function("small", small))
            .named("x")
    };
    let pass = |tokens: Vec<Lent<u32>>| tokens.into_iter().map(Lent::pass_on).collect::<Vec<_>>();
    let x_place = match shape.x {
        XOn::A => Some(a),
        XOn::X => Some(x),
        XOn::None => None,
    };
    let mut t = match (x_place, shape.d) {
        (None, false) => b.transition(
            "T",
            (arc_a,),
            (c.named("from_a").passing_on("a"),),
            move |a: Vec<Lent<u32>>| (pass(a),),
        ),
        (None, true) => b.transition(
            "T",
            (arc_a, arc_d()),
            (
                c.named("from_a").passing_on("a"),
                c.named("from_d").passing_on("d"),
            ),
            move |a: Vec<Lent<u32>>, d: Vec<Lent<u32>>| (pass(a), pass(d)),
        ),
        (Some(on), false) => b.transition(
            "T",
            (arc_a, arc_x(on)),
            (c.named("for_x"), c.named("from_a").passing_on("a")),
            move |a: Vec<Lent<u32>>, x: Lent<u32>| (100 + *x, pass(a)),
        ),
        (Some(on), true) => b.transition(
            "T",
            (arc_a, arc_x(on), arc_d()),
            (
                c.named("for_x"),
                c.named("from_a").passing_on("a"),
                c.named("from_d").passing_on("d"),
            ),
            move |a: Vec<Lent<u32>>, x: Lent<u32>, d: Vec<Lent<u32>>| (100 + *x, pass(a), pass(d)),
        ),
    };
    t.inline().binding_function(chooses);
    let t = t.id();
    Built {
        net: b.build().expect("the net builds"),
        t,
        places: [a, x, d, c],
    }
}

/// A closure as a binding function of one arc it decides alone.
fn deciding<F>(f: F) -> F
where
    F: for<'a> Fn(Candidates<'a, u32>) -> Option<(Vec<&'a u32>,)>,
{
    f
}

/// What a place's limit holds `T` back by: the limit, the arc and the
/// place, by name.
type Held = (&'static str, String, String);

/// The tokens of a binding of `T`: of `a`, `x` and `d`.
type Binding = (Vec<u32>, Option<u32>, Vec<u32>);

/// The binding the rules give `T` at `marking` (A, X, D, C), the tokens of
/// `a`, `x` and `d`; and, where there is none, what holds it back by a
/// place's limit, if anything.
fn reckoned(shape: &Shape, marking: &[Vec<u32>; 4]) -> (Option<Binding>, Option<Held>) {
    let [a_place, x_place, d_place, c_place] = marking;
    let choices: Vec<Option<u32>> = match shape.x {
        XOn::None => vec![None],
        XOn::A => a_place.iter().copied().filter(small).map(Some).collect(),
        XOn::X => x_place.iter().copied().filter(small).map(Some).collect(),
    };
    let room = i64::from(shape.capacity) - c_place.len() as i64;
    let first_output = if shape.x == XOn::None {
        "from_a"
    } else {
        "for_x"
    };
    let mut held = None;
    let mut unlimited_seen = false;
    for x in choices {
        let left: Vec<u32> = a_place
            .iter()
            .copied()
            .filter(|token| !(shape.x == XOn::A && Some(*token) == x))
            .collect();
        let candidates: Vec<u32> = left
            .iter()
            .copied()
            .filter(|token| !shape.filtered || even(token))
            .collect();
        let amount = left.len() as i64;
        let minimum = i64::from(shape.a_minimum);
        // A place with no capacity, nothing out or coming.
        let level = [
            Some(amount),
            Some(0),
            Some(0),
            Some(minimum),
            None,
            Some((amount - minimum).max(0)),
            None,
        ];
        if candidates.len() < shape.limits.0 as usize {
            // No answer could be enough: it is not asked.
            continue;
        }
        let Some(mut answer) = pick(shape.seed, &candidates, &level, shape.limits) else {
            continue;
        };
        let most = shape.limits.1.map_or(usize::MAX, |most| most as usize);
        if shape.cut {
            answer.truncate(most);
        }
        if answer.len() < shape.limits.0 as usize {
            continue;
        }
        let took_a = answer.len() as i64 + i64::from(shape.x == XOn::A);
        let fixed = answer.len() as i64 + i64::from(shape.x != XOn::None);
        let why = if answer.len() > most {
            Some(("at_most", "a".to_owned(), "A".to_owned()))
        } else if took_a > 0 && a_place.len() as i64 - took_a < minimum {
            Some((
                "minimum",
                if answer.is_empty() { "x" } else { "a" }.to_owned(),
                "A".to_owned(),
            ))
        } else if fixed > room {
            Some(("room", first_output.to_owned(), "C".to_owned()))
        } else {
            None
        };
        if why.is_some() {
            if !unlimited_seen {
                held = why;
                unlimited_seen = true;
            }
            continue;
        }
        let mut a: Vec<u32> = answer;
        a.sort_by_key(|token| a_place.iter().position(|value| value == token));
        let d = if shape.d {
            let bound = (d_place.len() as i64 - i64::from(shape.d_minimum))
                .max(0)
                .min(room - fixed)
                .max(0)
                .min(shape.d_most.map_or(i64::MAX, i64::from));
            d_place[..usize::try_from(bound).unwrap_or(0)].to_vec()
        } else {
            Vec::new()
        };
        return (Some((a, x, d)), None);
    }
    (None, held)
}

fn marking(built: &Built) -> [Vec<u32>; 4] {
    built.places.map(|place| {
        built
            .net
            .tokens(place.id())
            .map(|(id, _)| *built.net.token::<u32>(place.id(), id).unwrap())
            .collect()
    })
}

fn held_back(reason: Option<NotEnabledReason>) -> Option<Held> {
    match reason? {
        NotEnabledReason::AtMost { arc, name, .. } => Some(("at_most", arc, name)),
        NotEnabledReason::KeepsMinimum { arc, name, .. } => Some(("minimum", arc, name)),
        NotEnabledReason::NoRoom { arc, name, .. } => Some(("room", arc, name)),
        other => panic!("held back by {other:?}"),
    }
}

#[test]
fn a_binding_function_picking_at_random_meets_the_reckoning() {
    let mut random = Seeded(0x5eed_b1d1_0000_0001);
    for case in 0..400 {
        let shape = shape(&mut random);
        let mut built = build(&shape);
        for firing in 0..6 {
            let before = marking(&built);
            let (binding, held) = reckoned(&shape, &before);
            let told = built.net.transition_status(built.t).expect("T");
            let context = format!("case {case}, firing {firing}: {shape:?}, {before:?}");
            assert_eq!(told.enabled, binding.is_some(), "{context}");
            assert!(!told.binding_failed, "{context}");
            let Some((a, x, d)) = binding else {
                assert_eq!(held_back(told.held_back), held, "{context}");
                break;
            };
            built.net.fire(built.t).expect("T fires");
            let after = marking(&built);
            let mut c = before[3].clone();
            c.extend(x.map(|x| 100 + x));
            c.extend(a.iter().copied());
            c.extend(d.iter().copied());
            assert_eq!(after[3], c, "{context}");
            let a_left: Vec<u32> = before[0]
                .iter()
                .copied()
                .filter(|token| !a.contains(token) && !(shape.x == XOn::A && Some(*token) == x))
                .collect();
            assert_eq!(after[0], a_left, "{context}");
            let x_left: Vec<u32> = before[1]
                .iter()
                .copied()
                .filter(|token| Some(*token) != x)
                .collect();
            assert_eq!(after[1], x_left, "{context}");
            let d_left: Vec<u32> = before[2]
                .iter()
                .copied()
                .filter(|token| !d.contains(token))
                .collect();
            assert_eq!(after[2], d_left, "{context}");
        }
    }
}
