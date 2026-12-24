//! A write from outside a firing that is refused for several reasons at once
//! tells them all (`rules/from-outside.md` 2): the first leads, and the
//! others follow as `also`, from what never changes to what soon does: what
//! is given, the net's definition, the place as it stands, what a firing
//! holds. It asks a designer's function what an accepted write asks, each
//! once. So a program is not run again and again to meet one reason after
//! another.
//!
//! No net here checks what it keeps: that check asks the key functions too.

use std::any::Any;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use petritype::control::{Control, Value};
use petritype::{
    Command, CommandError, EncapsulatedRefusal, FiringId, Lent, Nested, Net, NetBuilder, NetError,
    Outcome, PathStep, PlaceId, PlaceRef, PressError, ReadArc, TakeArc, TokenId,
};

type Boxed = Box<dyn Any + Send + Sync>;

/// A reason by its kind, as a refusal's variant names it: `NotAPort` and
/// `Around` for the two an encapsulated net gives, `Enters` and `Leaves`
/// for the two a net with a firing does.
fn kind(reason: &NetError) -> &'static str {
    match reason {
        NetError::TypeMismatch { .. } => "TypeMismatch",
        NetError::KeyRefused { .. } => "KeyRefused",
        NetError::NetsShareName { .. } => "NetsShareName",
        NetError::ReachWithoutMost { .. } => "ReachWithoutMost",
        NetError::EncapsulatedNet {
            why: EncapsulatedRefusal::NotAPort,
            ..
        } => "NotAPort",
        NetError::EncapsulatedNet {
            why: EncapsulatedRefusal::Around { .. },
            ..
        } => "Around",
        NetError::NoSuchToken { .. } => "NoSuchToken",
        NetError::TooFewTokens { .. } => "TooFewTokens",
        NetError::PlaceFull { .. } => "PlaceFull",
        NetError::BelowMinimum { .. } => "BelowMinimum",
        NetError::SubnetHeld { .. } => "SubnetHeld",
        NetError::BeingRead { .. } => "BeingRead",
        NetError::InFlight { .. } => "InFlight",
        other => panic!("no reason of a write: {other}"),
    }
}

fn kinds(refused: &NetError) -> Vec<&'static str> {
    refused.reasons().map(kind).collect()
}

/// The refusal of an erased command.
fn apply(net: &mut Net, command: Command) -> NetError {
    match net.apply(command) {
        Err(CommandError::Net(refused)) => refused,
        other => panic!("not refused by the net: {other:?}"),
    }
}

/// Reserves a firing of `transition`.
fn reserve(net: &mut Net, transition: &str) -> FiringId {
    let transition = net.transition_named(transition).expect("declared");
    let firing = net.fire(transition).expect("enabled").expect("named");
    assert!(firing.is_reserved());
    firing.id()
}

/// What a key function was asked, in order; a negative jar has no label.
#[derive(Clone, Default)]
struct Label(Arc<Mutex<Vec<i64>>>);

impl Label {
    fn read(&self, jar: i64) -> f64 {
        self.0.lock().unwrap().push(jar);
        assert!(jar != -7, "no label for {jar}");
        if jar < 0 { f64::NAN } else { jar as f64 }
    }

    fn asked(&self) -> Vec<i64> {
        std::mem::take(&mut self.0.lock().unwrap())
    }
}

/// `Shelf` is no port, keeps 1, holds 3 at most, has a key and starts with
/// 7 and 8. `Weigh` reads its oldest jar, waiting for its launch.
fn shop_with(label: &Label, exposed: bool) -> Net {
    let mut b = NetBuilder::new();
    if exposed {
        b.exposed();
    }
    let shelf = b.place::<i64>("Shelf");
    b.capacity(shelf, 3);
    b.minimum(shelf, 1);
    b.seed(shelf, [7, 8]);
    let read = label.clone();
    b.key(shelf, "label", move |jar: &i64| read.read(*jar));
    let door = b.place::<i64>("Door");
    b.port(door);
    let turns = b.place::<i64>("Turns");
    b.seed(turns, [1, 2, 3]);
    b.transition(
        "Weigh",
        (
            ReadArc::new(shelf).named("jar"),
            TakeArc::new(turns).named("turn"),
        ),
        (),
        |_: &i64, _: Lent<i64>| (),
    )
    .waits_for_launch()
    .auto_concurrency(3);
    // A command of the net's own is from inside it.
    b.control(Control::button("stock", "Stock", |_, net| {
        let shelf = net.place_named("Shelf").expect("declared");
        let tokens: Vec<Boxed> = vec![Box::new("x"), Box::new(1_i64)];
        Ok(Some(Command::Extend {
            place: shelf,
            tokens,
            net: None,
        }))
    }));
    b.control(Control::button("sell", "Sell", |_, net| {
        let shelf = net.place_named("Shelf").expect("declared");
        let (oldest, _) = net.tokens(shelf).next().expect("a jar");
        Ok(Some(Command::Remove {
            place: shelf,
            token: oldest,
            net: None,
        }))
    }));
    let mut net = b.build().expect("a shop");
    net.check_kept_answers(false);
    label.asked();
    net
}

