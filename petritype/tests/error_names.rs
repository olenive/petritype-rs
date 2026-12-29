//! Integration tests for one cross-cutting decision: a runtime error about a
//! thing that *exists* names it as well as numbering it.
//!
//! An error escapes the scope the net lives in. A `?` in `main` prints the
//! message and exits the process, and by then `PlaceId(3)` is useless to the
//! person reading the log: the net that could have turned it into a name is
//! gone. So the name goes in the `Display` message and the id stays as the
//! field a program matches on, and these tests are the message half of that
//! bargain: one per variant that gained a name, asserting the quoted name
//! *and* the id.
//!
//! Three of the variants are not reachable from out here and are tested
//! beside the code that raises them: [`NetError::NoClonePlace`] in
//! `parameters_and_snapshots.rs`, and `NetError::NotInFlight` and
//! `PlacementError::WrongType` in the crate's own `firing` tests, both of
//! which need a handle or a `Completed` only the crate can mint.
//!
//! A not-found error ([`NetError::NoSuchPlace`],
//! [`NetError::UnknownTransition`], [`NetError::ForeignFiring`]) carries its
//! id alone, and is not tested here: there is no name to carry.

use std::any::Any;

use petritype::drivers::{self, Limits, Mode};
use petritype::{
    BuildError, Command, CommandError, FiringFailed, Lent, Net, NetBuilder, NetError,
    NotEnabledReason, Panicked, PassOn, Placement, PlacementError, PlacementFunction, TakeArc,
    TransitionId,
};

use crate::support;
use support::Waiting;
use support::gate::Gate;

/// The failure of a firing waited for, which failed.
fn failed_firing(waited: Result<Option<TransitionId>, NetError>) -> FiringFailed {
    match waited {
        Err(NetError::FiringFailed(failed)) => failed,
        other => panic!("a failed firing, not {other:?}"),
    }
}

/// The error a failing transition function returns, so that the failure has
/// something to say for itself.
#[derive(Debug)]
struct Broken;

impl std::fmt::Display for Broken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the scales are broken")
    }
}

impl std::error::Error for Broken {}

#[test]
fn a_transition_that_cannot_fire_is_named() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    let double = b
        .transition(
            "Double",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"),),
            |n: Lent<u32>| (*n * 2,),
        )
        .id();
    let mut net = b.build().expect("a one-transition net");

    let error = net.fire(double).expect_err("Inbox is empty");
    assert!(
        matches!(
            &error,
            NetError::NotEnabled {
                transition,
                reason,
                ..
            } if *transition == double && **reason == NotEnabledReason::NoBinding
        ),
        "{error:?}",
    );
    assert_eq!(
        error.to_string(),
        "transition \"Double\" is not enabled: no binding",
    );
}

