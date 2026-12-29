//! Tokens and parameters read from JSON strictly (PROTOCOL.md §6.4): serde's
//! derived reading, but for the two other forms it takes for its own, a list
//! for a struct, its fields by position, and an object of one key with
//! `null` for a variant that holds nothing, which is its name alone. serde
//! writes neither.
//!
//! What serde gathers up before it reads it, the content of an untagged or
//! an internally tagged enum and of a flattened field, it reads from its own
//! copy, and takes both forms there still.
//!
//! In a token the texts `"NaN"`, `"Infinity"` and `"-Infinity"` are read as
//! those numbers where a real is asked for ([`token_from_value`]), and nowhere
//! in a parameter, which is finite.

use serde::Serialize;
use serde::de::value::StringDeserializer;
use serde::de::{
    DeserializeOwned, DeserializeSeed, Deserializer, EnumAccess, Error as _, Expected, MapAccess,
    SeqAccess, Unexpected, VariantAccess, Visitor,
};
use serde_json::{Error, Map, Value, map};

use crate::json_form::{real_of, texts_in, with_texts};
use crate::template::nets_read_aside;

/// A `T` from `value`, as `serde_json::from_value` reads one, strictly.
///
/// Hidden: for the runner crate, which reads a `load`'s parameters by it.
///
/// # Errors
///
/// serde's error for a value that is no `T`.
#[doc(hidden)]
pub fn strictly_from_value<T: DeserializeOwned>(value: Value) -> Result<T, Error> {
    T::deserialize(Strict(value, Texts::Kept))
}

/// A token of type `T` from `value`, as [`strictly_from_value`] reads one, but
/// with the text of a `NaN` or an infinity read as that number where a real is
/// asked for.
///
/// Nothing asks for a real in what serde gathers up first, so where the token
/// does not read, it is read once more with each such text there given as the
/// number. That reading is taken only where none of the texts is lost by it, as
/// one would be that stands where any value may.
pub(crate) fn token_from_value<T: Serialize + DeserializeOwned>(value: Value) -> Result<T, Error> {
    let texts = texts_in(&value);
    if texts == 0 {
        return strictly_from_value(value);
    }
    let refused = match T::deserialize(Strict(value.clone(), Texts::AsReals)) {
        Ok(token) => return Ok(token),
        Err(refused) => refused,
    };
    let aside = || nets_read_aside().map_or(0, |read| read.texts);
    let before = aside();
    let Ok(token) = T::deserialize(Strict(value, Texts::GatheredToo)) else {
        return Err(refused);
    };
    // A net aside is written as nothing, and has said what its form held.
    let of_nets = aside() - before;
    match with_texts(&token) {
        Ok((again, _)) if texts_in(&again) + of_nets == texts => Ok(token),
        _ => Err(refused),
    }
}

/// How a text that may stand for a real is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Texts {
    /// As a text everywhere: in a parameter.
    Kept,
    /// As the number where a real is asked for.
    AsReals,
    /// So too where serde gathers up what stands there.
    GatheredToo,
}

/// A value read strictly, and everything in it.
struct Strict(Value, Texts);

/// Hands each of these to `serde_json`'s own reading of the value: none
/// reaches a struct or an enum inside it.
macro_rules! as_serde_json_does {
    ($($method:ident)*) => {
        $(
            fn $method<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
                self.0.$method(visitor)
            }
        )*
    };
}

impl Strict {
    /// The real its text stands for, where one is asked for.
    fn real(&self) -> Option<f64> {
        match &self.0 {
            Value::String(text) if self.1 != Texts::Kept => real_of(text),
            _ => None,
        }
    }
}

impl<'de> Deserializer<'de> for Strict {
    type Error = Error;

    as_serde_json_does! {
        deserialize_bool
        deserialize_i8 deserialize_i16 deserialize_i32 deserialize_i64 deserialize_i128
        deserialize_u8 deserialize_u16 deserialize_u32 deserialize_u64 deserialize_u128
        deserialize_char deserialize_str deserialize_string
        deserialize_bytes deserialize_byte_buf
        deserialize_unit deserialize_identifier deserialize_ignored_any
    }

