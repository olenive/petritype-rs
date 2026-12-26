//! What a refusal says of the firing it names is true of it, in the Python
//! library's words: a firing between tries is said to be between tries, not
//! reserved, where a load, a new clock, a net built in or a removal of its
//! carrier is refused for it; and a token that an abandoned function keeps is
//! said to be one it was handed, naming the function's firing, not one that
//! a firing of a net around reads. No test sleeps: the clock stands still,
//! and the function waits at a gate.

use std::time::Duration;

use petritype::control::Value;
use petritype::{
    BuildError, Clock, Command, CommandError, FailureKind, FiringId, Lent, Net, NetBuilder,
    NetError, PathStep, TakeArc, Timing,
};

use crate::support;
use support::gate::{Gate, Returns};

/// What the firings of `Fetch` are.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Under {
    Reserved,
    BetweenTries,
    /// One of each.
    Both,
}

/// A net whose `Fetch` declines each order's first try and has another a
/// minute on.
fn fetching() -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    let orders = b.place::<u32>("Orders");
    #[cfg(feature = "serde")]
    b.serializable(orders);
    b.seed(orders, [1, 2]);
    b.transition(
        "Fetch",
        (TakeArc::new(orders).named("order"),),
        (),
        |_: Lent<u32>| Err::<(), _>(std::io::Error::other("declined")),
    )
    .inline()
    .auto_concurrency(2)
    .waits_for_launch()
    .tries(2)
    .wait_between_tries(Timing::after(Duration::from_secs(60)));
    b.build().unwrap()
}

/// Has the firings of `Fetch` in `net` be `under` way so.
fn start(net: &mut Net, under: Under) {
    let fetch = net.transition_named("Fetch").expect("Fetch");
    let first = net.fire(fetch).unwrap().expect("named");
    if under != Under::Reserved {
        net.launch(first.id(), Value::None).unwrap();
        assert!(first.is_between_tries());
    }
    if under == Under::Both {
        net.fire(fetch).unwrap().expect("named");
    }
}

/// Checks that `refused` is for `Fetch`, and that it, its flags and the
/// firing it names, `which`, say what its firings are.
fn says(refused: &NetError, under: Under, which: u64) {
    let NetError::InFlight {
        name,
        firing,
        reserved,
        between_tries,
        ..
    } = refused
    else {
        panic!("{under:?}: {refused:?}");
    };
    // A firing between tries is not said to be reserved.
    let waits = under == Under::BetweenTries;
    assert_eq!(
        (name.as_str(), firing.get(), *reserved, *between_tries),
        ("Fetch", which, !waits, waits)
    );
    let own = format!("transition \"Fetch\" (TransitionId(0)) {}", words(under));
    assert!(refused.to_string().starts_with(&own), "{refused}");
}

fn words(under: Under) -> &'static str {
    match under {
        Under::BetweenTries => "is between tries",
        Under::Reserved | Under::Both => "is reserved",
    }
}

#[test]
fn a_firing_between_tries_is_said_to_be_between_tries() {
    let still = || Clock::simulated(std::time::SystemTime::UNIX_EPOCH);
    for under in [Under::Reserved, Under::BetweenTries, Under::Both] {
        let mut net = fetching();
        net.set_clock(still()).unwrap();
        start(&mut net, under);
        // Of one between tries and one reserved, the second.
        let told = if under == Under::Both { 2 } else { 1 };
        says(
            &net.set_clock(still()).expect_err("a new clock"),
            under,
            told,
        );
        #[cfg(feature = "serde")]
        {
            let marking = fetching().export_marking().unwrap();
            match net.import_marking(&marking) {
                // A load tells each, by their numbers.
                Err(CommandError::Net(load)) if under == Under::Both => {
                    says(&load, Under::BetweenTries, 1);
                    let words = load.to_string();
                    let also = "; also, firing 2 of transition \"Fetch\" is reserved";
                    assert!(words.ends_with(also), "{words}");
                }
                Err(CommandError::Net(load)) => says(&load, under, told),
                other => panic!("{under:?}: {other:?}"),
            }
        }

        let mut b = NetBuilder::new();
        let sheds = b.place_nested::<Net>("Sheds");
        b.seed(sheds, [net]);
        let built = b.build().expect_err("a net under way built in");
        assert!(
            matches!(built, BuildError::InFlight { firing, reserved, between_tries, .. }
                if firing.get() == told
                    && between_tries == (under == Under::BetweenTries)
                    && reserved != between_tries),
            "{built:?}"
        );
        let said = format!("transition \"Fetch\" (TransitionId(0)) {}", words(under));
        assert!(built.to_string().contains(&said), "{built}");

        let mut b = NetBuilder::new();
        b.exposed();
        b.clock(still());
        let sheds = b.place_nested::<Net>("Sheds");
        b.seed(sheds, [fetching()]);
        let mut yard = b.build().unwrap();
        let (shed, _) = yard.tokens(sheds.id()).next().expect("a shed");
        yard.nested_scope(sheds.id(), shed, |nets| start(nets[0].1, under))
            .unwrap();
        let removed = yard.remove(sheds.id(), shed).expect_err("a busy carrier");
        // A refused write tells each firing for itself, the first by id
        // first: here the one between tries.
        let NetError::InFlight { also, .. } = &removed else {
            panic!("{under:?}: {removed:?}");
        };
        match under {
            Under::Both => {
                assert!(matches!(
                    removed,
                    NetError::InFlight {
                        reserved: false,
                        between_tries: true,
                        ..
                    }
                ));
                assert_eq!(also.len(), 1, "{also:?}");
                says(&also[0], Under::Reserved, 2);
            }
            _ => {
                says(&removed, under, 1);
                assert!(also.is_empty(), "{also:?}");
            }
        }
    }
}

