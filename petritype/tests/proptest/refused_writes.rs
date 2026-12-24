//! A write from outside a firing, held to a plain reckoning of the reasons
//! it is refused for (`rules/from-outside.md` 2).
//!
//! A small net has one place written to, `P`: of numbers with a key, or of
//! nets, a port or not, with a capacity and a minimum or without. The net is
//! exposed or not, and may be carried by a token of a net around it, or be
//! its subnet, written from inside it or through the port, the net around
//! exposed or not and inside a further one or not. Firings that wait for
//! their launch read tokens of `P`, wait in the nets its tokens carry, and
//! hold the subnet. The reckoning is told what was drawn, reads no refusal of
//! the library's, and writes down each reason as the rule words it. The
//! library must tell the same ones, in the same order, change nothing, and
//! ask the key function of each number given once.
//!
//! Then each reason's cause is removed, in an order drawn, the write tried
//! again after each: the reasons left are those of the reckoning at every
//! step, and with the last cause gone the write lands.

use std::any::Any;
use std::sync::{Arc, Mutex};

use proptest::prelude::*;
use proptest::test_runner::TestCaseError;

use petritype::{
    Command, CommandError, EncapsulatedRefusal, Lent, Net, NetBuilder, NetError, PathStep, PlaceId,
    PlaceRef, ReadArc, Stepping, TakeArc, TokenId,
};

use crate::common::seeded;

/// A number `P`'s key function cannot read, and one it panics at.
const BAD_KEYS: [i64; 2] = [-1, -2];

/// What a token given is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Given {
    Fits,
    /// Of another type: a command's alone.
    Wrong,
    /// A number whose key cannot be read.
    BadKey,
    /// A net with this many firings that wait.
    Busy(u64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Write {
    Put,
    Extend,
    ExtendCommand,
    Set,
    SetCommand,
    Take,
    Remove,
    RemoveCommand,
    Replace,
    ReplaceCommand,
}

impl Write {
    const ALL: [Write; 10] = [
        Write::Put,
        Write::Extend,
        Write::ExtendCommand,
        Write::Set,
        Write::SetCommand,
        Write::Take,
        Write::Remove,
        Write::RemoveCommand,
        Write::Replace,
        Write::ReplaceCommand,
    ];

    /// A call typed by its place, which no token of another type reaches.
    fn typed(self) -> bool {
        matches!(
            self,
            Write::Put | Write::Extend | Write::Set | Write::Replace
        )
    }

    fn names_one(self) -> bool {
        matches!(
            self,
            Write::Remove | Write::RemoveCommand | Write::Replace | Write::ReplaceCommand
        )
    }
}

/// Where the net written to is, and by what the write reaches it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Site {
    /// The outermost net itself.
    Alone,
    /// The net of a token of the net around, lent.
    Carried,
    /// The subnet of the net around, lent.
    Subnet,
    /// The subnet, written at its port from the net around.
    Port,
}

/// What is drawn, and what it is now, each cause removed changing it.
#[derive(Debug, Clone)]
struct Scene {
    nested: bool,
    /// The tokens of `P`: how many firings wait in the net each is.
    busy: Vec<u64>,
    /// How many firings read `P`'s oldest token.
    readers: u64,
    capacity: Option<u32>,
    minimum: u32,
    port: bool,
    exposed: bool,
    site: Site,
    around_exposed: bool,
    /// The net around the one around: whether it is exposed.
    further: Option<bool>,
    /// How many firings of the net around hold the subnet.
    holders: u64,
    write: Write,
    given: Vec<Given>,
    /// The token a removal or a replacement names, or how many a take asks
    /// for.
    of: usize,
}

/// A reason as the reckoning writes it: its kind, and what tells it from
/// another of its kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reason {
    Type,
    Key,
    NoPort,
    /// The encapsulated net around at this depth, the nearest 0.
    Around(usize),
    NoToken,
    TooFew,
    Full,
    Minimum,
    Subnet,
    Read(TokenId, u64),
    /// A firing of a net given, or of the net of a token there.
    Busy(Option<TokenId>, u64),
}

