//! The standard binding functions and amounts: "as much as fits" gives a named
//! amount, the largest that fits at every arc that names it, within the arcs'
//! limits, and "cut to limits" cuts a designer's amount down to the smallest
//! most of the arcs that share it (`rules/enabling.md` 22 and 23).

use std::sync::{Arc, Mutex};

use petritype::control::Value;
use petritype::{
    AmountArc, AnyAmount, BindingFunction, BindingFunctionInfo, Candidates, Event, Launch, Lent,
    NamedAmountArc, Net, NetBuilder, NoFunction, Parameter, QuantityRef, ResetArc, TakeArc,
    TransitionBuilder, TransitionId,
};

type Limits<Q> = fn(NamedAmountArc<Q>) -> NamedAmountArc<Q>;

/// What `Move` moves `x` between, and the limits of its two arcs.
struct Moving<Q> {
    vat: Q,
    take: Limits<Q>,
    put: Limits<Q>,
    /// What `Tank` holds and its capacity.
    tank: Option<(Q, Q)>,
    /// The tolerance of `Vat`, and of `Tank`.
    near: [Option<f64>; 2],
    minimum: Q,
}

fn holding<Q: Default>(vat: Q) -> Moving<Q> {
    Moving {
        vat,
        take: |arc| arc,
        put: |arc| arc,
        tank: None,
        near: [None; 2],
        minimum: Q::default(),
    }
}

struct Moved<Q> {
    net: Net,
    vat: QuantityRef<Q>,
    tank: QuantityRef<Q>,
    moves: TransitionId,
}

fn fits() -> BindingFunction {
    BindingFunction::as_much_as_fits("x")
}

