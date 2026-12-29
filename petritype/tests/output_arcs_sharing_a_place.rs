//! Integration tests for several output arcs of one transition into one
//! place (`rules/arcs.md` 21, `places.md` 8, 11 and 15), with the examples
//! of the rules shared with the Python library.
//!
//! Output arcs of one transition may share a place where each carries
//! something else: at most one of new tokens, and at most one passing on
//! each input arc; two that carry the same are refused when the net is
//! built. Their tokens arrive arc by arc in the order the arcs are declared,
//! or, where a placement function is declared, in the order of its list; a
//! token passed back to its own place keeps its old position either way. A
//! firing needs room there for the sum of their mosts, less what it takes
//! from that place, a reset arc feeding the place takes what fits beside
//! the other arcs, and a refusal names the place and the first declared of
//! the arcs. A result given by type that fits two output arcs is refused,
//! naming them, as is an output arc none reaches; a `Placement` names each
//! arc by its handle.

use petritype::drivers::{self, Limits, Mode};
use petritype::{
    BuildError, Event, Lent, Net, NetBuilder, NotEnabledReason, OutputArc, Outputs, PassOn,
    PlaceRef, Placement, PlacementFunction, ResetArc, Routed, TakeArc, TokenId,
};

use crate::support;
use support::Waiting;

/// The values a place holds, in queue order.
fn values<T: Clone + 'static>(net: &Net, place: PlaceRef<T>) -> Vec<T> {
    net.tokens(place.id())
        .map(|(id, _)| net.token::<T>(place.id(), id).unwrap().clone())
        .collect()
}

/// The ids a place holds, in queue order.
fn ids<T>(net: &Net, place: PlaceRef<T>) -> Vec<TokenId> {
    net.tokens(place.id()).map(|(id, _)| id).collect()
}

// ----- passing tokens back, beside new ones ---------------------------------------------

#[derive(Debug, Clone, PartialEq)]
struct Dancer {
    name: &'static str,
    lady: bool,
}

/// `Ballroom` of Ann, Bob, Cy and Dee, ladies and gentlemen in turn, and
/// `Dance`, which takes a lady and a gentleman through two take arcs with
/// filters and passes both back along two output arcs, the lady's declared
/// first unless `gentleman_first`.
fn ballroom(gentleman_first: bool) -> (Net, PlaceRef<Dancer>) {
    let mut b = NetBuilder::new();
    let hall = b.place::<Dancer>("Ballroom");
    b.key(hall, "lady", |d: &Dancer| d.lady);
    b.seed(
        hall,
        [("Ann", true), ("Bob", false), ("Cy", true), ("Dee", false)]
            .map(|(name, lady)| Dancer { name, lady }),
    );
    let lady = TakeArc::new(hall)
        .filter(petritype::Filter::equal("lady", true))
        .named("lady");
    let gentleman = TakeArc::new(hall)
        .filter(petritype::Filter::equal("lady", false))
        .named("gentleman");
    let lady_back = hall.named("lady_back").passing_on("lady");
    let gentleman_back = hall.named("gentleman_back").passing_on("gentleman");
    if gentleman_first {
        b.transition(
            "Dance",
            (lady, gentleman),
            (gentleman_back, lady_back),
            |lady: Lent<Dancer>, gentleman: Lent<Dancer>| (gentleman.pass_on(), lady.pass_on()),
        );
    } else {
        b.transition(
            "Dance",
            (lady, gentleman),
            (lady_back, gentleman_back),
            |lady: Lent<Dancer>, gentleman: Lent<Dancer>| (lady.pass_on(), gentleman.pass_on()),
        );
    }
    (b.build().expect("two arcs pass on into one place"), hall)
}

#[test]
fn dance_passes_a_lady_and_a_gentleman_back_each_in_its_old_position_with_its_id() {
    for gentleman_first in [false, true] {
        let (mut net, hall) = ballroom(gentleman_first);
        let before = ids(&net, hall);
        net.step_one().unwrap().expect("Dance");
        let names: Vec<&str> = values(&net, hall).iter().map(|d| d.name).collect();
        assert_eq!(names, ["Ann", "Bob", "Cy", "Dee"], "{gentleman_first}");
        assert_eq!(ids(&net, hall), before, "{gentleman_first}");
    }
}

