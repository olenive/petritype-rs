//! Filters as functions on reset and survey arcs, and keys that
//! may be absent as the index keeps them.

use std::sync::{Arc, Mutex};

use petritype::{
    BuildError, Command, Filter, FilterRefusal, Lent, Net, NetBuilder, NetError, PlaceRef, Query,
    ReadArc, ResetArc, SurveyArc, TakeArc,
};

use crate::support;
use support::Waiting;

#[derive(Debug, Clone, PartialEq)]
struct Crate {
    label: &'static str,
    kilos: u32,
    owner: Option<&'static str>,
}

fn crate_(label: &'static str, kilos: u32, owner: Option<&'static str>) -> Crate {
    Crate {
        label,
        kilos,
        owner,
    }
}

/// The two lightest of the crates handed, returned heaviest first, so that
/// the order they come back in is not the order they were handed in.
fn two_lightest<'a>(crates: &[&'a Crate]) -> Vec<&'a Crate> {
    let mut lightest = crates.to_vec();
    lightest.sort_by_key(|c| c.kilos);
    lightest.truncate(2);
    lightest.reverse();
    lightest
}

/// A survey arc with a filter over all lends the transition function what
/// the filter returned, oldest first, and leaves every crate where it is.
#[test]
fn a_survey_arc_lends_what_its_filter_over_all_returns_oldest_first() {
    let mut b = NetBuilder::new();
    let yard = b.place::<Crate>("Yard");
    let tickets = b.place::<u32>("Tickets");
    let seen = b.place::<String>("Seen");
    b.seed(
        yard,
        [
            crate_("a", 30, None),
            crate_("b", 10, None),
            crate_("c", 20, None),
        ],
    );
    b.seed(tickets, [1]);
    b.transition(
        "look",
        (
            TakeArc::new(tickets).named("ticket"),
            SurveyArc::new(yard)
                .filter_all("two_lightest", two_lightest)
                .named("crates"),
        ),
        (seen.named("seen"),),
        |_: Lent<u32>, crates: Vec<&Crate>| {
            let labels: Vec<&str> = crates.iter().map(|c| c.label).collect();
            (labels.join(" "),)
        },
    );
    let mut net = b.build().unwrap();
    net.step_one().unwrap();
    let (token, _) = net.tokens(seen.id()).next().unwrap();
    assert_eq!(
        net.token::<String>(seen.id(), token).map(String::as_str),
        Some("b c"),
        "c and b returned, handed oldest first"
    );
    assert_eq!(net.count(yard.id()), 3, "a survey takes nothing");
}

