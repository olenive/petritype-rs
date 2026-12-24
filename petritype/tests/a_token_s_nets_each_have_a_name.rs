//! A token's nets are known by their names, so a token whose `Nested::nets`
//! gives one name to two of its nets is refused wherever it enters a place:
//! a put, a command, a firing's output, a transition function's put into a
//! net it holds, a load, and the initial marking
//! (`BuildError::NetsShareName`). `nets` is the designer's code and is
//! asked again each time the token enters a place, of what it says then.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use petritype::{
    Command, CommandError, FailureKind, Launch, Lent, Nested, Net, NetBuilder, NetError, Outcome,
    TakeArc,
};

/// Two nets in one token: named `left` and `right`, or both `twin` while
/// `twins` says so.
#[derive(Debug)]
struct Pair {
    left: Net,
    right: Net,
    twins: Arc<AtomicBool>,
}

impl Pair {
    fn new(twins: bool) -> Pair {
        Pair {
            left: NetBuilder::new().build().unwrap(),
            right: NetBuilder::new().build().unwrap(),
            twins: Arc::new(AtomicBool::new(twins)),
        }
    }

    fn names(&self) -> (&'static str, &'static str) {
        if self.twins.load(Ordering::Relaxed) {
            ("twin", "twin")
        } else {
            ("left", "right")
        }
    }
}

impl Nested for Pair {
    fn nets(&self) -> Vec<(&str, &Net)> {
        let (left, right) = self.names();
        vec![(left, &self.left), (right, &self.right)]
    }
    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        let (left, right) = self.names();
        vec![(left, &mut self.left), (right, &mut self.right)]
    }
}

const WORDS: &str = "a token for place \"Pairs\" carries two nets named \"twin\": a token's nets \
                     are known by their names, so each has one of its own";

fn shares_a_name(refused: &NetError) -> bool {
    matches!(refused, NetError::NetsShareName { place, name, .. } if place == "Pairs" && name == "twin")
}

/// A put and a command of such a token are refused, the net unchanged; a
/// pair named apart is put.
#[test]
fn a_put_and_a_command_are_refused_a_token_whose_nets_share_a_name() {
    let mut b = NetBuilder::new();
    let pairs = b.place_nested::<Pair>("Pairs");
    b.exposed();
    let mut net = b.build().unwrap();
    net.record_events(true);

    let refused = net.try_put(pairs, Pair::new(true)).unwrap_err();
    assert!(shares_a_name(&refused), "{refused:?}");
    assert_eq!(refused.to_string(), WORDS);
    match net.apply(Command::put(pairs, Pair::new(true))) {
        Err(CommandError::Net(refused)) => assert!(shares_a_name(&refused), "{refused:?}"),
        other => panic!("refused, not {other:?}"),
    }
    assert_eq!(net.count(pairs.id()), 0);
    assert_eq!(net.drain_events().count(), 0, "nothing told");
    net.try_put(pairs, Pair::new(false)).expect("named apart");
}

/// The initial marking refuses such a token as the net is built.
#[test]
fn a_seed_whose_nets_share_a_name_is_refused_as_the_net_is_built() {
    let mut b = NetBuilder::new();
    let pairs = b.place_nested::<Pair>("Pairs");
    b.seed(pairs, [Pair::new(true)]);
    let refused = b.build().unwrap_err();
    assert!(matches!(
        &refused,
        petritype::BuildError::NetsShareName { place, name, .. } if place == "Pairs" && name == "twin"
    ));
    assert_eq!(refused.to_string(), WORDS);
}

/// A firing whose output is such a token fails as it lands, as a result
/// that could not be placed, its tokens back.
#[test]
fn a_firing_whose_output_s_nets_share_a_name_fails() {
    let mut b = NetBuilder::new();
    let orders = b.place::<bool>("Orders");
    let pairs = b.place_nested::<Pair>("Pairs");
    b.seed(orders, [true]);
    let make = b
        .transition(
            "Make",
            (TakeArc::new(orders).named("order"),),
            (pairs.named("pair"),),
            |twins: Lent<bool>| (Pair::new(*twins),),
        )
        .id();
    let mut net = b.build().unwrap();
    let firing = net.fire_with(make, Launch::WAIT).unwrap().expect("named");
    let Some(Outcome::Failed(failed)) = firing.outcome() else {
        panic!("failed, not {:?}", firing.outcome());
    };
    assert_eq!(failed.kind, FailureKind::Unplaced);
    let refused = failed.error.downcast_ref::<NetError>().expect("a NetError");
    assert!(shares_a_name(refused), "{refused:?}");
    assert_eq!(net.count(pairs.id()), 0);
    assert_eq!(net.count(orders.id()), 1, "its token is back");
}