#[test]
fn hire_passes_a_worker_back_and_puts_a_new_trainee_into_the_pool() {
    let mut b = NetBuilder::new();
    let pool = b.place::<String>("Pool");
    b.seed(pool, ["w1", "w2"].map(String::from));
    let hire = b
        .transition(
            "Hire",
            (TakeArc::new(pool).named("worker"),),
            (
                pool.named("back").passing_on("worker"),
                pool.named("trainee"),
            ),
            |worker: Lent<String>| (worker.pass_on(), String::from("trainee")),
        )
        .id();
    let mut net = b.build().unwrap();
    let before = ids(&net, pool);
    net.fire_and_wait(hire).unwrap();
    assert_eq!(values(&net, pool), ["w1", "w2", "trainee"]);
    let after = ids(&net, pool);
    assert_eq!(after[..2], before[..], "w1 and w2 keep their ids");
    assert!(!before.contains(&after[2]), "the trainee is new");
}

/// Two arcs passing on two input arcs and one of new tokens share a place;
/// the tokens arrive along them in the order declared.
#[test]
fn output_arcs_passing_on_two_input_arcs_and_new_tokens_share_a_place() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("In");
    let also = b.place::<u32>("Also");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1]);
    b.seed(also, [2]);
    b.seed(out, [0]);
    let t = b
        .transition(
            "T",
            (
                TakeArc::new(inbox).named("x"),
                TakeArc::new(also).named("y"),
            ),
            (
                out.named("a").passing_on("x"),
                out.named("b").passing_on("y"),
                out.named("c").count(2),
            ),
            |x: Lent<u32>, y: Lent<u32>| (x.pass_on(), y.pass_on(), vec![7, 8]),
        )
        .id();
    let mut net = b.build().unwrap();
    let (x, y) = (ids(&net, inbox)[0], ids(&net, also)[0]);
    net.fire_and_wait(t).unwrap();
    assert_eq!(values(&net, out), [0, 1, 2, 7, 8]);
    assert_eq!(ids(&net, out)[1..3], [x, y], "passed on within the net");
}

/// `T` takes x from `Q`; one output arc passes x on into `P`, another puts a
/// new token y there. Declared (pass on, new), `P` gains x then y; declared
/// (new, pass on), y then x.
#[test]
fn tokens_into_one_place_arrive_in_the_order_the_arcs_are_declared() {
    for passes_first in [true, false] {
        let mut b = NetBuilder::new();
        let q = b.place::<u32>("Q");
        let p = b.place::<u32>("P");
        b.seed(q, [1]);
        b.seed(p, [0]);
        let x = TakeArc::new(q).named("x");
        let passes = p.named("passes").passing_on("x");
        let new = p.named("new");
        let t = if passes_first {
            b.transition("T", (x,), (passes, new), |x: Lent<u32>| (x.pass_on(), 7))
        } else {
            b.transition("T", (x,), (new, passes), |x: Lent<u32>| (7, x.pass_on()))
        }
        .id();
        let mut net = b.build().unwrap();
        net.fire_and_wait(t).unwrap();
        let landed = if passes_first { [0, 1, 7] } else { [0, 7, 1] };
        assert_eq!(values(&net, p), landed, "passes first: {passes_first}");
    }
}

/// `T` takes x from `Q` and has two output arcs into `P`, `passes`, passing
/// x on, and `new`, of a new token y, declared in that order; a placement
/// function sends each token along the arc it names. The tokens arrive in
/// the order of its list: x then y, or y then x, x keeping its id.
#[test]
fn a_placement_s_tokens_arrive_in_one_place_in_the_order_of_its_list() {
    for passes_first in [true, false] {
        let mut b = NetBuilder::new();
        let q = b.place::<u32>("Q");
        let p = b.place::<u32>("P");
        b.seed(q, [1]);
        b.seed(p, [0]);
        let (passes, new) = (p.named("passes").passing_on("x"), p.named("new"));
        let (to_passes, to_new) = (passes.arc_ref(), new.arc_ref());
        let t = b
            .transition(
                "T",
                (TakeArc::new(q).named("x"),),
                (passes, new),
                (|x: Lent<u32>| x.pass_on()).placement_function("route", move |x: PassOn<u32>| {
                    if passes_first {
                        Placement::new().along(&to_passes, x).along(&to_new, 7)
                    } else {
                        Placement::new().along(&to_new, 7).along(&to_passes, x)
                    }
                }),
            )
            .id();
        let mut net = b.build().unwrap();
        let x = ids(&net, q)[0];
        net.record_events(true);
        net.fire_and_wait(t).unwrap();
        let case = format!("passes first: {passes_first}");
        let in_p = ids(&net, p);
        let (values_in_p, landed_in_order) = if passes_first {
            ([0, 1, 7], [(0, x), (1, in_p[2])])
        } else {
            ([0, 7, 1], [(1, in_p[1]), (0, x)])
        };
        assert_eq!(values(&net, p), values_in_p, "{case}");
        assert!(in_p.contains(&x), "x keeps its id: {case}");
        assert_eq!(landed(&mut net), landed_in_order, "{case}");
    }
}

