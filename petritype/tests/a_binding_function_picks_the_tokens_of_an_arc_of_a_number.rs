//! A binding function may pick the tokens of an arc that takes a number:
//! taking it as `Candidates`, it is handed every free token the arc's
//! filter accepts that no arc the engine picks chose, oldest first, and
//! answers exactly the arc's number of them (`rules/enabling.md` 16, 17,
//! 19). With fewer candidates than the number it is not asked and there is
//! no binding, whether or not tokens in use would make up the number:
//! unlike an arc of a number the engine picks, it waits for none.
//!
//! Worked example 2 of the rules is here: `Load` takes the two heaviest
//! parcels of `Shelf`, which its binding function picks, and a pallet,
//! which the engine picks, while its guard `fits` asks that the parcels
//! are within the pallet's limit.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, PoisonError};

use petritype::control::Value;
use petritype::{
    BindingFunction, BindingFunctionRefusal, BuildError, Candidates, Filter, Guard, Lent, Level,
    Net, NetBuilder, PlaceRef, Priority, Reach, ReadArc, ResetArc, SurveyArc, TakeArc,
    TransitionId, TransitionStatus,
};

#[derive(Debug, Clone, PartialEq)]
struct Parcel {
    name: String,
    weight: u32,
}

#[derive(Debug, Clone, PartialEq)]
struct Pallet {
    name: String,
    limit: u32,
}

const WEIGHTS: [u32; 10] = [3, 9, 4, 9, 1, 7, 2, 8, 5, 6];

/// The first `count` parcels, p1 on.
fn shelf(count: usize) -> Vec<Parcel> {
    WEIGHTS[..count]
        .iter()
        .enumerate()
        .map(|(at, &weight)| Parcel {
            name: format!("p{}", at + 1),
            weight,
        })
        .collect()
}

fn names<'a>(parcels: impl IntoIterator<Item = &'a Parcel>) -> Vec<String> {
    parcels
        .into_iter()
        .map(|parcel| parcel.name.clone())
        .collect()
}

/// A record shared by the functions of a test.
#[derive(Clone)]
struct Record<T>(Arc<Mutex<Vec<T>>>);

impl<T: Clone> Record<T> {
    fn new() -> Record<T> {
        Record(Arc::new(Mutex::new(Vec::new())))
    }

    fn push(&self, item: T) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(item);
    }

    fn all(&self) -> Vec<T> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn clear(&self) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }
}

/// A closure as a binding function of one arc it decides alone: the
/// signature ties what it answers to what it is handed.
fn deciding<T: 'static, F>(f: F) -> F
where
    F: for<'a> Fn(Candidates<'a, T>) -> Option<(Vec<&'a T>,)>,
{
    f
}

/// `heaviest_two`: the two heaviest parcels, the older first among equals,
/// each call recorded by the names it was handed.
fn heaviest(asked: &Record<Vec<String>>) -> BindingFunction {
    let asked = asked.clone();
    BindingFunction::function(
        "heaviest_two",
        ("parcels",),
        ("parcels",),
        deciding(move |parcels: Candidates<'_, Parcel>| {
            asked.push(names(parcels));
            let mut heaviest = parcels.to_vec();
            heaviest.sort_by_key(|parcel| std::cmp::Reverse(parcel.weight));
            heaviest.truncate(2);
            Some((heaviest,))
        }),
    )
}

struct Loading {
    net: Net,
    load: TransitionId,
    weigh: TransitionId,
    shelf: PlaceRef<Parcel>,
    pallets: PlaceRef<Pallet>,
}

