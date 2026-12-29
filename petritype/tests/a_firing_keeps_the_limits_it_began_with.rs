//! A firing records the least and the most of an output arc that leaves its
//! amount to the transition function at its first moment. The room it keeps and
//! the judging of what the function gave go by those; a limit set while the
//! firing is under way applies from the next firing
//! (`rules/quantitative-places.md` 36 to 38).

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, SystemTime};

use petritype::control::Value;
use petritype::{
    AmountsRefused, AnyAmount, Clock, Firing, Net, NetBuilder, Outcome, Parameter,
    PutByFunctionArc, QuantityRef, Timing, TransitionBuilder, TransitionId,
};

const PATIENCE: Duration = Duration::from_secs(30);

fn few() -> Parameter {
    Parameter::named("few")
}

fn load() -> Parameter {
    Parameter::named("load")
}

/// An arc from `few` to `load`, what most of these nets have.
fn from_few_to_load(water: QuantityRef<f64>) -> PutByFunctionArc<f64> {
    water.put_by_function().at_least(few()).at_most(load())
}

/// The net of `Dissolve`, which puts what `gives` answers into `Water` along
/// `arc`; `load` is 2.0 and `few` as given.
fn dissolving_as<E: std::error::Error + Send + Sync + 'static>(
    arc: impl FnOnce(QuantityRef<f64>) -> PutByFunctionArc<f64>,
    few: f64,
    capacity: Option<f64>,
    gives: impl Fn() -> Result<(Option<f64>,), E> + Send + Sync + 'static,
    declare: impl FnOnce(&mut TransitionBuilder<'_>),
) -> Dissolving {
    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(Clock::simulated(
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000),
    ));
    let water = b.quantitative_place::<f64>("Water");
    b.port(water);
    if let Some(capacity) = capacity {
        b.capacity(water, capacity);
    }
    b.param("load", 2.0);
    b.param("few", few);
    let mut dissolve = b.transition("Dissolve", (), (arc(water).named("dissolved"),), gives);
    declare(&mut dissolve);
    let dissolve = dissolve.id();
    Dissolving {
        net: b.build().expect("it is declared well"),
        water,
        dissolve,
    }
}

/// One that waits for its launch, and whose function runs inline.
fn dissolving(
    arc: impl FnOnce(QuantityRef<f64>) -> PutByFunctionArc<f64>,
    few: f64,
    capacity: Option<f64>,
    gives: Option<f64>,
) -> Dissolving {
    let gives = move || Ok::<_, std::fmt::Error>((gives,));
    dissolving_as(arc, few, capacity, gives, |dissolve| {
        dissolve.waits_for_launch().inline();
    })
}

struct Dissolving {
    net: Net,
    water: QuantityRef<f64>,
    dissolve: TransitionId,
}

impl Dissolving {
    /// What stands at `Water`, and the room kept there.
    fn water(&self) -> (f64, f64) {
        let level = self.net.level(self.water);
        (level.amount, level.coming)
    }

    /// Reserves a firing, sets `limits`, and launches it: `None` once it has
    /// landed, or why it failed.
    fn launched_after(&mut self, limits: &[(&str, f64)]) -> Option<String> {
        launched_after(&mut self.net, self.dissolve, limits)
    }
}

fn launched_after(net: &mut Net, dissolve: TransitionId, limits: &[(&str, f64)]) -> Option<String> {
    net.fire(dissolve).expect("it fits");
    for &(name, value) in limits {
        net.set_param(name, value).expect("the arc can have it");
    }
    let launched = net.launch(dissolve, Value::None);
    ended(&launched.expect("one is reserved"))
}

/// Why the firing failed, after the words that name its arc; `None` where it
/// landed.
fn ended(firing: &Firing) -> Option<String> {
    match firing.outcome().expect("it ended") {
        Outcome::Landed { .. } => None,
        failed => {
            let said = failed.failure().expect("it failed").error.to_string();
            let named = "transition \"Dissolve\": output arc \"dissolved\" to place \"Water\" ";
            let said = said.strip_prefix(named).unwrap_or(&said);
            Some(said.to_owned())
        }
    }
}

/// What a firing says that gave `gave`, past `passed`, where a limit was set
/// meanwhile; the next may put `next`.
fn began_with(began: &str, gave: &str, passed: &str, next: &str) -> Option<String> {
    Some(format!(
        "declared {began} as this firing began, and this firing gave {gave} along it, {passed}: a \
         limit set meanwhile applies from the next firing, which may put {next}"
    ))
}