/// The arcs and the ids of the tokens of the `Landed` of the firing just
/// made, in the order the event lists them.
fn landed(net: &mut Net) -> Vec<(usize, TokenId)> {
    net.drain_events()
        .find_map(|event| match event {
            Event::Landed { produced, .. } => Some(produced),
            _ => None,
        })
        .expect("landed")
        .iter()
        .map(|token| (token.arc, token.id))
        .collect()
}

/// How `Pair` gives its result.
#[derive(Debug, Clone, Copy)]
enum Given {
    /// By position, a tuple.
    ByPosition,
    /// By name, a struct of outputs.
    ByName,
    /// By a placement function, a1, b1, a2, b2.
    Interleaved,
}

/// `Pair` takes two tokens from `Right`, [1, 2], through `y`, and has two
/// output arcs into `Out`, declared in that order: `a`, of two new tokens,
/// 10 and 20, and `b`, passing on what `y` took.
#[derive(Outputs)]
struct Paired {
    a: Vec<u32>,
    b: Vec<PassOn<u32>>,
}

/// By position and by name `Out` gains a's tokens and then b's, arc by arc
/// as declared; a placement function interleaving them, a1, b1, a2, b2,
/// puts them in that order, and the `Landed` lists them so: the new tokens
/// minted as they land and the passed-on ones under their ids.
#[test]
fn a_placement_interleaves_two_arcs_into_one_place_and_results_by_position_or_name_do_not() {
    for given in [Given::ByPosition, Given::ByName, Given::Interleaved] {
        let mut b = NetBuilder::new();
        let right = b.place::<u32>("Right");
        let out = b.place::<u32>("Out");
        b.seed(right, [1, 2]);
        let y = TakeArc::new(right).list_of(2).named("y");
        let (to_a, to_b) = (
            out.named("a").count(2),
            out.named("b").passing_on("y").count(2),
        );
        let take_two =
            |y: Vec<Lent<u32>>| -> Vec<PassOn<u32>> { y.into_iter().map(Lent::pass_on).collect() };
        let pair = match given {
            Given::ByPosition => {
                b.transition("Pair", (y,), (to_a, to_b), move |y: Vec<Lent<u32>>| {
                    (vec![10, 20], take_two(y))
                })
            }
            Given::ByName => b.transition(
                "Pair",
                (y,),
                PairedArcs {
                    a: OutputArc::new(out).count(2),
                    b: OutputArc::new(out).passing_on("y").count(2),
                },
                move |y: Vec<Lent<u32>>| Paired {
                    a: vec![10, 20],
                    b: take_two(y),
                },
            ),
            Given::Interleaved => {
                let (a, b_arc) = (to_a.arc_ref(), to_b.arc_ref());
                b.transition(
                    "Pair",
                    (y,),
                    (to_a, to_b),
                    take_two.placement_function("interleave", move |ys: Vec<PassOn<u32>>| {
                        let mut placement = Placement::new();
                        for (new, y) in [10, 20].into_iter().zip(ys) {
                            placement.push(&a, new);
                            placement.push(&b_arc, y);
                        }
                        placement
                    }),
                )
            }
        }
        .id();
        let mut net = b.build().unwrap();
        let taken = ids(&net, right);
        net.record_events(true);
        net.fire_and_wait(pair).unwrap();

        let in_out = ids(&net, out);
        let (expected, arcs, passed): (_, _, [TokenId; 2]) = match given {
            Given::ByPosition | Given::ByName => {
                ([10, 20, 1, 2], [0, 0, 1, 1], [in_out[2], in_out[3]])
            }
            Given::Interleaved => ([10, 1, 20, 2], [0, 1, 0, 1], [in_out[1], in_out[3]]),
        };
        assert_eq!(values(&net, out), expected, "{given:?}");
        assert_eq!(passed, taken[..], "passed on under their ids: {given:?}");
        let new: Vec<TokenId> = in_out
            .iter()
            .filter(|id| !taken.contains(id))
            .copied()
            .collect();
        assert!(new.is_sorted(), "minted as they land: {given:?}");
        let listed: Vec<(usize, TokenId)> = arcs.into_iter().zip(in_out).collect();
        assert_eq!(landed(&mut net), listed, "{given:?}");
    }
}

