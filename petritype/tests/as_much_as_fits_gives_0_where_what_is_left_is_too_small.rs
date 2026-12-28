//! Where rounding leaves a sliver to move, too small to change the number of a
//! place that the amount is taken from or put into, nothing fits, and "as much as
//! fits" gives 0, as where nothing at all is left. Its transition is then
//! enabled and moves 0, whichever order its arcs are declared in.

use petritype::{
    AnyAmount, BindingFunction, Launch, Level, Net, NetBuilder, NotEnabledReason, QuantityRef,
    TakeArc, TransitionId,
};

/// 0.1 plus 0.2 less 0.3, as floats have it.
const SLIVER: f64 = 5.551_115_123_125_783e-17;

/// What 1.0 less 0.98 less 0.02 leaves.
const SMALLER: f64 = 1.734_723_475_976_807e-17;

/// A place that `Top` takes as much as fits from, or puts it into.
#[derive(Clone, Copy)]
struct At {
    name: &'static str,
    /// What it holds before another firing takes `out` and keeps room for `coming`.
    holds: f64,
    out: f64,
    coming: f64,
    minimum: f64,
    capacity: Option<f64>,
    takes: bool,
    /// What `Top` takes there besides, a fixed amount.
    fixed_take: Option<f64>,
    at_least: f64,
    at_most: Option<f64>,
}

const WELL: At = At {
    name: "Well",
    holds: 1.0,
    out: 0.0,
    coming: 0.0,
    minimum: 0.0,
    capacity: None,
    takes: true,
    fixed_take: None,
    at_least: 0.0,
    at_most: None,
};

const TANK: At = At {
    name: "Tank",
    holds: 0.5,
    capacity: Some(1.0),
    takes: false,
    ..WELL
};

struct Topping {
    net: Net,
    places: Vec<QuantityRef<f64>>,
    top: TransitionId,
}

impl Topping {
    fn levels(&self) -> Vec<Level<f64>> {
        let places = self.places.iter();
        places.map(|&place| self.net.level(place)).collect()
    }

    fn enabled(&self) -> bool {
        self.net.transition_status(self.top).unwrap().enabled
    }

    fn held_back(&self) -> Option<NotEnabledReason> {
        self.net.transition_status(self.top).unwrap().held_back
    }
}

/// `Top` takes a slip and moves as much as fits at all of `at`, its arcs declared
/// in that order, while another firing holds what each says.
fn topping(at: &[At]) -> Topping {
    let mut b = NetBuilder::new();
    let slips = b.place::<u32>("Slips");
    b.seed(slips, [1]);
    let mut places = Vec::new();
    let mut holding = Vec::new();
    for at in at {
        let place = b.quantitative_place::<f64>(at.name);
        b.seed_amount(place, at.holds);
        b.minimum(place, at.minimum);
        if let Some(capacity) = at.capacity {
            b.capacity(place, capacity);
        }
        places.push(place);
        for (amount, takes) in [(at.out, true), (at.coming, false)] {
            if amount > 0.0 {
                let name = format!("Hold {} {takes}", at.name);
                let mut hold = b.transition(name, (), (), || ());
                let arc = if takes {
                    place.take(amount).named("held")
                } else {
                    place.put(amount).named("held")
                };
                holding.push(hold.waits_for_launch().amount_arc(arc).id());
            }
        }
    }
    let mut top = b.transition_no_function("Top");
    top.input_arc(TakeArc::new(slips).named("slip"))
        .binding_function(BindingFunction::as_much_as_fits("much"));
    for (at, place) in at.iter().zip(&places) {
        let arc = if at.takes {
            place.take_named("much")
        } else {
            place.put_named("much")
        };
        let arc = match at.at_most {
            Some(most) => arc.at_most(most),
            None => arc,
        };
        top.amount_arc(arc.at_least(at.at_least).named(at.name));
        if let Some(take) = at.fixed_take {
            top.amount_arc(place.take(take).named("fixed"));
        }
    }
    let top = top.id();
    let mut net = b.build().expect("it is declared well");
    for hold in holding {
        net.fire(hold).expect("it keeps what it takes and puts");
    }
    Topping { net, places, top }
}

/// Holds `Top` to be enabled and to move 0, with the arcs in either order.
fn moves_0(at: &[At]) {
    let backwards: Vec<At> = at.iter().rev().copied().collect();
    for at in [at, &backwards] {
        let mut it = topping(at);
        assert!(
            it.enabled(),
            "{:?}",
            at.iter().map(|at| at.name).collect::<Vec<_>>()
        );
        assert_eq!(it.held_back(), None);
        let before = it.levels();
        it.net
            .fire_with(it.top, Launch::WAIT)
            .expect("it can launch");
        assert_eq!(it.levels(), before);
        assert!(!it.enabled(), "the slip is taken");
    }
}

