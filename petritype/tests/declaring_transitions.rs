//! Arc kinds, functions over tuples, `transition()`, the transition read
//! API, and the net id stamped into every place handle.
//!
//! Nothing here fires: a transition is *declared* in these tests, and the
//! checks are the ones the compiler and `build()` can make before anything
//! runs.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use petritype::{
    ArcKind, BuildError, Count, Does, Lent, NetBuilder, PlaceRef, ReadArc, ResetArc, SurveyArc,
    TakeArc, TransitionId,
};

use crate::support;
use support::Waiting;

/// A read arc of one token, lent where it lies.
const READ: ArcKind = ArcKind {
    does: Does::Read,
    count: Count::One,
};
/// A survey arc with no least.
const SURVEY: ArcKind = ArcKind {
    does: Does::Read,
    count: Count::All {
        at_least: 0,
        at_most: None,
    },
};
/// A reset arc that waits for a token.
const RESET_AT_LEAST_1: ArcKind = ArcKind {
    does: Does::Take,
    count: Count::All {
        at_least: 1,
        at_most: None,
    },
};
/// A take arc of one token.
const TAKE: ArcKind = ArcKind {
    does: Does::Take,
    count: Count::One,
};

#[derive(Debug, Clone, PartialEq)]
struct Parcel {
    id: u32,
    weight: f32,
}

#[derive(Debug, Clone)]
struct Config {
    max_weight: f32,
}

/// A token type that cannot be cloned, as a connection cannot.
#[derive(Debug)]
struct Connection {
    host: String,
}

#[derive(Debug)]
struct Refused;

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("refused")
    }
}

impl std::error::Error for Refused {}

fn hash_of<T: Hash>(value: &T) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// The example from DESIGN §5, built and read back.
#[test]
fn the_weigh_example_is_wired_as_declared() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<Parcel>("Inbox");
    let heavy = b.place::<Parcel>("Heavy");
    let light = b.place::<Parcel>("Light");
    let count = b.place::<u32>("Count");
    let config = b.place::<Config>("Config");
    b.seed(
        inbox,
        [
            Parcel { id: 1, weight: 3.0 },
            Parcel {
                id: 2,
                weight: 30.0,
            },
        ],
    );
    b.seed(config, [Config { max_weight: 10.0 }]);

    let weigh = b
        .transition(
            "Weigh",
            (
                ResetArc::new(inbox).at_least(1).named("inbox"),
                ReadArc::new(config).named("config"),
            ),
            (
                heavy.named("heavy").passing_on("inbox").at_least(0),
                light.named("light").passing_on("inbox").at_least(0),
                count.named("count").at_most(1),
            ),
            |parcels: Vec<Lent<Parcel>>, cfg: &Config| {
                let (h, l): (Vec<_>, Vec<_>) =
                    parcels.into_iter().partition(|p| p.weight > cfg.max_weight);
                let n = (h.len() + l.len()) as u32;
                let on =
                    |all: Vec<Lent<Parcel>>| all.into_iter().map(Lent::pass_on).collect::<Vec<_>>();
                (on(h), on(l), Some(n))
            },
        )
        .id();

    let net = b.build().expect("distinct names");

    let transitions: Vec<_> = net.transitions().collect();
    assert_eq!(transitions.len(), 1);
    let (id, info) = transitions[0];
    assert_eq!(id, weigh);
    assert_eq!(info.name, "Weigh");
    assert_eq!(
        info.inputs,
        [(inbox.id(), RESET_AT_LEAST_1), (config.id(), READ),],
        "input arcs keep declaration order, which is the function's parameter order"
    );
    assert_eq!(
        info.outputs,
        [heavy.id(), light.id(), count.id()],
        "output arcs keep declaration order, which is the returned tuple's order"
    );
    assert!(info.switched_on);
    assert_eq!(net.transition_named("Weigh"), Some(weigh));
    assert_eq!(net.transition_named("Nowhere"), None);
}

#[test]
fn transition_ids_are_handed_out_in_declaration_order() {
    let mut b = NetBuilder::new();
    let numbers = b.place::<u32>("Numbers");

    let first = b
        .transition("First", (), (numbers.named("numbers"),), || (1_u32,))
        .id();
    let second = b
        .transition("Second", (), (numbers.named("numbers"),), || (2_u32,))
        .id();
    let third = b
        .transition("Third", (), (numbers.named("numbers"),), || (3_u32,))
        .id();
    assert_eq!([first, second, third], [first, second, third]);

    let net = b.build().unwrap();
    let ids: Vec<TransitionId> = net.transitions().map(|(id, _)| id).collect();
    let names: Vec<&str> = net.transitions().map(|(_, info)| info.name).collect();
    assert_eq!(ids, [first, second, third]);
    assert_eq!(names, ["First", "Second", "Third"]);
    assert_ne!(first, second);
}

