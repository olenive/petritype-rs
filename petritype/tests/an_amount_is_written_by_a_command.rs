//! The commands `AddAmount`, `RemoveAmount` and `SetAmount` change a
//! quantitative place's number as `Net::add_amount`, `remove_amount` and
//! `set_amount` do: given by the program, or by a control, which writes from
//! inside its net. A command names its place by an id, so one reaches a port
//! of a subnet by the place its net has for it.

use petritype::control::{Control, Pressed, Value};
use petritype::{
    AnyAmount, Command, CommandError, Event, Net, NetBuilder, NetError, PlaceId, PressError,
    QuantityRef,
};

struct Tavern {
    net: Net,
    till: QuantityRef<i64>,
    /// A place of this net, as `keg` is, that holds no number.
    orders: PlaceId,
    cellar: PlaceId,
    /// The place this net has for the port `Keg` of its subnet `Cellar`.
    keg: PlaceId,
}

/// A tavern, encapsulated unless `exposed`, whose control `Give` gives
/// `command`.
fn tavern_that(
    exposed: bool,
    command: impl Fn(&Net) -> Option<Command> + Send + Sync + 'static,
) -> Tavern {
    let mut b = NetBuilder::new();
    let keg = b.quantitative_place("Keg");
    b.seed_amount(keg, 1.5);
    b.capacity(keg, 2.0);
    b.port(keg);
    let cellar = b.build().expect("a cellar");
    let mut b = NetBuilder::new();
    let till = b.quantitative_place("Till");
    b.seed_amount(till, 20);
    b.capacity(till, 30);
    b.minimum(till, 5);
    let orders = b.place::<String>("Orders");
    let cellar = b.subnet_place("Cellar", cellar);
    b.control(Control::button("Give", "Give", move |_, net| {
        Ok(command(net))
    }));
    if exposed {
        b.exposed();
    }
    let mut net = b.build().expect("a tavern");
    net.record_events(true);
    let (keg, _) = net
        .places()
        .find(|(_, info)| info.name == "Keg")
        .expect("the port");
    Tavern {
        net,
        till,
        orders: orders.id(),
        cellar: cellar.id(),
        keg,
    }
}

fn tavern(exposed: bool) -> Tavern {
    tavern_that(exposed, |_| None)
}

/// One write, as a command by hand.
#[derive(Clone, Copy)]
enum Write {
    Add,
    Remove,
    Set,
}
use Write::{Add, Remove, Set};

fn command(write: Write, place: PlaceId, amount: AnyAmount) -> Command {
    let net = None;
    match write {
        Add => Command::AddAmount { place, amount, net },
        Remove => Command::RemoveAmount { place, amount, net },
        Set => Command::SetAmount { place, amount, net },
    }
}

fn whole(amount: i64) -> AnyAmount {
    AnyAmount::Whole(amount)
}

fn real(amount: f64) -> AnyAmount {
    AnyAmount::Real(amount)
}

fn told(net: &mut Net) -> Vec<Event> {
    net.drain_events().collect()
}

fn core(refused: CommandError) -> NetError {
    match refused {
        CommandError::Net(refused) => refused,
        other => panic!("another refusal: {other}"),
    }
}

/// The words of each reason `refused` tells.
fn reasons(refused: &NetError) -> Vec<String> {
    let alone = |reason: &NetError| {
        let words = reason.message_naming(None, None);
        words.split("; also, ").next().expect("words").to_owned()
    };
    refused.reasons().map(alone).collect()
}

#[test]
fn a_command_does_and_tells_what_the_program_s_call_does() {
    type Make = fn(QuantityRef<i64>, i64) -> Command;
    type Call = fn(&mut Net, QuantityRef<i64>, i64) -> Result<(), NetError>;
    let writes: [(Make, Call, i64, i64); 3] = [
        (Command::add_amount, Net::add_amount, 10, 30),
        (Command::remove_amount, Net::remove_amount, 15, 5),
        (Command::set_amount, Net::set_amount, 7, 7),
    ];
    for (make, call, amount, left) in writes {
        let (mut net, mut same) = (tavern(true), tavern(true));
        assert!(
            net.net
                .apply(make(net.till, amount))
                .expect("done")
                .is_none()
        );
        call(&mut same.net, same.till, amount).expect("done");
        assert_eq!(net.net.level(net.till).amount, left);
        let events = told(&mut net.net);
        assert!(!events.is_empty());
        assert_eq!(events, told(&mut same.net));
    }
}

