//! A binding function decides the arcs of all it takes as `Candidates`: it
//! is asked within the search for a binding once the engine has picked the
//! tokens of the other arcs, handed what a guard is handed, the free tokens
//! each arc it decides may take, oldest first, and the level of each place
//! it names; and the engine judges its answer against every limit, never
//! cutting it.
//!
//! The worked examples of the rules are here, a designer's function
//! standing in for each standard one: `Merge` (two arcs of all into one
//! place with a capacity) and `Fire` (pots and the fuel to fire them, the
//! fuel here a place of tokens).

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, PoisonError};

use petritype::control::Value;
use petritype::drivers::{self, Limits, Mode};
use petritype::{
    BindingFunction, Candidates, Event, Guard, LeftBehind, Lent, Level, Limit, Net, NetBuilder,
    NetError, NotEnabledReason, PlaceRef, Priority, Reach, ReadArc, ResetArc, SurveyArc, TakeArc,
    TransitionId, TransitionStatus,
};

/// The values a place holds, oldest first.
fn values<T: Clone + 'static>(net: &Net, place: PlaceRef<T>) -> Vec<T> {
    net.tokens(place.id())
        .map(|(id, _)| net.token::<T>(place.id(), id).unwrap().clone())
        .collect()
}

fn status(net: &Net, transition: TransitionId) -> TransitionStatus {
    net.transition_status(transition)
        .expect("a transition of the net")
}

/// The words a panic of `call` carried, or `None` where it did not panic.
fn panicked<R>(call: impl FnOnce() -> R) -> Option<String> {
    catch_unwind(AssertUnwindSafe(call)).err().map(|payload| {
        payload
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| {
                payload
                    .downcast_ref::<&str>()
                    .map(|words| (*words).to_owned())
            })
            .unwrap_or_default()
    })
}

/// Why a fire of `transition` is refused, in words, where it is refused as
/// not enabled.
fn refused_why(net: &mut Net, transition: TransitionId) -> String {
    match net.fire(transition) {
        Err(NetError::NotEnabled { reason, .. }) => reason.to_string(),
        other => panic!("not refused as not enabled: {other:?}"),
    }
}

/// The `left_behind` of the one launch `net` recorded.
fn left_behind(net: &mut Net) -> Vec<LeftBehind> {
    let launched: Vec<Vec<LeftBehind>> = net
        .drain_events()
        .filter_map(|event| match event {
            Event::Launched { left_behind, .. } => Some(left_behind),
            _ => None,
        })
        .collect();
    assert_eq!(launched.len(), 1, "one launch");
    launched.into_iter().next().unwrap_or_default()
}

/// A closure as a binding function of one arc it decides alone: the
/// signature ties what it answers to what it is handed.
fn deciding<T: 'static, F>(f: F) -> F
where
    F: for<'a> Fn(Candidates<'a, T>) -> Option<(Vec<&'a T>,)>,
{
    f
}

// ----- Merge: two arcs of all sharing a room ---------------------------------------

/// What the room of `level` holds, 0 for none.
fn room(level: &Level<i64>) -> i64 {
    level.room.unwrap_or(0)
}

/// The first `n` of `handed`, none for `n` below 1.
fn first<'a, T>(handed: &[&'a T], n: i64) -> Vec<&'a T> {
    handed
        .iter()
        .copied()
        .take(usize::try_from(n).unwrap_or(0))
        .collect()
}

/// `declaration_order()` for two arcs of all of least 1 into `C`: each
/// takes as much as fits, leaving the later one its least.
fn in_declaration_order<'a>(
    a: Candidates<'a, String>,
    b: Candidates<'a, String>,
    from_a: &Level<i64>,
) -> Option<(Vec<&'a String>, Vec<&'a String>)> {
    let room = room(from_a);
    let took_a = (a.len() as i64).min(room - 1);
    let took_b = (b.len() as i64).min(room - took_a);
    Some((first(&a, took_a), first(&b, took_b)))
}

/// `declaration_order()` with `b` declared before `a`.
fn b_then_a<'a>(
    b: Candidates<'a, String>,
    a: Candidates<'a, String>,
    from_a: &Level<i64>,
) -> Option<(Vec<&'a String>, Vec<&'a String>)> {
    let room = room(from_a);
    let took_b = (b.len() as i64).min(room - 1);
    let took_a = (a.len() as i64).min(room - took_b);
    Some((first(&b, took_b), first(&a, took_a)))
}

/// `even_shares()`: each its least, then the room left dealt one token at a
/// time, in declaration order, to each arc that can take more.
fn in_even_shares<'a>(
    a: Candidates<'a, String>,
    b: Candidates<'a, String>,
    from_a: &Level<i64>,
) -> Option<(Vec<&'a String>, Vec<&'a String>)> {
    let mut shares = [1_i64, 1];
    let lens = [a.len() as i64, b.len() as i64];
    let mut left = room(from_a) - 2;
    while left > 0 && (shares[0] < lens[0] || shares[1] < lens[1]) {
        for at in 0..2 {
            if left > 0 && shares[at] < lens[at] {
                shares[at] += 1;
                left -= 1;
            }
        }
    }
    Some((first(&a, shares[0]), first(&b, shares[1])))
}

/// `as_much_as_fits("a")`: `a` alone, as much as fits beside `b`'s least,
/// a parameter here, which the standard function reads from the arc.
fn as_much_of_a_as_fits<'a>(
    a: Candidates<'a, String>,
    from_a: &Level<i64>,
    b_least: &u32,
) -> Option<(Vec<&'a String>,)> {
    let took = (a.len() as i64).min(room(from_a) - i64::from(*b_least));
    (took >= 1).then(|| (first(&a, took),))
}

/// `A` holds a1 a2 a3, `B` b1 to b4, `C` has capacity 5 and holds `c`;
/// `Merge` takes all from each, at least 1, `b` first where `b_first`, and
/// passes them on into `C`, `a`'s along `from_a` and `b`'s along `from_b`.
struct Merging {
    net: Net,
    merge: TransitionId,
    a: PlaceRef<String>,
    b: PlaceRef<String>,
    c: PlaceRef<String>,
}

fn merging(function: Option<BindingFunction>, c_holds: &[&str], b_first: bool) -> Merging {
    let mut b = NetBuilder::new();
    let a = b.place::<String>("A");
    let bb = b.place::<String>("B");
    let c = b.place::<String>("C");
    b.capacity(c, 5);
    b.param("b_least", 1_u32);
    b.seed(a, ["a1", "a2", "a3"].map(String::from));
    b.seed(bb, ["b1", "b2", "b3", "b4"].map(String::from));
    b.seed(c, c_holds.iter().map(|&token| token.to_owned()));
    let pass =
        |tokens: Vec<Lent<String>>| tokens.into_iter().map(Lent::pass_on).collect::<Vec<_>>();
    let outputs = (
        c.named("from_a").passing_on("a"),
        c.named("from_b").passing_on("b"),
    );
    let mut merge = if b_first {
        b.transition(
            "Merge",
            (
                ResetArc::new(bb).at_least(1).named("b"),
                ResetArc::new(a).at_least(1).named("a"),
            ),
            outputs,
            move |b: Vec<Lent<String>>, a: Vec<Lent<String>>| (pass(a), pass(b)),
        )
    } else {
        b.transition(
            "Merge",
            (
                ResetArc::new(a).at_least(1).named("a"),
                ResetArc::new(bb).at_least(1).named("b"),
            ),
            outputs,
            move |a: Vec<Lent<String>>, b: Vec<Lent<String>>| (pass(a), pass(b)),
        )
    };
    merge.inline();
    if let Some(function) = function {
        merge.binding_function(function);
    }
    let merge = merge.id();
    let mut net = b.build().expect("the net builds");
    net.record_events(true);
    Merging {
        net,
        merge,
        a,
        b: bb,
        c,
    }
}

