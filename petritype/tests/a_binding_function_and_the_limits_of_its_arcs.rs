//! A binding function and the limits of the arcs it decides, `at_least` and
//! `at_most`: its answer is judged by them and never changed, it is handed
//! them, a standard one keeps within them, and `cut_to_limits` cuts a
//! designer's answer down to them (`rules/enabling.md` 18, 19, 22, 23).

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use petritype::{
    BindingFunction, BindingFunctionInfo, Candidates, Lent, Level, Net, NetBuilder, NetError,
    NotEnabledReason, Parameter, PassOn, PlaceRef, ResetArc, TakeArc, TransitionId,
    TransitionStatus,
};

type Declare = fn(ResetArc<u32>) -> ResetArc<u32>;

/// `Load` takes cases from `Shelf` and crates from `Yard`, all along each arc
/// within its limits, and passes them on into `Vans` and `Carts`.
struct Loading {
    /// `Shelf` holds cases 1 to this many.
    cases: u32,
    /// The capacity of `Vans`, 0 for none.
    van: u32,
    /// The minimum of `Shelf`, and of `Yard`.
    minimums: (u32, u32),
    params: &'static [(&'static str, u32)],
    /// The limits of the arc `cases`, and of the arc `crates`.
    limits: (Declare, Declare),
}

const LOADING: Loading = Loading {
    cases: 8,
    van: 0,
    minimums: (0, 0),
    params: &[],
    limits: (|arc| arc, |arc| arc),
};

struct Loaded {
    net: Net,
    load: TransitionId,
    shelf: PlaceRef<u32>,
    vans: PlaceRef<u32>,
    carts: PlaceRef<u32>,
}

fn pass_on(tokens: Vec<Lent<u32>>) -> Vec<PassOn<u32>> {
    tokens.into_iter().map(Lent::pass_on).collect()
}

fn values(net: &Net, place: PlaceRef<u32>) -> Vec<u32> {
    net.tokens(place.id())
        .map(|(_, value)| *value.downcast_ref::<u32>().expect("a case"))
        .collect()
}

fn loading(with: &Loading, binding: BindingFunction) -> Loaded {
    let mut b = NetBuilder::new();
    let [shelf, yard, vans, carts] =
        ["Shelf", "Yard", "Vans", "Carts"].map(|name| b.place::<u32>(name));
    b.seed(shelf, 1..=with.cases);
    b.seed(yard, 11..15);
    b.minimum(shelf, with.minimums.0);
    b.minimum(yard, with.minimums.1);
    if with.van > 0 {
        b.capacity(vans, with.van);
    }
    for &(name, value) in with.params {
        b.param(name, value);
    }
    let (cases, crates) = with.limits;
    let load = b
        .transition(
            "Load",
            (
                cases(ResetArc::new(shelf)).named("cases"),
                crates(ResetArc::new(yard)).named("crates"),
            ),
            (
                vans.named("vans").passing_on("cases"),
                carts.named("carts").passing_on("crates"),
            ),
            |cases: Vec<Lent<u32>>, crates: Vec<Lent<u32>>| (pass_on(cases), pass_on(crates)),
        )
        .binding_function(binding)
        .inline()
        .id();
    let net = b.build().expect("it builds");
    Loaded {
        net,
        load,
        shelf,
        vans,
        carts,
    }
}

impl Loaded {
    fn status(&self) -> TransitionStatus {
        self.net.transition_status(self.load).expect("its status")
    }

    /// What holds it back, as a refusal and a status alike tell it: the limit,
    /// the arc and the place.
    fn held_back(&self) -> Option<(&'static str, String, String)> {
        let status = self.status();
        assert!(!status.binding_failed);
        match status.held_back? {
            NotEnabledReason::AtMost { arc, name, .. } => Some(("at_most", arc, name)),
            NotEnabledReason::KeepsMinimum { arc, name, .. } => Some(("minimum", arc, name)),
            NotEnabledReason::NoRoom { arc, name, .. } => Some(("room", arc, name)),
            other => panic!("another reason: {other:?}"),
        }
    }