    fn deserialize_f32<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self.real() {
            Some(number) => visitor.visit_f64(number),
            None => self.0.deserialize_f32(visitor),
        }
    }

    fn deserialize_f64<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self.real() {
            Some(number) => visitor.visit_f64(number),
            None => self.0.deserialize_f64(visitor),
        }
    }

    fn deserialize_unit_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Error> {
        self.0.deserialize_unit_struct(name, visitor)
    }

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        if self.1 == Texts::GatheredToo
            && let Some(number) = self.real()
        {
            return visitor.visit_f64(number);
        }
        match self.0 {
            Value::Array(items) => visit_list(items, self.1, visitor),
            Value::Object(fields) => visit_object(fields, self.1, visitor),
            other => other.deserialize_any(visitor),
        }
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self.0 {
            Value::Null => visitor.visit_none(),
            _ => visitor.visit_some(self),
        }
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Error> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self.0 {
            Value::Array(items) => visit_list(items, self.1, visitor),
            other => other.deserialize_seq(visitor),
        }
    }

    fn deserialize_tuple<V: Visitor<'de>>(
        self,
        _len: usize,
        visitor: V,
    ) -> Result<V::Value, Error> {
        self.deserialize_seq(visitor)
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _len: usize,
        visitor: V,
    ) -> Result<V::Value, Error> {
        self.deserialize_seq(visitor)
    }

    fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self.0 {
            Value::Object(fields) => visit_object(fields, self.1, visitor),
            other => other.deserialize_map(visitor),
        }
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        // A list among the others: refused as a map is asked for.
        self.deserialize_map(visitor)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        match self.0 {
            Value::Object(fields) if fields.len() == 1 => {
                let (variant, held) = fields.into_iter().next().expect("one field");
                visitor.visit_enum(Variant {
                    variant,
                    held: Strict(held, self.1),
                })
            }
            other => other.deserialize_enum(name, variants, visitor),
        }
    }
}

/// How many of a value's parts were left unread, as `serde_json` refuses
/// them.
struct Fewer(&'static str);

impl Expected for Fewer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "fewer elements in {}", self.0)
    }
}

fn visit_list<'de, V: Visitor<'de>>(
    items: Vec<Value>,
    texts: Texts,
    visitor: V,
) -> Result<V::Value, Error> {
    let count = items.len();
    let mut items = List(items.into_iter(), texts);
    let read = visitor.visit_seq(&mut items)?;
    if items.0.len() == 0 {
        Ok(read)
    } else {
        Err(Error::invalid_length(count, &Fewer("array")))
    }
}

fn visit_object<'de, V: Visitor<'de>>(
    fields: Map<String, Value>,
    texts: Texts,
    visitor: V,
) -> Result<V::Value, Error> {
    let count = fields.len();
    let mut fields = Object {
        fields: fields.into_iter(),
        texts,
        value: None,
    };
    let read = visitor.visit_map(&mut fields)?;
    if fields.fields.len() == 0 {
        Ok(read)
    } else {
        Err(Error::invalid_length(count, &Fewer("map")))
    }
}

struct List(std::vec::IntoIter<Value>, Texts);

impl<'de> SeqAccess<'de> for List {
    type Error = Error;

    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, Error> {
        self.0
            .next()
            .map(|item| seed.deserialize(Strict(item, self.1)))
            .transpose()
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.0.len())
    }
}

struct Object {
    fields: map::IntoIter,
    texts: Texts,
    /// The value of the key read last.
    value: Option<Value>,
}

impl<'de> MapAccess<'de> for Object {
    type Error = Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, Error> {
        let Some((key, value)) = self.fields.next() else {
            return Ok(None);
        };
        self.value = Some(value);
        Value::Object(Map::from_iter([(key, Value::Null)]))
            .deserialize_map(OneKey(seed))
            .map(Some)
    }

