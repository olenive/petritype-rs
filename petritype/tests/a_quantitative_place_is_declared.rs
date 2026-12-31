//! A quantitative place holds one number in place of tokens: what it
//! declares, and what it refuses to be declared with, every reason at once
//! (`NetBuilder::quantitative_place`).

use petritype::{BuildError, Net, NetBuilder, PlaceId, QuantityRef};

/// Why a net with the places `declare` makes is not built, in words.
fn refusal(declare: impl FnOnce(&mut NetBuilder)) -> String {
    let mut b = NetBuilder::new();
    declare(&mut b);
    let refused = b
        .build()
        .expect_err("a declaration that contradicts itself");
    assert!(
        matches!(&refused, BuildError::QuantitativePlaceRefused { reasons, .. } if !reasons.is_empty()),
        "{refused:?}"
    );
    refused.to_string()
}

fn built(declare: impl FnOnce(&mut NetBuilder)) -> Net {
    let mut b = NetBuilder::new();
    declare(&mut b);
    b.build().expect("a lawful declaration")
}

#[test]
fn it_holds_0_with_a_minimum_of_0_and_no_capacity_unless_said() {
    let mut b = NetBuilder::new();
    let keg = b.quantitative_place::<f64>("Keg");
    let till = b.quantitative_place::<i64>("Till");
    let net = b.build().expect("a net");
    let level = net.level(keg);
    assert_eq!(
        (level.amount, level.minimum, level.capacity),
        (0.0, 0.0, None)
    );
    let level = net.level(till);
    assert_eq!((level.amount, level.minimum, level.capacity), (0, 0, None));
    for (_, info) in net.places() {
        assert!(!info.port && info.group.is_none(), "{info:?}");
    }
}

#[test]
fn its_number_and_its_limits_are_of_its_kind() {
    let mut b = NetBuilder::new();
    let keg = b.quantitative_place("Keg");
    b.seed_amount(keg, 1.5);
    b.capacity(keg, 2.0);
    b.minimum(keg, 0.5);
    let till = b.quantitative_place("Till");
    b.seed_amount(till, 3);
    b.capacity(till, 5);
    b.minimum(till, 1);
    let net = b.build().expect("a net");
    let level = net.level(keg);
    assert_eq!(
        (level.amount, level.capacity, level.minimum),
        (1.5, Some(2.0), 0.5)
    );
    let level = net.level(till);
    assert_eq!(
        (level.amount, level.capacity, level.minimum),
        (3, Some(5), 1)
    );
}

#[test]
fn a_second_word_on_its_number_or_a_limit_replaces_the_first() {
    let mut b = NetBuilder::new();
    let till = b.quantitative_place("Till");
    b.seed_amount(till, 30);
    b.seed_amount(till, 3);
    b.capacity(till, 1);
    b.capacity(till, 5);
    b.minimum(till, 9);
    b.minimum(till, 2);
    let level = b.build().expect("a net").level(till);
    assert_eq!(
        (level.amount, level.capacity, level.minimum),
        (3, Some(5), 2)
    );
}

#[test]
fn its_number_may_be_below_its_minimum_and_all_of_them_below_0() {
    let mut b = NetBuilder::new();
    let stock = b.quantitative_place("Stock");
    b.seed_amount(stock, 3);
    b.minimum(stock, 5);
    let account = b.quantitative_place("Account");
    b.seed_amount(account, -20);
    b.capacity(account, -18);
    b.minimum(account, -30);
    let closed = b.quantitative_place::<i64>("Closed");
    b.capacity(closed, 0);
    let net = b.build().expect("a net");
    assert_eq!(
        (net.level(stock).amount, net.level(stock).available),
        (3, 0)
    );
    let overdraft = net.level(account);
    assert_eq!(
        (overdraft.amount, overdraft.capacity, overdraft.minimum),
        (-20, Some(-18), -30)
    );
    assert_eq!((overdraft.available, overdraft.room), (10, Some(2)));
    assert_eq!(net.level(closed).room, Some(0));
}

#[test]
fn minus_zero_is_kept_as_zero() {
    let mut b = NetBuilder::new();
    let keg = b.quantitative_place::<f64>("Keg");
    b.seed_amount(keg, -0.0);
    b.minimum(keg, -0.0);
    b.capacity(keg, -0.0);
    let level = b.build().expect("a net").level(keg);
    for figure in [level.amount, level.minimum, level.capacity.unwrap()] {
        assert_eq!(figure.to_bits(), 0.0_f64.to_bits());
    }
}

#[test]
fn a_declaration_that_cannot_hold_is_refused_naming_the_place() {
    assert_eq!(
        refusal(|b| {
            let keg = b.quantitative_place("Keg");
            b.seed_amount(keg, f64::INFINITY);
        }),
        "quantitative place \"Keg\": the initial number is inf: a real number is finite"
    );
    assert_eq!(
        refusal(|b| {
            let keg = b.quantitative_place("Keg");
            b.seed_amount(keg, 4);
            b.capacity(keg, 3);
        }),
        "quantitative place \"Keg\": the initial number 4 is above the capacity 3"
    );
    assert_eq!(
        refusal(|b| {
            let keg = b.quantitative_place("Keg");
            b.seed_amount(keg, 1.0);
            b.capacity(keg, 3.0);
            b.minimum(keg, 5.0);
        }),
        "quantitative place \"Keg\": the minimum 5.0 is above the capacity 3.0"
    );
}

