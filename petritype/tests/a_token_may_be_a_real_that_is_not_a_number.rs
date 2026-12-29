//! A NaN and the two infinities are tokens at a place of reals: a broken sensor
//! stops no net. JSON has no number for them, so in a save and on the wire each
//! is a text, `"NaN"`, `"Infinity"` or `"-Infinity"`, read back as the number
//! wherever a real is asked for, within a larger token too. Where a text may be
//! meant they are texts, and the number there is not saved
//! (`rules/nets-and-tokens.md` 8).
#![cfg(feature = "serde")]

use std::collections::BTreeMap;
use std::fmt::Debug;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use petritype::serde_json::{self, Value, json};
use petritype::{Command, Lent, Net, NetBuilder, NetError, Params, Query, TakeArc, Templates};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

const WRITTEN: [(&str, f64); 3] = [
    ("NaN", f64::NAN),
    ("Infinity", f64::INFINITY),
    ("-Infinity", f64::NEG_INFINITY),
];

/// Whether two reals are one, a NaN, which equals nothing, among them.
fn same(one: f64, other: f64) -> bool {
    one == other || (one.is_nan() && other.is_nan())
}

/// The template `Station`, whose one place `Shelf` holds `T`.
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

fn holding<T>(tokens: Vec<T>) -> Net
where
    T: Serialize + DeserializeOwned + Clone + Debug + Send + Sync + 'static,
{
    let mut net = stations::<T>().build("Station", &Params::new()).unwrap();
    let shelf = net.place_ref::<T>("Shelf").unwrap();
    for token in tokens {
        net.put(shelf, token);
    }
    net
}

fn tokens<T: Clone + Send + Sync + 'static>(net: &Net) -> Vec<T> {
    let shelf = net.place_ref::<T>("Shelf").unwrap();
    let tokens = net.tokens(shelf.id());
    tokens
        .map(|(token, _)| net.token::<T>(shelf.id(), token).expect("a token").clone())
        .collect()
}

/// `token` as a save writes it, the text of valid JSON read again.
fn written<T>(token: T) -> Value
where
    T: Serialize + DeserializeOwned + Clone + Debug + Send + Sync + 'static,
{
    let text = serde_json::to_string(&holding(vec![token])).expect("it is saved");
    let form: Value = serde_json::from_str(&text).expect("it is JSON");
    form["marking"]["Shelf"][0].clone()
}

/// `written` as a restore reads it.
fn read<T>(written: Value) -> Result<T, String>
where
    T: Serialize + DeserializeOwned + Clone + Debug + Send + Sync + 'static,
{
    let mut form = holding::<T>(Vec::new()).to_json().unwrap();
    form["marking"]["Shelf"] = json!([written]);
    let back = stations::<T>().restore(form);
    back.map(|net| tokens::<T>(&net).remove(0))
        .map_err(|refused| refused.to_string())
}

/// Why a save does not keep `token`.
fn unsaved<T>(token: T) -> String
where
    T: Serialize + DeserializeOwned + Clone + Debug + Send + Sync + 'static,
{
    let net = holding(vec![token]);
    match net.export_marking().expect_err("it is not saved") {
        NetError::CannotSerialize { source, .. } => source.to_string(),
        other => panic!("another refusal: {other}"),
    }
}

// ----- a token that is one --------------------------------------------------------

#[test]
fn a_firing_lands_one_and_a_save_writes_its_text() {
    for (text, number) in WRITTEN {
        let mut b = NetBuilder::new();
        let sensor = b.place::<f64>("Sensor");
        let read = b.place::<f64>("Read");
        b.serializable(sensor);
        b.serializable(read);
        b.seed(sensor, [1.5, number]);
        let read_out = b
            .transition(
                "Read out",
                (TakeArc::new(sensor).named("reading"),),
                (read.named("read"),),
                |reading: Lent<f64>| (*reading,),
            )
            .inline()
            .id();
        let mut net = b.build().unwrap();
        for _ in 0..2 {
            net.fire(read_out).unwrap();
        }
        let form = net.to_json().unwrap();
        assert_eq!(form["marking"]["Read"], json!([1.5, text]));
        net.load_saved(&form).expect("it is loaded");
        let again = net.to_json().unwrap();
        assert_eq!(again["marking"]["Read"], json!([1.5, text]));
    }
}