#[test]
fn a_port_of_a_subnet_is_written_by_the_place_the_net_has_for_it() {
    for (write, amount, left) in [
        (Add, real(0.5), 2.0),
        (Remove, whole(1), 0.5),
        (Set, whole(0), 0.0),
    ] {
        let Tavern { mut net, keg, .. } = tavern(true);
        net.apply(command(write, keg, amount)).expect("done");
        let level = net.any_level(keg).expect("a level");
        let petritype::AnyLevel::Real(now) = level else {
            panic!("a real place")
        };
        assert_eq!(now.amount, left, "a whole number serves for a real one");
        let events = told(&mut net);
        let at = |event: &Event| match event {
            Event::AmountAdded { place, level, .. } | Event::AmountRemoved { place, level, .. } => {
                (*place, *level)
            }
            other => panic!("another event: {other:?}"),
        };
        assert!(!events.is_empty());
        assert!(events.iter().all(|event| at(event) == (keg, level)));
    }
}

#[test]
fn one_refused_tells_what_the_call_tells_and_changes_nothing() {
    for (write, amount, words) in [
        (
            Add,
            whole(11),
            "place \"Till\" has a capacity of 30 and holds 20, so it has room for 10 and not for 11",
        ),
        (
            Remove,
            whole(16),
            "place \"Till\" keeps 5 and holds 20, so 15 may be removed and not 16",
        ),
        (
            Set,
            whole(31),
            "place \"Till\" has a capacity of 30, and 31 is above it",
        ),
        (
            Set,
            real(1.0),
            "place \"Till\": the amount is 1.0, a real number, not a whole number, which is an i64",
        ),
        (
            Add,
            whole(0),
            "place \"Till\": the amount is 0: an amount added or removed is above 0",
        ),
    ] {
        let given = move |till| command(write, till, amount);
        let Tavern { mut net, till, .. } = tavern(true);
        let refused = core(net.apply(given(till.id())).expect_err("refused"));
        assert_eq!(reasons(&refused), [words]);
        let mut inside = tavern_that(false, move |net| {
            Some(given(net.place_named("Till").expect("the till")))
        });
        let pressed = inside.net.press("Give", Value::None);
        let Err(PressError::Write(refused)) = pressed else {
            panic!("not refused as a write: {pressed:?}");
        };
        assert_eq!(reasons(&refused), [words]);
        for net in [&mut net, &mut inside.net] {
            assert_eq!((told(net), net.state_counter()), (Vec::new(), 0));
        }
    }
}

#[test]
fn a_whole_number_serves_for_a_real_one_only_where_an_f64_holds_it() {
    let Tavern { mut net, keg, .. } = tavern(true);
    let refused = net.apply(command(Set, keg, whole((1 << 53) + 1)));
    let refused = core(refused.expect_err("no f64 holds it"));
    assert_eq!(
        reasons(&refused),
        [
            "place \"Keg\": the amount is 9007199254740993, a whole number that no f64 holds \
          exactly: a whole number serves for a real one only where one does"
        ]
    );
    assert!(matches!(
        refused,
        NetError::UnfitAmount { amount: Some(AnyAmount::Whole(given)), .. } if given == (1 << 53) + 1
    ));
}

#[test]
fn an_encapsulated_net_refuses_the_program_s_and_not_a_control_s() {
    for (write, amount, also) in [(Add, 11, 1), (Remove, 1, 0), (Set, 7, 0)] {
        let Tavern { mut net, till, .. } = tavern(false);
        let refused = net.apply(command(write, till.id(), whole(amount)));
        let NetError::EncapsulatedNet { also: others, .. } = core(refused.expect_err("no port"))
        else {
            panic!("another refusal")
        };
        assert_eq!(others.len(), also);
    }
    for (name, amount, left) in [("Till", whole(1), 21.0), ("Keg", real(0.25), 1.75)] {
        let mut tavern = tavern_that(false, move |net| {
            let (place, _) = net.places().find(|(_, info)| info.name == name)?;
            Some(command(Add, place, amount))
        });
        let pressed = tavern.net.press("Give", Value::None).expect("from inside");
        assert_eq!(pressed, Pressed::Applied);
        let now = match name {
            "Till" => tavern.net.level(tavern.till).amount as f64,
            _ => match tavern.net.any_level(tavern.keg) {
                Some(petritype::AnyLevel::Real(level)) => level.amount,
                other => panic!("{other:?}"),
            },
        };
        assert_eq!(now, left);
    }
}