fn scene() -> impl Strategy<Value = Scene> {
    let marking = any::<bool>().prop_flat_map(|nested| {
        let firings = if nested { 0..=2u64 } else { 0..=0 };
        (
            Just(nested),
            prop::collection::vec(firings, 0..=3),
            prop::collection::vec((0..5u8, 1..=2u64), 0..=3),
        )
    });
    let limits = (prop::bool::weighted(0.7), 0..=1u32, 0..4u8);
    let shell = (
        any::<bool>(),
        any::<bool>(),
        prop::sample::select(vec![
            Site::Alone,
            Site::Carried,
            Site::Subnet,
            Site::Port,
            Site::Port,
        ]),
        any::<bool>(),
        prop::option::of(any::<bool>()),
    );
    let write = prop::sample::select(Write::ALL.to_vec());
    (
        marking,
        limits,
        shell,
        (0..=2u64, 0..=2u64),
        write,
        0..=3usize,
    )
        .prop_map(
            |(
                (nested, busy, given),
                (limited, spare, minimum),
                (port, exposed, site, around_exposed, further),
                (readers, holders),
                write,
                of,
            )| {
                let now = u32::try_from(busy.len()).expect("a few");
                let capacity = limited.then(|| (now + spare).max(1));
                let minimum = match minimum {
                    _ if !limited => 0,
                    0 => 0,
                    1 => 1,
                    _ => now,
                };
                let mut given: Vec<Given> = given
                    .into_iter()
                    .map(|(kind, firings)| match kind {
                        0 if !write.typed() => Given::Wrong,
                        1 | 2 if nested => Given::Busy(firings),
                        1 | 2 => Given::BadKey,
                        _ => Given::Fits,
                    })
                    .collect();
                match write {
                    Write::Take | Write::Remove | Write::RemoveCommand => given.clear(),
                    Write::Put | Write::Replace | Write::ReplaceCommand => {
                        given.truncate(1);
                        if given.is_empty() {
                            given.push(Given::Fits);
                        }
                    }
                    _ => {}
                }
                Scene {
                    nested,
                    readers: if busy.is_empty() { 0 } else { readers },
                    busy,
                    capacity,
                    minimum: minimum.min(capacity.unwrap_or(0)),
                    port: port || site == Site::Port,
                    exposed,
                    site,
                    around_exposed,
                    further: further.filter(|_| site != Site::Alone),
                    holders: if site == Site::Port { holders } else { 0 },
                    write,
                    given,
                    of,
                }
            },
        )
}

fn reserve(net: &mut Net, transition: &str) {
    let transition = net.transition_named(transition).expect("declared");
    let firing = net.fire(transition).expect("enabled").expect("named");
    assert!(firing.is_reserved());
}

/// A net that a token of `P` is, which `firings` of its own wait in.
fn cargo(firings: u64) -> Net {
    let mut b = NetBuilder::new();
    let inside = b.place::<u8>("In");
    b.seed(inside, [0; 9]);
    b.transition(
        "Work",
        (TakeArc::new(inside).named("n"),),
        (),
        |_: Lent<u8>| (),
    )
    .waits_for_launch()
    .auto_concurrency(9);
    let mut net = b.build().expect("a cargo");
    for _ in 0..firings {
        reserve(&mut net, "Work");
    }
    net
}

/// The nets of a scene as it is now, the outermost held.
struct Built {
    outer: Net,
    /// The numbers the key function was asked of.
    asked: Arc<Mutex<Vec<i64>>>,
    /// The ids of `P`'s tokens, oldest first.
    ids: Vec<TokenId>,
}

