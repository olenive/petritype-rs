//! An arc that takes all tokens declares its limits, `at_least` and
//! `at_most`, each a whole number or a net parameter: what one firing moves
//! through it, and how a net or a parameter that contradicts them is refused
//! (`rules/arcs.md` 4 and 6).

use std::sync::{Arc, Mutex};

use petritype::{
    ArcKind, BindingBound, BindingFunction, BuildError, Command, Count, Does, Event, Filter, Guard,
    LeftBehind, Lent, Limit, Net, NetBuilder, NetError, Parameter, PassOn, PlaceRef, ReadArc,
    ResetArc, SurveyArc, TakeArc, TransitionBuilder, TransitionId,
};

#[cfg(feature = "serde")]
use petritype::{Params, Templates};

type Declare = fn(ResetArc<u32>) -> ResetArc<u32>;

/// What a net of `Load` is built with.
struct Loading {
    /// `Shelf` holds cases 1 to this many.
    cases: u32,
    /// The capacity of `Vans`, 0 for none.
    van: u32,
    /// The minimum of `Shelf`.
    minimum: u32,
    params: &'static [(&'static str, u32)],
}

const EIGHT: Loading = Loading {
    cases: 8,
    van: 0,
    minimum: 0,
    params: &[],
};

struct Loaded {
    net: Net,
    load: TransitionId,
    shelf: PlaceRef<u32>,
    vans: PlaceRef<u32>,
}

fn pass_on(cases: Vec<Lent<u32>>) -> Vec<PassOn<u32>> {
    cases.into_iter().map(Lent::pass_on).collect()
}

fn parameter(name: &str) -> Parameter {
    Parameter::named(name)
}

/// The places of a net of `Load`, its parameters given.
fn places(b: &mut NetBuilder, with: &Loading) -> (PlaceRef<u32>, PlaceRef<u32>) {
    let (shelf, vans) = (b.place::<u32>("Shelf"), b.place::<u32>("Vans"));
    #[cfg(feature = "serde")]
    {
        b.serializable(shelf);
        b.serializable(vans);
    }
    b.seed(shelf, 1..=with.cases);
    b.minimum(shelf, with.minimum);
    if with.van > 0 {
        b.capacity(vans, with.van);
    }
    for &(name, value) in with.params {
        b.param(name, value);
    }
    (shelf, vans)
}

