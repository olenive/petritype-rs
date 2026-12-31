//! A subnet stays held while the abandoned function of a firing that read it whole has not
//! returned (`rules/nets-inside-nets.md` 5, `rules/firing.md` 18), as the net of a token
//! that such a function was handed does: the tests that Python and Rust write under the
//! same names, as far as a call on such a net can be made here. The function waits at a
//! gate, and what ends its firing is moved by the test.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use petritype::drivers::{self, Limits, Mode};
use petritype::{
    Clock, Event, FailureKind, Firing, HolderState, KeptBy, Lent, ManualTime, Net, NetBuilder,
    NetError, Outcome, ReadArc, TakeArc, Timing, TokenUse, Waiting,
};

use crate::support;
use support::gate::{Gate, Returns};
use support::harbour::{
    InHarbour, at, crates, firable, hold, hold_with, in_hold, load, sails, texts, the_hold, waits,
};
use support::van::{Held, NobodyAtHome, Way, fire, still};

const MINUTE: Duration = Duration::from_secs(60);
const HALF: Duration = Duration::from_secs(30);

/// What ends the firing whose function reads on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ends {
    Limit,
    Deadline,
    Cancel,
}

const ENDED: [Ends; 3] = [Ends::Limit, Ends::Deadline, Ends::Cancel];

const KEEPS: &str = "a firing that ran out of time, passed its deadline or was cancelled keeps the \
                     subnet it read in use while its function, abandoned, has not returned";
const READS: &str = "a firing reads a subnet only while no other changes it, so that what it read \
                     is still true when it lands";

impl Ends {
    fn how(self) -> &'static str {
        match self {
            Ends::Limit => "ran out of time",
            Ends::Deadline => "passed its deadline",
            Ends::Cancel => "was cancelled",
        }
    }

    fn kind(self) -> FailureKind {
        match self {
            Ends::Limit => FailureKind::TimedOut,
            Ends::Deadline => FailureKind::DeadlinePassed,
            Ends::Cancel => FailureKind::Cancelled,
        }
    }
}

/// A harbour, or with `ship` a net with the hold in a token of `Hold`, a place of nets,
/// whose `Sail` reads the hold whole on a thread, at a gate.
struct Adrift {
    net: Net,
    ends: Ends,
    gate: Gate,
    hand: ManualTime,
    returns: Returns,
    sail: Option<Firing>,
}

/// What a harbour adrift declares beside its places.
struct Declared<'a> {
    ends: Ends,
    tries: u32,
    ship: bool,
    unloads: bool,
    switches_off: bool,
    more: &'a dyn Fn(&mut NetBuilder, Option<InHarbour>),
}

impl Default for Declared<'_> {
    fn default() -> Self {
        Declared {
            ends: Ends::Cancel,
            tries: 1,
            ship: false,
            unloads: false,
            switches_off: false,
            more: &|_, _| {},
        }
    }
}

impl Adrift {
    fn new(hold: Net, declared: Declared<'_>) -> Adrift {
        let Declared {
            ends,
            tries,
            ship,
            unloads,
            switches_off,
            more,
        } = declared;
        let gate = Gate::new();
        let start = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        let hand = ManualTime::new(start);
        let mut b = NetBuilder::new();
        b.exposed();
        b.clock(Clock::simulated(start).rate(0.0).source(hand.clone()));
        let orders = b.place::<u32>("Orders");
        let lorry = b.place::<String>("Lorry");
        b.seed(orders, [1, 2, 3]);
        b.seed(lorry, texts(&["tea"]));
        let passes = gate.clone();
        let order = TakeArc::new(orders).named("order");
        let (mut sail, places) = if ship {
            let ships = b.place_nested::<Net>("Hold");
            b.seed(ships, [hold]);
            let arc = ReadArc::new(ships).named("hold");
            let sail = b.transition("Sail", (arc, order), (), move |_: &Net, _: Lent<u32>| {
                passes.pass();
            });
            (sail, None)
        } else {
            let place = b.subnet_place("Hold", hold);
            let has = |name: &str, b: &mut NetBuilder| b.port_of::<String>(place, name);
            let places = InHarbour {
                hold: place,
                hatch: has("Hatch", &mut b),
                quay: has("Quay", &mut b),
                orders,
                lorry,
            };
            let arc = ReadArc::new(place).named("hold");
            let sail = if unloads {
                let one = TakeArc::new(places.quay).named("crate");
                b.transition(
                    "Sail",
                    (arc, order, one),
                    (),
                    move |_: &Net, _: Lent<u32>, _: Lent<String>| passes.pass(),
                )
            } else {
                b.transition("Sail", (arc, order), (), move |_: &Net, _: Lent<u32>| {
                    passes.pass();
                })
            };
            (sail, Some(places))
        };
        match ends {
            Ends::Limit => {
                sail.real_time_limit(MINUTE);
            }
            Ends::Deadline => {
                sail.net_time_deadline(Timing::after(MINUTE));
            }
            Ends::Cancel => {}
        }
        if tries > 1 {
            sail.tries(tries).wait_between_tries(Timing::after(MINUTE));
        }
        if switches_off {
            sail.switched_off_when_failed(true);
        }
        more(&mut b, places);
        let mut net = b.build().unwrap();
        let returns = Returns::of(&mut net);
        Adrift {
            net,
            ends,
            gate,
            hand,
            returns,
            sail: None,
        }
    }