/// `Shelf` holds `parcels`; `Pallets` holds `small` (up to 15 kg), then
/// `large` (up to 20); `Load` takes two parcels and a pallet, its guard
/// `fits`, its binding function `binding`, and records what its transition
/// function is handed in `loaded`; `Weigh`, which waits for its launch,
/// reads the parcel named `read`.
fn loading(
    binding: Option<BindingFunction>,
    parcels: Vec<Parcel>,
    loaded: &Record<(Vec<String>, String)>,
    read: &'static str,
) -> Loading {
    let loaded = loaded.clone();
    let mut b = NetBuilder::new();
    let shelf = b.place::<Parcel>("Shelf");
    let pallets = b.place::<Pallet>("Pallets");
    let vans = b.place::<String>("Vans");
    let weighed = b.place::<String>("Weighed");
    b.seed(shelf, parcels);
    b.seed(
        pallets,
        [("small", 15), ("large", 20)].map(|(name, limit)| Pallet {
            name: name.to_owned(),
            limit,
        }),
    );
    let mut load = b.transition(
        "Load",
        (
            TakeArc::new(shelf).list_of(2).named("parcels"),
            TakeArc::new(pallets).named("pallet"),
        ),
        (vans.named("van"),),
        move |parcels: Vec<Lent<Parcel>>, pallet: Lent<Pallet>| {
            loaded.push((names(parcels.iter().map(|p| &**p)), pallet.name.clone()));
            (pallet.name.clone(),)
        },
    );
    load.inline().guard(Guard::function(
        "fits",
        ("parcels", "pallet"),
        |parcels: &[&Parcel], pallet: &Pallet| {
            parcels.iter().map(|parcel| parcel.weight).sum::<u32>() <= pallet.limit
        },
    ));
    if let Some(binding) = binding {
        load.binding_function(binding);
    }
    let load = load.id();
    let weigh = b
        .transition(
            "Weigh",
            (ReadArc::new(shelf)
                .filter(Filter::function("read", move |parcel: &Parcel| {
                    parcel.name == read
                }))
                .named("parcel"),),
            (weighed.named("weighed"),),
            |parcel: &Parcel| (parcel.name.clone(),),
        )
        .inline()
        .waits_for_launch()
        .id();
    let mut net = b.build().expect("the net builds");
    net.check_kept_answers(false);
    Loading {
        net,
        load,
        weigh,
        shelf,
        pallets,
    }
}

fn values<T: Clone + 'static>(net: &Net, place: PlaceRef<T>) -> Vec<T> {
    net.tokens(place.id())
        .map(|(id, _)| net.token::<T>(place.id(), id).unwrap().clone())
        .collect()
}

fn status(net: &Net, transition: TransitionId) -> TransitionStatus {
    net.transition_status(transition)
        .expect("a transition of the net")
}

/// The words a panic of `call` carried, or `None` where it did not panic.
fn panicked<R>(call: impl FnOnce() -> R) -> Option<String> {
    catch_unwind(AssertUnwindSafe(call)).err().map(|payload| {
        payload
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| {
                payload
                    .downcast_ref::<&str>()
                    .map(|words| (*words).to_owned())
            })
            .unwrap_or_default()
    })
}

fn strings(names: &[&str]) -> Vec<String> {
    names.iter().map(|&name| name.to_owned()).collect()
}

// ----- Load: worked example 2 ------------------------------------------------------

#[test]
fn the_guard_sends_the_search_back_to_large_and_the_kept_answer_serves() {
    let asked = Record::new();
    let loaded = Record::new();
    let mut l = loading(Some(heaviest(&asked)), shelf(10), &loaded, "p4");
    l.net.fire(l.load).expect("Load fires");
    assert_eq!(
        asked.all(),
        [names(&shelf(10))],
        "asked once: the engine's next choice hands it the same"
    );
    assert_eq!(
        loaded.all(),
        [(strings(&["p2", "p4"]), "large".to_owned())],
        "the transition function is handed them oldest first"
    );
    assert_eq!(
        names(&values(&l.net, l.shelf)),
        ["p1", "p3", "p5", "p6", "p7", "p8", "p9", "p10"]
    );
    assert_eq!(
        values(&l.net, l.pallets)
            .iter()
            .map(|pallet| pallet.name.as_str())
            .collect::<Vec<_>>(),
        ["small"]
    );
}

#[test]
fn with_no_binding_function_the_engine_picks_p1_and_p2_with_small() {
    let loaded = Record::new();
    let mut l = loading(None, shelf(10), &loaded, "p4");
    l.net.fire(l.load).expect("Load fires");
    assert_eq!(loaded.all(), [(strings(&["p1", "p2"]), "small".to_owned())]);
}

#[test]
fn a_token_being_read_is_no_candidate() {
    let asked = Record::new();
    let loaded = Record::new();
    let mut l = loading(Some(heaviest(&asked)), shelf(10), &loaded, "p4");
    l.net
        .fire(l.weigh)
        .expect("Weigh is reserved")
        .expect("named");
    l.net.fire(l.load).expect("Load fires");
    assert_eq!(
        asked.all().last().cloned().unwrap_or_default(),
        ["p1", "p2", "p3", "p5", "p6", "p7", "p8", "p9", "p10"]
    );
    assert_eq!(loaded.all(), [(strings(&["p2", "p8"]), "large".to_owned())]);
}

