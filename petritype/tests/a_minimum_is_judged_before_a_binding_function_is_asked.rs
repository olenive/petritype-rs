//! The tokens an arc of a number takes from a place are as many whichever
//! they are, so the search judges that place's minimum before it asks a
//! designer's function anything, beside a binding function as without one
//! (`rules/enabling.md` 3): where arcs of a number the function does not
//! decide are all that take from the place, its answer cannot change what
//! is taken there. Where an arc the function decides, or an arc of all,
//! takes from the place, the functions are asked first. What a status says
//! of why the place's limit holds the transition back is worked out by the
//! search that looks at no limit, which asks them. Each function records
//! its call; the lists are those of the Python library's twin, whose arcs
//! share one filter where each arc's here is its own.

#[path = "support/call_counts.rs"]
mod call_counts;

use petritype::drivers::{self, Limits, Mode};
use petritype::{
    BindingFunction, Candidates, Filter, Guard, InhibitorArc, Lent, Net, NetBuilder,
    NotEnabledReason, ResetArc, TakeArc, TransitionId,
};

use call_counts::{Calls, check};

/// What takes from `Stock` beside `x` of [`packing`], or decides `x`.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Stock {
    /// `x` alone, which the engine picks.
    Engine,
    /// `x` alone, which the binding function decides.
    Decided,
    /// `p` too, which the binding function decides.
    BesideDecided,
    /// `rest` too, an arc of all left to the default.
    BesideAll,
}