    /// `Sail` in flight, its function reading.
    fn begin(&mut self) {
        let sail = fire(&mut self.net, "Sail");
        assert!(sail.outcome().is_none());
        self.gate.arrivals(1);
        self.sail = Some(sail);
    }

    /// The firing ends, or its try does, and its function is abandoned.
    fn end(&mut self) {
        match self.ends {
            Ends::Cancel => {
                self.net.cancel_in_flight();
            }
            Ends::Limit => {
                self.hand.move_on(MINUTE);
                self.net.catch_up().unwrap();
            }
            Ends::Deadline => {
                self.net.advance_by(MINUTE).unwrap();
                self.net.catch_up().unwrap();
            }
        }
        assert_eq!(self.net.abandoned().len(), 1, "{:?}", self.ends);
    }

    fn adrift(mut self) -> Adrift {
        self.begin();
        self.end();
        self
    }

    /// The function returns, and no call on the net has looked.
    fn function_returns(&mut self) {
        self.gate.open();
        self.returns.next();
    }

    /// The function returns, and the harbour is told so.
    fn returns(&mut self) {
        self.function_returns();
        self.net.catch_up().unwrap();
        assert!(self.net.abandoned().is_empty());
    }

    fn sail(&self) -> &Firing {
        self.sail.as_ref().unwrap()
    }

    /// The refusal of a scope on the hold.
    fn scope(&mut self) -> NetError {
        let place = at(&self.net, "Hold");
        self.net.subnet_scope(place, |_| {}).unwrap_err()
    }

    fn switch_off(&mut self, names: &[&str]) {
        for name in names {
            let transition = self.net.transition_named(name).unwrap();
            self.net.switch_off(transition).unwrap();
        }
    }
}

/// A run launches nothing while a function is abandoned, so its answers are read here.
fn held_by(refused: &NetError) -> (Option<KeptBy>, bool, bool) {
    let NetError::SubnetHeld {
        reads,
        kept,
        between_tries,
        ..
    } = refused
    else {
        panic!("{refused}")
    };
    (*kept, *reads, *between_tries)
}

// ----- what is refused ---------------------------------------------------------------------

/// Every call into the hold is made in a scope, and a scope is refused, as is one that
/// leads into a net inside the hold.
#[test]
fn a_subnet_stays_held_while_an_abandoned_function_still_reads_it() {
    for ends in ENDED {
        let mut adrift = Adrift::new(
            hold([&["tea"], &[], &[]]),
            Declared {
                ends,
                ..Declared::default()
            },
        )
        .adrift();
        let sail = adrift.sail().clone();
        assert!(sail.outcome().is_some(), "its firing has ended");
        assert!(
            adrift.net.lands_nothing_in(the_hold(&adrift.net).id()),
            "{ends:?}"
        );
        let refused = adrift.scope();
        assert_eq!(
            held_by(&refused),
            (Some(KeptBy::Function(ends.kind())), true, false)
        );
        let words = refused.to_string();
        assert!(
            words.contains(&format!(
                "the function of firing {} of transition \"Sail\"",
                sail.id()
            )),
            "{words}"
        );
        assert!(
            words.contains(&format!(
                ", abandoned when its firing {}, was handed the whole subnet of \"Hold\", until it \
                 returns, and {KEEPS}. Make the change once the function has returned",
                ends.how()
            )),
            "{words}"
        );
        let place = at(&adrift.net, "Hold");
        assert_eq!(adrift.net.subnet_held_by(place), Some(sail.transition()));
        assert!(adrift.net.subnet_observers(place).is_err());
        assert_eq!(crates(&adrift.net, "Hatch"), ["tea"]);
        adrift.returns();
        in_hold(&mut adrift.net, &mut |hold| {
            assert!(fire(hold, "Stow").outcome().is_some());
        });
    }
}