macro_rules! moves {
    ($number:ty, |$b:ident, $vat:ident, $tank:ident, $near:ident| $near_of:block) => {
        impl Moving<$number> {
            fn by(self, function: BindingFunction) -> Moved<$number> {
                self.beside(function, |_, _| {})
            }

            fn beside(
                self,
                function: BindingFunction,
                more: impl FnOnce(&mut TransitionBuilder<'_, NoFunction>, QuantityRef<$number>),
            ) -> Moved<$number> {
                let mut builder = NetBuilder::new();
                let $b = &mut builder;
                $b.exposed();
                let $vat = $b.quantitative_place::<$number>("Vat");
                $b.seed_amount($vat, self.vat);
                $b.minimum($vat, self.minimum);
                let $tank = $b.quantitative_place::<$number>("Tank");
                if let Some((amount, capacity)) = self.tank {
                    $b.seed_amount($tank, amount);
                    $b.capacity($tank, capacity);
                }
                let $near = self.near;
                $near_of
                $b.param("limit", 4 as $number);
                let mut moves = $b.transition_no_function("Move");
                moves
                    .amount_arc((self.take)($vat.take_named("x")).named("vat"))
                    .amount_arc((self.put)($tank.put_named("x")).named("tank"))
                    .binding_function(function);
                more(&mut moves, $vat);
                let moves = moves.id();
                let mut net = builder.build().expect("it is declared well");
                net.record_events(true);
                Moved {
                    net,
                    vat: $vat,
                    tank: $tank,
                    moves,
                }
            }
        }

        impl Moved<$number> {
            /// What stands in `Vat` and in `Tank` once `Move` has fired.
            fn fired(&mut self) -> ($number, $number) {
                let fired = self.net.fire_with(self.moves, Launch::WAIT);
                fired.expect("it can launch");
                (self.net.level(self.vat).amount, self.net.level(self.tank).amount)
            }
        }
    };
}
moves!(i64, |_b, _vat, _tank, near| {
    assert_eq!(near, [None; 2]);
});
moves!(f64, |b, vat, tank, near| {
    for (place, near) in [vat, tank].into_iter().zip(near) {
        if let Some(near) = near {
            b.tolerance(place, near);
        }
    }
});

impl<Q> Moved<Q> {
    fn stands(&self) -> (bool, u32, Option<String>) {
        stands(&self.net, self.moves)
    }
}

/// Whether it is enabled, its enabling degree, and what holds it back.
fn stands(net: &Net, transition: TransitionId) -> (bool, u32, Option<String>) {
    let status = net.transition_status(transition).expect("its status");
    let held_back = status.held_back.map(|reason| reason.to_string());
    (status.enabled, status.enabling_degree, held_back)
}

fn held(words: &str) -> (bool, u32, Option<String>) {
    (false, 0, Some(words.to_owned()))
}

// ----- as much as fits ------------------------------------------------------------

#[test]
fn it_moves_the_most_that_fits_at_every_arc_within_their_limits() {
    let ten = || holding(10);
    assert_eq!(ten().by(fits()).fired(), (0, 10));
    assert_eq!(
        Moving {
            minimum: 4,
            ..ten()
        }
        .by(fits())
        .fired(),
        (4, 6)
    );
    let into_7 = || Moving {
        tank: Some((0, 7)),
        ..ten()
    };
    assert_eq!(into_7().by(fits()).fired(), (3, 7));
    let take: Limits<i64> = |arc| arc.at_most(5);
    assert_eq!(Moving { take, ..into_7() }.by(fits()).fired(), (5, 5));
    let put: Limits<i64> = |arc| arc.at_most(3);
    assert_eq!(Moving { take, put, ..ten() }.by(fits()).fired(), (7, 3));
    let take: Limits<i64> = |arc| arc.at_least(2);
    let put: Limits<i64> = |arc| arc.at_least(3).at_most(3);
    assert_eq!(Moving { take, put, ..ten() }.by(fits()).fired(), (7, 3));
    let mut beside_a_read = ten().beside(fits(), |moves, vat| {
        moves.amount_arc(vat.read(8).named("gauge"));
    });
    assert_eq!(beside_a_read.fired(), (8, 2));
}

#[test]
fn nothing_can_move_where_that_is_below_the_largest_least_and_what_holds_it_back_is_told() {
    let take: Limits<i64> = |arc| arc.at_least(2);
    let put: Limits<i64> = |arc| arc.at_least(4);
    let moved = Moving {
        take,
        put,
        ..holding(3)
    }
    .by(fits());
    let words = "place \"Vat\" keeps 0 and holds 3, so 3 may be taken and not the 4 of input arc \
                 \"vat\"";
    assert_eq!(moved.stands(), held(words));
    let tank = Some((0, 3));
    let moved = Moving {
        take: put,
        tank,
        ..holding(10)
    }
    .by(fits());
    let words = "place \"Tank\" has a capacity of 3 and holds 0, so it has room for 3 and not for \
                 the 4 of output arc \"tank\"";
    assert_eq!(moved.stands(), held(words));
    let nothing = holding(0).by(fits());
    assert_eq!(nothing.stands(), (false, 0, None), "0 would move nothing");
}

#[test]
fn beside_a_token_an_amount_of_0_fits_with_no_least() {
    let build = |least: i64| {
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place::<i64>("Vat");
        let slips = b.place::<u32>("Slips");
        b.seed(slips, [1]);
        let moves = b
            .transition_no_function("Move")
            .input_arc(TakeArc::new(slips).named("slip"))
            .amount_arc(vat.take_named("x").at_least(least).named("vat"))
            .binding_function(fits())
            .id();
        let net = b.build().unwrap();
        let (enabled, degree, _) = stands(&net, moves);
        (enabled, degree)
    };
    assert_eq!((build(0), build(1)), ((true, 1), (false, 0)));
}

#[test]
fn a_limit_that_is_a_parameter_bounds_it_as_it_stands() {
    let take: Limits<i64> = |arc| arc.at_least(3).at_most(Parameter::named("limit"));
    let mut moved = Moving {
        take,
        ..holding(10)
    }
    .beside(fits(), |moves, _| {
        moves.auto_concurrency(5);
    });
    assert_eq!(moved.stands(), (true, 2, None));
    moved.net.set_param("limit", 10_i64).unwrap();
    assert_eq!(moved.stands(), (true, 1, None));
    assert_eq!(moved.fired(), (0, 10));
}

/// Each further firing has what fits beside those before it: 4, 4 and 2 of 10.
#[test]
fn each_further_firing_has_what_the_ones_before_it_leave() {
    for real in [false, true] {
        let more = |moves: &mut TransitionBuilder<'_, NoFunction>| {
            moves.auto_concurrency(5);
        };
        let stands = if real {
            let take: Limits<f64> = |arc| arc.at_most(4.0);
            let moved = Moving {
                take,
                ..holding(10.0)
            };
            moved.beside(fits(), |moves, _| more(moves)).stands()
        } else {
            let take: Limits<i64> = |arc| arc.at_most(4);
            let moved = Moving {
                take,
                ..holding(10)
            };
            moved.beside(fits(), |moves, _| more(moves)).stands()
        };
        assert_eq!(stands, (true, 3, None));
    }
}

