//! A net a firing holds, taken with its token by a firing reserved or in
//! flight, stays in the tree of the net it was taken from, from an ordinary
//! place and through a subnet's port alike: a summary counts its firings
//! (`rules/firing.md` 7), and what is due in it is due in that tree, so that
//! a clock that stands still is not advanced past it (`rules/time.md` 15);
//! and a firing reserved in it is what the tree waits for. The till rests at
//! `Bay` and `Move` takes it. No test sleeps: the clock stands still, and a
//! function on a thread waits at a gate.

use std::time::{Duration, SystemTime};

use petritype::drivers::{self, Limits, Mode};
use petritype::{
    Clock, ExternalState, Lent, Net, NetBuilder, NetError, PathStep, Reservation, Stepping,
    TakeArc, Timing, Waiting,
};

use crate::support;
use support::gate::{Gate, Returns};

const MINUTE: Duration = Duration::from_secs(60);

/// 2026-12-12T09:00:00Z.
fn nine() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_797_066_000)
}

/// Where `Move` takes the till from: a port of the subnet `Desk`, or a
/// place, of the net asked, or of a net two subnets inside it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Where {
    port: bool,
    inside: bool,
}

const WHERE: [Where; 4] = [
    Where {
        port: false,
        inside: false,
    },
    Where {
        port: true,
        inside: false,
    },
    Where {
        port: false,
        inside: true,
    },
    Where {
        port: true,
        inside: true,
    },
];

/// What is due in the till a minute past nine, or, for `Reserved`, nothing:
/// a firing there waits for its launch.
#[derive(Debug, Clone, Copy, PartialEq)]
enum What {
    Try,
    Timed,
    Deadline,
    Recheck,
    Reserved,
}

const DUE: [What; 4] = [What::Try, What::Timed, What::Deadline, What::Recheck];

/// How `Move` holds the till.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Held {
    Reserved,
    InFlight,
}

const HELD: [Held; 2] = [Held::Reserved, Held::InFlight];

/// A net whose one transition, `Go`, has `what` once it is
/// [`begun`](Yard::begun).
fn till(what: What) -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    let from = b.place::<u32>("From");
    b.seed(from, [1]);
    let fails = matches!(what, What::Try | What::Deadline);
    let mut go = b.transition(
        "Go",
        (TakeArc::new(from).named("one"),),
        (),
        move |_: Lent<u32>| {
            if fails {
                Err(std::io::Error::other("declined"))
            } else {
                Ok(())
            }
        },
    );
    go.inline();
    match what {
        What::Try => go.tries(2).wait_between_tries(Timing::after(MINUTE)),
        What::Deadline => go
            .tries(2)
            .wait_between_tries(Timing::after(2 * MINUTE))
            .net_time_deadline(Timing::after(MINUTE)),
        What::Timed => go.timing(Timing::after(MINUTE)),
        What::Recheck => {
            go.reads_external_state(ExternalState::new().what("the sky").recheck_every(MINUTE))
        }
        What::Reserved => go.waits_for_launch(),
    };
    b.build().unwrap()
}

struct Yard {
    net: Net,
    at: Where,
    gate: Gate,
    returns: Returns,
}

impl Yard {
    fn new(at: Where, what: What) -> Yard {
        let gate = Gate::new();
        let mut b = NetBuilder::new();
        b.exposed();
        let place = |b: &mut NetBuilder, name: &str| {
            let place = b.place_nested::<Net>(name);
            b.stepping(place, Stepping::Passive);
            place
        };
        let bay = if at.port {
            let mut desk = NetBuilder::new();
            desk.exposed();
            let bay = place(&mut desk, "Bay");
            desk.port(bay);
            desk.seed(bay, [till(what)]);
            let desk = b.subnet_place("Desk", desk.build().unwrap());
            b.port_of::<Net>(desk, "Bay")
        } else {
            let bay = place(&mut b, "Bay");
            b.seed(bay, [till(what)]);
            bay
        };
        let moved = place(&mut b, "Moved");
        let held = gate.clone();
        b.transition(
            "Move",
            (TakeArc::new(bay).named("till"),),
            (moved.named("till_out").passing_on("till"),),
            move |till: Lent<Net>| {
                held.pass();
                (till.pass_on(),)
            },
        )
        .waits_for_launch();
        if at.inside {
            for name in ["Yard", "Block"] {
                let mut around = NetBuilder::new();
                around.exposed();
                around.subnet_place(name, b.build().unwrap());
                b = around;
            }
        }
        b.clock(Clock::simulated(nine()));
        let mut net = b.build().unwrap();
        let returns = Returns::of(&mut net);
        Yard {
            net,
            at,
            gate,
            returns,
        }
    }