#[test]
fn a_write_at_a_port_through_the_net_around_is_refused_while_an_abandoned_function_reads_the_subnet()
 {
    for ends in ENDED {
        let inner = hold_with([&["tea"], &["silk"], &[]], |b, _| {
            let fuel = b.quantitative_place::<i64>("Fuel");
            b.seed_amount(fuel, 5);
            b.port(fuel);
        });
        let fuel = Mutex::new(None);
        let mut adrift = Adrift::new(
            inner,
            Declared {
                ends,
                more: &|b, places| {
                    let port = b.quantitative_port_of::<i64>(places.unwrap().hold, "Fuel");
                    *fuel.lock().unwrap() = Some(port);
                },
                ..Declared::default()
            },
        )
        .adrift();
        let fuel = fuel.into_inner().unwrap().unwrap();
        let net = &mut adrift.net;
        let place = at(net, "Hold");
        let hatch = net.port_ref::<String>(place, "Hatch").unwrap();
        let quay = net.port_ref::<String>(place, "Quay").unwrap();
        let (silk, _) = net.tokens(quay.id()).next().unwrap();
        for refused in [
            net.try_put(hatch, "tar".to_owned()).unwrap_err(),
            net.remove(quay.id(), silk).unwrap_err(),
            net.add_amount(fuel, 1).unwrap_err(),
        ] {
            let words = refused.to_string();
            assert!(
                words.contains("was handed the whole subnet of \"Hold\", until it returns"),
                "{words}"
            );
            assert!(words.contains(KEEPS), "{words}");
        }
        assert_eq!(crates(net, "Hatch"), ["tea"]);
        assert_eq!(net.level(fuel).amount, 5);
        adrift.returns();
        adrift.net.try_put(hatch, "tar".to_owned()).unwrap();
        adrift.net.add_amount(fuel, 1).unwrap();
        assert_eq!(crates(&adrift.net, "Hatch"), ["tea", "tar"]);
    }
}

/// A load of the net around replaces the tokens of the subnet too. A save meanwhile holds
/// the crate that `Sail` took from the quay where it was.
#[cfg(feature = "serde")]
#[test]
fn a_load_of_the_net_around_and_a_scope_wait_for_an_abandoned_function_that_reads_the_subnet() {
    let mut templates = petritype::Templates::new();
    templates.register("hold", |_: &petritype::Params| {
        Ok::<_, petritype::BuildError>(hold([&["tea"], &["silk", "rice"], &[]]))
    });
    let inner = templates.build("hold", &petritype::Params::new()).unwrap();
    let mut adrift = Adrift::new(
        inner,
        Declared {
            unloads: true,
            more: &|b, places| {
                let places = places.unwrap();
                b.serializable(places.orders);
                b.serializable(places.lorry);
            },
            ..Declared::default()
        },
    );
    let save = |net: &Net| serde_json::to_value(net.export_marking().unwrap()).unwrap();
    let saved = save(&adrift.net);
    let marking = || serde_json::from_value::<petritype::Marking>(saved.clone()).unwrap();
    adrift = adrift.adrift();
    assert_eq!(crates(&adrift.net, "Quay"), ["rice"]);
    assert_eq!(save(&adrift.net), saved);
    assert!(saved.to_string().contains("silk"), "{saved}");
    let refused = adrift
        .net
        .import_marking(&marking())
        .unwrap_err()
        .to_string();
    assert!(
        refused.contains("was handed the whole subnet of \"Hold\", until it returns")
            && refused.contains(KEEPS),
        "{refused}"
    );
    assert_eq!(crates(&adrift.net, "Hatch"), ["tea"]);
    adrift.returns();
    adrift.net.import_marking(&marking()).unwrap();
}

/// The firing is between tries. Its function and the firing itself hold the hold, and one
/// refusal tells both. The failure of the firing says whether its function still goes on.
#[test]
fn a_function_of_a_try_that_ran_out_of_time_keeps_the_subnet_that_its_firing_reads() {
    for returns_first in [true, false] {
        let mut adrift = Adrift::new(
            hold([&["tea"], &[], &[]]),
            Declared {
                ends: Ends::Limit,
                tries: 2,
                ..Declared::default()
            },
        )
        .adrift();
        let failed = Arc::new(Mutex::new(Vec::new()));
        let hears = Arc::clone(&failed);
        adrift.net.observe(move |event, _, _| {
            if let Event::Failed { abandoned, .. } = event {
                hears.lock().unwrap().push(*abandoned);
            }
        });
        let refused = adrift.scope();
        assert_eq!(
            held_by(&refused),
            (Some(KeptBy::Function(FailureKind::TimedOut)), true, true)
        );
        let words = refused.to_string();
        assert!(
            words.contains(&format!(
                "abandoned when its firing ran out of time, was handed the whole subnet of \"Hold\", \
                 until it returns, and the firing, between tries, reads it, until it lands, fails \
                 for good or is cancelled, and {READS}, and {KEEPS}. Make the change once the \
                 function has returned and that firing has ended"
            )),
            "{words}"
        );
        assert_eq!(words.matches("firing 1 ").count(), 1, "{words}");
        if returns_first {
            adrift.returns();
            let refused = adrift.scope();
            assert_eq!(held_by(&refused), (None, true, true));
            let words = refused.to_string();
            assert!(
                words.contains("which reads the whole subnet, is between tries"),
                "{words}"
            );
            adrift.net.cancel_in_flight();
        } else {
            adrift.net.cancel_in_flight();
            let refused = adrift.scope();
            assert!(!held_by(&refused).2, "{refused}");
            assert!(refused.to_string().ends_with("the function has returned"));
            adrift.returns();
        }
        assert_eq!(*failed.lock().unwrap(), [!returns_first]);
        in_hold(&mut adrift.net, &mut |hold| {
            fire(hold, "Stow");
        });
    }
}