#[test]
fn an_answer_of_another_number_or_a_token_twice_is_a_failure() {
    type Answer = for<'a> fn(Candidates<'a, Parcel>) -> Option<(Vec<&'a Parcel>,)>;
    let cases: [(Answer, &str); 3] = [
        (
            |parcels| Some((parcels[..3].to_vec(),)),
            "the binding function \"heaviest_two\" of transition \"Load\" answered 3 tokens for \
             input arc \"parcels\", which takes 2; it answers exactly the arc's number of the \
             tokens it was handed",
        ),
        (
            |parcels| Some((vec![parcels[1], parcels[1]],)),
            "the binding function \"heaviest_two\" of transition \"Load\" answered for input arc \
             \"parcels\" a token it was not handed for that arc, or one token twice; it answers \
             some of the tokens it was handed, each once",
        ),
        (
            |parcels| Some((parcels[..1].to_vec(),)),
            "the binding function \"heaviest_two\" of transition \"Load\" answered 1 token for \
             input arc \"parcels\", which takes 2; it answers exactly the arc's number of the \
             tokens it was handed",
        ),
    ];
    for (answer, words) in cases {
        let made = BindingFunction::function("heaviest_two", ("parcels",), ("parcels",), answer);
        let mut l = loading(Some(made), shelf(10), &Record::new(), "p4");
        let told = status(&l.net, l.load);
        assert_eq!(
            (told.binding_failed, told.enabled),
            (true, false),
            "{words}"
        );
        assert_eq!(panicked(|| l.net.fire(l.load)).as_deref(), Some(words));
        assert_eq!(l.net.count(l.shelf.id()), 10, "nothing taken");
    }
}

#[test]
fn with_one_parcel_on_the_shelf_it_is_not_asked() {
    let asked = Record::new();
    let l = loading(Some(heaviest(&asked)), shelf(1), &Record::new(), "p4");
    let told = status(&l.net, l.load);
    assert_eq!(
        (
            told.enabled,
            told.waiting_for_free_token,
            told.binding_failed
        ),
        (false, false, false)
    );
    assert!(asked.all().is_empty());
}

#[test]
fn where_a_token_in_use_would_make_up_its_number_it_is_not_enabled_until_the_token_is_free() {
    let asked = Record::new();
    let loaded = Record::new();
    let mut l = loading(Some(heaviest(&asked)), shelf(2), &loaded, "p2");
    let weighing = l
        .net
        .fire(l.weigh)
        .expect("Weigh is reserved")
        .expect("named");
    asked.clear();
    let told = status(&l.net, l.load);
    assert_eq!((told.enabled, told.waiting_for_free_token), (false, false));
    assert_eq!(told.held_back, None);
    assert!(
        asked.all().is_empty(),
        "handed fewer candidates than its number, it is not asked"
    );
    l.net
        .launch(weighing.id(), Value::None)
        .expect("Weigh launches");
    l.net.fire(l.load).expect("Load fires");
    assert_eq!(asked.all(), [strings(&["p1", "p2"])]);
    assert_eq!(loaded.all(), [(strings(&["p1", "p2"]), "small".to_owned())]);
}

#[test]
fn an_arc_of_one_token_hands_the_function_its_candidates_and_the_transition_function_the_token() {
    fn lightest(parcel: Candidates<'_, Parcel>) -> Option<(Vec<&Parcel>,)> {
        parcel
            .iter()
            .copied()
            .min_by_key(|each| each.weight)
            .map(|lightest| (vec![lightest],))
    }
    let handed = Record::new();
    let record = handed.clone();
    let mut b = NetBuilder::new();
    let stock = b.place::<Parcel>("Shelf");
    let out = b.place::<String>("Out");
    b.seed(stock, shelf(5));
    b.transition(
        "Ship",
        (TakeArc::new(stock).named("parcel"),),
        (out.named("out"),),
        move |parcel: Lent<Parcel>| {
            record.push((*parcel).clone());
            (parcel.name.clone(),)
        },
    )
    .inline()
    .binding_function(BindingFunction::function(
        "lightest",
        ("parcel",),
        ("parcel",),
        lightest,
    ));
    let mut net = b.build().expect("the net builds");
    net.fire(None).expect("Ship fires");
    assert_eq!(
        handed.all(),
        [Parcel {
            name: "p5".to_owned(),
            weight: 1
        }]
    );
}

// ----- Short of free tokens -----------------------------------------------------------