/// `Hire` takes w1 from `Pool` of [w1, w2] and, by a placement function
/// whose list names `trainee` first, puts a new trainee along `trainee` and
/// passes w1 back along `back`, both into `Pool`: [w1, w2, trainee], w1
/// back where it stood with its id whatever the list says.
#[test]
fn a_token_passed_back_keeps_its_position_whatever_the_placement_says() {
    let mut b = NetBuilder::new();
    let pool = b.place::<String>("Pool");
    b.seed(pool, ["w1", "w2"].map(String::from));
    let (back, trainee) = (
        pool.named("back").passing_on("worker"),
        pool.named("trainee"),
    );
    let (to_back, to_trainee) = (back.arc_ref(), trainee.arc_ref());
    let hire = b
        .transition(
            "Hire",
            (TakeArc::new(pool).named("worker"),),
            (back, trainee),
            (|worker: Lent<String>| worker.pass_on()).placement_function(
                "trainee_first",
                move |worker: PassOn<String>| {
                    Placement::new()
                        .along(&to_trainee, String::from("trainee"))
                        .along(&to_back, worker)
                },
            ),
        )
        .id();
    let mut net = b.build().unwrap();
    let before = ids(&net, pool);
    net.fire_and_wait(hire).unwrap();
    assert_eq!(values(&net, pool), ["w1", "w2", "trainee"]);
    let after = ids(&net, pool);
    assert_eq!(after[..2], before[..], "w1 and w2 keep their ids");
    assert!(!before.contains(&after[2]), "the trainee is new");
}

// ----- what is refused when built ---------------------------------------------------------

fn duplicate_output(result: Result<Net, BuildError>) -> (String, String, [String; 2]) {
    match result {
        Err(BuildError::DuplicateOutputPlace {
            transition,
            place,
            arcs,
            passes_on: None,
            ..
        }) => (transition, place, arcs),
        other => panic!("a refusal of the second arc of new tokens, not {other:?}"),
    }
}