#[test]
fn it_puts_0_where_all_the_room_is_kept_for_another_firing() {
    for (holds, coming, room) in [(0.9, 0.1, 0.0), (0.98, 0.02, SMALLER), (0.7, 0.3, SLIVER)] {
        let tank = At {
            holds,
            coming,
            ..TANK
        };
        assert_eq!(topping(&[tank]).levels()[0].room, Some(room));
        moves_0(&[tank]);
        moves_0(&[tank, WELL]);
    }
}

#[test]
fn it_takes_0_where_another_firing_took_all_there_is() {
    for (out, minimum, left) in [(0.5, 0.5, 0.0), (0.98, 0.02, SMALLER), (0.7, 0.3, SLIVER)] {
        let well = At {
            out,
            minimum,
            ..WELL
        };
        assert_eq!(topping(&[well]).levels()[0].available, left);
        moves_0(&[well]);
    }
}

/// The well gives all it holds, which changes its own number and not the tank's.
#[test]
fn it_moves_0_where_a_sliver_is_too_small_at_another_place() {
    for holds in [0.0, SMALLER, 0.1 + 0.2 - 0.3] {
        moves_0(&[At { holds, ..WELL }, TANK]);
    }
}

#[test]
fn it_moves_0_where_the_most_an_arc_declares_is_too_small() {
    let at_most = Some(1e-17);
    moves_0(&[At { at_most, ..WELL }, TANK]);
}

/// Both have a room of 2.8e-17, which changes the number of the cup alone.
#[test]
fn it_moves_0_where_one_of_two_places_with_the_same_room_finds_it_too_small() {
    let cup = At {
        name: "Cup",
        holds: 0.499_999_999_999_999_94,
        out: 0.156,
        capacity: Some(0.5),
        ..TANK
    };
    let bowl = At {
        name: "Bowl",
        holds: 0.5,
        out: 0.15,
        ..cup
    };
    let it = topping(&[cup, bowl]);
    let rooms: Vec<_> = it.levels().iter().map(|level| level.room).collect();
    assert_eq!(rooms, [Some(2.775_557_561_562_891_4e-17); 2]);
    moves_0(&[cup, bowl]);
}

/// The spring gives a sliver more than the fixed take of the vat, which holds
/// that back. The take, 0.125, is too small to change the sea, where what the
/// spring gives is not. The vat is judged beside its fixed take, and 0 fits there.
#[test]
fn it_moves_0_where_the_fixed_take_it_comes_down_to_is_too_small_elsewhere() {
    let vat = At {
        name: "Vat",
        holds: 0.999_999_999_999_999_9,
        out: 0.875,
        fixed_take: Some(0.125),
        ..TANK
    };
    let spring = At {
        name: "Spring",
        holds: 0.125_000_000_000_000_03,
        ..WELL
    };
    let sea = At {
        name: "Sea",
        holds: 1_125_899_906_842_624.0,
        capacity: None,
        ..TANK
    };
    for at in [[vat, spring, sea], [sea, spring, vat], [spring, sea, vat]] {
        let mut it = topping(&at);
        assert!(it.enabled());
        let before = it.levels();
        it.net
            .fire_with(it.top, Launch::WAIT)
            .expect("it can launch");
        for ((at, before), after) in at.iter().zip(before).zip(it.levels()) {
            let took = at.fixed_take.unwrap_or(0.0);
            assert_eq!(after.amount, before.amount - took, "{}", at.name);
        }
    }
}

#[test]
fn with_a_least_what_holds_it_back_is_told_with_the_sliver_there_is() {
    let at_least = 0.1;
    let tank = At {
        holds: 0.98,
        coming: 0.02,
        at_least,
        ..TANK
    };
    let held = topping(&[tank]).held_back();
    let Some(NotEnabledReason::NoRoomForAmount { asked, had, .. }) = held else {
        panic!("{held:?}")
    };
    let figures = [at_least, SMALLER].map(AnyAmount::Real);
    assert_eq!([asked, had], figures);
    let well = At {
        out: 0.98,
        minimum: 0.02,
        at_least,
        ..WELL
    };
    let held = topping(&[well]).held_back();
    let Some(NotEnabledReason::AmountKeepsMinimum { asked, had, .. }) = held else {
        panic!("{held:?}")
    };
    assert_eq!([asked, had], figures);
}