#[test]
fn the_call_that_sees_the_function_return_lets_the_subnet_go_as_it_does_the_net_of_a_token() {
    for sees in [
        "a catch-up",
        "a fire",
        "a step",
        "a cancel",
        "a run",
        "a scope",
    ] {
        let told = [false, true].map(|ship| {
            let mut adrift = Adrift::new(
                hold([&["tea"], &[], &[]]),
                Declared {
                    ends: Ends::Deadline,
                    ship,
                    ..Declared::default()
                },
            )
            .adrift();
            adrift.switch_off(&["Sail"]);
            adrift.function_returns();
            let net = &mut adrift.net;
            let refused = match sees {
                "a catch-up" => net.catch_up().map(|_| ()).is_err(),
                "a fire" => net.fire(None).map(|_| ()).is_err(),
                "a step" => net.step().map(|_| ()).is_err(),
                "a cancel" => {
                    net.cancel_in_flight();
                    false
                }
                "a run" => drivers::run(net, Mode::Sequential, Limits::default()).is_err(),
                _ => false,
            };
            let place = at(net, "Hold");
            let reached = if ship {
                let (token, _) = net.tokens(place).next().unwrap();
                net.nested_scope(place, token, |_| ()).is_ok()
            } else {
                net.subnet_scope(place, |_| ()).is_ok()
            };
            (refused, reached)
        });
        assert_eq!(told[0], told[1], "{sees}");
        assert_eq!(told[0], (false, sees != "a scope"), "{sees}");
    }
}

// ----- who else launches -------------------------------------------------------------------

/// No firing launches in the tree meanwhile (`rules/firing.md` 19). What would change the
/// hold says besides that it waits for the function that reads it.
#[test]
fn a_firing_at_a_port_waits_for_an_abandoned_function_that_reads_the_subnet() {
    for ends in ENDED {
        for checks in [false, true] {
            let mut adrift = Adrift::new(
                hold([&[], &["silk"], &[]]),
                Declared {
                    ends,
                    more: &|b, places| {
                        let places = places.unwrap();
                        load(b, places, None);
                        b.transition(
                            "Lift",
                            (TakeArc::new(places.quay).named("crate"),),
                            (),
                            |_: Lent<String>| {},
                        )
                        .inline();
                        sails(b, places, "Inspect", None, None);
                        b.transition(
                            "Shift",
                            (
                                ReadArc::new(places.hold).named("hold"),
                                TakeArc::new(places.quay).named("crate"),
                            ),
                            (),
                            |_: &Net, _: Lent<String>| {},
                        )
                        .inline();
                    },
                    ..Declared::default()
                },
            );
            adrift.net.check_kept_answers(checks);
            let names = ["Load", "Lift", "Shift", "Inspect"];
            assert!(names.iter().all(|name| firable(&adrift.net, name)));
            adrift = adrift.adrift();
            let found: Vec<_> = names
                .into_iter()
                .filter(|name| waits(&adrift.net, name))
                .collect();
            assert_eq!(found, ["Load", "Lift", "Shift"], "Inspect only reads");
            for name in ["Load", "Lift", "Shift"] {
                let transition = adrift.net.transition_named(name).unwrap();
                let refused = adrift.net.fire(transition).unwrap_err();
                assert!(
                    matches!(refused, NetError::FunctionStillRunning(_)),
                    "{refused}"
                );
            }
            adrift.switch_off(&["Sail", "Inspect", "Shift", "Lift"]);
            let Some(Waiting::FreeToken(waiting)) = adrift.net.waiting() else {
                panic!("{:?}", adrift.net.waiting())
            };
            let token = waiting.token.unwrap();
            assert_eq!(
                (&*waiting.name, &*token.name, token.id, waiting.token_use),
                ("Load", "Hold", None, TokenUse::Change)
            );
            let holder = waiting.holder.unwrap();
            assert_eq!(
                (holder.firing, holder.state, holder.path),
                (adrift.sail().id(), HolderState::Keeps, Some(vec![]))
            );
            assert_eq!(
                waiting.words,
                format!(
                    "transition \"Load\", which puts into a port of the subnet of \"Hold\", waits: \
                     the function of firing {} of transition \"Sail\", abandoned when its firing \
                     {}, was handed the whole subnet, until it returns, and {KEEPS}. Fire it again \
                     once the function has returned",
                    adrift.sail().id(),
                    ends.how()
                )
            );
            adrift.returns();
            assert!(firable(&adrift.net, "Load"));
            let load = adrift.net.fire(None).unwrap().expect("Load");
            assert_eq!(adrift.net.transition_named("Load"), Some(load.transition()));
            assert_eq!(crates(&adrift.net, "Hatch"), ["tea"]);
        }
    }
}