/// A closure as a binding function handed the pallet too.
fn with_the_pallet<F>(f: F) -> F
where
    F: for<'a> Fn(Candidates<'a, Parcel>, &Pallet) -> Option<(Vec<&'a Parcel>,)>,
{
    f
}

struct ShortOfFree {
    net: Net,
    load: TransitionId,
    idle: TransitionId,
    weigh: TransitionId,
    inspect: Option<TransitionId>,
}

/// `Load`, of priority 1, takes two parcels of the first `parcels`, which
/// `heaviest_two` picks, and the one pallet, which the engine picks;
/// `Idle`, of priority 0, has a job to do. `Weigh` and, where `inspect`,
/// `Inspect`, of priority 2, which wait for their launch, read p2 and the
/// pallet. `heaviest_two`, the guard `light_enough` and the priority
/// `urgency` record each call.
fn short_of_free(asked: &Record<String>, parcels: usize, inspect: bool) -> ShortOfFree {
    let called = |name: &'static str| {
        let asked = asked.clone();
        move |parcels: &[&Parcel], pallet: &Pallet| {
            asked.push(format!(
                "{name}([{}], {})",
                names(parcels.iter().copied()).join(", "),
                pallet.name
            ));
        }
    };
    let (bind, guard, urgency) = (
        called("heaviest_two"),
        called("light_enough"),
        called("urgency"),
    );
    let mut b = NetBuilder::new();
    let shelf_place = b.place::<Parcel>("Shelf");
    let pallets = b.place::<Pallet>("Pallets");
    let vans = b.place::<String>("Vans");
    let weighed = b.place::<String>("Weighed");
    let seen = b.place::<String>("Seen");
    let jobs = b.place::<u32>("Jobs");
    let done = b.place::<u32>("Done");
    b.seed(shelf_place, shelf(parcels));
    b.seed(
        pallets,
        [Pallet {
            name: "small".to_owned(),
            limit: 15,
        }],
    );
    b.seed(jobs, [1]);
    let load = b
        .transition(
            "Load",
            (
                TakeArc::new(shelf_place).list_of(2).named("parcels"),
                TakeArc::new(pallets).named("pallet"),
            ),
            (vans.named("van"),),
            |_: Vec<Lent<Parcel>>, pallet: Lent<Pallet>| (pallet.name.clone(),),
        )
        .inline()
        .guard(Guard::function(
            "light_enough",
            ("parcels", "pallet"),
            move |parcels: &[&Parcel], pallet: &Pallet| {
                guard(parcels, pallet);
                true
            },
        ))
        .priority(Priority::function(
            "urgency",
            ("parcels", "pallet"),
            move |parcels: &[&Parcel], pallet: &Pallet| {
                urgency(parcels, pallet);
                1.0
            },
        ))
        .binding_function(BindingFunction::function(
            "heaviest_two",
            ("parcels", "pallet"),
            ("parcels",),
            with_the_pallet(move |parcels, pallet| {
                let mut heaviest = parcels.to_vec();
                bind(&heaviest, pallet);
                heaviest.sort_by_key(|parcel| std::cmp::Reverse(parcel.weight));
                heaviest.truncate(2);
                Some((heaviest,))
            }),
        ))
        .id();
    let weigh = b
        .transition(
            "Weigh",
            (ReadArc::new(shelf_place)
                .filter(Filter::function("second", |parcel: &Parcel| {
                    parcel.name == "p2"
                }))
                .named("parcel"),),
            (weighed.named("weighed"),),
            |parcel: &Parcel| (parcel.name.clone(),),
        )
        .inline()
        .waits_for_launch()
        .priority(2.0)
        .id();
    let inspect = inspect.then(|| {
        b.transition(
            "Inspect",
            (ReadArc::new(pallets).named("pallet"),),
            (seen.named("seen"),),
            |pallet: &Pallet| (pallet.name.clone(),),
        )
        .inline()
        .waits_for_launch()
        .priority(2.0)
        .id()
    });
    let idle = b
        .transition(
            "Idle",
            (TakeArc::new(jobs).named("job"),),
            (done.named("done"),),
            |job: Lent<u32>| (*job,),
        )
        .inline()
        .id();
    let mut net = b.build().expect("the net builds");
    net.check_kept_answers(false);
    ShortOfFree {
        net,
        load,
        idle,
        weigh,
        inspect,
    }
}

impl ShortOfFree {
    /// The status of `Load` and of `Idle`, of one listing.
    fn listing(&self) -> (TransitionStatus, TransitionStatus) {
        let each = self.net.transition_statuses();
        let of = |transition: TransitionId| each[transition.index() as usize].clone();
        (of(self.load), of(self.idle))
    }
}