impl Scene {
    /// The nets afresh, each firing that waits made again.
    fn build(&self) -> Built {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let mut b = NetBuilder::new();
        if self.exposed {
            b.exposed();
        }
        let turns = b.place::<u8>("Turns");
        b.seed(turns, [0; 9]);
        let door = b.place::<u8>("Door");
        b.port(door);
        b.seed(door, [0; 9]);
        if self.nested {
            let p = b.place_nested::<Net>("P");
            b.stepping(p, Stepping::Passive);
            b.seed(p, self.busy.iter().map(|_| cargo(0)));
            self.limit(&mut b, p);
            let arcs = (
                ReadArc::new(p).named("token"),
                TakeArc::new(turns).named("turn"),
            );
            b.transition("Read", arcs, (), |_: &Net, _: Lent<u8>| ())
                .waits_for_launch()
                .auto_concurrency(9);
        } else {
            let p = b.place::<i64>("P");
            let read = Arc::clone(&asked);
            b.key(p, "tag", move |number: &i64| -> f64 {
                read.lock().unwrap().push(*number);
                assert!(*number != BAD_KEYS[1], "no tag");
                if *number == BAD_KEYS[0] {
                    f64::NAN
                } else {
                    1.0
                }
            });
            b.seed(p, (7..).take(self.busy.len()));
            self.limit(&mut b, p);
            let arcs = (
                ReadArc::new(p).named("token"),
                TakeArc::new(turns).named("turn"),
            );
            b.transition("Read", arcs, (), |_: &i64, _: Lent<u8>| ())
                .waits_for_launch()
                .auto_concurrency(9);
        }
        let mut net = b.build().expect("the net");
        net.check_kept_answers(false);
        let p = net.place_named("P").expect("P");
        let ids: Vec<TokenId> = net.tokens(p).map(|(token, _)| token).collect();
        // A net enters another only with no firing under way, so every firing
        // is made once the nets are in place.
        let mut outer = self.surround(net);
        reaching(&mut outer, self, |net, p| {
            for (&token, &firings) in ids.iter().zip(&self.busy) {
                if firings > 0 {
                    net.nested_scope(p, token, |nets| {
                        (0..firings).for_each(|_| reserve(nets[0].1, "Work"));
                    })
                    .expect("nothing holds it yet");
                }
            }
            (0..self.readers).for_each(|_| reserve(net, "Read"));
        });
        (0..self.holders).for_each(|_| {
            around(&mut outer, self, |net| reserve(net, "Hold"));
        });
        asked.lock().unwrap().clear();
        Built { outer, asked, ids }
    }