fn strings(tokens: &[&str]) -> Vec<String> {
    tokens.iter().map(|&token| token.to_owned()).collect()
}

#[test]
fn merge_in_declaration_order_takes_three_then_two() {
    let mut m = merging(
        Some(BindingFunction::function(
            "in_declaration_order",
            ("a", "b", "from_a"),
            ("a", "b"),
            in_declaration_order,
        )),
        &[],
        false,
    );
    m.net.fire(None).expect("fired");
    assert_eq!(values(&m.net, m.a), Vec::<String>::new());
    assert_eq!(values(&m.net, m.b), strings(&["b3", "b4"]));
    assert_eq!(
        values(&m.net, m.c),
        strings(&["a1", "a2", "a3", "b1", "b2"])
    );
    let told = status(&m.net, m.merge);
    assert!(!told.enabled, "a finds none");
    assert_eq!(
        told.held_back, None,
        "no limit holds it back: a has no token"
    );
}

#[test]
fn merge_in_even_shares_deals_the_room_left_a_b_a() {
    let mut m = merging(
        Some(BindingFunction::function(
            "in_even_shares",
            ("a", "b", "from_a"),
            ("a", "b"),
            in_even_shares,
        )),
        &[],
        false,
    );
    m.net.fire(None).expect("fired");
    assert_eq!(values(&m.net, m.b), strings(&["b3", "b4"]));
    assert_eq!(
        values(&m.net, m.c),
        strings(&["a1", "a2", "a3", "b1", "b2"])
    );
}

#[test]
fn merge_as_much_as_fits_decides_a_alone_and_b_takes_what_is_left_by_the_default() {
    let mut m = merging(
        Some(BindingFunction::function(
            "as_much_of_a_as_fits",
            ("a", "from_a", "b_least"),
            ("a",),
            as_much_of_a_as_fits,
        )),
        &[],
        false,
    );
    m.net.fire(None).expect("fired");
    assert_eq!(values(&m.net, m.b), strings(&["b3", "b4"]));
    assert_eq!(
        values(&m.net, m.c),
        strings(&["a1", "a2", "a3", "b1", "b2"])
    );
    let left = left_behind(&mut m.net);
    assert_eq!(
        left.iter()
            .map(|left| (left.arc.as_str(), left.left, left.name.as_str(), left.limit))
            .collect::<Vec<_>>(),
        [("b", 2, "C", Limit::Room)],
        "the default tells what the room left behind; the function's arc tells nothing"
    );
}

#[test]
fn merge_with_a_token_in_c_they_part() {
    let cases: [(BindingFunction, bool, usize, usize); 4] = [
        (
            BindingFunction::function(
                "in_declaration_order",
                ("a", "b", "from_a"),
                ("a", "b"),
                in_declaration_order,
            ),
            false,
            3,
            1,
        ),
        (
            BindingFunction::function(
                "in_even_shares",
                ("a", "b", "from_a"),
                ("a", "b"),
                in_even_shares,
            ),
            false,
            2,
            2,
        ),
        (
            BindingFunction::function(
                "as_much_of_a_as_fits",
                ("a", "from_a", "b_least"),
                ("a",),
                as_much_of_a_as_fits,
            ),
            false,
            3,
            1,
        ),
        (
            BindingFunction::function("b_then_a", ("b", "a", "from_a"), ("b", "a"), b_then_a),
            true,
            1,
            3,
        ),
    ];
    for (function, b_first, a_took, b_took) in cases {
        let name = function.name().to_owned();
        let mut m = merging(Some(function), &["c0"], b_first);
        m.net.fire(None).expect("fired");
        let a: Vec<String> = strings(&["a1", "a2", "a3"]);
        let b: Vec<String> = strings(&["b1", "b2", "b3", "b4"]);
        let mut c = vec!["c0".to_owned()];
        c.extend(a[..a_took].iter().cloned());
        c.extend(b[..b_took].iter().cloned());
        assert_eq!(
            values(&m.net, m.c),
            c,
            "{name}: arc by arc in the order the output arcs are declared"
        );
        assert_eq!(values(&m.net, m.a), a[a_took..].to_vec(), "{name}");
        assert_eq!(values(&m.net, m.b), b[b_took..].to_vec(), "{name}");
    }
}

// ----- Fire: pots and the fuel to fire them --------------------------------------

/// Two fuel fire a pot.
fn fuel_for<'a>(
    pots: Candidates<'a, String>,
    burn: Candidates<'a, u32>,
) -> Option<(Vec<&'a String>, Vec<&'a u32>)> {
    let n = pots
        .len()
        .min(usize::try_from(burn.level().available / 2).unwrap_or(0));
    (n > 0).then(|| (first(&pots, n as i64), first(&burn, 2 * n as i64)))
}

/// A slip: every fuel token, whatever the pots need.
fn every_fuel_for<'a>(
    pots: Candidates<'a, String>,
    burn: Candidates<'a, u32>,
) -> Option<(Vec<&'a String>, Vec<&'a u32>)> {
    let n = pots.len().min(burn.len() / 2);
    (n > 0).then(|| (first(&pots, n as i64), burn.to_vec()))
}

/// `Kiln` holds p1 to p5, `Fuel` `fuel` tokens, 0 and on, with `minimum`;
/// `Fire` takes all pots, at least 1, and all fuel, and passes the pots on
/// into `Fired`.
struct Kiln {
    net: Net,
    fire: TransitionId,
    kiln: PlaceRef<String>,
    fuel: PlaceRef<u32>,
    fired: PlaceRef<String>,
}

fn kiln(function: Option<BindingFunction>, fuel_count: u32, minimum: u32) -> Kiln {
    let mut b = NetBuilder::new();
    let kiln = b.place::<String>("Kiln");
    let fuel = b.place::<u32>("Fuel");
    let fired = b.place::<String>("Fired");
    b.minimum(fuel, minimum);
    b.exposed();
    b.seed(kiln, ["p1", "p2", "p3", "p4", "p5"].map(String::from));
    b.seed(fuel, 0..fuel_count);
    let mut fire = b.transition(
        "Fire",
        (
            ResetArc::new(kiln).at_least(1).named("pots"),
            ResetArc::new(fuel).named("burn"),
        ),
        (fired.named("fired").passing_on("pots"),),
        |pots: Vec<Lent<String>>, _: Vec<Lent<u32>>| {
            (pots.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),)
        },
    );
    fire.inline();
    if let Some(function) = function {
        fire.binding_function(function);
    }
    let fire = fire.id();
    Kiln {
        net: b.build().expect("the net builds"),
        fire,
        kiln,
        fuel,
        fired,
    }
}

