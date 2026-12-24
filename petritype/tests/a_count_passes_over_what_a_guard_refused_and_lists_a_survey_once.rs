//! A count of the times of a batch firing, and of an enabling degree, passes
//! over what a guard refused and lists a survey once
//! (`petritype/src/aside.rs`): it finds what a search that looks at every
//! token would, and asks each guard what it would ask. How much it looks at
//! is counted beside the search.

use std::sync::{Arc, Mutex};

use petritype::{Filter, Guard, Launch, Lent, Net, NetBuilder, SurveyArc, TakeArc};

/// Which tokens each firing was handed.
type Handed<T> = Arc<Mutex<Vec<T>>>;

fn built(mut b: NetBuilder) -> Net {
    b.exposed();
    b.build().expect("the net builds")
}

fn fire(net: &mut Net) {
    let t = net.transition_named("T").unwrap();
    net.fire_with(t, Launch::WAIT).expect("it fires");
}

/// `x`, `y` and `z` take from one place, `z` odd tokens alone. The second
/// firing of the degree goes back twice: with 7 and 8, then 7 and 10, given
/// to `x` and `y`, the guard refuses 10 and 8; with 8 and 7 the 10 left is
/// refused already, and `y` leaves 7 for `z`.
#[test]
fn a_search_goes_back_for_a_token_though_all_that_is_left_was_refused_before() {
    let handed: Handed<(u32, u32, u32)> = Handed::default();
    let note = Arc::clone(&handed);
    let mut b = NetBuilder::new();
    let s = b.place::<u32>("S");
    b.seed(s, [1, 2, 3, 7, 8, 10]);
    let arcs = (
        TakeArc::new(s).named("x"),
        TakeArc::new(s).named("y"),
        TakeArc::new(s).named("z"),
    );
    b.transition(
        "T",
        arcs,
        (),
        move |x: Lent<u32>, y: Lent<u32>, z: Lent<u32>| {
            note.lock().unwrap().push((*x, *y, *z));
        },
    )
    .inline()
    .auto_concurrency(3)
    .guard(Guard::function("odd", ("z",), |z: &u32| z % 2 == 1));
    let mut net = built(b);
    assert_eq!(net.transition_statuses()[0].enabling_degree, 2);
    fire(&mut net);
    fire(&mut net);
    assert_eq!(*handed.lock().unwrap(), [(1, 2, 3), (8, 10, 7)]);
}

/// `differ` names two arcs and stands before `odd`, which names one: a token
/// that `odd` refuses is still handed to `differ` with every other `x`.
#[test]
fn a_guard_of_two_arcs_is_still_asked_of_a_token_that_a_guard_after_it_refuses() {
    let asked: Handed<(u32, u32)> = Handed::default();
    let note = Arc::clone(&asked);
    let mut b = NetBuilder::new();
    let (r, s) = (b.place::<u32>("R"), b.place::<u32>("S"));
    b.seed(r, [1, 2, 3]);
    b.seed(s, [2, 1, 4]);
    let arcs = (TakeArc::new(r).named("x"), TakeArc::new(s).named("y"));
    b.transition("T", arcs, (), |_: Lent<u32>, _: Lent<u32>| ())
        .inline()
        .auto_concurrency(3)
        .guard(Guard::all_of([
            Guard::function("above", ("y",), |y: &u32| *y > 0),
            Guard::function("differ", ("x", "y"), move |x: &u32, y: &u32| {
                note.lock().unwrap().push((*x, *y));
                (*x, *y) != (1, 1)
            }),
            Guard::function("odd", ("y",), |y: &u32| y % 2 == 1),
        ]));
    let mut net = built(b);
    net.check_kept_answers(false);
    asked.lock().unwrap().clear();
    assert_eq!(net.transition_statuses()[0].enabling_degree, 1);
    assert_eq!(
        *asked.lock().unwrap(),
        [(1, 2), (1, 1), (1, 4), (2, 2), (2, 1), (3, 2), (3, 4),]
    );
}

fn not_the_oldest(x: &u32) -> bool {
    *x > 5
}

fn odd(x: &u32) -> bool {
    x % 2 == 1
}

