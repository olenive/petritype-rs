//! A write a transition function makes into a net its firing took, refused
//! for several reasons at once, tells them all, in the order a write from
//! outside a firing tells them (`rules/from-outside.md` 2,
//! `rules/nets-inside-nets.md` 15): the refusal handed to the function leads
//! and carries the others, and whatever the function makes of it, it is one
//! failure of its firing's try, tried again where tries are left. It asks a
//! designer's function what an accepted write asks, each once.
//!
//! No net here checks what it keeps: that check asks the key functions too.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use petritype::{
    EncapsulatedRefusal, Event, FailureKind, Firing, FiringFailed, Launch, Lent, Nested, Net,
    NetBuilder, NetError, Outcome, PassOn, Reach, ReadArc, TakeArc, Timing, TokenId,
};

/// A reason by its kind, as a refusal's variant names it.
fn kind(reason: &NetError) -> &'static str {
    match reason {
        NetError::KeyRefused { .. } => "KeyRefused",
        NetError::NetsShareName { .. } => "NetsShareName",
        NetError::ReachWithoutMost { .. } => "ReachWithoutMost",
        NetError::EncapsulatedNet { why, .. } => match why {
            EncapsulatedRefusal::NotAPort => "NotAPort",
            EncapsulatedRefusal::Undeclared => "Undeclared",
            EncapsulatedRefusal::Deeper => "Deeper",
            other => panic!("no reason of a function's write: {other:?}"),
        },
        NetError::BeyondReach { .. } => "BeyondReach",
        NetError::RemovalBeyondReach { .. } => "RemovalBeyondReach",
        NetError::NoSuchPlace { .. } => "NoSuchPlace",
        NetError::NoSuchToken { .. } => "NoSuchToken",
        NetError::RemovedAlready { .. } => "RemovedAlready",
        NetError::PlaceFull { .. } => "PlaceFull",
        NetError::BeingRead { .. } => "BeingRead",
        NetError::InFlight { .. } => "InFlight",
        other => panic!("no reason of a function's write: {other}"),
    }
}

fn kinds(refused: &NetError) -> Vec<&'static str> {
    refused.reasons().map(kind).collect()
}

/// What a key function was asked, in order; -7 has no label, and any other
/// jar below 0 one that is not finite.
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