#[test]
fn every_way_back_gives_the_number() {
    for (text, number) in WRITTEN {
        let net = holding(vec![number, 2.0]);
        let form = net.to_json().unwrap();
        let restored = stations::<f64>().restore(form.clone()).unwrap();
        let mut loaded = holding(vec![7.0]);
        loaded.load_saved(&form).unwrap();
        let mut imported = holding(vec![7.0]);
        imported
            .import_marking(&net.export_marking().unwrap())
            .unwrap();
        for back in [restored, loaded, imported, net.duplicate().unwrap()] {
            let back = tokens::<f64>(&back);
            assert!(same(back[0], number) && back[1] == 2.0, "{text}: {back:?}");
        }
    }
}

/// Whatever its bits.
#[test]
fn every_nan_is_one() {
    for number in [-f64::NAN, f64::from_bits(0x7ff0_0000_0000_0001)] {
        assert_eq!(written(number), "NaN");
        assert_eq!(written(number as f32), "NaN");
    }
}

#[test]
fn a_real_of_32_bits_is_written_and_read_so_too() {
    for (text, number) in WRITTEN {
        assert_eq!(written(number as f32), text);
        assert!(same(read::<f32>(json!(text)).unwrap().into(), number));
    }
}

#[test]
fn a_query_and_a_look_at_a_token_give_the_text_and_a_command_carries_it() {
    for (text, number) in WRITTEN {
        let mut net = holding(vec![number]);
        let shelf = net.place_ref::<f64>("Shelf").unwrap();
        let (token, _) = net.tokens(shelf.id()).next().unwrap();
        assert_eq!(net.json(shelf.id(), token), Some(Ok(json!(text))));
        let taken = net.snapshot().unwrap();
        assert_eq!(taken.json(shelf.id(), token), Some(Ok(json!(text))));
        let found = net.query(&Query::new()).unwrap();
        assert_eq!(found[0].json, Some(Ok(json!(text))));

        let put = Command::put(shelf, number).to_json(&net).unwrap();
        let put = Command::from_json(&net, put).unwrap();
        net.apply(put).unwrap();
        assert!(same(tokens::<f64>(&net)[1], number));
    }
}

// ----- within a larger token ------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Metres(f64);