/// A control of a net inside an encapsulated one writes from inside too.
#[test]
fn a_control_of_a_net_inside_an_encapsulated_one_writes_it() {
    let Tavern {
        net: inner, till, ..
    } = tavern_that(false, |net| {
        Some(command(Set, net.place_named("Till")?, whole(9)))
    });
    let mut b = NetBuilder::new();
    let place = b.subnet_place("Tavern", inner);
    let mut net = b.build().expect("a street");
    let left = net
        .subnet_scope(place.id(), |tavern| {
            tavern.press("Give", Value::None).expect("from inside");
            tavern.level(till).amount
        })
        .expect("nothing holds it");
    assert_eq!(left, 9);
}

#[test]
fn a_control_reads_the_level_to_choose_its_command() {
    let mut tavern = tavern_that(false, |net| {
        let till = net.place_named("Till").expect("the till");
        let Some(petritype::AnyLevel::Whole(level)) = net.any_level(till) else {
            panic!("a whole place")
        };
        let room = level.room.filter(|room| *room > 0)?;
        Some(command(Add, till, whole(room)))
    });
    let pressed = tavern.net.press("Give", Value::None).expect("room");
    assert_eq!(pressed, Pressed::Applied);
    assert_eq!(tavern.net.level(tavern.till).amount, 30);
    let pressed = tavern.net.press("Give", Value::None).expect("asked");
    assert!(matches!(pressed, Pressed::Nothing(_)));
}

#[test]
fn one_that_names_no_quantitative_place_is_told_that_alone() {
    let names = ["an AddAmount at", "a RemoveAmount at", "a SetAmount at"];
    for (write, name) in [Add, Remove, Set].into_iter().zip(names) {
        // Encapsulated, and the amount fits nowhere: neither is told.
        let Tavern {
            mut net,
            orders,
            cellar,
            till,
            ..
        } = tavern(false);
        let (id, sub) = (format!("({orders:?})"), format!("({cellar:?})"));
        for (place, words) in [
            (
                orders,
                format!(
                    "{name} place \"Orders\" {id} is refused: place \"Orders\" holds tokens and \
                     is no quantitative place"
                ),
            ),
            (
                cellar,
                format!(
                    "{name} place \"Cellar\" {sub} is refused: place \"Cellar\" is a subnet place, \
                     which holds no number of its own; name one of its ports"
                ),
            ),
        ] {
            let refused = net.apply(command(write, place, real(f64::NAN)));
            let refused = core(refused.expect_err("no number there"));
            assert_eq!(refused.to_string(), words);
            assert_eq!(
                refused.message_naming(None, None),
                words.replace(&format!(" ({place:?})"), "")
            );
        }
        let nowhere = PlaceId::new(99);
        let foreign = tavern(true);
        let made = match write {
            Add => Command::add_amount(foreign.till, 1),
            Remove => Command::remove_amount(foreign.till, 1),
            Set => Command::set_amount(foreign.till, 1),
        };
        for (command, named) in [
            (command(write, nowhere, whole(1)), nowhere),
            (made, till.id()),
        ] {
            let refused = core(net.apply(command).expect_err("no such place"));
            assert!(matches!(refused, NetError::NoSuchPlace { place } if place == named));
        }
    }
}

#[test]
fn it_prints_its_place_and_its_amount() {
    let Tavern { till, .. } = tavern(true);
    let made = format!("{:?}", Command::add_amount(till, 3));
    assert!(
        made.starts_with("AddAmount { place: PlaceId(0), amount: Whole(3), net: Some("),
        "{made}"
    );
}

#[cfg(feature = "serde")]
mod as_json {
    use petritype::JsonCommand;
    use petritype::serde_json::{self, json};

    use super::*;

    fn read(form: serde_json::Value) -> JsonCommand {
        serde_json::from_value(form).expect("a command")
    }