/// `Load` takes the cases of `Shelf` along one arc of all, its limits as
/// `declare` gives them, and passes them on into `Vans`; `more` declares the
/// rest of it.
fn try_loading(
    with: &Loading,
    declare: Declare,
    more: impl FnOnce(&mut TransitionBuilder<'_>),
) -> Result<Loaded, BuildError> {
    let mut b = NetBuilder::new();
    let (shelf, vans) = places(&mut b, with);
    let mut load = b.transition(
        "Load",
        (declare(ResetArc::new(shelf)).named("cases"),),
        (vans.named("vans").passing_on("cases"),),
        |cases: Vec<Lent<u32>>| (pass_on(cases),),
    );
    load.inline();
    more(&mut load);
    let load = load.id();
    let mut net = b.build()?;
    net.record_events(true);
    Ok(Loaded {
        net,
        load,
        shelf,
        vans,
    })
}

fn loading(with: &Loading, declare: Declare) -> Loaded {
    try_loading(with, declare, |_| {}).expect("it builds")
}

impl Loaded {
    /// What stands on the shelf and in the vans once `Load` has fired.
    fn fire(&mut self) -> (Vec<u32>, Vec<u32>) {
        self.net.fire(self.load).expect("it can launch");
        self.standing()
    }

    fn standing(&self) -> (Vec<u32>, Vec<u32>) {
        (values(&self.net, self.shelf), values(&self.net, self.vans))
    }

    /// Whether `Load` is enabled, and its enabling degree.
    fn enabling(&self) -> (bool, u32) {
        enabling(&self.net, self.load)
    }
}

fn values(net: &Net, place: PlaceRef<u32>) -> Vec<u32> {
    net.tokens(place.id())
        .map(|(_, value)| *value.downcast_ref::<u32>().expect("a case"))
        .collect()
}

fn enabling(net: &Net, transition: TransitionId) -> (bool, u32) {
    let status = net.transition_status(transition).expect("its status");
    (status.enabled, status.enabling_degree)
}

fn refused(with: &Loading, declare: Declare) -> String {
    match try_loading(with, declare, |_| {}) {
        Err(refused) => refused.to_string(),
        Ok(_) => panic!("the net was built"),
    }
}

// ----- what may be declared ---------------------------------------------------

/// The kind of the arc `cases`, and its limits as declared.
fn declared(net: &Net) -> (ArcKind, Option<BindingBound>, Option<BindingBound>) {
    let (_, load) = net.transitions().next().expect("a transition");
    (
        load.inputs[0].1,
        load.at_least[0].clone(),
        load.at_most[0].clone(),
    )
}

fn takes_all(at_least: u32, at_most: Option<u32>) -> ArcKind {
    ArcKind {
        does: Does::Take,
        count: Count::All { at_least, at_most },
    }
}

#[test]
fn an_arc_that_takes_all_declares_a_least_and_a_most_each_a_number_or_a_net_parameter() {
    let number = |number| Some(BindingBound::Number(number));
    let named = |name: &str| Some(BindingBound::Parameter(name.to_owned()));
    let fixed = loading(&EIGHT, |arc| arc.at_least(2).at_most(5));
    let limits = (takes_all(2, Some(5)), number(2), number(5));
    assert_eq!(declared(&fixed.net), limits);
    let read = Loading {
        params: &[("few", 1), ("load", 3)],
        ..EIGHT
    };
    let read = loading(&read, |arc| {
        arc.at_least(parameter("few")).at_most(parameter("load"))
    });
    let limits = (takes_all(1, Some(3)), named("few"), named("load"));
    assert_eq!(declared(&read.net), limits, "the numbers as they stand");
    let copy = read.net.snapshot().expect("a copy");
    let (_, info) = copy.transitions().next().expect("a transition");
    assert_eq!(info.at_least, [named("few")]);
    assert_eq!(info.at_most, [named("load")]);
}

#[test]
fn by_default_the_least_is_0_and_there_is_no_most() {
    let plain = loading(&EIGHT, |arc| arc);
    let none = (takes_all(0, None), Some(BindingBound::Number(0)), None);
    assert_eq!(declared(&plain.net), none);
}

#[test]
fn limits_no_firing_could_keep_to_are_refused_when_the_net_is_built() {
    assert_eq!(
        refused(&EIGHT, |arc| arc.at_most(0)),
        "input arc \"cases\" of transition \"Load\" has at_most=0; a most is a number of tokens, \
         1 or more"
    );
    assert_eq!(
        refused(&EIGHT, |arc| arc.at_least(6).at_most(5)),
        "input arc \"cases\" of transition \"Load\" has at_least=6 above at_most=5, so nothing \
         could ever move"
    );
}

// ----- what one firing moves ----------------------------------------------------

#[test]
fn at_most_is_the_most_one_firing_moves_and_what_is_beyond_it_stays_in_the_place() {
    let mut net = loading(&EIGHT, |arc| arc.at_most(5));
    let oldest = (vec![6, 7, 8], vec![1, 2, 3, 4, 5]);
    assert_eq!(net.fire(), oldest, "the oldest first");
    let rest = (vec![], vec![1, 2, 3, 4, 5, 6, 7, 8]);
    assert_eq!(net.fire(), rest, "a most is no requirement");
}

#[test]
fn with_a_filter_the_oldest_it_accepts_are_taken() {
    let mut net = loading(&EIGHT, |arc| {
        arc.at_most(2)
            .filter(Filter::function("even", |case: &u32| case % 2 == 0))
    });
    assert_eq!(net.fire(), (vec![1, 3, 5, 6, 7, 8], vec![2, 4]));
}

#[test]
fn of_what_a_filter_over_all_returns_the_oldest_are_taken() {
    let mut net = loading(&EIGHT, |arc| {
        arc.at_most(2)
            .filter_all("newest_four", |cases| cases[cases.len() - 4..].to_vec())
    });
    assert_eq!(net.fire(), (vec![1, 2, 3, 4, 7, 8], vec![5, 6]));
}

#[test]
fn at_least_holds_the_transition_until_that_many_may_be_taken_beside_a_most() {
    for (cases, enabled) in [(1, false), (2, true), (3, true)] {
        let mut net = loading(&Loading { cases, ..EIGHT }, |arc| {
            arc.at_least(2).at_most(2)
        });
        assert_eq!(net.enabling(), (enabled, u32::from(enabled)));
        if enabled {
            assert_eq!(net.fire().1, [1, 2]);
        }
    }
}

const FEW_1_LOAD_3: Loading = Loading {
    params: &[("few", 1), ("load", 3)],
    ..EIGHT
};

fn both_read(arc: ResetArc<u32>) -> ResetArc<u32> {
    arc.at_least(parameter("few")).at_most(parameter("load"))
}

#[test]
fn a_limit_that_is_a_net_parameter_is_read_as_it_stands() {
    let mut net = loading(&FEW_1_LOAD_3, both_read);
    assert_eq!(net.fire(), (vec![4, 5, 6, 7, 8], vec![1, 2, 3]));
    net.net.set_param("load", 1_u32).unwrap();
    assert_eq!(net.fire().0, [5, 6, 7, 8]);
    net.net.set_param("load", 9_u32).unwrap();
    net.net.set_param("few", 5_u32).unwrap();
    assert_eq!(net.enabling(), (false, 0));
    net.net.set_param("few", 4_u32).unwrap();
    let kept = "what the net keeps of the transition is worked out again";
    assert_eq!(net.enabling(), (true, 1), "{kept}");
}

#[test]
fn the_smallest_of_the_most_the_minimum_and_the_room_is_taken() {
    let mut van = loading(&Loading { van: 3, ..EIGHT }, |arc| arc.at_most(5));
    assert_eq!(van.fire(), (vec![4, 5, 6, 7, 8], vec![1, 2, 3]));
    let six = Loading {
        minimum: 6,
        ..EIGHT
    };
    let mut kept = loading(&six, |arc| arc.at_most(5));
    assert_eq!(kept.fire(), (vec![3, 4, 5, 6, 7, 8], vec![1, 2]));
    let all = Loading {
        van: 3,
        minimum: 1,
        ..EIGHT
    };
    let mut most = loading(&all, |arc| arc.at_most(2));
    assert_eq!(most.fire(), (vec![3, 4, 5, 6, 7, 8], vec![1, 2]));
}

fn left_behind(net: &mut Net) -> Vec<LeftBehind> {
    let launched = net.drain_events().find_map(|event| match event {
        Event::Launched { left_behind, .. } => Some(left_behind),
        _ => None,
    });
    launched.expect("a launch")
}

#[test]
fn what_a_place_s_limit_left_behind_is_told_and_what_the_arc_s_own_most_left_is_not() {
    let mut own = loading(&EIGHT, |arc| arc.at_most(5));
    own.fire();
    assert_eq!(left_behind(&mut own.net), []);
    let mut van = loading(&Loading { van: 3, ..EIGHT }, |arc| arc.at_most(5));
    van.fire();
    let left = left_behind(&mut van.net);
    let told: Vec<_> = left
        .iter()
        .map(|left| (&*left.arc, left.left, &*left.name, left.limit))
        .collect();
    let two = "5 would have gone, and 3 did";
    assert_eq!(told, [("cases", 2, "Vans", Limit::Room)], "{two}");
    let mut under = loading(&Loading { van: 3, ..EIGHT }, |arc| arc.at_most(2));
    under.fire();
    let most = "the most is what held it, not the room";
    assert_eq!(left_behind(&mut under.net), [], "{most}");
}

/// A net of `Load` with one more arc on `Shelf`, `beside`, that its function
/// is handed too; what it was handed at each firing.
macro_rules! beside {
    ($with:expr, $cases:expr, |$shelf:ident| $beside:expr, |$given:ident: $of:ty| $read:expr) => {{
        let mut b = NetBuilder::new();
        let ($shelf, vans) = places(&mut b, &$with);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let noted = Arc::clone(&seen);
        let cases: ResetArc<u32> = $cases(ResetArc::new($shelf));
        let load = b
            .transition(
                "Load",
                (cases.named("cases"), $beside),
                (vans.named("vans").passing_on("cases"),),
                move |cases: Vec<Lent<u32>>, $given: $of| {
                    let took: Vec<u32> = cases.iter().map(|case| **case).collect();
                    noted.lock().unwrap().push((took, $read));
                    (pass_on(cases),)
                },
            )
            .inline()
            .id();
        let net = b.build().expect("it builds");
        let shelf = $shelf;
        (
            Loaded {
                net,
                load,
                shelf,
                vans,
            },
            seen,
        )
    }};
}

fn copied(tokens: &[&u32]) -> Vec<u32> {
    tokens.iter().map(|&&token| token).collect()
}

#[test]
fn a_survey_reads_what_is_beyond_the_most() {
    let four = Loading { cases: 4, ..EIGHT };
    let (mut net, seen) = beside!(
        four,
        |arc: ResetArc<u32>| arc.at_most(3),
        |shelf| SurveyArc::new(shelf).at_least(1).named("rest"),
        |rest: Vec<&u32>| copied(&rest)
    );
    net.fire();
    assert_eq!(*seen.lock().unwrap(), [(vec![1, 2, 3], vec![4])]);
    let last = "the last case goes along the arc of all, and the survey needs one";
    assert_eq!(net.enabling(), (false, 0), "{last}");
}

/// The survey wants case 2. With 1 along `one` the arc of all takes 2; with
/// 3 it takes 1.
#[test]
fn a_survey_that_lacks_what_the_most_took_sends_the_search_back_to_an_arc_of_a_number() {
    let mut b = NetBuilder::new();
    let (shelf, vans) = places(&mut b, &Loading { cases: 3, ..EIGHT });
    let second = Filter::function("second", |case: &u32| *case == 2);
    let load = b
        .transition(
            "Load",
            (
                ResetArc::new(shelf).at_most(1).named("cases"),
                TakeArc::new(shelf).named("one"),
                SurveyArc::new(shelf)
                    .at_least(1)
                    .filter(second)
                    .named("rest"),
            ),
            (vans.named("vans").passing_on("cases"),),
            |cases: Vec<Lent<u32>>, one: Lent<u32>, rest: Vec<&u32>| {
                assert_eq!((*one, copied(&rest)), (3, vec![2]));
                (pass_on(cases),)
            },
        )
        .inline()
        .id();
    let net = b.build().expect("it builds");
    let mut net = Loaded {
        net,
        load,
        shelf,
        vans,
    };
    assert_eq!(net.fire(), (vec![2], vec![1]));
}

#[test]
fn an_arc_of_a_number_beside_it_chooses_first() {
    let five = Loading { cases: 5, ..EIGHT };
    let (mut net, _) = beside!(
        five,
        |arc: ResetArc<u32>| arc.at_most(3),
        |shelf| TakeArc::new(shelf).named("one"),
        |one: Lent<u32>| *one
    );
    assert_eq!(net.fire(), (vec![5], vec![2, 3, 4]));
}

/// `Look` reads case `number` of `shelf`, and holds it: its firing waits for
/// its launch.
fn look(b: &mut NetBuilder, shelf: PlaceRef<u32>, number: u32) -> TransitionId {
    let of = Filter::function(format!("is_{number}"), move |case: &u32| *case == number);
    let case = ReadArc::new(shelf).filter(of).named("case");
    b.transition("Look", (case,), (), |_: &u32| ())
        .waits_for_launch()
        .id()
}

#[test]
fn only_a_token_it_would_take_in_use_makes_it_wait() {
    for (number, free) in [(3, true), (2, false)] {
        let mut b = NetBuilder::new();
        let (shelf, vans) = places(&mut b, &Loading { cases: 3, ..EIGHT });
        let look = look(&mut b, shelf, number);
        let load = b
            .transition(
                "Load",
                (ResetArc::new(shelf).at_most(2).named("cases"),),
                (vans.named("vans").passing_on("cases"),),
                |cases: Vec<Lent<u32>>| (pass_on(cases),),
            )
            .id();
        let mut net = b.build().expect("it builds");
        net.fire(look).expect("it can launch");
        let told = (true, u32::from(free));
        assert_eq!(enabling(&net, load), told, "case {number} is being read");
    }
}

/// Case 3 is being read. With case 1 along `one` the arc of all would take 2
/// and 3; with case 3 passed over nothing older is left to it, so the search
/// goes back: 4 along `one` leaves 1 and 2.
#[test]
fn an_arc_before_it_that_can_leave_it_an_older_token_in_place_of_one_in_use_is_tried_again() {
    let mut b = NetBuilder::new();
    let (shelf, vans) = places(&mut b, &Loading { cases: 4, ..EIGHT });
    let look = look(&mut b, shelf, 3);
    let load = b
        .transition(
            "Load",
            (
                TakeArc::new(shelf).named("one"),
                ResetArc::new(shelf).at_least(2).at_most(2).named("cases"),
            ),
            (vans.named("vans").passing_on("cases"),),
            |_: Lent<u32>, cases: Vec<Lent<u32>>| (pass_on(cases),),
        )
        .inline()
        .id();
    let mut net = b.build().expect("it builds");
    net.fire(look).expect("it can launch");
    assert_eq!(enabling(&net, load), (true, 1));
    net.fire(load).expect("it can launch");
    assert_eq!(
        (values(&net, shelf), values(&net, vans)),
        (vec![3], vec![1, 2])
    );
}

#[test]
fn a_guard_is_asked_of_what_the_most_leaves() {
    let four = || Guard::function("four", ("cases",), |cases: &[&u32]| cases.len() == 4);
    for (declare, enabled) in [
        ((|arc| arc.at_most(4)) as Declare, true),
        (|arc| arc.at_most(5), false),
    ] {
        let guarded = |load: &mut TransitionBuilder<'_>| {
            load.guard(four());
        };
        let net = try_loading(&EIGHT, declare, guarded).expect("it builds");
        assert_eq!(net.enabling(), (enabled, u32::from(enabled)));
    }
}

