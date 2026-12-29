//! What a net has at quantitative places, in the wire's shapes (PROTOCOL.md
//! §5.1): its places' kinds and limits and its arcs' amounts.

use std::collections::HashMap;

use petritype::{
    AmountArcDoes, AmountArcInfo, AnyLevel, BindingBound, FiringId, Net, NotEnabledReason, PlaceId,
    TransitionId,
};

use crate::protocol::{self, Amount, ArcAmount, PlaceQuantity, QuantityKind};
use crate::translate::Names;

/// What the place at `place` declares, where it is a quantitative one of `net`
/// or a port of one of its subnets (§5.1): the kind of its number, its capacity,
/// its minimum where that is not 0, and a real one's two tolerances.
pub(crate) fn declared(net: &Net, place: PlaceId) -> Option<PlaceQuantity> {
    Some(match net.any_level(place)? {
        AnyLevel::Whole(level) => PlaceQuantity {
            kind: QuantityKind::Whole,
            capacity: level.capacity.map(Amount::Whole),
            minimum: (level.minimum != 0).then_some(Amount::Whole(level.minimum)),
            absolute_tolerance: None,
            relative_tolerance: None,
        },
        AnyLevel::Real(level) => PlaceQuantity {
            kind: QuantityKind::Real,
            capacity: level.capacity.map(Amount::Real),
            minimum: (level.minimum != 0.0).then_some(Amount::Real(level.minimum)),
            absolute_tolerance: level.absolute_tolerance.map(Amount::Real),
            relative_tolerance: level.relative_tolerance.map(Amount::Real),
        },
    })
}

/// `of_tokens`, a net's arcs of tokens, with those of `net` on quantitative
/// places among them (§5.1): transition by transition, its input arcs and then
/// its output arcs, those of tokens before those of amounts, each as declared.
pub(crate) fn with_arcs(
    net: &Net,
    names: &Names,
    of_tokens: Vec<protocol::TopologyArc>,
) -> Vec<protocol::TopologyArc> {
    let mut of_amounts = arcs(net, names).peekable();
    if of_amounts.peek().is_none() {
        return of_tokens;
    }
    let transitions = net.transitions().map(|(_, info)| info.name);
    let order: HashMap<&str, usize> = transitions.zip(0..).collect();
    let mut all: Vec<protocol::TopologyArc> = of_tokens.into_iter().chain(of_amounts).collect();
    all.sort_by_key(|arc| {
        let transition = order.get(arc.transition.as_str()).copied();
        (transition, arc.direction == protocol::Direction::Out)
    });
    all
}

/// The arcs of `net` on quantitative places, transition by transition, each one's
/// in the order declared.
fn arcs<'a>(net: &'a Net, names: &'a Names) -> impl Iterator<Item = protocol::TopologyArc> + 'a {
    net.amount_arcs().map(|arc| {
        let does = match arc.does {
            AmountArcDoes::Take => Some(protocol::Does::Take),
            AmountArcDoes::Read | AmountArcDoes::Survey => Some(protocol::Does::Read),
            AmountArcDoes::Inhibit => Some(protocol::Does::Inhibit),
            AmountArcDoes::Put => None,
        };
        let (place, port) = names.split(arc.place);
        protocol::TopologyArc {
            name: arc.name.clone(),
            place,
            port,
            transition: names.transition(arc.transition),
            direction: match does {
                Some(_) => protocol::Direction::In,
                None => protocol::Direction::Out,
            },
            does,
            list_of: None,
            count: None,
            at_least: None,
            at_most: None,
            passes_on: None,
            filter: None,
            reaches: Vec::new(),
            cancels_reserved: None,
            chosen_by: None,
            recheck_limits_when_landing: arc.recheck_limits_when_landing.then_some(true),
            amount: Some(amount_of(arc)),
        }
    })
}

/// What `arc` carries: its number, the name of an amount its transition's binding
/// function gives, `"all"` for a survey, or the limits within which its
/// transition function gives one.
fn amount_of(arc: AmountArcInfo) -> ArcAmount {
    match (arc.does, arc.named, arc.amount) {
        (AmountArcDoes::Survey, _, at_least) => ArcAmount::All { at_least },
        (_, Some(name), _) => ArcAmount::Named {
            name,
            at_least: arc.at_least.filter(|_| arc.declares_a_least),
            at_most: arc.at_most,
        },
        (_, None, Some(amount)) => ArcAmount::Fixed(amount),
        (_, None, None) => ArcAmount::Left {
            at_least: arc
                .at_least
                .unwrap_or(BindingBound::Number(Amount::Whole(0))),
            at_most: arc.at_most,
        },
    }
}