    /// What `times` firings moved into `Vans` and `Carts`.
    fn fired(&mut self, times: u32) -> (Vec<u32>, Vec<u32>) {
        for _ in 0..times {
            self.net.fire(self.load).expect("it can launch");
        }
        (values(&self.net, self.vans), values(&self.net, self.carts))
    }

    /// Nothing can move, and no limit is said to hold it back.
    fn no_binding(&self) {
        let status = self.status();
        assert!(!status.enabled && !status.binding_failed);
        assert_eq!(status.held_back, None);
    }
}

fn at(limit: &'static str, arc: &str, place: &str) -> Option<(&'static str, String, String)> {
    Some((limit, arc.to_owned(), place.to_owned()))
}

type OneList<'a> = Option<(Vec<&'a u32>,)>;
type TwoLists<'a> = Option<(Vec<&'a u32>, Vec<&'a u32>)>;

fn every(cases: Candidates<'_, u32>) -> OneList<'_> {
    Some((cases.to_vec(),))
}

fn heaviest_first(cases: Candidates<'_, u32>) -> OneList<'_> {
    let mut cases = cases.to_vec();
    cases.sort_unstable_by(|one, other| other.cmp(one));
    Some((cases,))
}

/// A closure as a binding function of the arc `cases` alone: the signature
/// ties what it answers to what it is handed.
fn of_cases<F>(f: F) -> F
where
    F: for<'a> Fn(Candidates<'a, u32>) -> OneList<'a>,
{
    f
}

/// The same of the arcs `cases` and `crates`.
fn of_both<F>(f: F) -> F
where
    F: for<'a> Fn(Candidates<'a, u32>, Candidates<'a, u32>) -> TwoLists<'a>,
{
    f
}

const CASES: (&str,) = ("cases",);
const BOTH: (&str, &str) = ("cases", "crates");

fn deciding_every() -> BindingFunction {
    BindingFunction::function("every", CASES, CASES, every)
}

// ----- its answer is judged, never changed ------------------------------------------

#[test]
fn an_answer_above_at_most_holds_the_transition_back_and_the_state_says_which_limit_holds_it() {
    let six = Loading {
        cases: 6,
        limits: (|arc| arc.at_most(5), |arc| arc),
        ..LOADING
    };
    let mut net = loading(&six, deciding_every());
    let status = net.status();
    assert!(!status.enabled && !status.binding_failed);
    let held = NotEnabledReason::AtMost {
        arc: "cases".to_owned(),
        place: net.shelf.id(),
        name: "Shelf".to_owned(),
        at_most: 5,
        taking: 6,
    };
    assert_eq!(status.held_back, Some(held.clone()));
    assert_eq!(net.net.why_held_back(net.load), Some(held.clone()));
    match net.net.fire(net.load) {
        Err(NetError::NotEnabled { reason, .. }) => {
            assert_eq!(*reason, held);
            assert_eq!(
                reason.to_string(),
                "input arc \"cases\" takes at most 5: the firing would take 6"
            );
        }
        other => panic!("another answer: {other:?}"),
    }
    let cut = "the answer was not cut";
    assert_eq!(values(&net.net, net.shelf), [1, 2, 3, 4, 5, 6], "{cut}");
}

#[test]
fn a_parameter_set_to_a_larger_most_lets_the_answer_go() {
    let six = Loading {
        cases: 6,
        params: &[("load", 5)],
        limits: (|arc| arc.at_most(Parameter::named("load")), |arc| arc),
        ..LOADING
    };
    let mut net = loading(&six, deciding_every());
    assert_eq!(net.held_back(), at("at_most", "cases", "Shelf"));
    net.net.set_param("load", 6_u32).expect("it fits");
    assert_eq!(net.held_back(), None);
    assert_eq!(net.fired(1).0, [1, 2, 3, 4, 5, 6]);
}

#[test]
fn an_answer_below_at_least_means_that_nothing_can_move() {
    let one = of_cases(|cases| Some((cases[..1].to_vec(),)));
    let limits = Loading {
        limits: (|arc| arc.at_least(2).at_most(5), |arc| arc),
        ..LOADING
    };
    loading(&limits, BindingFunction::function("one", CASES, CASES, one)).no_binding();
}

#[test]
fn the_arc_s_own_limit_is_told_before_a_place_s() {
    let of_five = Loading {
        van: 3,
        minimums: (4, 0),
        limits: (|arc| arc.at_most(5), |arc| arc),
        ..LOADING
    };
    let own = at("at_most", "cases", "Shelf");
    assert_eq!(loading(&of_five, deciding_every()).held_back(), own);
    let beside = Loading {
        minimums: (0, 3),
        limits: (|arc| arc.at_most(5), |arc| arc.at_least(2)),
        ..LOADING
    };
    let left = "nor before that of an arc left to the default";
    assert_eq!(
        loading(&beside, deciding_every()).held_back(),
        own,
        "{left}"
    );
    let within = Loading {
        limits: (|arc| arc.at_most(8), |arc| arc),
        ..of_five
    };
    let minimum = at("minimum", "cases", "Shelf");
    assert_eq!(loading(&within, deciding_every()).held_back(), minimum);
}

/// The function takes as many cases as the order says: 4, which is above the
/// most, and then 2.
#[test]
fn where_an_answer_is_above_a_most_the_engine_s_next_choice_is_tried() {
    fn as_told<'a>(cases: Candidates<'a, u32>, order: &u32) -> OneList<'a> {
        Some((cases[..*order as usize].to_vec(),))
    }
    let mut b = NetBuilder::new();
    let [orders, shelf, vans] = ["Orders", "Shelf", "Vans"].map(|name| b.place::<u32>(name));
    b.seed(orders, [4, 2]);
    b.seed(shelf, 1..=5);
    let load = b
        .transition(
            "Load",
            (
                TakeArc::new(orders).named("order"),
                ResetArc::new(shelf).at_most(3).named("cases"),
            ),
            (vans.named("vans").passing_on("cases"),),
            |_: Lent<u32>, cases: Vec<Lent<u32>>| (pass_on(cases),),
        )
        .binding_function(BindingFunction::function(
            "as_told",
            ("cases", "order"),
            CASES,
            as_told,
        ))
        .inline()
        .id();
    let mut net = b.build().expect("it builds");
    net.fire(load).expect("it can launch");
    assert_eq!(values(&net, orders), [4]);
    assert_eq!(values(&net, vans), [1, 2]);
}