fn shop(exposed: bool) -> Net {
    shop_with(&Label::default(), exposed)
}

fn shelf(net: &Net) -> PlaceRef<i64> {
    net.place_ref("Shelf").expect("the shelf")
}

fn on_the_shelf(net: &Net) -> Vec<TokenId> {
    let shelf = net.place_named("Shelf").expect("the shelf");
    net.tokens(shelf).map(|(token, _)| token).collect()
}

/// A net whose tokens carry shops. `Visit` reads the oldest, waiting for its
/// launch.
fn street(shops: impl IntoIterator<Item = Net>, exposed: bool) -> Net {
    let mut b = NetBuilder::new();
    if exposed {
        b.exposed();
    }
    let place = b.place_nested::<Net>("Shops");
    b.stepping(place, petritype::Stepping::Passive);
    b.seed(place, shops);
    let days = b.place::<i64>("Days");
    b.seed(days, [1, 2]);
    b.transition(
        "Visit",
        (
            ReadArc::new(place).named("shop"),
            TakeArc::new(days).named("day"),
        ),
        (),
        |_: &Net, _: Lent<i64>| (),
    )
    .waits_for_launch()
    .auto_concurrency(2);
    let mut net = b.build().expect("a street");
    net.check_kept_answers(false);
    net
}

/// `f` with the first shop of `street`, lent.
fn in_the_shop<R>(street: &mut Net, f: impl FnOnce(&mut Net) -> R) -> R {
    let shops = street.place_named("Shops").expect("declared");
    let (token, _) = street.tokens(shops).next().expect("a shop");
    street
        .nested_scope(shops, token, |nets| f(nets[0].1))
        .expect("no firing holds it")
}

