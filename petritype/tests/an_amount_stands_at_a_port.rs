//! A quantitative place may be a port: one number and one level, whichever net
//! asks, with what the firings of both nets hold counted; an arc on it from the
//! net around holds the net inside still, but for an inhibitor arc. No
//! transition function changes an amount in a net it takes, so a net is refused
//! as it arrives where an arc that takes it reaches a quantitative place in it.

use std::sync::{Arc, Mutex};

use petritype::control::Value;
use petritype::{
    Amount, AmountArc, AmountDoes, AnyAmount, AnyLevel, BindingFunction, BuildError, Event,
    FiringAmount, Guard, HolderState, Lent, Level, Nested, Net, NetBuilder, NetError,
    NotEnabledReason, Outcome, PassOn, PathStep, QuantityRef, Reach, ReadArc, SubnetRef, TakeArc,
    TransitionBuilder, TransitionId, Waiting,
};

/// `Cellar`, whose port `Keg` holds `$present`, with the transitions
/// `$declare` gives it.
macro_rules! cellar {
    ($present:expr, |$b:ident, $keg:ident| $declare:expr $(, $limit:ident: $value:expr)*) => {{
        let mut $b = NetBuilder::new();
        $b.exposed();
        let $keg = $b.quantitative_place("Keg");
        $b.seed_amount($keg, $present);
        $($b.$limit($keg, $value);)*
        $b.port($keg);
        let given = $declare;
        ($b.build().expect("a cellar"), given)
    }};
}

/// `Tavern` around the cellar `$inside`, with what `$declare` gives it: the
/// net, the subnet place, its handle to the port and what that gave.
macro_rules! tavern {
    ($number:ty, $inside:expr, |$b:ident, $keg:ident| $declare:expr) => {{
        let mut $b = NetBuilder::new();
        $b.exposed();
        let cellar = $b.subnet_place("Cellar", $inside);
        let $keg: QuantityRef<$number> = $b.quantitative_port_of::<$number>(cellar, "Keg");
        let given = $declare;
        let mut net = $b.build().expect("a tavern");
        net.record_events(true);
        (net, cellar, $keg, given)
    }};
}

/// A transition whose function does nothing, inline, up to 9 at once.
fn moves<'b>(b: &'b mut NetBuilder, name: &str) -> TransitionBuilder<'b> {
    let mut transition = b.transition(name, (), (), || ());
    transition.inline().auto_concurrency(9);
    transition
}

/// One whose firings wait for their launch.
fn waits<'b>(b: &'b mut NetBuilder, name: &str) -> TransitionBuilder<'b> {
    let mut transition = moves(b, name);
    transition.waits_for_launch();
    transition
}

fn degree(net: &Net, transition: TransitionId) -> (bool, u32) {
    let status = net.transition_status(transition).expect("its status");
    (status.enabled, status.enabling_degree)
}

/// What `does` does in the cellar.
fn inside<R>(net: &mut Net, cellar: SubnetRef, does: impl FnOnce(&mut Net) -> R) -> R {
    let went = net.subnet_scope(cellar.id(), does);
    went.expect("nothing holds the cellar")
}

fn fire_inside(net: &mut Net, cellar: SubnetRef, transition: TransitionId) {
    inside(net, cellar, |cellar| cellar.fire(transition).map(|_| ())).expect("it can launch");
}

fn degree_inside(net: &Net, cellar: SubnetRef, transition: TransitionId) -> (bool, u32) {
    degree(net.subnet(cellar.id()).expect("the cellar"), transition)
}

// ----- the handle -----------------------------------------------------------------

#[test]
fn a_port_that_is_not_there_or_holds_something_else_is_refused_when_built() {
    let refused = |ask: &dyn Fn(&mut NetBuilder, SubnetRef)| {
        let mut b = NetBuilder::new();
        let keg = b.quantitative_place::<f64>("Keg");
        b.port(keg);
        let notes = b.place::<f64>("Notes");
        b.port(notes);
        b.quantitative_place::<f64>("Spilt");
        let cellar = b.build().unwrap();
        let mut b = NetBuilder::new();
        let cellar = b.subnet_place("Cellar", cellar);
        ask(&mut b, cellar);
        b.build().err()
    };
    let mismatch = |refused: Option<BuildError>| match refused {
        Some(BuildError::PortTypeMismatch {
            port,
            expected,
            found,
            ..
        }) => (port, expected, found),
        other => panic!("another answer: {other:?}"),
    };
    let ok = refused(&|b, cellar| {
        b.quantitative_port_of::<f64>(cellar, "Keg");
    });
    assert!(ok.is_none(), "{ok:?}");
    let whole = refused(&|b, cellar| {
        b.quantitative_port_of::<i64>(cellar, "Keg");
    });
    assert_eq!(mismatch(whole), ("Keg".into(), "<real>", "<whole>"));
    let tokens = refused(&|b, cellar| {
        b.quantitative_port_of::<f64>(cellar, "Notes");
    });
    assert_eq!(mismatch(tokens), ("Notes".into(), "f64", "<real>"));
    let number = refused(&|b, cellar| {
        b.port_of::<f64>(cellar, "Keg");
    });
    assert_eq!(mismatch(number), ("Keg".into(), "<real>", "f64"));
    let none = refused(&|b, cellar| {
        b.quantitative_port_of::<f64>(cellar, "Spilt");
    });
    assert!(
        matches!(&none, Some(BuildError::NoSuchPort { port, .. }) if port == "Spilt"),
        "{none:?}"
    );
}