#[test]
fn an_arc_left_to_the_default_keeps_to_its_own_most_beside_a_designer_s_function() {
    let three = Loading {
        limits: (|arc| arc, |arc| arc.at_most(3)),
        ..LOADING
    };
    let mut net = loading(&three, deciding_every());
    assert_eq!(net.fired(1).1, [11, 12, 13]);
}

/// The most the vat holds back is told after it too.
#[test]
fn the_arc_s_own_limit_is_told_before_an_amount_s() {
    let mut b = NetBuilder::new();
    let shelf = b.place::<u32>("Shelf");
    b.seed(shelf, 1..=6);
    let vat = b.quantitative_place::<i64>("Vat");
    let load = b
        .transition(
            "Load",
            (ResetArc::new(shelf).at_most(5).named("cases"),),
            (),
            |_: Vec<Lent<u32>>| (),
        )
        .amount_arc(vat.take(3).named("syrup"))
        .binding_function(deciding_every())
        .id();
    let net = b.build().expect("it builds");
    let held = net.why_held_back(load);
    assert!(
        matches!(held, Some(NotEnabledReason::AtMost { .. })),
        "{held:?}"
    );
}

// ----- what a binding function is handed ----------------------------------------------

type Limits = Arc<Mutex<Vec<(u32, Option<u32>)>>>;

/// A function of `cases` that notes the limits it is handed and says that
/// nothing can move.
fn looking() -> (BindingFunction, Limits) {
    let seen = Limits::default();
    let noted = Arc::clone(&seen);
    let look = of_cases(move |cases| {
        let limits = (cases.at_least, cases.at_most);
        noted.lock().unwrap().push(limits);
        None
    });
    let look = BindingFunction::function("look", CASES, CASES, look);
    (look, seen)
}