/// A transition asked to fire that is not enabled says why, for each of
/// the three reasons there are: switched off, its auto-concurrency
/// reached, or no binding.
#[test]
fn a_transition_that_is_not_enabled_says_why() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    let empty = b.place::<u32>("Empty");
    b.seed(inbox, [1, 2]);
    let weigh = b
        .transition(
            "Weigh",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out").passing_on("inbox"),),
            move |n: Lent<u32>| {
                held.pass();
                (n.pass_on(),)
            },
        )
        .id();
    let sort = b
        .transition(
            "Sort",
            (TakeArc::new(empty).named("empty"),),
            (out.named("out").passing_on("empty"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .id();
    let mut net = b.build().expect("two transitions");
    let refusal = |net: &mut Net, transition| {
        let error = net.fire(transition).expect_err("not enabled");
        let NetError::NotEnabled { reason, .. } = &error else {
            panic!("not enabled, not {error:?}");
        };
        ((**reason).clone(), error.to_string())
    };

    net.switch_off(weigh).expect("a switch");
    assert_eq!(
        refusal(&mut net, weigh),
        (
            NotEnabledReason::SwitchedOff { firing: None },
            "transition \"Weigh\" is not enabled: switched off".to_owned()
        )
    );
    net.switch_on(weigh).expect("a switch");

    let firing = net.fire(weigh).unwrap().expect("named");
    assert_eq!(
        refusal(&mut net, weigh),
        (
            NotEnabledReason::AutoConcurrencyReached {
                auto_concurrency: 1
            },
            "transition \"Weigh\" is not enabled: its auto-concurrency, 1, is reached".to_owned()
        )
    );

    assert_eq!(
        refusal(&mut net, sort),
        (
            NotEnabledReason::NoBinding,
            "transition \"Sort\" is not enabled: no binding".to_owned()
        )
    );
    gate.open();
    net.wait(&[firing]).expect("its own");
}

#[test]
fn a_place_that_holds_no_such_token_is_named() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    b.port(inbox);
    let mut net = b.build().expect("a net with one place");

    // An id retires with its token, so removing the same token twice is the
    // shortest way to an id this place has no token for.
    let token = net.put(inbox, 1);
    net.remove(inbox.id(), token).expect("the token is there");

    let error = net
        .remove(inbox.id(), token)
        .expect_err("and now it is not");
    assert!(
        matches!(error, NetError::NoSuchToken { place, .. } if place == inbox.id()),
        "{error:?}",
    );
    assert_eq!(
        error.to_string(),
        format!(
            "place \"Inbox\" ({:?}) holds no token {token:?}",
            inbox.id()
        ),
    );
}

#[test]
fn a_place_offered_the_wrong_type_is_named() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    b.port(inbox);
    let mut net = b.build().expect("a net with one place");
    let token = net.put(inbox, 1);

    let value: Box<dyn Any + Send + Sync> = Box::new("nope");
    let error = net
        .apply(Command::Replace {
            place: inbox.id(),
            token,
            value,
            net: None,
        })
        .expect_err("Inbox holds u32");
    assert!(
        matches!(
            error,
            CommandError::Net(NetError::TypeMismatch { place, .. }) if place == inbox.id()
        ),
        "{error:?}",
    );
    assert_eq!(
        error.to_string(),
        format!("place \"Inbox\" ({:?}) holds u32, not <erased>", inbox.id()),
    );
}

#[test]
fn a_failed_firing_names_its_transition() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1]);
    let weigh = b
        .transition(
            "Weigh",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"),),
            |_n: Lent<u32>| -> Result<(u32,), Broken> { Err(Broken) },
        )
        .id();
    let mut net = b.build().expect("a one-transition net");

    let failure = failed_firing(net.step_one());
    assert_eq!(failure.transition, weigh);
    assert_eq!(
        failure.to_string(),
        format!("transition \"Weigh\" ({weigh:?}) failed: the scales are broken"),
    );
}

#[test]
fn a_spent_fuse_names_the_transition_it_refused() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1]);
    let double = b
        .transition(
            "Double",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"),),
            |n: Lent<u32>| (*n * 2,),
        )
        .id();
    let mut net = b.build().expect("a one-transition net");

    let limits = Limits {
        error_after_n_firings: Some(0),
        ..Limits::default()
    };
    let error = drivers::run(&mut net, Mode::Sequential, limits)
        .expect_err("a spent fuse and an enabled transition");
    assert_eq!(
        error.to_string(),
        format!(
            "error_after_n_firings=0 spent after 0 firings, and transition \"Double\" \
             ({double:?}) was about to launch"
        ),
    );
}

#[test]
fn a_placement_outside_the_declaration_names_the_transition_the_arc_and_the_place() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let uploads = b.place::<u32>("Uploads");
    let elsewhere = b.place::<u32>("Elsewhere");
    let to_elsewhere = elsewhere.named("elsewhere").arc_ref();
    b.seed(inbox, [1]);
    let weigh = b
        .transition(
            "Weigh",
            (TakeArc::new(inbox).named("inbox"),),
            (uploads.named("uploads"),),
            (|n: Lent<u32>| n.pass_on()).placement_function("astray", move |n: PassOn<u32>| {
                Placement::new().along(&to_elsewhere, n)
            }),
        )
        .id();
    let mut net = b.build().expect("a placement needs no routing table");

    let failure = failed_firing(net.step_one());
    let refused = failure
        .error
        .downcast_ref::<PlacementError>()
        .expect("the firing failed on its placement");
    assert!(
        matches!(
            refused,
            PlacementError::NotAnOutputArc { transition, arc, place, .. }
                if *transition == weigh && arc == "elsewhere" && *place == elsewhere.id()
        ),
        "{refused:?}",
    );
    assert_eq!(
        refused.to_string(),
        format!(
            "transition \"Weigh\" ({weigh:?}): pair 0 of its placement names \"elsewhere\" into \
             place \"Elsewhere\" ({:?}), which is not an output arc of the transition; its output \
             arcs are \"uploads\"; also, output arc \
             \"uploads\" of transition \"Weigh\" carries exactly 1 token, and the firing produced \
             0: declare the number it produces on the arc, a count, as_many_as, or a range from \
             at_least to at_most, at_most_any or at_most_as_many_as",
            elsewhere.id(),
        ),
    );
}

