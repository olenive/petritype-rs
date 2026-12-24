//! One write asks each key of a token it brings in once, whatever becomes
//! of the write (a designer's function is called once for one question):
//! the program's own calls and their erased commands, a control's press, a
//! write at a port, by a scope, a firing's outputs, what its transition
//! function puts into a net it reaches, a seed, and a marking loaded,
//! restored or duplicated.
//!
//! Each key function records its key's name and the token it is handed,
//! `size 3`. A token of 13 has a weight its place refuses, and the weight of
//! one of 14 panics. The nets check nothing they keep: that check asks the
//! key functions too.

mod support;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use petritype::control::{Control, Value};
use petritype::{
    Command, CommandError, Launch, Lent, Nested, Net, NetBuilder, NetError, Outcome, PlaceId,
    PlaceRef, PressError, Reach, ReadArc, TakeArc, TokenId, TransitionId,
};

/// What the key functions were asked, in order.
#[derive(Clone, Default)]
struct Asked(Arc<Mutex<Vec<String>>>);

impl Asked {
    fn note(&self, key: &str, token: i64) {
        self.0.lock().unwrap().push(format!("{key} {token}"));
    }

    /// What was asked since the last take, taken.
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut self.0.lock().unwrap())
    }

    /// The keys of a place of `b`: `size`, and a `weight` that 13 and 14
    /// have no lawful one of.
    fn keyed(&self, b: &mut NetBuilder, place: PlaceRef<i64>) {
        let asked = self.clone();
        b.key(place, "size", move |token: &i64| {
            asked.note("size", *token);
            *token
        });
        let asked = self.clone();
        b.key(place, "weight", move |token: &i64| {
            asked.note("weight", *token);
            match token {
                13 => f64::NAN,
                14 => panic!("no scales"),
                _ => 0.5,
            }
        });
    }
}

/// Both keys of each token, asked once each, token by token.
fn once(tokens: &[i64]) -> Vec<String> {
    tokens
        .iter()
        .flat_map(|token| [format!("size {token}"), format!("weight {token}")])
        .collect()
}

/// A `Shelf` of at most 4, which holds 1 and 2, read by `Look`; a `Store`,
/// which is no port and has the same keys; and a control for each command
/// that writes a token.
struct Shop {
    net: Net,
    asked: Asked,
    shelf: PlaceRef<i64>,
    store: PlaceRef<i64>,
    look: TransitionId,
}

fn shop() -> Shop {
    let asked = Asked::default();
    let mut b = NetBuilder::new();
    let shelf = b.place::<i64>("Shelf");
    let store = b.place::<i64>("Store");
    let seen = b.place::<i64>("Seen");
    b.port(shelf);
    b.capacity(shelf, 4);
    asked.keyed(&mut b, shelf);
    asked.keyed(&mut b, store);
    b.seed(shelf, [1, 2]);
    let look = b
        .transition(
            "Look",
            (ReadArc::new(shelf).named("read"),),
            (seen.named("seen"),),
            |read: &i64| (*read,),
        )
        .waits_for_launch()
        .id();
    let token = |value: &Value| match value {
        Value::Number(number) => *number as i64,
        _ => unreachable!("a number"),
    };
    let slider = |name: &'static str, command: fn(i64, &Net) -> Command| {
        Control::slider(name, name, 0.0, 20.0, 1.0, 0.0, move |value, net| {
            Ok(Some(command(token(&value), net)))
        })
        .expect("a slider")
    };
    b.control(slider("add", |token, net| {
        Command::extend(at(net, "Shelf"), [token])
    }));
    b.control(slider("stow", |token, net| {
        Command::extend(at(net, "Store"), [token])
    }));
    b.control(slider("set", |token, net| {
        Command::set_tokens(at(net, "Shelf"), [token])
    }));
    b.control(slider("replace", |token, net| {
        Command::replace(at(net, "Shelf"), oldest(net), token)
    }));
    let mut net = b.build().expect("a shop");
    net.check_kept_answers(false);
    assert_eq!(asked.take(), once(&[1, 2]), "the seeds");
    Shop {
        net,
        asked,
        shelf,
        store,
        look,
    }
}