/// A closure that decides `p`.
fn deciding_p<F>(f: F) -> F
where
    F: for<'a> Fn(Candidates<'a, u32>) -> Option<(Vec<&'a u32>,)>,
{
    f
}

/// A closure that decides `x` and `p`.
fn deciding_both<F>(f: F) -> F
where
    F: for<'a> Fn(Candidates<'a, u32>, Candidates<'a, u32>) -> Option<(Vec<&'a u32>, Vec<&'a u32>)>,
{
    f
}

/// `tokens` written `1,2`.
fn listed(tokens: &[&u32]) -> String {
    let written: Vec<String> = tokens.iter().map(ToString::to_string).collect();
    written.join(",")
}

/// `Pack` takes `x` from `Stock`, which holds `held` and keeps 2, and the
/// one parcel its binding function chooses from `Parcels`, 5 and 6, each arc
/// with a filter, `x` with a guard too, while `Gate` holds no token its
/// filter accepts; what else takes from `Stock` is `stock`'s to say. `Pack`
/// may fire twice at once.
fn packing(stock: Stock, held: &[u32]) -> (Net, TransitionId, Calls) {
    let calls = Calls::new();
    let mut b = NetBuilder::new();
    let shelf = b.place::<u32>("Stock");
    let parcels = b.place::<u32>("Parcels");
    let gate = b.place::<u32>("Gate");
    let out = b.place::<u32>("Out");
    b.minimum(shelf, 2);
    b.seed(shelf, held.iter().copied());
    b.seed(parcels, [5, 6]);
    b.seed(gate, [9]);
    let keeps = || {
        let filter = calls.clone();
        Filter::function("keeps", move |token: &u32| {
            filter.record("filter", token);
            true
        })
    };
    let from = if stock == Stock::BesideDecided {
        shelf
    } else {
        parcels
    };
    let x = TakeArc::new(shelf).filter(keeps()).named("x");
    let p = TakeArc::new(from).list_of(1).filter(keeps()).named("p");
    let mut pack = if stock == Stock::BesideAll {
        b.transition(
            "Pack",
            (x, p, ResetArc::new(shelf).named("rest")),
            (out.named("y"),),
            |x: Lent<u32>, _: Vec<Lent<u32>>, _: Vec<Lent<u32>>| (*x,),
        )
    } else {
        b.transition(
            "Pack",
            (x, p),
            (out.named("y"),),
            |x: Lent<u32>, _: Vec<Lent<u32>>| (*x,),
        )
    };
    let (blocks, fits, bind) = (calls.clone(), calls.clone(), calls.clone());
    pack.inhibitor(
        InhibitorArc::new(gate)
            .filter(Filter::function("blocks", move |token: &u32| {
                blocks.record("inhibitor_filter", token);
                false
            }))
            .named("gate"),
    )
    .guard(Guard::function("fits", ("x",), move |x: &u32| {
        fits.record("guard", x);
        true
    }))
    .auto_concurrency(2)
    .inline();
    pack.binding_function(if stock == Stock::Decided {
        BindingFunction::function(
            "bind",
            ("x", "p"),
            ("x", "p"),
            deciding_both(move |x, p| {
                bind.record("bind", format!("{};{}", listed(&x), listed(&p)));
                Some((x[..1].to_vec(), p[..1].to_vec()))
            }),
        )
    } else {
        BindingFunction::function(
            "bind",
            ("p",),
            ("p",),
            deciding_p(move |p| {
                bind.record("bind", listed(&p));
                Some((p[..1].to_vec(),))
            }),
        )
    });
    let pack = pack.id();
    let mut net = b.build().expect("the net builds");
    net.check_kept_answers(false);
    (net, pack, calls)
}

/// What the search that looks at no limit asks, for a status, which says
/// why.
const UNLIMITED: &str = "
    inhibitor_filter(9) filter(1) guard(1) -- the engine's choice, no limit looked at
    filter(5) filter(6) bind(5,6) -- other: the function's candidates, and its answer
";

/// The function's answer cannot change what `x` takes from `Stock`: nothing
/// is asked, the binding function included, but by what says why.
#[test]
fn a_place_only_the_engine_s_arcs_take_from_is_judged_first() {
    for act in ["listing", "status of one", "fire", "step", "run"] {
        let (mut net, pack, calls) = packing(Stock::Engine, &[1, 2]);
        let told = match act {
            "listing" => Some(net.transition_statuses()[pack.index() as usize].clone()),
            "status of one" => net.transition_status(pack),
            "fire" => {
                assert!(net.fire(None).expect("a choice of none").is_none());
                None
            }
            "step" => {
                assert!(net.step().expect("a choice of none").is_empty());
                None
            }
            _ => {
                let run = drivers::run(&mut net, Mode::Sequential, Limits::default());
                assert!(run.expect("the run rests").quiesced);
                None
            }
        };
        check(
            act,
            &calls.take(),
            if told.is_some() { UNLIMITED } else { "" },
        );
        if let Some(status) = told {
            assert!(
                matches!(
                    status.held_back,
                    Some(NotEnabledReason::KeepsMinimum {
                        minimum: 2,
                        present: 2,
                        taking: 1,
                        ..
                    })
                ),
                "{act}: {status:?}"
            );
        }
    }
}

#[test]
#[rustfmt::skip]
fn where_an_arc_the_function_decides_or_an_arc_of_all_takes_there_they_are_asked_first() {
    for (stock, expected) in [
        (Stock::Decided, "
            inhibitor_filter(9) -- the inhibitor arc first
            filter(1) filter(2) filter(5) filter(6) bind(1,2;5,6) -- other: each candidate
        "),
        (Stock::BesideDecided, "
            inhibitor_filter(9) filter(1) guard(1) -- the engine's first choice
            =filter(1) filter(2) bind(2) -- again: p's filter, which is its own; other: what that leaves
            =filter(2) guard(2) bind(1) -- again: x's filter; other: the engine's next choice, and what it leaves
        "),
        (Stock::BesideAll, "
            inhibitor_filter(9) filter(1) guard(1) -- the engine's first choice
            filter(5) filter(6) bind(5,6) -- other: the function's candidates
            filter(2) guard(2) -- other: the engine's next choice
        "),
    ] {
        let (mut net, _, calls) = packing(stock, &[1, 2]);
        assert!(net.step().expect("a choice of none").is_empty(), "{stock:?}");
        check(&format!("{stock:?}"), &calls.take(), expected);
    }
}

/// `Stock` holds 3 and keeps 2: one firing fits, and the count of a second
/// asks nothing.
#[test]
fn the_enabling_degree_asks_nothing_of_a_firing_below_the_minimum() {
    let (net, pack, calls) = packing(Stock::Engine, &[1, 2, 3]);
    let status = net.transition_status(pack).expect("Pack");
    assert_eq!((status.enabled, status.enabling_degree), (true, 1));
    check("the status", &calls.take(), UNLIMITED);
}
