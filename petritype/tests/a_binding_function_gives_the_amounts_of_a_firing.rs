//! A transition's binding function gives every amount its arcs name, with the
//! tokens of the arcs it decides, in one answer: what it is handed, how its
//! answer is judged against each arc's limits and each place's, and what a
//! firing then holds (`rules/enabling.md` 16 to 21,
//! `rules/quantitative-places.md` 27, 40 to 43).

use std::sync::{Arc, Mutex};

use petritype::control::Value;
use petritype::drivers::{self, Limits, Mode};
use petritype::{
    AmountArc, AmountDoes, AnyAmount, AnyLevel, BindingFunction, BuildError, Candidates, Event,
    FiringAmount, Guard, Launch, Lent, Level, NamedAmountArc, Net, NetBuilder, NetError,
    NoFunction, NotEnabledReason, Outcome, Parameter, PlaceId, Priority, QuantityRef, ReadArc,
    ResetArc, TakeArc, Timing, TransitionBuilder, TransitionId,
};

type Seen<Q> = Arc<Mutex<Vec<AmountArc<Q>>>>;

/// What `Draw` moves the amount `x` between, and the limits of its two arcs.
struct Drawing<Q> {
    vat: Q,
    minimum: Q,
    take: fn(NamedAmountArc<Q>) -> NamedAmountArc<Q>,
    put: fn(NamedAmountArc<Q>) -> NamedAmountArc<Q>,
    /// What `Tank` holds and its capacity.
    tank: Option<(Q, Q)>,
}

/// `Vat` holds this much, and nothing has a limit.
fn holding<Q: Default>(vat: Q) -> Drawing<Q> {
    Drawing {
        vat,
        minimum: Q::default(),
        take: |arc| arc,
        put: |arc| arc,
        tank: None,
    }
}

struct Drawn<Q> {
    net: Net,
    vat: QuantityRef<Q>,
    tank: QuantityRef<Q>,
    draw: TransitionId,
}