fn at(net: &Net, name: &str) -> PlaceRef<i64> {
    net.place_ref(name).expect("a place of numbers")
}

fn oldest(net: &Net) -> TokenId {
    let shelf = net.place_named("Shelf").expect("the shelf");
    net.tokens(shelf).next().expect("a token").0
}

/// One write of a token or tokens into a shop, whether it was made.
type Write = fn(&mut Shop, i64) -> bool;

/// Every way a program writes one token of the shelf.
const WRITES: [(&str, Write); 11] = [
    ("try_put", |shop, token| {
        shop.net.try_put(shop.shelf, token).is_ok()
    }),
    ("try_extend", |shop, token| {
        shop.net.try_extend(shop.shelf, [token]).is_ok()
    }),
    ("try_set_tokens", |shop, token| {
        shop.net.try_set_tokens(shop.shelf, [token]).is_ok()
    }),
    ("replace", |shop, token| {
        let first = oldest(&shop.net);
        shop.net.replace(shop.shelf, first, token).is_ok()
    }),
    ("Extend", |shop, token| {
        shop.net.apply(Command::extend(shop.shelf, [token])).is_ok()
    }),
    ("SetTokens", |shop, token| {
        shop.net
            .apply(Command::set_tokens(shop.shelf, [token]))
            .is_ok()
    }),
    ("Replace", |shop, token| {
        let command = Command::replace(shop.shelf, oldest(&shop.net), token);
        shop.net.apply(command).is_ok()
    }),
    ("a press that adds", |shop, token| {
        shop.net.press("add", Value::Number(token as f64)).is_ok()
    }),
    ("a press that sets", |shop, token| {
        shop.net.press("set", Value::Number(token as f64)).is_ok()
    }),
    ("a press that replaces", |shop, token| {
        let value = Value::Number(token as f64);
        shop.net.press("replace", value).is_ok()
    }),
    ("a press past the ports", |shop, token| {
        shop.net.press("stow", Value::Number(token as f64)).is_ok()
    }),
];

#[test]
fn a_write_that_is_made_asks_each_key_once() {
    for (name, write) in WRITES {
        let mut shop = shop();
        assert!(write(&mut shop, 3), "{name} is made");
        assert_eq!(shop.asked.take(), once(&[3]), "{name}");
    }
    // The calls that panic where their twins return an error.
    let mut shop = shop();
    shop.net.put(shop.shelf, 3);
    assert_eq!(shop.asked.take(), once(&[3]), "put");
    shop.net.set_tokens(shop.shelf, [5, 6]);
    assert_eq!(shop.asked.take(), once(&[5, 6]), "set_tokens");
    shop.net.extend(shop.shelf, [7, 8]);
    assert_eq!(shop.asked.take(), once(&[7, 8]), "extend");
}

#[test]
fn a_write_refused_for_a_key_asks_each_key_once() {
    for (name, write) in WRITES {
        for token in [13, 14] {
            let mut shop = shop();
            assert!(!write(&mut shop, token), "{name} of {token} is refused");
            assert_eq!(shop.asked.take(), once(&[token]), "{name} of {token}");
        }
    }
}