#[test]
fn what_the_port_declares_is_the_net_inside_s_to_say() {
    let options: [fn(&mut NetBuilder, QuantityRef<f64>); 4] = [
        |b, keg| b.capacity(keg, 5.0),
        |b, keg| b.minimum(keg, 1.0),
        |b, keg| b.absolute_tolerance(keg, 0.1),
        |b, keg| b.seed_amount(keg, 2.0),
    ];
    for option in options {
        let (cellar, ()) = cellar!(1.0, |_b, _keg| ());
        let mut b = NetBuilder::new();
        let cellar = b.subnet_place("Cellar", cellar);
        let keg = b.quantitative_port_of::<f64>(cellar, "Keg");
        option(&mut b, keg);
        let refused = b.build().err();
        assert!(
            matches!(&refused, Some(BuildError::PortOption { place, .. }) if place == "Keg"),
            "{refused:?}"
        );
    }
}

#[test]
fn an_arc_at_a_port_is_judged_by_the_limits_of_the_port() {
    let refused =
        |arc: fn(QuantityRef<i64>) -> petritype::NamedArc<petritype::FixedAmountArc<i64>>| {
            let (cellar, ()) = cellar!(1_i64, |_b, _keg| (), capacity: 4);
            let mut b = NetBuilder::new();
            let cellar = b.subnet_place("Cellar", cellar);
            let keg = b.quantitative_port_of::<i64>(cellar, "Keg");
            moves(&mut b, "Pour").amount_arc(arc(keg));
            b.build().expect_err("it is refused").to_string()
        };
    let at = "arc \"beer\" of transition \"Pour\" on port \"Keg\" of subnet place \"Cellar\": the";
    let more = "is 5, more than the capacity 4";
    for arc in [
        |keg: QuantityRef<i64>| keg.take(5).named("beer"),
        |keg: QuantityRef<i64>| keg.put(5).named("beer"),
        |keg: QuantityRef<i64>| keg.read(5).named("beer"),
        |keg: QuantityRef<i64>| keg.survey().at_least(5).named("beer"),
    ] {
        let said = refused(arc);
        assert!(said.contains(at) && said.contains(more), "{said}");
    }
    let (cellar, ()) = cellar!(1_i64, |_b, _keg| (), capacity: 4);
    let mut b = NetBuilder::new();
    let cellar = b.subnet_place("Cellar", cellar);
    let keg = b.quantitative_port_of::<i64>(cellar, "Keg");
    b.transition(
        "Pour",
        (),
        (keg.put_by_function().at_most(5).named("beer"),),
        || (1_i64,),
    );
    let said = b.build().expect_err("it is refused").to_string();
    assert!(said.contains(at) && said.contains(more), "{said}");
}

// ----- one place for both nets ----------------------------------------------------