macro_rules! draws {
    ($number:ty) => {
        impl Drawing<$number> {
            /// The net of `Draw`, which moves what `function` gives from `Vat` into
            /// `Tank`; `more` declares the rest of it.
            fn with(
                self,
                function: BindingFunction,
                more: impl FnOnce(&mut TransitionBuilder<'_, NoFunction>, QuantityRef<$number>),
            ) -> Drawn<$number> {
                self.beside(function, |_| (), |draw, vat, ()| more(draw, vat))
            }

            /// The same, `places` declared first and handed to `more`.
            fn beside<P>(
                self,
                function: BindingFunction,
                places: impl FnOnce(&mut NetBuilder) -> P,
                more: impl FnOnce(&mut TransitionBuilder<'_, NoFunction>, QuantityRef<$number>, P),
            ) -> Drawn<$number> {
                let mut b = NetBuilder::new();
                b.exposed();
                let vat = b.quantitative_place::<$number>("Vat");
                b.seed_amount(vat, self.vat);
                b.minimum(vat, self.minimum);
                let tank = b.quantitative_place::<$number>("Tank");
                if let Some((amount, capacity)) = self.tank {
                    b.seed_amount(tank, amount);
                    b.capacity(tank, capacity);
                }
                b.param("few", 1_i64);
                b.param("load", 3_i64);
                let places = places(&mut b);
                let mut draw = b.transition_no_function("Draw");
                draw.amount_arc((self.take)(vat.take_named("x")).named("vat"))
                    .amount_arc((self.put)(tank.put_named("x")).named("tank"))
                    .binding_function(function);
                more(&mut draw, vat, places);
                let draw = draw.id();
                let mut net = b.build().expect("it is declared well");
                net.record_events(true);
                Drawn {
                    net,
                    vat,
                    tank,
                    draw,
                }
            }

            fn drawn(self, function: BindingFunction) -> Drawn<$number> {
                self.with(function, |_, _| {})
            }
        }
    };
}
draws!(i64);
draws!(f64);

impl<Q> Drawn<Q> {
    fn enabling(&self) -> (bool, u32) {
        enabling(&self.net, self.draw)
    }

    fn held_back(&self) -> Option<String> {
        held_back(&self.net, self.draw)
    }

    fn fire(&mut self) {
        fire(&mut self.net, self.draw);
    }

    /// What a fire of `Draw` is refused with.
    fn refused(&mut self) -> String {
        self.net.fire(self.draw).unwrap_err().to_string()
    }
}

impl Drawn<i64> {
    /// What stands in `Vat` and in `Tank`.
    fn amounts(&self) -> (i64, i64) {
        (
            self.net.level(self.vat).amount,
            self.net.level(self.tank).amount,
        )
    }
}

/// A binding function that answers `$gives` for `x`, whatever stands anywhere,
/// and notes what it is handed.
macro_rules! gives {
    ($number:ty, $gives:expr) => {
        gives!($number, $gives, &Seen::default())
    };
    ($number:ty, $gives:expr, $seen:expr) => {{
        let seen = Arc::clone($seen);
        BindingFunction::function("ask", ("vat",), ("x",), move |vat: &AmountArc<$number>| {
            seen.lock().unwrap().push(*vat);
            let gives: Option<$number> = $gives;
            gives.map(|x| (x,))
        })
    }};
}

fn asked<Q: Copy>(seen: &Seen<Q>) -> Vec<AmountArc<Q>> {
    seen.lock().unwrap().clone()
}

fn enabling(net: &Net, transition: TransitionId) -> (bool, u32) {
    let status = net.transition_status(transition).expect("its status");
    (status.enabled, status.enabling_degree)
}

/// What limit holds it back, in words; `None` for none.
fn held_back(net: &Net, transition: TransitionId) -> Option<String> {
    let status = net.transition_status(transition).expect("its status");
    status.held_back.map(|reason| reason.to_string())
}

fn fire(net: &mut Net, transition: TransitionId) {
    net.fire_with(transition, Launch::WAIT)
        .expect("it can launch");
}

/// What is present at a place, out and coming.
macro_rules! figures {
    ($net:expr, $place:expr) => {{
        let level = $net.level($place);
        (level.amount, level.out, level.coming)
    }};
}

fn whole(level: petritype::LevelBuilder<i64>) -> Level<i64> {
    level.build().expect("a level a place has")
}

fn real(level: petritype::LevelBuilder<f64>) -> Level<f64> {
    level.build().expect("a level a place has")
}

// ----- the reaction ---------------------------------------------------------------

/// Up to 1.0 of acid reacts; its gas dissolves in proportion to the room left in
/// the water.
fn share_by_room(acid: &AmountArc<f64>, water: &AmountArc<f64>) -> Option<(f64, f64, f64)> {
    let available = acid.level.available;
    let extent = acid.at_most.map_or(available, |most| available.min(most));
    if extent <= 0.0 {
        return None;
    }
    let (room, capacity) = (water.level.room?, water.level.capacity?);
    let into_water = (extent * room / capacity).min(room);
    Some((extent, into_water, extent - into_water))
}

struct Reaction {
    net: Net,
    places: [QuantityRef<f64>; 3],
}

fn reaction() -> Reaction {
    let mut b = NetBuilder::new();
    let acid = b.quantitative_place::<f64>("Acid");
    let water = b.quantitative_place::<f64>("Dissolved");
    let air = b.quantitative_place::<f64>("Escaped");
    b.seed_amount(acid, 3.0);
    b.capacity(water, 2.0);
    b.transition_no_function("React")
        .amount_arc(acid.take_named("extent").at_most(1.0).named("acid"))
        .amount_arc(water.put_named("into_water").named("water"))
        .amount_arc(air.put_named("into_air").named("air"))
        .binding_function(BindingFunction::function(
            "share_by_room",
            ("acid", "water"),
            ("extent", "into_water", "into_air"),
            share_by_room,
        ));
    let mut net = b.build().unwrap();
    net.record_events(true);
    Reaction {
        net,
        places: [acid, water, air],
    }
}

#[test]
fn the_reaction_leaves_1_75_dissolved_and_1_25_escaped_and_is_then_at_rest() {
    let Reaction { mut net, places } = reaction();
    let mut seen = Vec::new();
    while seen.len() < 5 && net.fire_with(None, Launch::WAIT).unwrap().is_some() {
        seen.push(places.map(|place| net.level(place).amount));
    }
    assert_eq!(seen, [[2.0, 1.0, 0.0], [1.0, 1.5, 0.5], [0.0, 1.75, 1.25]]);
    let react = net.transition_named("React").unwrap();
    assert_eq!(enabling(&net, react), (false, 0));
    assert_eq!(held_back(&net, react), None);
}

/// Each amount goes by its name, whatever the order it is given in.
#[test]
fn the_amounts_may_be_given_in_any_order() {
    let turned = |acid: &AmountArc<f64>, water: &AmountArc<f64>| {
        let (extent, water, air) = share_by_room(acid, water)?;
        Some((air, extent, water))
    };
    let mut b = NetBuilder::new();
    let acid = b.quantitative_place::<f64>("Acid");
    let water = b.quantitative_place::<f64>("Dissolved");
    let air = b.quantitative_place::<f64>("Escaped");
    b.seed_amount(acid, 3.0);
    b.seed_amount(water, 1.0);
    b.capacity(water, 2.0);
    let react = b
        .transition_no_function("React")
        .amount_arc(acid.take_named("extent").at_most(1.0).named("acid"))
        .amount_arc(water.put_named("into_water").named("water"))
        .amount_arc(air.put_named("into_air").named("air"))
        .binding_function(BindingFunction::function(
            "turned",
            ("acid", "water"),
            ("into_air", "extent", "into_water"),
            turned,
        ))
        .id();
    let mut net = b.build().unwrap();
    fire(&mut net, react);
    let stands = [acid, water, air].map(|place| net.level(place).amount);
    assert_eq!(stands, [2.0, 1.5, 0.5]);
}

fn told(amounts: &[FiringAmount]) -> Vec<(&str, AmountDoes, AnyAmount, AnyLevel)> {
    let each = |told: &'_ FiringAmount| (told.does, told.amount, told.level);
    let named = amounts.iter().map(|told| (&*told.arc, each(told)));
    named
        .map(|(arc, (does, amount, level))| (arc, does, amount, level))
        .collect()
}

#[test]
fn an_observer_is_told_of_a_named_amount_what_it_is_told_of_a_fixed_one() {
    let Reaction { mut net, .. } = reaction();
    net.fire(None).unwrap();
    let events: Vec<Event> = net.drain_events().collect();
    let [
        Event::Launched {
            amounts: launched, ..
        },
        Event::Landed {
            amounts: landed, ..
        },
    ] = &events[..]
    else {
        panic!("{events:?}")
    };
    let level = |level| AnyLevel::Real(real(level));
    let amount = |arc, does, amount, stands| (arc, does, AnyAmount::Real(amount), level(stands));
    assert_eq!(
        told(launched),
        [
            amount("acid", AmountDoes::Take, 1.0, Level::of(2.0).out(1.0)),
            amount(
                "water",
                AmountDoes::Put,
                1.0,
                Level::of(0.0).coming(1.0).capacity(2.0)
            ),
            amount("air", AmountDoes::Put, 0.0, Level::of(0.0)),
        ]
    );
    assert_eq!(
        told(landed),
        [
            amount("acid", AmountDoes::Take, 1.0, Level::of(2.0)),
            amount("water", AmountDoes::Put, 1.0, Level::of(1.0).capacity(2.0)),
            amount("air", AmountDoes::Put, 0.0, Level::of(0.0)),
        ]
    );
}

// ----- what it is handed ----------------------------------------------------------

#[test]
fn it_is_handed_each_arc_it_names_with_its_number_its_level_and_its_limits() {
    type Handed = ([AmountArc<i64>; 6], i64);
    let seen: Arc<Mutex<Vec<Handed>>> = Arc::default();
    let noted = Arc::clone(&seen);
    let look = move |vat: &AmountArc<i64>,
                     tank: &AmountArc<i64>,
                     fed: &AmountArc<i64>,
                     gauge: &AmountArc<i64>,
                     left: &AmountArc<i64>,
                     spilt: &AmountArc<i64>,
                     few: &i64| {
        let arcs = [*vat, *tank, *fed, *gauge, *left, *spilt];
        noted.lock().unwrap().push((arcs, *few));
        Some((4_i64,))
    };
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 10);
    b.minimum(vat, 1);
    let tank = b.quantitative_place::<i64>("Tank");
    b.seed_amount(tank, 2);
    b.capacity(tank, 9);
    let feed = b.quantitative_place::<i64>("Feed");
    b.seed_amount(feed, 6);
    let drip = b.quantitative_place::<i64>("Drip");
    b.seed_amount(drip, -3);
    b.minimum(drip, -9);
    b.capacity(drip, 20);
    b.param("few", 3_i64);
    b.param("load", 6_i64);
    let spilt = drip.put_by_function().at_most(3).named("spilt");
    let (few, load) = (Parameter::named("few"), Parameter::named("load"));
    let draw = b
        .transition("Draw", (), (spilt,), || (1_i64,))
        .inline()
        .amount_arc(vat.take_named("x").at_least(few).at_most(load).named("vat"))
        .amount_arc(vat.read(2).named("gauge"))
        .amount_arc(feed.take(5).named("fed"))
        .amount_arc(feed.survey().at_least(1).named("rest"))
        .amount_arc(drip.survey().at_least(-5).named("left"))
        .amount_arc(tank.put_named("x").at_most(7).named("tank"))
        .binding_function(BindingFunction::function(
            "look",
            ("vat", "tank", "fed", "gauge", "left", "spilt", "few"),
            ("x",),
            look,
        ))
        .id();
    let mut net = b.build().unwrap();
    assert_eq!(enabling(&net, draw), (true, 1));
    let of_vat = whole(Level::of(10).minimum(1).reading(2));
    let of_drip = whole(Level::of(-3).minimum(-9).capacity(20).coming(3));
    let arc = |arc_amount, level, at_least, at_most| AmountArc {
        arc_amount,
        level,
        at_least,
        at_most,
    };
    let (arcs, few) = seen.lock().unwrap().pop().expect("it was asked");
    assert_eq!(
        arcs,
        [
            arc(None, of_vat, 3, Some(6)),
            arc(None, whole(Level::of(2).capacity(9)), 0, Some(7)),
            // What is fixed has gone, and declares no limits.
            arc(Some(5), whole(Level::of(1)), 0, None),
            arc(Some(2), of_vat, 0, None),
            arc(Some(-3), of_drip, -5, None),
            // One left to the transition function is not settled either.
            arc(None, of_drip, 0, Some(3)),
        ]
    );
    assert_eq!(few, 3);
    net.set_param("load", 5_i64).unwrap();
    assert_eq!(enabling(&net, draw), (true, 1));
    let (arcs, _) = seen.lock().unwrap().pop().expect("it was asked again");
    assert_eq!(
        arcs[0].at_most,
        Some(5),
        "a parameter is handed as its current value"
    );
}

#[test]
fn a_function_is_tested_with_one_made_by_hand() {
    let arc = |level, at_most| AmountArc {
        arc_amount: None,
        level: real(level),
        at_least: 0.0,
        at_most,
    };
    let acid = arc(Level::of(3.0), Some(0.5));
    let water = arc(Level::of(1.0).capacity(2.0), None);
    assert_eq!(share_by_room(&acid, &water), Some((0.5, 0.25, 0.25)));
}

#[test]
fn one_function_serves_arcs_with_different_limits() {
    let fill = |vat: &AmountArc<i64>| Some((vat.level.available.min(vat.at_most?),));
    let fill = BindingFunction::function("fill", ("vat",), ("x",), fill);
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 10);
    let fills = [("Small", 2), ("Big", 5)].map(|(name, most)| {
        b.transition_no_function(name)
            .amount_arc(vat.take_named("x").at_most(most).named("vat"))
            .binding_function(fill.clone())
            .id()
    });
    let mut net = b.build().unwrap();
    for (transition, left) in fills.into_iter().zip([8, 3]) {
        fire(&mut net, transition);
        assert_eq!(net.level(vat).amount, left);
    }
}