/// One transition function parameter per arc kind, each with the type that
/// kind produces.
#[test]
fn every_arc_kind_is_accepted_with_its_own_parameter_type() {
    let mut b = NetBuilder::new();
    let one = b.place::<u32>("One");
    let many = b.place::<u32>("Many");
    let read = b.place::<Config>("Read");
    let live = b.place::<u32>("Live");
    let total = b.place::<u32>("Total");

    b.transition(
        "Every kind",
        (
            TakeArc::new(one).named("one"),
            ResetArc::new(many).at_least(1).named("many"),
            SurveyArc::new(read).named("read"),
            ReadArc::new(live).named("live"),
        ),
        (total.named("total"),),
        |taken: Lent<u32>, batch: Vec<Lent<u32>>, cfgs: Vec<&Config>, live: &u32| {
            let limits = cfgs.iter().map(|cfg| cfg.max_weight as u32).sum::<u32>();
            (*live + *taken + batch.iter().map(|n| **n).sum::<u32>() + limits,)
        },
    );

    let net = b.build().unwrap();
    let (_, info) = net.transitions().next().unwrap();
    let kinds: Vec<ArcKind> = info.inputs.iter().map(|(_, kind)| *kind).collect();
    assert_eq!(kinds, [TAKE, RESET_AT_LEAST_1, SURVEY, READ]);
    assert!(kinds[0].consumes() && kinds[1].consumes());
    assert!(!kinds[2].consumes() && !kinds[3].consumes());
}

#[test]
fn a_transition_function_may_have_no_inputs_or_twelve() {
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("Numbers");
    // Twelve *distinct* places: a transition reads one place through one
    // arc, so twelve inputs need twelve places.
    let (p0, p1, p2, p3) = (
        b.place::<u32>("P0"),
        b.place::<u32>("P1"),
        b.place::<u32>("P2"),
        b.place::<u32>("P3"),
    );
    let (p4, p5, p6, p7) = (
        b.place::<u32>("P4"),
        b.place::<u32>("P5"),
        b.place::<u32>("P6"),
        b.place::<u32>("P7"),
    );
    let (p8, p9, p10, p11) = (
        b.place::<u32>("P8"),
        b.place::<u32>("P9"),
        b.place::<u32>("P10"),
        b.place::<u32>("P11"),
    );

    b.transition("None", (), (p.named("p"),), || (0_u32,));
    b.transition(
        "Twelve",
        (
            TakeArc::new(p0).named("p0"),
            TakeArc::new(p1).named("p1"),
            TakeArc::new(p2).named("p2"),
            TakeArc::new(p3).named("p3"),
            TakeArc::new(p4).named("p4"),
            TakeArc::new(p5).named("p5"),
            TakeArc::new(p6).named("p6"),
            TakeArc::new(p7).named("p7"),
            TakeArc::new(p8).named("p8"),
            TakeArc::new(p9).named("p9"),
            TakeArc::new(p10).named("p10"),
            TakeArc::new(p11).named("p11"),
        ),
        (p.named("p"),),
        #[allow(clippy::too_many_arguments)]
        |a: Lent<u32>,
         c: Lent<u32>,
         d: Lent<u32>,
         e: Lent<u32>,
         f: Lent<u32>,
         g: Lent<u32>,
         h: Lent<u32>,
         i: Lent<u32>,
         j: Lent<u32>,
         k: Lent<u32>,
         l: Lent<u32>,
         m: Lent<u32>| { (*a + *c + *d + *e + *f + *g + *h + *i + *j + *k + *l + *m,) },
    );

    let net = b.build().unwrap();
    let arities: Vec<usize> = net
        .transitions()
        .map(|(_, info)| info.inputs.len())
        .collect();
    assert_eq!(arities, [0, 12]);
}