/// A token of nets, each under its name, that counts how often it is asked
/// for them.
#[derive(Debug)]
struct Truck {
    nets: Vec<(&'static str, Net)>,
    asked: Arc<AtomicUsize>,
}

impl Truck {
    fn new(nets: Vec<(&'static str, Net)>) -> Truck {
        Truck {
            nets,
            asked: Arc::default(),
        }
    }
}

impl Nested for Truck {
    fn nets(&self) -> Vec<(&str, &Net)> {
        self.asked.fetch_add(1, Ordering::Relaxed);
        self.nets.iter().map(|(name, net)| (*name, net)).collect()
    }

    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        self.nets
            .iter_mut()
            .map(|(name, net)| (*name, net))
            .collect()
    }
}

/// A net a truck carries: `Drive` waits for its launch, and `Seats`, a port,
/// holds 4 at most.
fn bus() -> Net {
    let mut b = NetBuilder::new();
    let seats = b.place::<i64>("Seats");
    b.port(seats);
    b.capacity(seats, 4);
    b.seed(seats, [1, 2]);
    b.transition(
        "Drive",
        (TakeArc::new(seats).named("seat"),),
        (),
        |_: Lent<i64>| (),
    )
    .waits_for_launch()
    .auto_concurrency(2);
    b.build().expect("a bus")
}

/// A truck that carries a bus.
fn truck() -> Truck {
    Truck::new(vec![("bus", bus())])
}

/// Reserves a firing of `transition`.
fn reserve(net: &mut Net, transition: &str) {
    let transition = net.transition_named(transition).expect("declared");
    let firing = net.fire(transition).expect("enabled").expect("named");
    assert!(firing.is_reserved());
}

/// A truck whose bus has this many firings reserved in it.
fn busy_truck(firings: usize) -> Truck {
    let mut bus = bus();
    for _ in 0..firings {
        reserve(&mut bus, "Drive");
    }
    Truck::new(vec![("bus", bus)])
}

/// `Shelf`, a port, holds 7, 8 and 9 of 3 at most, with a key; `Weigh` reads
/// its oldest jar, waiting for its launch. `Loft` is no port, has a key, and
/// holds 1 of 1 at most. `Bays`, a port, holds two trucks of 2 at most, or,
/// `boarding`, none, and `Board` takes from it and reaches a bus's `Seats`
/// with no most. `Rack` is a subnet with the port `Bay`.
fn shed(label: &Label, boarding: bool) -> Net {
    let mut rack = NetBuilder::new();
    let bay = rack.place::<i64>("Bay");
    rack.port(bay);
    let mut b = NetBuilder::new();
    let shelf = b.place::<i64>("Shelf");
    b.port(shelf);
    b.capacity(shelf, 3);
    b.seed(shelf, [7, 8, 9]);
    let loft = b.place::<i64>("Loft");
    b.capacity(loft, 1);
    b.seed(loft, [4]);
    for place in [shelf, loft] {
        let read = label.clone();
        b.key(place, "label", move |jar: &i64| read.read(*jar));
    }
    let bays = b.place_nested::<Truck>("Bays");
    b.port(bays);
    b.capacity(bays, 2);
    b.stepping(bays, petritype::Stepping::Passive);
    b.subnet_place("Rack", rack.build().expect("a rack"));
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
    if boarding {
        b.transition(
            "Board",
            (TakeArc::new(bays).reaching(["Seats"]).named("truck"),),
            (),
            |_: Lent<Truck>| (),
        );
    } else {
        b.seed(bays, [truck(), truck()]);
    }
    let mut net = b.build().expect("a shed");
    net.check_kept_answers(false);
    label.asked();
    net
}

/// What each write of a function came to, those refused.
type Met = Vec<NetError>;

/// The ids at a place of `net`, oldest first.
fn at(net: &Net, place: &str) -> Vec<TokenId> {
    let place = net.place_named(place).expect("declared");
    net.tokens(place).map(|(token, _)| token).collect()
}

/// A put of `token` at `place` of the shed.
fn put<T: Send + Sync + 'static>(shed: &Lent<Net>, place: &str, token: T) -> Met {
    let shed = shed.net();
    let place = shed.place_ref::<T>(place).expect("a place of its type");
    shed.put(place, token).err().into_iter().collect()
}

/// A removal of `token` from `place` of the shed, of tokens of type `T`.
fn remove<T: 'static>(shed: &Lent<Net>, place: &str, token: TokenId) -> Met {
    let shed = shed.net();
    let place = shed.place_ref::<T>(place).expect("a place of its type");
    shed.remove(place, token).err().into_iter().collect()
}

/// A token no place of the shed holds.
fn missing() -> TokenId {
    TokenId::new(99)
}

/// The yard `Sort` runs in: `Sort` takes the shed with `reach`, and beside
/// it a jar and a truck, does `writes`, which gives back each refusal it
/// met, and passes the shed on.
struct Yard {
    net: Net,
    met: Arc<Mutex<Met>>,
}

impl Yard {
    fn new(
        shed: Net,
        reach: Vec<Reach>,
        (jar, truck): (i64, Truck),
        tries: u32,
        writes: impl Fn(&Lent<Net>, Lent<i64>, Lent<Truck>) -> Met + Send + Sync + 'static,
    ) -> Yard {
        let met = Arc::new(Mutex::new(Vec::new()));
        let keep = Arc::clone(&met);
        let mut b = NetBuilder::new();
        let sheds = b.place_nested::<Net>("Sheds");
        let jars = b.place::<i64>("Jars");
        let trucks = b.place_nested::<Truck>("Trucks");
        b.stepping(sheds, petritype::Stepping::Passive);
        b.stepping(trucks, petritype::Stepping::Passive);
        b.seed(sheds, [shed]);
        b.seed(jars, [jar]);
        b.seed(trucks, [truck]);
        let mut sort = b.transition(
            "Sort",
            (
                TakeArc::new(sheds).reaching(reach).named("shed"),
                TakeArc::new(jars).named("jar"),
                TakeArc::new(trucks).named("truck"),
            ),
            (sheds.named("out").passing_on("shed"),),
            move |shed: Lent<Net>, jar: Lent<i64>, truck: Lent<Truck>| -> (PassOn<Net>,) {
                let refused = writes(&shed, jar, truck);
                keep.lock().unwrap().extend(refused);
                (shed.pass_on(),)
            },
        );
        sort.inline();
        if tries > 1 {
            sort.tries(tries)
                .wait_between_tries(Timing::after(Duration::ZERO));
        }
        let mut net = b.build().expect("a yard");
        net.check_kept_answers(false);
        net.record_events(true);
        Yard { net, met }
    }