#[test]
fn the_enabling_degree_counts_firings_of_no_more_than_the_most() {
    for (declare, degree) in [
        ((|arc| arc.at_least(1).at_most(3)) as Declare, 3),
        (|arc| arc.at_least(3).at_most(3), 2),
    ] {
        let nine = |load: &mut TransitionBuilder<'_>| {
            load.auto_concurrency(9);
        };
        let net = try_loading(&EIGHT, declare, nine).expect("it builds");
        assert_eq!(net.enabling(), (true, degree), "3, 3 and 2; or 3 and 3");
    }
}

#[test]
fn a_run_moves_all_there_is_no_more_than_the_most_at_a_time() {
    let mut net = loading(&EIGHT, |arc| arc.at_least(1).at_most(3));
    while !net.net.step().expect("it steps").is_empty() {}
    let moved: Vec<usize> = net
        .net
        .drain_events()
        .filter_map(|event| match event {
            Event::Launched { tokens, .. } => Some(tokens.map_or(0, |tokens| tokens.len())),
            _ => None,
        })
        .collect();
    assert_eq!(moved, [3, 3, 2]);
}

// ----- a net and a parameter that contradict the limits ---------------------------

#[test]
fn a_net_whose_limits_cannot_be_is_refused_when_it_is_built() {
    let said = "input arc \"cases\" of transition \"Load\"";
    let with = |params| Loading { params, ..EIGHT };
    let none = |limit: &str, name: &str| {
        format!(
            "{said} reads its {limit} from parameter \"{name}\", which is no parameter of the net"
        )
    };
    assert_eq!(
        refused(&with(&[("few", 1)]), both_read),
        none("at_most", "load")
    );
    assert_eq!(
        refused(&with(&[]), both_read),
        format!(
            "{}; also, {}",
            none("at_least", "few"),
            none("at_most", "load")
        )
    );
    assert_eq!(
        refused(&with(&[("few", 1), ("load", 0)]), both_read),
        format!(
            "{said} reads its at_most from parameter \"load\", which holds 0; an at_most is a \
             whole number, 1 or more"
        )
    );
    let above =
        format!("{said} has an at_least of 3 above its at_most of 2, so nothing could ever move");
    assert_eq!(refused(&with(&[("few", 3), ("load", 2)]), both_read), above);
    let half = |arc: ResetArc<u32>| arc.at_least(3).at_most(parameter("load"));
    assert_eq!(refused(&with(&[("load", 2)]), half), above);
}