#[test]
fn a_binding_function_is_handed_the_limits_of_each_arc_it_decides() {
    let seen = Limits::default();
    let noted = Arc::clone(&seen);
    let look = of_both(move |cases, crates| {
        for each in [cases, crates] {
            noted.lock().unwrap().push((each.at_least, each.at_most));
        }
        None
    });
    let limits = Loading {
        limits: (|arc| arc.at_least(2).at_most(5), |arc| arc),
        ..LOADING
    };
    let mut net = loading(&limits, BindingFunction::function("look", BOTH, BOTH, look));
    net.net.check_kept_answers(false);
    net.no_binding();
    let none = "the least 0 and no most where none is declared";
    assert_eq!(*seen.lock().unwrap(), [(2, Some(5)), (0, None)], "{none}");
}

#[test]
fn a_limit_that_is_a_parameter_is_handed_as_its_current_value() {
    let (look, seen) = looking();
    let limits = Loading {
        params: &[("few", 1), ("load", 4)],
        limits: (
            |arc| {
                let arc = arc.at_least(Parameter::named("few"));
                arc.at_most(Parameter::named("load"))
            },
            |arc| arc,
        ),
        ..LOADING
    };
    let mut net = loading(&limits, look);
    net.net.check_kept_answers(false);
    net.no_binding();
    net.net.set_param("load", 3_u32).expect("it fits");
    net.no_binding();
    let again = "a change of it has the function asked again";
    let handed = [(1, Some(4)), (1, Some(3))];
    assert_eq!(*seen.lock().unwrap(), handed, "{again}");
}

/// `Load` takes along one arc of `Shelf`, 1 to 4, for each binding function
/// and most given.
fn sharing(functions: Vec<(BindingFunction, Option<u32>)>) -> Net {
    let mut b = NetBuilder::new();
    let shelf = b.place::<u32>("Shelf");
    b.seed(shelf, 1..=4);
    for (at, (function, most)) in functions.into_iter().enumerate() {
        let mut cases = ResetArc::new(shelf);
        if let Some(most) = most {
            cases = cases.at_most(most);
        }
        b.transition(
            format!("Load {at}"),
            (cases.named("cases"),),
            (),
            |_: Vec<Lent<u32>>| (),
        )
        .binding_function(function);
    }
    let mut net = b.build().expect("it builds");
    net.check_kept_answers(false);
    net
}

#[test]
fn an_arc_of_a_number_it_decides_declares_no_limits_and_is_handed_with_none() {
    let seen = Limits::default();
    let noted = Arc::clone(&seen);
    let look = move |pair: Candidates<'_, u32>| {
        noted.lock().unwrap().push((pair.at_least, pair.at_most));
    };
    fn pair_of<F: Fn(Candidates<'_, u32>)>(
        look: F,
    ) -> impl for<'a> Fn(Candidates<'a, u32>) -> OneList<'a> {
        move |pair| {
            look(pair);
            Some((pair[..2].to_vec(),))
        }
    }
    let pair = ("pair",);
    let mut b = NetBuilder::new();
    let shelf = b.place::<u32>("Shelf");
    b.seed(shelf, 1..=3);
    let load = b
        .transition(
            "Load",
            (TakeArc::new(shelf).list_of(2).named("pair"),),
            (),
            |_: Vec<Lent<u32>>| (),
        )
        .binding_function(BindingFunction::function("look", pair, pair, pair_of(look)))
        .id();
    let mut net = b.build().expect("it builds");
    net.check_kept_answers(false);
    assert!(net.transition_status(load).expect("its status").enabled);
    assert_eq!(*seen.lock().unwrap(), [(0, None)]);
}

/// The first of `tokens`, up to the arc's most.
fn up_to_its_most<'a>(tokens: Candidates<'a, u32>) -> Vec<&'a u32> {
    let most = tokens.at_most.map_or(tokens.len(), |most| most as usize);
    tokens.iter().copied().take(most).collect()
}

#[test]
fn one_function_serves_arcs_with_different_limits() {
    let both = of_both(|cases, crates| Some((up_to_its_most(cases), up_to_its_most(crates))));
    let limits = Loading {
        limits: (|arc| arc.at_most(5), |arc| arc.at_most(2)),
        ..LOADING
    };
    let mut net = loading(&limits, BindingFunction::function("both", BOTH, BOTH, both));
    assert_eq!(net.fired(1), (vec![1, 2, 3, 4, 5], vec![11, 12]));
}