/// A reset arc's least counts what its filter over all returns, not what
/// its place holds.
#[test]
fn a_least_counts_what_the_filter_over_all_returns() {
    let mut b = NetBuilder::new();
    let yard = b.place::<Crate>("Yard");
    let out = b.place::<Crate>("Out");
    b.port(yard);
    let clear = b
        .transition(
            "clear",
            (ResetArc::new(yard)
                .at_least(2)
                .filter_all("the_light", |crates: &[&Crate]| {
                    crates.iter().copied().filter(|c| c.kilos < 15).collect()
                })
                .named("crates"),),
            (out.named("out").passing_on("crates"),),
            |crates: Vec<Lent<Crate>>| (crates.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
        )
        .id();
    let mut net = b.build().unwrap();
    net.put(yard, crate_("a", 30, None));
    net.put(yard, crate_("b", 10, None));
    net.put(yard, crate_("c", 40, None));
    assert!(
        !net.transition_status(clear).unwrap().enabled,
        "three crates, one light"
    );
    net.put(yard, crate_("d", 5, None));
    assert!(net.transition_status(clear).unwrap().enabled);
    net.step_one().unwrap();
    let left: Vec<&str> = net
        .tokens(yard.id())
        .map(|(t, _)| net.token::<Crate>(yard.id(), t).unwrap().label)
        .collect();
    assert_eq!(left, ["a", "c"]);
}

fn values(net: &Net, place: PlaceRef<u32>) -> Vec<u32> {
    net.tokens(place.id())
        .map(|(token, _)| *net.token::<u32>(place.id(), token).unwrap())
        .collect()
}

/// `T`'s reset arc on `P`, `[1, 2, 3, 5]`, has a filter over all that
/// returns the odd tokens, and a limit holds it to the oldest two: a
/// minimum of 2 on `P`, or a capacity of 2 on `Out`, which it passes all it
/// takes on to. A reserved firing reads 1, which it would take, 2, which its
/// filter refuses, or 5, which the limit cuts. Its filter is handed no token
/// in use, so it waits for that token; once the reader is cancelled it
/// takes 1 and 3.
#[test]
fn a_reset_arc_whose_filter_is_over_all_waits_under_a_limit_while_any_token_is_in_use() {
    for minimum in [true, false] {
        for read in [1, 2, 5] {
            let case = format!("minimum: {minimum}, read: {read}");
            let handed: Arc<Mutex<Vec<Vec<u32>>>> = Arc::default();
            let mut b = NetBuilder::new();
            let p = b.place::<u32>("P");
            let out = b.place::<u32>("Out");
            b.seed(p, [1, 2, 3, 5]);
            if minimum {
                b.minimum(p, 2);
            } else {
                b.capacity(out, 2);
            }
            let hold = b
                .transition(
                    "Hold",
                    (ReadArc::new(p)
                        .filter(Filter::function("it", move |n: &u32| *n == read))
                        .named("seen"),),
                    (),
                    |_: &u32| {},
                )
                .waits_for_launch()
                .id();
            let into = Arc::clone(&handed);
            let t = b
                .transition(
                    "T",
                    (ResetArc::new(p)
                        .filter_all("odd", move |tokens: &[&u32]| {
                            into.lock()
                                .unwrap()
                                .push(tokens.iter().map(|n| **n).collect());
                            tokens.iter().copied().filter(|n| *n % 2 == 1).collect()
                        })
                        .named("rest"),),
                    (out.named("out").passing_on("rest"),),
                    |rest: Vec<Lent<u32>>| {
                        (rest.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),)
                    },
                )
                .id();
            let mut net = b.build().unwrap();
            // Recorded, so not checked: the check asks every function again.
            net.check_kept_answers(false);
            let reserved = net.fire(hold).unwrap().expect("reserved");
            handed.lock().unwrap().clear();
            let status = net.transition_status(t).unwrap();
            assert!(status.enabled, "{case}");
            assert_eq!(status.enabling_degree, 0, "{case}");
            assert!(status.waiting_for_free_token, "{case}");
            // The search for a launch comes first and hands the filter no
            // token in use; the search that counts tokens in use, last, hands
            // it the token read, with every other.
            let asked = std::mem::take(&mut *handed.lock().unwrap());
            let (counting, launch) = asked.split_last().expect("the filter was asked");
            assert_eq!(
                counting,
                &[1, 2, 3, 5],
                "{case}: the filter was handed {asked:?}"
            );
            assert!(
                launch.iter().all(|tokens| !tokens.contains(&read)),
                "{case}: the search for a launch handed {launch:?}"
            );
            let refused = net.fire_and_wait(t).unwrap_err();
            assert!(
                matches!(
                    &refused,
                    NetError::TokensBeingRead {
                        transition, reader: Some((reader, _)), firing: Some(firing), takes, ..
                    } if *transition == t && *reader == hold && *firing == reserved.id()
                        && *takes == (read == 1)
                ),
                "{case}: {refused:?}"
            );
            let (what, why) = if read == 1 {
                (
                    "a token it would take",
                    "a firing that takes a token needs it alone, and one being read is held, \
                     shared, until its firing lands",
                )
            } else {
                (
                    "a token its filter would be handed",
                    "its filter is handed every token the other arcs leave, none in use, so it \
                     waits while one is",
                )
            };
            assert_eq!(
                refused.to_string(),
                format!(
                    "transition \"T\" waits for a free token: firing {} of transition \"Hold\" \
                     reads {what}, until it lands, and {why}. Fire it again once that firing has \
                     landed",
                    reserved.id()
                ),
                "{case}"
            );
            assert_eq!(values(&net, p), [1, 2, 3, 5], "{case}");
            net.apply(Command::cancel(hold)).unwrap();
            net.fire_and_wait(t).unwrap();
            assert_eq!(values(&net, out), [1, 3], "{case}");
            assert_eq!(values(&net, p), [2, 5], "{case}");
        }
    }
}