    fn next_value_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<T::Value, Error> {
        match self.value.take() {
            Some(value) => seed.deserialize(Strict(value, self.texts)),
            None => Err(Error::custom("value is missing")),
        }
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.fields.len())
    }
}

/// Reads an object's one key as `serde_json` does, whose reading of a key, a
/// number or a boolean spelt as one among them, it does not give out.
struct OneKey<K>(K);

impl<'de, K: DeserializeSeed<'de>> Visitor<'de> for OneKey<K> {
    type Value = K::Value;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a map of one key")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<K::Value, A::Error> {
        let key = map.next_key_seed(self.0)?;
        map.next_value::<serde::de::IgnoredAny>()?;
        key.ok_or_else(|| A::Error::custom("a map of one key"))
    }
}

/// An enum's variant written as an object of one key, its name, and what it
/// holds.
struct Variant {
    variant: String,
    held: Strict,
}

impl<'de> EnumAccess<'de> for Variant {
    type Error = Error;
    type Variant = Held;

    fn variant_seed<S: DeserializeSeed<'de>>(self, seed: S) -> Result<(S::Value, Held), Error> {
        let name = StringDeserializer::<Error>::new(self.variant);
        Ok((seed.deserialize(name)?, Held(self.held)))
    }
}

/// What a variant holds.
struct Held(Strict);

impl<'de> VariantAccess<'de> for Held {
    type Error = Error;

    fn unit_variant(self) -> Result<(), Error> {
        Err(Error::invalid_type(
            Unexpected::Map,
            &"the variant's name alone, a string",
        ))
    }

    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<T::Value, Error> {
        seed.deserialize(self.0)
    }

    fn tuple_variant<V: Visitor<'de>>(self, _len: usize, visitor: V) -> Result<V::Value, Error> {
        let Strict(held, texts) = self.0;
        match held {
            Value::Array(items) if items.is_empty() => visitor.visit_unit(),
            Value::Array(items) => visit_list(items, texts, visitor),
            held => Err(Error::invalid_type(unexpected(&held), &"tuple variant")),
        }
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        let Strict(held, texts) = self.0;
        match held {
            Value::Object(fields) => visit_object(fields, texts, visitor),
            held => Err(Error::invalid_type(unexpected(&held), &"struct variant")),
        }
    }
}

