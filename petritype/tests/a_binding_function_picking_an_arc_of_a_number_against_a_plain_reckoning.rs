//! A binding function that picks the tokens of an arc of a number at random
//! among its candidates, held to a plain reckoning (`rules/enabling.md` 16
//! to 20, `places.md` 11 to 13).
//!
//! `T` takes `k` tokens from `A` along `p`, which its binding function
//! picks; optionally one token along `x`, which the engine picks, from `A`
//! itself or from `X`, through a filter; and optionally all from `D` along
//! `d`, left to the default. A guard may refuse some of `p`'s picks. It
//! puts a new token into `C`, which has a capacity, for `x`, then passes
//! `p` and `d` on there. `A` and `D` may keep a minimum. The function picks
//! exactly `k` of its candidates, in an order of its own, or says nothing
//! can move, by a seed and what it is handed alone, so the reckoning asks
//! it the same.
//!
//! The reckoning tries the engine's choices for `x` oldest first; for each,
//! it hands the function the tokens of `A` its filter accepts that `x` did
//! not take, with the level of `A` as `x` leaves it, unless they are fewer
//! than `k`; then the guard, the minimum of `A` and the room in `C` judge
//! the answer, never cutting it; then `d` takes the oldest tokens that fit
//! beside it. The first choice that passes is the binding. The engine and
//! the reckoning must agree, firing after firing, on whether `T` is
//! enabled, on what holds it back, and on every place's tokens. The cases
//! are drawn from a seeded sequence, so that they repeat.

use petritype::{
    BindingFunction, Candidates, Filter, Guard, Lent, Level, Net, NetBuilder, NotEnabledReason,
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

/// `k` of `candidates` at random, in a random order, or `None`: by `seed`
/// and what the function is handed alone, its candidates and the figures of
/// their place's level.
fn pick(seed: u64, candidates: &[u32], level: &Figures, k: usize) -> Option<Vec<u32>> {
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
    let mut chooser = Seeded(hash | 1);
    if chooser.chance(15) {
        return None;
    }
    let mut chosen = candidates.to_vec();
    for at in (1..chosen.len()).rev() {
        let other = usize::try_from(chooser.below(at as u64 + 1)).unwrap_or(0);
        chosen.swap(at, other);
    }
    chosen.truncate(k);
    Some(chosen)
}

fn even(token: &u32) -> bool {
    token.is_multiple_of(2)
}

fn small(token: &u32) -> bool {
    !token.is_multiple_of(3)
}

fn lucky(p: &[u32]) -> bool {
    !p.iter().sum::<u32>().is_multiple_of(3)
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
    k: u32,
    x: XOn,
    xs: Vec<u32>,
    d: bool,
    ds: Vec<u32>,
    c: Vec<u32>,
    capacity: u32,
    a_minimum: u32,
    d_minimum: u32,
    filtered: bool,
    guarded: bool,
    seed: u64,
}

fn shape(random: &mut Seeded) -> Shape {
    let x = match random.below(3) {
        0 => XOn::None,
        1 => XOn::A,
        _ => XOn::X,
    };
    let count = |random: &mut Seeded, most: u64| u32::try_from(random.below(most + 1)).unwrap_or(0);
    let a = 10..10 + count(random, 7);
    let k = 1 + count(random, 2);
    let xs = 30..30 + count(random, 3);
    let d = random.chance(50);
    let ds = 50..50 + count(random, 4);
    let c = 70..70 + count(random, 3);
    Shape {
        a: a.collect(),
        k,
        x,
        xs: if x == XOn::X {
            xs.collect()
        } else {
            Vec::new()
        },
        d,
        ds: ds.collect(),
        c: c.collect(),
        capacity: 4 + count(random, 5),
        a_minimum: count(random, 2),
        d_minimum: count(random, 1),
        filtered: random.chance(50),
        guarded: random.chance(50),
        seed: random.next(),
    }
}

struct Built {
    net: Net,
    t: TransitionId,
    places: [PlaceRef<u32>; 4],
}

/// A closure as a binding function of one arc it decides alone.
fn deciding<F>(f: F) -> F
where
    F: for<'a> Fn(Candidates<'a, u32>) -> Option<(Vec<&'a u32>,)>,
{
    f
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
    let (seed, k) = (shape.seed, shape.k as usize);
    let chooses = BindingFunction::function(
        "chooses",
        ("p",),
        ("p",),
        deciding(move |handed: Candidates<'_, u32>| {
            let values: Vec<u32> = handed.iter().map(|token| **token).collect();
            let chosen = pick(seed, &values, &figures(handed.level()), k)?;
            Some((chosen
                .iter()
                .map(|token| handed[values.iter().position(|value| value == token).unwrap_or(0)])
                .collect(),))
        }),
    );
    let mut arc_p = TakeArc::new(a).list_of(shape.k);
    if shape.filtered {
        arc_p = arc_p.filter(Filter::function("even", even));
    }
    let arc_p = arc_p.named("p");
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
            (arc_p,),
            (c.named("from_p").passing_on("p"),),
            move |p: Vec<Lent<u32>>| (pass(p),),
        ),
        (None, true) => b.transition(
            "T",
            (arc_p, ResetArc::new(d).named("d")),
            (
                c.named("from_p").passing_on("p"),
                c.named("from_d").passing_on("d"),
            ),
            move |p: Vec<Lent<u32>>, d: Vec<Lent<u32>>| (pass(p), pass(d)),
        ),
        (Some(on), false) => b.transition(
            "T",
            (arc_p, arc_x(on)),
            (c.named("for_x"), c.named("from_p").passing_on("p")),
            move |p: Vec<Lent<u32>>, x: Lent<u32>| (100 + *x, pass(p)),
        ),
        (Some(on), true) => b.transition(
            "T",
            (arc_p, arc_x(on), ResetArc::new(d).named("d")),
            (
                c.named("for_x"),
                c.named("from_p").passing_on("p"),
                c.named("from_d").passing_on("d"),
            ),
            move |p: Vec<Lent<u32>>, x: Lent<u32>, d: Vec<Lent<u32>>| (100 + *x, pass(p), pass(d)),
        ),
    };
    t.inline().binding_function(chooses);
    if shape.guarded {
        t.guard(Guard::function("lucky", ("p",), |p: &[&u32]| {
            lucky(&p.iter().map(|token| **token).collect::<Vec<_>>())
        }));
    }
    let t = t.id();
    Built {
        net: b.build().expect("the net builds"),
        t,
        places: [a, x, d, c],
    }
}