#[test]
fn its_arc_short_holds_nothing_back_and_no_function_is_asked_of_tokens_in_use() {
    let asked = Record::new();
    let mut s = short_of_free(&asked, 2, false);
    let weighing = s
        .net
        .fire(s.weigh)
        .expect("Weigh is reserved")
        .expect("named");
    asked.clear();
    let (load, idle) = s.listing();
    assert_eq!(
        (
            load.enabled,
            load.waiting_for_free_token,
            load.firable,
            load.priority
        ),
        (false, false, false, None)
    );
    assert!(
        idle.firable && idle.outranked_by.is_none(),
        "Load has no binding, so it holds Idle back by none"
    );
    assert_eq!(
        asked.all(),
        Vec::<String>::new(),
        "no guard, priority or binding function is asked about p2, which is in use"
    );
    s.net
        .launch(weighing.id(), Value::None)
        .expect("Weigh launches");
    assert!(s.listing().0.enabled, "p2 is free");
    assert_eq!(
        asked.all(),
        [
            "heaviest_two([p1, p2], small)",
            "light_enough([p1, p2], small)",
            "urgency([p1, p2], small)"
        ]
    );
}

#[test]
fn the_engine_s_arc_short_beside_its_arc_with_enough_waits_for_a_free_token() {
    let asked = Record::new();
    let mut s = short_of_free(&asked, 3, true);
    s.net.fire(s.weigh).expect("Weigh is reserved");
    s.net.fire(s.inspect).expect("Inspect is reserved");
    asked.clear();
    let (load, idle) = s.listing();
    assert_eq!(
        (
            load.enabled,
            load.enabling_degree,
            load.waiting_for_free_token
        ),
        (true, 0, true),
        "the pallet, which the engine picks, is in use: it waits, as without a binding function"
    );
    assert_eq!(
        idle.outranked_by.map(|outranker| outranker.transition),
        Some(s.load)
    );
    assert_eq!(
        asked.all(),
        [
            "heaviest_two([p1, p3], small)",
            "light_enough([p1, p3], small)",
            "urgency([p1, p3], small)"
        ],
        "asked of the pallet in use, its own arc's candidates free"
    );
}

#[test]
fn both_arcs_short_it_is_not_enabled() {
    let asked = Record::new();
    let mut s = short_of_free(&asked, 2, true);
    s.net.fire(s.weigh).expect("Weigh is reserved");
    s.net.fire(s.inspect).expect("Inspect is reserved");
    asked.clear();
    let (load, idle) = s.listing();
    assert_eq!((load.enabled, load.waiting_for_free_token), (false, false));
    assert!(idle.firable && idle.outranked_by.is_none());
    assert_eq!(asked.all(), Vec::<String>::new());
}

// ----- Two arcs it decides on one place --------------------------------------------

/// A closure as a binding function of two arcs it decides.
fn deciding_two<F>(f: F) -> F
where
    F: for<'a> Fn(Candidates<'a, u32>, Candidates<'a, u32>) -> Option<(Vec<&'a u32>, Vec<&'a u32>)>,
{
    f
}

/// `Split` takes one token along `first`, which declares a list of 1, and
/// two along `second`, both from `Stock`, which holds 1 to 4, both decided
/// by `binding`.
fn split(binding: BindingFunction) -> (Net, PlaceRef<u32>) {
    let mut b = NetBuilder::new();
    let stock = b.place::<u32>("Stock");
    let out = b.place::<u32>("Out");
    b.seed(stock, [1, 2, 3, 4]);
    b.transition(
        "Split",
        (
            TakeArc::new(stock).list_of(1).named("first"),
            TakeArc::new(stock).list_of(2).named("second"),
        ),
        (out.named("out"),),
        |first: Vec<Lent<u32>>, second: Vec<Lent<u32>>| {
            (u32::try_from(first.len() + second.len()).unwrap_or(0),)
        },
    )
    .inline()
    .binding_function(binding);
    let mut net = b.build().expect("the net builds");
    net.check_kept_answers(false);
    (net, stock)
}

#[test]
fn two_arcs_it_decides_on_one_place_are_handed_the_same_candidates() {
    let handed = Record::new();
    let record = handed.clone();
    let apart = deciding_two(move |first, second| {
        record.push((
            first.iter().map(|x| **x).collect::<Vec<_>>(),
            second.iter().map(|x| **x).collect::<Vec<_>>(),
        ));
        Some((vec![first[2]], vec![second[0], second[1]]))
    });
    let (mut net, stock) = split(BindingFunction::function(
        "apart",
        ("first", "second"),
        ("first", "second"),
        apart,
    ));
    net.fire(None).expect("Split fires");
    assert_eq!(handed.all(), [(vec![1, 2, 3, 4], vec![1, 2, 3, 4])]);
    assert_eq!(values(&net, stock), [4]);
}

#[test]
fn one_token_answered_for_two_arcs_it_decides_is_a_failure() {
    let both = deciding_two(|first, second| Some((vec![first[0]], vec![second[0], second[1]])));
    let (mut net, _) = split(BindingFunction::function(
        "both",
        ("first", "second"),
        ("first", "second"),
        both,
    ));
    assert!(status(&net, TransitionId::new(0)).binding_failed);
    assert_eq!(
        panicked(|| net.fire(None)).as_deref(),
        Some(
            "the binding function \"both\" of transition \"Split\" answered one token for two \
             arcs on place \"Stock\"; a token is taken along one arc"
        )
    );
}