#[test]
fn candidates_made_by_hand_state_only_the_limits_they_need() {
    let level = Level::of(3).build().expect("a level");
    let mut made = Candidates::new(&[&1_u32, &2], &level);
    assert_eq!((made.at_least, made.at_most), (0, None));
    (made.at_least, made.at_most) = (1, Some(1));
    assert_eq!(up_to_its_most(made), [&1]);
    let said = format!("{made:?}");
    assert!(said.contains("at_least: 1, at_most: Some(1)"), "{said}");
}

/// A function of `cases` that notes the most it is handed and keeps to it.
fn counted() -> (BindingFunction, Arc<Mutex<Vec<Option<u32>>>>) {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let noted = Arc::clone(&asked);
    let counted = of_cases(move |cases| {
        noted.lock().unwrap().push(cases.at_most);
        Some((up_to_its_most(cases),))
    });
    let counted = BindingFunction::function("counted", CASES, CASES, counted);
    (counted, asked)
}

#[test]
fn a_function_two_transitions_share_is_asked_again_only_where_the_limits_differ() {
    let (function, asked) = counted();
    let of = |most| (function.clone(), Some(most));
    let net = sharing(vec![of(2), of(2), of(3)]);
    let statuses = net.transition_statuses();
    assert!(statuses.iter().all(|status| status.enabled));
    assert_eq!(*asked.lock().unwrap(), [Some(2), Some(3)]);
}

// ----- the standard functions ---------------------------------------------------------

/// The five that decide `cases`.
fn standard_ones() -> [BindingFunction; 5] {
    [
        BindingFunction::as_much_as_fits("cases"),
        BindingFunction::declaration_order(&[]),
        BindingFunction::even_shares(&[]),
        BindingFunction::even_shares(&["cases"]),
        BindingFunction::declaration_order(&["cases"]),
    ]
}

#[test]
fn a_standard_function_moves_the_most_that_fits_within_the_arc_s_limits() {
    let numbers = Loading {
        limits: (|arc| arc.at_least(1).at_most(5), |arc| arc.at_most(2)),
        ..LOADING
    };
    let parameters = Loading {
        params: &[("few", 1), ("load", 5)],
        limits: (
            |arc| {
                let arc = arc.at_least(Parameter::named("few"));
                arc.at_most(Parameter::named("load"))
            },
            |arc| arc.at_most(2),
        ),
        ..LOADING
    };
    for limits in [&numbers, &parameters] {
        for binding in standard_ones() {
            let mut net = loading(limits, binding.clone());
            assert_eq!(
                net.fired(1),
                (vec![1, 2, 3, 4, 5], vec![11, 12]),
                "{binding:?}"
            );
            let all = (vec![1, 2, 3, 4, 5, 6, 7, 8], vec![11, 12, 13, 14]);
            assert_eq!(net.fired(1), all, "{binding:?}");
            // No case is left, and it takes 1 at least.
            net.no_binding();
            let van = Loading { van: 3, ..*limits };
            let mut van = loading(&van, binding.clone());
            assert_eq!(van.fired(1).0, [1, 2, 3], "what fits is less: {binding:?}");
        }
    }
}

#[test]
fn what_one_arc_s_most_leaves_of_a_shared_room_goes_to_the_other() {
    for binding in [
        BindingFunction::declaration_order(&[]),
        BindingFunction::even_shares(&[]),
    ] {
        let mut b = NetBuilder::new();
        let [shelf, yard, vans] = ["Shelf", "Yard", "Vans"].map(|name| b.place::<u32>(name));
        b.seed(shelf, 1..9);
        b.seed(yard, 11..15);
        b.capacity(vans, 5);
        let load = b
            .transition(
                "Load",
                (
                    ResetArc::new(shelf).at_most(2).named("cases"),
                    ResetArc::new(yard).named("crates"),
                ),
                (
                    vans.named("vans").passing_on("cases"),
                    vans.named("carts").passing_on("crates"),
                ),
                |cases: Vec<Lent<u32>>, crates: Vec<Lent<u32>>| (pass_on(cases), pass_on(crates)),
            )
            .binding_function(binding)
            .inline()
            .id();
        let mut net = b.build().expect("it builds");
        net.fire(load).expect("it can launch");
        assert_eq!(values(&net, vans), [1, 2, 11, 12, 13]);
    }
}

