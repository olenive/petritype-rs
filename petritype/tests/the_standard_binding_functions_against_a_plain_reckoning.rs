//! The three standard binding functions held to a plain reckoning of the
//! limits (`rules/enabling.md` 16, 22, 23), and `as_much_as_fits` on a lone
//! arc of all held to the default.
//!
//! `T` takes all from `A` along `a` and all from `B` along `b`, each with a
//! least, declared `a` first or `b` first, and optionally one token along
//! `x` from `X`. It puts a new token into `C`, which has a capacity, for
//! `x`, passes `a` on into `C`, and `b` into `C` or into `E`, which has
//! none. `A` and `B` may keep a minimum. Its binding function is one of the
//! standard ones, deciding both arcs or one of them, the other left to the
//! default.
//!
//! The reckoning works out, from the room in `C` and the tokens above each
//! minimum, the most each arc may take beside what the others take, the
//! arcs not yet decided and the arc left to the default counted at their
//! leasts, and deals as each function says; the default arc then takes
//! what fits. The engine and the reckoning must agree, firing after
//! firing, on whether `T` is enabled, on every place's tokens, and, where
//! the function decides both arcs, on what holds it back. So a standard
//! function's answer always fits: it is never held back where a binding
//! exists. The cases are drawn from a seeded sequence, so that they repeat.

use petritype::{
    BindingFunction, Filter, Lent, Net, NetBuilder, NotEnabledReason, Parameter, PlaceRef,
    ResetArc, TakeArc, TransitionId,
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

    fn up_to(&mut self, most: u32) -> u32 {
        u32::try_from(self.below(u64::from(most) + 1)).unwrap_or(0)
    }

    fn chance(&mut self) -> bool {
        self.below(2) == 0
    }
}

fn even(token: &u32) -> bool {
    token.is_multiple_of(2)
}

const INFINITE: usize = 1_000_000_000;

/// The standard function a shape declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Function {
    AsMuchAsFitsA,
    AsMuchAsFitsB,
    DeclarationOrder,
    DeclarationOrderB,
    EvenShares,
    EvenSharesA,
}

const FUNCTIONS: [Function; 6] = [
    Function::AsMuchAsFitsA,
    Function::AsMuchAsFitsB,
    Function::DeclarationOrder,
    Function::DeclarationOrderB,
    Function::EvenShares,
    Function::EvenSharesA,
];

#[derive(Debug, Clone)]
struct Shape {
    a: Vec<u32>,
    b: Vec<u32>,
    xs: Vec<u32>,
    c: Vec<u32>,
    la: u32,
    lb: u32,
    x: bool,
    b_into_c: bool,
    capacity: u32,
    a_minimum: u32,
    b_minimum: u32,
    filtered: bool,
    b_first: bool,
    function: Function,
    least: Option<u32>,
    most: Option<u32>,
    parameters: bool,
}

fn shape(random: &mut Seeded) -> Shape {
    let (la, lb) = (random.up_to(2), random.up_to(2));
    let x = random.chance();
    let b_into_c = random.chance();
    let need = la + if b_into_c { lb } else { 0 } + u32::from(x);
    let function = FUNCTIONS[usize::try_from(random.below(6)).unwrap_or(0)];
    let decided_least = if function == Function::AsMuchAsFitsA {
        la
    } else {
        lb
    };
    let least = [None, Some(decided_least), Some(decided_least + 1)]
        [usize::try_from(random.below(3)).unwrap_or(0)];
    let floor = least.unwrap_or(decided_least).max(1);
    let c: Vec<u32> = (70..70 + random.up_to(3)).collect();
    Shape {
        a: (10..10 + random.up_to(6)).collect(),
        b: (50..50 + random.up_to(6)).collect(),
        xs: (30..30 + random.up_to(2)).collect(),
        la,
        lb,
        x,
        b_into_c,
        capacity: need.max(u32::try_from(c.len()).unwrap_or(0)).max(1) + random.up_to(6),
        c,
        a_minimum: random.up_to(2),
        b_minimum: random.up_to(1),
        filtered: random.chance(),
        b_first: random.chance(),
        function,
        least,
        most: [None, Some(floor), Some(floor + 2)][usize::try_from(random.below(3)).unwrap_or(0)],
        parameters: random.chance(),
    }
}