fn boxed(jars: &[&'static str], more: &[i64]) -> Vec<Boxed> {
    jars.iter()
        .map(|jar| Box::new(*jar) as Boxed)
        .chain(more.iter().map(|jar| Box::new(*jar) as Boxed))
        .collect()
}

// --- the order, by each write ----------------------------------------------

type Write = fn(&mut Net, &[TokenId]) -> NetError;

/// Each write at the shelf of a shop inside an encapsulated street, its
/// oldest jar being weighed, and the reasons it is refused for. A firing
/// that holds the shop itself lends it to no scope, so its reason, which
/// Python tells before the token being read, the runner tells.
#[test]
fn every_reason_is_told_in_its_order_and_nothing_changes() {
    let writes: [(&str, Write, &[&str]); 13] = [
        (
            "an Extend",
            |net, _| {
                let place = shelf(net).id();
                let tokens = boxed(&["x"], &[-1, 1]);
                apply(
                    net,
                    Command::Extend {
                        place,
                        tokens,
                        net: None,
                    },
                )
            },
            &[
                "TypeMismatch",
                "KeyRefused",
                "NotAPort",
                "Around",
                "PlaceFull",
            ],
        ),
        (
            "a put",
            |net, _| net.try_put(shelf(net), -1).unwrap_err(),
            &["KeyRefused", "NotAPort", "Around"],
        ),
        (
            "an extend",
            |net, _| net.try_extend(shelf(net), [-1, 1]).unwrap_err(),
            &["KeyRefused", "NotAPort", "Around", "PlaceFull"],
        ),
        (
            "a SetTokens of too many",
            |net, _| {
                let place = shelf(net).id();
                let tokens = boxed(&["x"], &[-1, 1, 2]);
                apply(
                    net,
                    Command::SetTokens {
                        place,
                        tokens,
                        net: None,
                    },
                )
            },
            &[
                "TypeMismatch",
                "KeyRefused",
                "NotAPort",
                "Around",
                "PlaceFull",
                "BeingRead",
            ],
        ),
        (
            "a set of too few",
            |net, _| net.try_set_tokens(shelf(net), []).unwrap_err(),
            &["NotAPort", "Around", "BelowMinimum", "BeingRead"],
        ),
        (
            "a take",
            |net, _| net.try_take(shelf(net), 2).unwrap_err(),
            &["NotAPort", "Around", "BelowMinimum", "BeingRead"],
        ),
        (
            "a take of more than it holds",
            |net, _| net.try_take(shelf(net), 5).unwrap_err(),
            &["NotAPort", "Around", "TooFewTokens", "BeingRead"],
        ),
        (
            "a removal",
            |net, ids| net.remove(shelf(net).id(), ids[0]).unwrap_err(),
            &["NotAPort", "Around", "BeingRead"],
        ),
        (
            "a Remove",
            |net, ids| {
                let command = Command::remove(shelf(net), ids[0]);
                apply(net, command)
            },
            &["NotAPort", "Around", "BeingRead"],
        ),
        (
            "a removal of no token",
            |net, _| net.remove(shelf(net).id(), missing()).unwrap_err(),
            &["NotAPort", "Around", "NoSuchToken"],
        ),
        (
            "a replacement",
            |net, ids| net.replace(shelf(net), ids[0], -1).unwrap_err(),
            &["KeyRefused", "NotAPort", "Around", "BeingRead"],
        ),
        (
            "a Replace",
            |net, ids| {
                let place = shelf(net).id();
                let value: Boxed = Box::new("x");
                apply(
                    net,
                    Command::Replace {
                        place,
                        token: ids[0],
                        value,
                        net: None,
                    },
                )
            },
            &["TypeMismatch", "NotAPort", "Around", "BeingRead"],
        ),
        (
            "a Replace of no token",
            |net, _| {
                let place = shelf(net).id();
                let value: Boxed = Box::new("x");
                apply(
                    net,
                    Command::Replace {
                        place,
                        token: missing(),
                        value,
                        net: None,
                    },
                )
            },
            &["TypeMismatch", "NotAPort", "Around", "NoSuchToken"],
        ),
    ];
    for (name, write, expected) in writes {
        let mut the_street = street([shop(false)], false);
        in_the_shop(&mut the_street, |net| {
            reserve(net, "Weigh");
            let ids = on_the_shelf(net);
            net.record_events(true);
            let stamp = net.state_counter();
            let refused = write(net, &ids);
            assert_eq!(kinds(&refused), expected, "{name}: {refused}");
            assert!(
                refused
                    .reasons()
                    .skip(1)
                    .all(|each| each.reasons().count() == 1),
                "{name}: each of the others by itself"
            );
            assert_eq!(
                (on_the_shelf(net), net.state_counter()),
                (ids, stamp),
                "{name}"
            );
            assert_eq!(net.drain_events().count(), 0, "{name}");
            let said = refused.to_string();
            assert!(
                !said.contains(".; also"),
                "each but the last less its full stop: {said}"
            );
            assert_eq!(
                said.matches("; also, ").count(),
                expected.len() - 1,
                "{said}"
            );
            assert_eq!(
                said.matches("cannot ").count(),
                usize::from(expected[0] == "NotAPort"),
                "one act: {said}"
            );
        });
    }
}

/// A token no net here has.
fn missing() -> TokenId {
    static SPARE: std::sync::OnceLock<TokenId> = std::sync::OnceLock::new();
    *SPARE.get_or_init(|| {
        let mut b = NetBuilder::new();
        let spare = b.place::<u8>("Spare");
        b.port(spare);
        let mut net = b.build().expect("a net");
        *net.extend(spare, [0; 99]).last().expect("99 tokens")
    })
}

#[test]
fn the_words() {
    let mut b = NetBuilder::new();
    b.exposed();
    let shelf = b.place::<i64>("Shelf");
    b.minimum(shelf, 1);
    b.seed(shelf, [7]);
    b.transition(
        "Read",
        (ReadArc::new(shelf).named("jar"),),
        (),
        |_: &i64| (),
    )
    .waits_for_launch();
    let mut net = b.build().expect("a shelf");
    reserve(&mut net, "Read");
    let (jar, _) = net.tokens(shelf.id()).next().expect("a jar");
    let refused = net.remove(shelf.id(), jar).unwrap_err();
    assert_eq!(
        refused.to_string(),
        format!(
            "place \"Shelf\" ({:?}) keeps 1, and it would be left with 0 of the 1 present; also, \
             firing 1 of transition \"Read\" reads token {jar:?}, until it lands",
            shelf.id()
        )
    );
    assert_eq!(
        refused.message_naming(None, None),
        format!(
            "place \"Shelf\" keeps 1, and it would be left with 0 of the 1 present; also, firing \
             1 of transition \"Read\" reads token {jar}, until it lands"
        ),
        "without the library's ids"
    );
    let NetError::BelowMinimum { also, .. } = &refused else {
        panic!("{refused:?}");
    };
    let [
        reader @ NetError::BeingRead {
            place,
            token,
            firing: Some(firing),
            ..
        },
    ] = &also[..]
    else {
        panic!("{also:?}");
    };
    assert_eq!((*place, *token, firing.get()), (shelf.id(), jar, 1));
    assert!(
        reader
            .to_string()
            .starts_with("cannot remove a token from place \"Shelf\""),
        "whole by itself: {reader}"
    );
}

/// Each encapsulated net around is a reason of its own, the nearest first,
/// and a caller names the net written to and the nearest around.
#[test]
fn each_encapsulated_net_around_is_told_the_nearest_first() {
    let mut b = NetBuilder::new();
    b.subnet_place("High", street([shop(true)], false));
    let mut town = b.build().expect("a town");
    let high = town.place_named("High").expect("declared");
    let street_id = town.subnet(high).expect("a street").id();
    let town_id = town.id();
    let refused = town
        .subnet_scope(high, |street| {
            in_the_shop(street, |shop| shop.try_put(shelf(shop), 1).unwrap_err())
        })
        .expect("nothing holds it");
    let around: Vec<String> = refused
        .reasons()
        .map(|each| match each {
            NetError::EncapsulatedNet {
                why: EncapsulatedRefusal::Around { net },
                ..
            } => net.clone(),
            other => panic!("{other}"),
        })
        .collect();
    assert_eq!(around, [format!("{street_id:?}"), format!("{town_id:?}")]);
    let said = refused.message_naming(Some(("the shop", "it")), Some(("the street", "that")));
    assert!(
        said.contains("of the shop: the net is inside the street, which is encapsulated"),
        "{said}"
    );
    assert!(
        said.ends_with(&format!(
            "; also, the shop is inside net \"{town_id:?}\", which is encapsulated, so from \
             outside \"{town_id:?}\" nothing inside it is written. Put the token at a port of \
             \"{town_id:?}\" and let one of its transitions carry it in, or declare \
             \"{town_id:?}\" exposed."
        )),
        "{said}"
    );
}

#[test]
fn one_reason_is_told_as_it_is() {
    let mut net = shop(true);
    let refused = net.try_extend(shelf(&net), [1, 2]).unwrap_err();
    assert_eq!(kinds(&refused), ["PlaceFull"]);
    assert!(!refused.to_string().contains("; also, "));
}

// --- what a reason leaves out ----------------------------------------------

#[test]
fn what_does_not_exist_is_told_alone() {
    let mut net = shop(false);
    reserve(&mut net, "Weigh");
    let mut larger = NetBuilder::new();
    let nine = (0..9).map(|n| larger.place::<i64>(&format!("P{n}")));
    let place: PlaceId = nine.last().expect("nine").id();
    let tokens = boxed(&["x"], &[]);
    for refused in [
        net.remove(place, missing()).unwrap_err(),
        apply(
            &mut net,
            Command::Extend {
                place,
                tokens,
                net: None,
            },
        ),
        apply(
            &mut net,
            Command::SetTokens {
                place,
                tokens: Vec::new(),
                net: None,
            },
        ),
    ] {
        assert!(matches!(refused, NetError::NoSuchPlace { .. }), "{refused}");
        assert_eq!(refused.reasons().count(), 1);
    }
    let refused = net.set_param("colour", 1).unwrap_err();
    assert!(matches!(refused, NetError::NoSuchParam { .. }), "{refused}");
}

#[test]
fn a_take_of_more_than_the_place_holds_tells_the_reader_of_a_token_there_and_no_minimum() {
    let mut net = shop(true);
    reserve(&mut net, "Weigh");
    let refused = net.try_take(shelf(&net), 5).unwrap_err();
    assert_eq!(kinds(&refused), ["TooFewTokens", "BeingRead"]);
    let NetError::TooFewTokens {
        holds: 2,
        count: 5,
        also,
        ..
    } = &refused
    else {
        panic!("{refused:?}");
    };
    assert!(
        matches!(also[..], [NetError::BeingRead { token, .. }] if token == on_the_shelf(&net)[0])
    );
}

/// A control writes from inside its net, so no reason of the net's
/// definition is told, and the rest are.
#[test]
fn a_control_s_command_is_from_inside_the_net_and_tells_the_rest() {
    let mut the_street = street([shop(false)], false);
    in_the_shop(&mut the_street, |net| {
        net.apply(Command::switch_off(
            net.transition_named("Weigh").expect("declared"),
        ))
        .expect("a switch");
        net.apply(Command::switch_on(
            net.transition_named("Weigh").expect("declared"),
        ))
        .expect("a switch");
        reserve(net, "Weigh");
        let pressed = |net: &mut Net, control: &str| match net.press(control, Value::None) {
            Err(PressError::Write(refused)) => refused,
            other => panic!("{other:?}"),
        };
        assert_eq!(kinds(&pressed(net, "stock")), ["TypeMismatch", "PlaceFull"]);
        assert_eq!(kinds(&pressed(net, "sell")), ["BeingRead"]);
    });
}

// --- a designer's function is asked once -----------------------------------

type Asking = fn(&mut Net, Vec<i64>) -> Result<(), NetError>;

const ASKING: [(&str, Asking); 5] = [
    ("extend", |net, given| {
        net.try_extend(shelf(net), given).map(drop)
    }),
    ("set_tokens", |net, given| {
        net.try_set_tokens(shelf(net), given)
    }),
    ("Extend", |net, given| {
        let command = Command::extend(shelf(net), given);
        net.apply(command).map(drop).map_err(of_the_net)
    }),
    ("SetTokens", |net, given| {
        let command = Command::set_tokens(shelf(net), given);
        net.apply(command).map(drop).map_err(of_the_net)
    }),
    ("put, one by one", |net, given| {
        given
            .into_iter()
            .map(|jar| net.try_put(shelf(net), jar).map(drop))
            .fold(Ok(()), Result::and)
    }),
];

fn of_the_net(refused: CommandError) -> NetError {
    match refused {
        CommandError::Net(refused) => refused,
        #[allow(unreachable_patterns)]
        other => panic!("{other}"),
    }
}

#[test]
fn a_key_function_is_asked_once_of_each_token_whether_the_write_lands_or_not() {
    for (name, write) in ASKING {
        for (weighed, exposed, given, lands) in [
            (false, true, vec![1], true),
            (true, false, vec![1], false),
            (true, true, vec![1, 2, 3, 4], false),
            (true, false, vec![1, 2, 3, 4], false),
        ] {
            let label = Label::default();
            let mut net = shop_with(&label, exposed);
            if weighed {
                reserve(&mut net, "Weigh");
            }
            label.asked();
            assert_eq!(write(&mut net, given.clone()).is_ok(), lands, "{name}");
            assert_eq!(label.asked(), given, "{name}, exposed: {exposed}");
        }
    }
}

/// Of a panic too, which keeps no other token from being asked; and a token
/// of another type is asked nothing.
#[test]
fn a_key_that_fails_keeps_no_other_token_from_being_asked() {
    for set in [false, true] {
        let label = Label::default();
        let mut net = shop_with(&label, true);
        let place = shelf(&net).id();
        let tokens: Vec<Boxed> = vec![
            Box::new(-1_i64),
            Box::new("x"),
            Box::new(5_i64),
            Box::new(-7_i64),
        ];
        let refused = apply(
            &mut net,
            match set {
                true => Command::SetTokens {
                    place,
                    tokens,
                    net: None,
                },
                false => Command::Extend {
                    place,
                    tokens,
                    net: None,
                },
            },
        );
        assert_eq!(
            kinds(&refused),
            ["TypeMismatch", "KeyRefused", "KeyRefused", "PlaceFull"]
        );
        assert_eq!(label.asked(), [-1, 5, -7]);
        let said = refused.to_string();
        assert!(said.contains("whose key \"label\" is NaN"), "{said}");
        assert!(
            said.contains("its key function panicked: no label for -7"),
            "{said}"
        );
    }
}

#[test]
fn each_key_of_a_token_is_asked_though_another_fails() {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let mut b = NetBuilder::new();
    b.exposed();
    let shelf = b.place::<i64>("Shelf");
    for name in ["a", "b", "c"] {
        let asked = Arc::clone(&asked);
        b.key(shelf, name, move |_: &i64| -> f64 {
            asked.lock().unwrap().push(name);
            match name {
                "a" => panic!("no a"),
                "b" => f64::INFINITY,
                _ => 1.0,
            }
        });
    }
    let mut net = b.build().expect("a shelf");
    net.check_kept_answers(false);
    let refused = net.try_put(shelf, 1).unwrap_err();
    let keys: Vec<&str> = refused
        .reasons()
        .map(|each| match each {
            NetError::KeyRefused { refused, .. } => {
                assert!(refused.also.is_empty(), "a reason of its own");
                refused.key
            }
            other => panic!("{other}"),
        })
        .collect();
    assert_eq!(keys, ["a", "b"]);
    assert_eq!(*asked.lock().unwrap(), ["a", "b", "c"]);
}

/// A token that counts how often it is asked for the nets it carries, two of
/// one name where it is a twin.
#[derive(Debug)]
struct Crate {
    nets: Vec<(&'static str, Net)>,
    asked: Arc<AtomicUsize>,
}

impl Nested for Crate {
    fn nets(&self) -> Vec<(&str, &Net)> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        self.nets.iter().map(|(name, net)| (*name, net)).collect()
    }

    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        self.nets
            .iter_mut()
            .map(|(name, net)| (*name, net))
            .collect()
    }
}