/// Two times take 5 and 6, then 7 and 8; the survey reads what the last of
/// them leaves, those its filter accepts alone.
#[test]
fn a_survey_reads_what_the_times_of_its_batch_firing_leave() {
    type Case = (Option<fn(&u32) -> bool>, [&'static [u32]; 2]);
    let cases: [Case; 3] = [
        (None, [&[7, 8, 9], &[9]]),
        (Some(not_the_oldest), [&[7, 8, 9], &[9]]),
        (Some(odd), [&[7, 9], &[9]]),
    ];
    for (filter, left) in cases {
        let handed: Handed<(Vec<u32>, Vec<u32>)> = Handed::default();
        let note = Arc::clone(&handed);
        let mut b = NetBuilder::new();
        let s = b.place::<u32>("S");
        b.seed(s, 5..10);
        let survey = match filter {
            Some(filter) => SurveyArc::new(s).filter(Filter::function("f", filter)),
            None => SurveyArc::new(s),
        };
        let arcs = (TakeArc::new(s).list_of(1).named("x"), survey.named("rest"));
        b.transition("T", arcs, (), move |x: Vec<Lent<u32>>, rest: Vec<&u32>| {
            let x = x.iter().map(|x| **x).collect();
            let rest = rest.into_iter().copied().collect();
            note.lock().unwrap().push((x, rest));
        })
        .inline()
        .batch()
        .batch_at_most(2);
        let mut net = built(b);
        fire(&mut net);
        fire(&mut net);
        let expected = [
            (vec![5, 6], left[0].to_vec()),
            (vec![7, 8], left[1].to_vec()),
        ];
        assert_eq!(*handed.lock().unwrap(), expected);
    }
}

/// A survey that must read two leaves two its filter accepts: of 3 and 4 the
/// last time takes the younger.
#[test]
fn a_survey_that_must_read_two_bounds_the_times() {
    let times = |filter: Option<Filter>| {
        let mut b = NetBuilder::new();
        let s = b.place::<u32>("S");
        b.seed(s, 0..6);
        let survey = SurveyArc::new(s).at_least(2);
        let survey = match filter {
            Some(filter) => survey.filter(filter),
            None => survey,
        };
        let taken: Handed<Vec<u32>> = Handed::default();
        let note = Arc::clone(&taken);
        let arcs = (TakeArc::new(s).list_of(1).named("x"), survey.named("rest"));
        b.transition("T", arcs, (), move |x: Vec<Lent<u32>>, _: Vec<&u32>| {
            note.lock().unwrap().push(x.iter().map(|x| **x).collect());
        })
        .inline()
        .batch();
        let mut net = built(b);
        fire(&mut net);
        let mut taken = taken.lock().unwrap();
        taken.remove(0)
    };
    assert_eq!(times(None), [0, 1, 2, 3]);
    assert_eq!(times(Some(Filter::function("odd", odd))), [0, 1, 2, 4]);
}

/// A guard that is handed the survey is handed what each time leaves.
#[test]
fn a_guard_is_handed_what_each_time_leaves_a_survey() {
    let asked: Handed<Vec<u32>> = Handed::default();
    let note = Arc::clone(&asked);
    let mut b = NetBuilder::new();
    let s = b.place::<u32>("S");
    b.seed(s, 0..4);
    let arcs = (
        TakeArc::new(s).list_of(1).named("x"),
        SurveyArc::new(s).named("rest"),
    );
    b.transition("T", arcs, (), |_: Vec<Lent<u32>>, _: Vec<&u32>| ())
        .inline()
        .batch()
        .guard(Guard::function(
            "more",
            ("rest",),
            move |rest: &[&u32]| {
                note.lock()
                    .unwrap()
                    .push(rest.iter().map(|x| **x).collect());
                rest.len() > 1
            },
        ));
    let mut net = built(b);
    net.check_kept_answers(false);
    asked.lock().unwrap().clear();
    fire(&mut net);
    let first: Vec<Vec<u32>> = asked.lock().unwrap()[..3].to_vec();
    assert_eq!(first, [vec![1, 2, 3], vec![2, 3], vec![3]]);
}