fn binding_of(shape: &Shape) -> BindingFunction {
    let bound = |value: Option<u32>, name: &str| {
        value.map(|value| {
            if shape.parameters {
                Parameter::named(name).into()
            } else {
                petritype::BindingBound::from(value)
            }
        })
    };
    let fits = |arc: &str| {
        let mut made = BindingFunction::as_much_as_fits(arc);
        if let Some(least) = bound(shape.least, "least") {
            made = made.least(least);
        }
        if let Some(most) = bound(shape.most, "most") {
            made = made.most(most);
        }
        BindingFunction::from(made)
    };
    match shape.function {
        Function::AsMuchAsFitsA => fits("a"),
        Function::AsMuchAsFitsB => fits("b"),
        Function::DeclarationOrder => BindingFunction::declaration_order(&[]),
        Function::DeclarationOrderB => BindingFunction::declaration_order(&["b"]),
        Function::EvenShares => BindingFunction::even_shares(&[]),
        Function::EvenSharesA => BindingFunction::even_shares(&["a"]),
    }
}

struct Built {
    net: Net,
    t: TransitionId,
    places: [PlaceRef<u32>; 5],
}

fn build(shape: &Shape, binding: Option<BindingFunction>) -> Built {
    let mut b = NetBuilder::new();
    let a = b.place::<u32>("A");
    let bb = b.place::<u32>("B");
    let x = b.place::<u32>("X");
    let c = b.place::<u32>("C");
    let e = b.place::<u32>("E");
    b.minimum(a, shape.a_minimum);
    b.minimum(bb, shape.b_minimum);
    b.capacity(c, shape.capacity);
    b.seed(a, shape.a.iter().copied());
    b.seed(bb, shape.b.iter().copied());
    b.seed(x, shape.xs.iter().copied());
    b.seed(c, shape.c.iter().copied());
    if shape.parameters {
        if let Some(least) = shape.least {
            b.param("least", least);
        }
        if let Some(most) = shape.most {
            b.param("most", most);
        }
    }
    let mut arc_a = ResetArc::new(a).at_least(shape.la);
    if shape.filtered {
        arc_a = arc_a.filter(Filter::function("even", even));
    }
    let arc_a = arc_a.named("a");
    let arc_b = ResetArc::new(bb).at_least(shape.lb).named("b");
    let b_into = if shape.b_into_c { c } else { e };
    let pass = |tokens: Vec<Lent<u32>>| tokens.into_iter().map(Lent::pass_on).collect::<Vec<_>>();
    let mut t = match (shape.b_first, shape.x) {
        (false, false) => b.transition(
            "T",
            (arc_a, arc_b),
            (
                c.named("from_a").passing_on("a"),
                b_into.named("from_b").passing_on("b"),
            ),
            move |a: Vec<Lent<u32>>, b: Vec<Lent<u32>>| (pass(a), pass(b)),
        ),
        (true, false) => b.transition(
            "T",
            (arc_b, arc_a),
            (
                c.named("from_a").passing_on("a"),
                b_into.named("from_b").passing_on("b"),
            ),
            move |b: Vec<Lent<u32>>, a: Vec<Lent<u32>>| (pass(a), pass(b)),
        ),
        (false, true) => b.transition(
            "T",
            (arc_a, arc_b, TakeArc::new(x).named("x")),
            (
                c.named("for_x"),
                c.named("from_a").passing_on("a"),
                b_into.named("from_b").passing_on("b"),
            ),
            move |a: Vec<Lent<u32>>, b: Vec<Lent<u32>>, x: Lent<u32>| (100 + *x, pass(a), pass(b)),
        ),
        (true, true) => b.transition(
            "T",
            (arc_b, arc_a, TakeArc::new(x).named("x")),
            (
                c.named("for_x"),
                c.named("from_a").passing_on("a"),
                b_into.named("from_b").passing_on("b"),
            ),
            move |b: Vec<Lent<u32>>, a: Vec<Lent<u32>>, x: Lent<u32>| (100 + *x, pass(a), pass(b)),
        ),
    };
    t.inline();
    if let Some(binding) = binding {
        t.binding_function(binding);
    }
    let t = t.id();
    Built {
        net: b.build().expect("the net builds"),
        t,
        places: [a, bb, x, c, e],
    }
}

/// The tokens of `a` and `b` and the token of `x` that `T` takes at
/// `marking` (A, B, X, C, E), or `None` for no binding.
type Binding = (Vec<u32>, Vec<u32>, Option<u32>);