// ----- the arcs' own limits -------------------------------------------------------

#[test]
fn an_answer_below_at_least_means_that_nothing_can_move() {
    let least: fn(NamedAmountArc<i64>) -> NamedAmountArc<i64> = |arc| arc.at_least(3);
    for (take, put) in [(least, holding(0).put), (holding(0).take, least)] {
        let drawing = || Drawing {
            take,
            put,
            ..holding(10)
        };
        let drawn = drawing().drawn(gives!(i64, Some(2)));
        assert_eq!((drawn.enabling(), drawn.held_back()), ((false, 0), None));
        assert_eq!(drawing().drawn(gives!(i64, Some(3))).enabling(), (true, 1));
    }
}

#[test]
fn an_answer_above_at_most_holds_the_transition_back_and_the_state_says_which_limit_holds_it() {
    let mut drawn = Drawing {
        take: |arc| arc.at_most(5),
        ..holding(10)
    }
    .drawn(gives!(i64, Some(6)));
    assert_eq!(drawn.enabling(), (false, 0));
    let status = drawn.net.transition_status(drawn.draw).unwrap();
    let Some(NotEnabledReason::AmountAtMost {
        arc,
        place,
        name,
        asked,
        had,
        rounding,
        ..
    }) = status.held_back
    else {
        panic!("{:?}", status.held_back)
    };
    assert_eq!((&*arc, place, &*name), ("vat", drawn.vat.id(), "Vat"));
    assert_eq!(
        (asked, had, rounding),
        (AnyAmount::Whole(6), AnyAmount::Whole(5), false)
    );
    let words = "input arc \"vat\" takes at most 5: the firing would take 6";
    assert!(drawn.refused().ends_with(words), "{}", drawn.refused());

    let mut drawn = Drawing {
        take: |arc| arc.at_most(8),
        put: |arc| arc.at_most(5),
        ..holding(10)
    }
    .drawn(gives!(i64, Some(6)));
    let words = "output arc \"tank\" puts at most 5: the firing would put 6";
    assert_eq!(drawn.held_back().as_deref(), Some(words));
    assert!(drawn.refused().ends_with(words));
}

#[test]
fn an_arc_s_limit_is_told_before_a_place_s() {
    let drawing = || Drawing {
        tank: Some((0, 7)),
        ..holding(10)
    };
    let twelve = || gives!(i64, Some(12));
    let drawn = Drawing {
        take: |arc| arc.at_most(5),
        ..drawing()
    }
    .drawn(twelve());
    let words = "input arc \"vat\" takes at most 5: the firing would take 12";
    assert_eq!(drawn.held_back().as_deref(), Some(words));
    let drawn = Drawing {
        put: |arc| arc.at_most(5),
        ..drawing()
    }
    .drawn(twelve());
    let words = "output arc \"tank\" puts at most 5: the firing would put 12";
    assert_eq!(drawn.held_back().as_deref(), Some(words));
}

#[test]
fn an_arc_s_limit_is_told_before_that_of_a_place_of_tokens() {
    for (take, put, arc) in [
        (5, 100, "input arc \"vat\""),
        (100, 5, "output arc \"tank\""),
    ] {
        let build = |gives: i64| {
            let mut b = NetBuilder::new();
            let vat = b.quantitative_place::<i64>("Vat");
            b.seed_amount(vat, 10);
            let tank = b.quantitative_place::<i64>("Tank");
            let slips = b.place::<u32>("Slips");
            b.seed(slips, [1]);
            let out = b.place::<u32>("Out");
            b.seed(out, [0]);
            b.capacity(out, 1);
            let slip = (TakeArc::new(slips).named("slip"),);
            let draw = b
                .transition(
                    "Draw",
                    slip,
                    (out.named("out"),),
                    |slip: Lent<u32>| (*slip,),
                )
                .amount_arc(vat.take_named("x").at_most(take).named("vat"))
                .amount_arc(tank.put_named("x").at_most(put).named("tank"))
                .binding_function(gives!(i64, Some(gives)))
                .id();
            let net = b.build().unwrap();
            held_back(&net, draw).expect("a limit holds it back")
        };
        assert!(build(6).starts_with(arc), "{}", build(6));
        assert!(
            build(5).starts_with("no room in place \"Out\""),
            "{}",
            build(5)
        );
    }
}

#[test]
fn the_limits_are_read_from_a_parameter_as_it_stands() {
    let mut drawn = Drawing {
        take: |arc| {
            let arc = arc.at_least(Parameter::named("few"));
            arc.at_most(Parameter::named("load"))
        },
        ..holding(10)
    }
    .drawn(gives!(i64, Some(4)));
    let words = "input arc \"vat\" takes at most 3: the firing would take 4";
    assert_eq!(drawn.held_back().as_deref(), Some(words));
    drawn.net.set_param("load", 6_i64).unwrap();
    assert_eq!(drawn.enabling(), (true, 1));
    drawn.net.set_param("few", 5_i64).unwrap();
    assert_eq!((drawn.enabling(), drawn.held_back()), ((false, 0), None));
}

#[test]
fn the_answer_is_never_changed() {
    let mut drawn = Drawing {
        take: |arc| arc.at_least(1).at_most(5),
        ..holding(10)
    }
    .drawn(gives!(i64, Some(3)));
    drawn.fire();
    assert_eq!(drawn.amounts(), (7, 3));
}

// ----- the places' limits ---------------------------------------------------------

#[test]
fn what_does_not_fit_a_place_holds_it_back_and_the_figures_are_told() {
    let four = || gives!(i64, Some(4));
    let drawn = Drawing {
        minimum: 2,
        ..holding(5)
    }
    .drawn(four());
    assert_eq!(drawn.enabling(), (false, 0));
    let words = "place \"Vat\" keeps 2 and holds 5, so 3 may be taken and not the 4 of input arc \
                 \"vat\"";
    assert_eq!(drawn.held_back().as_deref(), Some(words));
    let drawn = Drawing {
        tank: Some((0, 3)),
        ..holding(10)
    }
    .drawn(four());
    let words = "place \"Tank\" has a capacity of 3 and holds 0, so it has room for 3 and not for \
                 the 4 of output arc \"tank\"";
    assert_eq!(
        (drawn.enabling(), drawn.held_back().as_deref()),
        ((false, 0), Some(words))
    );
    // Of the two the minimum is told.
    let drawn = Drawing {
        tank: Some((0, 3)),
        ..holding(3)
    }
    .drawn(four());
    let told = drawn.held_back().expect("a limit holds it back");
    assert!(told.starts_with("place \"Vat\" keeps 0"), "{told}");
}

#[test]
fn an_order_too_large_waits_while_a_small_one_sells() {
    fn order_s(order: &i64, _: &AmountArc<i64>) -> Option<(i64,)> {
        Some((*order,))
    }
    let mut b = NetBuilder::new();
    let orders = b.place::<i64>("Orders");
    b.seed(orders, [8, 3]);
    let stock = b.quantitative_place::<i64>("Stock");
    b.seed_amount(stock, 5);
    let order = TakeArc::new(orders).named("order");
    let sell = b
        .transition("Sell", (order,), (), |_: Lent<i64>| ())
        .inline()
        .amount_arc(stock.take_named("quantity").named("stock"))
        .binding_function(BindingFunction::function(
            "order_s",
            ("order", "stock"),
            ("quantity",),
            order_s,
        ))
        .id();
    let mut net = b.build().unwrap();
    fire(&mut net, sell);
    let left: Vec<i64> = net
        .tokens(orders.id())
        .map(|(_, order)| *order.downcast_ref().unwrap())
        .collect();
    assert_eq!((left, net.level(stock).amount), (vec![8], 2));
    let words = "place \"Stock\" keeps 0 and holds 2, so 2 may be taken and not the 8 of input arc \
                 \"stock\"";
    assert_eq!(held_back(&net, sell).as_deref(), Some(words));
}

