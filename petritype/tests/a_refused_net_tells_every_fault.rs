//! A net refused as it is built tells every fault it has at once
//! (`rules/nets-and-tokens.md` 2): the first as it is told alone, and of its
//! kind, then each other after `; also, `, in the order declared: the net's
//! settings, its places, then its transitions, each with its settings, its
//! input arcs and its output arcs, and a cycle last. A fault of two parts is
//! told at the later, one that follows from a fault told is left out, and no
//! function of the designer's is asked twice.

use std::cell::RefCell;
use std::time::Duration;

use petritype::control::{Control, Value};
use petritype::{
    AmountArc, BindingFunction, BuildError, Candidates, Clock, ExternalState, Filter, Guard,
    InhibitorArc, Lent, Net, NetBuilder, NetError, Offered, Param, Parameter, PassOn, PlaceRef,
    Placement, PlacementFunction, Priority, Reach, ReadArc, ResetArc, Selector, Stepping,
    SurveyArc, SystemTime, TakeArc, Timing,
};

use crate::support::Waiting;

const ALSO: &str = "; also, ";

/// The whole message a net declared by `declare` is refused with.
fn refused(declare: impl FnOnce(&mut NetBuilder)) -> String {
    refusal(declare).to_string()
}

fn refusal(declare: impl FnOnce(&mut NetBuilder)) -> BuildError {
    let mut b = NetBuilder::new();
    declare(&mut b);
    b.build().expect_err("it has a fault")
}

/// Each fault, in the order told.
fn told(declare: impl FnOnce(&mut NetBuilder)) -> Vec<String> {
    refused(declare).split(ALSO).map(str::to_owned).collect()
}

/// The first `words` words of each fault.
fn begin(faults: &[String], words: usize) -> Vec<String> {
    let first = |fault: &String| fault.split(' ').take(words).collect::<Vec<_>>().join(" ");
    faults.iter().map(first).collect()
}

/// Each fault begins with its own of `begins`, and there are no others.
#[track_caller]
fn assert_begin(faults: &[String], begins: &[&str]) {
    let each = faults.iter().zip(begins);
    let so =
        faults.len() == begins.len() && each.clone().all(|(told, begin)| told.starts_with(begin));
    assert!(so, "{faults:#?} do not begin with {begins:#?}");
}

fn text(b: &mut NetBuilder, name: &str) -> PlaceRef<String> {
    b.place::<String>(name)
}

fn numbers(b: &mut NetBuilder) -> PlaceRef<i64> {
    let numbers = b.place::<i64>("N");
    b.key(numbers, "size", |n: &i64| *n);
    b.key(numbers, "weight", |n: &i64| *n as f64 / 2.0);
    b.key(numbers, "label", |n: &i64| n.to_string());
    numbers
}

fn minute() -> Timing {
    Timing::after(Duration::from_secs(60))
}

// ----- the twelve cases of the survey, each with its whole message -------------------------

const NO_LIST_OF_0: &str = "arc \"xs\" of transition \"Work\" has a weight of 0: a take or a read arc's list_of is 1 or more";

fn no_count_of_0(transition: &str) -> String {
    format!(
        "output arc \"y\" of transition {transition:?} declares a count of 0: a count is 1 or \
         more, and an arc that may carry no token declares a range, at_least(0) with at_most, \
         at_most_any or at_most_as_many_as"
    )
}

#[test]
fn a_list_an_inhibitor_and_a_count_of_0() {
    let message = refused(|b| {
        let (i, o) = (text(b, "In"), text(b, "Out"));
        b.transition(
            "Work",
            (TakeArc::new(i).list_of(0).named("xs"),),
            (o.named("y").count(0),),
            |_: Vec<Lent<String>>| (Vec::<String>::new(),),
        )
        .inhibitor(InhibitorArc::new(i).count(0).named("stop"));
    });
    let faults = [
        NO_LIST_OF_0,
        "arc \"stop\" of transition \"Work\" has a weight of 0: an inhibitor arc's count is 1 or \
         more, since no place holds fewer tokens than none",
        &no_count_of_0("Work"),
    ];
    assert_eq!(message, faults.join(ALSO));
}

#[test]
fn two_filters_of_one_arc() {
    let message = refused(|b| {
        let n = numbers(b);
        let both = [Filter::equal("colour", "red"), Filter::equal("weight", 1.5)];
        let arc = TakeArc::new(n).filter(Filter::all_of(both)).named("n");
        b.transition("Work", (arc,), (), |_: Lent<i64>| ());
    });
    let faults = [
        "arc \"n\" of transition \"Work\": place \"N\" declares no key \"colour\"",
        "arc \"n\" of transition \"Work\": equal asks key \"weight\" of place \"N\" for \
         equality, but it is a number with a fraction, compared by order only",
    ];
    assert_eq!(message, faults.join(ALSO));
}

#[test]
fn a_fault_in_each_of_two_transitions() {
    let message = refused(|b| {
        let (i, o) = (text(b, "In"), text(b, "Out"));
        let xs = TakeArc::new(i).list_of(0).named("xs");
        b.transition("Work", (xs,), (), |_: Vec<Lent<String>>| ());
        b.transition("Work2", (), (o.named("y").count(0),), || {
            (Vec::<String>::new(),)
        });
    });
    assert_eq!(message, [NO_LIST_OF_0, &no_count_of_0("Work2")].join(ALSO));
}

#[test]
fn names_given_twice_and_an_empty_one() {
    let message = refused(|b| {
        let _ = (text(b, "In"), text(b, "In"), text(b, ""));
        b.transition("Work", (), (), || ());
        b.transition("Work", (), (), || ());
    });
    let faults = [
        "duplicate place name: \"In\"",
        "a place is named by the empty string: a name has at least one character",
        "duplicate transition name: \"Work\"",
    ];
    assert_eq!(message, faults.join(ALSO));
}

#[test]
fn a_minimum_above_a_capacity_and_more_tokens_than_it() {
    let message = refused(|b| {
        let i = text(b, "In");
        b.capacity(i, 2);
        b.minimum(i, 3);
        b.seed(i, ["a", "b", "c"].map(str::to_owned));
    });
    let faults = [
        "place \"In\" declares a minimum of 3, above its capacity of 2",
        "place \"In\" starts with 3 tokens, more than its capacity of 2",
    ];
    assert_eq!(message, faults.join(ALSO));
}

#[test]
fn a_limit_of_each_of_two_places() {
    let message = refused(|b| {
        let i = text(b, "In");
        b.capacity(i, 0);
        let n = b.place::<i64>("N");
        b.capacity(n, 1);
        b.minimum(n, 2);
    });
    let faults = [
        "place \"In\" declares a capacity of 0: a capacity is 1 or more",
        "place \"N\" declares a minimum of 2, above its capacity of 1",
    ];
    assert_eq!(message, faults.join(ALSO));
}

const NEVER_PRESENT: &str = "arc \"xs\" of transition \"Work\" has a weight of 2: place \"In\" has a \
                             capacity of 3 and keeps 2, so it never has 2 tokens to give, and the \
                             transition could never be enabled";
