//! A program adds an amount to a quantitative place, removes one and sets the
//! number (`Net::add_amount`, `remove_amount`, `set_amount`): at a place of
//! whole numbers and at one of reals, up to each limit and one step past it,
//! at a port and in a net inside a net. A write is done whole or refused
//! whole, telling every reason. What firings hold there is written against in
//! the library's own tests (`src/amount_writes.rs`).

use std::panic::{AssertUnwindSafe, catch_unwind};

use petritype::{
    AnyAmount, EncapsulatedRefusal, Filter, Guard, Inside, Lent, Net, NetBuilder, NetError,
    Observing, QuantityRef, Stepping, TakeArc,
};

type Write<Q> = fn(&mut Net, QuantityRef<Q>, Q) -> Result<(), NetError>;

const WHOLE: [Write<i64>; 3] = [Net::add_amount, Net::remove_amount, Net::set_amount];
const REAL: [Write<f64>; 3] = [Net::add_amount, Net::remove_amount, Net::set_amount];
const ACTS: [&str; 3] = [
    "add an amount to",
    "remove an amount from",
    "set the amount of",
];

/// An exposed net with one quantitative place, as `declare` makes it.
fn one<Q>(declare: impl FnOnce(&mut NetBuilder) -> QuantityRef<Q>) -> (Net, QuantityRef<Q>) {
    let mut b = NetBuilder::new();
    let place = declare(&mut b);
    b.exposed();
    let mut net = b.build().expect("a net");
    net.record_events(true);
    (net, place)
}

fn till(amount: i64, minimum: i64, capacity: Option<i64>) -> (Net, QuantityRef<i64>) {
    one(|b| {
        let till = b.quantitative_place("Till");
        b.seed_amount(till, amount);
        b.minimum(till, minimum);
        if let Some(capacity) = capacity {
            b.capacity(till, capacity);
        }
        till
    })
}

fn water(
    amount: f64,
    minimum: f64,
    capacity: Option<f64>,
    tolerance: Option<f64>,
) -> (Net, QuantityRef<f64>) {
    one(|b| {
        let water = b.quantitative_place("Water");
        b.seed_amount(water, amount);
        b.minimum(water, minimum);
        if let Some(capacity) = capacity {
            b.capacity(water, capacity);
        }
        if let Some(tolerance) = tolerance {
            b.absolute_tolerance(water, tolerance);
        }
        water
    })
}

struct Cellar {
    net: Net,
    keg: QuantityRef<f64>,
    spilt: QuantityRef<f64>,
}

/// `Keg`, its port, and `Spilt`, which is none.
fn cellar(exposed: bool) -> Cellar {
    let mut b = NetBuilder::new();
    let keg = b.quantitative_place("Keg");
    b.seed_amount(keg, 1.5);
    b.capacity(keg, 2.0);
    b.minimum(keg, 0.5);
    b.port(keg);
    let spilt = b.quantitative_place("Spilt");
    if exposed {
        b.exposed();
    }
    let net = b.build().expect("a cellar");
    Cellar { net, keg, spilt }
}

/// The refusal of `write`, which leaves the net as it was and tells nobody.
#[track_caller]
fn refused<Q>(net: &mut Net, place: QuantityRef<Q>, write: Write<Q>, amount: Q) -> NetError {
    net.drain_events();
    let before = (net.any_level(place.id()), net.state_counter());
    let refusal = write(net, place, amount).expect_err("refused");
    assert_eq!((net.any_level(place.id()), net.state_counter()), before);
    assert_eq!(net.drain_events().count(), 0);
    refusal
}

fn words(refusal: &NetError) -> String {
    refusal.message_naming(None, None)
}

/// The kind of each reason, in order.
fn kinds(refusal: &NetError) -> Vec<&'static str> {
    refusal
        .reasons()
        .map(|reason| match reason {
            NetError::UnfitAmount { .. } => "unfit",
            NetError::WithinTolerance { .. } => "within_tolerance",
            NetError::AmountPastCapacity { .. } => "place_full",
            NetError::AmountBelowMinimum { .. } => "below_minimum",
            NetError::AmountBeingRead { .. } => "amount_being_read",
            NetError::EncapsulatedNet { .. } => "encapsulated_net",
            NetError::SubnetHeld { .. } => "subnet_held",
            other => panic!("another reason: {other}"),
        })
        .collect()
}