#[test]
fn a_named_take_that_other_firings_reads_forbid_is_held_back_where_a_fixed_one_waits() {
    let mut b = NetBuilder::new();
    b.exposed();
    let wine = b.quantitative_place::<i64>("Wine");
    b.seed_amount(wine, 10);
    b.minimum(wine, 1);
    let taste = b
        .transition_no_function("Taste")
        .auto_concurrency(3)
        .waits_for_launch()
        .amount_arc(wine.take(2).named("sip"))
        .amount_arc(wine.read(5).named("body"))
        .amount_arc(wine.survey().at_least(1).named("rest"))
        .id();
    let pour = b
        .transition_no_function("Pour")
        .amount_arc(wine.take(3).named("out"))
        .id();
    let draw = b
        .transition_no_function("Draw")
        .amount_arc(wine.take_named("x").named("vat"))
        .binding_function(gives!(i64, Some(3)))
        .id();
    let mut net = b.build().unwrap();
    for _ in 0..2 {
        net.fire(taste).unwrap();
    }
    assert_eq!(enabling(&net, pour), (true, 0));
    assert_eq!(enabling(&net, draw), (false, 0));
    let words = "firings read 5 of the 6 that place \"Wine\" holds, so 1 may be taken and not the 3 \
                 of input arc \"vat\"";
    assert_eq!(held_back(&net, draw).as_deref(), Some(words));
    let refused = net.fire(pour).unwrap_err();
    assert!(
        matches!(refused, NetError::AmountBeingRead { .. }),
        "{refused:?}"
    );
    let refused = net.fire(draw).unwrap_err();
    assert!(
        matches!(refused, NetError::NotEnabled { .. }),
        "{refused:?}"
    );
    assert!(refused.to_string().ends_with(words), "{refused}");
}

/// A take is told before the room, tokens and amounts together.
#[test]
fn what_other_firings_read_is_told_before_the_room_of_a_place_of_tokens() {
    let mut b = NetBuilder::new();
    let wine = b.quantitative_place::<i64>("Wine");
    b.seed_amount(wine, 6);
    let out = b.place::<u32>("Out");
    b.seed(out, [0]);
    b.capacity(out, 1);
    let look = b
        .transition("Look", (), (), || ())
        .waits_for_launch()
        .amount_arc(wine.read(5).named("gauge"))
        .id();
    let draw = b
        .transition("Draw", (), (out.named("out"),), || (1_u32,))
        .amount_arc(wine.take_named("x").named("vat"))
        .binding_function(gives!(i64, Some(3)))
        .id();
    let mut net = b.build().unwrap();
    let told = held_back(&net, draw).unwrap();
    assert!(told.starts_with("no room in place \"Out\""), "{told}");
    net.fire(look).unwrap();
    let told = held_back(&net, draw).unwrap();
    assert!(told.starts_with("firings read 5"), "{told}");
}

#[test]
fn its_own_read_is_held_beside_a_named_take() {
    let seen: Seen<i64> = Seen::default();
    let sip = |more: i64| {
        let noted = Arc::clone(&seen);
        let all = move |vat: &AmountArc<i64>| {
            noted.lock().unwrap().push(*vat);
            Some((vat.level.available + more,))
        };
        let mut b = NetBuilder::new();
        let wine = b.quantitative_place::<i64>("Wine");
        b.seed_amount(wine, 10);
        b.minimum(wine, 1);
        let draw = b
            .transition_no_function("Draw")
            .amount_arc(wine.take_named("x").named("vat"))
            .amount_arc(wine.read(5).named("body"))
            .binding_function(BindingFunction::function("all", ("vat",), ("x",), all))
            .id();
        let net = b.build().unwrap();
        (enabling(&net, draw), held_back(&net, draw))
    };
    assert_eq!(sip(0).0, (true, 1));
    assert_eq!(asked(&seen)[0].level.available, 5);
    assert_eq!(sip(1), ((false, 0), None), "its own read leaves no binding");
}

#[test]
fn a_named_put_beside_a_fixed_take_is_compared_with_the_room_it_was_handed() {
    let seen: Seen<f64> = Seen::default();
    let noted = Arc::clone(&seen);
    let fill = move |mix: &AmountArc<f64>, take: &AmountArc<f64>| {
        noted.lock().unwrap().push(*take);
        Some((mix.level.room?,))
    };
    let mut b = NetBuilder::new();
    let mix = b.quantitative_place::<f64>("Mix");
    b.seed_amount(mix, 0.3);
    b.capacity(mix, 0.5);
    let stir = b
        .transition_no_function("Stir")
        .amount_arc(mix.take(0.1).named("take"))
        .amount_arc(mix.put_named("x").named("mix"))
        .binding_function(BindingFunction::function(
            "fill",
            ("mix", "take"),
            ("x",),
            fill,
        ))
        .id();
    let mut net = b.build().unwrap();
    fire(&mut net, stir);
    let level = asked(&seen)[0].level;
    assert_eq!(
        (level.amount, level.room),
        (0.199_999_999_999_999_98, Some(0.300_000_000_000_000_04))
    );
    assert_eq!(net.level(mix).amount, 0.5);
}

#[test]
fn of_a_named_put_beside_a_named_take_the_put_less_the_take_is_compared_with_the_room() {
    let seen: Seen<f64> = Seen::default();
    let noted = Arc::clone(&seen);
    let swirl = move |by: &f64, out: &AmountArc<f64>| {
        noted.lock().unwrap().push(*out);
        Some((0.1, 0.1 + by))
    };
    let mut b = NetBuilder::new();
    let mix = b.quantitative_place::<f64>("Mix");
    b.seed_amount(mix, 0.3);
    b.capacity(mix, 0.5);
    b.param("by", 0.2);
    let swirl = b
        .transition_no_function("Swirl")
        .amount_arc(mix.take_named("t").named("out"))
        .amount_arc(mix.put_named("x").named("back"))
        .binding_function(BindingFunction::function(
            "swirl",
            ("by", "out"),
            ("t", "x"),
            swirl,
        ))
        .id();
    let mut net = b.build().unwrap();
    net.check_kept_answers(false);
    let held = net.transition_status(swirl).unwrap().held_back;
    let Some(NotEnabledReason::NoRoomForAmount {
        asked: put,
        had,
        rounding,
        ..
    }) = held
    else {
        panic!("{held:?}")
    };
    assert_eq!(
        (put, had, rounding),
        (
            AnyAmount::Real(0.200_000_000_000_000_04),
            AnyAmount::Real(0.2),
            true
        ),
        "a step missed by adding"
    );
    let handed = asked(&seen);
    assert_eq!(
        (
            handed.len(),
            handed[0].level.available,
            handed[0].level.room
        ),
        (1, 0.3, Some(0.2))
    );
    net.set_param("by", 0.125).unwrap();
    fire(&mut net, swirl);
    assert!((net.level(mix).amount - 0.425).abs() < 1e-12);
}