#[test]
fn a_parameter_that_holds_no_whole_number_is_refused_when_the_net_is_built() {
    let mut b = NetBuilder::new();
    let shelf = b.place::<u32>("Shelf");
    b.param("load", 2.5_f64);
    let cases = ResetArc::new(shelf).at_most(parameter("load"));
    b.transition("Load", (cases.named("cases"),), (), |_: Vec<Lent<u32>>| ());
    assert_eq!(
        b.build().map(|_| ()).unwrap_err().to_string(),
        "input arc \"cases\" of transition \"Load\" reads its at_most from parameter \"load\", \
         of type `f64`; an at_most is a whole number, 1 or more, of type `u32`"
    );
}

const FEW_2_LOAD_5: Loading = Loading {
    params: &[("few", 2), ("load", 5)],
    ..EIGHT
};

fn param(net: &Net, name: &str) -> u32 {
    *net.param::<u32>(name).expect("a parameter")
}

#[test]
fn setting_a_parameter_that_would_put_a_least_above_a_most_is_refused_and_changes_nothing() {
    let mut net = loading(&FEW_2_LOAD_5, both_read);
    let broken = net.net.set_param("load", 1_u32).unwrap_err();
    assert_eq!(
        broken.to_string(),
        "parameter \"load\" is refused: input arc \"cases\" of transition \"Load\" has an at_least \
         of 2 above its at_most of 1, so nothing could ever move"
    );
    let load = net.load;
    assert!(matches!(
        &broken,
        NetError::ParamBreaksLimits { name, transition, .. }
            if name == "load" && *transition == load
    ));
    assert_eq!(param(&net.net, "load"), 5);
    assert_eq!(net.fire().1, [1, 2, 3, 4, 5]);
    net.net.set_param("load", 2_u32).unwrap();
    assert_eq!(param(&net.net, "load"), 2);
}

