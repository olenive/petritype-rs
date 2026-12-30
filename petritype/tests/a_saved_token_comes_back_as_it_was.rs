//! A save keeps each token as it is or is refused (`rules/from-outside.md` 10):
//! a token whose JSON reads back as another, the first member of an untagged
//! enum that takes it say, is not saved.
#![cfg(feature = "serde")]

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Debug;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime};

use petritype::serde_json::{Value, json};
use petritype::{Command, CommandError, Net, NetBuilder, NetError, Params, Query, Templates};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

fn stations<T>() -> Templates
where
    T: Serialize + DeserializeOwned + Clone + Debug + Send + Sync + 'static,
{
    let mut templates = Templates::new();
    templates.register("Station", |_: &Params| {
        let mut b = NetBuilder::new();
        b.exposed();
        let shelf = b.place::<T>("Shelf");
        b.serializable(shelf);
        b.build()
    });
    templates
}

fn holding<T>(token: T) -> Net
where
    T: Serialize + DeserializeOwned + Clone + Debug + Send + Sync + 'static,
{
    let mut net = stations::<T>().build("Station", &Params::new()).unwrap();
    let shelf = net.place_ref::<T>("Shelf").unwrap();
    net.put(shelf, token);
    net
}

/// `token` saved, and what a restore of that gives; or why it is not saved.
fn there_and_back<T>(token: T) -> Result<(Value, T), String>
where
    T: Serialize + DeserializeOwned + Clone + Debug + Send + Sync + 'static,
{
    let net = holding(token);
    let marking = net.export_marking().map_err(|refused| match refused {
        NetError::CannotSerialize { source, .. } => source.to_string(),
        other => panic!("another refusal: {other}"),
    });
    marking?;
    let form = net.to_json().expect("a marking is saved with its net");
    let back = stations::<T>().restore(form.clone()).expect("it is read");
    let shelf = back.place_ref::<T>("Shelf").unwrap();
    let (token, _) = back.tokens(shelf.id()).next().unwrap();
    let token: T = back.token::<T>(shelf.id(), token).unwrap().clone();
    Ok((form["marking"]["Shelf"][0].clone(), token))
}