    fn limit<T: 'static>(&self, b: &mut NetBuilder, p: PlaceRef<T>) {
        if self.port {
            b.port(p);
        }
        if let Some(capacity) = self.capacity {
            b.capacity(p, capacity);
        }
        b.minimum(p, self.minimum);
    }

    /// `net`, or the nets around it built round it.
    fn surround(&self, net: Net) -> Net {
        let mut b = NetBuilder::new();
        if self.around_exposed {
            b.exposed();
        }
        match self.site {
            Site::Alone => return net,
            Site::Carried => {
                let nets = b.place_nested::<Net>("Nets");
                b.seed(nets, [net]);
            }
            Site::Subnet | Site::Port => {
                let subnet = b.subnet_place("Sub", net);
                let door = b.port_of::<u8>(subnet, "Door");
                if self.port {
                    if self.nested {
                        b.port_of::<Net>(subnet, "P");
                    } else {
                        b.port_of::<i64>(subnet, "P");
                    }
                }
                b.transition(
                    "Hold",
                    (TakeArc::new(door).named("n"),),
                    (),
                    |_: Lent<u8>| (),
                )
                .waits_for_launch()
                .auto_concurrency(9);
            }
        }
        let around = b.build().expect("the net around");
        let Some(exposed) = self.further else {
            return around;
        };
        let mut b = NetBuilder::new();
        if exposed {
            b.exposed();
        }
        b.subnet_place("Far", around);
        b.build().expect("the net around that")
    }

    // ----- the reckoning -----

    /// The positions in `P` of the tokens there that the write takes out.
    fn leaving(&self) -> Vec<usize> {
        let now = self.busy.len();
        match self.write {
            Write::Set | Write::SetCommand => (0..now).collect(),
            Write::Take => (0..self.of.min(now)).collect(),
            write if write.names_one() && self.of < now => vec![self.of],
            _ => Vec::new(),
        }
    }

    /// Every reason, by the rule's order, from what the scene says alone.
    fn reckoned(&self, ids: &[TokenId]) -> Vec<Reason> {
        let count = |kind| self.given.iter().filter(|each| **each == kind).count();
        let mut found = vec![Reason::Type; count(Given::Wrong)];
        found.extend(vec![Reason::Key; count(Given::BadKey)]);
        // Written at its port, the net judged is the one around.
        let shells: Vec<bool> = match self.site {
            Site::Alone => vec![],
            Site::Port => self.further.into_iter().collect(),
            _ => std::iter::once(self.around_exposed)
                .chain(self.further)
                .collect(),
        };
        let shut = match self.site {
            Site::Port => !self.around_exposed,
            _ => !self.exposed && !self.port,
        };
        found.extend(shut.then_some(Reason::NoPort));
        let closed = shells.iter().filter(|exposed| !**exposed).count();
        found.extend((0..closed).map(Reason::Around));
        let (now, leaving) = (self.busy.len(), self.leaving());
        let after = now - leaving.len() + self.given.len();
        let room = self.capacity.map_or(usize::MAX, |most| most as usize);
        if self.write.names_one() && leaving.is_empty() {
            found.push(Reason::NoToken);
        } else if self.write == Write::Take && self.of > now {
            found.push(Reason::TooFew);
        } else if after > now && after > room {
            found.push(Reason::Full);
        } else if after < now && after < self.minimum as usize {
            found.push(Reason::Minimum);
        }
        found.extend((0..self.holders).map(|_| Reason::Subnet));
        if leaving.contains(&0) {
            found.extend((1..=self.readers).map(|firing| Reason::Read(ids[0], firing)));
        }
        for each in &self.given {
            if let Given::Busy(firings) = each {
                found.extend((1..=*firings).map(|firing| Reason::Busy(None, firing)));
            }
        }
        for at in leaving {
            found.extend((1..=self.busy[at]).map(|firing| Reason::Busy(Some(ids[at]), firing)));
        }
        found
    }

    // ----- removing a cause -----

    /// Does away with what `reason` says, and with nothing that another of
    /// the reasons reckoned says.
    fn remove(&mut self, reason: Reason, ids: &[TokenId]) {
        let now = self.busy.len();
        let fits = |given: &mut Vec<Given>, wanted: fn(&Given) -> bool| {
            let at = given.iter().position(wanted).expect("its cause");
            given[at] = match given[at] {
                Given::Busy(firings) if firings > 1 => Given::Busy(firings - 1),
                _ => Given::Fits,
            };
        };
        match reason {
            Reason::Type => fits(&mut self.given, |each| *each == Given::Wrong),
            Reason::Key => fits(&mut self.given, |each| *each == Given::BadKey),
            Reason::NoPort if self.site == Site::Port => self.around_exposed = true,
            Reason::NoPort => self.port = true,
            Reason::Around(depth) => {
                let nearest = self.site != Site::Port && !self.around_exposed;
                if nearest && depth == 0 {
                    self.around_exposed = true;
                } else {
                    self.further = Some(true);
                }
            }
            Reason::Full => {
                let after = now - self.leaving().len() + self.given.len();
                self.capacity = Some(u32::try_from(after).expect("a few"));
            }
            Reason::Minimum => self.minimum = 0,
            Reason::NoToken | Reason::TooFew => {
                self.busy.resize(self.of + 1, 0);
                let held = u32::try_from(self.busy.len()).expect("a few");
                self.capacity = self.capacity.map(|most| most.max(held));
                self.minimum = 0;
            }
            Reason::Subnet => self.holders -= 1,
            Reason::Read(..) => self.readers -= 1,
            Reason::Busy(None, _) => fits(&mut self.given, |each| matches!(each, Given::Busy(_))),
            Reason::Busy(Some(token), _) => {
                let at = ids.iter().position(|id| *id == token).expect("there");
                self.busy[at] -= 1;
            }
        }
    }
}

