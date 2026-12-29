//! A run's limit on launches, its fuse (`Limits::error_after_n_firings`),
//! once spent fails the run with `DriverError::TooManyFirings` only as the
//! run is about to launch one firing more, the selector having chosen it,
//! in its own net and in the nets inside it, one firing at a time or
//! concurrently alike (`firing.md` 4): never for a transition that waits
//! for a free token, is outranked, or would be reserved. The error names
//! the transition and where its net is, as what a net waits for names it.

use std::sync::{Arc, Mutex};

use petritype::drivers::{self, DriverError, Limits, Mode};
use petritype::priority::{Offered, Selector};
use petritype::{
    Guard, Lent, Net, NetBuilder, PathStep, PlaceRef, Priority, ReadArc, TakeArc, TransitionId,
    Waiting,
};

const MODES: [Mode; 2] = [Mode::Sequential, Mode::Concurrent];

/// A fuse of none: spent before the run begins.
const SPENT: Limits = Limits {
    stop_after_n_firings: None,
    error_after_n_firings: Some(0),
    until: None,
};

/// Where the net the run reaches is: the net run, the subnet of its place
/// `Till`, or the net of the one token of its place `Tills`.
#[derive(Debug, Clone, Copy)]
enum Where {
    Own,
    Subnet,
    Token,
}

impl Where {
    /// How what a net waits for says where that net is.
    fn words(self) -> &'static str {
        match self {
            Where::Own => "",
            Where::Subnet => " (in the net of the subnet place \"Till\")",
            Where::Token => " (in the net of token 0 of place \"Tills\")",
        }
    }
}

const WHERE: [Where; 3] = [Where::Own, Where::Subnet, Where::Token];

/// A builder whose places are open to the test.
fn open() -> NetBuilder {
    let mut b = NetBuilder::new();
    b.exposed();
    b
}

/// The net a run goes through: `inner` itself, or a net holding it where
/// `at` says.
fn run_of(inner: Net, at: Where) -> Net {
    if let Where::Own = at {
        return inner;
    }
    let mut b = open();
    if let Where::Subnet = at {
        b.subnet_place("Till", inner);
    } else {
        let tills = b.place_nested::<Net>("Tills");
        b.seed(tills, [inner]);
    }
    b.build().unwrap()
}

/// `act` on the net `at` names, inside `net`.
fn inside<R>(net: &mut Net, at: Where, act: impl FnOnce(&mut Net) -> R) -> R {
    match at {
        Where::Own => act(net),
        Where::Subnet => {
            let till = net.place_named("Till").expect("a subnet place");
            net.subnet_scope(till, act).expect("the subnet")
        }
        Where::Token => {
            let tills = net.place_named("Tills").expect("a place of nets");
            let (token, _) = net.tokens(tills).next().expect("a net there");
            net.nested_scope(tills, token, |nets| act(&mut *nets[0].1))
                .expect("its net")
        }
    }
}

/// How many tokens the place `name` of the net `at` names holds.
fn count(net: &mut Net, at: Where, name: &str) -> usize {
    inside(net, at, |inner| {
        let place = inner.place_named(name).expect("a place of that name");
        inner.count(place)
    })
}

/// `Note`, inline, which takes a note from `Notes`, holding one, into
/// `Noted`.
fn noting(b: &mut NetBuilder) -> TransitionId {
    let from = b.place::<u32>("Notes");
    let to = b.place::<u32>("Noted");
    b.seed(from, [1]);
    b.transition(
        "Note",
        (TakeArc::new(from).named("note"),),
        (to.named("noted").passing_on("note"),),
        |note: Lent<u32>| (note.pass_on(),),
    )
    .inline()
    .id()
}

/// `Check`, of priority 2, waits for its launch and reads the order;
/// `Charge`, of priority 1, takes it; `Note`, of priority 0, takes a note.
/// Once `Check` is reserved, `Charge` waits for a free token and outranks
/// `Note`: nothing can launch.
fn till() -> (Net, TransitionId) {
    let mut b = open();
    let orders = b.place::<u32>("Orders");
    let paid: PlaceRef<u32> = b.place("Paid");
    b.seed(orders, [7]);
    let check = b
        .transition(
            "Check",
            (ReadArc::new(orders).named("order"),),
            (),
            |_: &u32| {},
        )
        .inline()
        .waits_for_launch()
        .priority(2.0)
        .id();
    b.transition(
        "Charge",
        (TakeArc::new(orders).named("order"),),
        (paid.named("paid").passing_on("order"),),
        |order: Lent<u32>| (order.pass_on(),),
    )
    .inline()
    .priority(1.0);
    noting(&mut b);
    (b.build().unwrap(), check)
}

/// The fuse is spent and `Check` is reserved: `Charge` waits for the order
/// and outranks `Note`, so nothing launches, and the run ends waiting for
/// `Check`'s launch, in its own net and below it, in either mode. One
/// firing at a time, the fuse blew for `Charge` in the run's own net, and
/// for `Note` below it.
#[test]
fn a_spent_fuse_does_not_blow_where_nothing_can_launch() {
    for mode in MODES {
        for at in WHERE {
            let case = format!("{mode:?}, {at:?}");
            let (inner, check) = till();
            let mut net = run_of(inner, at);
            let reserved = inside(&mut net, at, |inner| inner.fire(check))
                .unwrap()
                .expect("named");
            assert!(reserved.is_reserved(), "{case}");

            let summary = drivers::run(&mut net, mode, SPENT).expect(&case);
            assert!(!summary.quiesced, "{case}");
            let Some(Waiting::Launch(waiting)) = &summary.waiting else {
                panic!(
                    "{case}: waits for Check's launch, not {:?}",
                    summary.waiting
                );
            };
            assert_eq!(waiting.name, "Check", "{case}");
            assert_eq!(summary.counts.launched, 0, "{case}");
            assert_eq!(count(&mut net, at, "Noted"), 0, "{case}");
        }
    }
}