    /// `f` with the shed, lent.
    fn in_the_shed<R>(&mut self, f: impl FnOnce(&mut Net) -> R) -> R {
        let sheds = self.net.place_named("Sheds").expect("declared");
        let token = at(&self.net, "Sheds")[0];
        self.net
            .nested_scope(sheds, token, |nets| f(nets[0].1))
            .expect("no firing holds it")
    }

    /// Reserves `weighing` firings that read the oldest jar, and `driving`
    /// in the bus of the oldest truck.
    fn busy(mut self, weighing: usize, driving: usize) -> Yard {
        self.in_the_shed(|shed| {
            (0..weighing).for_each(|_| reserve(shed, "Weigh"));
            if driving > 0 {
                let bays = shed.place_named("Bays").expect("declared");
                let oldest = at(shed, "Bays")[0];
                shed.nested_scope(bays, oldest, |nets| {
                    (0..driving).for_each(|_| reserve(&mut *nets[0].1, "Drive"));
                })
                .expect("no firing holds it");
            }
        });
        self
    }

    /// Fires `Sort` to its end: the firing, where it failed.
    fn fire(&mut self) -> Option<Firing> {
        let sort = self.net.transition_named("Sort").expect("declared");
        let firing = self
            .net
            .fire_with(sort, Launch::WAIT)
            .expect("Sort fires")
            .expect("named");
        let landed = firing.outcome().expect("it ended").landed();
        (!landed).then_some(firing)
    }

    /// The refusals its function met, taken.
    fn met(&self) -> Met {
        std::mem::take(&mut self.met.lock().unwrap())
    }
}

/// How a firing failed.
fn failure(firing: &Firing) -> &FiringFailed {
    match firing.outcome() {
        Some(Outcome::Failed(failed)) => failed,
        other => panic!("failed, not {other:?}"),
    }
}

/// The refusal a firing failed with.
fn refusal(firing: &Firing) -> &NetError {
    let failed = failure(firing);
    failed
        .error
        .downcast_ref()
        .unwrap_or_else(|| panic!("a refusal is its error: {}", failed.error))
}

/// A reach of one place that lets the function remove any number there and
/// put none.
fn removing(place: &str) -> Vec<Reach> {
    vec![Reach::new(place).removes_at_most_any()]
}

/// The marking of the shed: each place with its tokens' ids.
fn marking(shed: &Net) -> Vec<(String, Vec<TokenId>)> {
    ["Shelf", "Loft", "Bays", "Turns"]
        .map(|place| (place.to_owned(), at(shed, place)))
        .into()
}

// --- the order, by each write ----------------------------------------------

type Writes = fn(&Lent<Net>, Lent<i64>, Lent<Truck>) -> Met;

/// One write a function makes, what its arc's reach is, how many firings
/// read the oldest jar and how many are in the bus of the oldest truck, and
/// the reasons the write is refused for.
type Case = (
    &'static str,
    Vec<Reach>,
    (usize, usize),
    Writes,
    &'static [&'static str],
);

