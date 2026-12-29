//! A value as JSON, its reals that JSON has no number for among them.
//!
//! `serde_json` writes a `NaN` or an infinity as `null`, which reads back as
//! a value that is missing, or fails to read back at all. In a token such a
//! number is written as a text instead, `"NaN"`, `"Infinity"` or
//! `"-Infinity"` (`rules/nets-and-tokens.md` 8), which
//! [`strict`](crate::strict) reads as the number where a real is asked for. A
//! parameter is finite, so its value has no JSON form, and a save and
//! [`Command::to_json`](crate::Command::to_json) say so.
//!
//! The value is serialised once, as it always was. Only when that wrote a
//! `null` somewhere, which is the one place a non-finite number can hide,
//! is it walked again by [`Check`], a serializer that writes nothing and
//! tells each `NaN` and infinity with where it is.

use std::fmt;

use serde::Serialize;
use serde::ser::{self, Error as _};
use serde_json::Value;

/// The texts that stand for the reals JSON has no number for.
const TEXTS: [(&str, f64); 3] = [
    ("NaN", f64::NAN),
    ("Infinity", f64::INFINITY),
    ("-Infinity", f64::NEG_INFINITY),
];

/// The real that `text` stands for where a real is asked for; `None` for any
/// text but the three.
pub(crate) fn real_of(text: &str) -> Option<f64> {
    let mut texts = TEXTS.iter();
    texts.find_map(|(written, number)| (*written == text).then_some(*number))
}

/// The text that stands for `number`, `None` for a finite one.
pub(crate) fn text_of(number: f64) -> Option<&'static str> {
    if number.is_nan() {
        return Some("NaN");
    }
    let mut texts = TEXTS.iter();
    texts.find_map(|(text, written)| (*written == number).then_some(*text))
}

/// How many of the three texts `value` holds, whatever each is meant as.
pub(crate) fn texts_in(value: &Value) -> usize {
    match value {
        Value::String(text) => usize::from(real_of(text).is_some()),
        Value::Array(items) => items.iter().map(texts_in).sum(),
        Value::Object(entries) => entries.values().map(texts_in).sum(),
        Value::Null | Value::Bool(_) | Value::Number(_) => 0,
    }
}

/// The value as JSON, or why it has none: its own `Serialize` refused, or
/// it holds a `NaN` or an infinity, which the error names with where it is
/// (`weight`, `items[2]`, `a.b`).
pub(crate) fn to_finite_json<T: Serialize + ?Sized>(value: &T) -> Result<Value, serde_json::Error> {
    let json = serde_json::to_value(value)?;
    match not_finite(value, &json).first() {
        Some(found) => Err(serde_json::Error::custom(unwritable(found))),
        None => Ok(json),
    }
}

/// The value as JSON, each `NaN` and infinity in it as its text; and whether it
/// holds one. Or why its own `Serialize` refused.
pub(crate) fn with_texts<T: Serialize + ?Sized>(
    value: &T,
) -> Result<(Value, bool), serde_json::Error> {
    let mut json = serde_json::to_value(value)?;
    let found = not_finite(value, &json);
    for NotFinite { number, path } in &found {
        let mut steps = path.iter().rev();
        let there = steps.try_fold(&mut json, |held, step| match step {
            Segment::Field(name) => held.get_mut(name.as_str()),
            Segment::Index(at) => held.get_mut(*at),
        });
        if let Some(there) = there.filter(|there| there.is_null()) {
            *there = text_of(*number).expect("it is not finite").into();
        }
    }
    Ok((json, !found.is_empty()))
}

/// Each `NaN` and infinity in `value`, which `serde_json` wrote as `json`. A net
/// in it has its own form by then, and is not walked.
fn not_finite<T: Serialize + ?Sized>(value: &T, json: &Value) -> Vec<NotFinite> {
    if !holds_null(json) {
        return Vec::new();
    }
    let (found, _) = crate::template::nets_aside(|| value.serialize(Check));
    // Its own `Serialize` refuses as it did before, or not at all.
    found.unwrap_or_default()
}

/// Whether a `null` is anywhere in `value`.
fn holds_null(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Array(items) => items.iter().any(holds_null),
        Value::Object(entries) => entries.values().any(holds_null),
        Value::Bool(_) | Value::Number(_) | Value::String(_) => false,
    }
}