/// The net of one place, `Mix`, which holds `holds`, and a transition whose
/// function gives parameter `n` along the arc that takes there.
fn taking(
    holds: i64,
    (minimum, capacity): (i64, Option<i64>),
    more: impl FnOnce(&mut TransitionBuilder<'_, NoFunction>, QuantityRef<i64>),
) -> (Net, QuantityRef<i64>, TransitionId) {
    let mut b = NetBuilder::new();
    let mix = b.quantitative_place::<i64>("Mix");
    b.seed_amount(mix, holds);
    b.minimum(mix, minimum);
    if let Some(capacity) = capacity {
        b.capacity(mix, capacity);
    }
    b.param("n", 1_i64);
    let mut take = b.transition_no_function("Take");
    take.amount_arc(mix.take_named("x").named("mix"))
        .binding_function(BindingFunction::function("n", ("n",), ("x",), |n: &i64| {
            Some((*n,))
        }));
    more(&mut take, mix);
    let take = take.id();
    (b.build().unwrap(), mix, take)
}

#[test]
fn a_fixed_put_beside_a_named_take_is_judged_with_the_answer() {
    let (mut net, mix, swap) = taking(5, (0, Some(5)), |swap, mix| {
        swap.amount_arc(mix.put(2).named("back"));
    });
    let held = net.transition_status(swap).unwrap().held_back;
    let Some(NotEnabledReason::NoRoomForAmount {
        arc, asked, had, ..
    }) = held
    else {
        panic!("{held:?}")
    };
    assert_eq!(
        (&*arc, asked, had),
        ("back", AnyAmount::Whole(1), AnyAmount::Whole(0))
    );
    net.set_param("n", 3_i64).unwrap();
    fire(&mut net, swap);
    assert_eq!(net.level(mix).amount, 4);
}

#[test]
fn a_place_that_may_go_below_0_gives_down_to_its_minimum() {
    let (mut net, balance, pay) = taking(100, (-500, None), |_, _| {});
    net.set_param("n", 601_i64).unwrap();
    let words = "place \"Mix\" keeps -500 and holds 100, so 600 may be taken and not the 601 of \
                 input arc \"mix\"";
    assert_eq!(held_back(&net, pay).as_deref(), Some(words));
    net.set_param("n", 600_i64).unwrap();
    fire(&mut net, pay);
    assert_eq!(net.level(balance).amount, -500);
}

#[test]
fn a_survey_and_an_inhibitor_beside_a_named_take() {
    for (taken, enabled) in [(7, (true, 1)), (8, (false, 0))] {
        let drawn = holding(10).with(gives!(i64, Some(taken)), |draw, vat| {
            draw.amount_arc(vat.survey().at_least(3).named("rest"));
        });
        assert_eq!((drawn.enabling(), drawn.held_back()), (enabled, None));
    }
    let drawn = holding(10).with(gives!(i64, Some(7)), |draw, vat| {
        draw.amount_arc(vat.inhibit_from(10).named("full"));
    });
    assert_eq!(
        drawn.enabling(),
        (false, 0),
        "it counts what is there before the firing"
    );
}

// ----- what would move nothing ----------------------------------------------------

/// A net of reals whose places `Vat`, holding `vat`, and `Tank`, holding `tank`
/// of a capacity of 1.0 where it is given, have a tolerance of 0.1.
fn near(
    vat: f64,
    tank: Option<f64>,
    take: fn(NamedAmountArc<f64>) -> NamedAmountArc<f64>,
    x: f64,
) -> ((bool, u32), Option<String>) {
    let mut b = NetBuilder::new();
    let from = b.quantitative_place::<f64>("Vat");
    b.seed_amount(from, vat);
    b.tolerance(from, 0.1);
    let into = b.quantitative_place::<f64>("Tank");
    b.tolerance(into, 0.1);
    if let Some(holds) = tank {
        b.seed_amount(into, holds);
        b.capacity(into, 1.0);
    }
    let draw = b
        .transition_no_function("Draw")
        .amount_arc(take(from.take_named("x")).named("vat"))
        .amount_arc(into.put_named("x").named("tank"))
        .binding_function(gives!(f64, Some(x)))
        .id();
    let net = b.build().unwrap();
    (enabling(&net, draw), held_back(&net, draw))
}

#[test]
fn none_moves_nothing_and_neither_does_a_firing_whose_every_amount_is_0() {
    for gives in [None, Some(0)] {
        let drawn = holding(10).drawn(gives!(i64, gives));
        assert_eq!((drawn.enabling(), drawn.held_back()), ((false, 0), None));
    }
    let nothing = near(5.0, None, |arc| arc, 0.05);
    assert_eq!(
        nothing,
        ((false, 0), None),
        "each amount is nothing at its own place"
    );
}

#[test]
fn an_amount_of_0_fires_beside_a_token_or_an_output_that_may_still_carry_something() {
    let slips = |b: &mut NetBuilder| {
        let slips = b.place::<u32>("Slips");
        b.seed(slips, [1]);
        slips
    };
    let nothing = || gives!(i64, Some(0));
    let drawn = holding(10).beside(nothing(), slips, |draw, _, slips| {
        draw.input_arc(TakeArc::new(slips).named("slip"));
    });
    assert_eq!(drawn.enabling(), (true, 1));
    // A token read moves nothing, and neither does an amount read.
    let drawn = holding(10).beside(nothing(), slips, |draw, _, slips| {
        draw.input_arc(ReadArc::new(slips).named("slip"));
    });
    assert_eq!(drawn.enabling(), (false, 0));
    let drawn = holding(10).with(nothing(), |draw, vat| {
        draw.amount_arc(vat.read(1).named("gauge"));
    });
    assert_eq!(drawn.enabling(), (false, 0));

    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 3);
    let drip = b.quantitative_place::<i64>("Drip");
    let slips = b.place::<u32>("Slips");
    let left = drip.put_by_function().at_most(1).named("drip");
    let leave = b
        .transition("Leave", (), (left,), || (None::<i64>,))
        .amount_arc(vat.take_named("x").named("vat"))
        .binding_function(nothing())
        .id();
    let any = drip.put_by_function().at_most_any().named("drip");
    let leave_any = b
        .transition("Leave Any", (), (any,), || (None::<i64>,))
        .amount_arc(vat.take_named("x").named("vat"))
        .binding_function(BindingFunction::function(
            "none",
            ("vat",),
            ("x",),
            |_: &AmountArc<i64>| Some((0_i64,)),
        ))
        .id();
    let slip = slips.named("slip").at_most(1);
    let tell = b
        .transition("Tell", (), (slip,), || (None::<u32>,))
        .amount_arc(vat.take_named("x").named("vat"))
        .binding_function(BindingFunction::function(
            "nothing",
            ("vat",),
            ("x",),
            |_: &AmountArc<i64>| Some((0_i64,)),
        ))
        .id();
    let net = b.build().unwrap();
    assert_eq!(
        [leave, leave_any, tell].map(|each| enabling(&net, each)),
        [(true, 1); 3]
    );
}

// ----- an answer that is none -----------------------------------------------------

fn panics_with(of: impl FnOnce()) -> String {
    let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(of)).unwrap_err();
    match payload.downcast::<String>() {
        Ok(words) => *words,
        Err(payload) => (*payload.downcast::<&str>().expect("words")).to_owned(),
    }
}

#[test]
fn an_answer_that_is_no_amount_is_its_failure() {
    let said =
        "the binding function \"ask\" of transition \"Draw\": the amount \"x\" it answered is";
    let mut drawn = holding(10).drawn(gives!(i64, Some(-1)));
    assert_eq!(
        panics_with(|| drawn.fire()),
        format!("{said} -1: an arc moves 0 or more")
    );
    let failed = drawn.net.transition_status(drawn.draw).unwrap();
    assert!(failed.binding_failed);
    for (x, words) in [
        (f64::NAN, "nan: a real number is finite"),
        (f64::INFINITY, "inf: a real number is finite"),
        (-0.5, "-0.5: an arc moves 0 or more"),
    ] {
        let mut drawn = holding(10.0).drawn(gives!(f64, Some(x)));
        assert_eq!(panics_with(|| drawn.fire()), format!("{said} {words}"));
    }
}