#[test]
fn it_fills_and_empties_to_the_limit_itself() {
    let mut b = NetBuilder::new();
    b.exposed();
    let dissolved = b.quantitative_place::<f64>("Dissolved");
    b.seed_amount(dissolved, 0.3);
    b.capacity(dissolved, 0.9);
    let vat = b.quantitative_place::<f64>("Vat");
    b.seed_amount(vat, 0.7);
    b.minimum(vat, 0.1);
    let fill = b
        .transition_no_function("Fill")
        .amount_arc(dissolved.put_named("x").named("gas"))
        .binding_function(fits())
        .id();
    let empty = b
        .transition_no_function("Empty")
        .waits_for_launch()
        .amount_arc(vat.take_named("x").named("wine"))
        .binding_function(fits())
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    net.fire(fill).unwrap();
    assert_eq!(net.level(dissolved).amount, 0.9);
    let first = net.drain_events().next();
    let Some(Event::Launched { amounts, .. }) = first else {
        panic!("{first:?}")
    };
    assert_eq!(amounts[0].amount, AnyAmount::Real(0.600_000_000_000_000_1));
    net.fire(empty).unwrap();
    assert_eq!(net.level(vat).amount, 0.099_999_999_999_999_98);
    net.launch(empty, Value::None).unwrap();
    assert_eq!(net.level(vat).amount, 0.1);
}