/// What a value is told, when it holds a number JSON has no way to write.
fn unwritable(NotFinite { number, path }: &NotFinite) -> String {
    if path.is_empty() {
        return format!("the value is {number}, a number JSON has no way to write");
    }
    let mut at = String::new();
    // The segments came up from the inside, so the outermost is last.
    for segment in path.iter().rev() {
        match segment {
            Segment::Field(name) if at.is_empty() => at.push_str(name),
            Segment::Field(name) => {
                at.push('.');
                at.push_str(name);
            }
            Segment::Index(index) => at.push_str(&format!("[{index}]")),
        }
    }
    format!("the value holds {number} at {at}, a number JSON has no way to write")
}

/// One step into a value: a field or a map's key, or a position.
#[derive(Debug)]
enum Segment {
    Field(String),
    Index(usize),
}

/// A `NaN` or an infinity in a value, with the way to it, innermost first.
#[derive(Debug)]
struct NotFinite {
    number: f64,
    path: Vec<Segment>,
}

/// Every one [`Check`] met.
type Found = Vec<NotFinite>;

/// `found`, one step further out.
fn at(mut found: Found, step: impl Fn() -> Segment) -> Found {
    for each in &mut found {
        each.path.push(step());
    }
    found
}

/// `found`, under a variant's name when there is one, as `serde_json`
/// writes a variant with data: `{"Variant": ...}`.
fn in_variant(found: Found, variant: Option<&'static str>) -> Found {
    match variant {
        Some(variant) => at(found, || Segment::Field(variant.to_owned())),
        None => found,
    }
}

/// The value's own `Serialize` refused: the first pass said so already.
#[derive(Debug)]
struct Refused;

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the value's Serialize refused")
    }
}

impl std::error::Error for Refused {}

impl ser::Error for Refused {
    fn custom<T: fmt::Display>(_: T) -> Refused {
        Refused
    }
}

/// A number, where JSON cannot write it.
fn unless_finite(number: f64) -> Result<Found, Refused> {
    let path = Vec::new();
    let found = (!number.is_finite()).then_some(NotFinite { number, path });
    Ok(found.into_iter().collect())
}

/// A serializer that writes nothing and tells each number JSON has no way to
/// write.
#[derive(Clone, Copy)]
struct Check;

/// A sequence, a tuple or a tuple variant, by position.
struct Elements {
    at: usize,
    variant: Option<&'static str>,
    found: Found,
}

impl Elements {
    fn new(variant: Option<&'static str>) -> Elements {
        Elements {
            at: 0,
            variant,
            found: Found::new(),
        }
    }

    fn element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Refused> {
        let index = self.at;
        self.at += 1;
        let found = at(value.serialize(Check)?, || Segment::Index(index));
        self.found.extend(in_variant(found, self.variant));
        Ok(())
    }
}

/// A struct or a struct variant, by field.
struct Fields {
    variant: Option<&'static str>,
    found: Found,
}

impl Fields {
    fn field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Refused> {
        let found = at(value.serialize(Check)?, || Segment::Field(key.to_owned()));
        self.found.extend(in_variant(found, self.variant));
        Ok(())
    }
}

/// A map, by key, the key written as JSON would write it.
struct Entries {
    key: String,
    found: Found,
}

impl ser::Serializer for Check {
    type Ok = Found;
    type Error = Refused;
    type SerializeSeq = Elements;
    type SerializeTuple = Elements;
    type SerializeTupleStruct = Elements;
    type SerializeTupleVariant = Elements;
    type SerializeMap = Entries;
    type SerializeStruct = Fields;
    type SerializeStructVariant = Fields;