// ----- what is done -----

#[test]
fn a_whole_number_is_added_to_removed_from_and_set() {
    let (mut net, till) = till(3, 1, Some(5));
    net.add_amount(till, 2).expect("room for 2");
    assert_eq!(net.level(till).amount, 5);
    net.remove_amount(till, 4).expect("4 above the minimum");
    assert_eq!(net.level(till).amount, 1);
    net.set_amount(till, 4).expect("within the limits");
    assert_eq!(net.level(till).amount, 4);
}

#[test]
fn a_real_number_is_added_to_removed_from_and_set() {
    let (mut net, water) = water(1.5, 0.5, Some(2.0), None);
    net.add_amount(water, 0.5).expect("room for 0.5");
    assert_eq!(net.level(water).amount, 2.0);
    net.remove_amount(water, 1.5).expect("above the minimum");
    assert_eq!(net.level(water).amount, 0.5);
    net.set_amount(water, 1.0).expect("within the limits");
    assert_eq!(net.level(water).amount, 1.0);
}

#[test]
fn minus_zero_is_set_as_zero() {
    let (mut net, water) = water(1.5, 0.0, None, None);
    net.set_amount(water, -0.0).expect("0");
    assert_eq!(net.level(water).amount.to_bits(), 0.0_f64.to_bits());
}

#[test]
fn a_sum_that_rounding_would_carry_past_a_limit_ends_at_the_limit() {
    let (mut net, water) = water(0.3, 0.1, Some(0.9), None);
    let room = net.level(water).room.expect("a capacity");
    assert!(0.3 + room > 0.9);
    net.add_amount(water, room).expect("the room itself");
    assert_eq!(net.level(water).amount, 0.9);
    net.set_amount(water, 0.7).expect("within the limits");
    let available = net.level(water).available;
    assert!(0.7 - available < 0.1);
    net.remove_amount(water, available)
        .expect("what is available");
    assert_eq!(net.level(water).amount, 0.1);
}

#[test]
fn with_a_tolerance_as_much_as_fits_is_done_and_ends_at_the_limit() {
    let (mut net, water) = water(0.7, 0.0, Some(1.0), Some(0.001));
    net.remove_amount(water, 0.7005).expect("within it");
    assert_eq!(net.level(water).amount, 0.0);
    net.add_amount(water, 1.0005).expect("within it");
    assert_eq!(net.level(water).amount, 1.0);
    net.set_amount(water, 1.0005).expect("within it");
    assert_eq!(net.level(water).amount, 1.0);
    net.set_amount(water, 0.9995).expect("within the limits");
    assert_eq!(net.level(water).amount, 1.0, "within it on either side");
    net.set_amount(water, 0.5).expect("within the limits");
    net.set_amount(water, 0.5005).expect("a set moves nothing");
    assert_eq!(net.level(water).amount, 0.5005);
}

#[test]
fn a_place_below_its_minimum_is_added_to_and_set_higher() {
    let (mut net, till) = till(2, 5, None);
    net.add_amount(till, 1).expect("room");
    net.set_amount(till, 4).expect("higher than 3");
    assert_eq!(net.level(till).amount, 4);
    let refusal = refused(&mut net, till, Net::set_amount, 3);
    assert_eq!(kinds(&refusal), ["below_minimum"]);

    let (mut net, water) = water(0.625, 1.0, None, Some(0.25));
    let refusal = refused(&mut net, water, Net::set_amount, 0.5);
    assert_eq!(
        kinds(&refusal),
        ["below_minimum"],
        "not down a tolerance at a time"
    );
    net.set_amount(water, 0.625).expect("no less than before");
    assert_eq!(net.level(water).amount, 0.625);
}

#[test]
fn a_number_below_0_is_set_where_the_minimum_lets_it() {
    let (mut net, till) = till(-20, -500, Some(0));
    net.remove_amount(till, 480).expect("down to the minimum");
    assert_eq!(net.level(till).amount, -500);
    net.set_amount(till, -1).expect("within the limits");
    assert_eq!(net.level(till).amount, -1);
}