#[test]
fn every_reason_a_parameter_is_refused_for_is_told() {
    let mut b = NetBuilder::new();
    let [a, c, d] = ["A", "B", "C"].map(|name| b.place::<u32>(name));
    b.param("n", 5_u32);
    let n = || parameter("n");
    b.transition(
        "T",
        (
            ResetArc::new(a).at_least(3).at_most(n()).named("a"),
            ResetArc::new(c).at_least(2).at_most(n()).named("b"),
            ResetArc::new(d).at_most(9).named("c"),
        ),
        (),
        |_: Vec<Lent<u32>>, _: Vec<Lent<u32>>, _: Vec<Lent<u32>>| (),
    );
    let mut net = b.build().expect("it builds");
    let refused = net.set_param("n", 1_u32).unwrap_err();
    let said = refused.to_string();
    for (arc, least) in [("a", 3), ("b", 2)] {
        let why = format!(
            "input arc \"{arc}\" of transition \"T\" has an at_least of {least} above its at_most of 1"
        );
        assert!(said.contains(&why), "{said}");
    }
    assert_eq!(refused.reasons().count(), 2);
    assert_eq!(param(&net, "n"), 5);
    let refused = net.set_param("n", 0_u32).unwrap_err().to_string();
    let why = "which holds 0; an at_most is a whole number, 1 or more";
    assert!(refused.contains(why), "{refused}");
}