/// Over the capacity, at a place that is no port, a token a firing reads and
/// a token that is not there: whichever refuses the write, no key is asked
/// a second time.
#[test]
fn a_write_refused_for_another_reason_asks_no_key_twice() {
    type Refused = fn(&NetError) -> bool;
    let full: Refused = |refused| matches!(refused, NetError::PlaceFull { .. });
    let no_port: Refused = |refused| matches!(refused, NetError::EncapsulatedNet { .. });
    let read: Refused = |refused| matches!(refused, NetError::BeingRead { .. });
    let gone: Refused = |refused| matches!(refused, NetError::NoSuchToken { .. });
    type Command_ = fn(&Shop) -> Command;
    let cases: [(&str, bool, Refused, Command_, &[i64]); 8] = [
        (
            "Extend over the capacity",
            false,
            full,
            |shop| Command::extend(shop.shelf, [3, 4, 5]),
            &[3, 4, 5],
        ),
        (
            "SetTokens over the capacity",
            false,
            full,
            |shop| Command::set_tokens(shop.shelf, [3, 4, 5, 6, 7]),
            &[3, 4, 5, 6, 7],
        ),
        (
            "Extend at no port",
            false,
            no_port,
            |shop| Command::extend(shop.store, [3]),
            &[3],
        ),
        (
            "SetTokens at no port",
            false,
            no_port,
            |shop| Command::set_tokens(shop.store, [3]),
            &[3],
        ),
        (
            "Replace at no port",
            false,
            no_port,
            |shop| Command::replace(shop.store, TokenId::new(0), 3),
            &[3],
        ),
        (
            "SetTokens of tokens being read",
            true,
            read,
            |shop| Command::set_tokens(shop.shelf, [3]),
            &[3],
        ),
        (
            "Replace of a token being read",
            true,
            read,
            |shop| Command::replace(shop.shelf, oldest(&shop.net), 3),
            &[3],
        ),
        (
            "Replace of no token",
            false,
            gone,
            |shop| Command::replace(shop.shelf, TokenId::new(99), 3),
            &[3],
        ),
    ];
    for (name, reserved, refused, command, tokens) in cases {
        let mut shop = shop();
        if reserved {
            shop.net.fire(shop.look).expect("reserved");
        }
        let command = command(&shop);
        match shop.net.apply(command) {
            Err(CommandError::Net(error)) => assert!(refused(&error), "{name}: {error}"),
            other => panic!("{name}: {other:?}"),
        }
        assert_eq!(shop.asked.take(), once(tokens), "{name}");
    }

    // A press that meets a full shelf.
    let mut shop = shop();
    shop.net.extend(shop.shelf, [3, 4]);
    shop.asked.take();
    let refused = shop.net.press("add", Value::Number(5.0));
    assert!(
        matches!(refused, Err(PressError::Write(ref error)) if full(error)),
        "{refused:?}"
    );
    assert_eq!(shop.asked.take(), once(&[5]), "a press at a full shelf");
}

/// The first key that fails ends the asking: the tokens after it are asked
/// nothing, and those before it once.
#[test]
fn a_batch_with_a_key_that_fails_asks_each_key_up_to_it_once() {
    for set in [false, true] {
        let mut shop = shop();
        let command = if set {
            Command::set_tokens(shop.shelf, [3, 13, 4])
        } else {
            Command::extend(shop.shelf, [3, 13, 4])
        };
        let refused = shop.net.apply(command);
        assert!(
            matches!(
                refused,
                Err(CommandError::Net(NetError::KeyRefused(ref refused))) if refused.key == "weight"
            ),
            "{refused:?}"
        );
        assert_eq!(shop.asked.take(), once(&[3, 13]), "set: {set}");
    }
}

/// A shop as the subnet of a street, written at its port from the street,
/// and through a scope.
#[test]
fn a_write_at_a_port_or_through_a_scope_asks_each_key_once() {
    let shop = shop();
    let asked = shop.asked.clone();
    let mut b = NetBuilder::new();
    b.exposed();
    let corner = b.subnet_place("Corner", {
        let mut net = shop.net;
        net.drain_events().for_each(drop);
        net
    });
    let door = b.port_of::<i64>(corner, "Shelf");
    let mut street = b.build().expect("a street");
    street.check_kept_answers(false);
    asked.take();

    street.try_put(door, 3).expect("room for one");
    assert_eq!(asked.take(), once(&[3]), "try_put at the port");
    street
        .apply(Command::set_tokens(door, [4, 5]))
        .expect("set at the port");
    assert_eq!(asked.take(), once(&[4, 5]), "SetTokens at the port");
    street
        .apply(Command::extend(door, [6]))
        .expect("added at the port");
    assert_eq!(asked.take(), once(&[6]), "Extend at the port");

    street
        .subnet_scope(corner.id(), |shop| {
            shop.apply(Command::extend(at(shop, "Shelf"), [7]))
        })
        .expect("nothing holds it")
        .expect("room for one");
    assert_eq!(asked.take(), once(&[7]), "Extend through a scope");
}