/// What one says whose limits stand as they were.
fn declares(limits: &str, gave: &str, how: &str) -> Option<String> {
    Some(format!(
        "declares {limits} for each firing, and this firing gave {gave} along it: {how}"
    ))
}

const MORE: &str = "to let it put more, declare a higher at_most on the arc";
const LESS: &str = "to let it put less, declare a lower at_least on the arc, 0 for nothing";

// ----- a limit set while a firing is under way -------------------------------------

#[test]
fn a_most_set_lower_meanwhile_leaves_the_firing_the_amount_it_could_give() {
    let mut net = dissolving(from_few_to_load, 0.0, Some(5.0), Some(1.5));
    assert_eq!(net.launched_after(&[("load", 1.0)]), None);
    assert_eq!(net.water(), (1.5, 0.0));
    assert_eq!(net.launched_after(&[]), declares("0.0..1.0", "1.5", MORE));
}

#[test]
fn a_most_set_higher_meanwhile_lets_the_firing_put_no_more() {
    let mut net = dissolving(from_few_to_load, 0.0, Some(5.0), Some(2.5));
    assert_eq!(
        net.launched_after(&[("load", 3.0)]),
        began_with("0.0..2.0", "2.5", "above the at_most 2.0", "0.0..3.0")
    );
    assert_eq!(net.water(), (0.0, 0.0));
    assert_eq!(net.launched_after(&[]), None);
    assert_eq!(net.water(), (2.5, 0.0));
}

/// The failure's fields are the limits the firing began with.
#[test]
fn the_failure_gives_the_limits_the_firing_began_with() {
    let mut net = dissolving(from_few_to_load, 0.0, Some(5.0), Some(2.5));
    net.net.fire(net.dissolve).unwrap();
    net.net.set_param("load", 3.0).unwrap();
    let firing = net.net.launch(net.dissolve, Value::None).unwrap();
    let outcome = firing.outcome().expect("it ended");
    let failed = outcome.failure().expect("it failed");
    let refused: &AmountsRefused = failed.error.downcast_ref().expect("an amount refused");
    let fault = &refused.faults[0];
    let (least, most) = (AnyAmount::Real(0.0), Some(AnyAmount::Real(2.0)));
    assert_eq!((fault.at_least, fault.at_most), (least, most));
    assert_eq!(fault.gave, Some(AnyAmount::Real(2.5)));
}

#[test]
fn a_least_set_higher_meanwhile_leaves_the_firing_the_amount_it_could_give() {
    let mut net = dissolving(from_few_to_load, 0.0, Some(5.0), Some(0.5));
    assert_eq!(net.launched_after(&[("few", 1.0)]), None);
    assert_eq!(net.water(), (0.5, 0.0));
    assert_eq!(net.launched_after(&[]), declares("1.0..2.0", "0.5", LESS));
}

#[test]
fn a_least_set_lower_meanwhile_lets_the_firing_put_no_less() {
    let mut net = dissolving(from_few_to_load, 1.0, Some(5.0), Some(0.5));
    assert_eq!(
        net.launched_after(&[("few", 0.0)]),
        began_with("1.0..2.0", "0.5", "below the at_least 1.0", "0.0..2.0")
    );
    assert_eq!(net.launched_after(&[]), None);
}

#[test]
fn an_arc_left_out_puts_nothing_and_is_judged_by_the_least_the_firing_began_with() {
    let mut net = dissolving(from_few_to_load, 0.0, Some(5.0), None);
    assert_eq!(net.launched_after(&[("few", 1.0)]), None);
    assert_eq!(
        net.launched_after(&[("few", 0.0)]),
        began_with("1.0..2.0", "nothing", "below the at_least 1.0", "0.0..2.0")
    );
}

#[test]
fn a_limit_set_and_set_back_is_as_it_was() {
    let mut net = dissolving(from_few_to_load, 0.0, Some(5.0), Some(2.5));
    assert_eq!(
        net.launched_after(&[("load", 3.0), ("load", 2.0)]),
        declares("0.0..2.0", "2.5", MORE)
    );
}