#[derive(Debug, Clone, Serialize, Deserialize)]
enum Shape {
    Level(f64),
    Pair(f64, String),
    Point { x: f32, name: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Survey {
    note: String,
    #[serde(rename = "class")]
    class_: f64,
    depth: Metres,
    offsets: Vec<Option<f64>>,
    by_name: BTreeMap<String, f64>,
    pair: (f64, String),
    shapes: Vec<Shape>,
    gone: Option<f64>,
}

#[test]
fn a_real_within_a_token_is_written_and_read_so_at_any_depth() {
    for (text, number) in WRITTEN {
        let survey = Survey {
            note: text.to_owned(),
            class_: number,
            depth: Metres(number),
            offsets: vec![Some(number), None, Some(1.0)],
            by_name: BTreeMap::from([("NaN".to_owned(), number), ("b".to_owned(), 2.0)]),
            pair: (number, text.to_owned()),
            shapes: vec![
                Shape::Level(number),
                Shape::Pair(number, text.to_owned()),
                Shape::Point {
                    x: number as f32,
                    name: text.to_owned(),
                },
            ],
            gone: None,
        };
        let form = json!({
            "note": text, "class": text, "depth": text, "offsets": [text, null, 1.0],
            "by_name": {"NaN": text, "b": 2.0}, "pair": [text, text],
            "shapes": [{"Level": text}, {"Pair": [text, text]},
                       {"Point": {"x": text, "name": text}}],
            "gone": null,
        });
        assert_eq!(written(survey), form);
        let back: Survey = read(form).unwrap();
        assert_eq!((&*back.note, &*back.pair.1), (text, text));
        let [
            Shape::Level(level),
            Shape::Pair(pair, said),
            Shape::Point { x, name },
        ] = &back.shapes[..]
        else {
            panic!("{back:?}")
        };
        assert_eq!((&**said, &**name), (text, text));
        let reals = [
            back.class_,
            back.depth.0,
            back.offsets[0].unwrap(),
            back.by_name["NaN"],
            back.pair.0,
            *level,
            *pair,
            f64::from(*x),
        ];
        assert!(reals.iter().all(|&real| same(real, number)), "{back:?}");
        assert_eq!((back.offsets[1], back.offsets[2]), (None, Some(1.0)));
        assert_eq!((back.by_name["b"], back.gone), (2.0, None));
    }
}

/// serde gathers up an untagged and an internally tagged enum and a flattened
/// field before it is asked for a real in one.
#[test]
fn a_real_in_an_untagged_a_tagged_and_a_flattened_part_is_read_too() {
    #[derive(Debug, Clone, Serialize, Deserialize)]
    #[serde(untagged)]
    enum Count {
        Whole(i64),
        Real(f64),
    }
    #[derive(Debug, Clone, Serialize, Deserialize)]
    #[serde(tag = "kind")]
    enum Probe {
        Dry { reading: f64 },
    }
    #[derive(Debug, Clone, Serialize, Deserialize)]
    struct Common {
        weight: f64,
    }
    #[derive(Debug, Clone, Serialize, Deserialize)]
    struct Parcel {
        #[serde(flatten)]
        common: Common,
        count: Count,
        probe: Probe,
    }
    for (text, number) in WRITTEN {
        let form = written(Parcel {
            common: Common { weight: number },
            count: Count::Real(number),
            probe: Probe::Dry { reading: number },
        });
        assert_eq!(
            form,
            json!({"weight": text, "count": text, "probe": {"kind": "Dry", "reading": text}})
        );
        let back: Parcel = read(form).unwrap();
        let (Count::Real(count), Probe::Dry { reading }) = (back.count, back.probe) else {
            panic!("another variant")
        };
        let reals = [back.common.weight, count, reading];
        assert!(reals.iter().all(|&real| same(real, number)), "{reals:?}");
        assert!(matches!(read(json!(3)), Ok(Count::Whole(3))));
    }
}

/// Read once more with its texts as numbers, such a part never loses one that
/// stands where any value may.
#[test]
fn a_text_beside_such_a_real_is_refused_rather_than_lost() {
    #[derive(Debug, Clone, Serialize, Deserialize)]
    struct Reading {
        value: f64,
    }
    #[derive(Debug, Clone, Serialize, Deserialize)]
    struct Loose {
        #[serde(flatten)]
        reading: Reading,
        note: Value,
        #[serde(flatten)]
        rest: BTreeMap<String, Value>,
    }
    let given = json!({"value": "NaN", "note": "dry", "more": "Infinity"});
    let refused = read::<Loose>(given).expect_err("the text would be lost");
    assert!(
        refused.contains("invalid type: string \"NaN\", expected f64"),
        "{refused}"
    );
    let kept: Loose = read(json!({"value": 1.0, "note": "NaN", "more": "NaN"})).unwrap();
    assert_eq!(
        (&kept.note, &kept.rest["more"]),
        (&json!("NaN"), &json!("NaN"))
    );
    let one: Loose = read(json!({"value": "NaN", "note": "dry"})).unwrap();
    assert!(one.reading.value.is_nan());
}

#[test]
fn a_token_that_carries_a_net_keeps_its_own_and_those_in_the_net_and_builds_none() {
    #[derive(Debug, Serialize, Deserialize)]
    struct Rover {
        speed: f64,
        log: Net,
    }
    impl petritype::Nested for Rover {
        fn nets(&self) -> Vec<(&str, &Net)> {
            vec![("log", &self.log)]
        }
        fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
            vec![("log", &mut self.log)]
        }
        fn duplicate(&self) -> Result<Self, NetError> {
            Ok(Rover {
                speed: self.speed,
                log: self.log.duplicate()?,
            })
        }
    }
    let built = Arc::new(AtomicU32::new(0));
    let counted = Arc::clone(&built);
    let mut templates = Templates::new();
    templates.register("Log", move |_: &Params| {
        counted.fetch_add(1, Ordering::SeqCst);
        let mut b = NetBuilder::new();
        b.exposed();
        let lines = b.place::<f64>("Lines");
        b.serializable(lines);
        b.build()
    });
    let field = |templates: &Templates| {
        let mut b = NetBuilder::new();
        b.exposed();
        b.templates(templates);
        let rovers = b.place_nested::<Rover>("Rovers");
        b.serializable(rovers);
        (b.build().unwrap(), rovers)
    };
    let (mut net, rovers) = field(&templates);
    let mut log = templates.build("Log", &Params::new()).unwrap();
    let lines = log.place_ref::<f64>("Lines").unwrap();
    log.put(lines, f64::INFINITY);
    let speed = f64::NAN;
    net.put(rovers, Rover { speed, log });
    let form = net.to_json().unwrap();
    assert_eq!(built.load(Ordering::SeqCst), 1, "a save asks no template");
    let rover = &form["marking"]["Rovers"][0];
    assert_eq!(rover["speed"], "NaN");
    assert_eq!(rover["log"]["marking"]["Lines"], json!(["Infinity"]));

    let (mut back, rovers) = field(&templates);
    back.load_saved(&form).unwrap();
    let (token, _) = back.tokens(rovers.id()).next().unwrap();
    let rover: &Rover = back.token(rovers.id(), token).unwrap();
    assert!(rover.speed.is_nan());
    let lines = rover.log.place_ref::<f64>("Lines").unwrap();
    let (line, _) = rover.log.tokens(lines.id()).next().unwrap();
    assert_eq!(rover.log.token(lines.id(), line), Some(&f64::INFINITY));
}

/// Beside a net whose own tokens hold one, a flattened real cannot be read back,
/// so such a token is not saved; beside any other net it is.
#[test]
fn a_flattened_real_beside_a_net_is_saved_only_where_it_reads_back() {
    #[derive(Debug, Serialize, Deserialize)]
    struct Speed {
        speed: f64,
    }
    #[derive(Debug, Serialize, Deserialize)]
    struct Rover {
        #[serde(flatten)]
        speed: Speed,
        log: Net,
    }
    impl petritype::Nested for Rover {
        fn nets(&self) -> Vec<(&str, &Net)> {
            vec![("log", &self.log)]
        }
        fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
            vec![("log", &mut self.log)]
        }
    }
    let field = || {
        let mut b = NetBuilder::new();
        b.exposed();
        b.templates(&stations::<f64>());
        let rovers = b.place_nested::<Rover>("Rovers");
        b.serializable(rovers);
        (b.build().unwrap(), rovers)
    };
    for (line, saved) in [(1.0, true), (f64::NAN, false)] {
        let (mut net, rovers) = field();
        let speed = Speed { speed: f64::NAN };
        let log = holding(vec![line]);
        net.put(rovers, Rover { speed, log });
        match net.to_json() {
            Err(refused) => {
                let why = "written as JSON, an object, which does not read back as its type";
                assert!(!saved && refused.to_string().contains(why), "{refused}");
            }
            Ok(form) => {
                assert!(saved, "{form}");
                let (mut back, rovers) = field();
                back.load_saved(&form).unwrap();
                let (token, _) = back.tokens(rovers.id()).next().unwrap();
                let rover: &Rover = back.token(rovers.id(), token).unwrap();
                assert!(rover.speed.speed.is_nan());
                assert_eq!(tokens::<f64>(&rover.log), [1.0]);
            }
        }
    }
}