/// Two tokens a firing makes, one passed on, and what its function puts and
/// moves into a net it reaches.
#[test]
fn a_firing_asks_each_key_of_what_it_lands_once() {
    let asked = Asked::default();
    let mut bus = NetBuilder::new();
    for name in ["Seats", "Aisle"] {
        let place = bus.place::<i64>(name);
        bus.port(place);
        asked.keyed(&mut bus, place);
    }
    let mut b = NetBuilder::new();
    let queue = b.place::<i64>("Queue");
    let stop = b.place_nested::<Net>("Stop");
    let gone = b.place_nested::<Net>("Gone");
    let made = b.place::<i64>("Made");
    asked.keyed(&mut b, made);
    b.seed(queue, [1]);
    b.seed(stop, [bus.build().expect("a bus")]);
    let board = b
        .transition(
            "Board",
            (
                TakeArc::new(queue).named("rider"),
                TakeArc::new(stop)
                    .reaching([Reach::new("Seats"), Reach::new("Aisle").passing_on("rider")])
                    .named("bus"),
            ),
            (
                gone.named("gone").passing_on("bus"),
                made.named("made").count(2),
            ),
            move |rider: Lent<i64>, bus: Lent<Net>| -> Result<_, NetError> {
                bus.net().put(at(&bus, "Seats"), 5)?;
                bus.net().put_lent(at(&bus, "Aisle"), rider)?;
                Ok((bus.pass_on(), vec![6, 7]))
            },
        )
        .id();
    let mut net = b.build().expect("a stop");
    net.check_kept_answers(false);
    asked.take();
    let firing = net
        .fire_with(board, Launch::WAIT)
        .expect("enabled")
        .expect("named");
    assert!(
        matches!(firing.outcome(), Some(Outcome::Landed { .. })),
        "{:?}",
        firing.outcome()
    );
    let mut found = asked.take();
    let mut expected = once(&[1, 5, 6, 7]);
    found.sort();
    expected.sort();
    assert_eq!(found, expected);
}

/// A token whose `nets` are counted.
#[derive(Debug)]
struct Crate {
    nets: Vec<(&'static str, Net)>,
    listed: Arc<AtomicUsize>,
}

impl Nested for Crate {
    fn nets(&self) -> Vec<(&str, &Net)> {
        self.listed.fetch_add(1, Ordering::SeqCst);
        self.nets.iter().map(|(name, net)| (*name, net)).collect()
    }
    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        self.nets
            .iter_mut()
            .map(|(name, net)| (*name, net))
            .collect()
    }
}

/// A put a net refuses its transition function is refused once: the answer
/// the function has and the one its firing keeps are one refusal, so the
/// token's nets are listed as often as a program's refused put lists them.
#[test]
fn a_refusal_kept_on_a_firing_is_made_once() {
    let twins = |listed: &Arc<AtomicUsize>| Crate {
        nets: ["bay", "bay"]
            .map(|name| (name, NetBuilder::new().build().expect("a net")))
            .into(),
        listed: Arc::clone(listed),
    };
    let hold = || {
        let mut b = NetBuilder::new();
        let hold = b.place_nested::<Crate>("Hold");
        b.port(hold);
        b.build().expect("a ship")
    };

    let listed = Arc::new(AtomicUsize::new(0));
    let mut ship = hold();
    let place: PlaceRef<Crate> = ship.place_ref("Hold").expect("the hold");
    let refused = ship.try_put(place, twins(&listed)).expect_err("two bays");
    let by_the_program = listed.swap(0, Ordering::SeqCst);

    let mut b = NetBuilder::new();
    let dock = b.place_nested::<Net>("Dock");
    b.seed(dock, [ship]);
    let in_the_function = Arc::clone(&listed);
    let load = b
        .transition(
            "Load",
            (TakeArc::new(dock).reaching(["Hold"]).named("ship"),),
            (dock.named("back").passing_on("ship"),),
            move |ship: Lent<Net>| {
                let hold = ship.place_ref("Hold").expect("the hold");
                let before = in_the_function.load(Ordering::SeqCst);
                let answer = ship.net().put(hold, twins(&in_the_function));
                let asked = in_the_function.load(Ordering::SeqCst) - before;
                assert!(matches!(answer, Err(NetError::NetsShareName { .. })));
                // Let go: the firing fails with the refusal it kept.
                in_the_function.store(asked, Ordering::SeqCst);
                (ship.pass_on(),)
            },
        )
        .id();
    let mut net = b.build().expect("a dock");
    net.check_kept_answers(false);
    listed.store(0, Ordering::SeqCst);
    let firing = net
        .fire_with(load, Launch::WAIT)
        .expect("enabled")
        .expect("named");
    let Some(Outcome::Failed(failed)) = firing.outcome() else {
        panic!("{:?}", firing.outcome());
    };
    assert_eq!(failed.error.to_string(), refused.to_string());
    assert_eq!(listed.load(Ordering::SeqCst), by_the_program);
}