fn cases() -> Vec<Case> {
    vec![
        (
            "a put where the function puts none",
            removing("Shelf"),
            (0, 0),
            |shed, _, _| put(shed, "Shelf", -1_i64),
            &["KeyRefused", "BeyondReach", "PlaceFull"],
        ),
        (
            "a put before the removal that makes room",
            vec![Reach::new("Shelf").at_most(1).removes_at_least(1)],
            (0, 0),
            |shed, _, _| {
                let met = put(shed, "Shelf", -1_i64);
                assert!(remove::<i64>(shed, "Shelf", at(shed, "Shelf")[0]).is_empty());
                met
            },
            &["KeyRefused", "PlaceFull"],
        ),
        (
            "a put at no port",
            removing("Shelf"),
            (0, 0),
            |shed, _, _| put(shed, "Loft", -7_i64),
            &["KeyRefused", "NotAPort", "Undeclared", "PlaceFull"],
        ),
        (
            "a put at no port, which the reach names",
            removing("Loft"),
            (0, 0),
            |shed, _, _| put(shed, "Loft", 1_i64),
            &["NotAPort", "BeyondReach", "PlaceFull"],
        ),
        (
            "a removal at no port of no token",
            removing("Shelf"),
            (0, 0),
            |shed, _, _| remove::<i64>(shed, "Loft", missing()),
            &["NotAPort", "Undeclared", "NoSuchToken"],
        ),
        (
            "a removal at no port where the reach states none",
            vec![Reach::new("Turns").at_most(1)],
            (0, 0),
            |shed, _, _| remove::<i64>(shed, "Turns", missing()),
            &["NotAPort", "RemovalBeyondReach", "NoSuchToken"],
        ),
        (
            "a removal beyond the most of a token two firings read",
            vec![Reach::new("Shelf").removes_at_most(1)],
            (2, 0),
            |shed, _, _| {
                let jars = at(shed, "Shelf");
                assert!(remove::<i64>(shed, "Shelf", jars[2]).is_empty());
                remove::<i64>(shed, "Shelf", jars[0])
            },
            &["RemovalBeyondReach", "BeingRead", "BeingRead"],
        ),
        (
            "a second removal of one token, beyond the most",
            vec![Reach::new("Shelf").removes_at_most(1)],
            (0, 0),
            |shed, _, _| {
                let jars = at(shed, "Shelf");
                assert!(remove::<i64>(shed, "Shelf", jars[1]).is_empty());
                remove::<i64>(shed, "Shelf", jars[1])
            },
            &["RemovalBeyondReach", "RemovedAlready"],
        ),
        (
            "a removal of a truck whose bus has two firings",
            removing("Shelf"),
            (0, 2),
            |shed, _, _| remove::<Truck>(shed, "Bays", at(shed, "Bays")[0]),
            &["Undeclared", "InFlight", "InFlight"],
        ),
        (
            "a put of a truck whose bus has two firings",
            removing("Bays"),
            (0, 0),
            |shed, _, _| put(shed, "Bays", busy_truck(2)),
            &["BeyondReach", "PlaceFull", "InFlight", "InFlight"],
        ),
        (
            "a put of a truck whose nets share a name",
            removing("Shelf"),
            (0, 0),
            |shed, _, _| {
                let twins = Truck::new(vec![("bus", bus()), ("bus", bus())]);
                put(shed, "Bays", twins)
            },
            &["NetsShareName", "Undeclared", "PlaceFull"],
        ),
        (
            "a move of a jar",
            removing("Bays"),
            (0, 0),
            |shed, jar, _| {
                let place = shed.place_ref::<i64>("Shelf").expect("the shelf");
                shed.net().put_lent(place, jar).err().into_iter().collect()
            },
            &["KeyRefused", "Undeclared", "PlaceFull"],
        ),
    ]
}

/// The refusal the function is handed tells every reason, and it is one
/// failure of the firing, told in the same words, nothing changed.
#[test]
fn every_reason_is_told_in_its_order_and_fails_the_firing_once() {
    for (name, reach, (weighing, driving), writes, expected) in cases() {
        let shed = shed(&Label::default(), false);
        let mut yard = Yard::new(shed, reach, (-1, truck()), 1, writes).busy(weighing, driving);
        let before = yard.in_the_shed(|shed| marking(shed));
        let failed = yard.fire().expect(name);
        let met = yard.met();
        let [handed] = &met[..] else {
            panic!("{name}: one refusal, not {met:?}");
        };
        assert_eq!(kinds(handed), expected, "{name}: {handed}");
        assert_eq!(
            failure(&failed).kind,
            FailureKind::TransitionFunction,
            "{name}"
        );
        assert_eq!(kinds(refusal(&failed)), expected, "{name}");
        assert_eq!(format!("{:?}", refusal(&failed)), format!("{handed:?}"));
        assert!(failure(&failed).later.is_none(), "{name}: one failure");
        assert!(
            handed.reasons().skip(1).all(|each| kinds(each).len() == 1),
            "{name}: none of the others tells more"
        );
        let said = handed.to_string();
        assert_eq!(
            said.matches("; also, ").count(),
            expected.len() - 1,
            "{name}: {said}"
        );
        assert_eq!(yard.in_the_shed(|shed| marking(shed)), before, "{name}");
    }
}