#[test]
fn a_command_and_a_net_inside_are_refused_alike() {
    let above = "above its at_most of 1";
    let mut net = loading(&FEW_2_LOAD_5, both_read).net;
    let refused = net.apply(Command::set_param("load", 1_u32)).unwrap_err();
    assert!(refused.to_string().contains(above), "{refused}");
    assert_eq!(param(&net, "load"), 5);
    let mut b = NetBuilder::new();
    let depot = b.subnet_place("Depot", net);
    let mut outer = b.build().expect("it builds");
    let refused = outer
        .subnet_scope(depot.id(), |depot| depot.set_param("load", 1_u32))
        .expect("a subnet")
        .unwrap_err();
    assert!(refused.to_string().contains(above), "{refused}");
}

#[cfg(feature = "serde")]
fn templates() -> Templates {
    let mut templates = Templates::new();
    templates.register("loading", |_: &Params| {
        Ok::<_, BuildError>(try_loading(&FEW_2_LOAD_5, both_read, |_| {})?.net)
    });
    templates
}

/// The net of `Load` in a subnet place `Depot`.
#[cfg(feature = "serde")]
fn yard() -> Net {
    let templates = templates();
    let mut b = NetBuilder::new();
    b.templates(&templates);
    let inner = templates.build("loading", &Params::new()).expect("a net");
    b.subnet_place("Depot", inner);
    b.build().expect("it builds")
}

/// The parameters of the net in `Depot`, and what is read of `Load` there.
#[cfg(feature = "serde")]
fn depot(net: &Net) -> ((u32, u32), (bool, u32)) {
    let depot = net.place_named("Depot").expect("a place");
    let inner = net.subnet(depot).expect("a subnet");
    let load = inner.transition_named("Load").expect("a transition");
    (
        (param(inner, "few"), param(inner, "load")),
        enabling(inner, load),
    )
}