    #[test]
    fn it_goes_out_and_comes_back() {
        let Tavern { mut net, till, .. } = tavern(true);
        for (made, form) in [
            (
                Command::add_amount(till, 3),
                json!({"command": "add_amount", "place": "Till", "amount": 3}),
            ),
            (
                Command::remove_amount(till, 3),
                json!({"command": "remove_amount", "place": "Till", "amount": 3}),
            ),
            (
                Command::set_amount(till, 9),
                json!({"command": "set_amount", "place": "Till", "amount": 9}),
            ),
        ] {
            let written = made.to_json(&net).expect("a form");
            assert_eq!(serde_json::to_value(&written).expect("JSON"), form);
            let back = Command::from_json(&net, read(form)).expect("a command");
            assert_eq!(format!("{back:?}"), format!("{made:?}"));
            net.apply_json(written).expect("done");
        }
        assert_eq!(net.level(till).amount, 9);
    }

    fn vat() -> (Net, QuantityRef<f64>) {
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place("Vat");
        b.port(vat);
        (b.build().expect("a vat"), vat)
    }

    #[test]
    fn a_whole_number_serves_for_a_real_place_both_ways() {
        let (mut net, vat) = vat();
        net.apply_json(read(
            json!({"command": "set_amount", "place": "Vat", "amount": 2}),
        ))
        .expect("2.0");
        assert_eq!(net.level(vat).amount, 2.0);
        let written = command(Set, vat.id(), whole(2))
            .to_json(&net)
            .expect("a form");
        assert_eq!(
            serde_json::to_string(&written).expect("JSON"),
            r#"{"command":"set_amount","place":"Vat","amount":2.0}"#
        );
    }

    #[test]
    fn what_is_no_number_of_the_place_tells_the_other_reasons_as_it_is_applied() {
        for (amount, words) in [
            (
                json!(2.0),
                "is 2.0, a real number, not a whole number, which is an i64",
            ),
            (json!(true), "is a boolean, not a whole number"),
            (json!("2"), "is a string, not a whole number"),
            (json!(null), "is null, not a whole number"),
            (json!([2]), "is an array, not a whole number"),
            (json!({"amount": 2}), "is an object, not a whole number"),
            (
                json!(1_u64 << 63),
                "is 9223372036854775808, past the range of a whole number, 64 bits signed",
            ),
        ] {
            let given = read(json!({"command": "add_amount", "place": "Till", "amount": amount}));
            let mut tavern = tavern(false);
            let words = format!("place \"Till\": the amount {words}");
            let read = Command::from_json(&tavern.net, given.clone());
            assert_eq!(reasons(&core(read.expect_err("no amount"))), [&*words]);
            let refused = core(tavern.net.apply_json(given).expect_err("no amount"));
            assert!(
                matches!(&refused, NetError::UnfitAmount { also, .. }
                    if matches!(also[..], [NetError::EncapsulatedNet { .. }])),
                "{refused}"
            );
            assert_eq!(reasons(&refused)[0], words);
        }
        let (mut net, _) = vat();
        let given = json!({"command": "add_amount", "place": "Vat", "amount": u64::MAX});
        let refused = core(net.apply_json(read(given)).expect_err("no f64 holds it"));
        assert_eq!(
            reasons(&refused),
            [
                "place \"Vat\": the amount is 18446744073709551615, a whole number that no f64 holds \
              exactly: a whole number serves for a real one only where one does"
            ]
        );
    }

    #[test]
    fn one_of_no_quantitative_place_is_neither_read_nor_written() {
        let Tavern {
            mut net,
            orders,
            keg,
            ..
        } = tavern(true);
        let at =
            |place: &str| read(json!({"command": "set_amount", "place": place, "amount": "x"}));
        let refused = net.apply_json(at("Vat")).expect_err("no such place");
        assert!(matches!(refused, CommandError::NoSuchPlaceName { name } if name == "Vat"));
        let refused = core(net.apply_json(at("Orders")).expect_err("of tokens"));
        assert!(matches!(refused, NetError::NotQuantitative { place, .. } if place == orders));
        let refused = core(
            command(Set, orders, whole(1))
                .to_json(&net)
                .expect_err("of tokens"),
        );
        assert!(matches!(refused, NetError::NotQuantitative { place, .. } if place == orders));
        let refused = command(Set, keg, whole(1))
            .to_json(&net)
            .expect_err("a port");
        assert!(matches!(refused, CommandError::PortNotNamed { place, .. } if place == keg));
        let (net, vat) = vat();
        let refused = Command::set_amount(vat, f64::INFINITY).to_json(&net);
        assert_eq!(
            reasons(&core(refused.expect_err("JSON has no such number"))),
            ["place \"Vat\": the amount is inf: a real number is finite"]
        );
    }
}
