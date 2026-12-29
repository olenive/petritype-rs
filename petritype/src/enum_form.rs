//! The words for a token of an enum given in a form that is none of its
//! variants' (`rules/from-outside.md` 11): `expected an object with one key,
//! "Sale" or "Refund", got {"amount": 5}`.
//!
//! serde writes a variant that holds something as an object with one key, the
//! variant's name, and one that holds nothing as its name alone. Its own words
//! for another form name no variant, or take the first field for one. A derived
//! `Deserialize` tells the library its variants' names, and, given a name alone,
//! which of them hold nothing, so the library asks it that and says the rest.
//! It is asked only of a place's own type, itself or in an `Option`: where an enum
//! stands inside a token, serde's words stand. An enum of another form, marked
//! `untagged` or given a `tag`, asks for none, and keeps serde's too.

use std::fmt::Display;

use serde::de::value::StrDeserializer;
use serde::de::{DeserializeOwned, Deserializer, Error, IntoDeserializer, Visitor};
use serde_json::Value;

/// `given`, kept to be told of, where a token of type `T` could be refused for
/// its form alone: a value that is no object under one of an enum's names.
pub(crate) fn may_be_in_no_form<T: DeserializeOwned>(given: &Value) -> Option<Value> {
    let (variants, _) = variants_of::<T>()?;
    let under_a_name = given.as_object().is_some_and(|fields| {
        let mut names = fields.keys();
        fields.len() == 1 && names.all(|name| variants.contains(&&**name))
    });
    (!under_a_name).then(|| given.clone())
}

/// The words for `given`, refused as a token of the enum `T`, where it is in the
/// form of none of its variants; `None` where another reason refused it, or where
/// no variant holds anything, whose names serde's words tell.
pub(crate) fn in_no_form<T: DeserializeOwned>(given: &Value) -> Option<String> {
    let (variants, optional) = variants_of::<T>()?;
    let named = match given {
        Value::Object(fields) if fields.len() == 1 => fields.keys().next().map(|key| (key, true)),
        Value::String(text) => Some((text, false)),
        _ => None,
    };
    if let Some((name, holds)) = named {
        match alone::<T>(name) {
            Err(Met::NoVariant) => {}
            Err(_) if !holds => {}
            // Of that variant, and refused for what it holds.
            _ => return None,
        }
    }
    let (alone, holding): (Vec<&str>, Vec<&str>) =
        (variants.iter().copied()).partition(|name| alone::<T>(name).is_ok());
    if holding.is_empty() {
        return None;
    }
    let mut forms = vec![format!("an object with one key, {}", either(&holding))];
    if !alone.is_empty() {
        forms.push(format!("the text {}", either(&alone)));
    }
    if optional {
        forms.push("null".to_owned());
    }
    Some(format!(
        "expected {}, got {}",
        forms.join(", or "),
        spaced(given)
    ))
}

/// `names`, at least one, in words: `"Sale", "Refund" or "Return"`.
fn either(names: &[&str]) -> String {
    let names: Vec<String> = names.iter().map(|name| format!("{name:?}")).collect();
    match &names[..] {
        [rest @ .., last] if !rest.is_empty() => format!("{} or {last}", rest.join(", ")),
        _ => names.concat(),
    }
}

/// `value` as JSON with a space after each colon and comma, as the Python
/// library writes a value in a sentence.
fn spaced(value: &Value) -> String {
    match value {
        Value::Array(items) => {
            let items: Vec<String> = items.iter().map(spaced).collect();
            format!("[{}]", items.join(", "))
        }
        Value::Object(fields) => {
            let fields: Vec<String> = (fields.iter())
                .map(|(name, value)| format!("{}: {}", Value::from(&**name), spaced(value)))
                .collect();
            format!("{{{}}}", fields.join(", "))
        }
        plain => plain.to_string(),
    }
}

/// The names of the variants of the enum `T`, in the order declared, and whether
/// it is one in an `Option`; `None` for any other type.
fn variants_of<T: DeserializeOwned>() -> Option<(&'static [&'static str], bool)> {
    match T::deserialize(Ask::default()) {
        Err(Met::Variants(names, optional)) => Some((names, optional)),
        _ => None,
    }
}

/// `T` read from the name `name` of a variant alone.
fn alone<T: DeserializeOwned>(name: &str) -> Result<T, Met> {
    let ask = Ask {
        name: Some(name),
        optional: false,
    };
    T::deserialize(ask)
}

/// What a type's `Deserialize` answered an [`Ask`].
#[derive(Debug)]
enum Met {
    /// An enum, of variants of these names; and whether it is in an `Option`.
    Variants(&'static [&'static str], bool),
    /// It has no variant of the name given.
    NoVariant,
    /// Anything else: it asks for no enum, or the variant named holds
    /// something.
    Else,
}

impl Display for Met {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("asked of its variants alone")
    }
}

impl std::error::Error for Met {}

impl Error for Met {
    fn custom<T: Display>(_: T) -> Met {
        Met::Else
    }

    fn unknown_variant(_: &str, _: &'static [&'static str]) -> Met {
        Met::NoVariant
    }
}

/// Asks a type for the names of its variants, or, given a `name`, to read the
/// variant of that name from the name alone.
#[derive(Default)]
struct Ask<'n> {
    name: Option<&'n str>,
    optional: bool,
}

impl<'de> Deserializer<'de> for Ask<'_> {
    type Error = Met;

    fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Met> {
        Err(Met::Else)
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Met> {
        visitor.visit_some(Ask {
            optional: true,
            ..self
        })
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        visitor: V,
    ) -> Result<V::Value, Met> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Met> {
        let Some(name) = self.name else {
            return Err(Met::Variants(variants, self.optional));
        };
        let name: StrDeserializer<'_, Met> = name.into_deserializer();
        visitor.visit_enum(name)
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf unit unit_struct seq tuple tuple_struct map struct
        identifier ignored_any
    }
}