#[test]
fn two_reset_arcs_it_decides_share_a_place() {
    let halves = deciding_two(|low, high| {
        Some((
            low.iter().copied().filter(|token| **token < 3).collect(),
            high.iter().copied().filter(|token| **token >= 3).collect(),
        ))
    });
    let mut b = NetBuilder::new();
    let stock = b.place::<u32>("Stock");
    let out = b.place::<i64>("Out");
    b.seed(stock, [1, 2, 3, 4]);
    b.transition(
        "Halve",
        (
            ResetArc::new(stock).named("low"),
            ResetArc::new(stock).named("high"),
        ),
        (out.named("out"),),
        |low: Vec<Lent<u32>>, high: Vec<Lent<u32>>| (low.len() as i64 - high.len() as i64,),
    )
    .inline()
    .binding_function(BindingFunction::function(
        "halves",
        ("low", "high"),
        ("low", "high"),
        halves,
    ));
    let mut net = b.build().expect("the net builds");
    net.fire(None).expect("Halve fires");
    assert_eq!(values(&net, stock), Vec::<u32>::new());
    assert_eq!(values(&net, out), [0]);
}

#[test]
fn two_reset_arcs_on_a_place_are_refused_unless_it_decides_both() {
    fn none(other: &u32) -> Option<()> {
        let _ = other;
        None
    }
    fn low_only(low: Candidates<'_, u32>) -> Option<(Vec<&u32>,)> {
        Some((low.to_vec(),))
    }
    fn high_only(high: Candidates<'_, u32>) -> Option<(Vec<&u32>,)> {
        Some((high.to_vec(),))
    }
    let made = [
        BindingFunction::function("partly", ("other",), (), none),
        BindingFunction::function("partly", ("low",), ("low",), low_only),
        BindingFunction::function("partly", ("high",), ("high",), high_only),
    ];
    for binding in made {
        let mut b = NetBuilder::new();
        let stock = b.place::<u32>("Stock");
        let other = b.place::<u32>("Other");
        let out = b.place::<u32>("Out");
        b.seed(stock, [1, 2]);
        b.seed(other, [5]);
        b.transition(
            "Halve",
            (
                ResetArc::new(stock).named("low"),
                ResetArc::new(stock).named("high"),
                TakeArc::new(other).named("other"),
            ),
            (out.named("out"),),
            |_: Vec<Lent<u32>>, _: Vec<Lent<u32>>, other: Lent<u32>| (*other,),
        )
        .inline()
        .binding_function(binding);
        match b.build() {
            Err(error @ BuildError::ArcCannotSharePlace { .. }) => assert_eq!(
                error.to_string(),
                "transition \"Halve\" reads place \"Stock\" through two ResetArcs; a transition \
                 has at most one ResetArc and one SurveyArc on a place"
            ),
            other => panic!("not refused as two reset arcs: {other:?}"),
        }
    }
}

#[test]
fn two_survey_arcs_on_a_place_are_refused_still() {
    fn low_only(low: Candidates<'_, u32>) -> Option<(Vec<&u32>,)> {
        let _ = low;
        None
    }
    let mut b = NetBuilder::new();
    let stock = b.place::<u32>("Stock");
    let out = b.place::<u32>("Out");
    b.seed(stock, [1, 2]);
    b.transition(
        "Look",
        (
            ResetArc::new(stock).named("low"),
            SurveyArc::new(stock).named("a"),
            SurveyArc::new(stock).named("b"),
        ),
        (out.named("out"),),
        |low: Vec<Lent<u32>>, _: Vec<&u32>, _: Vec<&u32>| (u32::try_from(low.len()).unwrap_or(0),),
    )
    .inline()
    .binding_function(BindingFunction::function(
        "both",
        ("low",),
        ("low",),
        low_only,
    ));
    match b.build() {
        Err(error @ BuildError::ArcCannotSharePlace { .. }) => assert_eq!(
            error.to_string(),
            "transition \"Look\" reads place \"Stock\" through two SurveyArcs; a transition has \
             at most one ResetArc and one SurveyArc on a place"
        ),
        other => panic!("not refused as two survey arcs: {other:?}"),
    }
}

// ----- Refused when the net is built -----------------------------------------------