/// One firing spends a limit of 1, and is counted as one.
#[test]
fn a_fuse_spent_by_one_firing_says_one_firing() {
    let mut b = open();
    let notes = b.place::<u32>("Notes");
    let noted = b.place::<u32>("Noted");
    b.seed(notes, [1, 2]);
    let note = b
        .transition(
            "Note",
            (TakeArc::new(notes).named("note"),),
            (noted.named("noted").passing_on("note"),),
            |note: Lent<u32>| (note.pass_on(),),
        )
        .inline()
        .id();
    let mut net = b.build().unwrap();
    let limits = Limits {
        error_after_n_firings: Some(1),
        ..Limits::default()
    };
    let error = drivers::run(&mut net, Mode::Sequential, limits).expect_err("the fuse");
    assert_eq!(
        error.to_string(),
        format!(
            "error_after_n_firings=1 spent after 1 firing, and transition \"Note\" ({note:?}) was \
             about to launch"
        )
    );
}

/// The fuse is spent and `Note` alone can launch: the run fails as it is
/// about to launch it, naming `Note` and where its net is; nothing is
/// taken. Below the run's own net the error had no way down to the net.
#[test]
fn a_spent_fuse_blows_at_a_launch_naming_the_transition_and_its_net() {
    for mode in MODES {
        for at in WHERE {
            let case = format!("{mode:?}, {at:?}");
            let mut b = open();
            let note = noting(&mut b);
            let mut net = run_of(b.build().unwrap(), at);

            let error = drivers::run(&mut net, mode, SPENT).expect_err(&case);
            assert_eq!(
                error.to_string(),
                format!(
                    "error_after_n_firings=0 spent after 0 firings, and transition \"Note\" \
                     ({note:?}){} was about to launch",
                    at.words()
                ),
                "{case}"
            );
            let DriverError::TooManyFirings {
                transition,
                name,
                path,
                within,
                summary,
                ..
            } = error
            else {
                unreachable!("{case}: the fuse");
            };
            assert_eq!((transition, name.as_str()), (note, "Note"), "{case}");
            assert_eq!(within, at.words(), "{case}");
            let till = net.place_named("Till");
            let tills = net.place_named("Tills");
            match at {
                Where::Own => assert!(path.is_empty(), "{case}"),
                Where::Subnet => assert_eq!(
                    path,
                    [PathStep::Subnet {
                        place: till.unwrap()
                    }],
                    "{case}"
                ),
                Where::Token => assert!(
                    matches!(&path[..], [PathStep::Token { place, .. }] if Some(*place) == tills),
                    "{case}: {path:?}"
                ),
            }
            assert_eq!(summary.counts.launched, 0, "{case}");
            assert_eq!(count(&mut net, at, "Notes"), 1, "{case}: nothing taken");
        }
    }
}

/// What a run whose fuse is spent asks before it fails: `Work`'s guard,
/// its priority, and the net's selector, which chooses `Work`, in either
/// mode; the fuse blows at that choice. One firing at a time, the run asked
/// the guard and the priority, and failed unasked of the selector.
#[test]
fn a_spent_fuse_blows_once_the_selector_has_chosen() {
    for mode in MODES {
        let calls: Arc<Mutex<Vec<String>>> = Arc::default();
        let mut b = open();
        let jobs = b.place::<u32>("Jobs");
        b.seed(jobs, [1]);
        let (guarded, ranked, chosen) =
            (Arc::clone(&calls), Arc::clone(&calls), Arc::clone(&calls));
        b.transition(
            "Work",
            (TakeArc::new(jobs).named("job"),),
            (),
            |_: Lent<u32>| {},
        )
        .inline()
        .guard(Guard::function("judged", ("job",), move |job: &u32| {
            guarded.lock().unwrap().push(format!("guard({job})"));
            true
        }))
        .priority(Priority::function("ranked", ("job",), move |job: &u32| {
            ranked.lock().unwrap().push(format!("priority({job})"));
            0.0
        }));
        b.selector(Selector::function(
            "choose",
            (),
            move |offered: &[Offered]| {
                let names: Vec<&str> = offered.iter().map(|each| each.name).collect();
                chosen
                    .lock()
                    .unwrap()
                    .push(format!("selector([{}])", names.join(",")));
                offered.first().map(|each| each.transition)
            },
        ));
        let mut net = b.build().unwrap();
        // What a check of what the net keeps would ask is not the run's.
        net.check_kept_answers(false);
        calls.lock().unwrap().clear();

        let error = drivers::run(&mut net, mode, SPENT).expect_err("the fuse");
        assert!(
            matches!(&error, DriverError::TooManyFirings { name, .. } if name == "Work"),
            "{mode:?}: {error}"
        );
        assert_eq!(
            *calls.lock().unwrap(),
            ["guard(1)", "priority(1)", "selector([Work])"],
            "{mode:?}"
        );
        assert_eq!(net.count(jobs.id()), 1, "{mode:?}: nothing taken");
    }
}