#[test]
fn a_net_inside_is_written_by_itself_and_its_port_reads_the_same_around() {
    let Cellar {
        net: inner,
        keg,
        spilt,
    } = cellar(true);
    let mut b = NetBuilder::new();
    let place = b.subnet_place("Cellar", inner);
    b.exposed();
    let tavern = b.build().expect("a tavern");
    let mut b = NetBuilder::new();
    let around = b.subnet_place("Tavern", tavern);
    b.exposed();
    let mut street = b.build().expect("a street");
    street
        .subnet_scope(around.id(), |tavern| {
            tavern
                .subnet_scope(place.id(), |cellar| {
                    cellar.add_amount(keg, 0.25)?;
                    cellar.set_amount(spilt, 0.1)
                })
                .expect("nothing holds the cellar")
        })
        .expect("nothing holds the tavern")
        .expect("within the limits");
    let tavern = street.subnet(around.id()).expect("the tavern");
    let cellar = tavern.subnet(place.id()).expect("the cellar");
    assert_eq!(cellar.level(keg).amount, 1.75);
    assert_eq!(cellar.level(spilt).amount, 0.1);
    let port = tavern.place_named("Cellar").expect("the subnet place");
    let port = petritype::PlaceId::new(port.index() + 1);
    assert_eq!(tavern.any_level(port), cellar.any_level(keg.id()));
}

#[test]
fn an_encapsulated_net_is_written_at_its_ports() {
    let Cellar {
        mut net,
        keg,
        spilt,
    } = cellar(false);
    net.add_amount(keg, 0.25).expect("a port");
    assert_eq!(net.level(keg).amount, 1.75);
    for (write, act) in REAL.into_iter().zip(ACTS) {
        let refusal = refused(&mut net, spilt, write, 0.5);
        let NetError::EncapsulatedNet {
            place, act: said, ..
        } = &refusal
        else {
            panic!("{refusal}");
        };
        assert_eq!((place.as_deref(), *said), (Some("Spilt"), act));
        let id = format!("{:?}", net.id());
        assert_eq!(
            words(&refusal).split("; also, ").next(),
            Some(&*format!(
                "cannot {act} \"Spilt\" from outside net \"{id}\", which is encapsulated: from \
                 outside it, tokens are written only at its ports, and \"Spilt\" is not one. Mark \
                 the place as a port, start the net with the token in its definition, or declare \
                 the net exposed"
            ))
        );
    }
}

#[test]
fn a_net_inside_an_encapsulated_one_is_written_by_nobody_outside() {
    let Cellar {
        net: inner, keg, ..
    } = cellar(true);
    let mut b = NetBuilder::new();
    let place = b.subnet_place("Cellar", inner);
    let mut net = b.build().expect("a tavern");
    let refusal = net
        .subnet_scope(place.id(), |cellar| cellar.set_amount(keg, 1.0))
        .expect("nothing holds the cellar")
        .expect_err("the tavern is encapsulated");
    assert!(matches!(
        refusal,
        NetError::EncapsulatedNet {
            why: EncapsulatedRefusal::Around { .. },
            ..
        }
    ));
}

/// The nets a token carries: what is read of them is worked out again as an
/// amount in one changes.
#[test]
fn a_guard_that_reads_an_amount_in_a_carried_net_is_asked_again_and_so_is_a_key() {
    let Cellar {
        net: inner, keg, ..
    } = cellar(true);
    let mut b = NetBuilder::new();
    let cellars = b.place_nested::<Net>("Cellars");
    b.stepping(cellars, Stepping::Passive);
    b.key(cellars, "hundredths", move |cellar: &Net| {
        (cellar.level(keg).amount * 100.0) as i64
    });
    let sold = b.place_nested::<Net>("Sold");
    let sell = b
        .transition(
            "Sell",
            (TakeArc::new(cellars).named("cellar"),),
            (sold.named("sold").passing_on("cellar"),),
            |cellar: Lent<Net>| (cellar.pass_on(),),
        )
        .guard(Guard::function("full", ("cellar",), move |cellar: &Net| {
            cellar.level(keg).amount == 2.0
        }))
        .inline()
        .id();
    b.exposed();
    let mut net = b.build().expect("a street");
    let token = net.put(cellars, inner);
    assert!(!net.enabled().contains(&sell));
    net.nested_scope(cellars.id(), token, |nets| {
        nets[0].1.set_amount(keg, 2.0).expect("within the limits");
    })
    .expect("nothing holds the cellar");
    assert!(net.enabled().contains(&sell));
    let full = Filter::equal("hundredths", 200);
    assert_eq!(
        net.first_match(cellars.id(), &full).expect("a key"),
        Some(token)
    );
}