#[cfg(feature = "serde")]
#[test]
fn a_load_is_judged_by_all_its_parameters_together() {
    let (mut net, mut other) = (yard(), yard());
    // One set otherwise than it was built saves both.
    let place = other.place_named("Depot").expect("a place");
    let set = other.subnet_scope(place, |depot| {
        depot.set_param("load", 9_u32)?;
        depot.set_param("few", 7_u32)
    });
    set.expect("a subnet").expect("both fit");
    let saved = serde_json::to_value(other.export_marking().expect("it saves")).unwrap();
    let with = |few: serde_json::Value, load: u32| -> petritype::Marking {
        let mut saved = saved.clone();
        saved["Depot"][0]["params"]["few"] = few;
        saved["Depot"][0]["params"]["load"] = load.into();
        serde_json::from_value(saved).expect("a marking")
    };
    net.import_marking(&with(7.into(), 9)).expect("it loads");
    assert_eq!(depot(&net), ((7, 9), (true, 1)));
    let refused = net.import_marking(&with(7.into(), 6)).unwrap_err();
    let refused = refused.to_string();
    let above = "has an at_least of 7 above its at_most of 6";
    assert!(refused.contains(above), "{refused}");
    assert_eq!(depot(&net), ((7, 9), (true, 1)));
    let refused = net.import_marking(&with("seven".into(), 6)).unwrap_err();
    let refused = refused.to_string();
    let its_kind = "its kind alone is told";
    assert!(refused.contains("few"), "{refused}");
    assert!(!refused.contains("at_least"), "{its_kind}: {refused}");
    net.import_marking(&with(9.into(), 9)).expect("it loads");
    let nine = "nine cases there are not: the least loaded is read";
    assert_eq!(depot(&net), ((9, 9), (false, 0)), "{nine}");
}

#[cfg(feature = "serde")]
#[test]
fn a_net_restored_is_judged_alike() {
    let mut net = templates().build("loading", &Params::new()).expect("a net");
    net.set_param("load", 4_u32).expect("it fits");
    let mut saved = net.to_json().expect("it saves");
    saved["params"]["load"] = 1.into();
    let refused = templates().restore(saved).map(|_| ()).unwrap_err();
    let refused = refused.to_string();
    let above = "has an at_least of 2 above its at_most of 1";
    assert!(refused.contains(above), "{refused}");
}

/// A net made again from the limits another net holds now reads them too.
#[cfg(feature = "serde")]
#[test]
fn a_duplicate_reads_the_limits_as_the_original_holds_them() {
    let mut net = templates().build("loading", &Params::new()).expect("a net");
    net.set_param("load", 2_u32).unwrap();
    let mut copy = net.duplicate().expect("a copy");
    let load = copy.transition_named("Load").unwrap();
    copy.fire(load).unwrap();
    let vans = copy.place_named("Vans").unwrap();
    assert_eq!((copy.count(vans), param(&copy, "load")), (2, 2));
}

/// A capacity below a fixed least could never be met; a parameter may be set
/// to one that can.
#[test]
fn a_limit_that_is_a_parameter_is_not_judged_against_a_capacity_when_the_net_is_built() {
    let three = Loading { van: 3, ..EIGHT };
    let never = refused(&three, |arc| arc.at_least(4));
    assert!(never.contains("could never be enabled"), "{never}");
    let four = Loading {
        params: &[("few", 4)],
        ..three
    };
    let mut net = loading(&four, |arc| arc.at_least(parameter("few")));
    assert_eq!(net.enabling(), (false, 0));
    let held = net.net.fire(net.load).unwrap_err().to_string();
    let room = "no room in place \"Vans\": it has room for 3 and the firing needs 4";
    assert!(held.contains(room), "{held}");
    net.net.set_param("few", 3_u32).unwrap();
    assert_eq!(net.enabling(), (true, 1));
}

/// `Vans` has room for 4. The arc of all `spares` counts there at its least, a
/// parameter.
#[test]
fn the_room_beside_another_arc_follows_the_parameter_that_is_its_least() {
    for (few, taken) in [(1_u32, vec![1, 2, 3, 6]), (3, vec![1, 6, 7, 8])] {
        let mut b = NetBuilder::new();
        let (shelf, vans) = places(
            &mut b,
            &Loading {
                cases: 5,
                van: 4,
                minimum: 0,
                params: &[("few", 1)],
            },
        );
        let spares = b.place::<u32>("Spares");
        b.seed(spares, [6, 7, 8]);
        let load = b
            .transition(
                "Load",
                (
                    ResetArc::new(shelf).named("cases"),
                    ResetArc::new(spares)
                        .at_least(parameter("few"))
                        .named("spares"),
                ),
                (
                    vans.named("vans").passing_on("cases"),
                    vans.named("more").passing_on("spares"),
                ),
                |cases: Vec<Lent<u32>>, spares: Vec<Lent<u32>>| (pass_on(cases), pass_on(spares)),
            )
            .binding_function(BindingFunction::as_much_as_fits("cases"))
            .inline()
            .id();
        let mut net = b.build().expect("it builds");
        net.set_param("few", few).expect("a least");
        net.fire(load).expect("it can launch");
        assert_eq!(values(&net, vans), taken);
    }
}