#[test]
fn a_refused_write_asks_a_token_for_its_nets_no_more_than_an_accepted_one() {
    let yard = || {
        let mut b = NetBuilder::new();
        b.exposed();
        let crates = b.place_nested::<Crate>("Crates");
        b.capacity(crates, 1);
        b.key(crates, "k", |_: &Crate| 1_i64);
        let mut net = b.build().expect("a yard");
        net.check_kept_answers(false);
        (net, crates)
    };
    // The crate, and a street in it whose shop has a crate of its own, so
    // that what is asked of a token deeper in is counted too.
    let holding = |busy: bool, names: &[&'static str]| {
        let (mut inner, crates) = yard();
        let asked = Arc::new(AtomicUsize::new(0));
        inner.put(
            crates,
            Crate {
                nets: vec![("shop", shop(true))],
                asked: Arc::clone(&asked),
            },
        );
        if busy {
            let (token, _) = inner.tokens(crates.id()).next().expect("a crate");
            inner
                .nested_scope(crates.id(), token, |nets| {
                    reserve(nets[0].1, "Weigh");
                    reserve(nets[0].1, "Weigh");
                })
                .expect("nothing holds it");
        }
        let mut nets = vec![(names[0], inner)];
        nets.extend(names[1..].iter().map(|name| (*name, shop(true))));
        let outer = Arc::new(AtomicUsize::new(0));
        asked.store(0, Ordering::SeqCst);
        (
            Crate {
                nets,
                asked: Arc::clone(&outer),
            },
            outer,
            asked,
        )
    };
    let counts = |outer: &AtomicUsize, inner: &AtomicUsize| {
        (
            outer.swap(0, Ordering::SeqCst),
            inner.swap(0, Ordering::SeqCst),
        )
    };

    let (lands, outer, inner) = holding(false, &["yard"]);
    let (mut net, crates) = yard();
    net.try_put(crates, lands).expect("it lands");
    let accepted = counts(&outer, &inner);
    assert!(accepted.0 > 0 && accepted.1 > 0, "{accepted:?}");

    let no_more = |refused: (usize, usize), what: &str| {
        assert!(refused.0 > 0, "{what}: {refused:?}");
        assert!(
            refused.0 <= accepted.0 && refused.1 <= accepted.1,
            "{what}: {refused:?}, accepted {accepted:?}"
        );
    };
    // The place is full.
    let (full, outer, inner) = holding(false, &["yard"]);
    assert_eq!(
        kinds(&net.try_put(crates, full).unwrap_err()),
        ["PlaceFull"]
    );
    no_more(counts(&outer, &inner), "full");
    // Two firings deep inside, and two nets of one name, at a full place.
    let (busy, outer, inner) = holding(true, &["yard", "yard"]);
    assert_eq!(
        kinds(&net.try_put(crates, busy).unwrap_err()),
        ["NetsShareName", "PlaceFull", "InFlight", "InFlight"]
    );
    no_more(counts(&outer, &inner), "busy");
}