#[test]
fn a_transition_function_may_have_no_outputs_or_twelve() {
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("Numbers");
    // Twelve places: a transition has one output arc to a place.
    let s: Vec<PlaceRef<u32>> = (0..12).map(|i| b.place(format!("Sink {i}"))).collect();

    // Zero outputs: the transition function must return `()`, never a
    // discarded value.
    b.transition(
        "Sink it",
        (TakeArc::new(p).named("p"),),
        (),
        |_n: Lent<u32>| {},
    );
    b.transition(
        "Fan out",
        (TakeArc::new(p).named("p"),),
        (
            s[0].named("s_0"),
            s[1].named("s_1"),
            s[2].named("s_2"),
            s[3].named("s_3"),
            s[4].named("s_4"),
            s[5].named("s_5"),
            s[6].named("s_6"),
            s[7].named("s_7"),
            s[8].named("s_8"),
            s[9].named("s_9"),
            s[10].named("s_10"),
            s[11].named("s_11"),
        ),
        |n: Lent<u32>| (*n, *n, *n, *n, *n, *n, *n, *n, *n, *n, *n, *n),
    );

    let net = b.build().unwrap();
    let widths: Vec<usize> = net
        .transitions()
        .map(|(_, info)| info.outputs.len())
        .collect();
    assert_eq!(widths, [0, 12]);
}

/// What a transition function gives an output arc is one token, zero or
/// one, or many: the place's type decides which.
#[test]
fn an_output_arc_may_be_given_one_token_maybe_one_or_many() {
    let mut b = NetBuilder::new();
    let one = b.place::<u32>("One");
    let some = b.place::<u32>("Some");
    let many = b.place::<u32>("Many");
    let maybe = b.place::<Option<u32>>("Maybe");
    let batches = b.place::<Vec<u32>>("Batches");

    b.transition(
        "Slots",
        (),
        (
            one.named("one"),
            some.named("some").at_most(1),
            many.named("many").count(2),
        ),
        || (1_u32, None::<u32>, vec![2_u32, 3]),
    );
    // A place whose type is itself an `Option` or a `Vec` takes such a value
    // as *one* token: the place's type is what the value is matched against.
    b.transition(
        "Containers",
        (),
        (maybe.named("maybe"), batches.named("batches")),
        || (Some(1_u32), vec![2_u32, 3]),
    );
    // Many tokens into a `Vec<u32>` place therefore need a `Vec<Vec<u32>>`.
    b.transition(
        "Many batches",
        (),
        (batches.named("batches").count(2),),
        || (vec![vec![1_u32], vec![2]],),
    );

    let net = b.build().unwrap();
    assert_eq!(net.transitions().count(), 3);
}

#[test]
fn a_transition_function_may_return_a_result() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<Parcel>("Inbox");
    let count = b.place::<u32>("Count");

    b.transition(
        "Fallible",
        (TakeArc::new(inbox).named("inbox"),),
        (count.named("count"),),
        |parcel: Lent<Parcel>| -> Result<(u32,), Refused> {
            if parcel.weight < 0.0 {
                Err(Refused)
            } else {
                Ok((parcel.id,))
            }
        },
    );
    // A `Result` with no outputs at all is still a `Result`.
    b.transition("Nothing or else", (), (), || -> Result<(), Refused> {
        Ok(())
    });

    let net = b.build().unwrap();
    assert_eq!(net.transitions().count(), 2);
}

/// Transition functions are `Fn` and must be `Send + Sync`: what one
/// shares with its host is an `Arc`, a `Mutex` or an atomic, and what it
/// must remember between firings is a token, here a running total it takes
/// and hands on.
#[test]
fn a_transition_function_may_capture_state() {
    let fired = Arc::new(AtomicU32::new(0));
    let seen = Arc::new(std::sync::Mutex::new(Vec::<u32>::new()));

    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let total = b.place::<u32>("Total");
    b.seed(inbox, [1, 2]);
    b.seed(total, [0]);

    let counter = Arc::clone(&fired);
    let log = Arc::clone(&seen);
    b.transition(
        "Counting",
        (
            TakeArc::new(inbox).named("inbox"),
            TakeArc::new(total).named("total"),
        ),
        (total.named("total"),),
        move |n: Lent<u32>, sum: Lent<u32>| {
            counter.fetch_add(1, Ordering::Relaxed);
            log.lock().expect("not poisoned").push(*n);
            (*sum + *n,)
        },
    );

    let mut net = b.build().unwrap();
    assert_eq!(net.transitions().count(), 1);
    // Nothing has fired, so the captured state is untouched.
    assert_eq!(fired.load(Ordering::Relaxed), 0);
    assert!(seen.lock().unwrap().is_empty());

    while net.step_one().unwrap().is_some() {}
    assert_eq!(fired.load(Ordering::Relaxed), 2);
    assert_eq!(*seen.lock().unwrap(), [1, 2]);
    let (sum, _) = net.tokens(total.id()).next().unwrap();
    assert_eq!(
        net.token::<u32>(total.id(), sum),
        Some(&3),
        "the running total survives between firings as a token"
    );
}