/// `T`'s reset arc on `P`, `[1, 2, 3, 5]`, alone, beside a take there or
/// beside a survey there, has a filter over all that returns the odd tokens,
/// and no limit bounds it. A reserved firing reads 2, which its filter would
/// refuse: its filter is handed no token in use, so it cannot say so, and `T`
/// waits for 2, refused as for a token being read, which it would hand its
/// filter, not take. A survey arc reads what the reset arc leaves, so it
/// leaves the reset arc's filter every token.
#[test]
fn a_reset_arc_whose_filter_is_over_all_waits_while_a_token_it_is_not_handed_is_in_use() {
    for beside in ["alone", "a take", "a survey"] {
        let mut b = NetBuilder::new();
        let p = b.place::<u32>("P");
        let seen = b.place::<String>("Seen");
        b.seed(p, [1, 2, 3, 5]);
        let hold = b
            .transition(
                "Hold",
                (ReadArc::new(p)
                    .filter(Filter::function("two", |n: &u32| *n == 2))
                    .named("two"),),
                (),
                |_: &u32| {},
            )
            .waits_for_launch()
            .id();
        let rest = ResetArc::new(p)
            .filter_all("odd", |tokens: &[&u32]| {
                tokens.iter().copied().filter(|n| *n % 2 == 1).collect()
            })
            .named("rest");
        let listed = |tokens: &[Lent<u32>]| tokens.iter().map(|n| **n).collect::<Vec<_>>();
        let t = match beside {
            "a take" => b.transition(
                "T",
                (TakeArc::new(p).named("one"), rest),
                (seen.named("out"),),
                move |one: Lent<u32>, rest: Vec<Lent<u32>>| {
                    (format!("{} {:?}", *one, listed(&rest)),)
                },
            ),
            "a survey" => b.transition(
                "T",
                (rest, SurveyArc::new(p).named("left")),
                (seen.named("out"),),
                move |rest: Vec<Lent<u32>>, left: Vec<&u32>| {
                    (format!("{:?} {left:?}", listed(&rest)),)
                },
            ),
            _ => b.transition(
                "T",
                (rest,),
                (seen.named("out"),),
                move |rest: Vec<Lent<u32>>| (format!("{:?}", listed(&rest)),),
            ),
        }
        .id();
        let mut net = b.build().unwrap();
        let reserved = net.fire(hold).unwrap().expect("reserved");
        let status = net.transition_status(t).unwrap();
        assert!(status.enabled, "beside {beside}");
        assert!(status.waiting_for_free_token, "beside {beside}");
        let refused = net.fire(t).unwrap_err();
        assert!(
            matches!(
                &refused,
                NetError::TokensBeingRead { transition, reader: Some((reader, _)), takes: false, .. }
                    if *transition == t && *reader == hold
            ),
            "beside {beside}: {refused:?}"
        );
        assert_eq!(
            refused.to_string(),
            format!(
                "transition \"T\" waits for a free token: firing {} of transition \"Hold\" reads \
                 a token its filter would be handed, until it lands, and its filter is handed \
                 every token the other arcs leave, none in use, so it waits while one is. Fire it \
                 again once that firing has landed",
                reserved.id()
            ),
            "beside {beside}"
        );
        assert_eq!(values(&net, p), [1, 2, 3, 5], "beside {beside}");
    }
}