/// A transition function's put of such a token into a net its token carries
/// is refused as it is made, and fails the firing.
#[test]
fn a_transition_function_s_put_of_a_token_whose_nets_share_a_name_is_refused() {
    let mut inner = NetBuilder::new();
    let pairs = inner.place_nested::<Pair>("Pairs");
    inner.port(pairs);
    let inner = inner.build().unwrap();
    let mut b = NetBuilder::new();
    let yard = b.place_nested::<Net>("Yard");
    b.seed(yard, [inner]);
    let load = b
        .transition(
            "Load",
            (TakeArc::new(yard)
                .reaching([petritype::Reach::new("Pairs")])
                .named("truck"),),
            (yard.named("yard").passing_on("truck"),),
            |truck: Lent<Net>| -> Result<(petritype::PassOn<Net>,), NetError> {
                let pairs = truck.place_ref::<Pair>("Pairs").unwrap();
                let refused = truck.net().put(pairs, Pair::new(true)).unwrap_err();
                assert!(shares_a_name(&refused), "{refused:?}");
                Ok((truck.pass_on(),))
            },
        )
        .inline()
        .id();
    let mut net = b.build().unwrap();
    let firing = net.fire_with(load, Launch::WAIT).unwrap().expect("named");
    let Some(Outcome::Failed(failed)) = firing.outcome() else {
        panic!("failed, not {:?}", firing.outcome());
    };
    assert_eq!(failed.kind, FailureKind::TransitionFunction);
    assert!(
        failed
            .error
            .downcast_ref::<NetError>()
            .is_some_and(shares_a_name),
        "{}",
        failed.error
    );
}

/// `nets` is asked again as the token enters a place: a pair admitted
/// named apart, whose `nets` has since come to give one name twice, is
/// refused as a firing moves it on, and stays where it was.
#[test]
fn a_token_is_asked_again_as_it_enters_a_place() {
    let mut b = NetBuilder::new();
    let pairs = b.place_nested::<Pair>("Pairs");
    let moved = b.place_nested::<Pair>("Moved");
    let pair = Pair::new(false);
    let twins = Arc::clone(&pair.twins);
    b.seed(pairs, [pair]);
    let mv = b
        .transition(
            "Move",
            (TakeArc::new(pairs).named("pair"),),
            (moved.named("moved").passing_on("pair"),),
            |pair: Lent<Pair>| (pair.pass_on(),),
        )
        .inline()
        .id();
    let mut net = b.build().expect("named apart as it is built");
    twins.store(true, Ordering::Relaxed);
    let firing = net.fire_with(mv, Launch::WAIT).unwrap().expect("named");
    let Some(Outcome::Failed(failed)) = firing.outcome() else {
        panic!("failed, not {:?}", firing.outcome());
    };
    let refused = failed.error.downcast_ref::<NetError>().expect("a NetError");
    assert!(
        matches!(refused, NetError::NetsShareName { place, .. } if place == "Moved"),
        "{refused:?}"
    );
    assert_eq!(
        (net.count(pairs.id()), net.count(moved.id())),
        (1, 0),
        "it stays where it was"
    );
}

#[cfg(feature = "serde")]
mod with_serde {
    use super::*;
    use petritype::{Params, Templates};

    /// Two nets a load rebuilds, named as `twins` says.
    #[derive(Debug, serde::Serialize, serde::Deserialize)]
    struct Saved {
        left: Net,
        right: Net,
        twins: bool,
    }

    impl Nested for Saved {
        fn nets(&self) -> Vec<(&str, &Net)> {
            let right = if self.twins { "left" } else { "right" };
            vec![("left", &self.left), (right, &self.right)]
        }
        fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
            let right = if self.twins { "left" } else { "right" };
            vec![("left", &mut self.left), (right, &mut self.right)]
        }
    }

    /// A load of such a token is refused, the net unchanged.
    #[test]
    fn a_load_of_a_token_whose_nets_share_a_name_is_refused() {
        let mut templates = Templates::new();
        templates.register("Empty", |_: &Params| NetBuilder::new().build());
        let empty = || templates.build("Empty", &Params::new()).unwrap();
        let mut b = NetBuilder::new();
        b.templates(&templates);
        let pairs = b.place_nested::<Saved>("Pairs");
        b.serializable(pairs);
        b.seed(
            pairs,
            [Saved {
                left: empty(),
                right: empty(),
                twins: false,
            }],
        );
        let mut net = b.build().unwrap();
        let mut marking = net.export_marking().unwrap();
        let saved = marking.get("Pairs").unwrap().to_vec();
        let mut twins = saved.clone();
        twins[0]["twins"] = true.into();
        marking.insert("Pairs", twins);
        match net.import_marking(&marking) {
            Err(CommandError::Net(NetError::NetsShareName { place, name, .. })) => {
                assert_eq!((place.as_str(), name.as_str()), ("Pairs", "left"));
            }
            other => panic!("refused, not {other:?}"),
        }
        assert_eq!(net.count(pairs.id()), 1, "unchanged");
        marking.insert("Pairs", saved);
        net.import_marking(&marking).expect("named apart");
    }
}