/// `Sail` takes a crate from the quay too. Another firing of it would change what the
/// function reads, and `Inspect`, which reads the hold, does not wait for it.
///
/// The function borrows the hold, so in this library the crate goes back to the quay as
/// the function returns; until then it is out, as the firing took it.
#[test]
fn a_firing_that_reads_the_subnet_and_uses_a_port_waits_for_its_own_abandoned_function() {
    for ends in ENDED {
        let mut adrift = Adrift::new(
            hold([&[], &["silk", "rice"], &[]]),
            Declared {
                ends,
                unloads: true,
                more: &|b, places| {
                    sails(b, places.unwrap(), "Inspect", None, None);
                },
                ..Declared::default()
            },
        )
        .adrift();
        assert!(waits(&adrift.net, "Sail") && firable(&adrift.net, "Inspect"));
        assert_eq!(
            adrift.net.count(at(&adrift.net, "Orders")),
            3,
            "the order is back"
        );
        assert_eq!(crates(&adrift.net, "Quay"), ["rice"]);
        adrift.returns();
        assert!(firable(&adrift.net, "Sail"));
        assert_eq!(crates(&adrift.net, "Quay"), ["silk", "rice"], "{ends:?}");
    }
}

/// A firing between tries that took a crate from the quay keeps it for its next try, and
/// one that ends while the function of its last try runs on gives it back as that returns.
#[test]
fn a_firing_between_tries_gives_back_what_it_took_as_its_function_returns() {
    for cancels in [false, true] {
        let mut adrift = Adrift::new(
            hold([&[], &["silk", "rice"], &[]]),
            Declared {
                ends: Ends::Limit,
                tries: 2,
                unloads: true,
                ..Declared::default()
            },
        )
        .adrift();
        if cancels {
            adrift.net.cancel_in_flight();
            assert_eq!(crates(&adrift.net, "Quay"), ["rice"]);
            adrift.returns();
            assert_eq!(crates(&adrift.net, "Quay"), ["silk", "rice"]);
            continue;
        }
        adrift.returns();
        adrift.net.advance_by(MINUTE).unwrap();
        let sail = adrift.sail().clone();
        adrift.net.wait(std::slice::from_ref(&sail)).unwrap();
        assert!(matches!(sail.outcome(), Some(Outcome::Landed { .. })));
        assert_eq!(crates(&adrift.net, "Quay"), ["rice"]);
    }
}

/// `Inspect` reads the hold whole and `Look` at its quay. `Survey`, in flight since
/// before, lands.
#[test]
fn other_firings_read_a_subnet_that_an_abandoned_function_still_reads() {
    for ends in [Ends::Limit, Ends::Deadline] {
        let surveying = Held::new(Way::InFlight);
        let mut adrift = Adrift::new(
            hold([&[], &["silk"], &[]]),
            Declared {
                ends,
                more: &|b, places| {
                    let places = places.unwrap();
                    sails(b, places, "Survey", None, Some(&surveying));
                    sails(b, places, "Inspect", None, None);
                    b.transition(
                        "Look",
                        (ReadArc::new(places.quay).named("crate"),),
                        (),
                        |_: &String| {},
                    )
                    .inline();
                },
                ..Declared::default()
            },
        );
        adrift.begin();
        let survey = fire(&mut adrift.net, "Survey");
        adrift.end();
        assert!(firable(&adrift.net, "Inspect") && firable(&adrift.net, "Look"));
        let refused = adrift.scope();
        let NetError::SubnetHeld { firing, also, .. } = &refused else {
            panic!("{refused}")
        };
        assert_eq!((*firing, also.len()), (adrift.sail().id(), 1));
        let NetError::SubnetHeld { firing, .. } = &also[0] else {
            panic!("{refused}")
        };
        assert_eq!(*firing, survey.id());
        assert!(
            refused
                .to_string()
                .contains("which reads the whole subnet, is in flight"),
            "{refused}"
        );
        surveying.let_go();
        adrift.returns.next();
        adrift.net.catch_up().unwrap();
        assert!(matches!(survey.outcome(), Some(Outcome::Landed { .. })));
        adrift.scope();
        adrift.returns();
        assert!(fire(&mut adrift.net, "Inspect").outcome().is_some());
    }
}

/// `Survey` reads the hold too and lets go of it last: the hold stays held until then.
#[test]
fn a_subnet_is_let_go_as_the_last_that_reads_it_ends() {
    let surveying = Held::new(Way::InFlight);
    let mut adrift = Adrift::new(
        hold([&[], &["silk"], &[]]),
        Declared {
            more: &|b, places| {
                sails(b, places.unwrap(), "Survey", None, Some(&surveying));
            },
            ends: Ends::Limit,
            ..Declared::default()
        },
    );
    adrift.begin();
    let survey = fire(&mut adrift.net, "Survey");
    adrift.end();
    adrift.returns();
    let refused = adrift.scope();
    assert_eq!(held_by(&refused), (None, true, false), "{refused}");
    surveying.let_go();
    adrift.net.wait(std::slice::from_ref(&survey)).unwrap();
    in_hold(&mut adrift.net, &mut |_| {});
}