// ----- what is refused, one step past -----

#[test]
fn one_step_past_a_limit_of_a_whole_place_is_refused() {
    for (write, amount, kind, said) in [
        (
            WHOLE[0],
            3,
            "place_full",
            "has a capacity of 5 and holds 3, so it has room for 2 and not for 3",
        ),
        (
            WHOLE[1],
            3,
            "below_minimum",
            "keeps 1 and holds 3, so 2 may be removed and not 3",
        ),
        (
            WHOLE[2],
            6,
            "place_full",
            "has a capacity of 5, and 6 is above it",
        ),
        (
            WHOLE[2],
            0,
            "below_minimum",
            "keeps 1 and holds 3, and 0 is less than both",
        ),
    ] {
        let (mut net, till) = till(3, 1, Some(5));
        let refusal = refused(&mut net, till, write, amount);
        assert_eq!(kinds(&refusal), [kind]);
        assert_eq!(words(&refusal), format!("place \"Till\" {said}"));
        assert_eq!(
            refusal.to_string(),
            format!("place \"Till\" ({:?}) {said}", till.id())
        );
    }
}

#[test]
fn a_step_past_a_limit_of_a_real_place_is_at_it_and_clearly_more_is_refused() {
    for (write, step, lands, amount, kind, said) in [
        (
            REAL[0],
            0.5_f64.next_up(),
            2.0,
            0.501,
            "place_full",
            "has a capacity of 2.0 and holds 1.5, so it has room for 0.5 and not for 0.501",
        ),
        (
            REAL[1],
            1.0_f64.next_up(),
            0.5,
            1.001,
            "below_minimum",
            "keeps 0.5 and holds 1.5, so 1.0 may be removed and not 1.001",
        ),
        (
            REAL[2],
            2.0_f64.next_up(),
            2.0,
            2.001,
            "place_full",
            "has a capacity of 2.0, and 2.001 is above it",
        ),
        (
            REAL[2],
            0.5_f64.next_down(),
            0.5,
            0.499,
            "below_minimum",
            "keeps 0.5 and holds 1.5, and 0.499 is less than both",
        ),
    ] {
        let (mut net, place) = water(1.5, 0.5, Some(2.0), None);
        let refusal = refused(&mut net, place, write, amount);
        assert_eq!(kinds(&refusal), [kind]);
        assert_eq!(words(&refusal), format!("place \"Water\" {said}"));
        write(&mut net, place, step).expect("the same amount as what fits");
        assert_eq!(net.level(place).amount, lands);
    }
}

#[test]
fn more_than_the_difference_allowed_past_a_limit_is_refused() {
    for (write, fits) in REAL.into_iter().zip([0.75_f64, 1.25, 2.25]) {
        let of = || water(1.5, 0.5, Some(2.0), Some(0.25));
        let (mut net, place) = of();
        write(&mut net, place, fits).expect("the same amount as what fits");
        let (mut net, place) = of();
        refused(&mut net, place, write, fits + 0.001);
    }
}

/// Of a full place of 1000.0 one part in a thousand million is allowed, and
/// helps no amount that small.
#[test]
fn a_small_amount_moves_what_it_says_or_is_refused_by_its_limit() {
    let small = 0.000_001;
    let (mut net, tank) = water(1000.0, 0.0, Some(1000.0), None);
    let refusal = refused(&mut net, tank, Net::add_amount, small);
    assert_eq!(kinds(&refusal), ["place_full"]);
    net.remove_amount(tank, small).expect("it is there");
    assert_eq!(net.level(tank).amount, 1000.0 - small);
}