/// A net that would arrive where an arc reaches it with no most is refused
/// as it is put, a token moved in as well as a new one, beside the rest.
#[test]
fn a_net_a_reach_has_no_most_for_is_told_as_it_is_put_or_moved_in() {
    let writes: [(&str, Writes); 2] = [
        ("a put", |shed, _, _| put(shed, "Bays", truck())),
        ("a move", |shed, _, truck| {
            let place = shed.place_ref::<Truck>("Bays").expect("the bays");
            shed.net()
                .put_lent(place, truck)
                .err()
                .into_iter()
                .collect()
        }),
    ];
    for (name, writes) in writes {
        for (reach, expected) in [
            (removing("Shelf"), &["ReachWithoutMost", "Undeclared"][..]),
            (removing("Bays"), &["ReachWithoutMost", "BeyondReach"][..]),
        ] {
            let shed = shed(&Label::default(), true);
            let mut yard = Yard::new(shed, reach, (1, truck()), 1, writes);
            let failed = yard.fire().expect(name);
            assert_eq!(
                failure(&failed).kind,
                FailureKind::TransitionFunction,
                "{name}"
            );
            assert_eq!(kinds(refusal(&failed)), expected, "{name}");
            assert_eq!(yard.met().len(), 1, "{name}: as it is made");
        }
    }
}

// --- the words -------------------------------------------------------------

/// A try refused for several reasons is tried again, and its failure says
/// each, the act refused once.
#[test]
fn it_is_tried_again_and_the_failed_try_says_every_reason() {
    let shed = shed(&Label::default(), false);
    let calls = AtomicUsize::new(0);
    let mut yard = Yard::new(
        shed,
        vec![Reach::new("Shelf").removes_at_most(1)],
        (1, truck()),
        2,
        move |shed, _, _| match calls.fetch_add(1, Ordering::Relaxed) {
            0 => {
                let jars = at(shed, "Shelf");
                assert!(remove::<i64>(shed, "Shelf", jars[1]).is_empty());
                remove::<i64>(shed, "Shelf", jars[1])
            }
            _ => Vec::new(),
        },
    );
    assert!(yard.fire().is_none(), "the second try lands");
    let shed = yard.in_the_shed(|shed| shed.id());
    let tried: Vec<String> = yard
        .net
        .drain_events()
        .filter_map(|event| match event {
            Event::TryFailed { error, .. } => Some(error),
            _ => None,
        })
        .collect();
    assert_eq!(
        tried,
        [format!(
            "cannot remove a token from \"Shelf\" of net \"{shed:?}\" from a transition function: arc \
             \"shed\" of transition \"Sort\" reaches it removing at most 1 token, and the transition \
             function has removed 1 there already; also, this transition function removed token \
             TokenId(1) of place \"Shelf\" (PlaceId(0)) already, and the removal lands with the firing"
        )]
    );
}

/// The words of the reasons that only a function meets, where each follows
/// another: what is wrong, with the act refused left to the first.
#[test]
fn a_reason_that_follows_another_names_no_act() {
    let said = |reach: Vec<Reach>, writes: Writes| {
        let mut yard = Yard::new(
            shed(&Label::default(), false),
            reach,
            (1, truck()),
            1,
            writes,
        );
        yard.fire().expect("refused");
        let id = yard.in_the_shed(|shed| shed.id());
        let own = format!("net \"{id:?}\"");
        let refused = yard.met().remove(0);
        // Every reason names the net as the caller asks.
        let given = refused.message_naming(Some(("the shed", "the shed")), None);
        let text = refused.message_naming(None, None);
        assert_eq!(given, text.replace(&own, "the shed"));
        let (_, also) = text.split_once("; also, ").expect("two reasons or more");
        also.replace(&own, "net \"Shed\"")
    };
    assert_eq!(
        said(removing("Shelf"), |shed, _, _| {
            remove::<i64>(shed, "Loft", at(shed, "Loft")[0])
        }),
        "the arc that hands the transition function net \"Shed\" does not name place \"Loft\" in \
         its reaching, and a transition function changes only the places its arc reaches. Name \
         it there, .reaching([\"Loft\"]), beside any place the arc names already"
    );
    assert_eq!(
        said(removing("Loft"), |shed, _, _| put(shed, "Loft", 1_i64)),
        "arc \"shed\" of transition \"Sort\" reaches place \"Loft\" of net \"Shed\" stating only a \
         removal, so the transition function may put none there: state what it puts on the \
         reach; also, place \"Loft\" has a capacity of 1 and holds 1, so it has room for 0 and \
         not for 1"
    );
    assert_eq!(
        said(vec![Reach::new("Turns").at_most(1)], |shed, _, _| {
            remove::<i64>(shed, "Turns", at(shed, "Turns")[0])
        }),
        "arc \"shed\" of transition \"Sort\" reaches place \"Turns\" of net \"Shed\" stating no \
         removal, so the transition function may remove none there: state what it removes on \
         the reach, with removes, removes_at_least or removes_at_most"
    );
}