#[test]
fn the_firings_of_both_nets_are_counted_once_each_whichever_net_asks() {
    let (cellar, (own, brew, spill)) = cellar!(10_i64, |b, keg| {
        let brew = waits(&mut b, "Brew").amount_arc(keg.put(4).named("beer")).id();
        let spill = waits(&mut b, "Spill").amount_arc(keg.take(1).named("beer")).id();
        (keg, brew, spill)
    }, capacity: 16);
    let (mut net, cellar, keg, pour) = tavern!(i64, cellar, |b, keg| {
        waits(&mut b, "Pour")
            .amount_arc(keg.take(3).named("beer"))
            .id()
    });
    fire_inside(&mut net, cellar, brew);
    fire_inside(&mut net, cellar, spill);
    net.fire(pour).unwrap();
    let level = Level::of(6).out(4).coming(4).capacity(16).build().unwrap();
    assert_eq!(net.level(keg), level);
    assert_eq!(net.subnet(cellar.id()).unwrap().level(own), level);
    assert_eq!(level.room, Some(2));
    assert_eq!(degree(&net, pour), (true, 2));
    assert_eq!(degree_inside(&net, cellar, brew), (false, 0));
    #[cfg(feature = "serde")]
    {
        let saved = net.subnet(cellar.id()).unwrap().export_marking().unwrap();
        assert_eq!(
            petritype::serde_json::to_value(saved).unwrap(),
            petritype::serde_json::json!({"Keg": 10}),
            "a save writes what was there before they began"
        );
    }
    net.launch(pour, Value::None).unwrap();
    let level = Level::of(6).out(1).coming(4).capacity(16).build().unwrap();
    assert_eq!(net.level(keg), level);
    for transition in [brew, spill] {
        let launched = inside(&mut net, cellar, |cellar| {
            cellar.launch(transition, Value::None).map(|_| ())
        });
        launched.expect("it is reserved");
    }
    let level = Level::of(10).capacity(16).build().unwrap();
    assert_eq!(net.level(keg), level);
}

#[test]
fn each_kind_of_arc_acts_at_a_port_as_at_a_place_of_its_own_net() {
    let handed = Arc::<Mutex<Vec<_>>>::default();
    let noted = Arc::clone(&handed);
    let (cellar, ()) = cellar!(10_i64, |_b, _keg| (), capacity: 20);
    let (mut net, _, keg, serve) = tavern!(i64, cellar, |b, keg| {
        let asks = ["beer", "gauge", "rest"].map(Amount::<i64>::named);
        let [beer, gauge, rest] = asks;
        b.transition(
            "Serve",
            (beer, gauge, rest),
            (keg.put_by_function().at_most(4).named("back"),),
            move |beer: AmountArc<i64>, gauge: AmountArc<i64>, rest: AmountArc<i64>| {
                let amounts = [beer, gauge, rest].map(|arc| arc.arc_amount.unwrap());
                noted.lock().unwrap().push((amounts, beer.level.amount));
                (1_i64,)
            },
        )
        .amount_arc(keg.take(3).named("beer"))
        .amount_arc(keg.read(2).named("gauge"))
        .amount_arc(keg.survey().named("rest"))
        .amount_arc(keg.inhibit_from(11).named("full"))
        .inline()
        .id()
    });
    net.fire(serve).unwrap();
    assert_eq!(*handed.lock().unwrap(), [([3, 2, 5], 7)]);
    assert_eq!(net.level(keg).amount, 8);
    net.add_amount(keg, 3).unwrap();
    assert_eq!(degree(&net, serve), (false, 0), "11 is there");
}

#[test]
fn a_binding_function_no_function_and_a_batch_move_an_amount_there() {
    let (cellar, ()) = cellar!(10_i64, |_b, _keg| ());
    let (mut net, _, keg, (jug, fill, bottle)) = tavern!(i64, cellar, |b, keg| {
        let jug = b.quantitative_place::<i64>("Jug");
        b.capacity(jug, 4);
        let fill = b
            .transition_no_function("Fill")
            .amount_arc(keg.take_named("x").named("beer"))
            .amount_arc(jug.put_named("x").named("jug"))
            .binding_function(BindingFunction::as_much_as_fits("x"))
            .id();
        let bottle = b
            .transition_no_function("Bottle")
            .amount_arc(keg.take(2).named("beer"))
            .batch()
            .id();
        (jug, fill, bottle)
    });
    net.fire(fill).unwrap();
    assert_eq!((net.level(keg).amount, net.level(jug).amount), (6, 4));
    net.fire(bottle).unwrap();
    assert_eq!(net.level(keg).amount, 0);
    let held = net.transition_status(bottle).unwrap().held_back;
    let Some(NotEnabledReason::AmountKeepsMinimum {
        arc,
        place,
        asked,
        had,
        ..
    }) = &held
    else {
        panic!("another reason: {held:?}");
    };
    assert_eq!((arc.as_str(), *place), ("beer", keg.id()));
    assert_eq!((*asked, *had), (AnyAmount::Whole(2), AnyAmount::Whole(0)));
    let refused = net.fire(bottle).unwrap_err().to_string();
    assert!(refused.contains("keeps 0 and holds 0"), "{refused}");
}