#[test]
fn a_least_no_room_is_left_for_is_told_as_a_place_s_limit() {
    let four = Loading {
        van: 3,
        params: &[("few", 4)],
        limits: (|arc| arc.at_least(Parameter::named("few")), |arc| arc),
        ..LOADING
    };
    let net = loading(&four, BindingFunction::as_much_as_fits("cases"));
    assert_eq!(net.held_back(), at("room", "vans", "Vans"));
}

// ----- cut to limits ------------------------------------------------------------------

fn cut_heaviest() -> BindingFunction {
    BindingFunction::cut_to_limits("heaviest_first", CASES, CASES, heaviest_first)
}

#[test]
fn cut_to_limits_keeps_the_first_of_the_answer_in_the_order_the_function_gave_them() {
    let three = Loading {
        limits: (|arc| arc.at_most(3), |arc| arc),
        ..LOADING
    };
    let mut net = loading(&three, cut_heaviest());
    let handed = "8, 7 and 6 of 8 down to 1; the function takes them oldest first";
    assert_eq!(net.fired(1).0, [6, 7, 8], "{handed}");
    assert_eq!(net.fired(1).0[3..], [3, 4, 5]);
}

#[test]
fn cut_to_limits_cuts_each_arc_to_its_own_most_and_leaves_one_with_none() {
    let both = of_both(|cases, crates| Some((cases.to_vec(), crates.to_vec())));
    let two = Loading {
        params: &[("load", 2)],
        limits: (|arc| arc.at_most(Parameter::named("load")), |arc| arc),
        ..LOADING
    };
    let cut = BindingFunction::cut_to_limits("both", BOTH, BOTH, both);
    let mut net = loading(&two, cut);
    assert_eq!(net.fired(1), (vec![1, 2], vec![11, 12, 13, 14]));
}

#[test]
fn cut_to_limits_still_moves_nothing_below_at_least_and_where_the_function_says_so() {
    let limits = Loading {
        limits: (|arc| arc.at_least(2).at_most(3), |arc| arc),
        ..LOADING
    };
    let one = of_cases(|cases| Some((cases[..1].to_vec(),)));
    let none = of_cases(|_| None);
    for little in [
        BindingFunction::cut_to_limits("one", CASES, CASES, one),
        BindingFunction::cut_to_limits("none", CASES, CASES, none),
    ] {
        loading(&limits, little).no_binding();
    }
}

#[test]
fn cut_to_limits_leaves_the_places_limits_to_be_judged() {
    let van = Loading {
        van: 3,
        limits: (|arc| arc.at_most(5), |arc| arc),
        ..LOADING
    };
    let cut = BindingFunction::cut_to_limits("every", CASES, CASES, every);
    assert_eq!(loading(&van, cut).held_back(), at("room", "vans", "Vans"));
}

#[test]
fn an_answer_that_is_wrong_beyond_what_is_cut_is_still_an_error_which_names_the_function() {
    let twice = of_cases(|cases| {
        let mut cases = cases.to_vec();
        cases.push(cases[0]);
        Some((cases,))
    });
    let two = Loading {
        limits: (|arc| arc.at_most(2), |arc| arc),
        ..LOADING
    };
    let cut = BindingFunction::cut_to_limits("twice", CASES, CASES, twice);
    let mut net = loading(&two, cut);
    assert!(net.status().binding_failed);
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = net.net.fire(net.load);
    }));
    let payload = failed.expect_err("the answer is wrong");
    let said = payload.downcast_ref::<String>().expect("in words");
    let named = "the binding function \"twice\" of transition \"Load\" answered for input arc";
    assert!(said.contains(named), "{said}");
}