#[test]
fn the_least_of_an_arc_with_no_most_is_that_of_the_first_moment() {
    let arc = |water: QuantityRef<f64>| water.put_by_function().at_least(few()).at_most_any();
    let mut net = dissolving(arc, 0.0, None, Some(0.5));
    assert_eq!(net.launched_after(&[("few", 1.0)]), None);
    assert_eq!(
        net.launched_after(&[("few", 0.25)]),
        began_with("1.0..any", "0.5", "below the at_least 1.0", "0.25..any")
    );
}

#[test]
fn an_amount_that_is_none_is_told_with_the_limits_the_firing_began_with() {
    for (gives, gave, why) in [
        (
            f64::NAN,
            "nan",
            "the amount is nan: a real number is finite",
        ),
        (-1.0, "-1.0", "an arc puts 0 or more"),
    ] {
        let mut net = dissolving(from_few_to_load, 0.0, Some(5.0), Some(gives));
        let said = format!(
            "declared 0.0..2.0 as this firing began, and this firing gave {gave} along it: {why}"
        );
        assert_eq!(net.launched_after(&[("load", 1.0)]), Some(said));
        assert_eq!(net.launched_after(&[]), declares("0.0..1.0", gave, why));
    }
}

#[test]
fn a_set_the_arc_cannot_have_is_refused_while_a_firing_is_under_way_and_changes_nothing() {
    let mut net = dissolving(from_few_to_load, 0.0, Some(5.0), Some(1.5));
    net.net.fire(net.dissolve).unwrap();
    for value in [0.0, 5.5] {
        assert!(net.net.set_param("load", value).is_err());
    }
    let stand = (net.net.param::<f64>("load"), net.net.param::<f64>("few"));
    assert_eq!((stand, net.water()), ((Some(&2.0), Some(&0.0)), (0.0, 2.0)));
    let launched = net.net.launch(net.dissolve, Value::None).unwrap();
    assert_eq!(ended(&launched), None);
}

/// Whole numbers go by the same.
#[test]
fn a_place_of_whole_numbers_does_the_same() {
    for (least, gives, set, said) in [
        (0_i64, 2, ("load", 1_i64), None),
        (0, 1, ("few", 2), None),
        (
            1,
            4,
            ("load", 5),
            began_with("1..3", "4", "above the at_most 3", "1..5"),
        ),
        (
            1,
            0,
            ("few", 0),
            began_with("1..3", "0", "below the at_least 1", "0..3"),
        ),
    ] {
        let mut b = NetBuilder::new();
        let water = b.quantitative_place::<i64>("Water");
        b.capacity(water, 6);
        b.param("load", 3_i64);
        b.param("few", least);
        let arc = water.put_by_function().at_least(few()).at_most(load());
        let dissolve = b
            .transition("Dissolve", (), (arc.named("dissolved"),), move || (gives,))
            .waits_for_launch()
            .inline()
            .id();
        let mut net = b.build().unwrap();
        net.fire(dissolve).unwrap();
        net.set_param(set.0, set.1).unwrap();
        assert_eq!(ended(&net.launch(dissolve, Value::None).unwrap()), said);
        let lands = if said.is_none() { gives } else { 0 };
        assert_eq!(net.level(water).amount, lands);
    }
}

// ----- on a thread, tried again, saved, and in a net inside -------------------------

#[test]
fn a_firing_launched_at_once_keeps_the_limits_of_its_launch() {
    let ((began, begun), (go, may_go)) = (mpsc::channel(), mpsc::channel());
    let may_go = Mutex::new(may_go);
    let gives = move || {
        began.send(()).unwrap();
        may_go.lock().unwrap().recv_timeout(PATIENCE).unwrap();
        Ok::<_, std::fmt::Error>((Some(1.5),))
    };
    let mut net = dissolving_as(from_few_to_load, 0.0, Some(5.0), gives, |_| ());
    let firing = net.net.fire(net.dissolve).unwrap().unwrap();
    begun.recv_timeout(PATIENCE).expect("the function runs");
    net.net.set_param("load", 1.0).unwrap();
    assert_eq!(net.water(), (0.0, 2.0));
    go.send(()).unwrap();
    net.net.wait(std::slice::from_ref(&firing)).unwrap();
    assert_eq!(ended(&firing), None);
    assert_eq!(net.water(), (1.5, 0.0));
}