// --- the same reason several times ------------------------------------------

#[test]
fn each_token_of_another_type_is_told_and_the_words_name_three() {
    let mut net = shop(true);
    let place = shelf(&net).id();
    let tokens = boxed(&["a", "b", "c", "d", "e"], &[]);
    let refused = apply(
        &mut net,
        Command::Extend {
            place,
            tokens,
            net: None,
        },
    );
    assert_eq!(
        kinds(&refused),
        [
            "TypeMismatch",
            "TypeMismatch",
            "TypeMismatch",
            "TypeMismatch",
            "TypeMismatch",
            "PlaceFull"
        ]
    );
    let said = refused.to_string();
    let one = format!("place \"Shelf\" ({place:?}) holds i64, not <erased>");
    assert!(
        said.starts_with(&format!(
            "{one}; also, {one}; also, {one}, and 2 more; also, place \"Shelf\" ({place:?}) has a \
             capacity of 3"
        )),
        "{said}"
    );
}

#[test]
fn each_firing_that_reads_a_token_is_told_the_tokens_as_they_stand() {
    let mut net = shop(true);
    for _ in 0..3 {
        reserve(&mut net, "Weigh");
    }
    let first = on_the_shelf(&net)[0];
    let refused = net.try_set_tokens(shelf(&net), [1]).unwrap_err();
    let readers: Vec<(TokenId, u64)> = refused
        .reasons()
        .map(|each| match each {
            NetError::BeingRead {
                token,
                firing: Some(firing),
                ..
            } => (*token, firing.get()),
            other => panic!("{other}"),
        })
        .collect();
    assert_eq!(readers, [(first, 1), (first, 2), (first, 3)]);
    assert!(refused.to_string().ends_with(&format!(
        "; also, firing 2 of transition \"Weigh\" reads token {first:?}, until it lands; also, \
         firing 3 of transition \"Weigh\" reads token {first:?}, until it lands"
    )));
}