#[test]
fn what_each_net_keeps_is_worked_out_again_as_the_other_changes_the_number() {
    let (cellar, (brew, tap)) = cellar!(0_i64, |b, keg| {
        let brew = moves(&mut b, "Brew")
            .amount_arc(keg.put(4).named("beer"))
            .id();
        (
            brew,
            moves(&mut b, "Tap")
                .amount_arc(keg.take(2).named("beer"))
                .id(),
        )
    });
    let (mut net, cellar, _, pour) = tavern!(i64, cellar, |b, keg| {
        moves(&mut b, "Pour")
            .amount_arc(keg.take(3).named("beer"))
            .id()
    });
    assert_eq!(degree(&net, pour), (false, 0));
    assert_eq!(degree_inside(&net, cellar, tap), (false, 0));
    fire_inside(&mut net, cellar, brew);
    assert_eq!(degree(&net, pour), (true, 1));
    assert_eq!(degree_inside(&net, cellar, tap), (true, 2));
    net.fire(pour).unwrap();
    assert_eq!(degree(&net, pour), (false, 0));
    assert_eq!(degree_inside(&net, cellar, tap), (false, 0));
}

#[test]
fn an_event_names_the_port_as_its_firing_s_net_does() {
    let (cellar, ()) = cellar!(10_i64, |_b, _keg| ());
    let (mut net, cellar, keg, pour) = tavern!(i64, cellar, |b, keg| {
        moves(&mut b, "Pour")
            .amount_arc(keg.take(3).named("beer"))
            .id()
    });
    let _ = net.drain_events().count();
    net.fire(pour).unwrap();
    let told: Vec<Event> = net.drain_events().collect();
    let [
        Event::Launched {
            amounts: launched, ..
        },
        Event::Landed { amounts, .. },
    ] = &told[..]
    else {
        panic!("other events, or the cellar's: {told:?}");
    };
    let beer = |out| FiringAmount {
        arc: "beer".into(),
        place: keg.id(),
        does: AmountDoes::Take,
        amount: AnyAmount::Whole(3),
        level: AnyLevel::Whole(Level::of(7).out(out).build().unwrap()),
    };
    assert_eq!((launched, amounts), (&vec![beer(3)], &vec![beer(0)]));
    assert_eq!(
        inside(&mut net, cellar, |cellar| cellar.drain_events().count()),
        0
    );
}

#[test]
fn a_failure_gives_the_amount_back() {
    let (cellar, ()) = cellar!(10_i64, |_b, _keg| ());
    let (mut net, _, keg, pour) = tavern!(i64, cellar, |b, keg| {
        let stuck = || Err::<(), _>(std::io::Error::other("the tap is stuck"));
        b.transition("Pour", (), (), stuck)
            .amount_arc(keg.take(3).named("beer"))
            .waits_for_launch()
            .inline()
            .id()
    });
    net.fire(pour).unwrap();
    assert_eq!(net.level(keg).out, 3);
    let launched = net.launch(pour, Value::None).unwrap();
    assert!(matches!(launched.outcome(), Some(Outcome::Failed(_))));
    assert_eq!(net.level(keg), Level::of(10).build().unwrap());
}

/// 0.3 and 0.2 of the net inside, then 0.1 of the net around: 0.6 and not
/// 0.6000000000000001.
#[test]
fn reals_are_added_up_with_the_firings_of_the_port_s_own_net_first() {
    let (cellar, (tap, leak)) = cellar!(0.9_f64, |b, keg| {
        let tap = waits(&mut b, "Tap")
            .amount_arc(keg.take(0.3).named("beer"))
            .id();
        (
            tap,
            waits(&mut b, "Leak")
                .amount_arc(keg.take(0.2).named("beer"))
                .id(),
        )
    });
    let (mut net, cellar, keg, pour) = tavern!(f64, cellar, |b, keg| {
        waits(&mut b, "Pour")
            .amount_arc(keg.take(0.1).named("beer"))
            .id()
    });
    fire_inside(&mut net, cellar, tap);
    fire_inside(&mut net, cellar, leak);
    net.fire(pour).unwrap();
    assert_eq!(0.3 + 0.2 + 0.1, 0.6);
    assert_ne!(0.1 + 0.3 + 0.2, 0.6);
    let level = net.level(keg);
    assert_eq!((level.out, level.amount), (0.6, 0.9 - 0.6));
}