#[test]
fn a_later_try_goes_by_the_limits_of_its_firing_s_first_moment() {
    let refused = began_with("0.0..2.0", "2.5", "above the at_most 2.0", "0.0..3.0");
    for (then, gives, said) in [(1.0, 1.5, None), (3.0, 2.5, refused)] {
        let tried = Arc::new(AtomicU32::new(0));
        let counted = Arc::clone(&tried);
        let failing_first = move || match counted.fetch_add(1, Ordering::SeqCst) {
            0 => Err(std::fmt::Error),
            _ => Ok((Some(gives),)),
        };
        let twice = |dissolve: &mut TransitionBuilder<'_>| {
            let wait = Timing::after(Duration::from_secs(1));
            dissolve.inline().tries(2).wait_between_tries(wait);
        };
        let mut net = dissolving_as(from_few_to_load, 0.0, Some(5.0), failing_first, twice);
        let firing = net.net.fire(net.dissolve).unwrap().unwrap();
        assert!(firing.is_between_tries());
        net.net.set_param("load", then).unwrap();
        assert_eq!(net.water(), (0.0, 2.0), "between tries it holds its room");
        net.net.advance().unwrap();
        net.net.catch_up().unwrap();
        assert_eq!((tried.load(Ordering::SeqCst), ended(&firing)), (2, said));
    }
}

/// A net of `Dissolve`, which gives 1.5, in a token and in a subnet place.
#[test]
fn a_net_inside_another_keeps_its_firing_s_limits_too() {
    let inside = || dissolving(from_few_to_load, 0.0, Some(5.0), Some(1.5));
    let mut b = NetBuilder::new();
    b.exposed();
    let yard = b.place_nested::<Net>("Yard");
    let mut net = b.build().unwrap();
    let token = net.put(yard, inside().net);
    let ended = net.nested_scope(yard.id(), token, |nets| {
        let inner = &mut *nets[0].1;
        let dissolve = inner.transition_named("Dissolve").unwrap();
        launched_after(inner, dissolve, &[("load", 1.0)])
    });
    assert_eq!(ended.unwrap(), None);

    let mut b = NetBuilder::new();
    b.exposed();
    let cellar = b.subnet_place("Vat", inside().net);
    let mut net = b.build().unwrap();
    let ended = net.subnet_scope(cellar.id(), |inner| {
        let dissolve = inner.transition_named("Dissolve").unwrap();
        launched_after(inner, dissolve, &[("load", 1.0)])
    });
    assert_eq!(ended.unwrap(), None);
}

/// The parameter is that of the net the transition is in.
#[test]
fn an_arc_on_a_port_goes_by_the_parameter_of_its_own_net() {
    let mut b = NetBuilder::new();
    b.exposed();
    let vat = dissolving(from_few_to_load, 0.0, Some(5.0), None);
    let vat = b.subnet_place("Vat", vat.net);
    let water: QuantityRef<f64> = b.quantitative_port_of(vat, "Water");
    b.param("load", 2.0);
    let arc = water.put_by_function().at_most(load()).named("dissolved");
    let dissolve = b
        .transition("Dissolve", (), (arc,), || (1.5,))
        .waits_for_launch()
        .inline()
        .id();
    let mut net = b.build().unwrap();
    assert_eq!(launched_after(&mut net, dissolve, &[("load", 1.0)]), None);
    assert_eq!(net.level(water).amount, 1.5);
}

/// A save has the parameter as it stands and no firing.
#[cfg(feature = "serde")]
#[test]
fn a_save_made_meanwhile_starts_its_next_firing_by_the_parameter_as_it_stands() {
    use petritype::{Params, Templates};
    let mut templates = Templates::new();
    templates.register("a vat a firing dissolves into", |_: &Params| {
        let vat = dissolving(from_few_to_load, 0.0, Some(5.0), Some(1.5));
        Ok::<_, std::fmt::Error>(vat.net)
    });
    let built = templates.build("a vat a firing dissolves into", &Params::new());
    let mut net = built.unwrap();
    let dissolve = net.transition_named("Dissolve").unwrap();
    net.fire(dissolve).unwrap();
    net.set_param("load", 1.0).unwrap();
    let mut back = templates.restore(net.to_json().unwrap()).unwrap();
    assert_eq!(ended(&net.launch(dissolve, Value::None).unwrap()), None);
    assert_eq!(back.param::<f64>("load"), Some(&1.0));
    let dissolve = back.transition_named("Dissolve").unwrap();
    assert_eq!(
        launched_after(&mut back, dissolve, &[]),
        declares("0.0..1.0", "1.5", MORE)
    );
}
