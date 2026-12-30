//! A parameter's value is always data that a save keeps and reads back as
//! itself (`rules/from-outside.md` 6), checked as the net is built and at
//! every set, by whichever way: so no save fails, or loses a value unseen,
//! because of a parameter. A refusal names the net, the parameter and why,
//! never the value.
//!
//! Without the `serde` feature nothing is saved or sent, so nothing is asked.

#[cfg(not(feature = "serde"))]
#[test]
fn without_the_feature_a_value_of_any_type_is_taken() {
    #[derive(Clone)]
    struct Live(fn(u32) -> u32);
    let mut b = petritype::NetBuilder::new();
    b.param("live", Live(|n| 2 * n));
    b.param("share", f64::NAN);
    let mut net = b.build().expect("a net");
    net.set_param("live", Live(|n| 3 * n)).expect("a value");
    net.apply(petritype::Command::set_param("share", f64::INFINITY))
        .expect("a value");
    assert_eq!(net.param::<Live>("live").map(|live| (live.0)(1)), Some(3));
}

#[cfg(feature = "serde")]
mod with_serde {
    use std::collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap, HashSet, VecDeque};
    use std::fmt::Debug;
    use std::net::{IpAddr, Ipv4Addr};
    use std::num::NonZeroU8;
    use std::path::PathBuf;
    use std::time::Duration;

    use petritype::control::Control;
    use petritype::serde_json::{Value, json};
    use petritype::{
        BuildError, Command, CommandError, Event, JsonCommand, Net, NetBuilder, NetError, Params,
        PressError, SystemTime, Templates,
    };
    use serde::de::DeserializeOwned;
    use serde::{Deserialize, Serialize};

    /// A type that may be a parameter's, to compare here.
    trait Data:
        Serialize + DeserializeOwned + Clone + Send + Sync + PartialEq + Debug + 'static
    {
    }
    impl<T: Serialize + DeserializeOwned + Clone + Send + Sync + PartialEq + Debug + 'static> Data
        for T
    {
    }

    /// Nets with one parameter `p`, built with `first`.
    fn with<T: Data>(first: T) -> Templates {
        let mut templates = Templates::new();
        templates.register("Shed", move |_: &Params| {
            let mut b = NetBuilder::new();
            b.param("p", first.clone());
            b.build()
        });
        templates
    }

    fn shed<T: Data>(first: T) -> (Templates, Net) {
        let templates = with(first);
        let net = templates.build("Shed", &Params::new()).expect("a net");
        (templates, net)
    }

    /// `value` is taken as a net is built and at a set, and a save, a restore
    /// and a duplicate each give it back.
    fn kept<T: Data>(first: T, value: T) {
        let (_, built) = shed(value.clone());
        assert_eq!(built.param::<T>("p"), Some(&value));
        let (templates, mut net) = shed(first);
        net.set_param("p", value.clone())
            .unwrap_or_else(|refused| panic!("{value:?}: {refused}"));
        let text = petritype::serde_json::to_string(&net).expect("a save");
        let saved: Value = petritype::serde_json::from_str(&text).expect("JSON");
        let restored = templates.restore(saved).expect("a restore");
        assert_eq!(restored.param::<T>("p"), Some(&value), "{text}");
        assert_eq!(net.duplicate().unwrap().param::<T>("p"), Some(&value));
    }

    /// `value` is refused as a net is built and at every set, for `why`, which
    /// nothing it says tells, and nothing changes.
    fn refused<T: Data>(first: T, value: T, why: &str) {
        let mut b = NetBuilder::new();
        b.param("p", value.clone());
        let id = format!("{:?}", b.id());
        match b.build() {
            Err(BuildError::ParamNotSerializable {
                net,
                name,
                why: told,
                ..
            }) => {
                assert_eq!((net, name.as_str(), told.as_str()), (id, "p", why));
            }
            other => panic!("{value:?} as a net is built: {other:?}"),
        }

        let (_, mut net) = shed(first.clone());
        net.record_events(true);
        let check = |refusal: NetError| match &refusal {
            NetError::ParamNotSerializable {
                net,
                name,
                why: told,
                also,
                ..
            } => {
                assert_eq!((net.as_str(), name.as_str()), ("Shed", "p"));
                assert_eq!(told, why);
                assert!(also.is_empty());
                assert!(
                    refusal.to_string().starts_with(&format!(
                        "parameter \"p\" cannot be saved: {why}. A parameter is data"
                    )),
                    "{refusal}"
                );
            }
            other => panic!("{value:?} at a set: {other:?}"),
        };
        check(net.set_param("p", value.clone()).unwrap_err());
        match net.apply(Command::set_param("p", value.clone())) {
            Err(CommandError::Net(refusal)) => check(refusal),
            other => panic!("{value:?} by a command: {other:?}"),
        }
        let mut b = NetBuilder::new();
        b.param("p", first.clone());
        let given = value.clone();
        b.control(Control::button("set", "Set", move |_, _| {
            Ok(Some(Command::set_param("p", given.clone())))
        }));
        match b
            .build()
            .unwrap()
            .press("set", petritype::control::Value::None)
        {
            Err(PressError::SetParam(NetError::ParamNotSerializable { why: told, .. })) => {
                assert_eq!(told, why);
            }
            other => panic!("{value:?} by a control: {other:?}"),
        }
        assert_eq!(net.param::<T>("p"), Some(&first), "nothing changed");
        assert_eq!((net.state_counter(), net.drain_events().count()), (0, 0));
    }

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    struct Oven {
        heat: f64,
        trays: Vec<Option<f64>>,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
    enum Shape {
        Round,
        Square(u8),
        Long { by: u16 },
    }

    const PLAIN: Duration = Duration::from_millis(1500);
    const EPOCH: SystemTime = SystemTime::UNIX_EPOCH;

    #[test]
    fn a_value_that_reads_back_as_itself_is_taken() {
        kept(false, true);
        kept(0_i64, i64::MIN);
        kept(0_u64, u64::MAX);
        kept(0_i128, -5);
        kept(0_u128, u128::from(u64::MAX));
        kept(0.0_f64, -0.0);
        kept(0.0_f64, f64::MIN_POSITIVE);
        kept(0.0_f32, 0.1);
        kept('a', 'é');
        kept(String::new(), "a \"quoted\"\n\u{0} line".to_owned());
        kept((), ());
        kept(None, Some(3_u8));
        kept(Some(3_u8), None);
        kept(vec![1_u8], vec![]);
        kept([0_u8; 3], [1, 2, 3]);
        kept((0_u8, String::new()), (1, "one".to_owned()));
        kept(vec![(0_u8, 0_u8)], vec![(1, 2), (3, 4)]);
        kept(VecDeque::from([1_u8]), VecDeque::from([3, 1, 2]));
        kept(BTreeSet::from([1_u8]), BTreeSet::from([3, 1, 2]));
        kept(Shape::Round, Shape::Long { by: 4 });
        kept(vec![Shape::Round], vec![Shape::Square(2), Shape::Round]);
        kept(
            Oven {
                heat: 1.0,
                trays: vec![],
            },
            Oven {
                heat: 220.5,
                trays: vec![None, Some(1.0)],
            },
        );
        kept(Ok::<u8, String>(1), Err("none".to_owned()));
        kept(NonZeroU8::MIN, NonZeroU8::MAX);
        kept(0..1_u8, 3..9);
        kept(PathBuf::new(), PathBuf::from("/a/b"));
        kept(IpAddr::V4(Ipv4Addr::LOCALHOST), "10.0.0.1".parse().unwrap());
        kept(Value::Null, json!({"a": [1, null, {"b": 0.5}]}));
    }

    /// JSON's keys are text, and a key that is a number, true or false, a
    /// character or a variant is read back from it.
    #[test]
    fn a_map_is_taken_where_its_keys_have_a_text() {
        kept(
            BTreeMap::from([("a".to_owned(), 1)]),
            BTreeMap::from([("b".to_owned(), 2)]),
        );
        kept(
            BTreeMap::from([(1_i32, 1)]),
            BTreeMap::from([(-2, 2), (10, 3)]),
        );
        kept(HashMap::from([(true, 1)]), HashMap::from([(false, 2)]));
        kept(HashMap::from([('a', 1)]), HashMap::from([('b', 2)]));
        kept(BTreeMap::from([(Shape::Round, 1)]), BTreeMap::new());
        refused(
            BTreeMap::new(),
            BTreeMap::from([((1_u8, 2_u8), 1_u8)]),
            "it is written into no JSON: key must be a string",
        );
        refused(
            BTreeMap::new(),
            BTreeMap::from([(Shape::Square(2), 1_u8)]),
            "it is written into no JSON: key must be a string",
        );
    }

    /// The elements of a set are written in no order, and read back in another.
    #[test]
    fn a_set_is_taken_whatever_order_its_elements_are_written_in() {
        for size in 0..60_u32 {
            kept(HashSet::new(), (0..size).collect::<HashSet<u32>>());
            let sets: HashMap<u32, HashSet<u32>> =
                (0..size % 7).map(|at| (at, (0..size).collect())).collect();
            kept(HashMap::new(), sets);
            let listed: Vec<HashSet<u32>> = vec![(0..size).collect(); 2];
            kept(vec![], listed);
        }
        let mut b = NetBuilder::new();
        b.param("p", BinaryHeap::from([3_u8, 9, 1, 4]));
        assert!(b.build().is_ok());
    }

    #[test]
    fn a_length_and_an_instant_are_taken_where_json_keeps_them_whole() {
        kept(PLAIN, Duration::ZERO);
        kept(PLAIN, Duration::from_nanos(1));
        kept(PLAIN, Duration::new(86_400, 123_456_789));
        kept(EPOCH, EPOCH + PLAIN);
        let another = "it is written as JSON and reads back as another value";
        refused(
            PLAIN,
            Duration::new(100_000_000, 1),
            &format!("{another} at nanos"),
        );
        refused(
            PLAIN,
            Duration::MAX,
            "it is written as JSON, a number, which does not read back as its type",
        );
        let finer = EPOCH + Duration::from_micros(1500);
        refused(EPOCH, finer, &format!("{another} at nanos_since_epoch"));
        refused(
            EPOCH,
            EPOCH - PLAIN,
            "it is written as JSON, a string, which does not read back as its type",
        );
        // Inside another type each is written as serde writes it, whole.
        kept(None, Some(Duration::new(100_000_000, 1)));
        kept(vec![EPOCH], vec![finer]);
    }

    /// An instant is on the steps of a net's clock, a whole millisecond
    /// (`rules/time.md` 5), whichever way it is given: as a value, or as
    /// its text with more than three digits after the second.
    #[test]
    fn an_instant_finer_than_a_millisecond_is_refused_whichever_way_it_comes() {
        let whole = EPOCH + PLAIN;
        let why = "it is written as JSON and reads back as another value at nanos_since_epoch";
        kept(EPOCH, whole);
        for finer in [1_000, 999_999] {
            refused(EPOCH, whole + Duration::from_nanos(finer), why);
        }

        let (templates, mut net) = shed(whole);
        let text = json!("1970-01-01T00:00:01.500250Z");
        let refused = net.apply_json(JsonCommand::SetParam {
            param: "p".into(),
            value: text.clone(),
        });
        assert!(
            matches!(&refused, Err(CommandError::InvalidParam { param, .. }) if param == "p"),
            "{refused:?}"
        );
        let mut form = net.to_json().expect("a save");
        assert_eq!(form["params"]["p"], "1970-01-01T00:00:01.500Z");
        form["params"]["p"] = text;
        let refused = templates.restore(form).expect_err("refused").to_string();
        assert!(
            refused.starts_with("template \"Shed\": parameter \"p\": value does not parse as"),
            "{refused}"
        );
        assert_eq!(
            net.param::<SystemTime>("p"),
            Some(&whole),
            "nothing changed"
        );
    }

    /// An instant or none is on the clock's steps too, and is written as an
    /// instant is, or as `null`.
    #[test]
    fn an_instant_that_may_be_none_is_held_to_a_whole_millisecond() {
        let whole = EPOCH + PLAIN;
        let why = "it is written as JSON and reads back as another value at nanos_since_epoch";
        kept(None, Some(whole));
        kept(Some(whole), None);
        for finer in [1_000, 999_999] {
            refused(Some(EPOCH), Some(whole + Duration::from_nanos(finer)), why);
        }

        let (templates, mut net) = shed(None::<SystemTime>);
        let mut form = net.to_json().expect("a save");
        assert_eq!(form["params"]["p"], Value::Null);
        let mut set = |value: Value| {
            net.apply_json(JsonCommand::SetParam {
                param: "p".into(),
                value,
            })
            .map(|_| net.param::<Option<SystemTime>>("p").copied())
        };
        assert_eq!(
            set(json!("1970-01-01T00:00:01.500Z")).expect("an instant"),
            Some(Some(whole))
        );
        for wrong in [
            json!("1970-01-01T00:00:01.500250Z"),
            json!(1.5),
            json!({"secs_since_epoch": 1, "nanos_since_epoch": 0}),
        ] {
            let refused = set(wrong);
            assert!(
                matches!(&refused, Err(CommandError::InvalidParam { param, .. }) if param == "p"),
                "{refused:?}"
            );
        }
        let saved = net.to_json().expect("a save");
        assert_eq!(saved["params"]["p"], "1970-01-01T00:00:01.500Z");
        assert_eq!(saved["built_with"]["p"], Value::Null);
        let restored = templates.restore(saved).expect("it loads");
        assert_eq!(restored.param("p"), Some(&Some(whole)));
        form["params"]["p"] = json!("1970-01-01T00:00:01.500250Z");
        assert!(templates.restore(form).is_err());
    }

    #[test]
    fn a_number_that_is_not_finite_is_refused_wherever_it_is() {
        let no_way = "a number JSON has no way to write";
        // `NaN` is equal to nothing, so none of these is compared.
        for bad in [f64::INFINITY, f64::NEG_INFINITY, f64::NAN] {
            let plain = format!("it is written into no JSON: the value is {bad}, {no_way}");
            refused(0.0_f64, bad, &plain);
            refused(None::<f64>, Some(bad), &plain);
            refused(
                Oven {
                    heat: 1.0,
                    trays: vec![],
                },
                Oven {
                    heat: 1.0,
                    trays: vec![None, Some(bad)],
                },
                &format!("it is written into no JSON: the value holds {bad} at trays[1], {no_way}"),
            );
        }
    }

    /// JSON has one `null` for a `None`, a `Some` of one and a `()`.
    #[test]
    fn a_value_that_reads_back_as_another_is_refused() {
        let another = "it is written as JSON and reads back as another value";
        refused(None::<Option<u8>>, Some(None), another);
        refused(None::<()>, Some(()), another);
        refused(
            vec![Some(Some(1_u8))],
            vec![Some(Some(1)), Some(None)],
            &format!("{another} at [1]"),
        );
    }

    /// A map keeps no order either, and the way to what is lost is told.
    #[test]
    fn what_reads_back_otherwise_is_found_wherever_it_is() {
        let shelf = |lost: u32| -> HashMap<String, Option<Option<u32>>> {
            (0..40)
                .map(|at| (format!("jar {at}"), Some((at != lost).then_some(at))))
                .collect()
        };
        refused(
            shelf(99),
            shelf(17),
            "it is written as JSON and reads back as another value at jar 17",
        );

        #[derive(Debug, Clone, PartialEq, Serialize)]
        struct Whole(f64);
        impl<'de> Deserialize<'de> for Whole {
            fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Whole, D::Error> {
                f64::deserialize(from).map(|read| Whole(read.round()))
            }
        }
        kept(Whole(1.0), Whole(2.0));
        refused(
            Whole(1.0),
            Whole(2.5),
            "it is written as JSON and reads back as another value",
        );
    }

    /// Serde's own words quote what it could not read, so a refusal leaves them
    /// to its source.
    #[test]
    fn a_refusal_never_tells_the_value() {
        #[derive(Debug, Clone, PartialEq, Serialize)]
        struct Code(String);
        impl<'de> Deserialize<'de> for Code {
            fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Code, D::Error> {
                let read = String::deserialize(from)?;
                match read.as_str() {
                    "open" => Ok(Code(read)),
                    "worn" => Ok(Code("open".to_owned())),
                    other => Err(serde::de::Error::custom(format!("no code {other}"))),
                }
            }
        }
        let code = |text: &str| Code(text.to_owned());
        kept(code("open"), code("open"));
        refused(
            code("open"),
            code("worn"),
            "it is written as JSON and reads back as another value",
        );
        let unread = "it is written as JSON, a string, which does not read back as its type";
        refused(code("open"), code("sesame"), unread);
        let refusal = shed(code("open"))
            .1
            .set_param("p", code("sesame"))
            .unwrap_err();
        assert!(!refusal.to_string().contains("sesame"));
        let cause = std::error::Error::source(&refusal).expect("what serde said");
        assert_eq!(cause.to_string(), "no code sesame");
    }

    /// A type's own refusal to be written is told in its words.
    #[test]
    fn a_type_that_refuses_to_be_written_is_refused() {
        #[derive(Debug, Clone, PartialEq, Deserialize)]
        struct Till {
            open: bool,
        }
        impl Serialize for Till {
            fn serialize<S: serde::Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
                match self.open {
                    true => Err(serde::ser::Error::custom("an open till is not written")),
                    false => std::collections::BTreeMap::from([("open", false)]).serialize(to),
                }
            }
        }
        kept(Till { open: false }, Till { open: false });
        refused(
            Till { open: false },
            Till { open: true },
            "it is written into no JSON: an open till is not written",
        );
    }

    /// What a type's `Serialize` leaves out is not seen to be lost, as its
    /// parameter need not be `PartialEq`.
    #[test]
    fn a_field_that_serde_skips_is_not_missed() {
        #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
        struct Half {
            told: u8,
            #[serde(skip)]
            untold: u8,
        }
        let (templates, mut net) = shed(Half { told: 1, untold: 1 });
        net.set_param("p", Half { told: 2, untold: 2 })
            .expect("taken");
        let restored = templates.restore(net.to_json().unwrap()).unwrap();
        assert_eq!(
            restored.param::<Half>("p"),
            Some(&Half { told: 2, untold: 0 })
        );
    }

    /// A value that comes as JSON is checked too: it may read as one that no
    /// save keeps.
    #[test]
    fn a_value_set_by_json_is_checked_as_any_other() {
        let (_, mut net) = shed(PLAIN);
        net.apply_json(JsonCommand::SetParam {
            param: "p".into(),
            value: json!(2.5),
        })
        .expect("a length");
        assert_eq!(
            net.param::<Duration>("p"),
            Some(&Duration::from_millis(2500))
        );

        #[derive(Debug, Clone, PartialEq, Serialize)]
        struct Share(f64);
        impl<'de> Deserialize<'de> for Share {
            fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Share, D::Error> {
                f64::deserialize(from).map(|parts| Share(1.0 / parts))
            }
        }
        let (_, mut net) = shed(Share(1.0));
        net.record_events(true);
        let refused = net.apply_json(JsonCommand::SetParam {
            param: "p".into(),
            value: json!(0.0),
        });
        assert!(
            matches!(
                &refused,
                Err(CommandError::Net(NetError::ParamNotSerializable { why, .. }))
                    if why.starts_with("it is written into no JSON: the value is inf")
            ),
            "{refused:?}"
        );
        assert_eq!(net.param::<Share>("p"), Some(&Share(1.0)));
        assert_eq!(net.drain_events().collect::<Vec<Event>>(), []);
    }

    /// One of another type is told for its type alone.
    #[test]
    fn a_value_of_another_type_is_not_asked_for_its_form() {
        let (_, mut net) = shed(1_u8);
        let refused = net.set_param("p", f64::NAN);
        assert!(
            matches!(refused, Err(NetError::ParamTypeMismatch { .. })),
            "{refused:?}"
        );
    }
}