/// `f` with the net around the one written to, for one that is a subnet or
/// carried.
fn around<R>(outer: &mut Net, scene: &Scene, f: impl FnOnce(&mut Net) -> R) -> R {
    match scene.further {
        None => f(outer),
        Some(_) => {
            let far = outer.place_named("Far").expect("the net around");
            outer.subnet_scope(far, f).expect("nothing holds it")
        }
    }
}

/// `f` with the net that has `P`, or, at a port, the net around it, and with
/// the place as that net has it.
fn at_the_site<R>(outer: &mut Net, scene: &Scene, f: impl FnOnce(&mut Net, PlaceId) -> R) -> R {
    if scene.site != Site::Port {
        return reaching(outer, scene, f);
    }
    around(outer, scene, |net| {
        let subnet = net.place_named("Sub").expect("the subnet place");
        let window = if scene.nested {
            net.port_ref::<Net>(subnet, "P").map(PlaceRef::id)
        } else {
            net.port_ref::<i64>(subnet, "P").map(PlaceRef::id)
        };
        f(net, window.expect("P is a port"))
    })
}

/// `f` with the net that has `P`, and `P`.
fn reaching<R>(outer: &mut Net, scene: &Scene, f: impl FnOnce(&mut Net, PlaceId) -> R) -> R {
    let there = |net: &mut Net| {
        let p = net.place_named("P").expect("P");
        f(net, p)
    };
    match scene.site {
        Site::Alone => there(outer),
        Site::Carried => around(outer, scene, |net| {
            let nets = net.place_named("Nets").expect("declared");
            let (token, _) = net.tokens(nets).next().expect("the net's token");
            net.nested_scope(nets, token, |nets| there(nets[0].1))
                .expect("nothing holds it")
        }),
        Site::Subnet | Site::Port => around(outer, scene, |net| {
            let subnet = net.place_named("Sub").expect("the subnet place");
            net.subnet_scope(subnet, there).expect("nothing holds it")
        }),
    }
}

/// The scene's write, made of `net` at `p`, each token `token` makes.
fn write<T: Send + Sync + 'static>(
    (net, p): (&mut Net, PlaceId),
    scene: &Scene,
    ids: &[TokenId],
    handle: PlaceRef<T>,
    token: impl Fn(Given) -> T,
) -> Result<(), NetError> {
    let of = ids.get(scene.of).copied();
    let of = of.unwrap_or_else(|| no_token(ids));
    let typed = || scene.given.iter().map(|given| token(*given));
    let boxed = |given: Given| -> Box<dyn Any + Send + Sync> {
        match given {
            Given::Wrong => Box::new("wrong"),
            given => Box::new(token(given)),
        }
    };
    let tokens = || scene.given.iter().map(|given| boxed(*given)).collect();
    let command = match scene.write {
        Write::Put => return net.try_put(handle, token(scene.given[0])).map(drop),
        Write::Extend => return net.try_extend(handle, typed()).map(drop),
        Write::Set => return net.try_set_tokens(handle, typed()),
        Write::Take => return net.try_take(handle, scene.of).map(drop),
        Write::Remove => return net.remove(p, of),
        Write::Replace => return net.replace(handle, of, token(scene.given[0])),
        Write::ExtendCommand => Command::Extend {
            place: p,
            tokens: tokens(),
            net: None,
        },
        Write::SetCommand => Command::SetTokens {
            place: p,
            tokens: tokens(),
            net: None,
        },
        Write::RemoveCommand => Command::Remove {
            place: p,
            token: of,
            net: None,
        },
        Write::ReplaceCommand => Command::Replace {
            place: p,
            token: of,
            value: boxed(scene.given[0]),
            net: None,
        },
    };
    net.apply(command)
        .map(drop)
        .map_err(|refused| match refused {
            CommandError::Net(refused) => refused,
            #[allow(unreachable_patterns)]
            other => panic!("{other}"),
        })
}