const NEVER_ROOM: &str = "output arc \"y\" of transition \"Work\" carries exactly 2 tokens into \
                          place \"Out\", which has a capacity of 1: a firing needs room there for \
                          2, so the transition could never be enabled";

/// A take and a put that never fit where `Out` has a capacity of 1; sound
/// with none.
fn kitchen(b: &mut NetBuilder, capacity: Option<u32>) -> [PlaceRef<String>; 2] {
    let (i, o) = (text(b, "In"), text(b, "Out"));
    b.capacity(i, 3);
    if let Some(capacity) = capacity {
        b.minimum(i, 2);
        b.capacity(o, capacity);
    }
    b.transition(
        "Work",
        (TakeArc::new(i).list_of(2).named("xs"),),
        (o.named("y").count(2),),
        |_: Vec<Lent<String>>| (Vec::<String>::new(),),
    );
    [i, o]
}

#[test]
fn a_take_and_a_put_that_never_fit() {
    let message = refused(|b| {
        kitchen(b, Some(1));
    });
    assert_eq!(message, [NEVER_PRESENT, NEVER_ROOM].join(ALSO));
}

#[test]
fn a_fault_of_each_of_two_quantitative_places() {
    let message = refused(|b| {
        let vat = b.quantitative_place::<i64>("Vat");
        b.capacity(vat, 5);
        b.minimum(vat, 8);
        let tank = b.quantitative_place::<i64>("Tank");
        b.capacity(tank, 5);
        b.seed_amount(tank, 9);
    });
    let faults = [
        "quantitative place \"Vat\": the minimum 8 is above the capacity 5",
        "quantitative place \"Tank\": the initial number 9 is above the capacity 5",
    ];
    assert_eq!(message, faults.join(ALSO));
}

#[test]
fn two_arcs_that_no_batch_may_have() {
    let message = refused(|b| {
        let (i, n) = (text(b, "In"), numbers(b));
        let arcs = (ResetArc::new(i).named("xs"), TakeArc::new(n).named("y"));
        b.transition("Work", arcs, (), |_: Vec<Lent<String>>, _: Lent<i64>| ())
            .batch();
    });
    let faults = [
        "transition \"Work\" fires in batches, and its arc \"xs\" takes every token: an arc of a \
         batch transition takes a number, declared with list_of, for each time",
        "transition \"Work\" fires in batches, and its arc \"y\" takes one token and declares no \
         list: declare list_of(1), so that its function is handed a list of a token for each time",
    ];
    assert_eq!(message, faults.join(ALSO));
}

#[test]
fn three_settings_of_a_transition() {
    let message = refused(|b| {
        b.transition("Work", (), (), || ())
            .tries(0)
            .auto_concurrency(0)
            .real_time_limit(Duration::ZERO);
    });
    let faults = [
        "transition \"Work\" has a real-time limit of 0ns: a limit is more than zero and finite, \
         so that every firing ends in a known time",
        "transition \"Work\" has an auto-concurrency of 0: at least one firing must be allowed in \
         flight",
        "transition \"Work\" has 0 tries: a firing has 1 try or more",
    ];
    assert_eq!(message, faults.join(ALSO));
}

#[test]
fn a_timing_and_a_deadline() {
    let message = refused(|b| {
        b.transition("Work", (), (), || ())
            .timing(Timing::every(Duration::ZERO))
            .net_time_deadline(Timing::after(Parameter::named("grace")));
    });
    let faults = [
        "the timing of transition \"Work\": `every` has a length of 0, and its length is more \
         than 0",
        "the net_time_deadline of transition \"Work\": it reads the parameter \"grace\", which the \
         net does not have",
    ];
    assert_eq!(message, faults.join(ALSO));
}

#[test]
fn two_entries_of_one_reach() {
    let message = refused(|b| {
        let depot = b.place_nested::<Net>("Depot");
        let reach = [
            Reach::new("Door").removes(0),
            Reach::new("Seats").at_least(3).at_most(2),
        ];
        let bus = TakeArc::new(depot).reaching(reach).named("bus");
        b.transition("Work", (bus,), (), |_: Lent<Net>| ());
    });
    let faults = [
        "arc \"bus\" of transition \"Work\" reaches \"Door\" and states removes(0): a removal is 1 \
         or more, and an entry where the transition function removes no token states no removal",
        "arc \"bus\" of transition \"Work\" reaches \"Seats\" and declares 3..2, a least above its \
         most: no firing can keep to it",
    ];
    assert_eq!(message, faults.join(ALSO));
}

// ----- the order -----------------------------------------------------------------------------