#[test]
fn a_function_is_asked_once_whatever_the_limits_say() {
    fn asking(cut: bool) -> (BindingFunction, Arc<Mutex<Vec<usize>>>) {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let noted = Arc::clone(&asked);
        let counted = of_cases(move |cases| {
            noted.lock().unwrap().push(cases.len());
            Some((cases.to_vec(),))
        });
        let counted = if cut {
            BindingFunction::cut_to_limits("counted", CASES, CASES, counted)
        } else {
            BindingFunction::function("counted", CASES, CASES, counted)
        };
        (counted, asked)
    }
    for cut in [false, true] {
        let (counted, asked) = asking(cut);
        let six = Loading {
            cases: 6,
            limits: (|arc| arc.at_most(5), |arc| arc),
            ..LOADING
        };
        let mut net = loading(&six, counted);
        net.net.check_kept_answers(false);
        let told = net.status();
        assert_eq!(told.held_back.is_none(), cut);
        assert_eq!(net.status(), told);
        assert_eq!(*asked.lock().unwrap(), [6]);
    }
}

/// One function, given to one transition as it is and to another cut, is
/// asked once of the same candidates and limits, and each judges its answer.
#[test]
fn a_function_given_as_it_is_and_cut_is_asked_once() {
    static ASKED: AtomicU32 = AtomicU32::new(0);
    fn all(cases: Candidates<'_, u32>) -> OneList<'_> {
        ASKED.fetch_add(1, Ordering::Relaxed);
        every(cases)
    }
    let plain = BindingFunction::function("all", CASES, CASES, all);
    let cut = BindingFunction::cut_to_limits("all", CASES, CASES, all);
    let net = sharing(vec![(plain, Some(3)), (cut, Some(3))]);
    let enabled = net.transition_statuses();
    let enabled: Vec<bool> = enabled.iter().map(|status| status.enabled).collect();
    assert_eq!(enabled, [false, true], "4 of 3, and 4 cut to 3");
    assert_eq!(ASKED.load(Ordering::Relaxed), 1);
}

#[test]
fn cut_to_limits_goes_by_its_name_and_the_function_s() {
    let made = cut_heaviest();
    assert_eq!(made.name(), "cut_to_limits");
    let cuts = BindingFunctionInfo::CutToLimits {
        cuts: "heaviest_first",
    };
    assert_eq!(made.info(), cuts);
    assert_eq!(
        (made.asks(), made.gives()),
        (&["cases".to_owned()][..], &["cases".to_owned()][..])
    );
    assert_eq!(made, cut_heaviest());
    let plain = BindingFunction::function("heaviest_first", CASES, CASES, heaviest_first);
    assert_ne!(made, plain);
    let other = BindingFunction::cut_to_limits("every", CASES, CASES, every);
    assert_ne!(made, other);
    assert!(
        format!("{made:?}").contains("cuts: \"heaviest_first\""),
        "{made:?}"
    );
}

#[test]
fn its_function_s_name_names_one_function_in_a_net() {
    fn built(second: BindingFunction) -> Result<Net, String> {
        let mut b = NetBuilder::new();
        let shelf = b.place::<u32>("Shelf");
        let first = BindingFunction::cut_to_limits("every", CASES, CASES, every);
        for (name, binding) in [("One", first), ("Two", second)] {
            let cases = ResetArc::new(shelf).named("cases");
            b.transition(name, (cases,), (), |_: Vec<Lent<u32>>| ())
                .binding_function(binding);
        }
        b.build().map_err(|refused| refused.to_string())
    }
    let same = BindingFunction::function("every", CASES, CASES, every);
    assert!(built(same).is_ok());
    let other = BindingFunction::cut_to_limits("every", CASES, CASES, heaviest_first);
    let refused = built(other).map(|_| ()).unwrap_err();
    let named = "the binding function of transition \"Two\" is named \"every\", as a function of \
                 the binding function of transition \"One\" is";
    assert!(refused.contains(named), "{refused}");
}

#[test]
fn a_designer_s_function_may_not_have_its_name() {
    let named = BindingFunction::function("cut_to_limits", CASES, CASES, every);
    let mut b = NetBuilder::new();
    let shelf = b.place::<u32>("Shelf");
    let cases = ResetArc::new(shelf).named("cases");
    b.transition("Load", (cases,), (), |_: Vec<Lent<u32>>| ())
        .binding_function(named);
    let refused = b.build().map(|_| ()).unwrap_err().to_string();
    let standard = "a designer's function is named \"cut_to_limits\", as a standard function is";
    assert!(refused.contains(standard), "{refused}");
}