    fn serialize_bool(self, _: bool) -> Result<Found, Refused> {
        Ok(Found::new())
    }
    fn serialize_i8(self, _: i8) -> Result<Found, Refused> {
        Ok(Found::new())
    }
    fn serialize_i16(self, _: i16) -> Result<Found, Refused> {
        Ok(Found::new())
    }
    fn serialize_i32(self, _: i32) -> Result<Found, Refused> {
        Ok(Found::new())
    }
    fn serialize_i64(self, _: i64) -> Result<Found, Refused> {
        Ok(Found::new())
    }
    fn serialize_i128(self, _: i128) -> Result<Found, Refused> {
        Ok(Found::new())
    }
    fn serialize_u8(self, _: u8) -> Result<Found, Refused> {
        Ok(Found::new())
    }
    fn serialize_u16(self, _: u16) -> Result<Found, Refused> {
        Ok(Found::new())
    }
    fn serialize_u32(self, _: u32) -> Result<Found, Refused> {
        Ok(Found::new())
    }
    fn serialize_u64(self, _: u64) -> Result<Found, Refused> {
        Ok(Found::new())
    }
    fn serialize_u128(self, _: u128) -> Result<Found, Refused> {
        Ok(Found::new())
    }
    fn serialize_f32(self, number: f32) -> Result<Found, Refused> {
        unless_finite(f64::from(number))
    }
    fn serialize_f64(self, number: f64) -> Result<Found, Refused> {
        unless_finite(number)
    }
    fn serialize_char(self, _: char) -> Result<Found, Refused> {
        Ok(Found::new())
    }
    fn serialize_str(self, _: &str) -> Result<Found, Refused> {
        Ok(Found::new())
    }
    fn serialize_bytes(self, _: &[u8]) -> Result<Found, Refused> {
        Ok(Found::new())
    }
    fn serialize_none(self) -> Result<Found, Refused> {
        Ok(Found::new())
    }
    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<Found, Refused> {
        value.serialize(Check)
    }
    fn serialize_unit(self) -> Result<Found, Refused> {
        Ok(Found::new())
    }
    fn serialize_unit_struct(self, _: &'static str) -> Result<Found, Refused> {
        Ok(Found::new())
    }
    fn serialize_unit_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
    ) -> Result<Found, Refused> {
        Ok(Found::new())
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        value: &T,
    ) -> Result<Found, Refused> {
        value.serialize(Check)
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<Found, Refused> {
        Ok(in_variant(value.serialize(Check)?, Some(variant)))
    }
    fn serialize_seq(self, _: Option<usize>) -> Result<Elements, Refused> {
        Ok(Elements::new(None))
    }
    fn serialize_tuple(self, _: usize) -> Result<Elements, Refused> {
        self.serialize_seq(None)
    }
    fn serialize_tuple_struct(self, _: &'static str, _: usize) -> Result<Elements, Refused> {
        self.serialize_seq(None)
    }
    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        _: usize,
    ) -> Result<Elements, Refused> {
        Ok(Elements::new(Some(variant)))
    }
    fn serialize_map(self, _: Option<usize>) -> Result<Entries, Refused> {
        Ok(Entries {
            key: String::new(),
            found: Found::new(),
        })
    }
    fn serialize_struct(self, _: &'static str, _: usize) -> Result<Fields, Refused> {
        Ok(Fields {
            variant: None,
            found: Found::new(),
        })
    }
    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        _: usize,
    ) -> Result<Fields, Refused> {
        Ok(Fields {
            variant: Some(variant),
            found: Found::new(),
        })
    }
}

impl ser::SerializeSeq for Elements {
    type Ok = Found;
    type Error = Refused;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Refused> {
        self.element(value)
    }
    fn end(self) -> Result<Found, Refused> {
        Ok(self.found)
    }
}

impl ser::SerializeTuple for Elements {
    type Ok = Found;
    type Error = Refused;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Refused> {
        self.element(value)
    }
    fn end(self) -> Result<Found, Refused> {
        Ok(self.found)
    }
}

impl ser::SerializeTupleStruct for Elements {
    type Ok = Found;
    type Error = Refused;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Refused> {
        self.element(value)
    }
    fn end(self) -> Result<Found, Refused> {
        Ok(self.found)
    }
}

impl ser::SerializeTupleVariant for Elements {
    type Ok = Found;
    type Error = Refused;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Refused> {
        self.element(value)
    }
    fn end(self) -> Result<Found, Refused> {
        Ok(self.found)
    }
}

impl ser::SerializeStruct for Fields {
    type Ok = Found;
    type Error = Refused;
    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Refused> {
        self.field(key, value)
    }
    fn end(self) -> Result<Found, Refused> {
        Ok(self.found)
    }
}

impl ser::SerializeStructVariant for Fields {
    type Ok = Found;
    type Error = Refused;
    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Refused> {
        self.field(key, value)
    }
    fn end(self) -> Result<Found, Refused> {
        Ok(self.found)
    }
}