fn reckoned(shape: &Shape, marking: &[Vec<u32>; 5]) -> Option<Binding> {
    let [a_place, b_place, x_place, c_place, _] = marking;
    if shape.x && x_place.is_empty() {
        return None;
    }
    // Indexed 0 for `a`, 1 for `b`.
    let candidates: [Vec<u32>; 2] = [
        a_place
            .iter()
            .copied()
            .filter(|token| !shape.filtered || even(token))
            .collect(),
        b_place.clone(),
    ];
    let mut leasts = [shape.la as usize, shape.lb as usize];
    let present = [a_place.len(), b_place.len()];
    let minimum = [shape.a_minimum as usize, shape.b_minimum as usize];
    let into_c = [true, shape.b_into_c];
    let room = shape.capacity as i64 - c_place.len() as i64 - i64::from(shape.x);
    if room < 0 {
        return None;
    }
    let order: [usize; 2] = if shape.b_first { [1, 0] } else { [0, 1] };
    let decided: Vec<usize> = match shape.function {
        Function::AsMuchAsFitsA | Function::EvenSharesA => vec![0],
        Function::AsMuchAsFitsB | Function::DeclarationOrderB => vec![1],
        Function::DeclarationOrder | Function::EvenShares => order.to_vec(),
    };
    let mut most = INFINITE;
    if matches!(
        shape.function,
        Function::AsMuchAsFitsA | Function::AsMuchAsFitsB
    ) {
        let arc = decided[0];
        leasts[arc] = shape
            .least
            .map_or(leasts[arc], |least| (least as usize).max(leasts[arc]));
        most = shape.most.map_or(INFINITE, |most| most as usize);
    }
    let mut taking = leasts;
    let bound = |arc: usize, taking: &[usize; 2]| -> usize {
        let mut found = if minimum[arc] > 0 {
            present[arc].saturating_sub(minimum[arc])
        } else {
            INFINITE
        };
        if into_c[arc] {
            let others: usize = (0..2)
                .filter(|&other| other != arc && into_c[other])
                .map(|other| taking[other])
                .sum();
            found = found.min(usize::try_from((room - others as i64).max(0)).unwrap_or(0));
        }
        found
    };
    let even_shares = matches!(shape.function, Function::EvenShares | Function::EvenSharesA);
    if even_shares {
        if decided
            .iter()
            .any(|&arc| candidates[arc].len() < leasts[arc] || bound(arc, &taking) < leasts[arc])
        {
            return None;
        }
        let mut moved = true;
        while moved {
            moved = false;
            for &arc in &decided {
                if taking[arc] < candidates[arc].len() && taking[arc] < bound(arc, &taking) {
                    taking[arc] += 1;
                    moved = true;
                }
            }
        }
    } else {
        for &arc in &decided {
            taking[arc] = candidates[arc].len().min(bound(arc, &taking)).min(most);
            if taking[arc] < leasts[arc] {
                return None;
            }
        }
    }
    for arc in order {
        if !decided.contains(&arc) {
            taking[arc] = candidates[arc].len().min(bound(arc, &taking));
            if taking[arc] < leasts[arc] {
                return None;
            }
        }
    }
    Some((
        candidates[0][..taking[0]].to_vec(),
        candidates[1][..taking[1]].to_vec(),
        shape.x.then(|| x_place[0]),
    ))
}