const ANOTHER: &str = "it is written as JSON and reads back as another value";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Order {
    id: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Refund {
    id: u32,
    why: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
enum OrderFirst {
    Order(Order),
    Refund(Refund),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
enum RefundFirst {
    Refund(Refund),
    Order(Order),
}

fn refund() -> Refund {
    Refund {
        id: 1,
        why: "torn".to_owned(),
    }
}

/// The JSON of a refund reads as an order, its reason passed over.
#[test]
fn a_member_an_earlier_one_would_be_read_for_is_not_saved() {
    assert_eq!(
        there_and_back(OrderFirst::Refund(refund())),
        Err(ANOTHER.to_owned())
    );
    let order = OrderFirst::Order(Order { id: 1 });
    assert_eq!(there_and_back(order.clone()), Ok((json!({"id": 1}), order)));
    for token in [
        RefundFirst::Refund(refund()),
        RefundFirst::Order(Order { id: 1 }),
    ] {
        assert_eq!(there_and_back(token.clone()).unwrap().1, token);
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
enum RealFirst {
    Real(f64),
    Whole(i64),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
enum WholeFirst {
    Whole(i64),
    Real(f64),
}

#[test]
fn a_whole_number_that_would_come_back_a_real_is_not_saved() {
    assert_eq!(there_and_back(RealFirst::Whole(1)), Err(ANOTHER.to_owned()));
    assert!(there_and_back(RealFirst::Real(1.0)).is_ok());
    for token in [
        WholeFirst::Whole(1),
        WholeFirst::Real(1.0),
        WholeFirst::Real(1.5),
    ] {
        assert_eq!(there_and_back(token.clone()).unwrap().1, token);
    }
}

/// Where the token differs is told.
#[test]
fn it_is_so_within_a_token_and_the_refusal_says_where() {
    let held = BTreeMap::from([(
        "counts".to_owned(),
        vec![RealFirst::Real(2.5), RealFirst::Whole(1)],
    )]);
    assert_eq!(there_and_back(held), Err(format!("{ANOTHER} at counts[1]")));
    assert_eq!(
        there_and_back(Some(None::<u32>)),
        Err(ANOTHER.to_owned()),
        "JSON has one null"
    );
    let net = holding(OrderFirst::Refund(refund()));
    let refused = net.to_json().unwrap_err().to_string();
    assert!(
        refused.contains("\"Shelf\"") && refused.contains(ANOTHER),
        "{refused}"
    );
}

/// A form that reads as nothing of its type is told with serde's reason.
#[test]
fn a_token_whose_json_does_not_read_back_is_not_saved() {
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    struct Renamed {
        #[serde(rename(serialize = "was"))]
        is: u32,
    }
    let refused = there_and_back(Renamed { is: 1 }).unwrap_err();
    assert_eq!(
        refused,
        "it is written as JSON, an object, which does not read back as its type: missing field `is`"
    );
}

/// What a type's `Serialize` does not tell is no part of what is kept, a set has
/// no order, and every value JSON holds comes back.
#[test]
fn what_was_saved_is_saved_still() {
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    struct Kept {
        set: HashSet<u32>,
        map: HashMap<u8, (char, f32)>,
        wait: Duration,
        at: SystemTime,
        nothing: Option<()>,
        zero: f64,
        far: u64,
        #[serde(skip)]
        seen: u32,
        #[serde(skip_serializing_if = "Option::is_none", default)]
        note: Option<String>,
        #[serde(flatten)]
        rest: BTreeMap<String, Value>,
    }
    let kept = Kept {
        set: (0..64).collect(),
        map: (0..64).map(|n| (n, ('x', f32::from(n) / 3.0))).collect(),
        wait: Duration::from_nanos(1_000_000_001),
        at: SystemTime::UNIX_EPOCH + Duration::from_nanos(7),
        nothing: None,
        zero: -0.0,
        far: u64::MAX,
        seen: 0,
        note: None,
        rest: BTreeMap::from([("more".to_owned(), json!({"a": [1, null, 1.5, -2]}))]),
    };
    for _ in 0..16 {
        assert_eq!(there_and_back(kept.clone()).unwrap().1, kept);
    }
    let seen = Kept {
        seen: 3,
        ..kept.clone()
    };
    assert_eq!(there_and_back(seen).unwrap().1, kept);
}

/// The nets a token carries are saved by themselves, so none is built to ask what
/// becomes of the rest, which a type that looks into its net as it is read may
/// not say.
#[test]
fn a_token_that_carries_a_net_is_asked_beside_it() {
    #[derive(Debug, Serialize, Deserialize)]
    struct Van {
        load: OrderFirst,
        cabin: Cabin,
    }
    /// Read only with a place `Seats`, as `looks` has it, without which it is
    /// refused, or panics.
    #[derive(Debug, Serialize)]
    struct Cabin {
        looks: Looks,
        net: Net,
    }
    #[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
    enum Looks {
        Never,
        Refuses,
        Panics,
    }
    impl<'de> Deserialize<'de> for Cabin {
        fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Cabin, D::Error> {
            #[derive(Deserialize)]
            struct Parts {
                looks: Looks,
                net: Net,
            }
            let Parts { looks, net } = Parts::deserialize(deserializer)?;
            let seats = net.place_named("Seats").is_some();
            match looks {
                Looks::Refuses if !seats => Err(serde::de::Error::custom("no seats")),
                Looks::Panics if !seats => panic!("no seats"),
                _ => Ok(Cabin { looks, net }),
            }
        }
    }
    impl petritype::Nested for Van {
        fn nets(&self) -> Vec<(&str, &Net)> {
            vec![("cabin", &self.cabin.net)]
        }
        fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
            vec![("cabin", &mut self.cabin.net)]
        }
    }
    let built = Arc::new(AtomicU32::new(0));
    let counted = Arc::clone(&built);
    let mut templates = Templates::new();
    templates.register("Cabin", move |_: &Params| {
        counted.fetch_add(1, Ordering::SeqCst);
        let mut b = NetBuilder::new();
        let seats = b.place::<u32>("Seats");
        b.serializable(seats);
        b.build()
    });
    let yard = || {
        let mut b = NetBuilder::new();
        b.exposed();
        b.templates(&templates);
        let vans = b.place_nested::<Van>("Vans");
        b.serializable(vans);
        (b.build().unwrap(), vans)
    };
    for (looks, load, saved) in [
        (Looks::Never, OrderFirst::Order(Order { id: 1 }), true),
        (Looks::Never, OrderFirst::Refund(refund()), false),
        // What cannot be asked is saved as before.
        (Looks::Refuses, OrderFirst::Order(Order { id: 1 }), true),
        (Looks::Panics, OrderFirst::Order(Order { id: 1 }), true),
    ] {
        let (mut net, vans) = yard();
        let inside = templates.build("Cabin", &Params::new()).unwrap();
        let cabin = Cabin { looks, net: inside };
        net.put(vans, Van { load, cabin });
        built.store(0, Ordering::SeqCst);
        let form = net.to_json();
        assert_eq!(built.load(Ordering::SeqCst), 0, "a save asks no template");
        match form {
            Err(refused) => {
                let refused = refused.to_string();
                assert!(
                    !saved && refused.contains(&format!("{ANOTHER} at load")),
                    "{refused}"
                );
            }
            Ok(form) => {
                assert!(saved, "{looks:?}: {form}");
                let (mut back, _) = yard();
                back.load_saved(&form).expect("it is loaded");
            }
        }
    }
}

/// No other way out gives such a token either: a look at it, in the net and in a
/// snapshot, a query and a command written as JSON each say that it has no JSON
/// form, in the words of the save.
#[test]
fn no_way_out_gives_a_token_that_would_be_read_as_another() {
    /// `token` by each way out: a look, a look at a snapshot, a query and a
    /// command.
    fn ways_out<T>(token: T) -> [Result<Value, String>; 4]
    where
        T: Serialize + DeserializeOwned + Clone + Debug + Send + Sync + 'static,
    {
        let net = holding(token.clone());
        let shelf = net.place_ref::<T>("Shelf").unwrap();
        let (id, _) = net.tokens(shelf.id()).next().unwrap();
        let looked = net.json(shelf.id(), id).expect("of a serializable place");
        let taken = net.snapshot().unwrap().json(shelf.id(), id).unwrap();
        let mut found = net.query(&Query::new()).unwrap();
        let found = found.swap_remove(0).json.expect("so marked");
        let put = Command::put(shelf, token).to_json(&net);
        [
            looked.map_err(|none| none.message),
            taken.map_err(|none| none.message),
            found.map_err(|none| none.message),
            put.map(|put| petritype::serde_json::to_value(put).unwrap()["tokens"][0].clone())
                .map_err(|refused| match refused {
                    CommandError::CannotEncodeToken { source, .. } => source.to_string(),
                    other => panic!("{other:?}"),
                }),
        ]
    }
    let refused = Err(ANOTHER.to_owned());
    for told in ways_out(OrderFirst::Refund(refund())) {
        assert_eq!(told, refused);
    }
    for told in ways_out(RealFirst::Whole(1)) {
        assert_eq!(told, refused);
    }
    for told in ways_out(OrderFirst::Order(Order { id: 1 })) {
        assert_eq!(told, Ok(json!({"id": 1})));
    }
}

/// A token whose JSON reads back as nothing is not read as another, so a reader
/// is given it still, though no save is; and one whose `Deserialize` panics.
#[test]
fn a_token_whose_json_reads_as_nothing_is_shown_still() {
    #[derive(Debug, Clone, Serialize)]
    struct Shown {
        is: u32,
    }
    impl<'de> Deserialize<'de> for Shown {
        fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Shown, D::Error> {
            let given = Value::deserialize(deserializer)?;
            assert!(given["is"] != 2, "no two");
            Err(serde::de::Error::custom("never read"))
        }
    }
    for is in [1, 2] {
        let net = holding(Shown { is });
        let shelf = net.place_named("Shelf").unwrap();
        let (id, _) = net.tokens(shelf).next().unwrap();
        assert_eq!(net.json(shelf, id), Some(Ok(json!({"is": is}))));
    }
}

// ----- two variants of the same fields --------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Twin {
    id: u32,
}

/// A place of an untagged enum tells its own variants apart, however each is
/// written: by a type of its own, by fields of its own, as one type for both, as
/// a plain value, and with nothing in it.
#[test]
fn a_variant_that_comes_back_as_another_of_the_same_fields_is_not_saved() {
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(untagged)]
    enum Slip {
        Order(Order),
        Twin(Twin),
        Again(Order),
        Bare { id: u32 },
        Count(u32),
        Other(u32),
        Nothing,
        Gone,
    }
    for (first, later) in [
        (Slip::Order(Order { id: 1 }), Slip::Twin(Twin { id: 1 })),
        (Slip::Order(Order { id: 1 }), Slip::Again(Order { id: 1 })),
        (Slip::Order(Order { id: 1 }), Slip::Bare { id: 1 }),
        (Slip::Count(1), Slip::Other(1)),
        (Slip::Nothing, Slip::Gone),
    ] {
        assert_eq!(there_and_back(first.clone()).unwrap().1, first);
        assert_eq!(there_and_back(later.clone()), Err(ANOTHER.to_owned()));
        let net = holding(later);
        let shelf = net.place_named("Shelf").unwrap();
        let (token, _) = net.tokens(shelf).next().unwrap();
        let none = net.json(shelf, token).expect("of a serializable place");
        assert_eq!(none.unwrap_err().message, ANOTHER, "nor given out");
    }
}

/// Inside a token two variants are told apart by the names of the types they hold,
/// and not where those are alike: the token is saved and comes back as the first.
#[test]
fn inside_a_token_two_variants_are_told_apart_by_the_types_they_hold() {
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(untagged)]
    enum Slip {
        Order(Order),
        Twin(Twin),
        Again(Order),
    }
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(untagged)]
    enum Bare {
        Order { id: u32 },
        Twin { id: u32 },
    }
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    struct Basket {
        slips: Vec<Slip>,
        bare: Option<Bare>,
    }
    let basket = |slip, bare| Basket {
        slips: vec![Slip::Order(Order { id: 1 }), slip],
        bare,
    };
    let sound = basket(Slip::Order(Order { id: 2 }), Some(Bare::Order { id: 3 }));
    assert_eq!(there_and_back(sound.clone()).unwrap().1, sound);
    assert_eq!(
        there_and_back(basket(Slip::Twin(Twin { id: 2 }), None)),
        Err(format!("{ANOTHER} at slips[1]"))
    );
    // What no save can see: recorded in dev-docs/LIBRARY_DIFFERENCES.md.
    let unseen = basket(Slip::Again(Order { id: 2 }), Some(Bare::Twin { id: 3 }));
    let (_, back) = there_and_back(unseen).unwrap();
    assert_eq!(back, sound);
}

/// An enum of two structs with the same fields, inside a token at any depth, is
/// written under its variant's name, comes back as the variant it was, and is read
/// in that form alone, as the Python library's class of several in a field.
#[test]
fn a_variant_inside_a_token_is_written_under_its_name_and_read_only_so() {
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    enum Slip {
        Order(Order),
        Twin(Twin),
    }
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    struct Basket {
        item: Slip,
        items: Vec<Slip>,
        spare: Option<Slip>,
        by_name: BTreeMap<String, Slip>,
        inner: Option<Box<Basket>>,
    }
    let (order, twin) = (Slip::Order(Order { id: 5 }), Slip::Twin(Twin { id: 5 }));
    let (named_order, named_twin) = (json!({"Order": {"id": 5}}), json!({"Twin": {"id": 5}}));
    for (item, other, named, named_other) in [
        (&order, &twin, &named_order, &named_twin),
        (&twin, &order, &named_twin, &named_order),
    ] {
        let basket = |inner| Basket {
            item: item.clone(),
            items: vec![other.clone(), item.clone()],
            spare: Some(item.clone()),
            by_name: BTreeMap::from([("a".to_owned(), other.clone())]),
            inner,
        };
        let token = basket(Some(Box::new(basket(None))));
        let form = |inner| {
            json!({
                "item": named,
                "items": [named_other, named],
                "spare": named,
                "by_name": {"a": named_other},
                "inner": inner,
            })
        };
        let written = form(form(json!(null)));
        assert_eq!(
            there_and_back(token.clone()),
            Ok((written.clone(), token.clone()))
        );
        // The JSON a query and a look give out.
        let mut net = holding(token);
        let shelf = net.place_named("Shelf").unwrap();
        let (id, _) = net.tokens(shelf).next().unwrap();
        assert_eq!(net.json(shelf, id), Some(Ok(written.clone())));

        // Without its name, at each depth, it is refused, and nothing changes.
        let bare = json!({"id": 5});
        for at in [
            "/item",
            "/items/1",
            "/spare",
            "/by_name/a",
            "/inner/item",
            "/inner/items/0",
        ] {
            let mut given = written.clone();
            *given.pointer_mut(at).expect("a slip") = bare.clone();
            let command = petritype::JsonCommand::Extend {
                place: "Shelf".to_owned(),
                tokens: vec![given.clone()],
            };
            let refused = net.apply_json(command).expect_err(at);
            assert!(
                matches!(&refused, CommandError::Net(NetError::InvalidToken { source, .. })
                    if source.to_string() == "unknown variant `id`, expected `Order` or `Twin`"),
                "{at}: {refused}"
            );
            let mut marking = net.export_marking().unwrap();
            marking.insert("Shelf", vec![given]);
            let refused = net.import_marking(&marking).expect_err(at);
            assert!(
                matches!(refused, CommandError::Net(NetError::InvalidToken { .. })),
                "{at}: {refused}"
            );
        }
        assert_eq!(net.count(shelf), 1);
    }
}