/// One net with a fault of every kind that can stand beside the others.
fn every_kind(b: &mut NetBuilder) {
    b.param("", 1_i64);
    b.param("rate", 1_i64);
    b.param("rate", 2_i64);
    b.selector(Selector::function(
        "s",
        ("k",),
        |offered: &[Offered<'_>], _: &i64| Some(offered[0].transition),
    ));
    b.wait_between_tries(Timing::doubling(Duration::ZERO));
    b.real_time_limit(Duration::ZERO);
    b.tries(0);
    b.clock(Clock::simulated(SystemTime::UNIX_EPOCH).rate(-1.0));
    let kitchen = b.group("Kitchen");
    b.group("Kitchen");
    let cellar = b.group("Cellar");
    let press = |name| Control::button(name, name, |_: Value, _: &Net| Ok(None));
    b.control(press("go"));
    b.control(press("go"));

    let small = b.place::<i64>("Small");
    b.capacity(small, 1);
    b.minimum(small, 2);
    b.key(small, "", |n: &i64| *n);
    b.key(small, "size", |n: &i64| *n);
    b.key(small, "size", |n: &i64| *n);
    b.stepping(small, Stepping::Passive);
    b.in_group(kitchen, small);
    b.in_group(cellar, small);
    b.seed(small, [1, 2]);
    let words = b.place::<String>("Small");
    let level = b.subnet_place("Level", {
        let mut inner = NetBuilder::new();
        let lobby = inner.place::<i64>("Lobby");
        inner.port(lobby);
        inner.build().expect("a level")
    });
    b.capacity_of_a_subnet(level);
    let _ = b.port_of::<i64>(level, "Gate");
    let vat = b.quantitative_place::<i64>("Vat");
    b.capacity(vat, 5);
    b.seed_amount(vat, 9);
    let out = b.place::<i64>("Out");

    b.transition(
        "Asks",
        (
            TakeArc::new(out)
                .filter(Filter::equal("colour", "red"))
                .named("x"),
            ReadArc::new(words).list_of(0).named("x"),
            Param::<i64>::named("lost"),
        ),
        (
            out.named("a").at_least(3).at_most(2),
            out.named("b").passing_on("nothing"),
        ),
        |_: Lent<i64>, _: Vec<&String>, _: i64| (Vec::<i64>::new(), Vec::<PassOn<i64>>::new()),
    )
    .group(kitchen)
    .group(cellar)
    .guard(Guard::function("g", ("y",), |_: &i64| true))
    .priority(Priority::function("p", ("z",), |_: &i64| 1.0))
    .timing(Timing::every(Duration::ZERO))
    .net_time_deadline(Timing::after(Parameter::named("grace")))
    .wait_between_tries(Timing::doubling(Duration::ZERO))
    .binding_function(BindingFunction::declaration_order(&[]))
    .reads_external_state(ExternalState::new().recheck_every(Duration::ZERO))
    .batch_at_least(0)
    .real_time_limit(Duration::ZERO)
    .auto_concurrency(0)
    .tries(0)
    .per_thread(0);
    b.transition("Asks", (), (), || ());
}

/// A limit on a subnet place, which the typed calls take as on any place.
trait LimitsASubnet {
    fn capacity_of_a_subnet(&mut self, place: petritype::SubnetRef);
}

impl LimitsASubnet for NetBuilder {
    fn capacity_of_a_subnet(&mut self, place: petritype::SubnetRef) {
        self.capacity(place, 3);
    }
}

#[test]
fn one_net_with_a_fault_of_every_kind_tells_them_in_the_order_declared() {
    let faults = told(every_kind);
    assert_eq!(
        begin(&faults, 7),
        [
            "a parameter of type i64 is named",
            "duplicate parameter name: \"rate\"",
            "the selector: function \"s\" asks for \"k\",",
            "the wait between tries of the net's",
            "the net's default has a real-time limit",
            "the net's default has 0 tries: a",
            "the net's clock is given a rate",
            "duplicate group name: \"Kitchen\"",
            "duplicate control name: \"go\"",
            "place \"Small\" declares a minimum of 2,",
            "a key of place \"Small\" is named",
            "place \"Small\" declares the key \"size\" more",
            "place \"Small\" is given a stepping rule",
            "place \"Small\" is put in group \"Cellar\",",
            "place \"Small\" starts with 2 tokens, more",
            "duplicate place name: \"Small\"",
            "place \"Level\" is a subnet place, which",
            "subnet place \"Level\" has no port \"Gate\"",
            "quantitative place \"Vat\": the initial number 9",
            "transition \"Asks\" is put in group \"Cellar\",",
            "the guard of transition \"Asks\": guard \"g\"",
            "the priority of transition \"Asks\": function \"p\"",
            "the timing of transition \"Asks\": `every` has",
            "the net_time_deadline of transition \"Asks\": it reads",
            "the wait between tries of transition \"Asks\"",
            "transition \"Asks\" asks for a parameter named",
            "transition \"Asks\" asks to be rechecked every",
            "transition \"Asks\" declares batch_at_least(0): a bound of",
            "transition \"Asks\" fires in batches and declares",
            "transition \"Asks\" has a real-time limit of",
            "transition \"Asks\" has an auto-concurrency of 0:",
            "transition \"Asks\" has 0 tries: a firing",
            "transition \"Asks\" has a per_thread of 0:",
            "transition \"Asks\" fires in batches, and its",
            "arc \"x\" of transition \"Asks\": place \"Out\"",
            "transition \"Asks\" has two input arcs named",
            "arc \"x\" of transition \"Asks\" has a",
            "output arc \"a\" of transition \"Asks\" declares",
            "output arc \"b\" of transition \"Asks\" names",
            "duplicate transition name: \"Asks\"",
        ]
        .map(str::to_owned)
    );
}

#[test]
fn the_first_fault_gives_the_error_its_kind() {
    let error = refusal(|b| {
        b.tries(0);
        text(b, "");
    });
    assert!(matches!(error, BuildError::InvalidTries { .. }), "{error}");
    let error = refusal(|b| {
        text(b, "");
        b.transition("Work", (), (), || ()).tries(0);
    });
    assert!(matches!(error, BuildError::EmptyName { .. }), "{error}");
}

/// Two functions of one name, the first a transition's timing and the later
/// the next one's guard, and the other way round.
#[test]
fn a_fault_of_two_parts_is_told_at_the_later() {
    let timing = || Timing::function("f", (), |start: SystemTime| Some(start));
    let guard = || Guard::function("f", ("x",), |_: &i64| true);
    for timing_first in [true, false] {
        let faults = told(|b| {
            let n = b.place::<i64>("N");
            for (name, timed) in [("One", timing_first), ("Two", !timing_first)] {
                let x = TakeArc::new(n).list_of(0).named("xs");
                let y = ReadArc::new(n).named("x");
                let mut work = b.transition(name, (x, y), (), |_: Vec<Lent<i64>>, _: &i64| ());
                match timed {
                    true => work.timing(timing()),
                    false => work.guard(guard()),
                };
            }
        });
        assert_eq!(faults.len(), 3, "{faults:?}");
        assert!(
            faults[0].starts_with("arc \"xs\" of transition \"One\""),
            "{faults:?}"
        );
        assert!(
            faults[1].contains("a name names one function in a net"),
            "{faults:?}"
        );
        assert!(
            faults[2].starts_with("arc \"xs\" of transition \"Two\""),
            "{faults:?}"
        );
    }
}

/// A fault of a setting and an arc comes after every fault of a setting
/// alone, and in the order of the arcs.
#[test]
fn a_fault_of_a_setting_and_an_arc_is_told_at_the_arc() {
    let faults = told(|b| {
        let (n, out) = (numbers(b), b.place::<i64>("Out"));
        b.transition(
            "Work",
            (TakeArc::new(n).named("x"), TakeArc::new(n).named("y")),
            (out.named("out").count(0),),
            |_: Lent<i64>, _: Lent<i64>| (Vec::<i64>::new(),),
        )
        .inhibitor(InhibitorArc::new(out).named("full"))
        .guard(Guard::all_of([
            Guard::function("g", ("full",), |_: &i64| true),
            Guard::same_key(("x", "label"), ("y", "size")),
        ]))
        .priority(Priority::function("p", ("lost",), |_: &i64| 1.0))
        .tries(1)
        .wait_between_tries(minute());
    });
    assert_eq!(
        begin(&faults, 6),
        [
            "the priority of transition \"Work\": function",
            "transition \"Work\" declares a wait between",
            "the guard of transition \"Work\": same_key",
            "the guard of transition \"Work\": guard",
            "output arc \"out\" of transition \"Work\"",
        ]
    );
}

type Picked<'a> = Option<(Vec<&'a u32>,)>;

fn all_of_it(all: Candidates<'_, u32>) -> Picked<'_> {
    Some((all.to_vec(),))
}

fn all_beside<'a>(all: Candidates<'a, u32>, _: &[&u32]) -> Picked<'a> {
    Some((all.to_vec(),))
}