fn fuel_for_made() -> BindingFunction {
    BindingFunction::function("fuel_for", ("pots", "burn"), ("pots", "burn"), fuel_for)
}

#[test]
fn fire_two_fuel_fire_a_pot() {
    let mut k = kiln(Some(fuel_for_made()), 7, 0);
    k.net.fire(None).expect("fired");
    assert_eq!(values(&k.net, k.kiln), strings(&["p4", "p5"]));
    assert_eq!(values(&k.net, k.fuel), [6]);
    assert_eq!(values(&k.net, k.fired), strings(&["p1", "p2", "p3"]));
}

#[test]
fn fire_with_one_fuel_left_nothing_can_move_until_fuel_comes() {
    let mut k = kiln(Some(fuel_for_made()), 7, 0);
    k.net.fire(None).expect("fired");
    let told = status(&k.net, k.fire);
    assert!(!told.enabled);
    assert_eq!(told.held_back, None);
    k.net.extend(k.fuel, 7..14);
    k.net.fire(None).expect("fired");
    assert_eq!(values(&k.net, k.kiln), Vec::<String>::new());
    assert_eq!(values(&k.net, k.fuel), [10, 11, 12, 13]);
    assert_eq!(
        values(&k.net, k.fired),
        strings(&["p1", "p2", "p3", "p4", "p5"])
    );
}

#[test]
fn fire_a_slip_past_what_is_available_is_held_back_by_the_minimum_not_cut() {
    let mut k = kiln(
        Some(BindingFunction::function(
            "every_fuel_for",
            ("pots", "burn"),
            ("pots", "burn"),
            every_fuel_for,
        )),
        7,
        1,
    );
    let told = status(&k.net, k.fire);
    assert!(!told.enabled);
    assert!(
        matches!(
            &told.held_back,
            Some(NotEnabledReason::KeepsMinimum { arc, name, .. }) if arc == "burn" && name == "Fuel"
        ),
        "{told:?}"
    );
    assert_eq!(
        refused_why(&mut k.net, k.fire),
        "place \"Fuel\" keeps 1: 7 are present and the firing would take 7"
    );
    assert_eq!(
        values(&k.net, k.fuel),
        (0..7).collect::<Vec<u32>>(),
        "nothing taken"
    );
}

#[test]
fn fire_the_default_takes_every_pot_whatever_the_fuel() {
    let mut k = kiln(None, 7, 0);
    k.net.fire(None).expect("fired");
    assert_eq!(values(&k.net, k.kiln), Vec::<String>::new());
    assert_eq!(values(&k.net, k.fuel), Vec::<u32>::new());
    assert_eq!(
        values(&k.net, k.fired),
        strings(&["p1", "p2", "p3", "p4", "p5"])
    );
}

// ----- Judged against every limit, never cut -------------------------------------

/// `Take` takes all from `Stock`, which holds `stock` with `minimum`, at
/// least `at_least`, decided by `chosen`, and puts their count in `Out`.
struct Taking {
    net: Net,
    take: TransitionId,
    stock: PlaceRef<u32>,
    out: PlaceRef<u32>,
}