/// What a place's limit holds `T` back by: the limit, the arc and the
/// place, by name.
type Held = (&'static str, String, String);

/// Where the function decides both arcs and there is no binding, what
/// holds it back: the first limit its leasts do not fit, unless too few
/// tokens do.
fn held(shape: &Shape, marking: &[Vec<u32>; 5]) -> Option<Held> {
    let [a_place, b_place, x_place, c_place, _] = marking;
    if shape.x && x_place.is_empty() {
        return None;
    }
    if shape.filtered && a_place.iter().filter(|token| even(token)).count() < shape.la as usize {
        return None;
    }
    if a_place.len() < shape.la as usize || b_place.len() < shape.lb as usize {
        return None;
    }
    let arcs = if shape.b_first {
        [("b", "B", shape.lb, shape.b_minimum, b_place.len())]
            .into_iter()
            .chain([("a", "A", shape.la, shape.a_minimum, a_place.len())])
            .collect::<Vec<_>>()
    } else {
        vec![
            ("a", "A", shape.la, shape.a_minimum, a_place.len()),
            ("b", "B", shape.lb, shape.b_minimum, b_place.len()),
        ]
    };
    for (arc, place, least, minimum, present) in arcs {
        if least > 0 && minimum > 0 && (present as i64 - i64::from(least)) < i64::from(minimum) {
            return Some(("minimum", arc.to_owned(), place.to_owned()));
        }
    }
    let needs = shape.la + if shape.b_into_c { shape.lb } else { 0 } + u32::from(shape.x);
    if i64::from(needs) > i64::from(shape.capacity) - c_place.len() as i64 {
        let first = if shape.x { "for_x" } else { "from_a" };
        return Some(("room", first.to_owned(), "C".to_owned()));
    }
    None
}

fn marking<const N: usize>(net: &Net, places: &[PlaceRef<u32>; N]) -> [Vec<u32>; N] {
    places.map(|place| {
        net.tokens(place.id())
            .map(|(id, _)| *net.token::<u32>(place.id(), id).unwrap())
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
fn a_standard_binding_function_meets_the_reckoning() {
    let mut random = Seeded(0x5eed_b1d1_0000_0003);
    let (mut fired, mut held_seen) = (0, 0);
    for case in 0..600 {
        let shape = shape(&mut random);
        let mut built = build(&shape, Some(binding_of(&shape)));
        for firing in 0..5 {
            let before = marking(&built.net, &built.places);
            let binding = reckoned(&shape, &before);
            let told = built.net.transition_status(built.t).expect("T");
            let context = format!("case {case}, firing {firing}: {shape:?}, {before:?}");
            assert_eq!(told.enabled, binding.is_some(), "{context}");
            assert!(
                !told.binding_failed && !told.waiting_for_free_token,
                "{context}"
            );
            let Some((a, b, x)) = binding else {
                if matches!(
                    shape.function,
                    Function::DeclarationOrder | Function::EvenShares
                ) {
                    let expected = held(&shape, &before);
                    held_seen += usize::from(expected.is_some());
                    assert_eq!(held_back(told.held_back), expected, "{context}");
                }
                break;
            };
            assert_eq!(told.held_back, None, "{context}");
            built.net.fire(built.t).expect("T fires");
            fired += 1;
            let after = marking(&built.net, &built.places);
            let mut c = before[3].clone();
            c.extend(x.map(|x| 100 + x));
            c.extend(a.iter().copied());
            let mut e = before[4].clone();
            if shape.b_into_c {
                c.extend(b.iter().copied());
            } else {
                e.extend(b.iter().copied());
            }
            assert_eq!(after[3], c, "{context}");
            assert_eq!(after[4], e, "{context}");
            let left = |place: &[u32], took: &[u32]| -> Vec<u32> {
                place
                    .iter()
                    .copied()
                    .filter(|token| !took.contains(token))
                    .collect()
            };
            assert_eq!(after[0], left(&before[0], &a), "{context}");
            assert_eq!(after[1], left(&before[1], &b), "{context}");
        }
    }
    assert!(
        fired > 300 && held_seen > 20,
        "the cases fire, and are held back, often enough to say something: {fired}, {held_seen}"
    );
}

/// `T` takes all from `A` along `a`, at least `least`, optionally through
/// a filter, and optionally one token along `x` from `A` itself, which the
/// engine picks; it passes `a` on into `C`, which has a capacity, and puts
/// as many copies there where `copies`, and a stamp into `C`, or into `D`
/// beside copies, where `fixed`.
#[derive(Debug, Clone)]
struct Lone {
    a: Vec<u32>,
    c: Vec<u32>,
    least: u32,
    copies: bool,
    fixed: bool,
    capacity: u32,
    minimum: u32,
    filtered: bool,
    engine: bool,
}

fn lone_shape(random: &mut Seeded) -> Lone {
    let least = random.up_to(2);
    let copies = random.chance();
    let fixed = random.chance();
    let c: Vec<u32> = (70..70 + random.up_to(3)).collect();
    let need = least * if copies { 2 } else { 1 } + u32::from(fixed && !copies);
    Lone {
        a: (10..10 + random.up_to(8)).collect(),
        capacity: need.max(u32::try_from(c.len()).unwrap_or(0)).max(1) + random.up_to(6),
        c,
        least,
        copies,
        fixed,
        minimum: random.up_to(2),
        filtered: random.chance(),
        engine: random.chance(),
    }
}

fn lone(shape: &Lone, binding: Option<BindingFunction>) -> (Net, TransitionId, [PlaceRef<u32>; 3]) {
    let mut b = NetBuilder::new();
    let a = b.place::<u32>("A");
    let c = b.place::<u32>("C");
    let d = b.place::<u32>("D");
    b.minimum(a, shape.minimum);
    b.capacity(c, shape.capacity);
    b.seed(a, shape.a.iter().copied());
    b.seed(c, shape.c.iter().copied());
    let mut arc_a = ResetArc::new(a).at_least(shape.least);
    if shape.filtered {
        arc_a = arc_a.filter(Filter::function("even", even));
    }
    let arc_a = arc_a.named("a");
    let copied = |a: &[Lent<u32>]| a.iter().map(|token| 200 + **token).collect::<Vec<u32>>();
    let pass = |a: Vec<Lent<u32>>| a.into_iter().map(Lent::pass_on).collect::<Vec<_>>();
    let from_a = c.named("from_a").passing_on("a");
    let copies = c.named("copies").as_many_as("a");
    let stamp = if shape.copies { d } else { c }.named("stamp");
    let mut t = match (shape.engine, shape.copies, shape.fixed) {
        (false, false, false) => b.transition(
            "T",
            (arc_a,),
            (from_a,),
            move |a: Vec<Lent<u32>>| (pass(a),),
        ),
        (false, true, false) => {
            b.transition("T", (arc_a,), (from_a, copies), move |a: Vec<Lent<u32>>| {
                let copies = copied(&a);
                (pass(a), copies)
            })
        }
        (false, false, true) => {
            b.transition("T", (arc_a,), (from_a, stamp), move |a: Vec<Lent<u32>>| {
                (pass(a), 300_u32)
            })
        }
        (false, true, true) => b.transition(
            "T",
            (arc_a,),
            (from_a, copies, stamp),
            move |a: Vec<Lent<u32>>| {
                let copies = copied(&a);
                (pass(a), copies, 300_u32)
            },
        ),
        (true, false, false) => b.transition(
            "T",
            (arc_a, TakeArc::new(a).named("x")),
            (from_a,),
            move |a: Vec<Lent<u32>>, _: Lent<u32>| (pass(a),),
        ),
        (true, true, false) => b.transition(
            "T",
            (arc_a, TakeArc::new(a).named("x")),
            (from_a, copies),
            move |a: Vec<Lent<u32>>, _: Lent<u32>| {
                let copies = copied(&a);
                (pass(a), copies)
            },
        ),
        (true, false, true) => b.transition(
            "T",
            (arc_a, TakeArc::new(a).named("x")),
            (from_a, stamp),
            move |a: Vec<Lent<u32>>, _: Lent<u32>| (pass(a), 300_u32),
        ),
        (true, true, true) => b.transition(
            "T",
            (arc_a, TakeArc::new(a).named("x")),
            (from_a, copies, stamp),
            move |a: Vec<Lent<u32>>, _: Lent<u32>| {
                let copies = copied(&a);
                (pass(a), copies, 300_u32)
            },
        ),
    };
    t.inline();
    if let Some(binding) = binding {
        t.binding_function(binding);
    }
    let t = t.id();
    (b.build().expect("the net builds"), t, [a, c, d])
}

#[test]
fn as_much_as_fits_on_a_lone_arc_of_all_with_no_token_in_use_takes_what_the_default_takes() {
    let mut random = Seeded(0x5eed_b1d1_0000_0004);
    let mut fired = 0;
    for case in 0..600 {
        let shape = lone_shape(&mut random);
        let (mut standard, t, places) =
            lone(&shape, Some(BindingFunction::as_much_as_fits("a").into()));
        let (mut default, t_default, places_default) = lone(&shape, None);
        for firing in 0..5 {
            let context = format!(
                "case {case}, firing {firing}: {shape:?}, {:?}",
                marking(&default, &places_default)
            );
            let told = standard.transition_status(t).expect("T");
            let expected = default.transition_status(t_default).expect("T");
            assert_eq!(
                (
                    told.enabled,
                    told.enabling_degree,
                    told.waiting_for_free_token
                ),
                (
                    expected.enabled,
                    expected.enabling_degree,
                    expected.waiting_for_free_token
                ),
                "{context}"
            );
            if !expected.enabled {
                break;
            }
            standard.fire(t).expect("T fires");
            default.fire(t_default).expect("T fires");
            fired += 1;
            assert_eq!(
                marking(&standard, &places),
                marking(&default, &places_default),
                "{context}"
            );
        }
    }
    assert!(
        fired > 300,
        "the cases fire often enough to say something: {fired}"
    );
}