    /// `act` on the net `Move` is a transition of.
    fn holder<R>(&mut self, act: impl FnOnce(&mut Net) -> R) -> R {
        if !self.at.inside {
            return act(&mut self.net);
        }
        let block = self.net.place_named("Block").unwrap();
        self.net
            .subnet_scope(block, |block| {
                let yard = block.place_named("Yard").unwrap();
                block.subnet_scope(yard, act).unwrap()
            })
            .unwrap()
    }

    /// The till's `Go` fired where `what` begins with a firing, or asked
    /// once, for a recheck.
    fn begun(&mut self, what: What) {
        let port = self.at.port;
        let on = move |net: &mut Net| {
            let bay = net.place_named("Bay").unwrap();
            let (token, _) = net.tokens(bay).next().unwrap();
            net.nested_scope(bay, token, |nets| {
                let till = &mut *nets[0].1;
                let go = till.transition_named("Go").unwrap();
                match what {
                    What::Timed => {}
                    What::Recheck => drop(till.transition_status(go)),
                    _ => {
                        let firing = till.fire(go).unwrap().expect("named");
                        assert!(firing.outcome().is_none());
                    }
                }
            })
            .unwrap();
        };
        self.holder(|net| {
            if port {
                let desk = net.place_named("Desk").unwrap();
                net.subnet_scope(desk, on).unwrap();
            } else {
                on(net);
            }
        });
    }

    /// `Move` holds the till.
    fn take(&mut self, how: Held) {
        self.holder(|net| {
            let mover = net.transition_named("Move").unwrap();
            assert!(net.fire(mover).unwrap().expect("named").is_reserved());
            if how == Held::InFlight {
                net.launch(mover, petritype::control::Value::None).unwrap();
            }
        });
        if how == Held::InFlight {
            self.gate.arrivals(1);
        }
    }

    /// `Move` lands, or, reserved, is cancelled.
    fn let_go(&mut self, how: Held) {
        self.gate.open();
        if how == Held::InFlight {
            self.returns.next();
            self.net.catch_up().unwrap();
        } else {
            self.holder(|net| {
                let mover = net.transition_named("Move").unwrap();
                net.cancel(Reservation::Oldest(mover)).unwrap();
            });
        }
    }

    /// `read` of the net asked, of the one `Move` is in and of the subnet
    /// the till is taken from, where it is one.
    fn each<R>(&self, read: impl Fn(&Net) -> R) -> Vec<R> {
        let mut holder = &self.net;
        if self.at.inside {
            for name in ["Block", "Yard"] {
                holder = holder.subnet(holder.place_named(name).unwrap()).unwrap();
            }
        }
        let desk = holder
            .place_named("Desk")
            .map(|desk| holder.subnet(desk).unwrap());
        [Some(&self.net), Some(holder), desk]
            .into_iter()
            .flatten()
            .map(read)
            .collect()
    }

    /// The places on the way down from the net asked to the till.
    fn way(&self) -> Vec<&'static str> {
        let inside = if self.at.inside {
            &["Block", "Yard"][..]
        } else {
            &[]
        };
        let desk = if self.at.port { &["Desk"][..] } else { &[] };
        [inside, desk, &["Bay"]].concat()
    }

    /// The names of the places on `path`, down from the net asked, whose
    /// last step's net is still where it was taken from.
    fn named(&self, path: &[PathStep]) -> Vec<String> {
        let mut net = Some(&self.net);
        path.iter()
            .map(|step| {
                let here = net.expect("a subnet on the way");
                net = here.subnet(step.place());
                here.places()
                    .find(|(id, _)| *id == step.place())
                    .map(|(_, info)| info.name.to_owned())
                    .unwrap()
            })
            .collect()
    }
}

/// The firings reserved, in flight and between tries a summary counts.
fn counted(net: &Net) -> (usize, usize, usize) {
    let summary = net.in_flight_summary();
    (summary.reserved, summary.in_flight, summary.between_tries)
}