/// `value` as a refusal names what it was given.
fn unexpected(value: &Value) -> Unexpected<'_> {
    match value {
        Value::Null => Unexpected::Unit,
        Value::Bool(on) => Unexpected::Bool(*on),
        Value::Number(number) => match (number.as_u64(), number.as_i64(), number.as_f64()) {
            (Some(number), ..) => Unexpected::Unsigned(number),
            (_, Some(number), _) => Unexpected::Signed(number),
            (.., Some(number)) => Unexpected::Float(number),
            _ => Unexpected::Other("number"),
        },
        Value::String(text) => Unexpected::Str(text),
        Value::Array(_) => Unexpected::Seq,
        Value::Object(_) => Unexpected::Map,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fmt::Debug;
    use std::time::Duration;

    use serde::{Deserialize, Serialize};
    use serde_json::{from_value, json, to_value};

    use super::*;

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    struct Parcel {
        id: u32,
        deferrals: Option<u8>,
    }

    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
    enum Kind {
        Bus,
        Tram(u8),
        Ferry(u8, String),
        Train { cars: u8 },
    }

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    struct Marker;

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    struct Seats(u8);

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    struct Yard {
        parcels: Vec<Parcel>,
        by_number: BTreeMap<u16, Kind>,
        by_kind: BTreeMap<String, Option<Kind>>,
        pair: (Kind, Parcel),
        wait: Duration,
        marker: Marker,
        seats: Seats,
        weight: f64,
        letter: char,
    }

    fn yard() -> Yard {
        let parcel = |id| Parcel {
            id,
            deferrals: (id > 1).then_some(3),
        };
        Yard {
            parcels: vec![parcel(1), parcel(2)],
            by_number: BTreeMap::from([(7, Kind::Bus), (8, Kind::Train { cars: 4 })]),
            by_kind: BTreeMap::from([
                ("none".to_owned(), None),
                ("some".to_owned(), Some(Kind::Ferry(2, "Hen".to_owned()))),
            ]),
            pair: (Kind::Tram(9), parcel(3)),
            wait: Duration::from_millis(1500),
            marker: Marker,
            seats: Seats(12),
            weight: 2.0,
            letter: 'x',
        }
    }

    /// What serde writes is read as it always was.
    #[test]
    fn what_serde_writes_is_read_back() {
        let written = to_value(yard()).unwrap();
        assert_eq!(strictly_from_value::<Yard>(written).unwrap(), yard());
    }

    /// `value`, put where `at` points in a yard's JSON.
    fn yard_with(at: &str, value: Value) -> Value {
        let mut written = to_value(yard()).unwrap();
        *written.pointer_mut(at).expect("a place in the yard") = value;
        written
    }

    /// A list for a struct and an object for a bare variant, which serde
    /// takes, are refused wherever they stand.
    #[test]
    fn the_other_forms_serde_takes_are_refused_at_every_depth() {
        let bus = || json!({"Bus": null});
        for (at, value, words) in [
            (
                "/parcels/0",
                json!([1, 2]),
                "invalid type: sequence, expected struct Parcel",
            ),
            (
                "/pair/1",
                json!([1, 2]),
                "invalid type: sequence, expected struct Parcel",
            ),
            (
                "/wait",
                json!([1, 2]),
                "invalid type: sequence, expected struct Duration",
            ),
            (
                "/by_number/7",
                bus(),
                "invalid type: map, expected the variant's name alone",
            ),
            (
                "/by_kind/none",
                bus(),
                "invalid type: map, expected the variant's name alone",
            ),
            (
                "/pair/0",
                bus(),
                "invalid type: map, expected the variant's name alone",
            ),
        ] {
            let written = yard_with(at, value);
            from_value::<Yard>(written.clone()).expect("serde takes it");
            let refused = strictly_from_value::<Yard>(written).expect_err(at);
            assert!(refused.to_string().starts_with(words), "{at}: {refused}");
        }
    }

    /// Anything else is refused in `serde_json`'s own words.
    #[test]
    fn any_other_refusal_is_serde_json_s() {
        fn alike<T: DeserializeOwned + Debug>(value: Value) {
            let theirs = from_value::<T>(value.clone()).expect_err("no such value");
            let ours = strictly_from_value::<T>(value).expect_err("no such value");
            assert_eq!(ours.to_string(), theirs.to_string());
        }
        for (at, value) in [
            ("/parcels", json!({})),
            ("/parcels/0", json!("one")),
            ("/parcels/0", json!({"id": -1})),
            ("/parcels/0", json!({"id": "1"})),
            ("/parcels/0", json!({})),
            ("/by_number", json!({"seven": "Bus"})),
            ("/by_number", json!([])),
            ("/by_number/7", json!("Boat")),
            ("/by_number/7", json!({"Boat": 1})),
            ("/by_number/7", json!({"Tram": 1, "Bus": 2})),
            ("/by_number/7", json!({"Ferry": [1]})),
            ("/by_number/7", json!({"Ferry": []})),
            ("/by_number/7", json!({"Ferry": 1})),
            ("/by_number/7", json!({"Train": 1})),
            ("/by_number/7", json!({"Train": [4]})),
            ("/by_number/7", json!({"Train": null})),
            ("/by_number/7", json!("Tram")),
            ("/by_number/7", json!(4)),
            ("/pair", json!(["Bus"])),
            ("/pair", json!(["Bus", {"id": 1}, 3])),
            ("/marker", json!(1)),
            ("/seats", json!([1])),
            ("/weight", json!("2")),
            ("/letter", json!("xy")),
        ] {
            alike::<Yard>(yard_with(at, value));
        }
    }
}
