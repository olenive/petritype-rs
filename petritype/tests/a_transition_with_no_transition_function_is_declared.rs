//! What a transition with no transition function may declare: what goes with a
//! function does not compile on it (`tests/ui`), and as the net is built it is
//! refused where it moves no amount or an arc of it declares a reach, telling
//! every reason at once.

use std::time::Duration;

use petritype::{
    BuildError, Guard, InhibitorArc, Nested, Net, NetBuilder, ReadArc, Runs, SurveyArc, TakeArc,
    Timing,
};

#[derive(Debug)]
struct Van {
    net: Net,
}

impl Nested for Van {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![("van", &self.net)]
    }

    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        vec![("van", &mut self.net)]
    }
}

fn refusal(b: NetBuilder) -> String {
    let refused = b.build().expect_err("it is refused");
    assert!(
        matches!(refused, BuildError::AmountArcsRefused { .. }),
        "{refused:?}"
    );
    refused.to_string()
}

const MOVES_NONE: &str = "transition \"Pump\" has no transition function, and none of its arcs \
                          takes or puts an amount: only one that moves an amount may have none";

#[test]
fn every_reason_is_told_at_once() {
    let mut b = NetBuilder::new();
    let vans = b.place_nested::<Van>("Vans");
    let trucks = b.place_nested::<Van>("Trucks");
    b.transition_no_function("Pump")
        .input_arc(TakeArc::new(vans).reaching(["Boot"]).named("van"))
        .input_arc(TakeArc::new(trucks).reaching(["Bed"]).named("truck"));
    let well = b.quantitative_place::<i64>("Well");
    b.transition_no_function("Drain")
        .amount_arc(well.take(0).named("water"));
    let reach = |arc: &str, place: &str| {
        format!(
            "input arc {arc:?} of transition \"Pump\" on place {place:?} declares a reach, and the \
             transition has no transition function to change a net it takes"
        )
    };
    assert_eq!(
        refusal(b).split("; also, ").collect::<Vec<_>>(),
        [
            MOVES_NONE.to_owned(),
            reach("van", "Vans"),
            reach("truck", "Trucks"),
            "input arc \"water\" of transition \"Drain\" on place \"Well\": the amount is 0: an arc \
             moves more than 0"
                .to_owned(),
        ]
    );
}

#[test]
fn reading_an_amount_moves_none() {
    let mut b = NetBuilder::new();
    let well = b.quantitative_place::<i64>("Well");
    let butt = b.quantitative_place::<i64>("Butt");
    let orders = b.place::<String>("Orders");
    b.transition_no_function("Pump")
        .input_arc(TakeArc::new(orders).named("order"))
        .amount_arc(well.read(1).named("gauge"))
        .amount_arc(well.survey().named("rest"))
        .amount_arc(butt.inhibit_from(3).named("full"));
    assert_eq!(refusal(b), MOVES_NONE);
    // A net with no quantitative place at all is refused alike.
    let mut b = NetBuilder::new();
    b.transition_no_function("Pump");
    assert_eq!(refusal(b), MOVES_NONE);
}

#[test]
fn what_it_waits_for_when_it_fires_and_which_fires_first_are_its_own_to_declare() {
    let mut b = NetBuilder::new();
    let well = b.quantitative_place::<i64>("Well");
    let orders = b.place::<u32>("Orders");
    let alarms = b.place::<u32>("Alarms");
    let garden = b.group("Garden");
    let pump = b
        .transition_no_function("Pump")
        .input_arc(TakeArc::new(orders).list_of(2).named("orders"))
        .input_arc(SurveyArc::new(alarms).named("alarms"))
        .inhibitor(InhibitorArc::new(alarms).count(3).named("many"))
        .input_arc(ReadArc::new(orders).named("next"))
        .amount_arc(well.take(1).named("water"))
        .guard(Guard::function("small", ("next",), |next: &u32| *next < 9))
        .priority(2.0)
        .group(garden)
        .timing(Timing::after(Duration::from_secs(60)))
        .auto_concurrency(3)
        .waits_for_launch()
        .id();
    let net = b.build().expect("each is its own to declare");
    let (_, info) = net.transitions().find(|(id, _)| *id == pump).unwrap();
    assert_eq!(info.input_names, ["orders", "alarms", "many", "next"]);
    assert_eq!((info.runs, info.tries, info.per_thread), (Runs::None, 1, 1));
    assert!(info.waits_for_launch && !info.switched_off_when_failed);
    assert!(info.wait_between_tries.is_none() && info.net_time_deadline.is_none());
}

#[test]
fn a_batch_transition_with_none_is_refused_as_any_that_moves_an_amount() {
    let mut b = NetBuilder::new();
    let well = b.quantitative_place::<i64>("Well");
    b.transition_no_function("Pump")
        .amount_arc(well.take(1).named("water"))
        .batch();
    assert_eq!(
        refusal(b),
        "transition \"Pump\" fires in batches, but input arc \"water\" moves an amount; an amount \
         on a batch transition is not built yet"
    );
}

#[test]
fn a_net_whose_only_transitions_have_no_function_declares_no_wait_between_tries() {
    let hour = || Timing::after(Duration::from_secs(3600));
    let mut b = NetBuilder::new();
    let well = b.quantitative_place::<i64>("Well");
    b.transition_no_function("Pump")
        .amount_arc(well.take(1).named("water"));
    b.tries(3).wait_between_tries(hour());
    assert!(matches!(
        b.build(),
        Err(BuildError::WaitWithoutTries { transition: None })
    ));
}

#[test]
fn what_the_net_sets_for_its_transitions_says_nothing_of_one() {
    let mut b = NetBuilder::new();
    let well = b.quantitative_place::<i64>("Well");
    let pump = b
        .transition_no_function("Pump")
        .amount_arc(well.take(1).named("water"))
        .id();
    let drain = b
        .transition("Drain", (), (), || ())
        .amount_arc(well.take(1).named("water"))
        .id();
    b.tries(3)
        .wait_between_tries(Timing::after(Duration::from_secs(1)))
        .switched_off_when_failed(true)
        .real_time_limit(Duration::from_secs(5));
    let net = b.build().unwrap();
    let set = |transition| {
        let (_, info) = net.transitions().find(|(id, _)| *id == transition).unwrap();
        (
            info.tries,
            info.wait_between_tries.is_some(),
            info.switched_off_when_failed,
            info.real_time_limit,
        )
    };
    assert_eq!(set(pump), (1, false, false, Duration::MAX));
    assert_eq!(set(drain), (3, true, true, Duration::from_secs(5)));
}