impl ser::SerializeMap for Entries {
    type Ok = Found;
    type Error = Refused;
    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<(), Refused> {
        self.key = match serde_json::to_value(key) {
            Ok(Value::String(key)) => key,
            Ok(key) => key.to_string(),
            Err(_) => String::from("?"),
        };
        Ok(())
    }
    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Refused> {
        let key = std::mem::take(&mut self.key);
        let found = at(value.serialize(Check)?, || Segment::Field(key.clone()));
        self.found.extend(found);
        Ok(())
    }
    fn end(self) -> Result<Found, Refused> {
        Ok(self.found)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde::Serialize;
    use serde_json::json;

    use super::{to_finite_json, with_texts};

    #[derive(Serialize)]
    struct Parcel {
        weight: f64,
        sizes: Vec<f32>,
        note: Option<String>,
    }

    #[derive(Serialize)]
    enum Reading {
        Level(f64),
        Pair(f64, f64),
        Point { x: f64 },
    }

    fn refusal<T: Serialize>(value: &T) -> String {
        to_finite_json(value).expect_err("no JSON form").to_string()
    }

    #[test]
    fn a_finite_value_is_its_json_and_a_null_of_its_own_is_kept() {
        let parcel = Parcel {
            weight: 2.5,
            sizes: vec![1.0],
            note: None,
        };
        assert_eq!(
            to_finite_json(&parcel).unwrap(),
            json!({"weight": 2.5, "sizes": [1.0], "note": null})
        );
        assert_eq!(to_finite_json(&f64::MAX).unwrap(), json!(f64::MAX));
    }

    /// In a token each is its text, and every `null` stays that is none of them.
    #[test]
    fn each_nan_and_infinity_is_written_as_its_text() {
        let parcel = Parcel {
            weight: f64::NAN,
            sizes: vec![1.0, f32::NEG_INFINITY, f32::INFINITY],
            note: None,
        };
        let form = json!({"weight": "NaN", "sizes": [1.0, "-Infinity", "Infinity"], "note": null});
        assert_eq!(with_texts(&parcel).unwrap(), (form, true));
        let readings = [
            Reading::Level(f64::NAN),
            Reading::Pair(0.0, f64::NAN),
            Reading::Point { x: f64::INFINITY },
        ];
        let form = json!([{"Level": "NaN"}, {"Pair": [0.0, "NaN"]}, {"Point": {"x": "Infinity"}}]);
        assert_eq!(with_texts(&readings).unwrap(), (form, true));
        assert_eq!(with_texts(&None::<f64>).unwrap(), (json!(null), false));
        let by_number = BTreeMap::from([(7, Some(f64::NAN)), (8, None)]);
        let form = json!({"7": "NaN", "8": null});
        assert_eq!(with_texts(&by_number).unwrap(), (form, true));

        // A flattened field of the same name was written over the number.
        #[derive(Serialize)]
        struct Twice {
            weight: f64,
            #[serde(flatten)]
            rest: BTreeMap<&'static str, Option<f64>>,
        }
        let twice = Twice {
            weight: f64::NAN,
            rest: BTreeMap::from([("weight", Some(5.0)), ("depth", None)]),
        };
        let form = json!({"weight": 5.0, "depth": null});
        assert_eq!(with_texts(&twice).unwrap(), (form, true));
    }

    #[test]
    fn a_nan_or_an_infinity_has_no_finite_json_form_and_says_where() {
        assert_eq!(
            refusal(&f64::NAN),
            "the value is NaN, a number JSON has no way to write"
        );
        assert_eq!(
            refusal(&f32::INFINITY),
            "the value is inf, a number JSON has no way to write"
        );
        let parcel = Parcel {
            weight: 1.0,
            sizes: vec![1.0, f32::NEG_INFINITY],
            note: Some("fragile".into()),
        };
        assert_eq!(
            refusal(&parcel),
            "the value holds -inf at sizes[1], a number JSON has no way to write"
        );
        assert!(refusal(&Some(f64::NAN)).starts_with("the value is NaN"));
        assert!(refusal(&Reading::Level(f64::NAN)).contains(" at Level,"));
        assert!(refusal(&Reading::Pair(0.0, f64::NAN)).contains(" at Pair[1],"));
        assert!(refusal(&Reading::Point { x: f64::NAN }).contains(" at Point.x,"));
        let mut map = BTreeMap::new();
        map.insert("depth", vec![f64::INFINITY]);
        assert!(refusal(&map).contains(" at depth[0],"));
    }
}