/// Two output arcs of new tokens from one transition into one place are
/// refused at build, whichever way the transition function returns. One
/// output arc given a `Vec<T>` puts two tokens there.
#[test]
fn two_output_arcs_of_new_tokens_into_one_place_are_refused_at_build() {
    #[derive(Outputs)]
    struct Split {
        left: u32,
        right: u32,
    }
    #[derive(Debug, Clone, PartialEq, Routed)]
    struct Leaf(u32);

    let net = |declare: fn(&mut NetBuilder, PlaceRef<u32>, PlaceRef<u32>)| {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let out = b.place::<u32>("Out");
        declare(&mut b, inbox, out);
        b.build()
    };
    let out_2 = || -> (String, String, [String; 2]) {
        ("T".into(), "Out".into(), ["out".into(), "out_2".into()])
    };
    let by_position = net(|b, inbox, out| {
        b.transition(
            "T",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"), out.named("out_2")),
            |n: Lent<u32>| (*n, *n + 1),
        );
    });
    assert_eq!(duplicate_output(by_position), out_2());
    let by_name = net(|b, inbox, out| {
        b.transition(
            "T",
            (TakeArc::new(inbox).named("inbox"),),
            SplitArcs {
                left: out,
                right: out,
            },
            |n: Lent<u32>| Split {
                left: *n,
                right: *n + 1,
            },
        );
    });
    assert_eq!(
        duplicate_output(by_name),
        ("T".into(), "Out".into(), ["left".into(), "right".into()])
    );
    let placed = net(|b, inbox, out| {
        let arcs = (out.named("out"), out.named("out_2"));
        let to_out = arcs.0.arc_ref();
        b.transition(
            "T",
            (TakeArc::new(inbox).named("inbox"),),
            arcs,
            (|n: Lent<u32>| *n)
                .placement_function("route", move |n: u32| Placement::new().along(&to_out, n)),
        );
    });
    assert_eq!(duplicate_output(placed), out_2());

    // A routed transition function: the second arc is refused before the
    // type it routes is found ambiguous.
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let leaves = b.place::<Leaf>("Leaves");
    b.transition(
        "T",
        (TakeArc::new(inbox).named("inbox"),),
        (leaves.named("leaves"), leaves.named("leaves_2")),
        |n: Lent<u32>| Leaf(*n),
    );
    assert_eq!(
        duplicate_output(b.build()),
        (
            "T".into(),
            "Leaves".into(),
            ["leaves".into(), "leaves_2".into()]
        )
    );

    // A port, through its window, the same.
    let mut inner = NetBuilder::new();
    let port = inner.place::<u32>("Port");
    inner.port(port);
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let held = b.subnet_place("Held", inner.build().unwrap());
    let port = b.port_of::<u32>(held, "Port");
    b.transition(
        "T",
        (TakeArc::new(inbox).named("inbox"),),
        (port.named("port"), port.named("port_2")),
        |n: Lent<u32>| (*n, *n),
    );
    assert_eq!(
        duplicate_output(b.build()),
        ("T".into(), "Port".into(), ["port".into(), "port_2".into()])
    );

    let error = net(|b, inbox, out| {
        b.transition(
            "T",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"), out.named("out_2").at_least(0).at_most(2)),
            |n: Lent<u32>| (*n, vec![*n]),
        );
    })
    .unwrap_err();
    assert_eq!(
        error.to_string(),
        "transition \"T\" has two output arcs to place \"Out\" that carry new tokens, \"out\" and \
         \"out_2\"; of one transition into one place at most one output arc carries new tokens. \
         To put several tokens there, or none, declare a count or a range on one arc"
    );

    // The way to put two tokens in one place: one output arc, given a `Vec`. And two
    // transitions to one place, or one transition to two, stay allowed.
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let other = b.place::<u32>("Other");
    let out = b.place::<u32>("Out");
    let also = b.place::<u32>("Also");
    b.seed(inbox, [1]);
    b.seed(other, [5]);
    b.transition(
        "T",
        (TakeArc::new(inbox).named("inbox"),),
        (out.named("out").count(2), also.named("also")),
        |n: Lent<u32>| (vec![*n, *n + 1], *n + 2),
    );
    b.transition(
        "U",
        (TakeArc::new(other).named("other"),),
        (out.named("out").passing_on("other"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    let mut net = b.build().unwrap();
    drivers::run(&mut net, Mode::Sequential, Limits::default()).unwrap();
    assert_eq!(values(&net, out), [1, 2, 5]);
    assert_eq!(values(&net, also), [3]);
}

#[test]
fn two_output_arcs_passing_on_one_input_arc_into_one_place_are_refused_at_build() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("In");
    let out = b.place::<u32>("Out");
    b.transition(
        "T",
        (TakeArc::new(inbox).list_of(2).named("x"),),
        (
            out.named("a").passing_on("x").at_least(0).at_most(1),
            out.named("b").passing_on("x").at_least(0),
        ),
        |x: Vec<Lent<u32>>| {
            let mut x = x.into_iter().map(Lent::pass_on);
            (x.next(), x.collect::<Vec<_>>())
        },
    );
    let error = b.build().unwrap_err();
    assert_eq!(
        error,
        BuildError::DuplicateOutputPlace {
            transition: "T".into(),
            place: "Out".into(),
            arcs: ["a".into(), "b".into()],
            passes_on: Some("x".into()),
            also: Box::default()
        }
    );
    assert_eq!(
        error.to_string(),
        "transition \"T\" has two output arcs to place \"Out\" that pass on input arc \"x\", \"a\" \
         and \"b\"; of one transition into one place at most one output arc passes on each input \
         arc. Declare one arc that passes on \"x\""
    );
}

/// Output arcs into one place whose mosts no room could hold together: a
/// firing reserves room for their sum, so the transition could never be
/// enabled. Named by the first declared of them.
#[test]
fn output_arcs_into_one_place_whose_mosts_no_room_could_hold_together_are_refused_at_build() {
    let build = |reset: bool| {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("In");
        let all = b.place::<u32>("All");
        let out = b.place::<u32>("Out");
        b.capacity(out, 2);
        let x = TakeArc::new(inbox).named("x");
        let r = ResetArc::new(all).at_least(2).named("r");
        if reset {
            b.transition(
                "T",
                (x, r),
                (
                    out.named("a").passing_on("r"),
                    out.named("b").as_many_as("r"),
                ),
                |_: Lent<u32>, r: Vec<Lent<u32>>| {
                    let copies: Vec<u32> = r.iter().map(|n| **n).collect();
                    (r.into_iter().map(Lent::pass_on).collect::<Vec<_>>(), copies)
                },
            );
        } else {
            b.transition(
                "T",
                (x, r),
                (out.named("a").count(2), out.named("b").passing_on("x")),
                |x: Lent<u32>, _: Vec<Lent<u32>>| (vec![1, 2], x.pass_on()),
            );
        }
        b.build().unwrap_err()
    };
    assert_eq!(
        build(false).to_string(),
        "output arc \"a\" of transition \"T\" and \"b\" carry up to 3 tokens in all into place \
         \"Out\", 2 along \"a\" and 1 along \"b\", which has a capacity of 2: a firing reserves \
         room there for their sum, so the transition could never be enabled"
    );
    assert_eq!(
        build(true).to_string(),
        "output arc \"a\" of transition \"T\" and \"b\" carry up to 4 tokens in all into place \
         \"Out\", 2 along \"a\" and 2 along \"b\", which has a capacity of 2: a firing reserves \
         room there for their sum, so the transition could never be enabled"
    );
}

// ----- room in a place with a capacity --------------------------------------------------------

/// `P` of [1, 2] with `capacity`; `T` takes one, passes it back and puts a
/// new token beside it.
fn room_for(capacity: u32) -> (Net, PlaceRef<u32>, petritype::TransitionId) {
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("P");
    b.capacity(p, capacity);
    b.seed(p, [1, 2]);
    let t = b
        .transition(
            "T",
            (TakeArc::new(p).named("x"),),
            (p.named("back").passing_on("x"), p.named("new")),
            |x: Lent<u32>| (x.pass_on(), 9),
        )
        .id();
    (b.build().unwrap(), p, t)
}

/// Room for 2 less the 1 taken: there is none at capacity 2, so it is not
/// enabled, and the refusal names the place, its room and the first arc.
/// At capacity 3 it fires and `P` holds 3.
#[test]
fn output_arcs_into_one_place_need_room_for_the_sum_of_their_mosts_less_what_the_firing_takes() {
    let (mut net, p, t) = room_for(2);
    let status = net.transition_status(t).unwrap();
    assert!(!status.enabled);
    assert_eq!(status.enabling_degree, 0);
    assert_eq!(
        net.why_held_back(t),
        Some(NotEnabledReason::NoRoom {
            arc: "back".into(),
            place: p.id(),
            name: "P".into(),
            room: 0,
            needs: 1,
        })
    );
    assert_eq!(
        net.fire_and_wait(t).unwrap_err().to_string(),
        "transition \"T\" is not enabled: no room in place \"P\": it has room for 0 and the firing \
         needs 1"
    );
    assert_eq!(values(&net, p), [1, 2]);

    let (mut net, p, t) = room_for(3);
    net.fire_and_wait(t).unwrap();
    assert_eq!(values(&net, p), [1, 2, 9]);
    assert!(!net.transition_status(t).unwrap().enabled, "full");
}

/// `P` has capacity 2 and holds 2; `T` takes one token from `P` and one
/// from `Q` and passes both into `P`. Arc by arc each would need no room,
/// and `P` would end with 3; together they need 1, and there is none.
#[test]
fn two_arcs_passing_back_into_a_full_place_never_take_it_over_its_capacity() {
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("P");
    let q = b.place::<u32>("Q");
    b.capacity(p, 2);
    b.seed(p, [1, 2]);
    b.seed(q, [3]);
    let t = b
        .transition(
            "T",
            (TakeArc::new(p).named("x"), TakeArc::new(q).named("y")),
            (p.named("a").passing_on("x"), p.named("b").passing_on("y")),
            |x: Lent<u32>, y: Lent<u32>| (x.pass_on(), y.pass_on()),
        )
        .id();
    let mut net = b.build().unwrap();
    assert!(!net.transition_status(t).unwrap().enabled);
    assert_eq!(
        net.why_held_back(t),
        Some(NotEnabledReason::NoRoom {
            arc: "a".into(),
            place: p.id(),
            name: "P".into(),
            room: 0,
            needs: 1,
        })
    );
    drivers::run(&mut net, Mode::Sequential, Limits::default()).unwrap();
    assert_eq!(values(&net, p), [1, 2]);
    assert_eq!(values(&net, q), [3]);
}

/// The room a firing reserves in a place is the sum over its output arcs
/// into it, less what it takes there: 1 passed back at most and 2 new, less
/// the 1 taken.
#[test]
fn the_room_a_firing_reserves_is_the_sum_over_its_output_arcs_into_a_place() {
    let mut b = NetBuilder::new();
    let out = b.place::<u32>("Out");
    b.capacity(out, 5);
    b.seed(out, [1]);
    let t = b
        .transition(
            "T",
            (TakeArc::new(out).named("x"),),
            (
                out.named("a").passing_on("x").at_least(0).at_most(1),
                out.named("b").count(2),
            ),
            |x: Lent<u32>| {
                let copies = vec![*x, *x];
                (vec![x.pass_on()], copies)
            },
        )
        .waits_for_launch()
        .id();
    let mut net = b.build().unwrap();
    let _reserved = net.fire(t).unwrap().expect("reserved");
    let holding = net.holding(out.id());
    assert_eq!(
        (holding.present, holding.out, holding.coming, holding.room),
        (0, 1, 2, Some(2))
    );
}

/// A reset arc and two output arcs taking their number from it feed `Out`,
/// beside an arc passing on one token: (room 5 - 1) / 2, so it takes 2,
/// each passed on and copied.
#[test]
fn a_reset_arc_feeding_a_place_along_two_output_arcs_takes_what_fits_beside_the_others() {
    let (mut net, all, out, t) = shared_reset(&[], 0);
    net.record_events(true);
    net.fire_and_wait(t).unwrap();
    assert_eq!(values(&net, all), [3, 4]);
    assert_eq!(values(&net, out), [1, 2, 0, 1, 2]);
    let left = net
        .drain_events()
        .find_map(|event| match event {
            petritype::Event::Launched { left_behind, .. } => Some(left_behind),
            _ => None,
        })
        .expect("launched");
    assert_eq!(left.len(), 1);
    assert_eq!(
        (
            left[0].arc.as_str(),
            left[0].left,
            left[0].place,
            left[0].limit
        ),
        ("r", 2, out.id(), petritype::Limit::Room)
    );
}

/// `Out` of [9, 9] with capacity 7 has room for 5: the reset arc's least of
/// 3, passed on and copied, beside one token passed on, needs 7 there. The
/// refusal counts the whole place, and names the first declared arc into
/// it.
#[test]
fn a_reset_arc_held_back_by_its_share_of_a_place_is_told_with_the_whole_place() {
    let (net, _, out, t) = shared_reset(&[9, 9], 3);
    assert!(!net.transition_status(t).unwrap().enabled);
    assert_eq!(
        net.why_held_back(t),
        Some(NotEnabledReason::NoRoom {
            arc: "a".into(),
            place: out.id(),
            name: "Out".into(),
            room: 5,
            needs: 7,
        })
    );
}

/// `All` of [1, 2, 3, 4] and `In` of [0]; `Out`, with a capacity of
/// `5 + out.len()`, holding `out`. `T` takes every token of `All` through a
/// reset arc `r` with `at_least`, and one of `In` through `x`; it passes
/// `r` on along `a`, `x` along `b`, and copies `r` along `c`, all into `Out`.
fn shared_reset(
    out: &[u32],
    at_least: u32,
) -> (Net, PlaceRef<u32>, PlaceRef<u32>, petritype::TransitionId) {
    let mut b = NetBuilder::new();
    let all = b.place::<u32>("All");
    let inbox = b.place::<u32>("In");
    let into = b.place::<u32>("Out");
    b.seed(all, [1, 2, 3, 4]);
    b.seed(inbox, [0]);
    b.seed(into, out.iter().copied());
    b.capacity(into, 5 + u32::try_from(out.len()).unwrap());
    let t = b
        .transition(
            "T",
            (
                ResetArc::new(all).at_least(at_least).named("r"),
                TakeArc::new(inbox).named("x"),
            ),
            (
                into.named("a").passing_on("r"),
                into.named("b").passing_on("x"),
                into.named("c").as_many_as("r"),
            ),
            |r: Vec<Lent<u32>>, x: Lent<u32>| {
                let copies: Vec<u32> = r.iter().map(|n| **n).collect();
                (
                    r.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),
                    x.pass_on(),
                    copies,
                )
            },
        )
        .id();
    (b.build().unwrap(), all, into, t)
}

// ----- results by type -----------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Routed)]
struct Leaf(u32);

/// `T` takes a leaf from `In` and has two output arcs into `Out`: `a` of a
/// new leaf and `b` passing the leaf on.
fn two_into_one(routed: bool) -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    let inbox = b.place::<Leaf>("In");
    let out = b.place::<Leaf>("Out");
    b.seed(inbox, [Leaf(1)]);
    let x = TakeArc::new(inbox).named("x");
    let (a, passes) = (out.named("a"), out.named("b").passing_on("x"));
    if routed {
        b.transition("T", (x,), (a, passes), |x: Lent<Leaf>| Leaf(x.0));
    } else {
        b.transition("T", (x,), (a, passes), |x: Lent<Leaf>| {
            (Leaf(9), x.pass_on())
        });
    }
    b.build()
}