/// What the firing `by` of `transition` of `net`, reserved, in flight or between tries,
/// moves and reads, as its entry in a state lists it (§5.2).
pub(crate) fn under_way(
    net: &Net,
    names: &Names,
    transition: TransitionId,
    by: FiringId,
) -> Vec<protocol::FiringAmount> {
    without_levels(moved(names, &net.amounts_under_way(transition, by)))
}

/// `amounts`, what a firing moves and reads, each with what its place holds, as a
/// line tells them (§7.1).
pub(crate) fn moved(
    names: &Names,
    amounts: &[petritype::FiringAmount],
) -> Vec<protocol::FiringAmount> {
    let of = |each: &petritype::FiringAmount| {
        let (place, port) = names.split(each.place);
        protocol::FiringAmount {
            arc: each.arc.clone(),
            place,
            port,
            does: match each.does {
                petritype::AmountDoes::Take => protocol::AmountDoes::Take,
                petritype::AmountDoes::Read => protocol::AmountDoes::Read,
                petritype::AmountDoes::Put => protocol::AmountDoes::Put,
            },
            amount: each.amount,
            level: Some(protocol::Level::of(each.level)),
        }
    };
    amounts.iter().map(of).collect()
}

/// `amounts` without what their places hold, which a state's marking says and a log
/// entry leaves out (§5.2, §8).
pub(crate) fn without_levels(
    mut amounts: Vec<protocol::FiringAmount>,
) -> Vec<protocol::FiringAmount> {
    for each in &mut amounts {
        each.level = None;
    }
    amounts
}

