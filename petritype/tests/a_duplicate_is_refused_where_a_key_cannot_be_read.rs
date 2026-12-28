//! A duplicate in which a key of a token cannot be read is refused as a
//! restore of the original's save is (`rules/from-outside.md` 15): in the
//! net itself, in a subnet and in a net inside a token, with every reason
//! at once, in the restore's order and words, and the original as it was.
//!
//! A key fails in two ways: its function panics, or gives a number with a
//! fraction that is not finite.
#![cfg(feature = "serde")]

use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, catch_unwind};

use petritype::{
    BuildError, CommandError, KeyFault, KeyRefused, KeyValue, Launch, Lent, Net, NetBuilder,
    NetError, Params, PlaceRef, Query, Stepping, TakeArc, Templates,
};

thread_local! {
    static ASKED: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}

/// How many waited in each cabin a key was asked of, since the last look.
fn asked() -> Vec<usize> {
    ASKED.take()
}

/// Panics of three at the door, and is infinite of four.
fn at_the_door(cabin: &Net) -> f64 {
    let waiting = cabin.count(cabin.place_named("Door").expect("a door"));
    ASKED.with_borrow_mut(|asked| asked.push(waiting));
    assert!(waiting != 3, "3 at the door");
    if waiting == 4 {
        f64::INFINITY
    } else {
        waiting as f64
    }
}

fn at_the_berths_door(ferry: &Net) -> f64 {
    let berth = ferry.place_named("Berth").expect("a berth");
    let (cabin, _) = ferry.tokens(berth).next().expect("a cabin");
    at_the_door(ferry.nested(berth, cabin).expect("a cabin")[0].1)
}

/// A token that carries two nets.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct Van {
    ferry: Net,
    spare: Net,
}

impl petritype::Nested for Van {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![("ferry", &self.ferry), ("spare", &self.spare)]
    }
    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        vec![("ferry", &mut self.ferry), ("spare", &mut self.spare)]
    }
    fn duplicate(&self) -> Result<Self, NetError> {
        Ok(Van {
            ferry: self.ferry.duplicate()?,
            spare: self.spare.duplicate()?,
        })
    }
}

/// `b`'s net, which compares nothing it keeps: that check asks keys too.
fn unchecked(b: NetBuilder) -> Result<Net, BuildError> {
    let mut net = b.build()?;
    net.check_kept_answers(false);
    Ok(net)
}

/// One at the door; `Sit` waits for its launch.
fn cabin() -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    b.exposed();
    let door = b.place::<i64>("Door");
    let seats = b.place::<i64>("Seats");
    b.serializable(door);
    b.serializable(seats);
    b.seed(door, [1]);
    b.transition(
        "Sit",
        (TakeArc::new(door).named("person"),),
        (seats.named("person").passing_on("person"),),
        |person: Lent<i64>| (person.pass_on(),),
    )
    .waits_for_launch();
    unchecked(b)
}

fn nets_at(b: &mut NetBuilder, name: &str, nets: Vec<Net>) -> PlaceRef<Net> {
    let place = b.place_nested::<Net>(name);
    b.serializable(place);
    b.stepping(place, Stepping::Passive);
    b.seed(place, nets);
    place
}

fn ferry(templates: &Templates) -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    b.exposed();
    b.templates(templates);
    let berth = nets_at(&mut b, "Berth", vec![new(templates, "Cabin")]);
    b.key(berth, "waiting", at_the_door);
    unchecked(b)
}

/// A ferry at sea, one that is a subnet, two cabins on the quay, and a van
/// with two ferries.
fn harbour(templates: &Templates) -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    b.exposed();
    b.templates(templates);
    let sea = nets_at(&mut b, "Sea", vec![new(templates, "Ferry")]);
    b.key(sea, "waiting", at_the_berths_door);
    b.subnet_place("Dock", new(templates, "Ferry"));
    let cabins = vec![new(templates, "Cabin"), new(templates, "Cabin")];
    let quay = nets_at(&mut b, "Quay", cabins);
    b.key(quay, "waiting", at_the_door);
    let vans = b.place_nested::<Van>("Vans");
    b.serializable(vans);
    b.stepping(vans, Stepping::Passive);
    b.seed(
        vans,
        [Van {
            ferry: new(templates, "Ferry"),
            spare: new(templates, "Ferry"),
        }],
    );
    unchecked(b)
}

fn templates() -> Templates {
    let mut templates = Templates::new();
    templates.register("Cabin", |_: &Params| cabin());
    let inner = templates.clone();
    templates.register("Ferry", move |_: &Params| ferry(&inner));
    let inner = templates.clone();
    templates.register("Harbour", move |_: &Params| harbour(&inner));
    templates
}

fn new(templates: &Templates, name: &str) -> Net {
    templates.build(name, &Params::new()).expect("it builds")
}