/// A failure switches `Sail` off, so the run waits for its function, and then stows the
/// crate.
#[test]
fn a_run_goes_on_once_the_abandoned_function_that_reads_the_subnet_has_returned() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let adrift = Adrift::new(
            hold([&["tea"], &[], &[]]),
            Declared {
                ends: Ends::Limit,
                switches_off: true,
                more: &|b, places| {
                    load(b, places.unwrap(), None);
                },
                ..Declared::default()
            },
        )
        .adrift();
        let gate = adrift.gate.clone();
        let mut net = adrift.net;
        let opens = std::thread::spawn(move || gate.open());
        let net = support::gate::patiently("the run", &mut net, move |net| {
            drivers::run(net, mode, Limits::default()).unwrap();
            crates(the_hold(net), "Crates")
        });
        opens.join().unwrap();
        assert_eq!(net, ["tea", "tea"], "{mode:?}");
    }
}

// ----- what waits ----------------------------------------------------------------------------

/// Both nets are told what is told where the function keeps a token that carries the net.
#[test]
fn a_net_says_that_an_abandoned_function_keeps_the_subnet() {
    let told = [false, true].map(|ship| {
        let mut adrift = Adrift::new(
            hold([&["tea"], &[], &[]]),
            Declared {
                ship,
                ..Declared::default()
            },
        )
        .adrift();
        adrift.switch_off(&["Sail"]);
        let Some(Waiting::Held(waiting)) = adrift.net.waiting() else {
            panic!("ship {ship}: {:?}", adrift.net.waiting())
        };
        let place = at(&adrift.net, "Hold");
        let inner = match ship {
            true => {
                let (token, _) = adrift.net.tokens(place).next().unwrap();
                adrift.net.nested(place, token).unwrap()[0].1.id()
            }
            false => the_hold(&adrift.net).id(),
        };
        let holders = adrift.net.net_held_by(inner);
        assert_eq!(holders.len(), 1, "ship {ship}");
        assert_eq!(holders[0].firing, adrift.sail().id());
        if !ship {
            let token = waiting.token.as_ref().unwrap();
            assert_eq!((&*token.name, token.id), ("Hold", None));
            assert_eq!(
                waiting.words,
                "the subnet of \"Hold\" has something enabled and is held still: the function of \
                 firing 1 of transition \"Sail\", abandoned when its firing was cancelled, was \
                 handed the whole subnet, until it returns"
            );
            assert_eq!(waiting.path, [], "the net whose subnet it is");
        }
        let holder = waiting.holder.clone();
        adrift.returns();
        assert!(adrift.net.waiting().is_none() && adrift.net.net_held_by(inner).is_empty());
        (holder.firing, holder.state, holder.path)
    });
    assert_eq!(told[0], told[1]);
    assert_eq!(told[0].1, HolderState::Keeps);
}

/// While its firing is under way, it is told as a firing at a port is: it is not among
/// those that hold the net by a token.
#[test]
fn a_firing_under_way_that_reads_a_subnet_is_not_listed_as_one_that_has_its_token() {
    let mut adrift = Adrift::new(hold([&["tea"], &[], &[]]), Declared::default());
    adrift.begin();
    let id = the_hold(&adrift.net).id();
    assert!(adrift.net.net_held_by(id).is_empty());
    adrift.end();
    assert_eq!(adrift.net.net_held_by(id).len(), 1);
    adrift.returns();
}

/// `Mend`, in the hold, is between tries. Its second try comes due while the function
/// still reads, or its deadline passes. It goes on, or fails, once the function has
/// returned.
#[test]
fn nothing_goes_on_inside_a_subnet_that_an_abandoned_function_reads() {
    for a_try in [true, false] {
        let mended = Arc::new(AtomicU32::new(0));
        let mends = Arc::clone(&mended);
        let inner = hold_with([&[], &[], &[]], |b, _| {
            let tears = b.place::<u32>("Tears");
            b.seed(tears, [1]);
            let mut mend = b.transition(
                "Mend",
                (TakeArc::new(tears).named("tear"),),
                (),
                move |_: Lent<u32>| match mends.fetch_add(1, Ordering::Relaxed) {
                    0 => Err(NobodyAtHome),
                    _ => Ok(()),
                },
            );
            mend.inline().tries(2);
            if a_try {
                mend.wait_between_tries(Timing::after(HALF));
            } else {
                mend.wait_between_tries(Timing::after(5 * MINUTE))
                    .net_time_deadline(Timing::after(HALF));
            }
        });
        let mut adrift = Adrift::new(
            inner,
            Declared {
                ends: Ends::Limit,
                ..Declared::default()
            },
        );
        let mut mend = None;
        in_hold(&mut adrift.net, &mut |hold| mend = Some(fire(hold, "Mend")));
        let mend = mend.unwrap();
        adrift = adrift.adrift();
        adrift.net.advance_by(HALF).unwrap();
        adrift.net.catch_up_deep().unwrap();
        assert!(mend.outcome().is_none(), "a try {a_try}");
        assert_eq!(mended.load(Ordering::Relaxed), 1);
        adrift.switch_off(&["Sail"]);
        let Some(Waiting::Clock(waiting)) = adrift.net.waiting() else {
            panic!("{:?}", adrift.net.waiting())
        };
        let holder = waiting.holder.expect("who holds it");
        assert_eq!(
            (&*waiting.name, &*holder.name, holder.state),
            ("Mend", "Sail", HolderState::Keeps)
        );
        adrift.function_returns();
        adrift.net.catch_up_deep().unwrap();
        if a_try {
            assert!(matches!(mend.outcome(), Some(Outcome::Landed { .. })));
            continue;
        }
        let Some(Outcome::Failed(failed)) = mend.outcome() else {
            panic!("{mend:?}")
        };
        assert_eq!(failed.kind, FailureKind::DeadlinePassed);
        let words = failed.to_string();
        assert!(
            words.contains("the function of firing 1 of transition \"Sail\""),
            "{words}"
        );
    }
}