// --- the nets a token carries -----------------------------------------------

fn busy_shop() -> Net {
    let mut net = shop(false);
    reserve(&mut net, "Weigh");
    reserve(&mut net, "Weigh");
    net
}

#[test]
fn a_token_whose_net_has_firings_tells_each_entering_and_leaving() {
    let writes: [fn(&mut Net, TokenId, Net) -> NetError; 3] = [
        |street, token, new| {
            let shops = street.place_ref("Shops").expect("declared");
            street.replace(shops, token, new).unwrap_err()
        },
        |street, token, new| {
            let shops = street.place_ref::<Net>("Shops").expect("declared");
            apply(street, Command::replace(shops, token, new))
        },
        |street, _, new| {
            let shops = street.place_ref("Shops").expect("declared");
            street.try_set_tokens(shops, [new]).unwrap_err()
        },
    ];
    for write in writes {
        let mut the_street = street([shop(false)], true);
        let shops = the_street.place_named("Shops").expect("declared");
        let (token, _) = the_street.tokens(shops).next().expect("a shop");
        let old = in_the_shop(&mut the_street, |shop| {
            reserve(shop, "Weigh");
            reserve(shop, "Weigh");
            shop.id()
        });
        reserve(&mut the_street, "Visit");
        let new = busy_shop();
        let coming = new.id();
        let refused = write(&mut the_street, token, new);
        assert_eq!(
            kinds(&refused),
            ["BeingRead", "InFlight", "InFlight", "InFlight", "InFlight"]
        );
        let ways: Vec<(u64, bool)> = refused
            .reasons()
            .skip(1)
            .map(|each| match each {
                NetError::InFlight {
                    firing,
                    path,
                    reserved: true,
                    between_tries: false,
                    ..
                } => {
                    let leaves =
                        matches!(path[..], [PathStep::Token { token: at, .. }] if at == token);
                    (firing.get(), leaves)
                }
                other => panic!("{other}"),
            })
            .collect();
        assert_eq!(
            ways,
            [(1, false), (2, false), (1, true), (2, true)],
            "what enters, then what leaves, each firing by its id"
        );
        let said = refused.message_naming(None, None);
        assert!(
            said.ends_with(&format!(
                "; also, a token given carries net \"{coming:?}\", and firing 1 of its transition \
                 \"Weigh\" is reserved; also, a token given carries net \"{coming:?}\", and firing \
                 2 of its transition \"Weigh\" is reserved; also, token {token} carries net \
                 \"{old:?}\", and firing 1 of its transition \"Weigh\" is reserved; also, token \
                 {token} carries net \"{old:?}\", and firing 2 of its transition \"Weigh\" is \
                 reserved"
            )),
            "{said}"
        );
    }
}

