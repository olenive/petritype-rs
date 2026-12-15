//! Every key type, each giving its key the kind its table says, in the
//! order of the `key` calls.

use petritype::{KeyKind, KeyValue, NetBuilder};

#[derive(Debug, Clone)]
struct Reading {
    gauge: String,
    level: f64,
}

fn main() {
    let mut b = NetBuilder::new();
    let readings = b.place::<Reading>("Readings");
    b.key(readings, "gauge", |r: &Reading| r.gauge.clone());
    b.key(readings, "band", |r: &Reading| if r.level > 1.0 { "high" } else { "low" });
    b.key(readings, "i64", |r: &Reading| r.level as i64);
    b.key(readings, "i32", |r: &Reading| r.level as i32);
    b.key(readings, "i16", |r: &Reading| r.level as i16);
    b.key(readings, "i8", |r: &Reading| r.level as i8);
    b.key(readings, "u32", |r: &Reading| r.level as u32);
    b.key(readings, "u16", |r: &Reading| r.level as u16);
    b.key(readings, "u8", |r: &Reading| r.level as u8);
    b.key(readings, "high", |r: &Reading| r.level > 1.0);
    b.key(readings, "level", |r: &Reading| r.level);
    b.seed(readings, [Reading { gauge: "Boiler".to_owned(), level: 2.5 }]);
    let net = b.build().unwrap();

    let (_, info) = net.places().next().unwrap();
    use KeyKind::{Bool, Float, Int, Str};
    let kinds: Vec<KeyKind> = info.keys.iter().map(|key| key.kind).collect();
    assert_eq!(kinds, [Str, Str, Int, Int, Int, Int, Int, Int, Int, Bool, Float]);
    let (token, _) = net.tokens(readings.id()).next().unwrap();
    let keys = net.keys(readings.id(), token).unwrap();
    assert_eq!(keys.get("band"), Some(&KeyValue::from("high")));
    assert_eq!(keys.get("u8"), Some(&KeyValue::Int(2)));
    assert_eq!(keys.get("level"), Some(&KeyValue::Float(2.5)));
}