/// The till's one firing is between tries throughout: counted at rest,
/// while `Move` holds the till, and once `Move` has let it go, in the net
/// around and in the subnet it was taken from until it has landed
/// elsewhere.
#[test]
fn a_summary_counts_the_firings_of_a_net_a_firing_holds() {
    for at in WHERE {
        for how in HELD {
            let case = format!("{at:?}, {how:?}");
            let mut yard = Yard::new(at, What::Try);
            yard.begun(What::Try);
            let with_desk = |net: (usize, usize, usize), desk: (usize, usize, usize)| {
                let mut each = vec![net, net];
                each.extend(at.port.then_some(desk));
                each
            };
            let rests = (0, 0, 1);
            assert_eq!(yard.each(counted), with_desk(rests, rests), "{case}");
            yard.take(how);
            let holds = if how == Held::Reserved {
                (1, 0, 1)
            } else {
                (0, 1, 1)
            };
            assert_eq!(yard.each(counted), with_desk(holds, rests), "{case}: held");
            yard.let_go(how);
            let left = if how == Held::Reserved {
                rests
            } else {
                (0, 0, 0)
            };
            assert_eq!(yard.each(counted), with_desk(rests, left), "{case}: let go");
        }
    }
}

/// A minute past nine, at rest and held; and no advance passes it.
#[test]
fn what_is_due_in_a_net_a_firing_holds_is_due_in_its_tree() {
    for at in WHERE {
        for what in DUE {
            for how in HELD {
                let case = format!("{at:?}, {what:?}, {how:?}");
                let mut yard = Yard::new(at, what);
                yard.begun(what);
                let due = Some(nine() + MINUTE);
                let all = yard.each(|_| due);
                assert_eq!(yard.each(Net::next_due), all, "{case}: at rest");
                yard.take(how);
                assert_eq!(yard.each(Net::next_due), all, "{case}: held");
                let passes =
                    |net: &mut Net, by| matches!(net.advance_by(by), Err(NetError::DueFirst(_)));
                assert!(passes(&mut yard.net, 2 * MINUTE), "{case}: not past it");
                assert_eq!(
                    yard.net.advance().unwrap(),
                    nine() + MINUTE,
                    "{case}: to it"
                );
                assert!(passes(&mut yard.net, MINUTE), "{case}: and no further");
                yard.gate.open();
            }
        }
    }
}

/// The run comes to what is due in the till a reservation holds, and goes no
/// further, naming where the till was taken from.
#[test]
fn a_run_until_an_instant_stops_at_what_is_due_in_a_net_a_reservation_holds() {
    for at in WHERE {
        for mode in [Mode::Sequential, Mode::Concurrent] {
            let case = format!("{at:?}, {mode:?}");
            let mut yard = Yard::new(at, What::Timed);
            yard.take(Held::Reserved);
            let limits = Limits {
                until: Some(nine() + 2 * MINUTE),
                ..Limits::default()
            };
            let summary = drivers::run(&mut yard.net, mode, limits).unwrap();
            assert_eq!(yard.net.now(), nine() + MINUTE, "{case}");
            let Some(Waiting::Launch(launch)) = summary.waiting else {
                panic!("{case}: {:?}", summary.waiting);
            };
            let clock = launch.clock.expect("beside the reservation");
            assert_eq!(
                (launch.name.as_str(), clock.name.as_str(), clock.at),
                ("Move", "Go", nine() + MINUTE),
                "{case}"
            );
            assert_eq!(yard.named(&clock.path), yard.way(), "{case}");
        }
    }
}

/// `Move`, in flight, holds the till `Go` is reserved in: the net around,
/// and the subnet, say that it waits for that launch, by where the token
/// was taken from.
#[test]
fn a_firing_reserved_in_a_net_a_firing_in_flight_holds_waits_for_its_launch() {
    for at in WHERE {
        let mut yard = Yard::new(at, What::Reserved);
        yard.begun(What::Reserved);
        yard.take(Held::InFlight);
        let found = yard.each(|net| match net.waiting() {
            Some(Waiting::Launch(launch)) => (launch.name, launch.path.len()),
            other => panic!("{at:?}: {other:?}"),
        });
        let way = yard.way().len();
        let mut expected = vec![way, way - if at.inside { 2 } else { 0 }];
        expected.extend(at.port.then_some(1));
        let expected: Vec<_> = expected
            .into_iter()
            .map(|way| ("Go".to_owned(), way))
            .collect();
        assert_eq!(found, expected, "{at:?}");
        let Some(Waiting::Launch(launch)) = yard.net.waiting() else {
            unreachable!("as just read");
        };
        assert_eq!(yard.named(&launch.path), yard.way(), "{at:?}");
        yard.gate.open();
    }
}