#[test]
fn every_reason_is_told_at_once() {
    assert_eq!(
        refusal(|b| {
            let keg = b.quantitative_place("Keg");
            b.seed_amount(keg, 9);
            b.capacity(keg, 3);
            b.minimum(keg, 5);
        }),
        "quantitative place \"Keg\": the minimum 5 is above the capacity 3; also, the initial \
         number 9 is above the capacity 3"
    );
    assert_eq!(
        refusal(|b| {
            let keg = b.quantitative_place("");
            b.seed_amount(keg, f64::NAN);
            b.capacity(keg, f64::INFINITY);
            b.minimum(keg, f64::NEG_INFINITY);
        }),
        "quantitative place \"\": the minimum is -inf: a real number is finite; also, the capacity \
         is inf: a real number is finite; also, the initial number is nan: a real number is \
         finite; also, it is named by the empty string; a name holds at least one character"
    );
    assert_eq!(
        refusal(|b| {
            let keg = b.quantitative_place("Keg");
            b.seed_amount(keg, 9.0);
            b.capacity(keg, 3.0);
            b.minimum(keg, f64::NAN);
        })
        .matches("; also, ")
        .count(),
        1,
        "a minimum that is no number is compared with no other, and the capacity still is"
    );
}

#[test]
fn a_capacity_below_0_needs_a_number_given() {
    assert_eq!(
        refusal(|b| {
            let account = b.quantitative_place("Account");
            b.capacity(account, -18);
            b.minimum(account, -30);
        }),
        "quantitative place \"Account\": the initial number 0 is above the capacity -18"
    );
}

#[test]
fn an_empty_name_is_refused() {
    assert_eq!(
        refusal(|b| {
            b.quantitative_place::<i64>("");
        }),
        "quantitative place \"\": it is named by the empty string; a name holds at least one \
         character"
    );
}

#[test]
fn the_first_place_that_contradicts_itself_is_told() {
    let words = refusal(|b| {
        for name in ["Keg", "Vat"] {
            let place = b.quantitative_place(name);
            b.seed_amount(place, f64::NAN);
        }
    });
    assert!(words.starts_with("quantitative place \"Keg\": "), "{words}");
}

#[test]
fn it_has_nothing_of_a_token_place() {
    let net = built(|b| {
        let keg = b.quantitative_place("Keg");
        b.seed_amount(keg, 1.5);
        b.quantitative_place::<i64>("Till");
    });
    let places: Vec<_> = net.places().map(|(_, info)| info).collect();
    assert_eq!(
        places.iter().map(|info| info.type_name).collect::<Vec<_>>(),
        ["<real>", "<whole>"]
    );
    for (at, info) in places.iter().enumerate() {
        let place = PlaceId::new(at as u32);
        assert!(info.keys.is_empty() && !info.nested && !info.subnet && !info.serializable);
        assert_eq!((info.autonomous, info.style), (None, None));
        assert_eq!((info.count, net.count(place)), (0, 0));
        assert_eq!(net.tokens(place).count(), 0);
        assert_eq!(net.place_ref::<f64>(info.name), None, "no token type fits");
        assert_eq!(net.place_ref::<i64>(info.name), None);
    }
}

#[test]
fn one_that_says_whether_its_nets_are_autonomous_is_refused() {
    let mut b = NetBuilder::new();
    let keg = b.quantitative_place::<f64>("Keg");
    b.autonomous(keg, false);
    let refused = b.build().expect_err("it holds no nets");
    assert!(matches!(refused, BuildError::NotNested { place, .. } if place == "Keg"));
}

#[test]
fn its_handle_names_its_place_and_its_net() {
    let mut b = NetBuilder::new();
    let (keg, vat) = (
        b.quantitative_place::<f64>("Keg"),
        b.quantitative_place::<f64>("Vat"),
    );
    let same: QuantityRef<f64> = keg;
    assert!(keg == same && keg != vat);
    assert_eq!(keg.net(), b.id());
    let net = b.build().expect("a net");
    assert_eq!(net.place_named("Vat"), Some(vat.id()));
    let said = format!("{keg:?}");
    assert!(
        said.starts_with("QuantityRef(") && said.contains("f64"),
        "{said}"
    );
}

#[test]
#[should_panic(expected = "seed_amount: this handle points at place #0 of net #")]
fn another_builder_s_handle_is_refused_as_it_is_used() {
    let keg = NetBuilder::new().quantitative_place::<f64>("Keg");
    NetBuilder::new().seed_amount(keg, 1.0);
}

#[test]
#[should_panic(expected = "level: this handle points at place #0 of net #")]
fn a_level_is_read_of_the_net_the_place_is_in() {
    let keg = NetBuilder::new().quantitative_place::<f64>("Keg");
    built(|b| {
        b.quantitative_place::<f64>("Keg");
    })
    .level(keg);
}