#[test]
#[should_panic(expected = "filter over all \"twice\" returned one token twice")]
fn a_filter_over_all_that_returns_a_token_twice_panics() {
    let mut b = NetBuilder::new();
    let yard = b.place::<Crate>("Yard");
    let out = b.place::<Crate>("Out");
    b.seed(yard, [crate_("a", 1, None), crate_("b", 2, None)]);
    b.transition(
        "clear",
        (ResetArc::new(yard)
            .at_least(1)
            .filter_all("twice", |crates: &[&Crate]| vec![crates[0], crates[0]])
            .named("crates"),),
        (out.named("out").passing_on("crates"),),
        |crates: Vec<Lent<Crate>>| (crates.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
    );
    let mut net = b.build().unwrap();
    let _ = net.step_one();
}

/// A designer's filter is asked of the places that hold its type of token;
/// a query over places of another type takes nothing from them, and an arc
/// on one is refused at build.
#[test]
fn a_designer_s_filter_is_asked_of_its_own_type_of_token() {
    let mut b = NetBuilder::new();
    let yard = b.place::<Crate>("Yard");
    let counts = b.place::<u32>("Counts");
    b.seed(yard, [crate_("a", 30, None), crate_("b", 10, None)]);
    b.seed(counts, [10, 30]);
    let net = b.build().unwrap();
    let heavy = Filter::function("heavy", |c: &Crate| c.kilos > 20);
    let found = net.query(&Query::from(heavy.clone())).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].place, yard.id());

    let mut b = NetBuilder::new();
    let counts = b.place::<u32>("Counts");
    let out = b.place::<u32>("Out");
    b.transition(
        "move",
        (TakeArc::new(counts).filter(heavy).named("count"),),
        (out.named("out").passing_on("count"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    assert!(matches!(
        b.build(),
        Err(BuildError::FilterRefused { refusal, .. })
            if matches!(*refusal, FilterRefusal::FunctionOfAnotherType { .. })
    ));
}

/// A key that may be absent comes and goes from the index as the token is
/// replaced by one with another owner: a crate given an owner is found by
/// its owner, and one whose owner is taken away is found by `absent` and no
/// longer by the old owner.
#[test]
fn a_key_that_may_be_absent_comes_and_goes_from_the_index() {
    let mut b = NetBuilder::new();
    let yard = b.place::<Crate>("Yard");
    b.key(yard, "owner", |c: &Crate| c.owner);
    b.seed(yard, [crate_("a", 30, None)]);
    let claim = b
        .transition(
            "claim",
            (TakeArc::new(yard).named("crate"),),
            (yard.named("yard"),),
            |c: Lent<Crate>| {
                let owner = match c.owner {
                    None => Some("Ann"),
                    Some(_) => None,
                };
                (Crate {
                    owner,
                    ..(*c).clone()
                },)
            },
        )
        .id();
    let mut net = b.build().unwrap();
    let ann = Query::from(Filter::equal("owner", "Ann"));
    let free = Query::from(Filter::absent("owner"));
    assert_eq!(net.query_ids(&ann).unwrap().len(), 0);
    assert_eq!(net.query_ids(&free).unwrap().len(), 1);
    net.fire_and_wait(claim).unwrap();
    assert_eq!(net.query_ids(&ann).unwrap().len(), 1);
    assert_eq!(net.query_ids(&free).unwrap().len(), 0);
    assert_eq!(net.distinct_values("owner", None), ["Ann".into()]);
    net.fire_and_wait(claim).unwrap();
    assert_eq!(net.query_ids(&ann).unwrap().len(), 0);
    assert!(net.distinct_values("owner", None).is_empty(), "values only");
    let (crate_id, _) = net.tokens(yard.id()).next().unwrap();
    assert!(net.keys(yard.id(), crate_id).unwrap().is_empty());
}

/// Two filters are equal when they ask the same: a designer's by its name
/// and its type of token, which is what the wire and a drawing carry.
#[test]
fn filters_are_equal_by_what_they_ask() {
    assert_eq!(Filter::equal("zone", 7), Filter::equal("zone", 7_i64));
    assert_ne!(Filter::equal("zone", 7), Filter::not_equal("zone", 7));
    assert_eq!(
        Filter::function("light", |c: &Crate| c.kilos < 15),
        Filter::function("light", |c: &Crate| c.kilos < 20)
    );
    assert_ne!(
        Filter::function("light", |c: &Crate| c.kilos < 15),
        Filter::function("light", |n: &u32| *n < 15)
    );
}