fn another_type(_: Candidates<'_, u64>) -> Picked<'_> {
    None
}

/// What a binding function may not ask of one arc for another is told at the later of
/// the two, here after an arc that stands between them.
#[test]
fn a_binding_function_is_told_at_the_later_of_the_two_arcs_it_may_not_have() {
    let none = "arc \"none\" of transition \"Work\" has a weight of 0";
    let ends = |faults: Vec<String>, by: &str| {
        assert_eq!(faults.len(), 2, "{faults:#?}");
        assert!(faults[0].starts_with(none), "{faults:?}");
        assert!(faults[1].contains(by), "{faults:?}");
    };
    ends(
        told(|b| {
            let (a, i) = (b.place::<u32>("A"), b.place::<i64>("In"));
            let arcs = (
                SurveyArc::new(a).named("rest"),
                TakeArc::new(i).list_of(0).named("none"),
                ResetArc::new(a).named("all"),
            );
            b.transition(
                "Work",
                arcs,
                (),
                |_: Vec<&u32>, _: Vec<Lent<i64>>, _: Vec<Lent<u32>>| (),
            )
            .binding_function(BindingFunction::function(
                "pick",
                ("all", "rest"),
                ("all",),
                all_beside,
            ));
        }),
        "asks for \"rest\"",
    );
    ends(
        told(|b| {
            let (a, i) = (b.place::<u32>("A"), b.place::<i64>("In"));
            let depot = b.place_nested::<Net>("Depot");
            let reach = [Reach::new("Door").as_many_as("all")];
            let arcs = (
                ResetArc::new(a).named("all"),
                TakeArc::new(i).list_of(0).named("none"),
                TakeArc::new(depot).reaching(reach).named("bus"),
            );
            b.transition(
                "Work",
                arcs,
                (),
                |_: Vec<Lent<u32>>, _: Vec<Lent<i64>>, _: Lent<Net>| (),
            )
            .binding_function(BindingFunction::function(
                "pick",
                ("all",),
                ("all",),
                all_of_it,
            ));
        }),
        "the reach of \"Door\"",
    );
}

/// Nor is what a binding function gives along an arc judged where what it asks of the
/// arc is refused, nor a key that is the empty string looked up.
#[test]
fn what_a_function_gives_and_a_key_with_no_name_are_told_once() {
    alone(
        "the binding function \"pick\" of transition \"Work\"",
        |b| {
            let a = b.place::<u32>("A");
            let all = ResetArc::new(a).named("all");
            b.transition("Work", (all,), (), |_: Vec<Lent<u32>>| ())
                .binding_function(BindingFunction::function(
                    "pick",
                    ("all",),
                    ("all",),
                    another_type,
                ));
        },
    );
    alone("arc \"n\" of transition \"Work\"", |b| {
        let n = numbers(b);
        let arc = TakeArc::new(n).filter(Filter::equal("", 1_i64)).named("n");
        b.transition("Work", (arc,), (), |_: Lent<i64>| ());
    });
}

/// A reach whose number follows a later arc is told at that arc, and a control that
/// launches what does not wait for its launch at the transition.
#[test]
fn a_reach_and_a_control_are_told_at_the_later_of_their_two_parts() {
    let faults = told(|b| {
        let depot = b.place_nested::<Net>("Depot");
        let i = b.place::<i64>("In");
        let reach = [Reach::new("Door").at_least(3).at_most_as_many_as("x")];
        let arcs = (
            TakeArc::new(depot).reaching(reach).named("bus"),
            TakeArc::new(i).list_of(0).named("none"),
            TakeArc::new(i).list_of(2).named("x"),
        );
        let work = b
            .transition(
                "Work",
                arcs,
                (),
                |_: Lent<Net>, _: Vec<Lent<i64>>, _: Vec<Lent<i64>>| (),
            )
            .id();
        b.control(Control::launch("go", "Go", work));
        let small = b.place::<i64>("Small");
        b.capacity(small, 0);
    });
    assert_eq!(
        begin(&faults, 4),
        [
            "place \"Small\" declares a",
            "control \"go\" launches transition",
            "arc \"none\" of transition",
            "arc \"bus\" of transition",
        ]
    );
}

#[test]
fn a_cycle_comes_last() {
    let faults = told(|b| {
        b.assert_acyclic();
        let ring = b.place::<i64>("Ring");
        b.transition(
            "Round",
            (TakeArc::new(ring).named("x"),),
            (ring.named("y").passing_on("x"),),
            |x: Lent<i64>| (x.pass_on(),),
        );
        b.transition("Late", (), (), || ()).tries(0);
    });
    assert_eq!(
        begin(&faults, 5),
        [
            "transition \"Late\" has 0 tries:",
            "the net's token flow has"
        ]
    );
}

#[test]
fn a_transition_that_takes_nothing_is_told_beside_the_others() {
    let faults = told(|b| {
        b.assert_no_source_transitions();
        b.transition("One", (), (), || ());
        b.transition("Two", (), (), || ()).tries(0);
    });
    assert_eq!(
        begin(&faults, 4),
        [
            "transition \"One\" consumes nothing,",
            "transition \"Two\" has 0",
            "transition \"Two\" consumes nothing,"
        ]
    );
}

// ----- what follows from a fault told --------------------------------------------------------

/// `declare`d, the net tells one fault, which begins with `only`.
#[track_caller]
fn alone(only: &str, declare: impl FnOnce(&mut NetBuilder)) {
    let faults = told(declare);
    assert_eq!(faults.len(), 1, "{faults:#?}");
    assert!(faults[0].starts_with(only), "{faults:?}");
}

#[test]
fn what_follows_from_a_port_that_is_not_there_is_left_out() {
    alone("subnet place \"Cellar\" has no port \"Keg\"", |b| {
        let cellar = b.subnet_place("Cellar", NetBuilder::new().build().expect("an empty net"));
        let keg = b.port_of::<i64>(cellar, "Keg");
        let _own = b.place::<i64>("Keg");
        b.capacity(keg, 1);
        b.minimum(keg, 2);
        let arc = TakeArc::new(keg)
            .list_of(3)
            .filter(Filter::equal("label", "a"))
            .named("xs");
        b.transition(
            "Work",
            (arc,),
            (keg.named("y").count(4),),
            |_: Vec<Lent<i64>>| (Vec::<i64>::new(),),
        );
    });
}

#[test]
fn what_follows_from_a_limit_that_is_none_is_left_out() {
    alone("place \"In\" declares a capacity of 0", |b| {
        let i = b.place::<i64>("In");
        b.capacity(i, 0);
        b.minimum(i, 2);
        b.seed(i, [1, 2, 3]);
        let arc = TakeArc::new(i).list_of(3).named("xs");
        b.transition(
            "Work",
            (arc,),
            (i.named("y").count(2),),
            |_: Vec<Lent<i64>>| (Vec::<i64>::new(),),
        );
    });
}

#[test]
fn what_follows_from_a_number_of_an_arc_is_left_out() {
    alone("arc \"xs\" of transition \"Work\" has a weight of 0", |b| {
        let (i, o) = (b.place::<i64>("In"), b.place::<i64>("Out"));
        let arc = TakeArc::new(i).list_of(0).named("xs");
        let out = o.named("y").passing_on("xs").count(2);
        b.transition("Work", (arc,), (out,), |xs: Vec<Lent<i64>>| {
            (xs.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),)
        });
    });
    alone(
        "input arc \"xs\" of transition \"Work\" has at_most=0",
        |b| {
            let (i, o) = (b.place::<i64>("In"), b.place::<i64>("Out"));
            let arc = ResetArc::new(i).at_most(0).named("xs");
            let out = o.named("y").as_many_as("xs");
            b.transition("Work", (arc,), (out,), |_: Vec<Lent<i64>>| {
                (Vec::<i64>::new(),)
            });
        },
    );
    alone(
        "output arc \"y\" of transition \"Work\" declares 3..2",
        |b| {
            let o = b.place::<i64>("Out");
            b.capacity(o, 1);
            let out = o.named("y").at_least(3).at_most(2);
            b.transition("Work", (), (out,), || (Some(1_i64),));
        },
    );
}