/// Minus zero is kept as zero, and moves nothing.
#[test]
fn minus_zero_is_zero() {
    let slips = |b: &mut NetBuilder| {
        let slips = b.place::<u32>("Slips");
        b.seed(slips, [1]);
        slips
    };
    let mut drawn = holding(10.0).beside(gives!(f64, Some(-0.0)), slips, |draw, _, slips| {
        draw.input_arc(TakeArc::new(slips).named("slip"));
    });
    drawn.fire();
    let events: Vec<Event> = drawn.net.drain_events().collect();
    let Event::Launched { amounts, .. } = &events[0] else {
        panic!("{events:?}")
    };
    assert_eq!(amounts[0].amount.to_string(), "0.0");
}

// ----- tokens and amounts in one answer -------------------------------------------

fn load<'a>(parcels: Candidates<'a, i64>, fuel: &AmountArc<i64>) -> Option<(Vec<&'a i64>, i64)> {
    let light = parcels
        .into_iter()
        .filter(|parcel| **parcel <= fuel.level.available);
    let chosen: Vec<&i64> = light.take(2).collect();
    let litres = chosen.iter().copied().sum();
    (!chosen.is_empty()).then_some((chosen, litres))
}

#[test]
fn one_function_decides_an_arc_of_all_and_gives_an_amount_in_the_same_answer() {
    let mut b = NetBuilder::new();
    let parcels = b.place::<i64>("Parcels");
    b.seed(parcels, [9, 2, 3, 1]);
    let fuel = b.quantitative_place::<i64>("Fuel");
    b.seed_amount(fuel, 6);
    let sent = b.place::<(i64, Option<i64>)>("Sent");
    let drive = b
        .transition(
            "Drive",
            (
                ResetArc::new(parcels).named("parcels"),
                petritype::Amount::<i64>::named("fuel"),
            ),
            (sent.named("sent"),),
            |parcels: Vec<Lent<i64>>, fuel: AmountArc<i64>| {
                ((parcels.iter().map(|parcel| **parcel).sum(), fuel.arc_amount),)
            },
        )
        .inline()
        .amount_arc(fuel.take_named("litres").named("fuel"))
        .binding_function(BindingFunction::function(
            "load",
            ("parcels", "fuel"),
            ("parcels", "litres"),
            load,
        ))
        .id();
    let mut net = b.build().unwrap();
    let left = |net: &Net| -> Vec<i64> {
        net.tokens(parcels.id())
            .map(|(_, parcel)| *parcel.downcast_ref().unwrap())
            .collect()
    };
    fire(&mut net, drive);
    assert_eq!((left(&net), net.level(fuel).amount), (vec![9, 1], 1));
    let (_, told) = net.tokens(sent.id()).next().unwrap();
    assert_eq!(told.downcast_ref(), Some(&(5_i64, Some(5_i64))));
    fire(&mut net, drive);
    assert_eq!((left(&net), net.level(fuel).amount), (vec![9], 0));
    let enabling = enabling(&net, drive);
    assert_eq!(
        enabling,
        (false, 0),
        "one that says nothing can move moves neither"
    );
}

// ----- a guard, a priority and the transition function ----------------------------

#[test]
fn where_a_guard_refuses_the_search_goes_on_to_the_next_choice() {
    let small = |quantity: &i64, stock: &AmountArc<i64>| {
        assert_eq!(stock.arc_amount, Some(*quantity));
        assert_eq!(
            stock.level.amount,
            20 - quantity,
            "the level its own take leaves"
        );
        *quantity < 5
    };
    let mut b = NetBuilder::new();
    let orders = b.place::<i64>("Orders");
    b.seed(orders, [8, 3]);
    let stock = b.quantitative_place::<i64>("Stock");
    b.seed_amount(stock, 20);
    let order = TakeArc::new(orders).named("order");
    let sell = b
        .transition("Sell", (order,), (), |_: Lent<i64>| ())
        .inline()
        .amount_arc(stock.take_named("quantity").named("stock"))
        .binding_function(BindingFunction::function(
            "order_s",
            ("order",),
            ("quantity",),
            |order: &i64| Some((*order,)),
        ))
        .guard(Guard::function("small", ("quantity", "stock"), small))
        .id();
    let mut net = b.build().unwrap();
    fire(&mut net, sell);
    assert_eq!((net.count(orders.id()), net.level(stock).amount), (1, 17));
}

#[test]
fn a_guard_of_a_fixed_amount_alone_is_asked_before_the_function() {
    let seen = Seen::default();
    let feed = |b: &mut NetBuilder| {
        let feed = b.quantitative_place::<i64>("Feed");
        b.seed_amount(feed, 3);
        feed
    };
    let drawn = holding(10).beside(gives!(i64, Some(1), &seen), feed, |draw, _, feed| {
        let never = |_: &AmountArc<i64>| false;
        draw.amount_arc(feed.take(1).named("fed"))
            .guard(Guard::function("never", ("fed",), never));
    });
    assert_eq!((drawn.enabling(), asked(&seen).len()), ((false, 0), 0));
}

#[test]
fn a_guard_of_a_read_where_an_amount_is_put_sees_it_coming() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 10);
    let tank = b.quantitative_place::<i64>("Tank");
    b.seed_amount(tank, 2);
    b.capacity(tank, 9);
    let roomy = |gauge: &AmountArc<i64>| gauge.level.coming == 3;
    let draw = b
        .transition_no_function("Draw")
        .amount_arc(vat.take_named("x").named("vat"))
        .amount_arc(tank.read(1).named("gauge"))
        .amount_arc(tank.put_named("x").named("tank"))
        .binding_function(gives!(i64, Some(3)))
        .guard(Guard::function("roomy", ("gauge",), roomy))
        .id();
    let net = b.build().unwrap();
    assert_eq!(enabling(&net, draw), (true, 1));
}

#[test]
fn no_guard_is_asked_of_an_amount_that_does_not_fit() {
    for drawing in [
        holding(3),
        Drawing {
            take: |arc| arc.at_most(3),
            ..holding(10)
        },
        Drawing {
            tank: Some((0, 3)),
            ..holding(10)
        },
    ] {
        let seen: Arc<Mutex<Vec<i64>>> = Arc::default();
        let noted = Arc::clone(&seen);
        let drawn = drawing.with(gives!(i64, Some(4)), |draw, _| {
            draw.guard(Guard::function("small", ("x",), move |x: &i64| {
                noted.lock().unwrap().push(*x);
                false
            }));
        });
        assert_eq!(drawn.enabling(), (false, 0));
        assert!(drawn.held_back().is_some());
        assert!(seen.lock().unwrap().is_empty());
    }
}

#[test]
fn a_priority_and_the_transition_function_are_handed_the_amount_and_its_arc() {
    let seen: Seen<i64> = Seen::default();
    let noted = Arc::clone(&seen);
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 10);
    #[allow(clippy::cast_precision_loss)]
    let as_much = |x: &i64, vat: &AmountArc<i64>| {
        assert_eq!(vat.arc_amount, Some(*x));
        *x as f64
    };
    let draw = b
        .transition(
            "Draw",
            (petritype::Amount::<i64>::named("vat"),),
            (),
            move |vat: AmountArc<i64>| noted.lock().unwrap().push(vat),
        )
        .inline()
        .amount_arc(vat.take_named("x").at_most(5).named("vat"))
        .binding_function(gives!(i64, Some(4)))
        .priority(Priority::function("as_much", ("x", "vat"), as_much))
        .id();
    let mut net = b.build().unwrap();
    assert_eq!(net.transition_status(draw).unwrap().priority, Some(4.0));
    fire(&mut net, draw);
    let handed = AmountArc {
        arc_amount: Some(4),
        level: whole(Level::of(6)),
        at_least: 0,
        at_most: Some(5),
    };
    assert_eq!(
        asked(&seen),
        [handed],
        "the level as the firing's own take leaves it"
    );
}