/// A token's id that is none of `ids`, those of the first tokens a net
/// minted: of one minted far on.
fn no_token(ids: &[TokenId]) -> TokenId {
    let mut b = NetBuilder::new();
    let far = b.place::<u8>("Far");
    b.exposed();
    let mut net = b.build().expect("a net");
    let token = *net.extend(far, [0; 60]).last().expect("minted");
    assert!(!ids.contains(&token));
    token
}

/// `refused` as the reckoning writes a reason, `depth` counting the
/// encapsulated nets around told before it.
fn as_reckoned(refused: &NetError, depth: &mut usize) -> Reason {
    match refused {
        NetError::TypeMismatch { .. } => Reason::Type,
        NetError::KeyRefused { .. } => Reason::Key,
        NetError::EncapsulatedNet { why, .. } => match why {
            EncapsulatedRefusal::NotAPort => Reason::NoPort,
            EncapsulatedRefusal::Around { .. } => {
                *depth += 1;
                Reason::Around(*depth - 1)
            }
            other => panic!("{other:?}"),
        },
        NetError::NoSuchToken { .. } => Reason::NoToken,
        NetError::TooFewTokens { .. } => Reason::TooFew,
        NetError::PlaceFull { .. } => Reason::Full,
        NetError::BelowMinimum { .. } => Reason::Minimum,
        NetError::SubnetHeld { reserved: true, .. } => Reason::Subnet,
        NetError::BeingRead {
            token,
            firing: Some(firing),
            ..
        } => Reason::Read(*token, firing.get()),
        NetError::InFlight {
            path,
            reserved: true,
            ..
        } => {
            // The words alone say which firing it is.
            let words = refused.reason_naming(true, (some_net(), None), &mut |_| "net".into());
            let firing = words
                .split("firing ")
                .nth(1)
                .and_then(|rest| rest.split(' ').next())
                .and_then(|number| number.parse().ok())
                .expect("the firing's id");
            let token = path.first().map(|step| match step {
                PathStep::Token { token, .. } => *token,
                other => panic!("{other:?}"),
            });
            Reason::Busy(token, firing)
        }
        other => panic!("no reason of a write: {other:?}"),
    }
}

fn some_net() -> petritype::NetId {
    Net::stand_in().id()
}

/// The marking of `P`, whoever holds the net it is in.
fn marking(built: &Net, scene: &Scene) -> Vec<TokenId> {
    let mut net = built;
    if scene.further.is_some() {
        net = net
            .subnet(net.place_named("Far").expect("Far"))
            .expect("around");
    }
    net = match scene.site {
        Site::Alone => net,
        Site::Carried => {
            let nets = net.place_named("Nets").expect("declared");
            let (token, _) = net.tokens(nets).next().expect("the net's token");
            net.nested(nets, token).expect("its net")[0].1
        }
        Site::Subnet | Site::Port => net
            .subnet(net.place_named("Sub").expect("declared"))
            .expect("the subnet"),
    };
    let p = net.place_named("P").expect("P");
    net.tokens(p).map(|(token, _)| token).collect()
}