/// `reason` where it is a limit met by an amount, with its numbers (§5.2); `None` for
/// any other.
pub(crate) fn held_back(names: &Names, reason: &NotEnabledReason) -> Option<protocol::HeldBack> {
    use NotEnabledReason as Why;
    use protocol::Limit;
    let (limit, also) = match reason {
        Why::AmountKeepsMinimum { also, .. } => (Limit::Minimum, also.as_slice()),
        Why::NoRoomForAmount { .. } => (Limit::Room, &[][..]),
        Why::AmountAtMost { .. } => (Limit::AtMost, &[][..]),
        Why::AmountRead { .. } => (Limit::Read, &[][..]),
        Why::AmountOwnRead { .. } => (Limit::OwnRead, &[][..]),
        _ => return None,
    };
    let (Why::AmountKeepsMinimum {
        arc,
        place,
        asked,
        had,
        ..
    }
    | Why::NoRoomForAmount {
        arc,
        place,
        asked,
        had,
        ..
    }
    | Why::AmountAtMost {
        arc,
        place,
        asked,
        had,
        ..
    }
    | Why::AmountRead {
        arc,
        place,
        asked,
        had,
        ..
    }
    | Why::AmountOwnRead {
        arc,
        place,
        asked,
        had,
        ..
    }) = reason
    else {
        return None;
    };
    let (place, port) = names.split(*place);
    Some(protocol::HeldBack {
        limit,
        arc: arc.clone(),
        place,
        port,
        nested_id: None,
        asked: Some(*asked),
        had: Some(*had),
        also: also
            .iter()
            .filter_map(|why| held_back(names, why))
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    //! The topology of a net with quantitative places, as it is sent, and as a
    //! reader takes it back or refuses it.

    use petritype::{
        AmountArc, BindingFunction, Lent, Net, NetBuilder, Parameter, QuantityRef, TakeArc,
    };
    use serde_json::{Value, json};

    use crate::protocol::{self, Topology};
    use crate::translate::{self, Names};

    /// The topology of `net` as its line is read: its text, decoded.
    fn sent(net: &Net) -> Value {
        let topology = net.topology();
        let told = translate::topology(net, &topology, &Names::new(&topology));
        serde_json::from_str(&serde_json::to_string(&told).unwrap()).unwrap()
    }

    fn named<'a>(told: &'a Value, what: &str, name: &str) -> &'a Value {
        let mut found = told[what].as_array().unwrap().iter();
        let found = found.find(|each| each["name"] == name);
        found.unwrap_or_else(|| panic!("no {name} among {told}"))
    }

    /// What the arc `name` carries beside its name, its transition and its
    /// direction.
    fn arc(told: &Value, name: &str) -> Value {
        let mut found = named(told, "arcs", name).clone();
        for key in ["name", "transition", "direction"] {
            found.as_object_mut().unwrap().remove(key);
        }
        found
    }

    // ----- a place --------------------------------------------------------------

    fn place(declare: impl FnOnce(&mut NetBuilder)) -> Value {
        let mut b = NetBuilder::new();
        declare(&mut b);
        named(&sent(&b.build().unwrap()), "places", "Water").clone()
    }

    #[test]
    fn a_quantitative_place_tells_its_kind_and_what_it_declares() {
        let plain = place(|b| {
            b.quantitative_place::<f64>("Water");
        });
        assert_eq!(
            plain,
            json!({"name": "Water", "quantity": "real", "absolute_tolerance": 0.0,
                   "relative_tolerance": 1e-9}),
            "both of every real place, declared or not"
        );
        let whole = place(|b| {
            b.quantitative_place::<i64>("Water");
        });
        assert_eq!(whole, json!({"name": "Water", "quantity": "whole"}));
        let limited = place(|b| {
            let water = b.quantitative_place::<f64>("Water");
            b.capacity(water, 2.0);
            b.minimum(water, 0.5);
            b.absolute_tolerance(water, 0.01);
            b.relative_tolerance(water, 1e-6);
        });
        assert_eq!(
            limited,
            json!({"name": "Water", "quantity": "real", "capacity": 2.0, "minimum": 0.5,
                   "absolute_tolerance": 0.01, "relative_tolerance": 1e-6})
        );
        let below = place(|b| {
            let tanks = b.group("Tanks");
            let water = b.quantitative_place::<i64>("Water");
            b.capacity(water, 0);
            b.minimum(water, -30);
            b.port(water);
            b.in_group(tanks, water);
        });
        assert_eq!(
            below,
            json!({"name": "Water", "quantity": "whole", "port": true, "capacity": 0,
                   "minimum": -30, "group": "Tanks"})
        );
    }

    /// Either limit may be below 0, and a reader takes such a place back.
    #[test]
    fn a_real_minimum_below_0_is_told_and_read_back() {
        let sea = |b: &mut NetBuilder| {
            let water = b.quantitative_place::<f64>("Water");
            b.minimum(water, -1.5);
            b.capacity(water, -0.5);
            b.seed_amount(water, -1.0);
            b.port(water);
            let seas = b.group("Seas");
            b.in_group(seas, water);
        };
        let told = place(sea);
        assert_eq!(
            told,
            json!({"name": "Water", "quantity": "real", "port": true, "capacity": -0.5,
                   "minimum": -1.5, "absolute_tolerance": 0.0, "relative_tolerance": 1e-9,
                   "group": "Seas"})
        );
        let back: protocol::Place = serde_json::from_value(told.clone()).unwrap();
        assert_eq!(serde_json::to_value(&back).unwrap(), told);
    }

    /// `Pour` takes 1 of the port `Keg` of the subnet `Cellar`.
    fn tavern() -> Net {
        let mut b = NetBuilder::new();
        let keg = b.quantitative_place::<f64>("Keg");
        b.seed_amount(keg, 1.0);
        b.capacity(keg, 2.0);
        b.port(keg);
        let inside = b.build().unwrap();
        let mut b = NetBuilder::new();
        let cellar = b.subnet_place("Cellar", inside);
        let keg: QuantityRef<f64> = b.quantitative_port_of(cellar, "Keg");
        let glass = b.quantitative_place::<f64>("Glass");
        b.transition_no_function("Pour")
            .amount_arc(keg.take(1.0).named("beer"))
            .amount_arc(glass.put(1.0).named("glass"));
        b.build().unwrap()
    }

    #[test]
    fn a_port_that_holds_an_amount_is_listed_in_its_subnet_place() {
        let told = sent(&tavern());
        assert_eq!(
            named(&told, "places", "Cellar")["ports"],
            json!([{"name": "Keg", "quantity": "real", "capacity": 2.0,
                    "absolute_tolerance": 0.0, "relative_tolerance": 1e-9}])
        );
        assert_eq!(told["places"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn an_arc_on_a_port_names_the_subnet_place_and_the_port() {
        assert_eq!(
            arc(&sent(&tavern()), "beer"),
            json!({"place": "Cellar", "port": "Keg", "does": "take", "amount": 1.0})
        );
    }

    // ----- an arc ---------------------------------------------------------------

    /// Every kind of arc of an amount, at places of reals and of whole numbers.
    fn mill() -> Net {
        let mut b = NetBuilder::new();
        b.param("load", 2.0_f64);
        b.param("few", 0.5_f64);
        b.tries(4);
        b.switched_off_when_failed(true);
        let orders = b.place::<String>("Orders");
        let water = b.quantitative_place::<f64>("Water");
        b.seed_amount(water, 8.0);
        b.capacity(water, 10.0);
        let flour = b.quantitative_place::<f64>("Flour");
        b.capacity(flour, 4.0);
        let till = b.quantitative_place::<i64>("Till");
        b.seed_amount(till, 20);
        let bran = b.quantitative_place::<f64>("Bran");
        b.transition(
            "Grind",
            (TakeArc::new(orders).named("order"),),
            (
                flour
                    .put_by_function()
                    .at_most(Parameter::named("load"))
                    .named("flour"),
                bran.put_by_function().at_most_any().named("chaff"),
            ),
            |_: Lent<String>| (0.5, 0.0),
        )
        .amount_arc(water.take(1.0).named("water"))
        .amount_arc(water.read(0.5).named("gauge"))
        .amount_arc(flour.inhibit_from(3.0).named("full"))
        .amount_arc(till.survey().at_least(-2).named("till"))
        .amount_arc(till.take(2).named("fee"))
        .amount_arc(till.inhibit_from(1).named("rich"))
        .amount_arc(bran.survey().named("bran"))
        .inline();
        b.transition_no_function("Rinse")
            .amount_arc(
                water
                    .take_named("extent")
                    .at_least(Parameter::named("few"))
                    .at_most(2.0)
                    .named("in"),
            )
            .amount_arc(bran.put_named("extent").named("out"))
            .binding_function(BindingFunction::as_much_as_fits("extent"));
        b.build().unwrap()
    }

    #[test]
    fn an_arc_of_an_amount_tells_what_it_declares() {
        let told = sent(&mill());
        for (name, carries) in [
            (
                "water",
                json!({"place": "Water", "does": "take", "amount": 1.0}),
            ),
            ("fee", json!({"place": "Till", "does": "take", "amount": 2})),
            (
                "gauge",
                json!({"place": "Water", "does": "read", "amount": 0.5}),
            ),
            (
                "till",
                json!({"place": "Till", "does": "read", "amount": "all", "at_least": -2}),
            ),
            (
                "bran",
                json!({"place": "Bran", "does": "read", "amount": "all"}),
            ),
            (
                "full",
                json!({"place": "Flour", "does": "inhibit", "amount": 3.0}),
            ),
            (
                "rich",
                json!({"place": "Till", "does": "inhibit", "amount": 1}),
            ),
            (
                "in",
                json!({"place": "Water", "does": "take", "amount": "extent",
                       "at_least": {"parameter": "few"}, "at_most": 2.0}),
            ),
            ("out", json!({"place": "Bran", "amount": "extent"})),
            (
                "flour",
                json!({"place": "Flour", "at_least": 0.0, "at_most": {"parameter": "load"}}),
            ),
            (
                "chaff",
                json!({"place": "Bran", "at_least": 0.0, "at_most": "any"}),
            ),
        ] {
            assert_eq!(arc(&told, name), carries, "{name}");
        }
    }

    /// One whose limits are checked again as a firing lands says so, and is read
    /// back as it was written; every other arc leaves that out.
    #[test]
    fn an_arc_tells_that_its_limits_are_checked_again() {
        let mut b = NetBuilder::new();
        b.param("load", 2.0_f64);
        let flour = b.quantitative_place::<f64>("Flour");
        let load = || Parameter::named("load");
        let again = flour.put_by_function().at_most(load());
        let again = again.recheck_limits_when_landing().named("again");
        b.transition("Grind", (), (again,), || (0.5,));
        let told = sent(&b.build().unwrap());
        assert_eq!(
            arc(&told, "again"),
            json!({"place": "Flour", "at_least": 0.0, "at_most": {"parameter": "load"},
                   "recheck_limits_when_landing": true})
        );
        assert_eq!(serde_json::to_value(read(&told).unwrap()).unwrap(), told);
    }

    /// A reader takes it from no arc that declares none.
    #[test]
    fn a_reader_refuses_limits_checked_again_on_any_other_arc() {
        let only = "carries `recheck_limits_when_landing`, which only an output arc that leaves \
                    its amount to the transition function carries, which the protocol refuses there";
        let neither = "carries `recheck_limits_when_landing`, and neither its `at_least` nor its \
                       `at_most` is a net parameter, which the protocol refuses there";
        let untrue = "carries `recheck_limits_when_landing: false`, which the protocol writes only \
                      as true, which the protocol refuses there";
        for name in ["order", "water", "gauge", "full", "till", "in", "out"] {
            let again = json!({"recheck_limits_when_landing": true});
            refused("arcs", name, again, only);
        }
        let of_a_count = json!({"recheck_limits_when_landing": true, "at_least": null,
                                "at_most": null, "count": 1});
        refused("arcs", "flour", of_a_count, only);
        let again = json!({"recheck_limits_when_landing": true});
        refused("arcs", "chaff", again, neither);
        for name in ["flour", "water"] {
            let never = json!({"recheck_limits_when_landing": false});
            refused("arcs", name, never, untrue);
        }
        let null = json!({"recheck_limits_when_landing": null});
        assert!(read(&changed("arcs", "water", null)).is_ok());
    }

    /// It is told beside what else is wrong with the arc.
    #[test]
    fn limits_checked_again_are_refused_beside_the_arc_s_other_faults() {
        let fields = json!({"recheck_limits_when_landing": true, "amount": 0.0, "list_of": 1});
        let told = changed("arcs", "water", fields);
        let said = read(&told).expect_err("refused");
        let reasons = [
            "an `amount` of 0.0",
            "`list_of`",
            "which only an output arc",
        ];
        let told = reasons.map(|reason| said.find(reason).unwrap_or_else(|| panic!("{said}")));
        assert!(told.is_sorted(), "{said}");

        let fields = json!({"recheck_limits_when_landing": true, "does": null});
        let said = read(&changed("arcs", "order", fields)).expect_err("refused");
        for reason in ["which only an output arc", "missing field `does`"] {
            assert!(said.contains(reason), "{said}");
        }
    }

    /// Transition by transition, inputs then outputs (§5.1).
    #[test]
    fn the_arcs_stand_transition_by_transition_inputs_first() {
        let told = sent(&mill());
        let arcs = told["arcs"].as_array().unwrap().iter();
        let ends: Vec<_> = arcs
            .map(|arc| {
                (
                    arc["transition"].as_str().unwrap(),
                    arc["direction"].as_str().unwrap(),
                )
            })
            .collect();
        let mut kept = ends.clone();
        kept.dedup();
        assert_eq!(
            kept,
            [
                ("Grind", "in"),
                ("Grind", "out"),
                ("Rinse", "in"),
                ("Rinse", "out")
            ]
        );
        assert_eq!(ends.len(), 12);
    }

    // ----- a transition ---------------------------------------------------------

    /// Whatever its net sets of tries and of a failure (§5.1).
    #[test]
    fn a_transition_with_no_transition_function_says_that_none_runs() {
        let told = sent(&mill());
        let rinse = named(&told, "transitions", "Rinse");
        assert_eq!(rinse["runs"], "none");
        let nothing = [rinse.get("detail"), rinse.get("real_time_limit")];
        assert_eq!(
            nothing,
            [None, None],
            "there is no function to describe, nor to time"
        );
        assert_eq!(rinse["tries"], 1);
        assert_eq!(rinse["switched_off_when_failed"], false);
        assert_eq!(rinse["per_thread"], 1);
        assert_eq!(rinse.get("wait_between_tries"), None);
        let grind = named(&told, "transitions", "Grind");
        assert_eq!(
            (&grind["runs"], &grind["tries"]),
            (&json!("inline"), &json!(4))
        );
    }

    #[test]
    fn a_binding_function_that_gives_an_amount_names_the_amount() {
        let told = sent(&mill());
        assert_eq!(
            named(&told, "transitions", "Rinse")["binding_function"],
            json!({"function": "as_much_as_fits", "amount": "extent"})
        );
    }

    #[test]
    fn a_designer_s_binding_function_of_amounts_is_its_name_alone() {
        let mut b = NetBuilder::new();
        let water = b.quantitative_place::<f64>("Water");
        let share =
            BindingFunction::function("share", ("water",), ("extent",), |_: &AmountArc<f64>| {
                Some((1.0,))
            });
        b.transition_no_function("Drain")
            .amount_arc(water.take_named("extent").named("water"))
            .binding_function(share);
        let told = sent(&b.build().unwrap());
        assert_eq!(
            named(&told, "transitions", "Drain")["binding_function"],
            json!({"function": "share"})
        );
    }

    #[test]
    fn a_batch_transition_tells_the_amounts_of_one_time() {
        let mut b = NetBuilder::new();
        let syrup = b.quantitative_place::<i64>("Syrup");
        b.seed_amount(syrup, 20);
        let crates = b.quantitative_place::<i64>("Crates");
        b.transition_no_function("Bottle")
            .amount_arc(syrup.take(3).named("syrup"))
            .amount_arc(crates.put(2).named("crate"))
            .batch()
            .batch_at_most(5);
        let told = sent(&b.build().unwrap());
        assert_eq!(
            (
                &arc(&told, "syrup")["amount"],
                &arc(&told, "crate")["amount"]
            ),
            (&json!(3), &json!(2))
        );
        let bottle = named(&told, "transitions", "Bottle");
        assert_eq!(
            (&bottle["batch_at_least"], &bottle["batch_at_most"]),
            (&json!(1), &json!(5))
        );
    }

    // ----- a reader -------------------------------------------------------------

    fn read(told: &Value) -> Result<Topology, String> {
        serde_json::from_value(told.clone()).map_err(|refused| refused.to_string())
    }

    #[test]
    fn a_reader_takes_the_topology_back_as_it_was_sent() {
        for net in [mill(), tavern()] {
            let told = sent(&net);
            let back = read(&told).unwrap();
            assert_eq!(serde_json::to_value(&back).unwrap(), told);
        }
    }

    /// Every real that is a whole number spelt without a fraction, as JavaScript
    /// writes it.
    fn respelt(value: &Value) -> Value {
        match value {
            Value::Array(items) => items.iter().map(respelt).collect(),
            Value::Object(fields) => {
                let fields = fields.iter();
                Value::Object(
                    fields
                        .map(|(name, each)| (name.clone(), respelt(each)))
                        .collect(),
                )
            }
            Value::Number(number) => match number.as_f64() {
                Some(real) if number.is_f64() && real.fract() == 0.0 => json!(real as i64),
                _ => value.clone(),
            },
            _ => value.clone(),
        }
    }

    #[test]
    fn a_reader_takes_a_real_however_it_is_spelt() {
        let told = sent(&mill());
        let back = serde_json::to_value(read(&respelt(&told)).unwrap()).unwrap();
        assert_eq!(
            (&back["places"], &back["arcs"]),
            (&told["places"], &told["arcs"])
        );
    }

    /// JavaScript writes the real 1.2345678901234568e+20 in digits that no real
    /// holds exactly.
    #[test]
    fn a_real_is_read_as_the_number_nearest_to_its_text() {
        for text in [
            "123456789012345680000",
            "9007199254740993",
            "18446744073709551615",
            "1.2345678901234568e+20",
            "1e-7",
            "-0",
        ] {
            let place = format!(
                r#"{{"name": "Sea", "quantity": "real", "minimum": {text}, "absolute_tolerance": 0,
                    "relative_tolerance": 1e-9}}"#
            );
            let place = petritype::json_from_text(&place).unwrap();
            let place: protocol::Place = serde_json::from_value(place).unwrap();
            let Some(protocol::Amount::Real(read)) = place.quantity.unwrap().minimum else {
                panic!("a real number")
            };
            assert_eq!(read, text.parse::<f64>().unwrap(), "{text}");
        }
    }

    /// The topology of the mill with one part changed, a `null` taken away.
    fn changed(what: &str, name: &str, fields: Value) -> Value {
        let mut told = sent(&mill());
        let part = told[what].as_array_mut().unwrap().iter_mut();
        let part = part.filter(|each| each["name"] == name).last().unwrap();
        let part = part.as_object_mut().unwrap();
        for (field, value) in fields.as_object().unwrap() {
            part.remove(field);
            if !value.is_null() {
                part.insert(field.clone(), value.clone());
            }
        }
        told
    }

    #[track_caller]
    fn refused(what: &str, name: &str, fields: Value, why: &str) {
        let told = changed(what, name, fields.clone());
        let said = match read(&told) {
            Err(said) => said,
            Ok(_) => panic!("{name} with {fields} is read"),
        };
        assert!(said.contains(why), "{name} with {fields}: {said}");
        assert!(said.contains(&format!("{name:?}")), "names it: {said}");
    }

    #[test]
    fn a_reader_refuses_a_place_that_no_net_declares() {
        for (name, fields, why) in [
            (
                "Water",
                json!({"quantity": "litres"}),
                "\"whole\" or \"real\", not \"litres\"",
            ),
            (
                "Water",
                json!({"minimum": 11.0}),
                "the minimum 11.0 is above the capacity 10.0",
            ),
            (
                "Till",
                json!({"capacity": 2.5}),
                "the capacity is 2.5, a real number, not a whole number",
            ),
            (
                "Till",
                json!({"absolute_tolerance": 1}),
                "an absolute tolerance is declared, and whole numbers are compared exactly: only a \
                 real place may declare one",
            ),
            (
                "Till",
                json!({"relative_tolerance": 0.5}),
                "a relative tolerance is declared, and whole numbers",
            ),
            (
                "Water",
                json!({"absolute_tolerance": -1}),
                "the absolute tolerance is -1.0: it is 0 or more",
            ),
            (
                "Water",
                json!({"relative_tolerance": 0}),
                "the relative tolerance is 0.0: it is no less than 1e-09",
            ),
            (
                "Water",
                json!({"absolute_tolerance": 5.0}),
                "one number could be the same amount as both",
            ),
            (
                "Water",
                json!({"relative_tolerance": null}),
                "a real place carries its `relative_tolerance`",
            ),
            (
                "Water",
                json!({"absolute_tolerance": null, "relative_tolerance": null}),
                "a real place carries its `absolute_tolerance` and its `relative_tolerance`",
            ),
            (
                "Water",
                json!({"capacity": "ten"}),
                "the capacity is a number, not \"ten\"",
            ),
            (
                "Water",
                json!({"type_name": "f64"}),
                "carries no `type_name`",
            ),
            (
                "Water",
                json!({"serializable": true, "keys": []}),
                "no `serializable` and no `keys`",
            ),
        ] {
            refused("places", name, fields, why);
        }
    }

    #[test]
    fn a_reader_refuses_an_arc_that_no_net_declares() {
        let goes = "which goes with tokens";
        for (name, fields, why) in [
            ("water", json!({"list_of": 1}), "`list_of`"),
            ("water", json!({"count": 1}), "`count`"),
            ("water", json!({"passes_on": "order"}), "`passes_on`"),
            (
                "water",
                json!({"filter": {"function": "absent", "key": "k"}}),
                "`filter`",
            ),
            ("water", json!({"reaches": [{"place": "Keg"}]}), "`reaches`"),
            (
                "water",
                json!({"cancels_reserved": true}),
                "`cancels_reserved`",
            ),
            (
                "water",
                json!({"chosen_by": "binding_function"}),
                "`chosen_by`",
            ),
            ("out", json!({"count": 1}), "`count`"),
            ("flour", json!({"passes_on": "order"}), "`passes_on`"),
            (
                "chaff",
                json!({"at_least": null, "at_most": null, "count": 1}),
                "`count`",
            ),
        ] {
            refused("arcs", name, fields.clone(), why);
            refused("arcs", name, fields, goes);
        }
        for (name, fields, why) in [
            ("water", json!({"amount": null}), "no `amount`"),
            ("order", json!({"amount": 1}), "holds tokens"),
            (
                "fee",
                json!({"amount": 0.5}),
                "the amount is 0.5, a real number, not a whole number",
            ),
            ("water", json!({"amount": 0}), "an `amount` of 0"),
            (
                "water",
                json!({"amount": true}),
                "carries an amount that is no number: true, which the protocol refuses there",
            ),
            (
                "water",
                json!({"amount": "all"}),
                "an `amount` of \"all\" on an arc that takes",
            ),
            (
                "full",
                json!({"amount": "all"}),
                "an `amount` of \"all\" on an arc that inhibits",
            ),
            (
                "gauge",
                json!({"amount": "extent"}),
                "an `amount` of \"extent\" on an arc that reads",
            ),
            ("out", json!({"amount": "all"}), "an `amount` of \"all\""),
            ("in", json!({"amount": ""}), "an `amount` of \"\""),
            (
                "water",
                json!({"at_most": 2.0}),
                "a fixed `amount` and `at_most`",
            ),
            ("bran", json!({"at_most": 2.0}), "a survey, and `at_most`"),
            (
                "bran",
                json!({"at_least": {"parameter": "few"}}),
                "carries a survey's at_least that is no number: {\"parameter\":\"few\"}",
            ),
            (
                "in",
                json!({"at_least": 3.0}),
                "a least of 3.0 above a most of 2.0",
            ),
            (
                "in",
                json!({"at_least": -1.0}),
                "an `at_least` of -1.0: a least is 0 or more",
            ),
            (
                "in",
                json!({"at_most": 0.0}),
                "an `at_most` of 0.0: a most is above 0",
            ),
            ("in", json!({"at_most": "any"}), "a limit that is no number"),
            (
                "flour",
                json!({"at_least": 1.5, "at_most": 1.25}),
                "a least of 1.5 above a most of 1.25",
            ),
            (
                "flour",
                json!({"at_most": 0.0}),
                "an `at_most` of 0.0: a most is above 0",
            ),
            (
                "chaff",
                json!({"at_least": -1.0}),
                "an `at_least` of -1.0: a least is 0 or more",
            ),
            (
                "chaff",
                json!({"at_least": 0, "at_most": {"as_many_as": "order"}}),
                "as many as",
            ),
            (
                "flour",
                json!({"at_most": null}),
                "neither `amount` nor both `at_least` and `at_most`",
            ),
        ] {
            refused("arcs", name, fields, why);
        }
    }

    #[test]
    fn a_reader_refuses_a_transition_that_no_net_declares() {
        let none = "has no transition function and carries";
        for (name, fields, why) in [
            ("Rinse", json!({"real_time_limit": 300.0}), none),
            ("Rinse", json!({"detail": {"params": []}}), none),
            ("Rinse", json!({"tries": 3}), none),
            ("Rinse", json!({"switched_off_when_failed": true}), none),
            (
                "Grind",
                json!({"real_time_limit": null}),
                "missing field `real_time_limit`",
            ),
        ] {
            refused("transitions", name, fields, why);
        }
        for (member, why) in [
            (json!({"amount": "extent", "arc": "in"}), "has no \"a"),
            (json!({"amount": 1}), "has an \"amount\" that is a string"),
            (json!({"amount": ""}), "has an \"amount\" that is a string"),
            (
                json!({"amount": "extent", "most": 1}),
                "has no most of its own",
            ),
            (json!({}), "needs \"arc\""),
        ] {
            let mut function = member;
            function["function"] = json!("as_much_as_fits");
            let told = changed(
                "transitions",
                "Rinse",
                json!({"binding_function": function}),
            );
            let said = read(&told).unwrap_err();
            assert!(said.contains(why), "{function}: {said}");
        }
    }

    #[test]
    fn a_reader_judges_an_arc_on_a_port_by_the_port() {
        let mut told = sent(&tavern());
        let beer = told["arcs"].as_array_mut().unwrap().iter_mut();
        let beer = beer.filter(|arc| arc["name"] == "beer").last().unwrap();
        beer["amount"] = json!("extent");
        beer["list_of"] = json!(1);
        assert!(read(&told).unwrap_err().contains("`list_of`"));
        let mut told = sent(&tavern());
        told["places"][0]["ports"][0] = json!({"name": "Keg", "quantity": "whole"});
        told["arcs"][0]["amount"] = json!(1.5);
        let said = read(&told).unwrap_err();
        assert!(
            said.contains("the amount is 1.5, a real number, not a whole number"),
            "{said}"
        );
    }

    /// One left to the transition function reads like a range of tokens until its
    /// place is known.
    #[test]
    fn a_range_of_whole_numbers_is_of_an_amount_at_a_quantitative_place_alone() {
        let whole = json!({"at_least": 1, "at_most": 2});
        let back = read(&changed("arcs", "flour", whole.clone())).unwrap();
        let flour = back.arcs.iter().find(|arc| arc.name == "flour").unwrap();
        assert_eq!((&flour.at_least, &flour.at_most), (&None, &None));
        assert_eq!(serde_json::to_value(flour).unwrap()["at_most"], json!(2.0));

        let mut told = changed("arcs", "flour", whole);
        for arc in told["arcs"].as_array_mut().unwrap() {
            if arc["name"] == "flour" {
                arc["place"] = json!("Orders");
            }
        }
        let back = read(&told).unwrap();
        let flour = back.arcs.iter().find(|arc| arc.name == "flour").unwrap();
        assert_eq!(flour.amount, None);
        assert_eq!(flour.at_most, Some(protocol::AtMost::Number(2)));
        for (most, why) in [
            (
                json!(2.5),
                "a limit that is no whole number: tokens are counted",
            ),
            (
                json!({"parameter": "load"}),
                "a limit that is a net parameter",
            ),
        ] {
            for arc in told["arcs"].as_array_mut().unwrap() {
                if arc["name"] == "flour" {
                    arc["at_most"] = most.clone();
                }
            }
            let said = read(&told).unwrap_err();
            assert!(said.contains(why), "{said}");
        }
    }

    #[test]
    fn a_capacity_of_nothing_is_still_refused_at_a_place_of_tokens() {
        refused(
            "places",
            "Orders",
            json!({"capacity": 0}),
            "a capacity of 0",
        );
    }

    /// An arc that does what this version does not know is read with what it
    /// carries.
    #[test]
    fn an_arc_that_does_what_no_one_knows_is_not_judged() {
        let told = changed("arcs", "gauge", json!({"does": "weigh", "amount": 0.5}));
        let back = serde_json::to_value(read(&told).unwrap()).unwrap();
        assert_eq!(
            arc(&back, "gauge"),
            json!({"place": "Water", "does": "weigh", "amount": 0.5})
        );
        let told = changed(
            "arcs",
            "gauge",
            json!({"does": "weigh", "amount": null, "list_of": 2}),
        );
        let back = serde_json::to_value(read(&told).unwrap()).unwrap();
        assert_eq!(
            arc(&back, "gauge"),
            json!({"place": "Water", "does": "weigh", "list_of": 2})
        );
    }
}
