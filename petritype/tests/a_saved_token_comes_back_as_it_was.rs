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
use petritype::{Net, NetBuilder, NetError, Params, Templates};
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