/// Of 1.4 with 0.2 out around, 4 firings of 0.3 fit counted before it, and 3
/// counted after.
#[test]
fn a_count_of_firings_inside_puts_them_before_those_of_the_net_around() {
    let (cellar, tap) = cellar!(1.4_f64, |b, keg| {
        waits(&mut b, "Tap")
            .amount_arc(keg.take(0.3).named("beer"))
            .id()
    });
    let (mut net, cellar, _, pour) = tavern!(f64, cellar, |b, keg| {
        waits(&mut b, "Pour")
            .amount_arc(keg.take(0.2).named("beer"))
            .id()
    });
    net.fire(pour).unwrap();
    let (before, after) = (0.3 + 0.3 + 0.3 + 0.2, 0.2 + 0.3 + 0.3 + 0.3);
    assert_eq!([before, after].map(|out| 0.3 <= 1.4 - out), [true, false]);
    assert_eq!(degree_inside(&net, cellar, tap), (true, 4));
}

// ----- it holds the net inside still ----------------------------------------------

#[test]
fn an_arc_there_holds_the_net_inside_still_but_for_an_inhibitor() {
    type On = fn(&mut TransitionBuilder<'_>, QuantityRef<i64>);
    let arcs: [(On, bool); 5] = [
        (
            |pour, keg| {
                pour.amount_arc(keg.take(1).named("beer"));
            },
            true,
        ),
        (
            |pour, keg| {
                pour.amount_arc(keg.read(1).named("beer"));
            },
            true,
        ),
        (
            |pour, keg| {
                pour.amount_arc(keg.survey().named("beer"));
            },
            true,
        ),
        (
            |pour, keg| {
                pour.amount_arc(keg.put(1).named("beer"));
            },
            true,
        ),
        (
            |pour, keg| {
                pour.amount_arc(keg.inhibit_from(50).named("beer"));
            },
            false,
        ),
    ];
    for (arc, holds) in arcs {
        let (cellar, brew) = cellar!(10_i64, |b, keg| {
            moves(&mut b, "Brew")
                .amount_arc(keg.put(4).named("beer"))
                .id()
        });
        let (mut net, cellar, keg, pour) = tavern!(i64, cellar, |b, keg| {
            let orders = b.place::<u32>("Orders");
            b.seed(orders, [1]);
            let order = TakeArc::new(orders).named("order");
            let mut pour = b.transition("Pour", (order,), (), |_: Lent<u32>| ());
            pour.waits_for_launch().inline();
            arc(&mut pour, keg);
            pour.id()
        });
        net.fire(pour).unwrap();
        assert_eq!(net.subnet_held_by(cellar.id()), holds.then_some(pour));
        if holds {
            let refused = net.subnet_scope(cellar.id(), |_| ()).unwrap_err();
            assert!(matches!(refused, NetError::SubnetHeld { .. }), "{refused}");
            let refused = net.add_amount(keg, 1).unwrap_err();
            assert!(matches!(refused, NetError::SubnetHeld { .. }), "{refused}");
            net.launch(pour, Value::None).unwrap();
        }
        fire_inside(&mut net, cellar, brew);
    }
}

// ----- a take that waits for a read of the other net ------------------------------

#[test]
fn a_read_across_the_port_is_named_with_its_net_and_the_way_to_it() {
    let (cellar, (taste, attempt)) = cellar!(10_i64, |b, keg| {
        let mut read = |name| {
            let mut read = waits(&mut b, name);
            read.amount_arc(keg.read(8).named("gauge"))
                .auto_concurrency(1)
                .id()
        };
        (read("Taste"), read("Try"))
    });
    let (mut net, cellar, keg, pour) = tavern!(i64, cellar, |b, keg| {
        moves(&mut b, "Pour")
            .amount_arc(keg.take(3).named("beer"))
            .id()
    });
    fire_inside(&mut net, cellar, attempt);
    fire_inside(&mut net, cellar, taste);
    assert_eq!(degree(&net, pour), (true, 0));
    let refused = net.fire(pour).unwrap_err();
    let NetError::AmountBeingRead { place, read_by, .. } = &refused else {
        panic!("another refusal: {refused}");
    };
    assert_eq!(*place, keg.id());
    let reader = read_by.reader.as_ref().expect("it is named");
    assert_eq!((reader.0, &*reader.1), (attempt, "Try"));
    assert_eq!(read_by.firing.map(|firing| firing.get()), Some(1));
    let way = [PathStep::Subnet { place: cellar.id() }];
    assert_eq!(read_by.path, way);
    let said = refused.to_string();
    assert!(
        said.contains("firing 1 of transition \"Try\" in net "),
        "{said}"
    );
    let there = ", the subnet of place \"Cellar\", reads 8 of the 10 that ";
    assert!(said.contains(there), "{said}");
}

/// While `Taste` of the cellar is in flight, `Pour` waits for its read.
#[test]
fn a_waiting_answer_names_the_way_to_the_firing_that_reads() {
    let gate = crate::support::gate::Gate::new();
    let held = gate.clone();
    let (cellar, taste) = cellar!(10_i64, |b, keg| {
        b.transition("Taste", (), (), move || held.pass())
            .amount_arc(keg.read(8).named("gauge"))
            .id()
    });
    let (mut net, cellar, _, pour) = tavern!(i64, cellar, |b, keg| {
        moves(&mut b, "Pour")
            .amount_arc(keg.take(3).named("beer"))
            .id()
    });
    fire_inside(&mut net, cellar, taste);
    let waits = net.waiting();
    let Some(Waiting::FreeToken(waits)) = &waits else {
        panic!("another answer: {waits:?}");
    };
    assert_eq!(waits.transition, pour);
    let holder = waits.holder.as_ref().expect("it is named");
    assert_eq!((&*holder.name, holder.state), ("Taste", HolderState::Reads));
    let way = vec![PathStep::Subnet { place: cellar.id() }];
    assert_eq!(holder.path, Some(way));
    let amount = waits.amount.as_ref().expect("an amount");
    assert_eq!(amount.subnet.as_deref(), Some("Cellar"));
    assert!(waits.words.contains("\"Taste\" of net "), "{}", waits.words);
    gate.open();
}

#[test]
fn a_refused_removal_names_the_firing_that_reads_the_most_whichever_net_it_is_of() {
    let (cellar, (taste, tap)) = cellar!(10_i64, |b, keg| {
        let taste = waits(&mut b, "Taste")
            .amount_arc(keg.read(8).named("gauge"))
            .id();
        (
            taste,
            moves(&mut b, "Tap")
                .amount_arc(keg.take(3).named("beer"))
                .id(),
        )
    });
    let (mut net, cellar, keg, (look, peer)) = tavern!(i64, cellar, |b, keg| {
        let look = waits(&mut b, "Look")
            .amount_arc(keg.read(8).named("gauge"))
            .id();
        (
            look,
            waits(&mut b, "Peer")
                .amount_arc(keg.read(9).named("gauge"))
                .id(),
        )
    });
    let most = |net: &mut Net| {
        let refused = net.remove_amount(keg, 3).unwrap_err();
        let mut reasons = refused.reasons();
        let read = reasons.find_map(|reason| match reason {
            NetError::AmountBeingRead { read_by, .. } => Some(read_by.clone()),
            _ => None,
        });
        let read = read.expect("a reason of what is read");
        let (id, name) = read.reader.expect("it is named");
        (id, name.to_string(), read.path)
    };
    fire_inside(&mut net, cellar, taste);
    net.fire(look).unwrap();
    let way = vec![PathStep::Subnet { place: cellar.id() }];
    let own = "of two as large, that of the port's own net";
    assert_eq!(most(&mut net), (taste, "Taste".into(), way), "{own}");
    net.fire(peer).unwrap();
    assert_eq!(most(&mut net), (peer, "Peer".into(), vec![]));
    assert_eq!(degree_inside(&net, cellar, tap), (true, 0));
}

// ----- a net a firing holds -------------------------------------------------------

struct Barge {
    hold: Net,
}

impl std::fmt::Debug for Barge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Barge")
    }
}