/// Four that enter and four that leave are two reasons, each told three
/// times and counted.
#[test]
fn what_enters_and_what_leaves_are_counted_apart() {
    let four = || {
        let mut net = shop(true);
        let turns = net.place_ref::<i64>("Turns").expect("declared");
        net.put(turns, 4);
        for _ in 0..3 {
            reserve(&mut net, "Weigh");
        }
        net
    };
    let mut the_street = street([shop(true), shop(true)], true);
    let shops = the_street.place_ref::<Net>("Shops").expect("declared");
    let tokens: Vec<TokenId> = the_street
        .tokens(shops.id())
        .map(|(token, _)| token)
        .collect();
    for &token in &tokens {
        the_street
            .nested_scope(shops.id(), token, |nets| {
                reserve(nets[0].1, "Weigh");
                reserve(nets[0].1, "Weigh");
            })
            .expect("nothing holds it");
    }
    let refused = the_street
        .try_set_tokens(shops, [four(), four()])
        .unwrap_err();
    assert_eq!(refused.reasons().count(), 10);
    let said = refused.to_string();
    assert!(
        said.contains(" is reserved, and 3 more; also, token "),
        "{said}"
    );
    assert!(said.ends_with(" is reserved, and 1 more"), "{said}");
}

/// A firing in a net deeper in is told with the net it is in.
#[test]
fn a_firing_in_a_net_inside_the_one_a_token_carries_names_both() {
    let mut inner = street([shop(true)], true);
    in_the_shop(&mut inner, |shop| reserve(shop, "Weigh"));
    let ids = (inner.id(), in_the_shop(&mut inner, |shop| shop.id()));
    let mut outer = street([], true);
    let place = outer.place_ref::<Net>("Shops").expect("declared");
    let refused = apply(
        &mut outer,
        Command::Extend {
            place: place.id(),
            tokens: vec![Box::new(1_i64), Box::new(inner)],
            net: None,
        },
    );
    assert_eq!(kinds(&refused), ["TypeMismatch", "InFlight"]);
    assert!(
        refused.to_string().ends_with(&format!(
            "; also, a token given carries net \"{:?}\", and firing 1 of transition \"Weigh\" of \
             net \"{:?}\", inside it, is reserved",
            ids.0, ids.1
        )),
        "{refused}"
    );
}

/// A token of another type is a sealed box: what nets it carries, and
/// whether one has a firing, cannot be read, where Python can and tells.
#[test]
fn a_token_of_another_type_tells_nothing_of_the_nets_it_carries() {
    let mut net = street([], true);
    let place = net.place_named("Shops").expect("declared");
    let wrong = Crate {
        nets: vec![("shop", busy_shop())],
        asked: Arc::default(),
    };
    let tokens: Vec<Boxed> = vec![Box::new(wrong)];
    let refused = apply(
        &mut net,
        Command::Extend {
            place,
            tokens,
            net: None,
        },
    );
    assert_eq!(kinds(&refused), ["TypeMismatch"]);
}