// ----- where it is a text, or nothing at all --------------------------------------

#[test]
fn a_place_of_texts_keeps_the_text() {
    for (text, _) in WRITTEN {
        assert_eq!(written(text.to_owned()), text);
        assert_eq!(read::<String>(json!(text)).unwrap(), text);
    }
}

#[test]
fn no_other_text_and_no_other_type_reads_as_one() {
    for given in ["nan", "inf", "+Infinity", " NaN", "1.5"] {
        assert!(read::<f64>(json!(given)).is_err(), "{given}");
    }
    assert!(read::<i64>(json!("NaN")).is_err());
    assert!(read::<bool>(json!("Infinity")).is_err());
    assert!(read::<f64>(json!(null)).is_err());
}

/// One that is written before one that reads it as a text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
enum Loose {
    Real(f64),
    Text(String),
}

#[test]
fn where_a_text_may_be_meant_the_number_is_not_saved() {
    #[derive(Debug, Clone, Serialize, Deserialize)]
    struct Held {
        value: Loose,
    }
    for (text, number) in WRITTEN {
        assert_eq!(read::<Loose>(json!(text)), Ok(Loose::Text(text.to_owned())));
        assert_eq!(written(Loose::Text(text.to_owned())), text);
        assert_eq!(written(Loose::Real(1.5)), json!(1.5));
        let back = "which is read back as a text there";
        assert_eq!(
            unsaved(Loose::Real(number)),
            format!("its {number:?} would be written {text:?}, {back}")
                .replace("NaN would", "nan would")
        );
        let held = Held {
            value: Loose::Real(number),
        };
        let said = unsaved(held.clone());
        assert!(
            said.ends_with(&format!(" at \"value\" would be written {text:?}, {back}")),
            "{said}"
        );
        // Nor does a look at the token give it.
        let net = holding(vec![held]);
        let shelf = net.place_named("Shelf").unwrap();
        let (token, _) = net.tokens(shelf).next().unwrap();
        assert_eq!(net.json(shelf, token).unwrap().unwrap_err().message, said);
    }
}