impl Nested for Barge {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![("hold", &self.hold)]
    }

    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        vec![("hold", &mut self.hold)]
    }
}

/// A barge whose hold has 5 of `Grain`, a port, and `Notes`, another.
fn barge() -> (Barge, QuantityRef<i64>) {
    let mut b = NetBuilder::new();
    b.exposed();
    let grain = b.quantitative_place::<i64>("Grain");
    b.seed_amount(grain, 5);
    b.port(grain);
    let notes = b.place::<String>("Notes");
    b.port(notes);
    let hold = b.build().unwrap();
    (Barge { hold }, grain)
}

/// `Sail` takes a barge from `Quay`, reaching `reach`, and passes it on to
/// `Sea`.
fn harbour(
    barges: Vec<Barge>,
    reach: Option<Reach>,
    sails: impl Fn(&Lent<Barge>) -> Result<(), NetError> + Send + Sync + 'static,
) -> (
    Result<Net, BuildError>,
    petritype::PlaceRef<Barge>,
    TransitionId,
) {
    let mut b = NetBuilder::new();
    b.exposed();
    let quay = b.place_nested::<Barge>("Quay");
    b.seed(quay, barges);
    let sea = b.place_nested::<Barge>("Sea");
    let arc = TakeArc::new(quay).reaching(reach);
    let sail = b
        .transition(
            "Sail",
            (arc.named("barge"),),
            (sea.named("out").passing_on("barge"),),
            move |barge: Lent<Barge>| -> Result<(PassOn<Barge>,), NetError> {
                sails(&barge)?;
                Ok((barge.pass_on(),))
            },
        )
        .inline()
        .id();
    (b.build(), quay, sail)
}