/// The reasons the library tells for the scene's write, empty where it
/// lands; with that the write changes nothing where it is refused, and what
/// it asks the key function.
fn told(scene: &Scene, built: &mut Built) -> Result<Vec<Reason>, TestCaseError> {
    let bad = |at: usize| BAD_KEYS[at % 2];
    let ids = built.ids.clone();
    let stamp = built.outer.state_counter();
    let done = at_the_site(&mut built.outer, scene, |net, p| {
        let subnet = net.place_named("Sub").filter(|_| scene.site == Site::Port);
        if scene.nested {
            let handle = match subnet {
                Some(subnet) => net.port_ref::<Net>(subnet, "P"),
                None => net.place_ref::<Net>("P"),
            };
            write(
                (net, p),
                scene,
                &ids,
                handle.expect("P"),
                |given| match given {
                    Given::Busy(firings) => cargo(firings),
                    _ => cargo(0),
                },
            )
        } else {
            let handle = match subnet {
                Some(subnet) => net.port_ref::<i64>(subnet, "P"),
                None => net.place_ref::<i64>("P"),
            };
            write(
                (net, p),
                scene,
                &ids,
                handle.expect("P"),
                |given| match given {
                    Given::BadKey => bad(scene.of),
                    _ => 100,
                },
            )
        }
    });
    let numbers: Vec<i64> = scene
        .given
        .iter()
        .filter(|given| !scene.nested && **given != Given::Wrong)
        .map(|given| match given {
            Given::BadKey => bad(scene.of),
            _ => 100,
        })
        .collect();
    prop_assert_eq!(
        &*built.asked.lock().unwrap(),
        &numbers,
        "each number given is asked once, the write refused or not"
    );
    let Err(refused) = done else {
        return Ok(Vec::new());
    };
    prop_assert_eq!(
        marking(&built.outer, scene),
        ids,
        "a refused write changes nothing"
    );
    prop_assert_eq!(built.outer.state_counter(), stamp);
    let mut depth = 0;
    let found: Vec<Reason> = refused
        .reasons()
        .map(|each| as_reckoned(each, &mut depth))
        .collect();
    // Three of a kind in the words.
    let kind = |reason: &Reason| match reason {
        Reason::Busy(token, _) => (std::mem::discriminant(reason), token.is_some()),
        Reason::NoPort => (std::mem::discriminant(&Reason::Around(0)), false),
        _ => (std::mem::discriminant(reason), false),
    };
    let said = found
        .iter()
        .enumerate()
        .filter(|(at, reason)| {
            found[..*at]
                .iter()
                .filter(|each| kind(each) == kind(reason))
                .count()
                < 3
        })
        .count();
    prop_assert_eq!(
        refused.to_string().matches("; also, ").count(),
        said - 1,
        "{}",
        refused
    );
    Ok(found)
}

/// Holds the scene to the reckoning, then again as each cause is removed, by
/// `order`.
fn check(mut scene: Scene, order: Vec<prop::sample::Index>) -> Result<(), TestCaseError> {
    let mut built = scene.build();
    let mut reckoned = scene.reckoned(&built.ids);
    prop_assert_eq!(&told(&scene, &mut built)?, &reckoned, "{:?}", scene);
    for index in order {
        if reckoned.is_empty() {
            break;
        }
        let cause = reckoned[index.index(reckoned.len())];
        scene.remove(cause, &built.ids);
        built = scene.build();
        let left = scene.reckoned(&built.ids);
        prop_assert!(
            left.len() < reckoned.len() || matches!(cause, Reason::NoToken | Reason::TooFew),
            "{:?} gone, {:?} left of {:?}",
            cause,
            left,
            reckoned
        );
        prop_assert_eq!(&told(&scene, &mut built)?, &left, "{:?}", scene);
        reckoned = left;
    }
    prop_assert!(reckoned.is_empty(), "every cause was removed");
    Ok(())
}

proptest! {
    #![proptest_config(seeded(256))]

    #[test]
    fn the_reasons_told_are_those_reckoned_and_without_their_causes_the_write_lands(
        scene in scene(),
        order in prop::collection::vec(any::<prop::sample::Index>(), 40),
    ) {
        check(scene, order)?;
    }
}