/// `BuildError`, `PlacementError` and `Panicked` are `Clone`,
/// `PartialEq` and `Eq`: a copy compares equal to the error
/// it was taken from, and a test compares one with `assert_eq!`.
#[test]
fn the_build_placement_and_panic_errors_compare_and_copy() {
    fn clone_eq<E: Clone + PartialEq + Eq + std::fmt::Debug>(error: &E) {
        assert_eq!(&error.clone(), error);
    }

    let mut b = NetBuilder::new();
    b.place::<u32>("Twice");
    b.place::<u32>("Twice");
    let built = b.build().expect_err("a name given twice");
    clone_eq(&built);
    assert_eq!(
        built,
        BuildError::DuplicatePlaceName {
            name: "Twice".to_owned(),
            also: Box::default()
        }
    );

    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let uploads = b.place::<u32>("Uploads");
    let elsewhere = b.place::<u32>("Elsewhere").named("elsewhere").arc_ref();
    b.seed(inbox, [1, 2]);
    b.port(inbox);
    b.transition(
        "Weigh",
        (TakeArc::new(inbox).named("inbox"),),
        (uploads.named("uploads"),),
        (|n: Lent<u32>| {
            assert_ne!(*n, 2, "the scales broke");
            n.pass_on()
        })
        .placement_function("astray", move |n: PassOn<u32>| {
            Placement::new().along(&elsewhere, n)
        }),
    );
    let mut net = b.build().expect("a net");
    let failed = failed_firing(net.step_one());
    clone_eq(
        failed
            .error
            .downcast_ref::<PlacementError>()
            .expect("a placement error"),
    );
    // The failed firing's token is back; the next is the one that breaks.
    net.set_tokens(inbox, [2]);
    let failed = failed_firing(net.step_one());
    let panicked = failed
        .error
        .downcast_ref::<Panicked>()
        .expect("a caught panic");
    clone_eq(panicked);
    assert!(panicked.message.contains("the scales broke"), "{panicked}");
}

#[cfg(feature = "serde")]
mod json {
    use petritype::{CommandError, JsonCommand, NetBuilder};
    use serde_json::Value;

    #[test]
    fn a_place_with_no_codec_is_named() {
        let mut b = NetBuilder::new();
        let notes = b.place::<String>("Notes");
        let mut net = b.build().expect("a net with one place");

        let error = net
            .apply_json(JsonCommand::Extend {
                place: String::from("Notes"),
                tokens: vec![Value::from("hello")],
            })
            .expect_err("Notes was never marked serializable");
        assert!(
            matches!(error, CommandError::NotSerializable { place, .. } if place == notes.id()),
            "{error:?}",
        );
        assert_eq!(
            error.to_string(),
            format!(
                "place \"Notes\" ({:?}) is not marked serializable",
                notes.id()
            ),
        );
    }

    #[test]
    fn a_token_that_does_not_parse_names_its_place() {
        let mut b = NetBuilder::new();
        let counts = b.place::<u32>("Counts");
        b.serializable(counts);
        let mut net = b.build().expect("a net with one place");

        let error = net
            .apply_json(JsonCommand::Extend {
                place: String::from("Counts"),
                tokens: vec![Value::from("seven")],
            })
            .expect_err("\"seven\" is not a u32");
        assert!(
            matches!(error, CommandError::Net(petritype::NetError::InvalidToken { place, .. }) if place == counts.id()),
            "{error:?}",
        );
        let message = error.to_string();
        assert!(
            message.starts_with(&format!(
                "place \"Counts\" ({:?}): token does not parse as u32: ",
                counts.id()
            )),
            "{message}",
        );
    }
}