/// As in the net of a token (`rules/firing.md` 23): the first call that lands once the
/// function has returned ends it.
#[test]
fn a_cancel_of_everything_leaves_what_waits_in_a_subnet_that_an_abandoned_function_reads() {
    for ends in [Ends::Limit, Ends::Cancel] {
        let told = [false, true].map(|ship| {
            let inner = hold_with([&[], &["silk"], &[]], |b, places| {
                b.transition(
                    "Wait",
                    (TakeArc::new(places.quay).named("crate"),),
                    (),
                    |_: Lent<String>| {},
                )
                .inline()
                .waits_for_launch();
            });
            let mut adrift = Adrift::new(
                inner,
                Declared {
                    ends,
                    ship,
                    ..Declared::default()
                },
            );
            let place = at(&adrift.net, "Hold");
            let reservation = if ship {
                let (token, _) = adrift.net.tokens(place).next().unwrap();
                let scope = |nets: &mut [(&str, &mut Net)]| fire(nets[0].1, "Wait");
                adrift.net.nested_scope(place, token, scope).unwrap()
            } else {
                let scope = |hold: &mut Net| fire(hold, "Wait");
                adrift.net.subnet_scope(place, scope).unwrap()
            };
            adrift = adrift.adrift();
            let handed = adrift.net.cancel_in_flight();
            assert!(reservation.outcome().is_none(), "{ends:?} ship {ship}");
            adrift.function_returns();
            adrift.net.catch_up_deep().unwrap();
            let Some(Outcome::Failed(failed)) = reservation.outcome() else {
                panic!("{ends:?} ship {ship}: {reservation:?}")
            };
            assert_eq!(failed.kind, FailureKind::Cancelled);
            handed.len()
        });
        assert_eq!(told[0], told[1], "{ends:?}");
    }
}

/// `Lift` takes a crate from the quay and does not read the hold. Its function keeps the
/// crate, which is back there, and the hold itself is let go as the firing ends.
#[test]
fn an_abandoned_function_that_was_handed_a_token_of_a_port_keeps_that_token_alone() {
    let lifting = Held::new(Way::InFlight);
    let mut net = support::harbour::harbour(hold([&[], &["silk"], &[]]), 1, &[], |b, places| {
        let kept = lifting.clone();
        b.transition(
            "Lift",
            (TakeArc::new(places.quay).named("crate"),),
            (),
            move |_: Lent<String>| kept.pass(),
        );
        sails(b, places, "Inspect", None, None);
    });
    let returns = Returns::of(&mut net);
    fire(&mut net, "Lift");
    lifting.arrived();
    net.cancel_in_flight();
    let place = at(&net, "Hold");
    let quay = net.port_ref::<String>(place, "Quay").unwrap();
    let (silk, _) = net.tokens(quay.id()).next().expect("it is back");
    let refused = net.remove(quay.id(), silk).unwrap_err();
    assert!(matches!(refused, NetError::BeingRead { .. }), "{refused}");
    let hatch = net.port_ref::<String>(place, "Hatch").unwrap();
    net.try_put(hatch, "tar".to_owned()).unwrap();
    assert!(firable(&net, "Inspect"));
    assert!(net.net_held_by(the_hold(&net).id()).is_empty());
    lifting.let_go();
    returns.next();
    net.catch_up().unwrap();
    net.remove(quay.id(), silk).unwrap();
}

// ----- an async function, and its loan ---------------------------------------------------------