const REACHED: &str = "is refused: input arc \"barge\" of transition \"Sail\" takes from there and \
                       reaches place \"Grain\" of that net, a quantitative place, and no transition \
                       function changes an amount in a net it takes. Leave the place out of the \
                       reach, and put what is to change it at another place there, as a token";

#[test]
fn a_net_is_refused_as_it_arrives_where_an_arc_that_takes_it_reaches_an_amount() {
    let reaches: [fn() -> Reach; 3] = [
        || Reach::from("Grain"),
        || Reach::new("Grain").at_most(1),
        || Reach::new("Grain").removes(1),
    ];
    for reach in reaches {
        let (built, ..) = harbour(vec![barge().0], Some(reach()), |_| Ok(()));
        let refused = built.expect_err("it is refused").to_string();
        assert!(refused.contains(REACHED), "{refused}");
        let (net, quay, _) = harbour(vec![], Some(reach()), |_| Ok(()));
        let mut net = net.unwrap();
        let refused = net.try_put(quay, barge().0).unwrap_err();
        let said = refused.to_string();
        assert!(said.contains(REACHED), "{said}");
        assert!(said.contains("arriving in place \"Quay\""), "{said}");
        assert!(
            matches!(&refused, NetError::ReachesAnAmount { reached, .. } if reached == "Grain"),
            "{refused:?}"
        );
        assert_eq!(net.count(quay.id()), 0);
    }
}

#[test]
fn a_firing_s_output_and_a_replacement_are_refused_so_too() {
    let (net, quay, _) = harbour(vec![], Some("Grain".into()), |_| Ok(()));
    let mut net = net.unwrap();
    let hold = NetBuilder::new().build().unwrap();
    let empty = net.put(quay, Barge { hold });
    let replaced = net.replace(quay, empty, barge().0);
    let said = replaced.expect_err("it is refused").to_string();
    assert!(said.contains(REACHED), "{said}");
    assert_eq!(net.count(quay.id()), 1);

    let mut b = NetBuilder::new();
    let quay = b.place_nested::<Barge>("Quay");
    b.port(quay);
    let sea = b.place_nested::<Barge>("Sea");
    b.transition(
        "Sail",
        (TakeArc::new(quay).reaching(["Grain"]).named("barge"),),
        (sea.named("out").passing_on("barge"),),
        |barge: Lent<Barge>| (barge.pass_on(),),
    );
    let harbour = b.build().unwrap();
    let mut b = NetBuilder::new();
    let yard = b.place_nested::<Barge>("Yard");
    b.seed(yard, [barge().0]);
    let harbour = b.subnet_place("Harbour", harbour);
    let quay = b.port_of::<Barge>(harbour, "Quay");
    let moor = b
        .transition(
            "Moor",
            (TakeArc::new(yard).named("barge"),),
            (quay.named("out").passing_on("barge"),),
            |barge: Lent<Barge>| (barge.pass_on(),),
        )
        .inline()
        .id();
    let mut net = b.build().unwrap();
    let fired = net.fire(moor).unwrap().unwrap();
    let Some(Outcome::Failed(failed)) = fired.outcome() else {
        panic!("it failed, not {:?}", fired.outcome());
    };
    let said = failed.error.to_string();
    assert!(said.contains(REACHED), "{said}");
    assert_eq!(net.count(yard.id()), 1);
}

/// The net around takes from the port and reaches the amount; the net inside
/// refuses the barge as it arrives there, whichever net it arrives by.
#[test]
fn an_arc_of_the_net_around_a_port_refuses_it_as_one_of_the_port_s_own_net() {
    let mut b = NetBuilder::new();
    b.exposed();
    let quay = b.place_nested::<Barge>("Quay");
    b.port(quay);
    let harbour = b.build().unwrap();
    let mut b = NetBuilder::new();
    b.exposed();
    let harbour = b.subnet_place("Harbour", harbour);
    let port = b.port_of::<Barge>(harbour, "Quay");
    let arc = TakeArc::new(port).reaching([Reach::new("Grain").at_most(1)]);
    b.transition("Sail", (arc.named("barge"),), (), |_: Lent<Barge>| ());
    let mut net = b.build().unwrap();
    let around = net.try_put(port, barge().0).unwrap_err().to_string();
    assert!(around.contains(REACHED), "{around}");
    let went = net.subnet_scope(harbour.id(), |inner| inner.try_put(quay, barge().0));
    let inside = went.unwrap().unwrap_err().to_string();
    assert!(inside.contains(REACHED), "{inside}");
}