// ----- how often it is asked ------------------------------------------------------

#[test]
fn it_is_asked_once_until_a_figure_it_was_handed_changes() {
    let seen = Seen::default();
    let mut drawn = holding(10).with(gives!(i64, Some(2), &seen), |draw, _| {
        draw.waits_for_launch();
    });
    drawn.net.check_kept_answers(false);
    for _ in 0..3 {
        assert_eq!(drawn.enabling(), (true, 1));
    }
    drawn.held_back();
    assert_eq!(asked(&seen).len(), 1);
    drawn.net.fire(drawn.draw).unwrap();
    assert_eq!(
        asked(&seen).len(),
        1,
        "the firing takes the answer that was kept"
    );
    drawn.net.launch(drawn.draw, Value::None).unwrap();
    assert_eq!(drawn.enabling(), (true, 1));
    let levels: Vec<_> = asked(&seen)
        .iter()
        .map(|vat| (vat.level.amount, vat.level.out))
        .collect();
    assert_eq!(levels, [(10, 0), (8, 0)]);
}

#[test]
fn it_is_asked_again_as_a_landing_changes_only_what_is_out() {
    let seen = Seen::default();
    let mut b = NetBuilder::new();
    b.exposed();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 10);
    let draw = b
        .transition_no_function("Draw")
        .amount_arc(vat.take_named("x").named("vat"))
        .binding_function(gives!(i64, Some(2), &seen))
        .id();
    let drip = b
        .transition_no_function("Drip")
        .waits_for_launch()
        .amount_arc(vat.take(1).named("drop"))
        .id();
    let mut net = b.build().unwrap();
    net.check_kept_answers(false);
    net.fire(drip).unwrap();
    assert_eq!(enabling(&net, draw), (true, 1));
    let before = asked(&seen).len();
    net.launch(drip, Value::None).unwrap();
    assert_eq!(enabling(&net, draw), (true, 1));
    let handed = asked(&seen);
    assert_eq!(handed.len(), before + 1);
    let last: Vec<_> = handed[before - 1..]
        .iter()
        .map(|vat| (vat.level.amount, vat.level.out))
        .collect();
    assert_eq!(last, [(9, 1), (9, 0)]);
}

#[test]
fn it_is_asked_once_for_two_transitions_that_share_it_where_the_limits_are_the_same() {
    for (mosts, times) in [([5, 5], 1), ([5, 6], 2)] {
        let seen = Seen::default();
        let shared = gives!(i64, Some(2), &seen);
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place::<i64>("Vat");
        b.seed_amount(vat, 10);
        for (at, most) in mosts.into_iter().enumerate() {
            b.transition_no_function(format!("T{at}"))
                .amount_arc(vat.take_named("x").at_most(most).named("vat"))
                .binding_function(shared.clone());
        }
        let mut net = b.build().unwrap();
        net.check_kept_answers(false);
        assert!(
            net.transition_statuses()
                .iter()
                .all(|status| status.enabled)
        );
        assert_eq!(asked(&seen).len(), times);
    }
}

#[test]
fn it_is_not_asked_while_a_fixed_amount_of_its_transition_does_not_fit() {
    let seen = Seen::default();
    let feed = |b: &mut NetBuilder| {
        let feed = b.quantitative_place::<i64>("Feed");
        b.seed_amount(feed, 3);
        feed
    };
    let drawn = holding(10).beside(gives!(i64, Some(1), &seen), feed, |draw, _, feed| {
        draw.amount_arc(feed.take(5).named("fed"));
    });
    assert_eq!(drawn.enabling(), (false, 0));
    let words = "place \"Feed\" keeps 0 and holds 3, so 3 may be taken and not the 5 of input arc \
                 \"fed\"";
    assert_eq!(drawn.held_back().as_deref(), Some(words));
    assert!(asked(&seen).is_empty());
}

#[test]
fn what_holds_it_back_is_told_without_asking_again() {
    let seen = Seen::default();
    let mut drawn = holding(10).drawn(gives!(i64, Some(12), &seen));
    drawn.net.check_kept_answers(false);
    assert_eq!(drawn.enabling(), (false, 0));
    assert!(drawn.held_back().is_some());
    drawn.refused();
    assert_eq!(asked(&seen).len(), 1);
}

#[test]
fn a_net_that_checks_what_it_keeps_finds_a_function_that_answers_otherwise() {
    let answers = Arc::new(Mutex::new(2_i64));
    let given = Arc::clone(&answers);
    let mut drawn = holding(10).drawn(gives!(i64, Some(*given.lock().unwrap())));
    drawn.net.check_kept_answers(true);
    assert_eq!(drawn.enabling(), (true, 1));
    *answers.lock().unwrap() = 3;
    panics_with(|| {
        drawn.enabling();
    });
}

// ----- what a firing holds --------------------------------------------------------

#[test]
fn the_enabling_degree_counts_each_firing_with_the_amount_given_it() {
    let seen: Seen<i64> = Seen::default();
    let noted = Arc::clone(&seen);
    let half = move |vat: &AmountArc<i64>| {
        noted.lock().unwrap().push(*vat);
        let available = vat.level.available;
        (available > 0).then_some(((available + 1) / 2,))
    };
    let half = BindingFunction::function("half", ("vat",), ("x",), half);
    let mut drawn = holding(10).with(half, |draw, _| {
        draw.auto_concurrency(9).waits_for_launch();
    });
    drawn.net.check_kept_answers(false);
    assert_eq!(drawn.enabling(), (true, 4));
    let available: Vec<i64> = asked(&seen).iter().map(|vat| vat.level.available).collect();
    assert_eq!(available, [10, 5, 2, 1, 0]);
    for expected in [(5, 5, 0), (2, 8, 0)] {
        drawn.net.fire(drawn.draw).unwrap();
        assert_eq!(figures!(drawn.net, drawn.vat), expected);
    }
}

#[test]
fn each_firing_keeps_the_amount_it_was_given_through_every_try_and_is_asked_no_more() {
    let (seen, tries): (Seen<i64>, Seen<i64>) = (Seen::default(), Seen::default());
    let noted = Arc::clone(&tries);
    let mut b = NetBuilder::new();
    b.exposed();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 10);
    let tank = b.quantitative_place::<i64>("Tank");
    b.capacity(tank, 20);
    let pump = move |vat: AmountArc<i64>| {
        let mut tries = noted.lock().unwrap();
        tries.push(vat);
        if tries.len() < 3 {
            return Err(std::io::Error::other("blocked"));
        }
        Ok(())
    };
    let draw = b
        .transition("Draw", (petritype::Amount::<i64>::named("vat"),), (), pump)
        .inline()
        .tries(3)
        .wait_between_tries(Timing::after(std::time::Duration::ZERO))
        .waits_for_launch()
        .amount_arc(vat.take_named("x").named("vat"))
        .amount_arc(tank.put_named("x").named("tank"))
        .binding_function(gives!(i64, Some(4), &seen))
        .id();
    let mut net = b.build().unwrap();
    net.fire(draw).unwrap();
    assert_eq!(
        (figures!(net, vat), figures!(net, tank)),
        ((6, 4, 0), (0, 0, 4))
    );
    net.set_amount(vat, 1).unwrap();
    let before = asked(&seen).len();
    net.launch(draw, Value::None).unwrap();
    net.catch_up().unwrap();
    let given: Vec<Option<i64>> = asked(&tries).iter().map(|vat| vat.arc_amount).collect();
    assert_eq!(given, [Some(4); 3]);
    assert_eq!(asked(&seen).len(), before);
    assert_eq!(
        (figures!(net, vat), figures!(net, tank)),
        ((1, 0, 0), (4, 0, 0))
    );
}