/// Nor is what is declared of the handle such a port gives judged, nor a guard, a
/// filter or a result by type that an arc on it would serve.
#[test]
fn nothing_is_judged_by_a_port_that_is_not_there() {
    #[derive(Debug, Clone, petritype::Routed)]
    struct Leaf(#[allow(dead_code)] i64);
    #[derive(Debug, Clone, petritype::Routed)]
    struct Stem(#[allow(dead_code)] i64);
    alone("subnet place \"Cellar\" has no port \"Keg\"", |b| {
        let cellar = b.subnet_place("Cellar", NetBuilder::new().build().expect("an empty net"));
        let keg = b.port_of::<Leaf>(cellar, "Keg");
        b.stepping(keg, Stepping::Passive);
        b.key(keg, "a", |_: &Leaf| 1_i64);
        b.key(keg, "a", |_: &Leaf| 2_i64);
        b.seed(keg, [Leaf(1)]);
        let arc = TakeArc::new(keg)
            .reaching(["Tap"])
            .cancels_reserved()
            .named("x");
        b.transition("Work", (arc,), (keg.named("y"),), |_: Lent<Leaf>| Stem(1))
            .guard(Guard::same_key(("x", "lost"), ("x2", "a")))
            .guard(Guard::function("g", ("x",), |_: &i64| true));
    });
}

/// The limits of a quantitative place that contradict each other judge no arc.
#[test]
fn an_arc_is_not_judged_by_the_limits_of_a_quantitative_place_that_are_refused() {
    alone("quantitative place \"Vat\": the minimum 8 is above", |b| {
        let vat = b.quantitative_place::<i64>("Vat");
        b.capacity(vat, 5);
        b.minimum(vat, 8);
        b.transition("Pour", (), (), || ())
            .amount_arc(vat.take(3).named("water"));
    });
}

/// An arc beside one of no number on its place is judged alone, and an output arc
/// is not judged by the number of such a one.
#[test]
fn nothing_is_judged_by_the_number_of_an_arc_that_has_none() {
    alone(
        "input arc \"all\" of transition \"Work\" has at_least=9",
        |b| {
            let (i, o) = (b.place::<i64>("In"), b.place::<i64>("Out"));
            b.capacity(i, 3);
            b.capacity(o, 3);
            let all = ResetArc::new(i).at_least(9).at_most(8).named("all");
            let two = TakeArc::new(i).list_of(2).named("two");
            let out = o.named("y").as_many_as("all");
            b.transition(
                "Work",
                (all, two),
                (out,),
                |_: Vec<Lent<i64>>, _: Vec<Lent<i64>>| (Vec::<i64>::new(),),
            );
        },
    );
}

/// A wait that no try follows is told at the tries where they are declared, and
/// else at the wait.
#[test]
fn a_wait_that_no_try_follows_is_told_at_the_tries_where_they_are_declared() {
    let begins = |net: bool, tries: bool| {
        let faults = told(|b| {
            if net {
                b.wait_between_tries(minute());
                b.real_time_limit(Duration::ZERO);
                if tries {
                    b.tries(1);
                }
            } else {
                let mut work = b.transition("Work", (), (), || ());
                work.wait_between_tries(minute())
                    .real_time_limit(Duration::ZERO);
                if tries {
                    work.tries(1);
                }
            }
        });
        assert_eq!(faults.len(), 2, "{faults:?}");
        faults[0].contains("a wait between tries")
    };
    for net in [true, false] {
        assert!(begins(net, false), "at the wait, before the limit");
        assert!(!begins(net, true), "at the tries, after it");
    }
}

/// Nor is a transition said to take nothing for such an arc, nor a guard's pair,
/// a reach's number or what the function gives judged by one refused.
#[test]
fn what_else_an_arc_refused_would_serve_is_left_out() {
    alone(
        "input arc \"xs\" of transition \"Work\" reads its at_least",
        |b| {
            b.assert_no_source_transitions();
            let i = b.place::<i64>("In");
            let xs = ResetArc::new(i)
                .at_least(Parameter::named("lost"))
                .named("xs");
            b.transition("Work", (xs,), (), |_: Vec<Lent<i64>>| ());
        },
    );
    alone(
        "transition \"Work\" fires in batches, and its arc \"y\" takes every",
        |b| {
            let n = numbers(b);
            let arcs = (
                TakeArc::new(n).list_of(1).named("x"),
                ResetArc::new(n).named("y"),
            );
            b.transition("Work", arcs, (), |_: Vec<Lent<i64>>, _: Vec<Lent<i64>>| ())
                .guard(Guard::same_key(("x", "size"), ("y", "size")))
                .batch();
        },
    );
    alone(
        "arc \"bus\" of transition \"Work\" has a weight of 0",
        |b| {
            let depot = b.place_nested::<Net>("Depot");
            let i = b.place::<i64>("In");
            let reach = [Reach::new("Door").as_many_as("x")];
            let bus = TakeArc::new(depot).list_of(0).reaching(reach).named("bus");
            let arcs = (bus, TakeArc::new(i).named("x"));
            b.transition("Work", arcs, (), |_: Vec<Lent<Net>>, _: Lent<i64>| ());
        },
    );
    alone("subnet place \"Cellar\" has no port \"Keg\"", |b| {
        let cellar = b.subnet_place("Cellar", NetBuilder::new().build().expect("an empty net"));
        let keg = b.port_of::<i64>(cellar, "Keg");
        b.transition("Work", (), (keg.named("y"),), || (vec![1_i64],));
    });
}

/// A parameter whose value no save keeps is told for that, and the limits and the
/// amount that arcs read from it are not judged.
#[cfg(feature = "serde")]
#[test]
fn nothing_is_judged_by_a_parameter_whose_value_is_refused() {
    alone("parameter \"most\" cannot be saved", |b| {
        b.param("most", f64::NAN);
        let i = b.place::<i64>("In");
        let vat = b.quantitative_place::<f64>("Vat");
        let xs = ResetArc::new(i)
            .at_most(Parameter::named("most"))
            .named("xs");
        b.transition("Work", (xs,), (), |_: Vec<Lent<i64>>| ())
            .amount_arc(
                vat.take_named("some")
                    .at_most(Parameter::named("most"))
                    .named("water"),
            )
            .binding_function(BindingFunction::as_much_as_fits("some"));
    });
}

/// The limits given to a port that is not there are not judged either.
#[test]
fn a_quantitative_port_that_is_not_there_is_told_for_that_alone() {
    alone("subnet place \"Cellar\" has no port \"Keg\"", |b| {
        let cellar = b.subnet_place("Cellar", NetBuilder::new().build().expect("an empty net"));
        let keg = b.quantitative_port_of::<i64>(cellar, "Keg");
        b.capacity(keg, 5);
        b.minimum(keg, 8);
    });
}

/// An amount that arcs of a batch transition name is told at the last of them.
#[test]
fn an_amount_that_a_batch_names_is_told_at_its_last_arc() {
    let faults = told(|b| {
        let (vat, tank) = (
            b.quantitative_place::<i64>("Vat"),
            b.quantitative_place::<i64>("Tank"),
        );
        b.transition("Pour", (), (), || ())
            .amount_arc(vat.take_named("x").named("in"))
            .amount_arc(tank.read(0).named("seen"))
            .amount_arc(tank.put_named("x").named("out"))
            .batch();
    });
    assert_eq!(faults.len(), 2, "{faults:?}");
    assert!(faults[0].starts_with("input arc \"seen\""), "{faults:?}");
    assert!(faults[1].contains("name their amount"), "{faults:?}");
}

/// The arcs of one place are judged together only where each is sound alone.
#[test]
fn a_place_is_judged_together_where_no_arc_of_it_is_refused_alone() {
    let faults = told(|b| {
        let (i, o) = (b.place::<i64>("In"), b.place::<i64>("Out"));
        b.capacity(i, 3);
        b.capacity(o, 3);
        let big = TakeArc::new(i).list_of(4).named("big");
        let two = TakeArc::new(i).list_of(2).named("two");
        let survey = SurveyArc::new(i).named("rest");
        b.transition(
            "Work",
            (big, two, survey),
            (o.named("many").count(4), o.named("few").passing_on("two")),
            |_: Vec<Lent<i64>>, two: Vec<Lent<i64>>, _: Vec<&i64>| {
                let passed: Vec<_> = two.into_iter().map(Lent::pass_on).collect();
                (Vec::<i64>::new(), passed)
            },
        );
    });
    assert_eq!(
        begin(&faults, 6),
        [
            "arc \"big\" of transition \"Work\" has",
            "output arc \"many\" of transition \"Work\"",
        ]
    );
}

#[test]
fn a_wait_that_no_try_follows_is_left_out_where_the_tries_are_refused() {
    alone("the net's default has 0 tries", |b| {
        b.tries(0);
        b.wait_between_tries(minute());
    });
    alone("the net's default has 0 tries", |b| {
        b.tries(0);
        b.wait_between_tries(minute());
        b.transition("Work", (), (), || ())
            .wait_between_tries(minute());
    });
    alone("transition \"Work\" has 0 tries", |b| {
        b.transition("Work", (), (), || ())
            .tries(0)
            .wait_between_tries(minute());
    });
}

#[test]
fn two_arcs_that_share_a_place_wrongly_are_told_for_that_alone() {
    #[derive(Debug, Clone, petritype::Routed)]
    struct Leaf(#[allow(dead_code)] i64);
    alone("transition \"Work\" has two output arcs to place", |b| {
        let o = b.place::<Leaf>("Out");
        b.transition("Work", (), (o.named("a"), o.named("b")), || Leaf(1));
    });
}

#[test]
fn a_fault_that_two_parts_tell_in_the_same_words_is_told_once() {
    alone("an arc of transition \"Work\" is named", |b| {
        let n = b.place::<i64>("N");
        let arcs = (TakeArc::new(n).named(""), TakeArc::new(n).named(""));
        b.transition("Work", arcs, (), |_: Lent<i64>, _: Lent<i64>| ());
    });
}

// ----- the tokens a net is built with --------------------------------------------------------

thread_local! {
    static ASKED: RefCell<Vec<i64>> = const { RefCell::new(Vec::new()) };
}

fn size(number: &i64) -> f64 {
    ASKED.with_borrow_mut(|asked| asked.push(*number));
    assert!(*number != 2, "two has no size.");
    if *number > 5 {
        f64::NAN
    } else {
        *number as f64
    }
}

#[test]
fn a_key_is_asked_once_of_each_token_whatever_else_is_wrong() {
    let _ = ASKED.take();
    let faults = told(|b| {
        let i = b.place::<i64>("In");
        b.capacity(i, 2);
        b.key(i, "size", size);
        b.seed(i, [1, 2, 3]);
        b.transition("Work", (), (), || ()).tries(0);
    });
    assert_eq!(ASKED.take(), [1, 2, 3]);
    assert_eq!(
        faults,
        [
            "place \"In\" starts with 3 tokens, more than its capacity of 2",
            "place \"In\" refuses a token whose key \"size\" cannot be read: its key function \
             panicked: two has no size",
            "transition \"Work\" has 0 tries: a firing has 1 try or more",
        ]
    );
}

#[test]
fn of_many_tokens_refused_for_one_reason_three_are_told_and_how_many_more() {
    let faults = told(|b| {
        let (one, other) = (b.place::<i64>("One"), b.place::<i64>("Other"));
        b.key(one, "size", size);
        b.key(other, "size", size);
        b.seed(one, [6, 7, 1, 8, 9, 10]);
        b.seed(other, [6]);
    });
    let one = "place \"One\" refuses a token whose key \"size\" is NaN: a number with a fraction \
               is finite";
    assert_eq!(faults.len(), 4, "{faults:?}");
    assert!(faults[0].starts_with("place \"One\" refuses"), "{one}");
    assert!(faults[2].ends_with(", and 2 more"), "{faults:?}");
    assert!(
        faults[3].starts_with("place \"Other\" refuses"),
        "{faults:?}"
    );
}

/// A refusal that leads loses the full stop that ends its words, and one that no
/// other follows keeps it.
#[test]
fn a_full_stop_is_kept_at_the_end_alone() {
    let _ = ASKED.take();
    let both = refused(|b| {
        let (one, other) = (b.place::<i64>("One"), b.place::<i64>("Other"));
        b.key(one, "size", size);
        b.key(other, "size", size);
        b.seed(one, [2]);
        b.seed(other, [2]);
    });
    assert!(
        both.contains("two has no size; also, place \"Other\""),
        "{both}"
    );
    assert!(both.ends_with("two has no size."), "{both}");
}

/// The tokens that two arcs cannot reach into are counted for each arc.
#[test]
fn the_tokens_an_arc_cannot_reach_into_are_counted_by_arc() {
    let faults = told(|b| {
        let bus = || {
            let mut b = NetBuilder::new();
            let fuel = b.quantitative_place::<i64>("Fuel");
            b.port(fuel);
            b.build().expect("a bus")
        };
        let depot = b.place_nested::<Net>("Depot");
        b.seed(depot, [bus(), bus()]);
        for name in ["One", "Two"] {
            let arc = TakeArc::new(depot).reaching(["Fuel"]).named("bus");
            b.transition(name, (arc,), (), |_: Lent<Net>| ());
        }
    });
    assert_eq!(faults.len(), 4, "{faults:#?}");
    assert!(!faults[3].contains("more"), "{faults:?}");
}

/// A token's net that a reach of a transition cannot enter is a fault of the
/// two, told at the arc; and one with a firing under way, at the token's place.
#[test]
fn the_nets_of_the_tokens_a_net_starts_with_are_judged_with_the_rest() {
    let bus = |capacity: Option<u32>, busy: bool| {
        let mut b = NetBuilder::new();
        let seats = b.place::<i64>("Seats");
        if let Some(capacity) = capacity {
            b.capacity(seats, capacity);
        }
        b.port(seats);
        let alight = b
            .transition("Alight", (), (), || ())
            .waits_for_launch()
            .id();
        let mut bus = b.build().expect("a bus");
        if busy {
            bus.fire(alight).expect("it can fire");
        }
        bus
    };
    let faults = told(|b| {
        let depot = b.place_nested::<Net>("Depot");
        b.seed(depot, [bus(Some(2), false), bus(None, true)]);
        let arc = TakeArc::new(depot).reaching(["Seats"]).named("bus");
        b.transition("Drive", (arc,), (), |_: Lent<Net>| ())
            .tries(0);
    });
    assert_eq!(
        begin(&faults, 6),
        [
            "place \"Depot\" is given a net",
            "transition \"Drive\" has 0 tries: a",
            "place \"Depot\" starts with a token",
        ]
    );
}

/// A token given to a port is judged by the subnet's own arc that takes there, too.
#[test]
fn a_token_given_to_a_port_is_judged_by_the_arcs_of_its_subnet() {
    alone("place \"Dock\" starts with a token whose net", |b| {
        let mut bus = NetBuilder::new();
        let seats = bus.place::<i64>("Seats");
        bus.capacity(seats, 2);
        bus.port(seats);
        let bus = bus.build().expect("a bus");
        let mut harbour = NetBuilder::new();
        let dock = harbour.place_nested::<Net>("Dock");
        harbour.port(dock);
        let arc = TakeArc::new(dock).reaching(["Seats"]).named("bus");
        harbour.transition("Board", (arc,), (), |_: Lent<Net>| ());
        let harbour = b.subnet_place("Harbour", harbour.build().expect("a harbour"));
        let dock = b.port_of::<Net>(harbour, "Dock");
        b.seed(dock, [bus]);
    });
}

/// The two arcs of an amount beside a fault of another kind.
#[test]
fn arcs_of_amounts_are_told_in_their_places() {
    let faults = told(|b| {
        let vat = b.quantitative_place::<i64>("Vat");
        b.capacity(vat, 5);
        let n = b.place::<i64>("N");
        let arc = TakeArc::new(n).list_of(0).named("xs");
        b.transition("One", (arc,), (), |_: Vec<Lent<i64>>| ())
            .amount_arc(vat.take(9).named("water"))
            .amount_arc(vat.put(7).named("back"))
            .priority(f64::NAN);
        b.transition("Two", (), (), || ())
            .amount_arc(vat.take(0).named("water"));
    });
    assert_eq!(
        begin(&faults, 5),
        [
            "transition \"One\" has a priority",
            "arc \"xs\" of transition \"One\"",
            "input arc \"water\" of transition",
            "output arc \"back\" of transition",
            "input arc \"water\" of transition",
        ]
    );
}

/// Of one arc, its name first, then how many tokens, which ones, whether it
/// cancels what is reserved, what it reaches, and what it shares with another arc.
#[test]
fn the_faults_of_one_arc_come_in_the_order_of_what_it_declares() {
    let twice = "transition \"Work\" has two input arcs named \"x\"";
    let two_limits = told(|b| {
        let n = numbers(b);
        let many = ResetArc::new(n).at_least(5).at_most(3).named("x");
        let arcs = (TakeArc::new(n).named("x"), many);
        b.transition("Work", arcs, (), |_: Lent<i64>, _: Vec<Lent<i64>>| ());
    });
    let limits = "input arc \"x\" of transition \"Work\" has at_least=5 above";
    assert_begin(&two_limits, &[twice, limits]);

    let in_a_batch = told(|b| {
        let n = numbers(b);
        let arcs = (
            TakeArc::new(n).list_of(1).named("x"),
            TakeArc::new(n).named("x"),
        );
        b.transition("Work", arcs, (), |_: Vec<Lent<i64>>, _: Lent<i64>| ())
            .batch();
    });
    let batch = "transition \"Work\" fires in batches, and its arc \"x\" takes one";
    assert_begin(&in_a_batch, &[twice, batch]);

    let of_an_amount = told(|b| {
        let vat = b.quantitative_place::<i64>("Vat");
        b.transition("Work", (), (), || ())
            .amount_arc(vat.take(0).named(""));
    });
    let unnamed = "an arc of transition \"Work\" is named by the empty string";
    let amount = "input arc \"\" of transition \"Work\"";
    assert_begin(&of_an_amount, &[unnamed, amount]);

    let filtered = told(|b| {
        let n = numbers(b);
        b.capacity(n, 1);
        let two = TakeArc::new(n)
            .list_of(2)
            .filter(Filter::equal("colour", 1));
        let two = two.named("x");
        b.transition("Work", (two,), (), |_: Vec<Lent<i64>>| ());
    });
    let weight = "arc \"x\" of transition \"Work\" has a weight of 2";
    let filter = "arc \"x\" of transition \"Work\": place \"N\" declares no key";
    assert_begin(&filtered, &[weight, filter]);

    // The kind of the error is that of the arc's name.
    let leading = refusal(|b| {
        let n = numbers(b);
        let arcs = (
            TakeArc::new(n).named("x"),
            TakeArc::new(n).list_of(0).named("x"),
        );
        b.transition("Work", arcs, (), |_: Lent<i64>, _: Vec<Lent<i64>>| ());
    });
    assert!(
        matches!(leading, BuildError::DuplicateArcName { .. }),
        "{leading:?}"
    );
}

/// Each of what one input arc and one output arc declare, wrong at once.
#[test]
fn an_arc_wrong_in_everything_it_declares_is_told_in_that_order() {
    let faults = told(|b| {
        b.param("x", 1i64);
        let n = numbers(b);
        let out = b.place::<i64>("Out");
        let other = b.place::<i64>("Other");
        b.capacity(other, 1);
        let all = ResetArc::new(n).at_least(5).at_most(3);
        let all = all
            .filter(Filter::equal("colour", 1))
            .cancels_reserved()
            .reaching([Reach::new("")])
            .named("x");
        let arcs = (ResetArc::new(n).named("w"), all);
        let outputs = (out.named("y"), other.named("y").count(0).passing_on("z"));
        b.transition(
            "Work",
            arcs,
            outputs,
            |_: Vec<Lent<i64>>, _: Vec<Lent<i64>>| (1i64, Vec::<petritype::PassOn<i64>>::new()),
        );
    });
    assert_begin(
        &faults,
        &[
            "transition \"Work\" has an input arc named \"x\", as a parameter",
            "input arc \"x\" of transition \"Work\" has at_least=5 above",
            "arc \"x\" of transition \"Work\": place \"N\" declares no key",
            "the input arc \"x\" from \"N\" to transition \"Work\" declares cancels_reserved",
            "transition \"Work\" names ports it reaches through place \"N\"",
            "transition \"Work\" names a port it reaches through place \"N\"",
            "transition \"Work\" reads place \"N\" through two ResetArcs",
            "transition \"Work\" has two output arcs named \"y\"",
            "output arc \"y\" of transition \"Work\" declares a count of 0",
            "output arc \"y\" of transition \"Work\" names \"z\"",
        ],
    );
}

/// What a function asks for, each name it cannot be handed.
#[test]
fn each_name_a_function_cannot_be_handed_is_told() {
    let faults = told(|b| {
        let vat = b.quantitative_place::<i64>("Vat");
        b.transition("Work", (), (), || ())
            .amount_arc(vat.take(1).named("water"))
            .guard(Guard::function(
                "g",
                ("lost", "water", "gone"),
                |_: &i64, _: &AmountArc<i64>, _: &i64| true,
            ));
    });
    assert_eq!(faults.len(), 2, "{faults:?}");
    assert!(
        faults[0].contains("\"lost\"") && faults[1].contains("\"gone\""),
        "{faults:?}"
    );
}

// ----- a firing's result ---------------------------------------------------------------------

/// A name that is no output arc of the transition, then the first fault of each
/// of its output arcs in the order declared (`rules/arcs.md` 23). A name that is
/// no arc is a handle taken from another transition: any other does not compile.
#[test]
fn a_result_tells_every_fault() {
    let failed = |stray: bool, y: usize, w: usize| {
        let mut b = NetBuilder::new();
        let (i, o) = (b.place::<i64>("In"), b.place::<i64>("Out"));
        let more = b.place::<i64>("More");
        b.seed(i, [3]);
        let (arc_y, arc_w) = (o.named("y"), more.named("w").count(2));
        let (to_y, to_w) = (arc_y.arc_ref(), arc_w.arc_ref());
        let z = o.named("z");
        let to_z = z.arc_ref();
        b.transition("Other", (), (z,), || (0_i64,));
        let function = (|x: Lent<i64>| *x).placement_function("place", move |x: i64| {
            let mut placed = Placement::new();
            placed = (0..w).fold(placed, |placed, _| placed.along(&to_w, x));
            placed = (0..y).fold(placed, |placed, _| placed.along(&to_y, x));
            match stray {
                true => placed.along(&to_z, x),
                false => placed,
            }
        });
        let x = TakeArc::new(i).named("x");
        let work = b.transition("T", (x,), (arc_y, arc_w), function).id();
        let mut net = b.build().expect("a sound net");
        let failed = match net.fire_and_wait(work) {
            Err(NetError::FiringFailed(failed)) => failed,
            other => panic!("its result is refused, not {other:?}"),
        };
        assert_eq!((net.count(i.id()), net.count(o.id())), (1, 0));
        failed.error.to_string()
    };
    let of_no_arc = |pair: usize| {
        format!(
            "transition \"T\" (TransitionId(1)): pair {pair} of its placement names \"z\" into place \
             \"Out\" (PlaceId(1)), which is not an output arc of the transition; its output arcs are \
             \"y\", \"w\""
        )
    };
    let count = |arc: &str, declares: &str, produced: usize| {
        format!(
            "output arc {arc:?} of transition \"T\" carries {declares}, and the firing produced \
             {produced}"
        )
    };
    let begins = |told: String, faults: &[String]| {
        let told: Vec<&str> = told.split(ALSO).collect();
        assert_eq!(told.len(), faults.len(), "{told:#?}");
        for (told, fault) in told.iter().zip(faults) {
            assert!(told.starts_with(fault), "{told:?}, not {fault:?}");
        }
    };
    let y_0 = count("y", "exactly 1 token", 0);
    let w_1 = count("w", "exactly 2 tokens", 1);
    begins(failed(true, 0, 2), &[of_no_arc(2), y_0.clone()]);
    begins(
        failed(true, 0, 1),
        &[of_no_arc(1), y_0.clone(), w_1.clone()],
    );
    begins(failed(true, 1, 2), &[of_no_arc(3)]);
    begins(failed(false, 0, 1), &[y_0, w_1]);
}

// ----- each place a net is built from ----------------------------------------------------------

#[cfg(feature = "serde")]
mod built_from {
    use petritype::{Marking, Params, Templates};
    use serde_json::{Value, json};

    use super::*;

    /// `Kitchen`, sound with no capacity and with two faults where it is 1; and a
    /// net around whose place takes one.
    fn templates() -> Templates {
        let mut templates = Templates::new();
        templates.register("Kitchen", |params: &Params| {
            let capacity = params.get("capacity").and_then(Value::as_u64);
            let mut b = NetBuilder::new();
            b.param("capacity", capacity);
            for place in kitchen(&mut b, capacity.map(|capacity| capacity as u32)) {
                b.serializable(place);
            }
            b.build()
        });
        templates
    }

    fn both() -> String {
        [NEVER_PRESENT, NEVER_ROOM].join(ALSO)
    }

    /// A saved kitchen whose capacity is 1.
    fn saved() -> Value {
        let sound = templates()
            .build("Kitchen", &Params::new())
            .expect("a sound kitchen");
        let mut saved = serde_json::to_value(&sound).expect("it saves");
        saved["params"] = json!({"capacity": 1});
        saved["built_with"] = json!({"capacity": 1});
        saved
    }

    #[test]
    fn a_template() {
        let mut params = Params::new();
        params.insert("capacity".to_owned(), json!(1));
        let refused = templates().build("Kitchen", &params).expect_err("faults");
        assert!(refused.to_string().ends_with(&both()), "{refused}");
    }

    #[test]
    fn a_save() {
        let refused = templates().restore(saved()).expect_err("faults");
        assert!(refused.to_string().contains(&both()), "{refused}");
    }

    /// A token that carries a saved net is refused with every fault of it.
    #[test]
    fn a_token_that_arrives() {
        let mut b = NetBuilder::new();
        let kitchens = b.place_nested::<Net>("Kitchens");
        b.serializable(kitchens);
        b.templates(&templates());
        b.exposed();
        let mut around = b.build().expect("a sound net");
        let marking: Marking =
            serde_json::from_value(json!({"Kitchens": [saved()]})).expect("a marking");
        let refused = around.import_marking(&marking).expect_err("faults");
        assert!(refused.to_string().contains(&both()), "{refused}");
        assert_eq!(around.count(kitchens.id()), 0);
    }
}