/// Each net of each token, by each arc that reaches it with no most.
#[test]
fn a_net_whose_reach_has_no_most_at_a_full_place() {
    let garage = || {
        let mut b = NetBuilder::new();
        for (name, capacity) in [("Bay", 2), ("Pit", 1)] {
            let place = b.place::<i64>(name);
            b.port(place);
            b.capacity(place, capacity);
        }
        b.build().expect("a garage")
    };
    let mut b = NetBuilder::new();
    b.exposed();
    let garages = b.place_nested::<Net>("Garages");
    b.capacity(garages, 1);
    for (name, reached) in [("Park", &["Bay", "Pit"][..]), ("Clean", &["Pit"])] {
        b.transition(
            name,
            (TakeArc::new(garages)
                .reaching(reached.iter().copied())
                .named("garage"),),
            (garages.named("back").passing_on("garage"),),
            |garage: Lent<Net>| (garage.pass_on(),),
        );
    }
    let mut net = b.build().expect("a car park");
    let place = garages.id();
    let tokens: Vec<Boxed> = vec![Box::new(5_i64), Box::new(garage()), Box::new(garage())];
    let refused = apply(
        &mut net,
        Command::Extend {
            place,
            tokens,
            net: None,
        },
    );
    let told: Vec<String> = refused
        .reasons()
        .map(|each| match each {
            NetError::ReachWithoutMost {
                transition,
                reached,
                ..
            } => {
                format!("{transition} {reached}")
            }
            other => kind(other).to_owned(),
        })
        .collect();
    assert_eq!(
        told,
        [
            "TypeMismatch",
            "Park Bay",
            "Park Pit",
            "Clean Pit",
            "Park Bay",
            "Park Pit",
            "Clean Pit",
            "PlaceFull"
        ]
    );
}

// --- subnets ----------------------------------------------------------------

#[test]
fn a_subnet_held_still_by_two_firings() {
    let mut b = NetBuilder::new();
    b.exposed();
    let door = b.place::<i64>("Door");
    b.port(door);
    b.capacity(door, 3);
    b.seed(door, [1, 2, 3]);
    let room = b.build().expect("a room");
    let mut b = NetBuilder::new();
    b.exposed();
    let place = b.subnet_place("Room", room);
    let port = b.port_of::<i64>(place, "Door");
    b.transition(
        "Enter",
        (TakeArc::new(port).named("who"),),
        (),
        |_: Lent<i64>| (),
    )
    .waits_for_launch()
    .auto_concurrency(2);
    let mut net = b.build().expect("a house");
    reserve(&mut net, "Enter");
    reserve(&mut net, "Enter");
    let tokens = boxed(&["x"], &[9]);
    let refused = apply(
        &mut net,
        Command::Extend {
            place: port.id(),
            tokens,
            net: None,
        },
    );
    assert_eq!(
        kinds(&refused),
        ["TypeMismatch", "PlaceFull", "SubnetHeld", "SubnetHeld"]
    );
    let firings: Vec<u64> = refused
        .reasons()
        .filter_map(|each| match each {
            NetError::SubnetHeld { firing, .. } => Some(firing.get()),
            _ => None,
        })
        .collect();
    assert_eq!(firings, [1, 2], "told apart by their firings");
    assert!(
        refused.message_naming(None, None).ends_with(
            "; also, the subnet of place \"Room\" is held still while firing 1 of transition \
             \"Enter\", which has an arc on one of its ports, is reserved; also, the subnet of \
             place \"Room\" is held still while firing 2 of transition \"Enter\", which has an \
             arc on one of its ports, is reserved"
        ),
        "{refused}"
    );
}

// --- a transition function's write into a net it built ----------------------

/// Such a write is from outside the net, told so with every reason, and is
/// the function's own to handle.
#[test]
fn a_function_s_write_into_a_net_it_built_tells_every_reason() {
    let met = Arc::new(Mutex::new(Vec::new()));
    let mut b = NetBuilder::new();
    let shops = b.place_nested::<Net>("Shops");
    b.seed(shops, [shop(false)]);
    let seen = Arc::clone(&met);
    let visit = b
        .transition(
            "Visit",
            (TakeArc::new(shops).named("shop"),),
            (),
            move |_: Lent<Net>| {
                let mut own = shop(false);
                let refused = own.try_extend(shelf(&own), [-1, 1]).unwrap_err();
                seen.lock().unwrap().push(kinds(&refused).join(", "));
            },
        )
        .inline()
        .id();
    let mut net = b.build().expect("a street");
    let firing = net.fire(visit).expect("enabled").expect("named");
    assert!(
        matches!(firing.outcome(), Some(Outcome::Landed { .. })),
        "{firing:?}"
    );
    assert_eq!(*met.lock().unwrap(), ["KeyRefused, NotAPort, PlaceFull"]);
}