/// The loan of a subnet that the program keeps past the firing keeps the subnet held until
/// it is dropped (`rules/in-rust.md` 16).
#[test]
fn a_loan_of_a_subnet_keeps_it_held_until_it_is_dropped() {
    let kept = Arc::new(Mutex::new(None));
    let keeps = Arc::clone(&kept);
    let mut b = still();
    let place = b.subnet_place("Hold", hold([&["tea"], &[], &[]]));
    let hatch = b.port_of::<String>(place, "Hatch");
    let lorry = b.place::<String>("Lorry");
    b.seed(lorry, texts(&["tar"]));
    b.transition_async(
        "Sail",
        (ReadArc::new(place).named("hold"),),
        (),
        move |hold: petritype::ReadLoan<Net>| {
            let keeps = Arc::clone(&keeps);
            async move {
                assert_eq!(crates(&hold, "Hatch"), ["tea"]);
                *keeps.lock().unwrap() = Some(hold);
            }
        },
    );
    b.transition(
        "Load",
        (TakeArc::new(lorry).named("crate"),),
        (hatch.named("hatch"),),
        |one: Lent<String>| ((*one).clone(),),
    )
    .inline();
    let mut net = b.build().unwrap();
    let pool = support::executors::Pool::new(1);
    net.set_spawner(pool.spawner()).unwrap();
    let sail = net.transition_named("Sail").unwrap();
    let firing = net
        .fire_with(sail, petritype::Launch::WAIT)
        .unwrap()
        .unwrap();
    assert!(
        matches!(firing.outcome(), Some(Outcome::Landed { .. })),
        "{firing:?}"
    );
    let refused = net.subnet_scope(place.id(), |_| {}).unwrap_err();
    assert_eq!(held_by(&refused).0, Some(KeptBy::Loan));
    assert!(
        refused.to_string().contains(
            "a loan that firing 1 of transition \"Sail\" was handed keeps the whole subnet of \
             \"Hold\", until it is dropped"
        ),
        "{refused}"
    );
    assert!(waits(&net, "Load"));
    let loads = net.transition_named("Load").unwrap();
    let refused = net.fire(loads).unwrap_err();
    assert!(matches!(refused, NetError::SubnetInUse(_)), "{refused}");
    drop(kept.lock().unwrap().take());
    net.catch_up().unwrap();
    assert!(firable(&net, "Load"));
    net.subnet_scope(place.id(), |_| {}).unwrap();
}

/// A loan is no firing. A deadline that passes in the hold is said to wait for the firing
/// that reads the hold, though a loan that is older keeps it too.
#[test]
fn what_is_due_beside_a_loan_names_the_firing_that_reads_the_subnet() {
    let kept = Arc::new(Mutex::new(None));
    let keeps = Arc::clone(&kept);
    let inner = hold_with([&[], &[], &[]], |b, _| {
        let tears = b.place::<u32>("Tears");
        b.seed(tears, [1]);
        b.transition(
            "Mend",
            (TakeArc::new(tears).named("tear"),),
            (),
            |_: Lent<u32>| Err::<(), _>(NobodyAtHome),
        )
        .inline()
        .tries(2)
        .wait_between_tries(Timing::after(5 * MINUTE))
        .net_time_deadline(Timing::after(HALF));
    });
    let mut b = still();
    let place = b.subnet_place("Hold", inner);
    b.transition_async(
        "Sail",
        (ReadArc::new(place).named("hold"),),
        (),
        move |hold: petritype::ReadLoan<Net>| {
            let keeps = Arc::clone(&keeps);
            async move {
                *keeps.lock().unwrap() = Some(hold);
            }
        },
    );
    b.transition(
        "Survey",
        (ReadArc::new(place).named("hold"),),
        (),
        |_: &Net| {},
    )
    .inline()
    .waits_for_launch();
    let mut net = b.build().unwrap();
    let pool = support::executors::Pool::new(1);
    net.set_spawner(pool.spawner()).unwrap();
    in_hold(&mut net, &mut |hold| {
        fire(hold, "Mend");
    });
    let sail = net.transition_named("Sail").unwrap();
    net.fire_with(sail, petritype::Launch::WAIT).unwrap();
    net.switch_off(sail).unwrap();
    let survey = fire(&mut net, "Survey");
    net.advance_by(HALF).unwrap();
    let clock = match net.waiting() {
        Some(Waiting::Launch(waiting)) => waiting.clock.expect("beside Survey"),
        other => panic!("{other:?}"),
    };
    let holder = clock.holder.expect("who holds the hold");
    assert_eq!((&*clock.name, holder.firing), ("Mend", survey.id()));
    drop(kept.lock().unwrap().take());
}

/// What such a function took from a port, or puts there, would land while its loan may
/// still be read, so the net is refused.
#[test]
fn an_async_function_that_reads_a_subnet_uses_none_of_its_ports_yet() {
    let mut b = still();
    let place = b.subnet_place("Hold", hold([&[], &[], &[]]));
    let hatch = b.port_of::<String>(place, "Hatch");
    b.transition_async(
        "Sail",
        (ReadArc::new(place).named("hold"),),
        (hatch.named("hatch"),),
        |_: petritype::ReadLoan<Net>| async { ("tea".to_owned(),) },
    );
    let refused = b.build().unwrap_err().to_string();
    assert!(
        refused.contains(
            "transition \"Sail\" is async, and an async function that reads a whole subnet does \
             not yet take from a port of it or put into one"
        ),
        "{refused}"
    );
}