#[test]
fn an_amount_too_small_to_change_the_number_is_nothing_there() {
    let half_a_step = 0.000_000_000_000_05;
    for (number, write, amount) in [
        (1000.0, REAL[1], half_a_step),
        (500.0, REAL[0], 0.000_000_000_000_01),
        (1000.0, REAL[0], half_a_step),
    ] {
        let (mut net, vat) = water(number, 0.0, Some(1000.0), None);
        let refusal = refused(&mut net, vat, write, amount);
        assert!(matches!(
            &refusal,
            NetError::WithinTolerance { amount: told, absolute_tolerance, also, .. }
                if (*told, *absolute_tolerance) == (AnyAmount::Real(amount), AnyAmount::Real(0.0))
                    && also.is_empty()
        ));
        assert_eq!(
            words(&refusal),
            format!(
                "the amount {} is too small to change the number {number:?} of quantitative \
                 place \"Water\", and so is nothing there",
                petritype::text_of_a_real(amount)
            )
        );
        let named = format!("place \"Water\" ({:?}), and so is", vat.id());
        assert!(refusal.to_string().contains(&named), "{refusal}");
        net.set_amount(vat, 0.0).expect("within the limits");
        net.add_amount(vat, amount).expect("while that is so");
    }
}

#[test]
fn the_fields_of_a_refusal_are_the_place_s_figures() {
    let real = AnyAmount::Real;
    let (mut net, water) = water(1.5, 0.5, Some(2.0), None);
    let mut full = |write, amount| {
        let refusal = refused(&mut net, water, write, amount);
        let NetError::AmountPastCapacity {
            place,
            name,
            capacity,
            held,
            present,
            adding,
            ..
        } = refusal
        else {
            panic!("{refusal}");
        };
        assert_eq!((place, &*name), (water.id(), "Water"));
        [capacity, held, present, adding]
    };
    assert_eq!(full(Net::add_amount, 1.0), [2.0, 1.5, 1.5, 1.0].map(real));
    assert_eq!(full(Net::set_amount, 5.0), [2.0, 0.0, 1.5, 5.0].map(real));
    let mut low = |write, amount| {
        let refusal = refused(&mut net, water, write, amount);
        let NetError::AmountBelowMinimum {
            place,
            name,
            minimum,
            present,
            left,
            ..
        } = refusal
        else {
            panic!("{refusal}");
        };
        assert_eq!((place, &*name), (water.id(), "Water"));
        [minimum, present, left]
    };
    assert_eq!(low(Net::remove_amount, 1.25), [0.5, 1.5, 0.25].map(real));
    assert_eq!(low(Net::set_amount, 0.25), [0.5, 1.5, 0.25].map(real));
}

#[test]
fn the_range_bounds_a_place_that_declares_no_capacity() {
    let (mut net, till) = till(i64::MAX - 1, 0, None);
    assert_eq!(
        words(&refused(&mut net, till, Net::add_amount, 2)),
        "place \"Till\" may hold at most 9223372036854775807, the end of the range of a whole \
         number, and holds 9223372036854775806, so it has room for 1 and not for 2"
    );
}

#[test]
fn what_is_no_number_of_the_place_is_refused() {
    let (mut net, water) = water(1.5, 0.0, None, None);
    for write in REAL {
        for (amount, said) in [
            (f64::NAN, "nan"),
            (f64::INFINITY, "inf"),
            (f64::NEG_INFINITY, "-inf"),
        ] {
            let refusal = refused(&mut net, water, write, amount);
            assert_eq!(kinds(&refusal), ["unfit"]);
            assert_eq!(
                words(&refusal),
                format!("place \"Water\": the amount is {said}: a real number is finite")
            );
        }
    }
}

#[test]
fn an_amount_added_or_removed_is_above_0() {
    let rest = "an amount added or removed is above 0";
    for at in 0..2 {
        let (mut net, till) = till(3, 0, None);
        for amount in [0, -1] {
            let refusal = refused(&mut net, till, WHOLE[at], amount);
            assert_eq!(
                words(&refusal),
                format!("place \"Till\": the amount is {amount}: {rest}")
            );
        }
        let (mut net, water) = water(1.5, 0.0, None, None);
        for (amount, said) in [(0.0, "0.0"), (-0.0, "0.0"), (-0.5, "-0.5")] {
            let refusal = refused(&mut net, water, REAL[at], amount);
            assert_eq!(
                words(&refusal),
                format!("place \"Water\": the amount is {said}: {rest}")
            );
        }
    }
}

/// `Syrup` stands full, so that any more is past its room.
fn syrup(b: &mut NetBuilder) -> QuantityRef<f64> {
    let syrup = b.quantitative_place("Syrup");
    b.seed_amount(syrup, 2.0);
    b.capacity(syrup, 2.0);
    b.minimum(syrup, 1.0);
    b.absolute_tolerance(syrup, 0.1);
    syrup
}