/// Every refusal a net gives its transition function fails the firing with
/// the very words and fields the function was answered.
#[test]
fn the_refusal_a_firing_keeps_is_the_one_its_function_was_answered() {
    type Act = fn(&petritype::CarriedNet<'_>, PlaceId) -> NetError;
    let cases: [(&str, Act); 8] = [
        ("NoSuchPlace", |net, _| {
            let mut other = NetBuilder::new();
            let foreign = other.place::<i64>("Elsewhere");
            net.put(foreign, 1).expect_err("another net's")
        }),
        ("EncapsulatedNet", |net, _| {
            net.put(at(net, "Locked"), 1).expect_err("no port")
        }),
        ("BeyondReach", |net, _| {
            net.put(at(net, "One"), 1).expect("the first");
            net.put(at(net, "One"), 2).expect_err("beyond one")
        }),
        ("RemovalBeyondReach", |net, _| {
            net.remove(at(net, "One"), TokenId::new(0))
                .expect_err("none is removed there")
        }),
        ("NoSuchToken", |net, _| {
            net.remove(at(net, "Many"), TokenId::new(99))
                .expect_err("not there")
        }),
        ("RemovedAlready", |net, place| {
            let token = net.tokens(place).next().expect("a token").0;
            net.remove(at(net, "Many"), token).expect("once");
            net.remove(at(net, "Many"), token).expect_err("twice")
        }),
        ("BeingRead", |net, place| {
            let token = net.tokens(place).nth(1).expect("a second").0;
            net.remove(at(net, "Many"), token).expect_err("being read")
        }),
        ("PlaceFull", |net, _| {
            net.put(at(net, "Full"), 1)
                .expect_err("put before the removal")
        }),
    ];
    for (name, act) in cases {
        let mut inner = NetBuilder::new();
        let places = ["One", "Many", "Full", "Locked"].map(|name| inner.place::<i64>(name));
        for place in &places[..3] {
            inner.port(*place);
        }
        let seen = inner.place::<i64>("Seen");
        inner.capacity(places[2], 1);
        inner.seed(places[1], [1, 2]);
        inner.seed(places[2], [1]);
        let look = inner
            .transition(
                "Look",
                (ReadArc::new(places[1])
                    .filter(petritype::Filter::function("the second", |n: &i64| *n == 2))
                    .named("read"),),
                (seen.named("seen"),),
                |read: &i64| (*read,),
            )
            .waits_for_launch()
            .id();
        let inner = inner.build().expect("a net");

        let mut b = NetBuilder::new();
        let nets = b.place_nested::<Net>("Nets");
        b.seed(nets, []);
        b.exposed();
        let answered = Arc::new(Mutex::new(None));
        let kept = Arc::clone(&answered);
        let reach = [
            Reach::new("One").count(1),
            Reach::new("Many").removes_at_most(5),
            Reach::new("Full").count(1).removes(1),
        ];
        let write = b
            .transition(
                "Write",
                (TakeArc::new(nets).reaching(reach).named("net"),),
                (nets.named("back").passing_on("net"),),
                move |net: Lent<Net>| {
                    let many = net.place_named("Many").expect("a place");
                    let refused = act(&net.net(), many);
                    *kept.lock().unwrap() = Some(format!("{refused:?}"));
                    (net.pass_on(),)
                },
            )
            .id();
        let mut net = b.build().expect("a net");
        let token = net.put(nets, inner);
        if name == "BeingRead" {
            net.nested_scope(nets.id(), token, |inside| {
                inside[0].1.fire(look).expect("reserved");
            })
            .expect("it rests there");
        }
        let firing = net
            .fire_with(write, Launch::WAIT)
            .unwrap_or_else(|error| panic!("{name}: {error}"))
            .expect("named");
        let Some(Outcome::Failed(failed)) = firing.outcome() else {
            panic!("{name}: {:?}", firing.outcome());
        };
        let answered = answered.lock().unwrap().take().expect("answered");
        assert!(answered.starts_with(name), "{answered}");
        assert_eq!(format!("{:?}", failed.error), answered, "{name}");
    }
}

#[cfg(feature = "serde")]
mod loaded {
    use super::*;
    use petritype::serde_json::json;
    use petritype::{JsonCommand, Marking, Params, Templates};

    /// `Shelf`, saved by a template, its keys recorded, holding 1 and 2 as
    /// built.
    fn shelves(asked: &Asked) -> Templates {
        let asked = asked.clone();
        let mut templates = Templates::new();
        templates.register("Shelves", move |_: &Params| {
            let mut b = NetBuilder::new();
            let shelf = b.place::<i64>("Shelf");
            b.serializable(shelf);
            b.port(shelf);
            asked.keyed(&mut b, shelf);
            b.seed(shelf, [1, 2]);
            b.build()
        });
        templates
    }

    fn marking(tokens: &[i64]) -> Marking {
        let mut marking = Marking::new();
        marking.insert("Shelf", tokens.iter().map(|token| json!(token)).collect());
        marking
    }

    #[test]
    fn a_json_command_asks_each_key_once() {
        let asked = Asked::default();
        let mut net = shelves(&asked)
            .build("Shelves", &Params::new())
            .expect("a net");
        net.check_kept_answers(false);
        asked.take();
        let place = || "Shelf".to_owned();
        net.apply_json(JsonCommand::Extend {
            place: place(),
            tokens: vec![json!(3)],
        })
        .expect("added");
        assert_eq!(asked.take(), once(&[3]), "extend");
        net.apply_json(JsonCommand::Replace {
            place: place(),
            token: oldest(&net),
            value: json!(4),
        })
        .expect("replaced");
        assert_eq!(asked.take(), once(&[4]), "replace");
        net.apply_json(JsonCommand::SetTokens {
            place: place(),
            tokens: vec![json!(5), json!(6)],
        })
        .expect("set");
        assert_eq!(asked.take(), once(&[5, 6]), "set_tokens");
    }

    #[test]
    fn a_marking_loaded_asks_each_key_once() {
        let asked = Asked::default();
        let templates = shelves(&asked);
        let mut net = templates.build("Shelves", &Params::new()).expect("a net");
        net.check_kept_answers(false);
        asked.take();
        net.import_marking(&marking(&[3, 4])).expect("loaded");
        assert_eq!(asked.take(), once(&[3, 4]), "a load");
        net.import_marking(&marking(&[5, 13]))
            .expect_err("a weight that is no number");
        assert_eq!(asked.take(), once(&[5, 13]), "a refused load");

        // Restored and duplicated: the seeds of the template's factory,
        // then what was saved.
        let saved = net.to_json().expect("saved");
        assert_eq!(asked.take(), Vec::<String>::new(), "a save asks nothing");
        templates.restore(saved).expect("restored");
        assert_eq!(asked.take(), once(&[1, 2, 3, 4]), "a restore");
        net.duplicate().expect("duplicated");
        assert_eq!(asked.take(), once(&[1, 2, 3, 4]), "a duplicate");
    }

    /// The marking of a net around loads its subnet's too.
    #[test]
    fn a_marking_loaded_into_a_subnet_asks_each_key_once() {
        let asked = Asked::default();
        let inner = shelves(&asked)
            .build("Shelves", &Params::new())
            .expect("a net");
        let saved = {
            let mut other = inner.duplicate().expect("a copy");
            other.import_marking(&marking(&[3, 4])).expect("loaded");
            other.to_json().expect("saved")
        };
        let mut b = NetBuilder::new();
        b.subnet_place("Corner", inner);
        let mut street = b.build().expect("a street");
        street.check_kept_answers(false);
        asked.take();
        let mut marking = Marking::new();
        marking.insert("Corner", vec![saved]);
        street.import_marking(&marking).expect("loaded");
        assert_eq!(asked.take(), once(&[1, 2, 3, 4]).split_off(4), "a load");
    }
}
