//! A till a firing holds, for the tests of what is due in a held net:
//! [`Yard`], whose `Move`, reserved, or in flight at a gate, takes or reads
//! the token that carries the till, from a place or through a port, or has
//! an arc on one of the till's own ports. A minute past nine something of
//! the till's `Charge` comes due. The clock stands still, and reads a source
//! of real time moved by hand.

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime};

use petritype::{
    Clock, ExternalState, Firing, Lent, ManualTime, Net, NetBuilder, PlaceId, ReadArc, Reservation,
    Stepping, TakeArc, Timing, TokenId, TransitionId,
};

use super::gate::{Gate, Returns};

pub const MINUTE: Duration = Duration::from_secs(60);

/// 2026-12-12T09:00:00Z.
pub fn nine() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_797_066_000)
}

/// How `Move` holds the till.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Holds {
    Takes,
    TakesThroughPort,
    Reads,
    ReadsThroughPort,
    AtItsPort,
}

/// Every way but at a port of the till's own.
pub const BY_ITS_TOKEN: [Holds; 4] = [
    Holds::Takes,
    Holds::TakesThroughPort,
    Holds::Reads,
    Holds::ReadsThroughPort,
];

pub const HOLDS: [Holds; 5] = [
    Holds::Takes,
    Holds::TakesThroughPort,
    Holds::Reads,
    Holds::ReadsThroughPort,
    Holds::AtItsPort,
];

impl Holds {
    pub fn takes(self) -> bool {
        matches!(self, Holds::Takes | Holds::TakesThroughPort)
    }

    /// The places on the way down from the yard to the till.
    pub fn way(self) -> &'static [&'static str] {
        match self {
            Holds::Takes | Holds::Reads => &["Bay"],
            Holds::TakesThroughPort | Holds::ReadsThroughPort => &["Desk", "Bay"],
            Holds::AtItsPort => &["Desk"],
        }
    }
}

/// What comes due in the till a minute past nine, once it is
/// [`begun`](begin).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum What {
    Try,
    Timed,
    Deadline,
    Recheck,
}

/// Whether `Move` is reserved or in flight.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum How {
    Reserved,
    InFlight,
}

pub const HOW: [How; 2] = [How::Reserved, How::InFlight];

/// A net whose `Charge`, inline, takes an order and puts it in `Paid`, with
/// `what`, and `Door`, a port.
pub fn till(what: What) -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    let door = b.place::<u32>("Door");
    b.port(door);
    b.seed(door, [1]);
    let orders = b.place::<u32>("Orders");
    b.seed(orders, [7]);
    let paid = b.place::<u32>("Paid");
    let fails = matches!(what, What::Try | What::Deadline);
    let calls = AtomicU32::new(0);
    let mut charge = b.transition(
        "Charge",
        (TakeArc::new(orders).named("order"),),
        (paid.named("paid"),),
        move |order: Lent<u32>| {
            if fails && calls.fetch_add(1, Ordering::SeqCst) == 0 {
                Err(std::io::Error::other("declined"))
            } else {
                Ok((*order,))
            }
        },
    );
    charge.inline();
    match what {
        What::Try => charge.tries(2).wait_between_tries(Timing::after(MINUTE)),
        What::Deadline => charge
            .tries(2)
            .wait_between_tries(Timing::after(2 * MINUTE))
            .net_time_deadline(Timing::after(MINUTE)),
        What::Timed => charge.timing(Timing::after(MINUTE)),
        What::Recheck => {
            charge.reads_external_state(ExternalState::new().what("the sky").recheck_every(MINUTE))
        }
    };
    b.build().unwrap()
}

/// `Charge` fired in `till` where `what` begins with a firing, and asked
/// once for a recheck: the firing, between tries.
pub fn begin(till: &mut Net, what: What) -> Option<Firing> {
    let charge = till.transition_named("Charge").unwrap();
    match what {
        What::Timed => None,
        What::Recheck => {
            till.transition_status(charge);
            None
        }
        What::Try | What::Deadline => {
            let firing = till.fire(charge).unwrap().expect("named");
            assert!(firing.is_between_tries());
            Some(firing)
        }
    }
}

/// How many tokens rest at the place `name` of `net`.
pub fn count(net: &Net, name: &str) -> usize {
    net.count(net.place_named(name).unwrap())
}

pub struct Yard {
    pub net: Net,
    pub holds: Holds,
    pub hand: ManualTime,
    pub firing: Option<Firing>,
    pub gate: Gate,
    returns: Returns,
    pub mover: TransitionId,
    /// The place `Move` takes or reads the till's token from, and its id.
    bay: Option<(PlaceId, TokenId)>,
}

impl Yard {
    /// The yard, `Move`'s real-time limit ten minutes, its till begun.
    pub fn new(holds: Holds, what: What) -> Yard {
        Yard::with_limit(holds, what, 10 * MINUTE)
    }