#[test]
fn a_reach_that_names_no_amount_lets_the_net_in() {
    let (net, _, sail) = harbour(vec![barge().0], Some("Notes".into()), |barge| {
        let notes = barge.hold.place_ref::<String>("Notes").expect("notes");
        barge.nets()[0]
            .1
            .put(notes, "sailed".to_owned())
            .map(|_| ())
    });
    let fired = net.unwrap().fire(sail).unwrap().unwrap();
    assert!(
        fired.outcome().is_some_and(Outcome::landed),
        "{:?}",
        fired.outcome()
    );
}

#[test]
fn a_function_reads_the_levels_of_a_net_it_holds() {
    let seen = Arc::<Mutex<Vec<_>>>::default();
    let noted = Arc::clone(&seen);
    let (barge, grain) = barge();
    let (net, _, sail) = harbour(vec![barge], None, move |barge| {
        noted.lock().unwrap().push(barge.hold.level(grain));
        Ok(())
    });
    let fired = net.unwrap().fire(sail).unwrap().unwrap();
    assert!(fired.outcome().is_some_and(Outcome::landed));
    assert_eq!(*seen.lock().unwrap(), [Level::of(5).build().unwrap()]);
}

/// `Match` pairs a barge with the slip of the grain it holds: 7, and it holds 5
/// at first.
#[test]
fn a_key_worked_out_from_a_carried_net_follows_an_amount_in_it() {
    let (barge, grain) = barge();
    let mut b = NetBuilder::new();
    b.exposed();
    let quay = b.place_nested::<Barge>("Quay");
    b.key(quay, "grain", move |barge: &Barge| {
        barge.hold.level(grain).amount
    });
    b.seed(quay, [barge]);
    let slips = b.place::<i64>("Slips");
    b.key(slips, "grain", |slip: &i64| *slip);
    b.seed(slips, [7]);
    let pairs = b
        .transition(
            "Match",
            (
                ReadArc::new(quay).named("barge"),
                TakeArc::new(slips).named("slip"),
            ),
            (),
            |_: &Barge, _: Lent<i64>| (),
        )
        .guard(Guard::same_key(("barge", "grain"), ("slip", "grain")))
        .id();
    let mut net = b.build().unwrap();
    assert_eq!(degree(&net, pairs), (false, 0));
    let (token, _) = net.tokens(quay.id()).next().unwrap();
    let write = |net: &mut Net, by: i64| {
        let went = net.nested_scope(quay.id(), token, |nets| {
            let hold = &mut *nets[0].1;
            if by > 0 {
                hold.add_amount(grain, by)
            } else {
                hold.remove_amount(grain, -by)
            }
        });
        went.expect("nothing holds it").expect("it fits");
    };
    write(&mut net, 2);
    assert_eq!(degree(&net, pairs), (true, 1));
    write(&mut net, -1);
    assert_eq!(degree(&net, pairs), (false, 0));
}

#[cfg(feature = "serde")]
#[test]
fn a_duplicate_of_a_net_with_a_port_counts_no_firing() {
    use petritype::{Params, PlaceId, Templates};

    let mut templates = Templates::new();
    templates.register("cellar", |_: &Params| {
        Ok::<_, BuildError>(cellar!(10_i64, |_b, _keg| ()).0)
    });
    let cellars = templates.clone();
    templates.register("tavern", move |params: &Params| {
        let cellar = cellars.build("cellar", params)?;
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(
            tavern!(i64, cellar, |b, keg| {
                waits(&mut b, "Pour")
                    .amount_arc(keg.take(3).named("beer"))
                    .id()
            })
            .0,
        )
    });
    let mut net = templates.build("tavern", &Params::new()).unwrap();
    let pour = net.transition_named("Pour").unwrap();
    net.fire(pour).unwrap();
    let copy = net.duplicate().expect("a copy");
    let cellar = net.place_named("Cellar").unwrap();
    let keg = PlaceId::new(cellar.index() + 1);
    let whole = |level: petritype::LevelBuilder<i64>| AnyLevel::Whole(level.build().unwrap());
    assert_eq!(copy.any_level(keg), Some(whole(Level::of(10))));
    assert_eq!(net.any_level(keg), Some(whole(Level::of(7).out(3))));
    assert_eq!(copy.subnet_held_by(cellar), None);
}