/// A step down: into a subnet, or into a net of a token of a place, the
/// token and the net each by its position.
#[derive(Clone, Copy)]
enum Down {
    Subnet(&'static str),
    Token(&'static str, usize, usize),
}
use Down::{Subnet, Token};

/// Hands `f` the net `way` leads down to.
fn within<R>(net: &mut Net, way: &[Down], f: impl FnOnce(&mut Net) -> R) -> R {
    let Some((step, way)) = way.split_first() else {
        return f(net);
    };
    match *step {
        Subnet(name) => {
            let place = net.place_named(name).expect("declared");
            net.subnet_scope(place, |net| within(net, way, f))
        }
        Token(name, nth, member) => {
            let place = net.place_named(name).expect("declared");
            let (token, _) = net.tokens(place).nth(nth).expect("a token");
            net.nested_scope(place, token, |nets| within(nets[member].1, way, f))
        }
    }
    .expect("free")
}

const QUAY: &[Down] = &[Token("Quay", 0, 0)];
const QUAY_2: &[Down] = &[Token("Quay", 1, 0)];
const DOCK: &[Down] = &[Subnet("Dock"), Token("Berth", 0, 0)];
const SEA: &[Down] = &[Token("Sea", 0, 0), Token("Berth", 0, 0)];
const VAN: &[Down] = &[Token("Vans", 0, 0), Token("Berth", 0, 0)];
const VAN_SPARE: &[Down] = &[Token("Vans", 0, 1), Token("Berth", 0, 0)];

/// Puts `more` at the door of the cabin `way` leads to, whose key can then
/// not be read.
fn crowd(net: &mut Net, way: &[Down], more: &[i64]) {
    let caught = catch_unwind(AssertUnwindSafe(|| {
        within(net, way, |cabin| {
            let door = cabin.place_ref::<i64>("Door").expect("a door");
            cabin.extend(door, more.iter().copied());
        });
    }));
    let payload = caught.expect_err("the key fails");
    assert!(payload.is::<KeyRefused>());
}

/// Reserves a firing of `Sit` in the cabin `way` leads to.
fn reserve(net: &mut Net, way: &[Down]) {
    within(net, way, |cabin| {
        let sit = cabin.transition_named("Sit").expect("declared");
        let fired = cabin.fire_with(sit, Launch::default());
        assert!(fired.expect("it may").expect("one").is_reserved());
    });
}

/// What a restore of `net`'s save is refused for, in words.
fn restore_refused(net: &Net) -> String {
    let saved = net.to_json().expect("a save");
    templates().restore(saved).expect_err("refused").to_string()
}

/// What a duplicate of `net` is refused for: the template it was to be
/// built from again, and the refusal of the load.
fn duplicate_refused(net: &Net) -> (String, CommandError, String) {
    let refused = net.duplicate().expect_err("refused");
    let words = refused.to_string();
    let NetError::RebuildFailed { template, source } = refused else {
        panic!("{refused:?}");
    };
    let source = source.downcast::<CommandError>().expect("of the load");
    (template, *source, words)
}

/// A reason's kind, with what it names, after the subnet places it is told
/// within.
fn kind(reason: &NetError) -> String {
    match reason {
        NetError::CannotLoadSubnet { name, source, .. } => {
            let source = source.downcast_ref::<CommandError>();
            let Some(CommandError::Net(inner)) = source else {
                panic!("{reason:?}");
            };
            format!("{name} > {}", kind(inner))
        }
        NetError::InvalidToken { name, .. } => format!("InvalidToken {name}"),
        NetError::KeyRefused { refused, .. } => {
            assert!(refused.token.is_none(), "it never rested there");
            format!("KeyRefused {} {}", refused.name, refused.key)
        }
        other => panic!("no reason here: {other:?}"),
    }
}

fn kinds(refusal: &CommandError) -> Vec<String> {
    let CommandError::Net(first) = refusal else {
        panic!("{refusal:?}");
    };
    first.reasons().map(kind).collect()
}

const FAILED: &str = "cannot be read: its key function panicked: 3 at the door";

fn key(place: &str) -> String {
    format!("place {place:?} refuses a token whose key \"waiting\" {FAILED}")
}

fn token(place: &str, of: &str) -> String {
    let berth = key("Berth");
    format!("place {place:?}: token does not parse as {of}: template \"Ferry\": {berth}")
}

/// What `net` holds, at every depth, with what its reads give and how often
/// it changed.
fn seen(net: &Net) -> String {
    let ids: Vec<_> = net
        .places()
        .map(|(place, _)| tokens_of(net, place))
        .collect();
    let marking = net.export_marking().expect("a marking");
    let found = net.query(&Query::new()).expect("a query of all");
    format!(
        "{ids:?} {marking:?} {found:?} {} {:?}",
        net.state_counter(),
        net.counts()
    )
}

fn tokens_of(net: &Net, place: petritype::PlaceId) -> Vec<petritype::TokenId> {
    net.tokens(place).map(|(token, _)| token).collect()
}

/// Every place a key can fail, alone and with the others: the duplicate is
/// refused with the restore's reasons, in its order and its words.
#[test]
fn a_duplicate_is_refused_as_a_restore_is() {
    let van = std::any::type_name::<Van>();
    let net_type = std::any::type_name::<Net>();
    type Case = (&'static [&'static [Down]], Vec<&'static str>, Vec<String>);
    let cases: Vec<Case> = vec![
        (&[QUAY], vec!["KeyRefused Quay waiting"], vec![key("Quay")]),
        (
            &[QUAY, QUAY_2],
            vec!["KeyRefused Quay waiting"; 2],
            vec![key("Quay"); 2],
        ),
        (
            &[DOCK],
            vec!["Dock > KeyRefused Berth waiting"],
            vec![format!("in subnet place \"Dock\": {}", key("Berth"))],
        ),
        (
            &[SEA],
            vec!["InvalidToken Sea"],
            vec![token("Sea", net_type)],
        ),
        (&[VAN], vec!["InvalidToken Vans"], vec![token("Vans", van)]),
        (
            &[VAN, VAN_SPARE],
            vec!["InvalidToken Vans"],
            vec![token("Vans", van)],
        ),
        (
            &[QUAY, QUAY_2, DOCK, SEA, VAN, VAN_SPARE],
            vec![
                "InvalidToken Sea",
                "InvalidToken Vans",
                "Dock > KeyRefused Berth waiting",
                "KeyRefused Quay waiting",
                "KeyRefused Quay waiting",
            ],
            vec![
                token("Sea", net_type),
                token("Vans", van),
                format!("in subnet place \"Dock\": {}", key("Berth")),
                key("Quay"),
                key("Quay"),
            ],
        ),
    ];
    for (cabins, expected, words) in cases {
        let mut net = new(&templates(), "Harbour");
        for way in cabins {
            crowd(&mut net, way, &[2, 3]);
        }
        let (template, refusal, _) = duplicate_refused(&net);
        assert_eq!(template, "Harbour");
        assert_eq!(kinds(&refusal), expected);
        let words = words.join("; also, ");
        assert_eq!(refusal.message_naming(None, None), words);
        assert_eq!(
            restore_refused(&net),
            format!("template \"Harbour\": {words}")
        );
    }
}

/// The error keeps the key's own fields and how its function failed, and
/// says that the net could not be built again.
#[test]
fn each_way_a_key_fails_is_told_in_its_fields() {
    let ways = [
        (
            &[2, 3][..],
            KeyFault::Panicked("3 at the door".to_owned()),
            key("Quay"),
        ),
        (
            &[2, 3, 4][..],
            KeyFault::NotFinite(KeyValue::Float(f64::INFINITY)),
            "place \"Quay\" refuses a token whose key \"waiting\" is inf: a number with a fraction \
             is finite"
                .to_owned(),
        ),
    ];
    for (more, why, said) in ways {
        let mut net = new(&templates(), "Harbour");
        crowd(&mut net, QUAY, more);
        let (_, refusal, words) = duplicate_refused(&net);
        let CommandError::Net(NetError::KeyRefused { refused, also }) = &refusal else {
            panic!("{refusal:?}");
        };
        let quay = net.place_named("Quay").expect("declared");
        assert_eq!(
            (refused.place, refused.key, &refused.why, also.len()),
            (quay, "waiting", &why, 0)
        );
        assert_eq!(
            words,
            format!("the net could not be rebuilt from template \"Harbour\": {refusal}")
        );
        assert_eq!(
            restore_refused(&net),
            format!("template \"Harbour\": {refusal}")
        );
        assert_eq!(refusal.to_string(), said);
    }
}

/// Each key of one token that cannot be read is a reason of its own, in the
/// order declared.
#[test]
fn every_key_of_a_token_that_fails_is_told() {
    fn pier(templates: &Templates) -> Result<Net, BuildError> {
        let mut b = NetBuilder::new();
        b.exposed();
        b.templates(templates);
        let quay = nets_at(&mut b, "Quay", vec![new(templates, "Cabin")]);
        b.key(quay, "waiting", at_the_door);
        b.key(quay, "queue", at_the_door);
        unchecked(b)
    }
    let mut both = templates();
    let inner = both.clone();
    both.register("Pier", move |_: &Params| pier(&inner));
    let mut net = new(&both, "Pier");
    crowd(&mut net, QUAY, &[2, 3]);
    let (_, refusal, _) = duplicate_refused(&net);
    assert_eq!(
        kinds(&refusal),
        ["KeyRefused Quay waiting", "KeyRefused Quay queue"]
    );
    let saved = net.to_json().expect("a save");
    let restored = both.restore(saved).expect_err("refused").to_string();
    assert_eq!(restored, format!("template \"Pier\": {refusal}"));
}

/// A key that fails only once a firing is undone, as the duplicate undoes
/// it, refuses the duplicate as it does the restore.
#[test]
fn a_key_that_fails_only_with_a_firing_never_made_refuses_too() {
    for (way, expected) in [
        (QUAY, "KeyRefused Quay waiting"),
        (DOCK, "Dock > KeyRefused Berth waiting"),
        (SEA, "InvalidToken Sea"),
    ] {
        let mut net = new(&templates(), "Harbour");
        reserve(&mut net, way);
        within(&mut net, way, |cabin| {
            let door = cabin.place_ref::<i64>("Door").expect("a door");
            cabin.extend(door, [2, 3]);
        });
        let (_, refusal, _) = duplicate_refused(&net);
        assert_eq!(kinds(&refusal), [expected]);
        let words = refusal.message_naming(None, None);
        assert_eq!(
            restore_refused(&net),
            format!("template \"Harbour\": {words}")
        );
    }
}

/// A duplicate, refused or made, with a firing reserved in a net inside
/// the original, changes nothing there: its keys are asked again of the
/// duplicate alone, a later read asks none, and the firing stands.
#[test]
fn the_original_is_as_it_was() {
    for refused in [true, false] {
        let mut net = new(&templates(), "Harbour");
        reserve(&mut net, SEA);
        if refused {
            crowd(&mut net, SEA, &[2, 3, 4]);
        }
        let before = seen(&net);
        let inside = within(&mut net, SEA, |cabin| seen(cabin));
        asked();
        assert_eq!(net.duplicate().is_err(), refused);
        let waiting = if refused { 4 } else { 1 };
        assert!(asked().contains(&waiting), "the duplicate's own are asked");
        assert_eq!(seen(&net), before);
        assert_eq!(asked(), [0_usize; 0], "a read of the original asks nothing");
        within(&mut net, SEA, |cabin| {
            assert_eq!(seen(cabin), inside);
            assert_eq!(cabin.firings_reserved().len(), 1);
        });
        assert_eq!(asked(), [0_usize; 0], "nor does a look inside");
    }
}

/// A duplicate that is made has asked every key as it was made.
#[test]
fn a_later_read_of_a_duplicate_asks_nothing() {
    let mut net = new(&templates(), "Harbour");
    reserve(&mut net, SEA);
    let made = net.duplicate().expect("made");
    asked();
    let found = made.query(&Query::new().in_places([made.place_named("Sea").expect("declared")]));
    assert_eq!(found.expect("a query").len(), 1);
    assert_eq!(asked(), [0_usize; 0]);
}

/// A token duplicated by itself, by its own `duplicate` or by a snapshot
/// of the net that holds it, is refused for the net it carries.
#[test]
fn a_token_duplicated_alone_is_refused_for_the_net_it_carries() {
    for (way, place) in [(SEA, "Sea"), (VAN, "Vans"), (VAN_SPARE, "Vans")] {
        let mut net = new(&templates(), "Harbour");
        crowd(&mut net, way, &[2, 3]);
        let alone = format!(
            "the net could not be rebuilt from template \"Ferry\": {}",
            key("Berth")
        );
        let id = net.place_named(place).expect("declared");
        let (held, _) = net.tokens(id).next().expect("a token");
        if place == "Vans" {
            let van = net.token::<Van>(id, held).expect("a van");
            let refused = petritype::Nested::duplicate(van).expect_err("refused");
            assert_eq!(refused.to_string(), alone);
        }
        let Err(NetError::CannotDuplicate {
            name,
            token,
            source,
            ..
        }) = net.snapshot()
        else {
            panic!("the snapshot copies its nets");
        };
        assert_eq!((name.as_str(), token), (place, held));
        assert_eq!(source.to_string(), alone);
    }
}

/// A net beside the one whose key fails, or the cabin itself, whose own
/// keys can be read, is duplicated.
#[test]
fn a_net_beside_the_one_that_fails_is_duplicated() {
    let mut net = new(&templates(), "Harbour");
    crowd(&mut net, QUAY, &[2, 3]);
    let door = |net: &Net| net.count(net.place_named("Door").expect("a door"));
    within(&mut net, QUAY, |cabin| {
        assert_eq!(door(&cabin.duplicate().expect("made")), 3);
    });
    within(&mut net, &[Subnet("Dock")], |ferry| {
        let copy = ferry.duplicate().expect("made");
        assert_eq!(
            copy.export_marking().unwrap(),
            ferry.export_marking().unwrap()
        );
    });
}