/// A full place counts what the function put there before as held, and what
/// it removed as gone, so that the numbers speak of the write refused.
#[test]
fn a_full_place_counts_the_function_s_own_writes_before() {
    /// What each write of `most` puts meets at a shelf with room for
    /// `capacity`, holding `present`: a put, or a removal of the next oldest.
    fn met(capacity: u32, present: i64, writes: &'static [&'static str]) -> Vec<Option<[u32; 3]>> {
        let mut b = NetBuilder::new();
        let shelf = b.place::<i64>("Shelf");
        b.port(shelf);
        b.capacity(shelf, capacity);
        b.seed(shelf, 0..present);
        let net = b.build().expect("a shed");
        let told: Arc<Mutex<Vec<_>>> = Arc::default();
        let tell = Arc::clone(&told);
        let mut b = NetBuilder::new();
        let sheds = b.place_nested::<Net>("Sheds");
        b.seed(sheds, [net]);
        let reach = Reach::new("Shelf").at_most(1).removes_at_most(9);
        b.transition(
            "Sort",
            (TakeArc::new(sheds).reaching([reach]).named("shed"),),
            (sheds.named("out").passing_on("shed"),),
            move |shed: Lent<Net>| {
                let mut jars = at(&shed, "Shelf").into_iter();
                for write in writes {
                    let refused = match *write {
                        "put" => put(&shed, "Shelf", 1_i64),
                        _ => remove::<i64>(&shed, "Shelf", jars.next().expect("a jar")),
                    };
                    let full =
                        refused
                            .iter()
                            .flat_map(NetError::reasons)
                            .find_map(|each| match each {
                                NetError::PlaceFull {
                                    held,
                                    present,
                                    adding,
                                    ..
                                } => Some([*held, *present, *adding]),
                                _ => None,
                            });
                    tell.lock().unwrap().push(full);
                }
                (shed.pass_on(),)
            },
        )
        .inline();
        let mut yard = b.build().expect("a yard");
        let sort = yard.transition_named("Sort").expect("declared");
        yard.fire(sort).expect("enabled");
        std::mem::take(&mut *told.lock().unwrap())
    }
    let full = |held| Some([held, held, 1]);
    assert_eq!(met(1, 0, &["put", "put", "put"]), [None, full(1), full(1)]);
    assert_eq!(met(3, 2, &["put", "put"]), [None, full(3)]);
    // A removal makes room, and is no more counted.
    assert_eq!(
        met(2, 1, &["put", "put", "remove", "put"]),
        [None, full(2), None, None]
    );
}

// --- one failure -------------------------------------------------------------

/// The firing keeps the first refused write, whole; the function alone is
/// told of a second.
#[test]
fn the_first_refused_write_is_what_the_firing_keeps() {
    let mut yard = Yard::new(
        shed(&Label::default(), false),
        removing("Shelf"),
        (1, truck()),
        1,
        |shed, _, _| {
            let mut met = put(shed, "Shelf", 1_i64);
            met.extend(remove::<i64>(shed, "Loft", missing()));
            met
        },
    );
    let failed = yard.fire().expect("refused");
    let met = yard.met();
    assert_eq!(kinds(&met[0]), ["BeyondReach", "PlaceFull"]);
    assert_eq!(kinds(&met[1]), ["NotAPort", "Undeclared", "NoSuchToken"]);
    assert_eq!(format!("{:?}", refusal(&failed)), format!("{:?}", &met[0]));
    assert!(failure(&failed).later.is_none());
}