    pub fn with_limit(holds: Holds, what: What, limit: Duration) -> Yard {
        let gate = Gate::new();
        let hand = ManualTime::new(nine());
        let mut b = NetBuilder::new();
        b.exposed();
        b.clock(Clock::simulated(nine()).source(hand.clone()));
        let place = |b: &mut NetBuilder, name: &str| {
            let place = b.place_nested::<Net>(name);
            b.stepping(place, Stepping::Passive);
            place
        };
        let go = b.place::<u32>("Go");
        b.seed(go, [1]);
        let moved = place(&mut b, "Moved");
        let held = gate.clone();
        let (mover, bay) = if holds == Holds::AtItsPort {
            let desk = b.subnet_place("Desk", till(what));
            let door = b.port_of::<u32>(desk, "Door");
            let mover = b
                .transition(
                    "Move",
                    (
                        ReadArc::new(door).named("door"),
                        TakeArc::new(go).named("go"),
                    ),
                    (),
                    move |_: &u32, _: Lent<u32>| held.pass(),
                )
                .waits_for_launch()
                .real_time_limit(limit)
                .id();
            (mover, None)
        } else {
            let port = matches!(holds, Holds::TakesThroughPort | Holds::ReadsThroughPort);
            let bay = if port {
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
            let mover = if holds.takes() {
                b.transition(
                    "Move",
                    (
                        TakeArc::new(bay).named("till"),
                        TakeArc::new(go).named("go"),
                    ),
                    (moved.named("moved").passing_on("till"),),
                    move |till: Lent<Net>, _: Lent<u32>| {
                        held.pass();
                        (till.pass_on(),)
                    },
                )
                .waits_for_launch()
                .real_time_limit(limit)
                .id()
            } else {
                b.transition(
                    "Move",
                    (
                        ReadArc::new(bay).named("till"),
                        TakeArc::new(go).named("go"),
                    ),
                    (),
                    move |_: &Net, _: Lent<u32>| held.pass(),
                )
                .waits_for_launch()
                .real_time_limit(limit)
                .id()
            };
            (mover, Some(bay.id()))
        };
        let mut net = b.build().unwrap();
        let bay = bay.map(|bay| (bay, net.tokens(bay).next().unwrap().0));
        let returns = Returns::of(&mut net);
        let mut yard = Yard {
            net,
            holds,
            hand,
            firing: None,
            gate,
            returns,
            mover,
            bay,
        };
        yard.firing = yard.at_till(|till| begin(till, what));
        yard
    }

    /// `act` on the till, at rest where it began and held by nothing.
    pub fn at_till<R>(&mut self, act: impl FnOnce(&mut Net) -> R) -> R {
        fn on<R>(net: &mut Net, act: impl FnOnce(&mut Net) -> R) -> R {
            let bay = net.place_named("Bay").unwrap();
            let token = net.tokens(bay).next().unwrap().0;
            net.nested_scope(bay, token, |nets| act(&mut *nets[0].1))
                .unwrap()
        }
        let desk = self.net.place_named("Desk");
        match (self.holds, desk) {
            (Holds::AtItsPort, Some(desk)) => self.net.subnet_scope(desk, act).unwrap(),
            (_, Some(desk)) => self.net.subnet_scope(desk, |desk| on(desk, act)).unwrap(),
            (_, None) => on(&mut self.net, act),
        }
    }

    /// `Move` holds the till.
    pub fn hold(&mut self, how: How) -> Firing {
        let held = self.net.fire(self.mover).unwrap().expect("named");
        assert!(held.is_reserved());
        if how == How::InFlight {
            self.net
                .launch(self.mover, petritype::control::Value::None)
                .unwrap();
            self.gate.arrivals(1);
        }
        held
    }

    /// The till held, and the clock at what is due there.
    pub fn held(&mut self, how: How) {
        self.hold(how);
        assert_eq!(self.net.advance().unwrap(), nine() + MINUTE);
    }

    /// `Move` lands, or, reserved, is cancelled.
    pub fn let_go(&mut self, how: How) {
        self.gate.open();
        if how == How::InFlight {
            self.returns.next();
            self.net.catch_up().unwrap();
        } else {
            self.net.cancel(Reservation::Oldest(self.mover)).unwrap();
        }
    }

    /// `Move`, in flight, runs out of its real-time limit, `limit`, its
    /// function still at the gate.
    pub fn abandon(&mut self, limit: Duration) {
        self.hand.move_on(limit);
        self.net.catch_up().unwrap();
        assert_eq!(self.net.abandoned().len(), 1);
    }

    /// The abandoned function returns.
    pub fn returned(&mut self) {
        self.gate.open();
        self.returns.next();
    }

    /// Whether the clock may be advanced past what is due.
    pub fn may_go_on(&mut self) -> bool {
        self.net.advance_by(MINUTE / 60).is_ok()
    }

    /// The till: held by a firing, in its place, or landed in `Moved`.
    pub fn till(&self) -> &Net {
        let Some((bay, token)) = self.bay else {
            let desk = self.net.place_named("Desk").unwrap();
            return self.net.subnet(desk).unwrap();
        };
        if let Some(taken) = self.net.taken_token(bay, token) {
            return taken.nested().unwrap()[0].1;
        }
        if let Some(nets) = self.net.nested(bay, token) {
            return nets[0].1;
        }
        let moved = self.net.place_named("Moved").unwrap();
        let landed = self
            .net
            .tokens(moved)
            .next()
            .expect("the till has landed")
            .0;
        self.net.nested(moved, landed).unwrap()[0].1
    }

    /// `Desk`, the subnet the till's token rests in, where it is one.
    pub fn desk(&self) -> Option<&Net> {
        self.net.subnet(self.net.place_named("Desk")?)
    }
}