/// Beside a binding function that decides another arc, an arc left to the
/// default keeps to its own most, and tells what the room left behind alone.
#[test]
fn an_arc_left_to_the_default_keeps_to_its_own_most_beside_a_function() {
    for (van, taken, left) in [(9, 3, None), (4, 2, Some(1))] {
        let mut b = NetBuilder::new();
        let (shelf, vans) = places(
            &mut b,
            &Loading {
                cases: 2,
                van,
                ..EIGHT
            },
        );
        let spares = b.place::<u32>("Spares");
        b.seed(spares, [11, 12, 13, 14]);
        let load = b
            .transition(
                "Load",
                (
                    ResetArc::new(shelf).named("cases"),
                    ResetArc::new(spares).at_most(3).named("spares"),
                ),
                (
                    vans.named("vans").passing_on("cases"),
                    vans.named("more").passing_on("spares"),
                ),
                |cases: Vec<Lent<u32>>, spares: Vec<Lent<u32>>| (pass_on(cases), pass_on(spares)),
            )
            .binding_function(BindingFunction::as_much_as_fits("cases"))
            .inline()
            .id();
        let mut net = b.build().expect("it builds");
        net.record_events(true);
        net.fire(load).expect("it can launch");
        assert_eq!(values(&net, spares).len(), 4 - taken, "capacity {van}");
        let told = left_behind(&mut net).first().map(|left| left.left);
        assert_eq!(told, left, "capacity {van}");
    }
}

// ----- its name and the checks that read it ----------------------------------------

#[test]
fn two_arcs_left_to_the_default_that_share_a_room_are_named_for_what_they_are() {
    let mut b = NetBuilder::new();
    let (shelf, vans) = places(&mut b, &Loading { van: 4, ..EIGHT });
    let spares = b.place::<u32>("Spares");
    b.transition(
        "Load",
        (
            ResetArc::new(shelf).at_most(2).named("cases"),
            ResetArc::new(spares).named("spares"),
        ),
        (
            vans.named("vans").passing_on("cases"),
            vans.named("more").passing_on("spares"),
        ),
        |cases: Vec<Lent<u32>>, spares: Vec<Lent<u32>>| (pass_on(cases), pass_on(spares)),
    );
    let refused = b.build().map(|_| ()).unwrap_err().to_string();
    let said = "transition \"Load\" leaves input arc \"cases\" and reset arc \"spares\" to the \
                default, and output arcs into";
    assert!(refused.contains(said), "{refused}");
}

/// Two arcs that take all on one place are refused as two reset arcs are,
/// whether or not one has a most.
#[test]
fn two_arcs_that_take_all_on_one_place_are_still_refused_where_one_has_a_most() {
    let mut b = NetBuilder::new();
    let shelf = b.place::<u32>("Shelf");
    b.transition(
        "Load",
        (
            ResetArc::new(shelf).at_most(2).named("cases"),
            ResetArc::new(shelf).named("others"),
        ),
        (),
        |_: Vec<Lent<u32>>, _: Vec<Lent<u32>>| (),
    );
    let refused = b.build().map(|_| ()).unwrap_err();
    assert!(
        matches!(&refused, BuildError::ArcCannotSharePlace { place, .. } if place == "Shelf"),
        "{refused}"
    );
}

#[test]
fn a_least_that_is_a_parameter_counts_as_it_stands_where_the_net_is_asked_whether_it_ends() {
    for (few, a_source) in [(0_u32, true), (1, false)] {
        let mut b = NetBuilder::new();
        let shelf = b.place::<u32>("Shelf");
        b.param("few", few);
        let cases = ResetArc::new(shelf).at_least(parameter("few"));
        b.transition("Load", (cases.named("cases"),), (), |_: Vec<Lent<u32>>| ());
        b.assert_no_source_transitions();
        assert_eq!(b.build().is_err(), a_source, "a least of {few}");
    }
}