/// `Slow` took, or reads, a token of the net's own, or of a port of a subnet
/// place, and its function, abandoned, has not returned: every change of the
/// token names that firing, and why its function was abandoned.
#[test]
fn a_token_an_abandoned_function_keeps_is_said_to_be_one_it_was_handed() {
    for inside in [false, true] {
        let gate = Gate::new();
        let holding = |b: &mut NetBuilder, held: Gate| {
            let trays = b.place_nested::<Net>("Trays");
            b.seed(trays, [NetBuilder::new().build().unwrap()]);
            b.transition(
                "Slow",
                (TakeArc::new(trays).named("tray"),),
                (),
                move |_: Lent<Net>| held.pass(),
            );
            trays
        };
        let mut b = NetBuilder::new();
        b.exposed();
        let trays = if inside {
            let mut bench = NetBuilder::new();
            let trays = holding(&mut bench, gate.clone());
            bench.port(trays);
            let bench = b.subnet_place("Bench", bench.build().unwrap());
            b.port_of::<Net>(bench, "Trays")
        } else {
            holding(&mut b, gate.clone())
        };
        let mut net = b.build().unwrap();
        let returns = Returns::of(&mut net);
        let launched = match net.place_named("Bench") {
            Some(bench) => net.subnet_scope(bench, |bench| bench.step()).unwrap(),
            None => net.step(),
        };
        assert_eq!(launched.unwrap().len(), 1);
        gate.arrivals(1);
        assert_eq!(net.cancel_in_flight().len(), 1);
        let (tray, _) = net.tokens(trays.id()).next().expect("put back");
        let spare = || NetBuilder::new().build().unwrap();
        let refusals = [
            net.remove(trays.id(), tray).expect_err("a removal"),
            net.replace(trays, tray, spare())
                .expect_err("a replacement"),
            match net.apply(Command::set_tokens(trays, [spare()])) {
                Err(CommandError::Net(set)) => set,
                other => panic!("a set: {other:?}"),
            },
            net.nested_scope(trays.id(), tray, |_| ())
                .expect_err("a reach"),
        ];
        for (refused, act) in refusals.into_iter().zip([
            "remove a token from",
            "replace a token in",
            "set the tokens of",
            "reach into a token of",
        ]) {
            let case = format!("inside {inside}, {act}");
            let NetError::BeingRead {
                reader: Some((_, slow)),
                firing: Some(firing),
                abandoned: Some(FailureKind::Cancelled),
                path,
                ..
            } = &refused
            else {
                panic!("{case}: {refused:?}");
            };
            assert_eq!((&**slow, *firing), ("Slow", FiringId::new(1)), "{case}");
            assert_eq!(
                matches!(**path, [PathStep::Subnet { .. }]),
                inside,
                "{case}"
            );
            let said = refused.message_naming(None, None);
            let at = said.split_once(": ").expect("an act").1;
            let of = at.find(", abandoned").expect("why");
            assert!(
                said.starts_with(&format!("cannot {act} place \"")),
                "{case}: {said}"
            );
            assert!(
                at.starts_with("the function of firing 1 of transition \"Slow\""),
                "{case}: {said}"
            );
            assert_eq!(
                &at[of..],
                ", abandoned when its firing was cancelled, was handed token 0, until it \
                 returns, and a firing that ran out of time, passed its deadline or was cancelled \
                 keeps every token it was handed in use, those put back included, while its \
                 function, abandoned, has not returned. Make the change once the function has \
                 returned",
                "{case}"
            );
        }
        gate.open();
        returns.next();
        net.catch_up().unwrap();
        net.remove(trays.id(), tray).expect("let go of");
    }
}