/// What a designer writes for one is kept, and what only a designer's own type
/// refuses is refused.
#[test]
fn a_designer_s_own_way_with_one_is_kept() {
    #[derive(Debug, Clone, Serialize, Deserialize)]
    struct Gauge {
        #[serde(serialize_with = "or_missing", deserialize_with = "or_nan")]
        level: f64,
    }
    fn or_missing<S: serde::Serializer>(level: &f64, serializer: S) -> Result<S::Ok, S::Error> {
        match level.is_nan() {
            true => serializer.serialize_none(),
            false => serializer.serialize_some(level),
        }
    }
    fn or_nan<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<f64, D::Error> {
        Ok(Option::<f64>::deserialize(deserializer)?.unwrap_or(f64::NAN))
    }
    let level = f64::NAN;
    assert_eq!(written(Gauge { level }), json!({"level": null}));
    assert!(
        read::<Gauge>(json!({"level": null}))
            .unwrap()
            .level
            .is_nan()
    );

    #[derive(Debug, Clone, Serialize, Deserialize)]
    #[serde(try_from = "f64")]
    struct Finite(f64);
    impl TryFrom<f64> for Finite {
        type Error = String;
        fn try_from(real: f64) -> Result<Finite, String> {
            let finite = real.is_finite().then_some(Finite(real));
            finite.ok_or_else(|| "it is finite".to_owned())
        }
    }
    assert!(
        read::<Finite>(json!("NaN"))
            .unwrap_err()
            .contains("it is finite")
    );
}

#[test]
fn a_parameter_and_an_amount_stay_finite() {
    for (text, number) in WRITTEN {
        let vat = || {
            let mut b = NetBuilder::new();
            b.exposed();
            let water = b.quantitative_place::<f64>("Water");
            b.seed_amount(water, 1.0);
            b.param("rate", 1.0);
            b.build().unwrap()
        };
        let mut net = vat();
        let mut form = net.to_json().unwrap();
        form["marking"]["Water"] = json!(text);
        assert!(net.load_saved(&form).is_err());
        let mut form = vat().to_json().unwrap();
        form["params"]["rate"] = json!(text);
        let refused = net.load_saved(&form).unwrap_err().to_string();
        let given = format!("invalid type: string {text:?}, expected f64");
        assert!(refused.contains(&given), "as the text it is: {refused}");
        assert!(net.set_param("rate", number).is_err());
    }
}

/// Also where the real is held by a type of its own.
#[test]
fn a_number_held_by_a_type_that_reads_back_as_a_text_is_told_as_one() {
    #[derive(Debug, Clone, Serialize, Deserialize)]
    #[serde(untagged)]
    enum Reading {
        Depth(Metres),
        Said(String),
    }
    let net = holding(vec![Reading::Depth(Metres(f64::NAN))]);
    let shelf = net.place_named("Shelf").unwrap();
    let (token, _) = net.tokens(shelf).next().unwrap();
    assert_eq!(
        net.json(shelf, token).unwrap().unwrap_err().message,
        "its nan would be written \"NaN\", which is read back as a text there"
    );
}