/// Of two variants of an untagged enum with the same fields, the later comes back
/// as the earlier, and so is no value of a parameter where the two hold types of two
/// names.
#[cfg(feature = "serde")]
#[test]
fn a_variant_that_comes_back_as_another_of_the_same_fields_is_refused() {
    #[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
    struct Order {
        id: u32,
    }
    #[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
    struct Twin {
        id: u32,
    }
    #[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
    #[serde(untagged)]
    enum Slip {
        Order(Order),
        Twin(Twin),
    }
    let mut b = petritype::NetBuilder::new();
    b.param("slip", Slip::Order(Order { id: 1 }));
    let mut net = b.build().unwrap();
    let refused = net.set_param("slip", Slip::Twin(Twin { id: 1 }));
    let refused = refused
        .expect_err("it would come back an order")
        .to_string();
    assert!(refused.contains("reads back as another value"), "{refused}");
    net.set_param("slip", Slip::Order(Order { id: 2 })).unwrap();
}

/// A parameter of an enum of two structs with the same fields, alone or inside a
/// value, is written under the variant's name in a save, comes back as it was,
/// and is set and loaded in that form alone.
#[cfg(feature = "serde")]
#[test]
fn a_variant_is_written_under_its_name_and_read_only_so() {
    use petritype::serde_json::{Value, json};
    use petritype::{JsonCommand, Net, NetBuilder, Params, Templates};

    #[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
    struct Order {
        id: u32,
    }
    #[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
    struct Twin {
        id: u32,
    }
    #[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
    enum Slip {
        Order(Order),
        Twin(Twin),
    }
    #[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
    struct Deal {
        slips: Vec<Slip>,
        spare: Option<Slip>,
    }
    let mut templates = Templates::new();
    templates.register("Shed", |_: &Params| {
        let mut b = NetBuilder::new();
        b.param("slip", Slip::Order(Order { id: 1 }));
        b.param("spare", None::<Slip>);
        b.param(
            "deal",
            Deal {
                slips: Vec::new(),
                spare: None,
            },
        );
        b.build()
    });
    let mut net = templates.build("Shed", &Params::new()).unwrap();
    let (order, twin) = (Slip::Order(Order { id: 5 }), Slip::Twin(Twin { id: 5 }));
    let (named_order, named_twin) = (json!({"Order": {"id": 5}}), json!({"Twin": {"id": 5}}));
    let deal = Deal {
        slips: vec![order, twin.clone()],
        spare: Some(twin.clone()),
    };
    let written = json!({
        "slip": named_twin,
        "spare": named_twin,
        "deal": {"slips": [named_order, named_twin], "spare": named_twin},
    });
    for (param, value) in written.as_object().unwrap() {
        net.apply_json(JsonCommand::SetParam {
            param: param.clone(),
            value: value.clone(),
        })
        .unwrap_or_else(|refused| panic!("{param}: {refused}"));
    }
    let holds = |net: &Net| {
        assert_eq!(net.param::<Slip>("slip"), Some(&twin));
        assert_eq!(
            net.param::<Option<Slip>>("spare"),
            Some(&Some(twin.clone()))
        );
        assert_eq!(net.param::<Deal>("deal"), Some(&deal));
    };
    holds(&net);
    let form = net.to_json().expect("it saves");
    assert_eq!(form["params"], written);
    holds(&templates.restore(form.clone()).expect("it restores"));

    // Without the name it is refused at a set and in a load, and nothing changes.
    let bare = json!({"id": 6});
    for at in ["/slip", "/spare", "/deal/slips/1", "/deal/spare"] {
        let mut params: Value = written.clone();
        *params.pointer_mut(at).expect("a slip") = bare.clone();
        let param = at.split('/').nth(1).unwrap();
        let refused = net
            .apply_json(JsonCommand::SetParam {
                param: param.to_owned(),
                value: params[param].clone(),
            })
            .expect_err(at)
            .to_string();
        let told = "unknown variant `id`, expected `Order` or `Twin`";
        assert!(refused.contains(told), "{at}: {refused}");
        let mut given = form.clone();
        given["params"] = params;
        let refused = net.load_saved(&given).expect_err(at).to_string();
        assert!(refused.contains(told), "{at}: {refused}");
    }
    holds(&net);
}
