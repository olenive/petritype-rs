//! A net with quantitative places beside its token places, its ports and its
//! groups, and a quantitative place inside a net inside it: the net runs as
//! it would without them, and each one's level is read from outside
//! (`Net::level`).

use petritype::{
    BuildError, Launch, Lent, Level, Net, NetBuilder, Outcome, PlaceId, QuantityRef, Stepping,
    SubnetRef, TakeArc,
};

struct Cellar {
    net: Net,
    keg: QuantityRef<f64>,
    spilt: QuantityRef<f64>,
}

fn cellar() -> Cellar {
    let mut b = NetBuilder::new();
    let keg = b.quantitative_place("Keg");
    b.seed_amount(keg, 1.5);
    b.capacity(keg, 2.0);
    b.minimum(keg, 0.5);
    b.port(keg);
    let orders = b.place::<String>("Orders");
    b.port(orders);
    let spilt = b.quantitative_place("Spilt");
    Cellar {
        net: b.build().expect("a cellar"),
        keg,
        spilt,
    }
}

struct Tavern {
    net: Net,
    till: QuantityRef<i64>,
    cellar: SubnetRef,
    keg: QuantityRef<f64>,
    spilt: QuantityRef<f64>,
}

fn tavern() -> Tavern {
    let mut b = NetBuilder::new();
    let (bar, money) = (b.group("Bar"), b.group("Money"));
    let orders = b.place::<String>("Orders");
    b.seed(orders, ["ale".to_owned(), "stout".to_owned()]);
    b.in_group(bar, orders);
    let till = b.quantitative_place("Till");
    b.seed_amount(till, 20);
    b.in_group(money, till);
    let served = b.place::<String>("Served");
    let Cellar { net, keg, spilt } = cellar();
    let cellar = b.subnet_place("Cellar", net);
    b.transition(
        "Serve",
        (TakeArc::new(orders).named("order"),),
        (served.named("served").passing_on("order"),),
        |order: Lent<String>| (order.pass_on(),),
    )
    .group(bar);
    Tavern {
        net: b.build().expect("a tavern"),
        till,
        cellar,
        keg,
        spilt,
    }
}

/// What a level of these figures is, those of a place with nothing out.
fn resting(amount: f64, minimum: f64, capacity: Option<f64>) -> Level<f64> {
    let level = Level::of(amount)
        .minimum(minimum)
        .available((amount - minimum).max(0.0));
    capacity
        .map_or(level, |capacity| {
            level.capacity(capacity).room(capacity - amount)
        })
        .build()
        .expect("a level a place has")
}

#[test]
fn the_places_of_both_kinds_are_the_net_s_in_the_order_declared() {
    let Tavern { net, till, .. } = tavern();
    let names: Vec<_> = net
        .places()
        .filter(|(_, info)| info.port_of.is_none())
        .map(|(_, info)| info.name)
        .collect();
    assert_eq!(names, ["Orders", "Till", "Served", "Cellar"]);
    assert_eq!(net.place_named("Till"), Some(till.id()));
    let grouped: Vec<_> = net.places().map(|(_, info)| info.group).collect();
    assert_eq!(grouped[..2], [Some("Bar"), Some("Money")]);
}

#[test]
fn the_net_runs_as_it_would_without_them() {
    let Tavern { mut net, till, .. } = tavern();
    net.record_events(true);
    while net
        .fire_with(None, Launch::WAIT)
        .expect("not refused")
        .is_some()
    {}
    let served = net.place_named("Served").expect("a place");
    assert_eq!(net.count(served), 2);
    assert_eq!(net.level(till).amount, 20);
    assert!(net.in_flight().is_empty() && net.drain_events().count() > 0);
}

#[test]
fn a_level_is_read_by_the_place_s_handle() {
    let Tavern { net, till, .. } = tavern();
    let expected = Level::of(20).available(20).build().expect("a till");
    assert_eq!(net.level(till), expected);
    let Cellar { net, keg, spilt } = cellar();
    assert_eq!(net.level(keg), resting(1.5, 0.5, Some(2.0)));
    assert_eq!(net.level(spilt), resting(0.0, 0.0, None));
}

#[test]
fn a_level_in_a_net_inside_a_net_is_read_by_its_way_there() {
    let Tavern {
        net,
        till,
        cellar,
        keg,
        spilt,
    } = tavern();
    let mut b = NetBuilder::new();
    let place = b.subnet_place("Tavern", net);
    let street = b.build().expect("a street");
    let inner = street.subnet(place.id()).expect("the tavern");
    assert_eq!(inner.level(till).amount, 20);
    let deeper = inner.subnet(cellar.id()).expect("the cellar");
    assert_eq!(deeper.level(keg).amount, 1.5);
    assert_eq!(deeper.level(spilt).amount, 0.0);

    let Tavern { net, till, .. } = tavern();
    let mut b = NetBuilder::new();
    let taverns = b.place_nested::<Net>("Taverns");
    b.seed(taverns, [net]);
    let carrier = b.build().expect("a carrier");
    let (token, _) = carrier.tokens(taverns.id()).next().expect("a tavern");
    let carried = carrier.nested(taverns.id(), token).expect("a net")[0].1;
    assert_eq!(carried.level(till).amount, 20);
}