/// A place of a net inside the one the function holds, and one of no net it
/// holds, are told alone, whatever else is wrong with the write.
#[test]
fn a_net_inside_and_a_place_of_another_net_are_told_alone() {
    let writes: [(&str, Writes); 2] = [
        ("Deeper", |shed, _, _| {
            let rack = shed.place_named("Rack").expect("declared");
            let bay = shed.subnet(rack).expect("a subnet").place_ref::<i64>("Bay");
            let refused = shed.net().remove(bay.expect("a port"), missing());
            refused.err().into_iter().collect()
        }),
        ("NoSuchPlace", |shed, _, _| {
            let mut other = NetBuilder::new();
            let elsewhere = other.place::<i64>("Elsewhere");
            let refused = shed.net().remove(elsewhere, missing());
            refused.err().into_iter().collect()
        }),
    ];
    for (expected, writes) in writes {
        let shed = shed(&Label::default(), false);
        let mut yard = Yard::new(shed, removing("Shelf"), (1, truck()), 1, writes);
        assert_eq!(kinds(refusal(&yard.fire().expect("refused"))), [expected]);
    }
}

// --- what a refused write asks -----------------------------------------------

/// Each key of a token is asked once, whether the write lands or not.
#[test]
fn a_refused_write_asks_each_key_once() {
    let asked = |reach: Vec<Reach>, writes: Writes| {
        let label = Label::default();
        let mut yard = Yard::new(shed(&label, false), reach, (5, truck()), 1, writes);
        label.asked();
        let landed = yard.fire().is_none();
        (label.asked(), landed)
    };
    let swap = || vec![Reach::new("Shelf").count(1).removes(1)];
    let accepted: Writes = |shed, _, _| {
        assert!(remove::<i64>(shed, "Shelf", at(shed, "Shelf")[0]).is_empty());
        put(shed, "Shelf", 5_i64)
    };
    assert_eq!(asked(swap(), accepted), (vec![5], true));
    assert_eq!(
        asked(swap(), |shed, _, _| put(shed, "Shelf", 5_i64)),
        (vec![5], false),
        "a full place"
    );
    assert_eq!(
        asked(removing("Bays"), |shed, _, _| put(shed, "Loft", -7_i64)),
        (vec![-7], false),
        "no port, not in the reach, and a key that fails"
    );
    assert_eq!(
        asked(removing("Bays"), |shed, jar, _| {
            let place = shed.place_ref::<i64>("Shelf").expect("the shelf");
            shed.net().put_lent(place, jar).err().into_iter().collect()
        }),
        (vec![5], false),
        "a move"
    );
}

/// A refused put asks a token for its nets no more often than one that
/// lands.
#[test]
fn a_refused_put_asks_a_token_for_its_nets_no_more_than_an_accepted_one() {
    let asked = |reach: Vec<Reach>, first: bool, firings: usize| {
        let count = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&count);
        let mut yard = Yard::new(
            shed(&Label::default(), false),
            reach,
            (1, truck()),
            1,
            move |shed, _, _| {
                if first {
                    assert!(remove::<Truck>(shed, "Bays", at(shed, "Bays")[1]).is_empty());
                }
                let mut truck = busy_truck(firings);
                truck.asked = Arc::default();
                let asked = Arc::clone(&truck.asked);
                let met = put(shed, "Bays", truck);
                counted.store(asked.load(Ordering::Relaxed), Ordering::Relaxed);
                met
            },
        );
        let landed = yard.fire().is_none();
        (count.load(Ordering::Relaxed), landed)
    };
    let (accepted, landed) = asked(vec![Reach::new("Bays").count(1).removes(1)], true, 0);
    assert!(landed && accepted > 0);
    let (refused, landed) = asked(removing("Shelf"), false, 2);
    assert!(!landed && refused <= accepted, "{refused} of {accepted}");
}

/// A token built round a stand-in is asked for no key as it is put: it fails
/// the firing as it lands, as in any output.
#[test]
fn a_put_of_a_stand_in_asks_no_key_and_fails_as_the_firing_lands() {
    let asked = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&asked);
    let mut b = NetBuilder::new();
    let bays = b.place_nested::<Net>("Bays");
    b.port(bays);
    b.key(bays, "places", move |net: &Net| {
        count.fetch_add(1, Ordering::Relaxed);
        net.places().count() as i64
    });
    let mut yard = Yard::new(
        b.build().expect("a shed"),
        vec![Reach::new("Bays")],
        (1, truck()),
        1,
        |shed, _, _| put(shed, "Bays", Net::stand_in()),
    );
    let failed = yard.fire().expect("a stand-in lands nowhere");
    assert!(yard.met().is_empty(), "the put itself is not refused");
    assert_eq!(failure(&failed).kind, FailureKind::Unplaced);
    assert_eq!(asked.load(Ordering::Relaxed), 0);
}