/// `Stir` on the one place `Mix`.
fn stirring<Q>(
    mix: impl FnOnce(&mut NetBuilder) -> QuantityRef<Q>,
    stir: impl FnOnce(&mut TransitionBuilder<'_, NoFunction>, QuantityRef<Q>),
) -> (Net, QuantityRef<Q>, TransitionId)
where
    QuantityRef<Q>: Copy,
{
    let mut b = NetBuilder::new();
    let mix = mix(&mut b);
    let mut stirs = b.transition_no_function("Stir");
    stirs.binding_function(fits());
    stir(&mut stirs, mix);
    let id = stirs.id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    (net, mix, id)
}

#[test]
fn beside_a_fixed_take_there_it_gives_the_room_that_take_leaves() {
    let mix = |b: &mut NetBuilder| {
        let mix = b.quantitative_place::<f64>("Mix");
        b.seed_amount(mix, 0.3);
        b.capacity(mix, 0.5);
        mix
    };
    let (mut net, mix, stir) = stirring(mix, |stir, mix| {
        stir.amount_arc(mix.take(0.1).named("out"))
            .amount_arc(mix.put_named("x").named("back"));
    });
    net.fire(stir).unwrap();
    assert_eq!(net.level(mix).amount, 0.5);
}

#[test]
fn what_is_put_back_where_it_is_taken_sets_no_bound() {
    let mix = |b: &mut NetBuilder| {
        let mix = b.quantitative_place::<i64>("Mix");
        b.seed_amount(mix, 5);
        b.capacity(mix, 5);
        mix
    };
    let (mut net, mix, stir) = stirring(mix, |stir, mix| {
        stir.amount_arc(mix.take_named("x").named("out"))
            .amount_arc(mix.put_named("x").named("back"));
    });
    net.fire_with(stir, Launch::WAIT).unwrap();
    let first = net.drain_events().next();
    let Some(Event::Launched { amounts, .. }) = first else {
        panic!("{first:?}")
    };
    assert_eq!(amounts[0].amount, AnyAmount::Whole(5));
    assert_eq!(net.level(mix).amount, 5);
}

/// The point the owner has not decided: the least is judged by the tolerance of
/// the place that bounds the amount, and then every arc's by its own place's.
#[test]
fn with_a_tolerance_the_least_is_judged_with_that_of_the_place_that_bounds_the_amount() {
    let one: Limits<f64> = |arc| arc.at_least(1.0);
    let enabled = |moving: Moving<f64>| {
        let (enabled, degree, _) = moving.by(fits()).stands();
        assert_eq!(degree, u32::from(enabled));
        enabled
    };
    let vat_near = [Some(0.1), None];
    let from = |vat: f64| Moving {
        take: one,
        near: vat_near,
        ..holding(vat)
    };
    let mut moved = from(0.95).by(fits());
    assert_eq!(
        moved.fired(),
        (0.0, 0.95),
        "the answer is the figure itself"
    );
    assert!(!enabled(from(0.85)));
    let tank = Some((0.0, 0.95));
    assert!(
        !enabled(Moving { tank, ..from(5.0) }),
        "Tank bounds it, with no tolerance"
    );
    let near_tank = Moving {
        put: one,
        tank: Some((0.5, 1.45)),
        near: [None, Some(0.1)],
        ..holding(5.0)
    };
    assert!(enabled(near_tank));
    assert!(
        enabled(Moving { tank, ..from(0.95) }),
        "of two that bound it alike the first"
    );
    let by_tank = Moving {
        put: one,
        near: vat_near,
        ..holding(0.95)
    };
    assert!(
        !enabled(by_tank),
        "the arc into Tank is judged by Tank's, which has none"
    );
}

/// What a net of `Vat` and `Tank` is refused with, whose `Move` has these arcs.
fn refusal(
    function: BindingFunction,
    arcs: impl FnOnce(&mut TransitionBuilder<'_, NoFunction>, QuantityRef<i64>, QuantityRef<i64>),
) -> Option<String> {
    let mut b = NetBuilder::new();
    b.param("load", 3_i64);
    let vat = b.quantitative_place::<i64>("Vat");
    let tank = b.quantitative_place::<i64>("Tank");
    let mut moves = b.transition_no_function("Move");
    moves.binding_function(function);
    arcs(&mut moves, vat, tank);
    b.build().err().map(|refused| refused.to_string())
}

#[test]
fn beside_another_named_amount_it_is_refused() {
    let refused = refusal(fits(), |moves, vat, tank| {
        moves
            .amount_arc(vat.take_named("x").named("vat"))
            .amount_arc(tank.put_named("y").named("tank"));
    });
    assert_eq!(
        refused.as_deref(),
        Some(
            "transition \"Move\" names the amount \"y\", along output arc \"tank\", and its binding \
             function \"as_much_as_fits\" gives the amount \"x\" alone"
        )
    );
}

#[test]
fn where_nothing_bounds_the_amount_it_is_refused() {
    let refused = refusal(fits(), |moves, _, tank| {
        moves.amount_arc(tank.put_named("x").at_least(2).named("tank"));
    });
    assert_eq!(
        refused.as_deref(),
        Some(
            "the binding function \"as_much_as_fits\" of transition \"Move\" gives the amount \"x\", \
             and nothing bounds it, so there is no largest that fits: no arc that moves it takes it, \
             declares an at_most, or puts it into a place with a capacity"
        )
    );
    let most = |moves: &mut TransitionBuilder<'_, NoFunction>, _, tank: QuantityRef<i64>| {
        let load = Parameter::named("load");
        moves.amount_arc(tank.put_named("x").at_most(load).named("tank"));
    };
    assert_eq!(refusal(fits(), most), None);
}

#[test]
fn it_is_read_back_with_the_name_it_was_given() {
    assert_eq!(
        fits().info(),
        BindingFunctionInfo::AsMuchAsFits { arc: "x" }
    );
}

/// An arc of all tokens beside it takes the default.
#[test]
fn an_arc_of_all_beside_it_takes_what_fits() {
    let mut b = NetBuilder::new();
    let cases = b.place::<u32>("Cases");
    b.seed(cases, [1, 2, 3]);
    let fuel = b.quantitative_place::<i64>("Fuel");
    b.seed_amount(fuel, 9);
    let load = b
        .transition(
            "Load",
            (ResetArc::new(cases).at_most(2).named("cases"),),
            (),
            |_: Vec<Lent<u32>>| (),
        )
        .inline()
        .amount_arc(fuel.take_named("x").at_most(4).named("fuel"))
        .binding_function(fits())
        .id();
    let mut net = b.build().unwrap();
    net.fire(load).unwrap();
    assert_eq!((net.count(cases.id()), net.level(fuel).amount), (1, 5));
}

// ----- cut to limits --------------------------------------------------------------

/// A designer's `wish`, which gives `$gives` and notes what it is handed, cut to
/// the limits.
macro_rules! cutting {
    ($number:ty, $gives:expr) => {
        cutting!($number, $gives, &Arc::default())
    };
    ($number:ty, $gives:expr, $seen:expr) => {{
        let seen: Arc<Mutex<Vec<AmountArc<$number>>>> = Arc::clone($seen);
        let wish = move |vat: &AmountArc<$number>| {
            seen.lock().unwrap().push(*vat);
            let gives: Option<$number> = $gives;
            gives.map(|x| (x,))
        };
        BindingFunction::cut_to_limits("wish", ("vat",), ("x",), wish)
    }};
}

#[test]
fn cut_to_limits_cuts_an_amount_down_to_the_smallest_most_of_the_arcs_that_share_it() {
    let (three, four, five, nine): (Limits<i64>, Limits<i64>, Limits<i64>, Limits<i64>) = (
        |arc| arc.at_most(3),
        |arc| arc.at_most(4),
        |arc| arc.at_most(5),
        |arc| arc.at_most(9),
    );
    let none: Limits<i64> = |arc| arc;
    for ((take, handed), put, moved) in [
        ((five, Some(5)), three, 3),
        ((three, Some(3)), five, 3),
        ((none, None), four, 4),
        ((nine, Some(9)), none, 8),
        ((none, None), none, 8),
    ] {
        let seen: Arc<Mutex<Vec<AmountArc<i64>>>> = Arc::default();
        let wish = cutting!(i64, Some(8), &seen);
        let mut net = Moving {
            take,
            put,
            ..holding(10)
        }
        .by(wish);
        net.net.check_kept_answers(false);
        assert_eq!(net.fired(), (10 - moved, moved));
        let first = seen.lock().unwrap()[0];
        assert_eq!(
            first.at_most, handed,
            "the function is handed the limits all the same"
        );
    }
}

#[test]
fn cut_to_limits_still_moves_nothing_below_a_least_and_judges_what_is_left_by_the_places() {
    let take: Limits<i64> = |arc| arc.at_least(3).at_most(5);
    let moved = Moving {
        take,
        ..holding(10)
    }
    .by(cutting!(i64, Some(2)));
    assert_eq!(moved.stands(), (false, 0, None));
    let take: Limits<i64> = |arc| arc.at_most(5);
    let moved = Moving {
        take,
        ..holding(10)
    }
    .by(cutting!(i64, None));
    assert_eq!(moved.stands(), (false, 0, None));
    let moved = Moving { take, ..holding(4) }.by(cutting!(i64, Some(8)));
    let words = "place \"Vat\" keeps 0 and holds 4, so 4 may be taken and not the 5 of input arc \
                 \"vat\"";
    assert_eq!(moved.stands(), held(words));
}

#[test]
fn cut_to_limits_judges_the_answer_before_it_cuts_it() {
    let take: Limits<f64> = |arc| arc.at_most(5.0);
    let mut moved = Moving {
        take,
        ..holding(10.0)
    }
    .by(cutting!(f64, Some(f64::INFINITY)));
    let fire = std::panic::AssertUnwindSafe(|| moved.fired());
    let payload = std::panic::catch_unwind(fire).unwrap_err();
    assert_eq!(
        payload.downcast_ref::<String>().expect("words"),
        "the binding function \"wish\" of transition \"Move\": the amount \"x\" it answered is inf: \
         a real number is finite"
    );
}

#[test]
fn cut_to_limits_cuts_tokens_and_amounts_of_one_answer() {
    fn everything<'a>(
        cases: Candidates<'a, u32>,
        _: &AmountArc<i64>,
    ) -> Option<(Vec<&'a u32>, i64)> {
        Some((cases.to_vec(), 7))
    }
    let mut b = NetBuilder::new();
    let shelf = b.place::<u32>("Shelf");
    b.seed(shelf, [1, 2, 3]);
    let fuel = b.quantitative_place::<i64>("Fuel");
    b.seed_amount(fuel, 9);
    let load = b
        .transition(
            "Load",
            (ResetArc::new(shelf).at_most(2).named("cases"),),
            (),
            |_: Vec<Lent<u32>>| (),
        )
        .inline()
        .amount_arc(fuel.take_named("litres").at_most(4).named("fuel"))
        .binding_function(BindingFunction::cut_to_limits(
            "everything",
            ("cases", "fuel"),
            ("cases", "litres"),
            everything,
        ))
        .id();
    let mut net = b.build().unwrap();
    net.fire(load).unwrap();
    let left: Vec<u32> = net
        .tokens(shelf.id())
        .map(|(_, case)| *case.downcast_ref().unwrap())
        .collect();
    assert_eq!((left, net.level(fuel).amount), (vec![3], 5));
}