/// The refusal of a net refused for the binding function of `transition`,
/// and its words.
fn refused(built: Result<Net, BuildError>, transition: &str) -> (BindingFunctionRefusal, String) {
    match built {
        Err(error @ BuildError::BindingFunctionRefused { .. }) => {
            let words = error.to_string();
            let BuildError::BindingFunctionRefused {
                transition: of,
                refusal,
                ..
            } = error
            else {
                unreachable!()
            };
            assert_eq!(of, transition, "{words}");
            (*refusal, words)
        }
        Err(other) => panic!("refused for something else: {other}"),
        Ok(_) => panic!("the net was built"),
    }
}

#[derive(Debug, Clone)]
struct Boxed {
    zone: i64,
}

#[test]
fn same_key_on_an_arc_it_picks_is_refused() {
    fn pick(first: Candidates<'_, Boxed>) -> Option<(Vec<&Boxed>,)> {
        let _ = first;
        None
    }
    fn pick_second(second: Candidates<'_, Boxed>) -> Option<(Vec<&Boxed>,)> {
        let _ = second;
        None
    }
    let words = |arc: &str, other: &str| {
        format!(
            "the binding function \"pick\" of transition \"Pair\" decides input arc {arc:?}, which \
             the guard's same_key pairs by its key \"zone\" with input arc {other:?}; an arc \
             whose tokens the binding function picks is paired by no same_key: pair the tokens \
             in the binding function, or leave the arc to the engine"
        )
    };
    for (binding, arc, other) in [
        (
            BindingFunction::function("pick", ("first",), ("first",), pick),
            "first",
            "second",
        ),
        (
            BindingFunction::function("pick", ("second",), ("second",), pick_second),
            "second",
            "first",
        ),
    ] {
        let mut b = NetBuilder::new();
        let a = b.place::<Boxed>("A");
        let bb = b.place::<Boxed>("B");
        let out = b.place::<i64>("Out");
        b.key(a, "zone", |token: &Boxed| token.zone);
        b.key(bb, "zone", |token: &Boxed| token.zone);
        b.seed(a, [Boxed { zone: 1 }]);
        b.seed(bb, [Boxed { zone: 1 }]);
        b.transition(
            "Pair",
            (
                TakeArc::new(a).named("first"),
                TakeArc::new(bb).named("second"),
            ),
            (out.named("out"),),
            |first: Lent<Boxed>, _: Lent<Boxed>| (first.zone,),
        )
        .inline()
        .guard(Guard::same_key(("first", "zone"), ("second", "zone")))
        .binding_function(binding);
        let (refusal, said) = refused(b.build(), "Pair");
        assert_eq!(
            refusal,
            BindingFunctionRefusal::PairedBySameKey {
                function: "pick".to_owned(),
                arc: arc.to_owned(),
                key: "zone".to_owned(),
                other: other.to_owned()
            }
        );
        assert_eq!(said, words(arc, other));
    }
}

#[test]
fn a_survey_it_reads_on_a_place_where_an_arc_it_picks_takes_is_refused() {
    fn pick<'a>(first: Candidates<'a, u32>, seen: &[&u32]) -> Option<(Vec<&'a u32>,)> {
        let _ = (first, seen);
        None
    }
    let mut b = NetBuilder::new();
    let a = b.place::<u32>("A");
    let out = b.place::<u32>("Out");
    b.seed(a, [1, 2]);
    b.transition(
        "T",
        (
            TakeArc::new(a).list_of(1).named("first"),
            SurveyArc::new(a).named("seen"),
        ),
        (out.named("out"),),
        |_: Vec<Lent<u32>>, seen: Vec<&u32>| (u32::try_from(seen.len()).unwrap_or(0),),
    )
    .inline()
    .binding_function(BindingFunction::function(
        "pick",
        ("first", "seen"),
        ("first",),
        pick,
    ));
    let (refusal, words) = refused(b.build(), "T");
    assert_eq!(
        refusal,
        BindingFunctionRefusal::SurveyBesideTake {
            function: "pick".to_owned(),
            arc: "seen".to_owned(),
            place: "A".to_owned(),
            takes: "first".to_owned(),
            picks: true
        }
    );
    assert_eq!(
        words,
        "the binding function \"pick\" of transition \"T\" asks for \"seen\", a survey arc on \
         place \"A\", where input arc \"first\" takes the tokens it picks: the survey reads what \
         the firing's takes leave, and so what the function's own answer leaves, which it cannot \
         be handed before it answers"
    );
}

// ----- What it reads -----------------------------------------------------------------

/// The seven figures of a level, in the order the rules name them.
type Figures = (i64, i64, i64, i64, Option<i64>, i64, Option<i64>);