#[test]
fn each_further_firing_is_judged_with_those_before_it_counted() {
    for (drawing, degree) in [
        (holding(10), 2),
        (
            Drawing {
                tank: Some((0, 9)),
                ..holding(40)
            },
            2,
        ),
        (holding(40), 5),
    ] {
        let drawn = drawing.with(gives!(i64, Some(4)), |draw, _| {
            draw.auto_concurrency(5);
        });
        assert_eq!(drawn.enabling(), (true, degree));
    }
}

#[test]
fn a_failure_gives_back_what_it_was_given() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<f64>("Vat");
    b.seed_amount(vat, 0.3);
    let tank = b.quantitative_place::<f64>("Tank");
    b.capacity(tank, 1.0);
    let blocked = || Err::<(), _>(std::io::Error::other("blocked"));
    let draw = b
        .transition("Draw", (), (), blocked)
        .inline()
        .amount_arc(vat.take_named("x").named("vat"))
        .amount_arc(tank.put_named("x").named("tank"))
        .binding_function(gives!(f64, Some(0.1)))
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    let firing = net.fire(draw).unwrap().unwrap();
    assert!(matches!(firing.outcome(), Some(Outcome::Failed(_))));
    assert_eq!(
        (figures!(net, vat), figures!(net, tank)),
        ((0.3, 0.0, 0.0), (0.0, 0.0, 0.0))
    );
    let last = net.drain_events().next_back();
    let Some(Event::Failed { amounts, .. }) = last else {
        panic!("{last:?}")
    };
    assert_eq!(amounts[0].amount, AnyAmount::Real(0.1));
}

// ----- in a run -------------------------------------------------------------------

/// Three firings at a time, each on a thread: none takes more than 4, and no
/// more than fits is ever under way.
#[test]
fn a_run_moves_what_the_function_gives_within_the_room_on_threads_too() {
    fn up_to_4(vat: &AmountArc<i64>, tank: &AmountArc<i64>) -> Option<(i64,)> {
        Some((vat.level.available.min(tank.level.room?).min(4),))
    }
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let seen: Seen<i64> = Seen::default();
        let noted = Arc::clone(&seen);
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place::<i64>("Vat");
        b.seed_amount(vat, 20);
        let tank = b.quantitative_place::<i64>("Tank");
        b.capacity(tank, 14);
        b.transition(
            "Draw",
            (petritype::Amount::<i64>::named("vat"),),
            (),
            move |vat: AmountArc<i64>| noted.lock().unwrap().push(vat),
        )
        .auto_concurrency(3)
        .amount_arc(vat.take_named("x").at_most(4).named("vat"))
        .amount_arc(tank.put_named("x").named("tank"))
        .binding_function(BindingFunction::function(
            "up_to_4",
            ("vat", "tank"),
            ("x",),
            up_to_4,
        ));
        let mut net = b.build().unwrap();
        let limits = Limits {
            stop_after_n_firings: Some(9),
            ..Limits::default()
        };
        drivers::run(&mut net, mode, limits).unwrap();
        let mut given: Vec<Option<i64>> = asked(&seen).iter().map(|vat| vat.arc_amount).collect();
        given.sort_unstable();
        assert_eq!(given, [Some(2), Some(4), Some(4), Some(4)]);
        assert_eq!((net.level(vat).amount, net.level(tank).amount), (6, 14));
    }
}

// ----- with a tolerance -----------------------------------------------------------

#[test]
fn an_amount_is_judged_with_its_place_s_tolerance_and_one_that_covers_it_exactly() {
    let fits = ((true, 1), None);
    assert_eq!(near(1.0, None, |arc| arc, 1.05), fits);
    assert_eq!(near(5.0, None, |arc| arc.at_most(1.0), 1.05), fits);
    assert_eq!(near(5.0, None, |arc| arc.at_least(1.0), 0.95), fits);
    // Nothing comes out of nothing, and goes into a full place, beside a token.
    let small = |vat: f64, tank: f64, x: f64| {
        let mut b = NetBuilder::new();
        let from = b.quantitative_place::<f64>("Vat");
        b.seed_amount(from, vat);
        b.tolerance(from, 0.1);
        let into = b.quantitative_place::<f64>("Tank");
        b.seed_amount(into, tank);
        b.capacity(into, 1.0);
        b.tolerance(into, 0.1);
        let slips = b.place::<u32>("Slips");
        b.seed(slips, [1]);
        let draw = b
            .transition_no_function("Draw")
            .input_arc(TakeArc::new(slips).named("slip"))
            .amount_arc(from.take_named("x").named("vat"))
            .amount_arc(into.put_named("x").named("tank"))
            .binding_function(gives!(f64, Some(x)))
            .id();
        held_back(&b.build().unwrap(), draw).expect("a limit holds it back")
    };
    let words = "place \"Vat\" keeps 0.0 and holds 0.0, so 0.0 may be taken and not the 0.05 of \
                 input arc \"vat\"";
    assert_eq!(small(0.0, 0.0, 0.05), words);
    let words = "place \"Tank\" has a capacity of 1.0 and holds 1.0, so it has room for 0.0 and not \
                 for the 0.05 of output arc \"tank\"";
    assert_eq!(small(5.0, 1.0, 0.05), words);
    // Never said to be for rounding, at a place with a tolerance.
    let told = small(0.05, 0.0, 0.05_f64.next_up());
    assert!(told.ends_with("of input arc \"vat\""), "{told}");
}

#[test]
fn what_rounding_alone_holds_back_says_so() {
    let drawn = Drawing {
        take: |arc| arc.at_most(0.3),
        ..holding(5.0)
    }
    .drawn(gives!(f64, Some(0.1 + 0.2)));
    let held = drawn.held_back().expect("the most holds it back");
    let words = "input arc \"vat\" takes at most 0.3: the firing would take 0.30000000000000004. ";
    assert!(held.starts_with(words), "{held}");
    let held = drawn.net.transition_status(drawn.draw).unwrap().held_back;
    assert!(matches!(
        held,
        Some(NotEnabledReason::AmountAtMost { rounding: true, .. })
    ));
}

// ----- the opt-in check -----------------------------------------------------------

#[test]
fn an_arc_that_may_take_nothing_makes_its_transition_a_source() {
    let build = |least: i64| {
        let mut b = NetBuilder::new();
        b.assert_no_source_transitions();
        let vat = b.quantitative_place::<i64>("Vat");
        b.transition_no_function("Draw")
            .amount_arc(vat.take_named("x").at_least(least).named("vat"))
            .binding_function(gives!(i64, Some(1)));
        b.build()
    };
    assert!(
        matches!(build(0), Err(BuildError::SourceTransition { transition }) if transition == "Draw")
    );
    build(1).expect("it takes 1 or more in each firing");
    // One that is a parameter counts as it stands.
    for (few, a_source) in [(0.0, true), (0.5, false)] {
        let mut b = NetBuilder::new();
        b.assert_no_source_transitions();
        b.param("few", few);
        let vat = b.quantitative_place::<f64>("Vat");
        let few = Parameter::named("few");
        b.transition_no_function("Draw")
            .amount_arc(vat.take_named("x").at_least(few).named("vat"))
            .binding_function(gives!(f64, Some(1.0)));
        assert_eq!(b.build().is_err(), a_source);
    }
}

/// The id of the place `Vat`, for a reader of the events.
#[test]
fn an_event_names_the_place_of_a_named_amount() {
    let mut drawn = holding(10).drawn(gives!(i64, Some(3)));
    drawn.fire();
    let events: Vec<Event> = drawn.net.drain_events().collect();
    let Event::Launched { amounts, .. } = &events[0] else {
        panic!("{events:?}")
    };
    let places: Vec<PlaceId> = amounts.iter().map(|told| told.place).collect();
    assert_eq!(places, [drawn.vat.id(), drawn.tank.id()]);
}