fn taking<F>(chosen: F, stock: &[u32], minimum: u32, at_least: u32) -> Taking
where
    F: for<'a> Fn(Candidates<'a, u32>) -> Option<(Vec<&'a u32>,)> + Send + Sync + 'static,
{
    taking_with(chosen, stock, minimum, at_least, |_| {})
}

fn taking_with<F>(
    chosen: F,
    stock: &[u32],
    minimum: u32,
    at_least: u32,
    more: impl FnOnce(&mut petritype::TransitionBuilder<'_>),
) -> Taking
where
    F: for<'a> Fn(Candidates<'a, u32>) -> Option<(Vec<&'a u32>,)> + Send + Sync + 'static,
{
    let mut b = NetBuilder::new();
    let stock_place = b.place::<u32>("Stock");
    let out = b.place::<u32>("Out");
    b.minimum(stock_place, minimum);
    b.seed(stock_place, stock.iter().copied());
    let mut take = b.transition(
        "Take",
        (ResetArc::new(stock_place).at_least(at_least).named("xs"),),
        (out.named("count"),),
        |xs: Vec<Lent<u32>>| (u32::try_from(xs.len()).unwrap_or(0),),
    );
    take.inline().binding_function(BindingFunction::function(
        "chosen",
        ("xs",),
        ("xs",),
        chosen,
    ));
    more(&mut take);
    let take = take.id();
    let mut net = b.build().expect("the net builds");
    net.record_events(true);
    Taking {
        net,
        take,
        stock: stock_place,
        out,
    }
}

#[test]
fn an_answer_below_the_arc_s_least_is_no_binding() {
    let t = taking(
        deciding(|xs: Candidates<'_, u32>| Some((first(&xs, 1),))),
        &[1, 2, 3, 4],
        0,
        2,
    );
    let told = status(&t.net, t.take);
    assert!(!told.enabled);
    assert_eq!(told.held_back, None);
}

#[test]
fn none_says_nothing_can_move() {
    let t = taking(deciding(|_: Candidates<'_, u32>| None), &[1, 2, 3, 4], 0, 0);
    assert!(!status(&t.net, t.take).enabled);
}

#[test]
fn no_token_is_a_binding_as_the_default_s_is() {
    let mut t = taking(
        deciding(|_: Candidates<'_, u32>| Some((Vec::new(),))),
        &[1, 2, 3, 4],
        0,
        0,
    );
    t.net.fire(None).expect("fired");
    assert_eq!(values(&t.net, t.stock), [1, 2, 3, 4]);
    assert_eq!(values(&t.net, t.out), [0]);
}

#[test]
fn an_answer_past_the_minimum_is_held_back_naming_the_place() {
    let mut t = taking(
        deciding(|xs: Candidates<'_, u32>| Some((first(&xs, 3),))),
        &[1, 2, 3, 4],
        2,
        0,
    );
    assert!(
        matches!(
            status(&t.net, t.take).held_back,
            Some(NotEnabledReason::KeepsMinimum { ref arc, ref name, .. }) if arc == "xs" && name == "Stock"
        ),
        "{:?}",
        status(&t.net, t.take)
    );
    assert_eq!(
        refused_why(&mut t.net, t.take),
        "place \"Stock\" keeps 2: 4 are present and the firing would take 3"
    );
}

#[test]
fn an_answer_within_the_minimum_takes_all_it_says() {
    let mut t = taking(
        deciding(|xs: Candidates<'_, u32>| Some((first(&xs, 2),))),
        &[1, 2, 3, 4],
        2,
        0,
    );
    t.net.fire(None).expect("fired");
    assert_eq!(values(&t.net, t.stock), [3, 4]);
    assert_eq!(values(&t.net, t.out), [2]);
    assert!(
        left_behind(&mut t.net).is_empty(),
        "no limit cut the arc the function decides"
    );
}

#[test]
fn an_answer_past_the_room_is_held_back_naming_the_place() {
    fn everything(xs: Candidates<'_, u32>) -> Option<(Vec<&u32>,)> {
        Some((xs.to_vec(),))
    }
    let mut b = NetBuilder::new();
    let stock = b.place::<u32>("Stock");
    let out = b.place::<u32>("Out");
    b.capacity(out, 3);
    b.seed(stock, [1, 2, 3, 4]);
    b.seed(out, [0]);
    let moving = b
        .transition(
            "Move",
            (ResetArc::new(stock).named("xs"),),
            (out.named("moved").passing_on("xs"),),
            |xs: Vec<Lent<u32>>| (xs.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
        )
        .inline()
        .binding_function(BindingFunction::function(
            "everything",
            ("xs",),
            ("xs",),
            everything,
        ))
        .id();
    let mut net = b.build().expect("the net builds");
    assert!(
        matches!(
            status(&net, moving).held_back,
            Some(NotEnabledReason::NoRoom { ref arc, ref name, .. }) if arc == "moved" && name == "Out"
        ),
        "{:?}",
        status(&net, moving)
    );
    assert_eq!(
        refused_why(&mut net, moving),
        "no room in place \"Out\": it has room for 2 and the firing needs 4"
    );
}

// ----- A bad answer ----------------------------------------------------------------

/// A token no arc of any net hands.
static ELSEWHERE: u32 = 9;

/// A binding function of one arc of `u32`s it decides.
type Chooses = fn(Candidates<'_, u32>) -> Option<(Vec<&u32>,)>;

#[test]
fn a_bad_answer_is_a_failure_a_status_tells_and_a_fire_a_step_and_a_run_panic_with() {
    fn not_handed(_: Candidates<'_, u32>) -> Option<(Vec<&u32>,)> {
        Some((vec![&ELSEWHERE],))
    }
    fn twice(xs: Candidates<'_, u32>) -> Option<(Vec<&u32>,)> {
        Some((vec![xs[0], xs[0]],))
    }
    let words = "the binding function \"chosen\" of transition \"Take\" answered for input arc \
                 \"xs\" a token it was not handed for that arc, or one token twice; it answers \
                 some of the tokens it was handed, each once";
    let cases: [Chooses; 2] = [not_handed, twice];
    for chosen in cases {
        let acts: [fn(&mut Net); 3] = [
            |net| drop(net.fire(None)),
            |net| drop(net.step()),
            |net| drop(drivers::run(net, Mode::Sequential, Limits::default())),
        ];
        for act in acts {
            let mut t = taking(chosen, &[1, 2, 3, 4], 0, 0);
            let told = status(&t.net, t.take);
            assert_eq!(
                (
                    told.binding_failed,
                    told.enabling_failed,
                    told.enabled,
                    told.firable
                ),
                (true, false, false, false),
                "{told:?}"
            );
            assert!(t.net.transition_statuses()[0].binding_failed);
            assert_eq!(panicked(|| act(&mut t.net)).as_deref(), Some(words));
            assert_eq!(values(&t.net, t.stock), [1, 2, 3, 4], "nothing taken");
            assert!(values(&t.net, t.out).is_empty());
        }
    }
}

#[test]
fn one_that_panics_is_a_failure_its_own_panic_going_on() {
    fn broken(_: Candidates<'_, u32>) -> Option<(Vec<&u32>,)> {
        panic!("the binding function fails")
    }
    let mut t = taking(broken, &[1, 2, 3, 4], 0, 0);
    assert!(status(&t.net, t.take).binding_failed);
    assert_eq!(
        panicked(|| t.net.fire(None)).as_deref(),
        Some("the binding function fails")
    );
}

#[test]
fn a_failure_of_a_guard_after_it_is_the_guard_s() {
    let t = taking_with(
        deciding(|xs: Candidates<'_, u32>| Some((xs.to_vec(),))),
        &[1, 2, 3, 4],
        0,
        0,
        |take| {
            take.guard(Guard::function("broken", ("xs",), |_: &[&u32]| -> bool {
                panic!("the guard fails")
            }));
        },
    );
    let told = status(&t.net, t.take);
    assert_eq!((told.binding_failed, told.enabling_failed), (false, true));
}

#[test]
fn a_function_that_fails_holds_nothing_back() {
    fn broken(_: Candidates<'_, u32>) -> Option<(Vec<&u32>,)> {
        Some((vec![&ELSEWHERE],))
    }
    let mut b = NetBuilder::new();
    let stock = b.place::<u32>("Stock");
    let out = b.place::<u32>("Out");
    let low = b.place::<u32>("Low");
    b.seed(stock, [1]);
    b.seed(low, [1]);
    b.transition(
        "Take",
        (ResetArc::new(stock).named("xs"),),
        (out.named("count"),),
        |xs: Vec<Lent<u32>>| (u32::try_from(xs.len()).unwrap_or(0),),
    )
    .inline()
    .priority(5.0)
    .binding_function(BindingFunction::function(
        "chosen",
        ("xs",),
        ("xs",),
        broken,
    ));
    b.transition(
        "Lower",
        (TakeArc::new(low).list_of(1).named("xs"),),
        (out.named("count"),),
        |xs: Vec<Lent<u32>>| (u32::try_from(xs.len()).unwrap_or(0),),
    )
    .inline();
    let net = b.build().expect("the net builds");
    let listing = net.transition_statuses();
    assert!(listing[0].binding_failed);
    assert!(
        listing[1].firable && listing[1].outranked_by.is_none(),
        "{:?}",
        listing[1]
    );
}

// ----- What it is handed -----------------------------------------------------------

/// A record of calls, shared by the functions of a test.
#[derive(Clone, Default)]
struct Asked(Arc<Mutex<Vec<String>>>);

impl Asked {
    fn record(&self, call: String) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(call);
    }

    fn calls(&self) -> Vec<String> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// A closure as a binding function handed one engine-picked token and the
/// candidates of the arc it decides.
fn with_one<F>(f: F) -> F
where
    F: for<'a> Fn(&'a u32, Candidates<'a, u32>) -> Option<(Vec<&'a u32>,)>,
{
    f
}

#[test]
fn it_is_handed_the_arcs_the_engine_picks_the_free_tokens_of_the_arc_it_decides_and_a_parameter() {
    let asked = Asked::default();
    let record = asked.clone();
    let mut b = NetBuilder::new();
    let orders = b.place::<u32>("Orders");
    let items = b.place::<u32>("Items");
    let packed = b.place::<u32>("Packed");
    b.param("most", 3_usize);
    b.seed(orders, [7, 8]);
    b.seed(items, [1, 2, 3, 4]);
    fn shape<F>(f: F) -> F
    where
        F: for<'a> Fn(&'a u32, Candidates<'a, u32>, &'a usize) -> Option<(Vec<&'a u32>,)>,
    {
        f
    }
    b.transition(
        "Pack",
        (
            TakeArc::new(orders).named("order"),
            ResetArc::new(items).named("items"),
        ),
        (packed.named("packed"),),
        |order: Lent<u32>, items: Vec<Lent<u32>>| {
            (*order + u32::try_from(items.len()).unwrap_or(0),)
        },
    )
    .inline()
    .binding_function(BindingFunction::function(
        "chosen",
        ("order", "items", "most"),
        ("items",),
        shape(move |order, items, most| {
            let tokens: Vec<u32> = items.iter().map(|item| **item).collect();
            record.record(format!("({order}, {tokens:?}, {most})"));
            Some((items.iter().copied().take(*most).collect(),))
        }),
    ));
    let mut net = b.build().expect("the net builds");
    net.check_kept_answers(false);
    net.fire(None).expect("fired");
    assert_eq!(asked.calls(), ["(7, [1, 2, 3, 4], 3)"]);
    assert_eq!(values(&net, orders), [8]);
    assert_eq!(values(&net, items), [4]);
    assert_eq!(values(&net, packed), [10]);
}

#[test]
fn a_token_an_arc_the_engine_picks_chose_on_its_place_is_no_candidate() {
    let asked = Asked::default();
    let record = asked.clone();
    let mut b = NetBuilder::new();
    let stock = b.place::<u32>("Stock");
    let out = b.place::<u32>("Out");
    b.seed(stock, [1, 2, 3]);
    b.transition(
        "Split",
        (
            ResetArc::new(stock).named("rest"),
            TakeArc::new(stock).named("first"),
        ),
        (out.named("first"),),
        |_: Vec<Lent<u32>>, first: Lent<u32>| (*first,),
    )
    .inline()
    .binding_function(BindingFunction::function(
        "chosen",
        ("rest",),
        ("rest",),
        deciding(move |rest: Candidates<'_, u32>| {
            record.record(format!(
                "{:?}",
                rest.iter().map(|x| **x).collect::<Vec<_>>()
            ));
            Some((rest.to_vec(),))
        }),
    ));
    let mut net = b.build().expect("the net builds");
    net.check_kept_answers(false);
    net.fire(None).expect("fired");
    assert_eq!(asked.calls(), ["[2, 3]"]);
}

// ----- Not asked where no answer could be enough ---------------------------------------

/// Where an arc of all it decides has fewer candidates than its `at
/// least`, no answer could be enough: it is not asked, that choice of the
/// engine's arcs has no binding, and the search goes on to the engine's
/// next choice.
#[test]
fn short_for_every_choice_it_is_never_asked_and_nothing_holds_the_transition_back() {
    let asked = Asked::default();
    let (chosen, first) = (asked.clone(), asked.clone());
    let mut b = NetBuilder::new();
    let orders = b.place::<u32>("Orders");
    let items = b.place::<u32>("Items");
    let packed = b.place::<u32>("Packed");
    b.seed(orders, [1, 2]);
    b.seed(items, [5]);
    let pack = b
        .transition(
            "Pack",
            (
                TakeArc::new(orders).named("order"),
                ResetArc::new(items).at_least(2).named("items"),
            ),
            (packed.named("packed"),),
            |order: Lent<u32>, _: Vec<Lent<u32>>| (*order,),
        )
        .inline()
        .guard(petritype::Guard::function(
            "first",
            ("order",),
            move |order: &u32| {
                first.record(format!("first({order})"));
                true
            },
        ))
        .binding_function(BindingFunction::function(
            "chosen",
            ("order", "items"),
            ("items",),
            with_one(move |order: &u32, items: Candidates<'_, u32>| {
                chosen.record(format!("chosen({order}, {:?})", items.to_vec()));
                Some((items.to_vec(),))
            }),
        ))
        .id();
    let mut net = b.build().expect("the net builds");
    net.check_kept_answers(false);
    let told = status(&net, pack);
    assert_eq!((told.enabled, told.binding_failed), (false, false));
    assert_eq!(told.held_back, None);
    assert_eq!(
        asked.calls(),
        ["first(1)", "first(2)"],
        "the search goes on to the engine's next choice, asking it nothing"
    );
    assert_eq!(refused_why(&mut net, pack), "no binding");
    assert_eq!(asked.calls(), ["first(1)", "first(2)"]);
}

#[test]
fn it_is_asked_only_of_the_engine_s_choice_that_leaves_it_enough() {
    let asked = Asked::default();
    let record = asked.clone();
    let mut b = NetBuilder::new();
    let stock = b.place::<u32>("Stock");
    let out = b.place::<u32>("Out");
    b.seed(stock, [1, 2, 3]);
    b.transition(
        "Split",
        (
            TakeArc::new(stock).named("first"),
            ResetArc::new(stock)
                .at_least(2)
                .filter(petritype::Filter::function("low", |x: &u32| *x <= 2))
                .named("rest"),
        ),
        (out.named("first"),),
        |first: Lent<u32>, _: Vec<Lent<u32>>| (*first,),
    )
    .inline()
    .binding_function(BindingFunction::function(
        "chosen",
        ("rest",),
        ("rest",),
        deciding(move |rest: Candidates<'_, u32>| {
            record.record(format!("chosen({:?})", rest.to_vec()));
            Some((rest.to_vec(),))
        }),
    ));
    let mut net = b.build().expect("the net builds");
    net.check_kept_answers(false);
    net.fire(None).expect("fired");
    assert_eq!(
        asked.calls(),
        ["chosen([1, 2])"],
        "first 1 leaves it [2] and first 2 leaves it [1], too few: not asked"
    );
    assert_eq!(values(&net, stock), Vec::<u32>::new());
    assert_eq!(values(&net, out), [3]);
}

/// `Look`, which waits for its launch, reads `Stock`'s token 2; `Take`
/// takes all of `Stock`, at least `at_least`, decided by a function that
/// answers every candidate and records them.
fn looked_at(
    stock_holds: &[u32],
    at_least: u32,
    asked: &Asked,
) -> (
    Net,
    TransitionId,
    TransitionId,
    PlaceRef<u32>,
    PlaceRef<u32>,
) {
    let record = asked.clone();
    let mut b = NetBuilder::new();
    let stock = b.place::<u32>("Stock");
    let out = b.place::<u32>("Out");
    let seen = b.place::<u32>("Seen");
    b.seed(stock, stock_holds.iter().copied());
    let look = b
        .transition(
            "Look",
            (ReadArc::new(stock)
                .filter(petritype::Filter::function("second", |x: &u32| *x == 2))
                .named("x"),),
            (seen.named("seen"),),
            |x: &u32| (*x,),
        )
        .inline()
        .waits_for_launch()
        .id();
    let take = b
        .transition(
            "Take",
            (ResetArc::new(stock).at_least(at_least).named("xs"),),
            (out.named("count"),),
            |xs: Vec<Lent<u32>>| (xs.iter().map(|x| **x).sum::<u32>(),),
        )
        .inline()
        .binding_function(BindingFunction::function(
            "every",
            ("xs",),
            ("xs",),
            deciding(move |xs: Candidates<'_, u32>| {
                record.record(format!("{:?}", xs.iter().map(|x| **x).collect::<Vec<_>>()));
                Some((xs.to_vec(),))
            }),
        ))
        .id();
    let mut net = b.build().expect("the net builds");
    net.check_kept_answers(false);
    (net, look, take, stock, out)
}

#[test]
fn a_token_in_use_is_no_candidate_and_the_function_never_waits_for_it() {
    let asked = Asked::default();
    let (mut net, look, take, stock, out) = looked_at(&[1, 2, 3], 0, &asked);
    net.fire(look).expect("Look is reserved").expect("named");
    let told = status(&net, take);
    assert!(told.enabled && !told.waiting_for_free_token, "{told:?}");
    net.fire(take).expect("Take fires");
    assert_eq!(asked.calls().last().map(String::as_str), Some("[1, 3]"));
    assert_eq!(values(&net, stock), [2]);
    assert_eq!(values(&net, out), [4]);
}

#[test]
fn where_only_a_token_in_use_would_meet_its_least_it_is_not_enabled_and_does_not_wait() {
    let asked = Asked::default();
    let (mut net, look, take, _, _) = looked_at(&[1, 2], 2, &asked);
    assert!(status(&net, take).enabled);
    net.fire(look).expect("Look is reserved").expect("named");
    let told = status(&net, take);
    assert_eq!((told.enabled, told.waiting_for_free_token), (false, false));
}

/// The seven figures of a level, in the order the rules name them.
fn figures(level: &Level<i64>) -> (i64, i64, i64, i64, Option<i64>, i64, Option<i64>) {
    (
        level.amount,
        level.out,
        level.coming,
        level.minimum,
        level.capacity,
        level.available,
        level.room,
    )
}

/// A token the engine picks for a read stays in the level's `amount`, and is
/// no candidate (`rules/enabling.md` 17, 18).
#[test]
fn a_token_the_engine_picks_for_a_read_stays_in_the_amount_of_the_level() {
    let handed: Arc<Mutex<Vec<(i64, i64, usize)>>> = Arc::default();
    let record = Arc::clone(&handed);
    let mut b = NetBuilder::new();
    let stock = b.place::<u32>("Stock");
    b.seed(stock, [1, 2, 3]);
    fn shape<F>(f: F) -> F
    where
        F: for<'a> Fn(Candidates<'a, u32>) -> Option<(Vec<&'a u32>,)>,
    {
        f
    }
    let look = b
        .transition(
            "Look",
            (
                ReadArc::new(stock).named("sample"),
                ResetArc::new(stock).named("xs"),
            ),
            (),
            |_: &u32, _: Vec<Lent<u32>>| {},
        )
        .inline()
        .binding_function(BindingFunction::function(
            "chosen",
            ("xs",),
            ("xs",),
            shape(move |xs| {
                let level = xs.level();
                let told = (level.amount, level.out, xs.iter().count());
                record.lock().unwrap().push(told);
                Some((first(&xs, 1),))
            }),
        ))
        .id();
    let net = b.build().expect("the net builds");
    assert!(net.transition_status(look).unwrap().enabled);
    assert_eq!(handed.lock().unwrap()[0], (3, 0, 2));
}

#[test]
fn the_level_of_a_place_as_the_engine_s_picks_leave_it() {
    let handed: Arc<Mutex<Vec<[Level<i64>; 2]>>> = Arc::default();
    let record = Arc::clone(&handed);
    let mut b = NetBuilder::new();
    let stock = b.place::<u32>("Stock");
    let boxed = b.place::<u32>("Box");
    let tray = b.place::<u32>("Tray");
    b.minimum(stock, 1);
    b.capacity(stock, 8);
    b.capacity(boxed, 4);
    b.seed(stock, [1, 2, 3, 4, 5]);
    b.seed(boxed, [0]);
    fn shape<F>(f: F) -> F
    where
        F: for<'a> Fn(
            Candidates<'a, u32>,
            &'a Level<i64>,
            &'a Level<i64>,
        ) -> Option<(Vec<&'a u32>,)>,
    {
        f
    }
    let put = b
        .transition(
            "Put",
            (
                TakeArc::new(stock).named("first"),
                ResetArc::new(stock).named("xs"),
            ),
            (
                boxed.named("box").count(2),
                tray.named("tray").at_most_any(),
            ),
            |first: Lent<u32>, xs: Vec<Lent<u32>>| {
                (
                    vec![*first, *first],
                    xs.iter().map(|x| **x).collect::<Vec<u32>>(),
                )
            },
        )
        .inline()
        .binding_function(BindingFunction::function(
            "chosen",
            ("xs", "box", "tray"),
            ("xs",),
            shape(move |xs, boxed, _tray| {
                record
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push([*xs.level(), *boxed]);
                Some((first(&xs, 1),))
            }),
        ))
        .id();
    let net = b.build().expect("the net builds");
    let _ = status(&net, put);
    let [stock_level, box_level] = handed.lock().unwrap_or_else(PoisonError::into_inner)[0];
    assert_eq!(
        figures(&stock_level),
        (4, 0, 0, 1, Some(8), 3, Some(4)),
        "the engine's take gone from what is present, its room given back"
    );
    assert_eq!(
        figures(&box_level),
        (1, 0, 2, 0, Some(4), 1, Some(1)),
        "the fixed output arc's most counted as coming"
    );
}

#[test]
fn the_level_of_a_place_without_a_capacity_counts_what_firings_took_and_nothing_coming() {
    let handed: Arc<Mutex<Vec<Level<i64>>>> = Arc::default();
    let record = Arc::clone(&handed);
    let mut b = NetBuilder::new();
    let stock = b.place::<u32>("Stock");
    let out = b.place::<u32>("Out");
    b.seed(stock, [1, 2, 3]);
    let hold = b
        .transition(
            "Hold",
            (TakeArc::new(stock).named("x"),),
            (out.named("x"),),
            |x: Lent<u32>| (*x,),
        )
        .inline()
        .waits_for_launch()
        .id();
    let take = b
        .transition(
            "Take",
            (ResetArc::new(stock).named("xs"),),
            (out.named("count"),),
            |xs: Vec<Lent<u32>>| (u32::try_from(xs.len()).unwrap_or(0),),
        )
        .inline()
        .binding_function(BindingFunction::function(
            "chosen",
            ("xs",),
            ("xs",),
            deciding(move |xs: Candidates<'_, u32>| {
                record
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(*xs.level());
                Some((Vec::new(),))
            }),
        ))
        .id();
    let mut net = b.build().expect("the net builds");
    net.fire(hold).expect("reserved").expect("named");
    let _ = status(&net, take);
    let last = *handed
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .last()
        .expect("asked");
    assert_eq!(figures(&last), (2, 1, 0, 0, None, 2, None));
}

#[test]
fn a_survey_it_reads_is_what_the_engine_s_picks_leave() {
    let asked = Asked::default();
    let record = asked.clone();
    let mut b = NetBuilder::new();
    let stock = b.place::<u32>("Stock");
    let shelf = b.place::<u32>("Shelf");
    let out = b.place::<u32>("Out");
    b.seed(stock, [1, 2]);
    b.seed(shelf, [5, 6, 7]);
    fn shape<F>(f: F) -> F
    where
        F: for<'a> Fn(Candidates<'a, u32>, &'a [&'a u32]) -> Option<(Vec<&'a u32>,)>,
    {
        f
    }
    b.transition(
        "Count",
        (
            TakeArc::new(shelf).named("first"),
            ResetArc::new(stock).named("xs"),
            SurveyArc::new(shelf).named("seen"),
        ),
        (out.named("count"),),
        |_: Lent<u32>, _: Vec<Lent<u32>>, seen: Vec<&u32>| (u32::try_from(seen.len()).unwrap_or(0),),
    )
    .inline()
    .binding_function(BindingFunction::function(
        "chosen",
        ("xs", "seen"),
        ("xs",),
        shape(move |xs, seen| {
            record.record(format!("{:?}", seen.iter().map(|x| **x).collect::<Vec<_>>()));
            Some((xs.to_vec(),))
        }),
    ));
    let mut net = b.build().expect("the net builds");
    net.check_kept_answers(false);
    net.fire(None).expect("fired");
    assert_eq!(asked.calls(), ["[6, 7]"]);
    assert_eq!(values(&net, out), [2]);
}

/// A bus: `Seats`, a port, of capacity 2, with `seated` riders in it.
fn bus(seated: u32) -> Net {
    let mut b = NetBuilder::new();
    let seats = b.place::<u32>("Seats");
    b.port(seats);
    b.capacity(seats, 2);
    b.seed(seats, 0..seated);
    b.build().expect("a bus")
}

#[test]
fn a_token_whose_net_lacks_the_room_its_arc_s_reach_needs_is_no_candidate() {
    let handed: Arc<Mutex<Vec<usize>>> = Arc::default();
    let record = Arc::clone(&handed);
    let mut b = NetBuilder::new();
    let stop = b.place_nested::<Net>("Stop");
    let gone = b.place_nested::<Net>("Gone");
    b.seed(stop, [bus(2), bus(0)]);
    let board = b
        .transition(
            "Board",
            (ResetArc::new(stop)
                .reaching([Reach::new("Seats").at_most(1)])
                .named("buses"),),
            (gone.named("gone").passing_on("buses"),),
            |buses: Vec<Lent<Net>>| (buses.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
        )
        .inline()
        .binding_function(BindingFunction::function(
            "every",
            ("buses",),
            ("buses",),
            deciding(move |buses: Candidates<'_, Net>| {
                record
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(buses.len());
                Some((buses.to_vec(),))
            }),
        ))
        .id();
    let mut net = b.build().expect("the net builds");
    net.check_kept_answers(false);
    net.fire(board).expect("fired");
    assert_eq!(
        *handed.lock().unwrap_or_else(PoisonError::into_inner),
        [1],
        "the full bus is no candidate"
    );
    assert_eq!((net.count(stop.id()), net.count(gone.id())), (1, 1));
}

// ----- What follows its answer -----------------------------------------------------

#[test]
fn the_transition_function_is_handed_the_tokens_oldest_first_whatever_the_order_given() {
    let handed: Arc<Mutex<Vec<Vec<u32>>>> = Arc::default();
    let record = Arc::clone(&handed);
    let mut b = NetBuilder::new();
    let stock = b.place::<u32>("Stock");
    let out = b.place::<u32>("Out");
    b.seed(stock, [1, 2, 3, 4]);
    b.transition(
        "Take",
        (ResetArc::new(stock).named("xs"),),
        (out.named("count"),),
        move |xs: Vec<Lent<u32>>| {
            record
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(xs.iter().map(|x| **x).collect());
            (u32::try_from(xs.len()).unwrap_or(0),)
        },
    )
    .inline()
    .binding_function(BindingFunction::function(
        "chosen",
        ("xs",),
        ("xs",),
        deciding(|xs: Candidates<'_, u32>| Some((vec![xs[3], xs[1]],))),
    ));
    let mut net = b.build().expect("the net builds");
    net.fire(None).expect("fired");
    assert_eq!(
        *handed.lock().unwrap_or_else(PoisonError::into_inner),
        [vec![2, 4]]
    );
    assert_eq!(values(&net, stock), [1, 3]);
}

#[test]
fn a_guard_naming_an_arc_it_decides_is_asked_after_it_of_its_answer() {
    let asked = Asked::default();
    let (chosen, enough, first_order) = (asked.clone(), asked.clone(), asked.clone());
    let mut b = NetBuilder::new();
    let orders = b.place::<u32>("Orders");
    let items = b.place::<u32>("Items");
    let packed = b.place::<u32>("Packed");
    b.seed(orders, [1, 2]);
    b.seed(items, [5, 6, 7]);
    b.transition(
        "Pack",
        (
            TakeArc::new(orders).named("order"),
            ResetArc::new(items).named("items"),
        ),
        (packed.named("packed"),),
        |order: Lent<u32>, _: Vec<Lent<u32>>| (*order,),
    )
    .inline()
    .guard(Guard::all_of([
        Guard::function("enough", ("items",), move |items: &[&u32]| {
            enough.record(format!(
                "enough({:?})",
                items.iter().map(|x| **x).collect::<Vec<_>>()
            ));
            items.len() == 2
        }),
        Guard::function("first", ("order",), move |order: &u32| {
            first_order.record(format!("first({order})"));
            true
        }),
    ]))
    .binding_function(BindingFunction::function(
        "chosen",
        ("order", "items"),
        ("items",),
        with_one(move |order, items| {
            chosen.record(format!(
                "chosen({order}, {:?})",
                items.iter().map(|x| **x).collect::<Vec<_>>()
            ));
            Some((first(&items, i64::from(*order)),))
        }),
    ));
    let mut net = b.build().expect("the net builds");
    net.check_kept_answers(false);
    net.fire(None).expect("fired");
    assert_eq!(
        asked.calls(),
        [
            "first(1)",
            "chosen(1, [5, 6, 7])",
            "enough([5])",
            "first(2)",
            "chosen(2, [5, 6, 7])",
            "enough([5, 6])"
        ],
        "the engine's next choice where the guard after the function refuses"
    );
    assert_eq!(values(&net, orders), [1]);
    assert_eq!(values(&net, items), [7]);
    assert_eq!(values(&net, packed), [2]);
}

#[test]
fn an_output_arc_whose_number_follows_an_arc_it_decides_reserves_room_for_what_it_chose() {
    let mut b = NetBuilder::new();
    let stock = b.place::<u32>("Stock");
    let bin = b.place::<u32>("Bin");
    b.capacity(bin, 5);
    b.seed(stock, [1, 2, 3, 4]);
    b.transition(
        "Move",
        (ResetArc::new(stock).named("xs"),),
        (bin.named("moved").passing_on("xs"),),
        |xs: Vec<Lent<u32>>| (xs.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
    )
    .inline()
    .waits_for_launch()
    .binding_function(BindingFunction::function(
        "two",
        ("xs",),
        ("xs",),
        deciding(|xs: Candidates<'_, u32>| Some((first(&xs, 2),))),
    ));
    let mut net = b.build().expect("the net builds");
    net.record_events(true);
    net.fire(None).expect("reserved");
    let reserved: Vec<Vec<(String, u32)>> = net
        .drain_events()
        .filter_map(|event| match event {
            Event::Reserved { room_reserved, .. } => Some(
                room_reserved
                    .into_iter()
                    .map(|room| (room.name, room.room))
                    .collect(),
            ),
            _ => None,
        })
        .collect();
    assert_eq!(reserved, [vec![("Bin".to_owned(), 2)]]);
    assert_eq!(net.holding(bin.id()).coming, 2);
}

#[test]
fn an_arc_of_all_it_leaves_to_the_default_takes_what_fits_after_its_answer() {
    let mut b = NetBuilder::new();
    let a = b.place::<u32>("A");
    let bb = b.place::<u32>("B");
    let boxed = b.place::<u32>("Box");
    b.capacity(boxed, 4);
    b.seed(a, [1, 2]);
    b.seed(bb, [3, 4, 5, 6]);
    let pass = |tokens: Vec<Lent<u32>>| tokens.into_iter().map(Lent::pass_on).collect::<Vec<_>>();
    b.transition(
        "Fill",
        (ResetArc::new(a).named("a"), ResetArc::new(bb).named("b")),
        (
            boxed.named("out_a").passing_on("a"),
            boxed.named("out_b").passing_on("b"),
        ),
        move |a: Vec<Lent<u32>>, b: Vec<Lent<u32>>| (pass(a), pass(b)),
    )
    .inline()
    .binding_function(BindingFunction::function(
        "one",
        ("a",),
        ("a",),
        deciding(|a: Candidates<'_, u32>| Some((first(&a, 1),))),
    ));
    let mut net = b.build().expect("the net builds");
    net.record_events(true);
    net.fire(None).expect("fired");
    assert_eq!(values(&net, a), [2]);
    assert_eq!(values(&net, bb), [6]);
    assert_eq!(values(&net, boxed), [1, 3, 4, 5]);
    let left = left_behind(&mut net);
    assert_eq!(
        left.iter()
            .map(|left| (left.arc.as_str(), left.left, left.name.as_str(), left.limit))
            .collect::<Vec<_>>(),
        [("b", 1, "Box", Limit::Room)]
    );
}

#[test]
fn its_answer_is_fixed_at_the_reservation_and_a_launch_asks_it_nothing() {
    let asked = Asked::default();
    let record = asked.clone();
    let mut b = NetBuilder::new();
    let stock = b.place::<u32>("Stock");
    let out = b.place::<u32>("Out");
    b.seed(stock, [1, 2, 3]);
    let take = b
        .transition(
            "Take",
            (ResetArc::new(stock).named("xs"),),
            (out.named("count"),),
            |xs: Vec<Lent<u32>>| (u32::try_from(xs.len()).unwrap_or(0),),
        )
        .inline()
        .waits_for_launch()
        .binding_function(BindingFunction::function(
            "two",
            ("xs",),
            ("xs",),
            deciding(move |xs: Candidates<'_, u32>| {
                record.record(format!("{:?}", xs.iter().map(|x| **x).collect::<Vec<_>>()));
                Some((first(&xs, 2),))
            }),
        ))
        .id();
    let mut net = b.build().expect("the net builds");
    net.check_kept_answers(false);
    let reserved = net.fire(take).expect("reserved").expect("named");
    assert_eq!(asked.calls(), ["[1, 2, 3]"]);
    assert_eq!(values(&net, stock), [3], "taken at the reservation");
    net.launch(reserved.id(), Value::None).expect("launched");
    assert_eq!(asked.calls(), ["[1, 2, 3]"]);
    assert_eq!(values(&net, out), [2]);
}

#[test]
fn a_priority_function_is_handed_the_binding_with_its_answer() {
    let handed: Arc<Mutex<Vec<Vec<u32>>>> = Arc::default();
    let record = Arc::clone(&handed);
    let t = taking_with(
        deciding(|xs: Candidates<'_, u32>| Some((xs[1..3].to_vec(),))),
        &[1, 2, 3, 4],
        0,
        0,
        move |take| {
            take.priority(Priority::function(
                "urgency",
                ("xs",),
                move |xs: &[&u32]| {
                    record
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(xs.iter().map(|x| **x).collect());
                    1.0
                },
            ));
        },
    );
    let mut net = t.net;
    net.check_kept_answers(false);
    assert_eq!(status(&net, t.take).priority, Some(1.0));
    assert_eq!(
        *handed.lock().unwrap_or_else(PoisonError::into_inner),
        [vec![2, 3]]
    );
}

#[test]
fn the_enabling_degree_asks_again_with_what_earlier_firings_take_set_aside() {
    let asked = Asked::default();
    let record = asked.clone();
    let t = taking_with(
        deciding(move |xs: Candidates<'_, u32>| {
            record.record(format!("{:?}", xs.iter().map(|x| **x).collect::<Vec<_>>()));
            (xs.len() >= 2).then(|| (first(&xs, 2),))
        }),
        &[1, 2, 3, 4, 5],
        0,
        0,
        |take| {
            take.auto_concurrency(3);
        },
    );
    let mut net = t.net;
    net.check_kept_answers(false);
    assert_eq!(status(&net, t.take).enabling_degree, 2);
    assert_eq!(asked.calls(), ["[1, 2, 3, 4, 5]", "[3, 4, 5]", "[5]"]);
}

#[test]
fn with_a_binding_function_the_enabling_degree_reckons_the_room_earlier_firings_reserve() {
    fn two<'a>(xs: Candidates<'a, u32>, moved: &Level<i64>) -> Option<(Vec<&'a u32>,)> {
        let took = (xs.len() as i64).min(2).min(moved.room.unwrap_or(0));
        (took > 0).then(|| (first(&xs, took),))
    }
    let mut b = NetBuilder::new();
    let stock = b.place::<u32>("Stock");
    let bin = b.place::<u32>("Bin");
    b.capacity(bin, 3);
    b.seed(stock, [1, 2, 3, 4, 5]);
    let moving = b
        .transition(
            "Move",
            (ResetArc::new(stock).named("xs"),),
            (bin.named("moved").passing_on("xs"),),
            |xs: Vec<Lent<u32>>| (xs.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
        )
        .inline()
        .auto_concurrency(3)
        .binding_function(BindingFunction::function(
            "two",
            ("xs", "moved"),
            ("xs",),
            two,
        ))
        .id();
    let mut net = b.build().expect("the net builds");
    assert_eq!(
        status(&net, moving).enabling_degree,
        2,
        "2, then 1 in the room left"
    );
    net.fire(moving).expect("fired");
    assert_eq!(values(&net, bin), [1, 2], "the binding a launch takes");
}