#[test]
fn its_answer_is_asked_again_once_a_firing_that_took_from_its_place_lands() {
    let asked = Record::new();
    let record = asked.clone();
    let mut b = NetBuilder::new();
    let stock = b.place::<u32>("Stock");
    let out = b.place::<u32>("Out");
    let held = b.place::<u32>("Held");
    b.seed(stock, [1, 2, 3]);
    let hold = b
        .transition(
            "Hold",
            (TakeArc::new(stock).named("x"),),
            (held.named("x"),),
            |x: Lent<u32>| (*x,),
        )
        .inline()
        .waits_for_launch()
        .id();
    let take = b
        .transition(
            "Take",
            (TakeArc::new(stock).list_of(1).named("xs"),),
            (out.named("count"),),
            |xs: Vec<Lent<u32>>| (u32::try_from(xs.len()).unwrap_or(0),),
        )
        .inline()
        .binding_function(BindingFunction::function(
            "while_none_out",
            ("xs",),
            ("xs",),
            deciding(move |xs: Candidates<'_, u32>| {
                record.push(xs.level().out);
                (xs.level().out == 0).then(|| (xs.iter().copied().take(1).collect(),))
            }),
        ))
        .id();
    let mut net = b.build().expect("the net builds");
    net.check_kept_answers(false);
    let holding = net.fire(hold).expect("Hold is reserved").expect("named");
    assert!(!status(&net, take).enabled);
    assert_eq!(asked.all().last(), Some(&1));
    net.launch(holding.id(), Value::None)
        .expect("Hold launches");
    assert!(status(&net, take).enabled);
    assert_eq!(asked.all().last(), Some(&0));
}

#[test]
fn a_level_is_handed_with_the_candidates_of_an_arc_of_a_number() {
    let handed = Record::new();
    let record = handed.clone();
    let mut b = NetBuilder::new();
    let stock = b.place::<u32>("Stock");
    let out = b.place::<u32>("Out");
    b.minimum(stock, 1);
    b.seed(stock, [1, 2, 3]);
    let take = b
        .transition(
            "Take",
            (TakeArc::new(stock).list_of(2).named("xs"),),
            (out.named("count"),),
            |xs: Vec<Lent<u32>>| (u32::try_from(xs.len()).unwrap_or(0),),
        )
        .inline()
        .binding_function(BindingFunction::function(
            "look",
            ("xs",),
            ("xs",),
            deciding(move |xs: Candidates<'_, u32>| {
                record.push(*xs.level());
                Some((xs.iter().copied().take(2).collect(),))
            }),
        ))
        .id();
    let mut net = b.build().expect("the net builds");
    net.check_kept_answers(false);
    assert!(status(&net, take).enabled);
    let level: Vec<Figures> = handed
        .all()
        .iter()
        .map(|level: &Level<i64>| {
            (
                level.amount,
                level.out,
                level.coming,
                level.minimum,
                level.capacity,
                level.available,
                level.room,
            )
        })
        .collect();
    assert_eq!(level, [(3, 0, 0, 1, None, 2, None)]);
}

/// A unit: `Box`, a port, of capacity 2, holding `full` tokens.
fn unit(full: u32) -> Net {
    let mut b = NetBuilder::new();
    let inside = b.place::<u32>("Box");
    b.port(inside);
    b.capacity(inside, 2);
    b.seed(inside, 0..full);
    b.build().expect("a unit")
}

#[test]
fn a_token_whose_net_lacks_the_room_its_reach_needs_is_no_candidate() {
    let handed = Record::new();
    let record = handed.clone();
    let mut b = NetBuilder::new();
    let units = b.place_nested::<Net>("Units");
    let out = b.place::<u32>("Out");
    b.seed(units, [unit(2), unit(1), unit(0)]);
    let fill = b
        .transition(
            "Fill",
            (TakeArc::new(units)
                .list_of(1)
                .reaching([Reach::new("Box").count(1)])
                .named("units"),),
            (out.named("out"),),
            |units: Vec<Lent<Net>>| (u32::try_from(units.len()).unwrap_or(0),),
        )
        .inline()
        .binding_function(BindingFunction::function(
            "roomy",
            ("units",),
            ("units",),
            deciding(move |units: Candidates<'_, Net>| {
                record.push(
                    units
                        .iter()
                        .map(|unit| unit.count(unit.place_named("Box").expect("a box")))
                        .collect::<Vec<usize>>(),
                );
                Some((units.iter().copied().take(1).collect(),))
            }),
        ))
        .id();
    let mut net = b.build().expect("the net builds");
    net.check_kept_answers(false);
    assert!(status(&net, fill).enabled);
    assert_eq!(
        handed.all(),
        [vec![1, 0]],
        "the full unit is no candidate: the half and the empty ones are"
    );
}