#[test]
fn an_amount_no_more_than_the_tolerance_is_told_alone_among_the_place_s_own_reasons() {
    let (mut net, syrup) = one(syrup);
    for write in [REAL[0], REAL[1]] {
        let refusal = refused(&mut net, syrup, write, 0.1);
        assert!(matches!(
            &refusal,
            NetError::WithinTolerance { place, name, amount, absolute_tolerance, also, .. }
                if *place == syrup.id()
                    && name == "Syrup"
                    && (*amount, *absolute_tolerance) == (AnyAmount::Real(0.1), AnyAmount::Real(0.1))
                    && also.is_empty()
        ));
        assert_eq!(
            words(&refusal),
            "the amount 0.1 is no more than the absolute tolerance 0.1 of quantitative place \"Syrup\", \
             and so is nothing there"
        );
        assert_eq!(
            refusal.to_string(),
            format!(
                "the amount 0.1 is no more than the absolute tolerance 0.1 of quantitative place \"Syrup\" \
                 ({:?}), and so is nothing there",
                syrup.id()
            )
        );
    }
    let refusal = refused(&mut net, syrup, Net::add_amount, 0.25);
    assert_eq!(kinds(&refusal), ["place_full"]);
}

/// That the place is no port, that an encapsulated net is around, and that a
/// firing holds the subnet.
#[test]
fn an_amount_within_the_tolerance_is_told_with_each_reason_of_another_kind() {
    for (exposed, outer_exposed) in [(true, true), (true, false), (false, true), (false, false)] {
        let mut b = NetBuilder::new();
        let syrup = syrup(&mut b);
        if exposed {
            b.exposed();
        }
        let inner = b.build().expect("a bar");
        let mut b = NetBuilder::new();
        let place = b.subnet_place("Bar", inner);
        if outer_exposed {
            b.exposed();
        }
        let mut net = b.build().expect("a tavern");
        let refusal = net
            .subnet_scope(place.id(), |bar| refused(bar, syrup, Net::add_amount, 0.05))
            .expect("nothing holds the bar");
        let mut expected = vec!["within_tolerance"];
        expected.extend((!exposed).then_some("encapsulated_net"));
        expected.extend((!outer_exposed).then_some("encapsulated_net"));
        assert_eq!(kinds(&refusal), expected);
    }
}

#[test]
fn every_reason_is_told_in_order() {
    let Cellar {
        net: inner,
        keg,
        spilt,
    } = cellar(false);
    let mut b = NetBuilder::new();
    let place = b.subnet_place("Cellar", inner);
    let mut net = b.build().expect("a tavern");
    let (more, unfit) = net
        .subnet_scope(place.id(), |cellar| {
            (
                refused(cellar, spilt, Net::remove_amount, 1.0),
                refused(cellar, keg, Net::remove_amount, -1.0),
            )
        })
        .expect("nothing holds the cellar");
    assert_eq!(
        kinds(&more),
        ["encapsulated_net", "encapsulated_net", "below_minimum"]
    );
    assert!(
        words(&more).ends_with(
            "; also, place \"Spilt\" keeps 0.0 and holds 0.0, so 0.0 may be removed and not 1.0"
        ),
        "{more}"
    );
    assert_eq!(kinds(&unfit), ["unfit", "encapsulated_net"]);
    assert!(
        !words(&unfit).contains("keeps"),
        "what is no amount is compared with nothing"
    );
}

#[test]
fn a_handle_of_another_net_is_told_alone() {
    let (mut net, _) = till(3, 0, None);
    let (_, foreign) = till(3, 0, None);
    for write in WHOLE {
        let refusal = write(&mut net, foreign, -1).expect_err("another net's");
        assert!(
            matches!(refusal, NetError::NoSuchPlace { place } if place == foreign.id()),
            "{refusal}"
        );
    }
}

#[test]
fn an_observer_that_fails_leaves_the_write_whole() {
    let (mut net, till) = till(20, 0, None);
    let stopping = Observing {
        inside: Inside::No,
        stop_on_failure: true,
    };
    net.observe_with(|_, _, _| panic!("no paper"), stopping);
    let made = catch_unwind(AssertUnwindSafe(|| net.set_amount(till, 8)));
    assert!(made.is_err());
    assert_eq!(net.level(till).amount, 8);
    assert_eq!(net.drain_events().count(), 2, "both events are recorded");
}
