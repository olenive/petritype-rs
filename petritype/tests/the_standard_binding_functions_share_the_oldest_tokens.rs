//! What each standard binding function answers (`rules/enabling.md` 22), as
//! the tokens a firing takes along each arc: some cases written out, and
//! then a spread of small ones, of filters that overlap, leasts, a minimum
//! and a room the arcs share, held to a reckoning written as the rule words
//! it, one token given at a time and every candidate looked at afresh.

use petritype::{BindingFunction, Filter, Lent, Net, NetBuilder, ResetArc, TakeArc, TransitionId};

/// A filter: the values an arc accepts.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Accepts {
    Any,
    Even,
    /// Up to 3.
    Small,
    /// Above 3.
    Large,
}

use Accepts::{Any, Even, Large, Small};

impl Accepts {
    fn takes(self, value: u32) -> bool {
        match self {
            Any => true,
            Even => value.is_multiple_of(2),
            Small => value <= 3,
            Large => value > 3,
        }
    }

    fn filter(self) -> Filter {
        Filter::function(format!("{self:?}"), move |value: &u32| self.takes(*value))
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Function {
    DeclarationOrder,
    EvenShares,
}

use Function::{DeclarationOrder, EvenShares};

/// Three arcs of all, `a`, `b` and `c`, on one place, each with its filter
/// and its limits, which a standard binding function decides, each putting
/// as many tokens as it takes into one other place.
#[derive(Debug, Clone, Copy)]
struct Case {
    held: &'static [u32],
    accepts: [Accepts; 3],
    leasts: [u32; 3],
    mosts: [Option<u32>; 3],
    minimum: u32,
    /// The capacity of the place the three feed.
    room: Option<u32>,
    function: Function,
}

/// What each arc takes, oldest first; `None` where the transition is not
/// enabled.
type Shares = Option<Vec<Vec<u32>>>;

/// What a fire of `t`, which waits for its launch, takes along each of its
/// `arcs` arcs.
fn shares(net: &mut Net, t: TransitionId, arcs: usize) -> Shares {
    if !net.transition_status(t).expect("T").enabled {
        return None;
    }
    net.fire(t).expect("not refused");
    let mut shares = vec![Vec::new(); arcs];
    for token in &net.firings_reserved()[0].tokens {
        let taken = net.taken_token(token.place, token.id).expect("taken");
        shares[token.arc].push(*taken.value::<u32>().expect("a number"));
    }
    Some(shares)
}

fn passed(tokens: Vec<Lent<u32>>) -> Vec<petritype::PassOn<u32>> {
    tokens.into_iter().map(Lent::pass_on).collect()
}

/// What a firing takes in a net of `case`.
fn answered(case: &Case) -> Shares {
    let mut b = NetBuilder::new();
    let from = b.place::<u32>("From");
    let into = b.place::<u32>("Into");
    b.minimum(from, case.minimum);
    if let Some(room) = case.room {
        b.capacity(into, room);
    }
    b.seed(from, case.held.iter().copied());
    let arc = |at: usize, name: &str| {
        let mut arc = ResetArc::new(from)
            .at_least(case.leasts[at])
            .filter(case.accepts[at].filter());
        if let Some(most) = case.mosts[at] {
            arc = arc.at_most(most);
        }
        arc.named(name)
    };
    let t = b
        .transition(
            "T",
            (arc(0, "a"), arc(1, "b"), arc(2, "c")),
            (
                into.named("oa").passing_on("a"),
                into.named("ob").passing_on("b"),
                into.named("oc").passing_on("c"),
            ),
            |a: Vec<Lent<u32>>, b: Vec<Lent<u32>>, c: Vec<Lent<u32>>| {
                (passed(a), passed(b), passed(c))
            },
        )
        .waits_for_launch()
        .binding_function(match case.function {
            DeclarationOrder => BindingFunction::declaration_order(&[]),
            EvenShares => BindingFunction::even_shares(&[]),
        })
        .id();
    match b.build() {
        Ok(mut net) => shares(&mut net, t, 3),
        Err(refused) if refused.to_string().contains("could never be enabled") => None,
        Err(refused) => panic!("{case:?}: {refused}"),
    }
}

/// The candidates of the arc at `at` that no arc was given.
fn left(case: &Case, at: usize, given: &[Vec<u32>]) -> Vec<u32> {
    let mut free = case.held.to_vec();
    free.retain(|&value| case.accepts[at].takes(value));
    free.retain(|value| given.iter().all(|given| !given.contains(value)));
    free
}

/// How many tokens fit the arc at `at` beside the `others` that the other two
/// take: no more than its own most, than may leave the place, and than the
/// room holds.
fn fits(case: &Case, at: usize, others: usize) -> usize {
    let most = case.mosts[at].map_or(usize::MAX, |most| most as usize);
    let leave = match case.minimum as usize {
        0 => usize::MAX,
        minimum => case.held.len().saturating_sub(minimum + others),
    };
    let room = case.room.map_or(usize::MAX, |room| room as usize);
    leave.min(room.saturating_sub(others)).min(most)
}

/// What the rule gives: in declaration order each takes as much as fits,
/// leaving each later one its least of the room and of the candidates they
/// share; in even shares each first gets its least, then each that can take
/// more gets one token more in turn, until none can.
fn reckoned(case: &Case) -> Shares {
    let leasts = case.leasts.map(|least| least as usize);
    let mut given: Vec<Vec<u32>> = vec![Vec::new(); 3];
    if case.function == EvenShares {
        for at in 0..3 {
            let free = left(case, at, &given);
            given[at] = free.get(..leasts[at])?.to_vec();
        }
        let others = |given: &[Vec<u32>], at: usize| -> usize {
            (0..3).filter(|&o| o != at).map(|o| given[o].len()).sum()
        };
        if (0..3).any(|at| fits(case, at, others(&given, at)) < leasts[at]) {
            return None;
        }
        loop {
            let before: usize = given.iter().map(Vec::len).sum();
            for at in 0..3 {
                let more = given[at].len() < fits(case, at, others(&given, at));
                if let Some(&next) = left(case, at, &given).first().filter(|_| more) {
                    given[at].push(next);
                }
            }
            if given.iter().map(Vec::len).sum::<usize>() == before {
                break;
            }
        }
    } else {
        for at in 0..3 {
            let others: usize = (0..3)
                .filter(|&o| o != at)
                .map(|o| if o < at { given[o].len() } else { leasts[o] })
                .sum();
            let free = left(case, at, &given);
            let most = free.len().min(fits(case, at, others));
            // The most that leaves each later arc its least.
            let count = (leasts[at]..=most).rev().find(|&count| {
                let mut given = given.clone();
                given[at] = free[..count].to_vec();
                (at + 1..3).all(|later| {
                    let free = left(case, later, &given);
                    let least = free.get(..leasts[later]).map(<[u32]>::to_vec);
                    given[later] = least.clone().unwrap_or_default();
                    least.is_some()
                })
            })?;
            given[at] = free[..count].to_vec();
        }
    }
    // Oldest first, as the function is handed them.
    for given in &mut given {
        given.sort_by_key(|value| case.held.iter().position(|held| held == value));
    }
    Some(given)
}

/// The cases written out: each arc's filter and least, the minimum, the
/// room, and what each function gives.
#[test]
fn the_answers_written_out() {
    type Given = Option<[&'static [u32]; 3]>;
    type Row = ([Accepts; 3], [u32; 3], u32, Option<u32>, Given, Given);
    let held: &[u32] = &[4, 1, 6, 3, 2, 5];
    #[rustfmt::skip]
    let rows: [Row; 9] = [
        // Filters, leasts, minimum, room; in declaration order; in even shares.
        ([Any, Any, Any], [0, 0, 0], 0, None,
            Some([&[4, 1, 6, 3, 2, 5], &[], &[]]),
            Some([&[4, 3], &[1, 2], &[6, 5]])),
        ([Any, Any, Any], [1, 2, 1], 0, None,
            Some([&[4, 1, 6], &[3, 2], &[5]]),
            Some([&[4, 2], &[1, 6, 5], &[3]])),
        ([Even, Small, Any], [0, 0, 0], 0, None,
            Some([&[4, 6, 2], &[1, 3], &[5]]),
            Some([&[4, 2], &[1, 3], &[6, 5]])),
        ([Any, Even, Small], [0, 1, 2], 0, None,
            Some([&[4, 1], &[6], &[3, 2]]),
            Some([&[6, 5], &[4, 2], &[1, 3]])),
        ([Large, Even, Any], [1, 1, 1], 0, None,
            Some([&[4, 6, 5], &[2], &[1, 3]]),
            Some([&[4, 5], &[6, 2], &[1, 3]])),
        ([Any, Any, Any], [0, 0, 0], 2, None,
            Some([&[4, 1, 6, 3], &[], &[]]),
            Some([&[4, 3], &[1], &[6]])),
        ([Any, Any, Any], [0, 0, 1], 0, Some(4),
            Some([&[4, 1, 6], &[], &[3]]),
            Some([&[1], &[6], &[4, 3]])),
        ([Any, Even, Even], [0, 2, 2], 0, None, None, None),
        ([Any, Any, Any], [2, 2, 1], 2, None, None, None),
    ];
    for (accepts, leasts, minimum, room, in_order, in_shares) in rows {
        for (function, expected) in [(DeclarationOrder, in_order), (EvenShares, in_shares)] {
            let case = Case {
                held,
                accepts,
                leasts,
                mosts: [None; 3],
                minimum,
                room,
                function,
            };
            let expected: Shares =
                expected.map(|given| given.iter().map(|given| given.to_vec()).collect());
            assert_eq!(answered(&case), expected, "{case:?}");
            assert_eq!(reckoned(&case), expected, "the reckoning, {case:?}");
        }
    }
}

/// Every one of a spread of small cases gives what the reckoning does.
#[test]
fn a_spread_of_small_cases_gives_what_the_reckoning_does() {
    let filters = [Any, Even, Small, Large];
    let mut enabled = 0;
    let mut all = 0;
    for a in filters {
        for b in filters {
            for c in filters {
                for leasts in [[0, 0, 0], [1, 1, 1], [0, 2, 1], [2, 0, 1], [0, 0, 3]] {
                    for (minimum, room) in [(0, None), (2, None), (0, Some(4)), (1, Some(3))] {
                        for held in [&[4, 1, 6, 3, 2, 5][..], &[1, 2, 3, 4], &[6, 5, 2]] {
                            for (function, mosts) in [
                                (DeclarationOrder, [None; 3]),
                                (EvenShares, [None; 3]),
                                (DeclarationOrder, [Some(2), None, Some(3)]),
                                (EvenShares, [Some(3), Some(2), None]),
                            ] {
                                let case = Case {
                                    held,
                                    accepts: [a, b, c],
                                    leasts,
                                    mosts,
                                    minimum,
                                    room,
                                    function,
                                };
                                let expected = reckoned(&case);
                                assert_eq!(answered(&case), expected, "{case:?}");
                                enabled += usize::from(expected.is_some());
                                all += 1;
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(enabled > all / 4 && enabled < all, "{enabled} of {all}");
}

/// "As much as fits" decides `a` alone, beside one token the engine picks
/// from the same place and an arc of all left to the default on another:
/// the most that fits, up to its most, no fewer than its least, the arc
/// left to the default counted at its own.
#[test]
fn as_much_as_fits_takes_the_oldest_up_to_its_most() {
    /// The least and the most of `a`, the room, and what `a` and `d` take.
    type Row = (u32, Option<u32>, u32, Option<[&'static [u32]; 2]>);
    #[rustfmt::skip]
    let rows: [Row; 6] = [
        (0, None, 9, Some([&[2, 3, 4, 5], &[21, 22, 23]])),
        (0, Some(2), 9, Some([&[2, 3], &[21, 22, 23]])),
        (0, None, 4, Some([&[2, 3], &[21]])),
        (3, None, 5, Some([&[2, 3, 4], &[21]])),
        (3, None, 4, None),
        (5, None, 9, None),
    ];
    for (least, most, room, expected) in rows {
        let context = format!("at least {least}, at most {most:?}, room {room}");
        let mut b = NetBuilder::new();
        let from = b.place::<u32>("From");
        let other = b.place::<u32>("Other");
        let into = b.place::<u32>("Into");
        b.capacity(into, room);
        b.seed(from, 1..=5);
        b.seed(other, 21..=23);
        let mut a = ResetArc::new(from).at_least(least);
        if let Some(most) = most {
            a = a.at_most(most);
        }
        let t = b
            .transition(
                "T",
                (
                    a.named("a"),
                    TakeArc::new(from).named("x"),
                    ResetArc::new(other).at_least(1).named("d"),
                ),
                (
                    into.named("oa").passing_on("a"),
                    into.named("ox").passing_on("x"),
                    into.named("od").passing_on("d"),
                ),
                |a: Vec<Lent<u32>>, x: Lent<u32>, d: Vec<Lent<u32>>| {
                    (passed(a), x.pass_on(), passed(d))
                },
            )
            .waits_for_launch()
            .binding_function(BindingFunction::as_much_as_fits("a"))
            .id();
        let mut net = match b.build() {
            Ok(net) => net,
            // Its least never fits the capacity.
            Err(refused) if refused.to_string().contains("could never be enabled") => {
                assert_eq!(expected, None, "{context}");
                continue;
            }
            Err(refused) => panic!("{context}: {refused}"),
        };
        let expected = expected.map(|[a, d]| vec![a.to_vec(), vec![1], d.to_vec()]);
        assert_eq!(shares(&mut net, t, 3), expected, "{context}");
    }
}