/// What a place's limit holds `T` back by: the limit, the arc and the
/// place, by name.
type Held = (&'static str, String, String);

/// The tokens of a binding of `T`: of `p`, `x` and `d`.
type Binding = (Vec<u32>, Option<u32>, Vec<u32>);

/// The binding the rules give `T` at `marking` (A, X, D, C), the tokens of
/// `p`, `x` and `d`; and, where there is none, what holds it back by a
/// place's limit, if anything.
fn reckoned(shape: &Shape, marking: &[Vec<u32>; 4]) -> (Option<Binding>, Option<Held>) {
    let [a_place, x_place, d_place, c_place] = marking;
    let k = shape.k as usize;
    let choices: Vec<Option<u32>> = match shape.x {
        XOn::None => vec![None],
        XOn::A => a_place.iter().copied().filter(small).map(Some).collect(),
        XOn::X => x_place.iter().copied().filter(small).map(Some).collect(),
    };
    let room = i64::from(shape.capacity) - c_place.len() as i64;
    let first_output = if shape.x == XOn::None {
        "from_p"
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
        if candidates.len() < k {
            continue;
        }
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
        let Some(mut p) = pick(shape.seed, &candidates, &level, k) else {
            continue;
        };
        p.sort_by_key(|token| a_place.iter().position(|value| value == token));
        if shape.guarded && !lucky(&p) {
            continue;
        }
        let took_a = k as i64 + i64::from(shape.x == XOn::A);
        let fixed = k as i64 + i64::from(shape.x != XOn::None);
        let why = if a_place.len() as i64 - took_a < minimum {
            Some(("minimum", "p".to_owned(), "A".to_owned()))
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
        let d = if shape.d {
            let bound = (d_place.len() as i64 - i64::from(shape.d_minimum))
                .max(0)
                .min(room - fixed)
                .max(0);
            d_place[..usize::try_from(bound).unwrap_or(0)].to_vec()
        } else {
            Vec::new()
        };
        return (Some((p, x, d)), None);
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
        NotEnabledReason::KeepsMinimum { arc, name, .. } => Some(("minimum", arc, name)),
        NotEnabledReason::NoRoom { arc, name, .. } => Some(("room", arc, name)),
        other => panic!("held back by {other:?}"),
    }
}

#[test]
fn a_binding_function_picking_an_arc_of_a_number_at_random_meets_the_reckoning() {
    let mut random = Seeded(0x5eed_b1d1_0000_0002);
    let (mut fired, mut held_seen) = (0, 0);
    for case in 0..400 {
        let shape = shape(&mut random);
        let mut built = build(&shape);
        for firing in 0..6 {
            let before = marking(&built);
            let (binding, held) = reckoned(&shape, &before);
            let told = built.net.transition_status(built.t).expect("T");
            let context = format!("case {case}, firing {firing}: {shape:?}, {before:?}");
            assert_eq!(told.enabled, binding.is_some(), "{context}");
            assert!(
                !told.binding_failed && !told.waiting_for_free_token,
                "{context}"
            );
            let Some((p, x, d)) = binding else {
                held_seen += usize::from(held.is_some());
                assert_eq!(held_back(told.held_back), held, "{context}");
                break;
            };
            built.net.fire(built.t).expect("T fires");
            fired += 1;
            let after = marking(&built);
            let mut c = before[3].clone();
            c.extend(x.map(|x| 100 + x));
            c.extend(p.iter().copied());
            c.extend(d.iter().copied());
            assert_eq!(after[3], c, "{context}");
            let a_left: Vec<u32> = before[0]
                .iter()
                .copied()
                .filter(|token| !p.contains(token) && !(shape.x == XOn::A && Some(*token) == x))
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
    assert!(
        fired > 100 && held_seen > 20,
        "the cases fire, and are held back, often enough to say something: {fired}, {held_seen}"
    );
}