/// A result by type that fits two output arcs into one place is refused
/// when the net is built, naming the arcs; by position it lands.
#[test]
fn a_result_by_type_that_fits_two_output_arcs_into_one_place_is_refused_naming_the_arcs() {
    let error = two_into_one(true).unwrap_err();
    let BuildError::AmbiguousOutput {
        ref transition,
        type_name,
        ref arcs,
        ..
    } = error
    else {
        panic!("an ambiguous output, not {error:?}");
    };
    assert_eq!(
        (transition.as_str(), arcs.as_slice()),
        ("T", &["a".to_owned(), "b".to_owned()][..])
    );
    assert_eq!(
        error.to_string(),
        format!(
            "transition \"T\" routes type {type_name} to more than one of its output arcs, \"a\" \
             and \"b\"; a result given by type goes along exactly one"
        )
    );

    let mut net = two_into_one(false).unwrap();
    drivers::run(&mut net, Mode::Sequential, Limits::default()).unwrap();
    let out = net.place_named("Out").unwrap();
    let landed: Vec<Leaf> = net
        .tokens(out)
        .map(|(id, _)| net.token::<Leaf>(out, id).unwrap().clone())
        .collect();
    assert_eq!(landed, [Leaf(9), Leaf(1)]);
}

#[derive(Debug, Clone, PartialEq, Routed)]
struct Stray(u32);

/// Where no result by type reaches two output arcs into one place, the
/// build refuses naming each of them and its place.
#[test]
fn an_output_arc_into_a_shared_place_that_no_result_by_type_reaches_is_named() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<Leaf>("In");
    let out = b.place::<Leaf>("Out");
    let strays = b.place::<Stray>("Strays");
    b.transition(
        "T",
        (TakeArc::new(inbox).named("x"),),
        (
            out.named("a"),
            out.named("b").passing_on("x"),
            strays.named("c"),
        ),
        |x: Lent<Leaf>| Stray(x.0),
    );
    let error = b.build().unwrap_err();
    assert_eq!(
        error,
        BuildError::UnreachableOutput {
            transition: "T".to_owned(),
            arc: "a".to_owned(),
            place: "Out".to_owned(),
            also: Box::new(vec![BuildError::UnreachableOutput {
                transition: "T".to_owned(),
                arc: "b".to_owned(),
                place: "Out".to_owned(),
                also: Box::default()
            }])
        }
    );
    assert_eq!(
        error.to_string(),
        "transition \"T\" can route nothing along its output arc \"a\" into place \"Out\"; also, \
         transition \"T\" can route nothing along its output arc \"b\" into place \"Out\""
    );
}