#[test]
fn duplicate_transition_names_are_a_build_error() {
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("Numbers");
    b.transition(
        "Same",
        (TakeArc::new(p).named("p"),),
        (),
        |_n: Lent<u32>| {},
    );
    b.transition(
        "Same",
        (TakeArc::new(p).named("p"),),
        (),
        |_n: Lent<u32>| {},
    );

    match b.build() {
        Err(BuildError::DuplicateTransitionName { name, .. }) => assert_eq!(name, "Same"),
        other => panic!("expected a duplicate transition name error, got {other:?}"),
    }
}

/// A read lends its token where it lies and clones nothing, so it is fine
/// on a place that cannot clone.
#[test]
fn a_no_clone_place_can_be_read() {
    let mut b = NetBuilder::new();
    let connections = b.place_no_clone::<Connection>("Connections");
    let names = b.place::<String>("Names");
    b.transition(
        "Peek",
        (ReadArc::new(connections).named("connections"),),
        (names.named("names"),),
        |c: &Connection| (c.host.clone(),),
    );

    let net = b.build().expect("reading needs no cloner");
    let (_, info) = net.transitions().next().unwrap();
    assert_eq!(info.inputs, [(connections.id(), READ)]);
}

/// A take arc consumes rather than clones, so it is fine on such a place.
#[test]
fn a_no_clone_place_can_still_be_taken_from() {
    let mut b = NetBuilder::new();
    let connections = b.place_no_clone::<Connection>("Connections");
    let names = b.place::<String>("Names");
    b.transition(
        "Use it up",
        (TakeArc::new(connections).named("connections"),),
        (names.named("names"),),
        |c: Lent<Connection>| (c.host.clone(),),
    );

    let net = b.build().expect("taking needs no cloner");
    assert_eq!(net.transitions().count(), 1);
}

/// Declaring a transition is setup, like seeding: no events, no ticks.
#[test]
fn declaring_transitions_leaves_the_counters_at_zero() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1, 2]);
    b.transition(
        "Copy",
        (TakeArc::new(inbox).named("inbox"),),
        (out.named("out").passing_on("inbox"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    let mut net = b.build().unwrap();

    assert_eq!(net.state_counter(), 0);
    assert_eq!(
        net.topology_counter(),
        0,
        "the wiring is where the net starts"
    );
    assert_eq!(net.counts().landed, 0);
    assert_eq!(net.drain_events().count(), 0);
}

#[test]
#[should_panic(expected = "but this is net")]
fn a_place_handle_from_another_net_cannot_be_an_arc() {
    let mut other = NetBuilder::new();
    let elsewhere = other.place::<u32>("Elsewhere");

    let mut b = NetBuilder::new();
    let here = b.place::<u32>("Here");
    b.transition(
        "Wrong net",
        (TakeArc::new(elsewhere).named("elsewhere"),),
        (here.named("here").passing_on("elsewhere"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
}

#[test]
#[should_panic(expected = "but this is net")]
fn a_place_handle_from_another_net_cannot_be_an_output() {
    let mut other = NetBuilder::new();
    let elsewhere = other.place::<u32>("Elsewhere");

    let mut b = NetBuilder::new();
    let here = b.place::<u32>("Here");
    b.transition(
        "Wrong net",
        (TakeArc::new(here).named("here"),),
        (elsewhere.named("elsewhere").passing_on("here"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
}

/// Two nets number their places from zero, so the index alone is not an
/// identity: the stamp is what tells two handles apart.
#[test]
fn handles_with_the_same_index_in_different_nets_differ() {
    let mut a = NetBuilder::new();
    let here: PlaceRef<u32> = a.place::<u32>("First");

    let mut b = NetBuilder::new();
    let there: PlaceRef<u32> = b.place::<u32>("First");

    assert_eq!(here.id(), there.id(), "same index");
    assert_ne!(here.net(), there.net(), "different net");
    assert_ne!(here, there);
    assert_ne!(hash_of(&here), hash_of(&there));
}

#[test]
fn every_net_has_its_own_id() {
    let first = NetBuilder::new().build().unwrap();
    let second = NetBuilder::new().build().unwrap();
    assert_ne!(first.id(), second.id());

    let mut b = NetBuilder::new();
    let p = b.place::<u32>("Numbers");
    let net = b.build().unwrap();
    assert_eq!(p.net(), net.id(), "handles carry the id of their own net");
}