#[test]
fn a_name_is_unique_among_the_places_of_both_kinds() {
    let others: [fn(&mut NetBuilder); 3] = [
        |b| {
            b.place::<u32>("Keg");
        },
        |b| {
            b.quantitative_place::<i64>("Keg");
        },
        |b| {
            b.subnet_place("Keg", cellar().net);
        },
    ];
    for other in others {
        let mut b = NetBuilder::new();
        b.quantitative_place::<f64>("Keg");
        other(&mut b);
        let refused = b.build().expect_err("two of one name");
        assert!(
            matches!(&refused, BuildError::DuplicatePlaceName { name } if name == "Keg"),
            "{refused}"
        );
    }
}

/// The net around sees the port as it sees a port of tokens: by its name, of
/// its subnet place, and it is asked for no token type.
#[test]
fn a_quantitative_port_is_listed_by_the_net_around_and_is_no_place_of_tokens() {
    let Tavern { net, cellar, .. } = tavern();
    let ports: Vec<_> = net
        .places()
        .filter(|(_, info)| info.port_of == Some(cellar.id()))
        .map(|(_, info)| (info.name, info.type_name))
        .collect();
    assert_eq!(ports[0], ("Keg", "<real>"));
    assert_eq!(ports[1].0, "Orders");
    assert_eq!(ports.len(), 2);
    assert_eq!(net.port_ref::<f64>(cellar.id(), "Keg"), None);

    let mut b = NetBuilder::new();
    let place = b.subnet_place("Cellar", self::cellar().net);
    b.port_of::<f64>(place, "Keg");
    let refused = b.build().expect_err("a port that holds no tokens");
    assert!(
        matches!(&refused, BuildError::PortTypeMismatch { port, expected: "<real>", .. } if port == "Keg"),
        "{refused}"
    );
}

/// A transition function that takes the net reads its level as it reads its
/// places, also where its arc names the place as one it reaches: it has no
/// way to put a token there.
#[test]
fn a_transition_function_reads_the_level_of_a_net_it_takes() {
    let Tavern { net, till, .. } = tavern();
    let mut b = NetBuilder::new();
    let taverns = b.place_nested::<Net>("Taverns");
    let seen = b.place::<i64>("Seen");
    b.stepping(taverns, Stepping::Passive);
    b.seed(taverns, [net]);
    b.transition(
        "Count",
        (TakeArc::new(taverns).reaching(["Till"]).named("tavern"),),
        (
            taverns.named("back").passing_on("tavern"),
            seen.named("seen"),
        ),
        move |tavern: Lent<Net>| {
            let amount = tavern.level(till).amount;
            (tavern.pass_on(), amount)
        },
    );
    let mut net = b.build().expect("a street");
    let fired = net.fire_with(None, Launch::WAIT).expect("not refused");
    let fired = fired.expect("Count fires");
    assert!(
        matches!(fired.outcome(), Some(Outcome::Landed { .. })),
        "{fired:?}"
    );
    let (token, _) = net.tokens(seen.id()).next().expect("what it read");
    assert_eq!(net.token::<i64>(seen.id(), token), Some(&20));
}

/// An unknown place is none of any kind.
#[test]
fn the_level_of_a_place_of_either_kind_is_read_by_its_id_for_a_drawing() {
    use petritype::AnyLevel;
    let Tavern { net, cellar, .. } = tavern();
    let of = |name: &str| net.any_level(net.place_named(name).expect("a place"));
    assert!(matches!(of("Till"), Some(AnyLevel::Whole(level)) if level.amount == 20));
    assert_eq!(of("Orders"), None);
    assert_eq!(of("Cellar"), None);
    assert_eq!(net.any_level(PlaceId::new(99)), None);
    let (port, _) = net
        .places()
        .find(|(_, info)| info.name == "Keg" && info.port_of == Some(cellar.id()))
        .expect("the port");
    let inside = net.subnet(cellar.id()).expect("the cellar");
    let keg = inside.any_level(inside.place_named("Keg").expect("the keg"));
    assert_eq!(net.any_level(port), keg, "one level, whichever net asks");
    assert!(matches!(keg, Some(AnyLevel::Real(level)) if level.amount == 1.5));
}
