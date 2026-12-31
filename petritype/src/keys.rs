//! Token keys and queries (DESIGN §8.3); filters are in [`crate::filter`].
//!
//! A place may declare **keys**: named attributes of its tokens, each derived
//! from a token's value by a function the net's author writes
//! ([`NetBuilder::key`](crate::NetBuilder::key)). A habitat holding
//! species declares `species`, `class` and `diet`, and then "every bird" is
//! a question about keys the tokens carry, which the net can answer:
//!
//! - [`Net::keys`] reads one token's keys, as its place keeps them;
//! - [`Net::query`] finds every token a [`Query`] keeps, each as a
//!   [`Match`] with its place, id, keys, label and (for a serializable
//!   place) JSON, in place order and then token order;
//! - [`Net::distinct_values`] lists the values one key takes, in order of
//!   first appearance: what a viewer builds its tabs from.
//!
//! A token's keys are worked out once, as it lands in its place, and kept
//! beside it while it rests there or a firing holds it: every read of them
//! asks no key function. They are worked out again when the token is
//! [replaced](Net::replace), and when a net it carries changes, at any
//! depth (`rules/nets-and-tokens.md` 9); where they cannot be then, the
//! token rests without keys until a later change gives it lawful ones
//! (rule 12). The net keeps an **index** from
//! each key's values to the tokens holding them, updated wherever a token
//! enters a place, leaves one or changes in it, so that a query costs about
//! as much as what it finds rather than a scan of the marking. A
//! [`Snapshot`](crate::Snapshot) answers the same three questions by
//! scanning, having no index of its own; it copies the keys kept.

use std::any::{Any, TypeId};
use std::borrow::Borrow;
use std::fmt;
use std::sync::Arc;

use crate::error::NetError;
use crate::filter::{Filter, Query, resolve};
use crate::ids::{PlaceId, TokenId};
use crate::net::Net;
use crate::net_keys::NetKey;
use crate::param::ParamSlot;
use crate::place::PlaceSlot;
use crate::quantity_place::check_holds_tokens;

// ----- values and keys --------------------------------------------------------

/// The value of one key: a string, a whole number, true or false, or a
/// number with a fraction, and nothing else.
///
/// Values compare by variant and then by value, so `Int(1)`, `Str("1")`,
/// `Bool(true)` and `Float(1.0)` are four different values, as they are
/// different JSON values on the wire (PROTOCOL.md §13.1). With the `serde`
/// feature a value is written and read *untagged*, as the bare JSON string,
/// integer, boolean or number it is; a number with a fraction or an
/// exponent reads as a `Float`.
///
/// ```
/// use petritype::KeyValue;
///
/// assert_eq!(KeyValue::from("Bird"), KeyValue::Str("Bird".to_owned()));
/// assert_ne!(KeyValue::from(1), KeyValue::from("1"));
/// assert_ne!(KeyValue::from(1), KeyValue::from(true));
/// assert_ne!(KeyValue::from(1), KeyValue::from(1.0));
/// assert_eq!(KeyValue::from(true).to_string(), "true");
/// assert_eq!(KeyValue::from(-0.0), KeyValue::from(0.0));
/// ```
///
/// A `Float` is finite in every token's keys: a key function that gives one
/// that is not is refused where the token would land
/// ([`KeyRefused`](crate::KeyRefused)). Equality, hashing and order are
/// written by hand so that the key index can hold one: `-0.0` and `0.0`
/// are one value, and every `NaN` one value, which no token's key is. A
/// key with a fraction is compared by order only; a filter that asks one
/// for equality is refused
/// ([`FilterRefusal::EqualityOnFraction`](crate::FilterRefusal::EqualityOnFraction)).
///
/// The order (`Ord`) is total but arbitrary across variants (every string
/// before every integer before every boolean before every fraction) and
/// exists so that values can be sorted and kept in ordered sets. Within a
/// variant it is the values' order. [`Net::distinct_values`] lists values
/// in order of first appearance, not in this order.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(untagged))]
pub enum KeyValue {
    /// A string, such as a name or an enum variant written as its name.
    Str(String),
    /// A whole number.
    Int(i64),
    /// A flag.
    Bool(bool),
    /// A number with a fraction, finite.
    Float(f64),
}

/// What a key is: one of the four kinds of [`KeyValue`], read off the type
/// its function returns ([`KeyType`]). A reader finds it beside the key's
/// name, in [`PlaceInfo::keys`](crate::PlaceInfo::keys).
///
/// With the `serde` feature it is `Serialize` and `Deserialize` as
/// `"string"`, `"whole"`, `"boolean"` or `"real"`, the protocol's words for
/// them, so that a reader of the wire need not map them itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum KeyKind {
    /// A string: [`KeyValue::Str`].
    #[cfg_attr(feature = "serde", serde(rename = "string"))]
    Str,
    /// A whole number: [`KeyValue::Int`].
    #[cfg_attr(feature = "serde", serde(rename = "whole"))]
    Int,
    /// True or false: [`KeyValue::Bool`].
    #[cfg_attr(feature = "serde", serde(rename = "boolean"))]
    Bool,
    /// A number with a fraction, finite: [`KeyValue::Float`]. Compared by
    /// order only.
    #[cfg_attr(feature = "serde", serde(rename = "real"))]
    Float,
}

/// One key a place declares: its name, its kind, and whether it may be
/// absent, as [`PlaceInfo::keys`](crate::PlaceInfo::keys) lists them in
/// declaration order.
///
/// With the `serde` feature it is `Serialize` as the protocol writes a key,
/// `{"name": "table", "kind": "whole"}`, with `"optional": true` added for
/// a key that may be absent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[non_exhaustive]
pub struct KeyInfo {
    /// The key's name, unique among its place's keys.
    pub name: &'static str,
    /// What its values are.
    pub kind: KeyKind,
    /// Whether a token may have no value for it: a key function that
    /// returns an `Option`.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "std::ops::Not::not"))]
    pub optional: bool,
}

impl fmt::Display for KeyKind {
    /// The kind in words, for a message: "a string", "a whole number",
    /// "true or false", "a number with a fraction".
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            KeyKind::Str => "a string",
            KeyKind::Int => "a whole number",
            KeyKind::Bool => "true or false",
            KeyKind::Float => "a number with a fraction",
        })
    }
}

impl KeyValue {
    /// Which of the four kinds this value is.
    pub fn kind(&self) -> KeyKind {
        match self {
            KeyValue::Str(_) => KeyKind::Str,
            KeyValue::Int(_) => KeyKind::Int,
            KeyValue::Bool(_) => KeyKind::Bool,
            KeyValue::Float(_) => KeyKind::Float,
        }
    }

    /// The variant's place in the order across variants.
    fn rank(&self) -> u8 {
        match self {
            KeyValue::Str(_) => 0,
            KeyValue::Int(_) => 1,
            KeyValue::Bool(_) => 2,
            KeyValue::Float(_) => 3,
        }
    }
}

/// How `real` stands to the whole number `whole`, both as the numbers they
/// are: `None` for a `NaN`. A whole number past 2^53 is not rounded to an
/// `f64` first, so 2^53 is below 2^53 + 1.
pub(crate) fn compare_whole(real: f64, whole: i64) -> Option<std::cmp::Ordering> {
    // A real that differs from the one nearest to `whole` stands to `whole`
    // as it does to that one. The nearest is a whole number itself.
    let to_nearest = real.partial_cmp(&(whole as f64))?;
    Some(to_nearest.then_with(|| (real as i128).cmp(&i128::from(whole))))
}

/// The value a fraction is compared, hashed and ordered as: `-0.0` as
/// `0.0`, and every `NaN` as one, so that the three agree.
fn settled(value: f64) -> f64 {
    if value == 0.0 {
        0.0
    } else if value.is_nan() {
        f64::NAN
    } else {
        value
    }
}

impl PartialEq for KeyValue {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == std::cmp::Ordering::Equal
    }
}

impl Eq for KeyValue {}

impl std::hash::Hash for KeyValue {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.rank().hash(state);
        match self {
            KeyValue::Str(value) => value.hash(state),
            KeyValue::Int(value) => value.hash(state),
            KeyValue::Bool(value) => value.hash(state),
            KeyValue::Float(value) => settled(*value).to_bits().hash(state),
        }
    }
}

impl PartialOrd for KeyValue {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for KeyValue {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        match (self, other) {
            (KeyValue::Str(a), KeyValue::Str(b)) => a.cmp(b),
            (KeyValue::Int(a), KeyValue::Int(b)) => a.cmp(b),
            (KeyValue::Bool(a), KeyValue::Bool(b)) => a.cmp(b),
            (KeyValue::Float(a), KeyValue::Float(b)) => settled(*a).total_cmp(&settled(*b)),
            _ => self.rank().cmp(&other.rank()),
        }
    }
}

impl From<&str> for KeyValue {
    fn from(value: &str) -> Self {
        KeyValue::Str(value.to_owned())
    }
}

impl From<String> for KeyValue {
    fn from(value: String) -> Self {
        KeyValue::Str(value)
    }
}

impl From<i64> for KeyValue {
    fn from(value: i64) -> Self {
        KeyValue::Int(value)
    }
}

/// The whole number types a key may be, beside `i64`, each a whole number
/// without loss, so that a literal such as `7` stands for one.
macro_rules! whole_numbers {
    ($($t:ty),*) => {$(
        impl From<$t> for KeyValue {
            fn from(value: $t) -> Self {
                KeyValue::Int(i64::from(value))
            }
        }
    )*};
}

whole_numbers!(i32, i16, i8, u32, u16, u8);

impl From<bool> for KeyValue {
    fn from(value: bool) -> Self {
        KeyValue::Bool(value)
    }
}

impl From<f64> for KeyValue {
    fn from(value: f64) -> Self {
        KeyValue::Float(value)
    }
}

/// The value alone, as a tab or a label shows it: a string without quotes, a
/// number, `true` or `false`. `Str("1")`, `Int(1)` and `Float(1.0)`
/// therefore print alike; `Debug` tells them apart.
impl fmt::Display for KeyValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KeyValue::Str(value) => f.write_str(value),
            KeyValue::Int(value) => fmt::Display::fmt(value, f),
            KeyValue::Bool(value) => fmt::Display::fmt(value, f),
            KeyValue::Float(value) => fmt::Display::fmt(value, f),
        }
    }
}

/// One token's keys: each key its place declares, by name, with the value
/// the key function gave, in the order the keys were declared.
///
/// Returned by value from [`Net::keys`] and carried by every [`Match`], a
/// copy of the values the place keeps beside the token, so there is nothing
/// to borrow. A token of a place that declares no keys has none, and its
/// `Keys` is empty.
///
/// ```
/// use petritype::{KeyValue, Keys};
///
/// let keys: Keys = [("species", KeyValue::from("Robin")), ("class", "Bird".into())]
///     .into_iter()
///     .collect();
/// assert_eq!(keys.get("class"), Some(&KeyValue::from("Bird")));
/// assert_eq!(keys.get("diet"), None);
/// assert_eq!(keys.names().collect::<Vec<_>>(), ["species", "class"]);
/// ```
///
/// With the `serde` feature it is `Serialize` as a JSON object, `{"species":
/// "Robin", "class": "Bird"}`, written in declaration order: the `keys` of a
/// token entry on the wire (PROTOCOL.md §13.1).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Keys {
    entries: Vec<(&'static str, KeyValue)>,
}

impl Keys {
    /// The value of the key with this name, or `None` if the token's place
    /// declares no such key.
    pub fn get(&self, name: &str) -> Option<&KeyValue> {
        self.entries
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value)
    }

    /// Every key with its value, in declaration order.
    pub fn iter(&self) -> impl Iterator<Item = (&'static str, &KeyValue)> {
        self.entries.iter().map(|(name, value)| (*name, value))
    }

    /// The key names, in declaration order, as the place's
    /// [`keys`](crate::PlaceInfo::keys) name them.
    pub fn names(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.entries.iter().map(|(name, _)| *name)
    }

    /// These and each of the library's keys that `shown` says a state shows, as
    /// `value`, a token of the place `meta` describes, has it.
    pub(crate) fn with_net_keys(
        mut self,
        shown: ShownNetKeys,
        meta: &crate::place::PlaceMeta,
        value: &dyn Any,
    ) -> Keys {
        for key in shown.keys() {
            let found = key.value_of(meta, value);
            let found = found.map(|value| (key.name(), KeyValue::Bool(value)));
            self.entries.extend(found);
        }
        self
    }

    /// How many keys there are.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether there are none: the token's place declares no keys.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Which of the library's keys a state of a net shows at a place: those that an
/// arc of that net filters on there.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ShownNetKeys {
    pub(crate) quiescent: bool,
    pub(crate) completed: bool,
}

impl ShownNetKeys {
    pub(crate) fn keys(self) -> impl Iterator<Item = NetKey> {
        NetKey::ALL.into_iter().filter(move |key| match key {
            NetKey::Quiescent => self.quiescent,
            NetKey::Completed => self.completed,
        })
    }

    pub(crate) fn is_none(self) -> bool {
        self.keys().next().is_none()
    }
}

/// What a state of a net lists and shows at a place where an arc of it filters on
/// one of the library's keys.
#[derive(Debug, Clone)]
pub(crate) struct ShowsNetKeys {
    /// The keys the place declares, and then those.
    pub(crate) listed: Arc<[KeyInfo]>,
    pub(crate) which: ShownNetKeys,
}

/// Collects `(name, value)` pairs in order, for a test or a reader that has
/// keys of its own to check a [`Filter`] against.
impl FromIterator<(&'static str, KeyValue)> for Keys {
    fn from_iter<I: IntoIterator<Item = (&'static str, KeyValue)>>(pairs: I) -> Self {
        Keys {
            entries: pairs.into_iter().collect(),
        }
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for Keys {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(Some(self.entries.len()))?;
        for (name, value) in &self.entries {
            map.serialize_entry(name, value)?;
        }
        map.end()
    }
}

/// What can be a key: a type whose values are one [`KeyKind`] of key,
/// which is read off the type of a key function
/// ([`NetBuilder::key`](crate::NetBuilder::key)).
///
/// Sealed. The key types are those that turn into a key value without
/// loss, and show as what they are:
///
/// | type | kind |
/// |---|---|
/// | `String`, `&'static str` | [`KeyKind::Str`] |
/// | `i64`, `i32`, `i16`, `i8`, `u32`, `u16`, `u8` | [`KeyKind::Int`] |
/// | `bool` | [`KeyKind::Bool`] |
/// | `f64` | [`KeyKind::Float`], finite where its token lands |
///
/// An `Option` of any of these is a key that may be absent, of the kind of
/// what it holds: [`KeyInfo::optional`] says so, `None` leaves the key off
/// the token's [`Keys`], and a missing key is equal to nothing and has no
/// order, so [`Filter::not_equal`] and [`Filter::absent`] are the standard
/// filters that accept such a token. Any other key always has a value. An
/// `Option` of an `Option` is not a key type. Nor is `u64` or `usize`,
/// which an `i64` cannot always hold, or `f32`, whose `0.1` is
/// `0.10000000149011612` as an `f64`: convert one in the function, with
/// `i64::try_from` or `f64::from`, saying what to do with what does not
/// fit. A function cannot return a `&str` borrowed from the token, since a
/// key outlives the call that read it: return an owned `String`.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a key type",
    label = "a key function returns a string, a whole number, true or false, or a number with a \
             fraction, or an `Option` of one for a key that may be absent",
    note = "a key type is `String` or `&'static str`; `i64`, `i32`, `i16`, `i8`, `u32`, `u16` or \
            `u8`; `bool`; or `f64`; or an `Option` of one of these"
)]
pub trait KeyType: crate::sealed::KeyTypeSealed {}

macro_rules! key_types {
    ($($t:ty => $kind:ident, |$v:ident| $into:expr;)*) => {
        $(
            impl crate::sealed::KeyTypeSealed for $t {
                const KIND: KeyKind = KeyKind::$kind;
                const OPTIONAL: bool = false;

                fn into_key(self) -> Option<KeyValue> {
                    let $v = self;
                    Some($into)
                }
            }

            impl crate::sealed::KeyTypeSealed for Option<$t> {
                const KIND: KeyKind = KeyKind::$kind;
                const OPTIONAL: bool = true;

                fn into_key(self) -> Option<KeyValue> {
                    self.and_then(crate::sealed::KeyTypeSealed::into_key)
                }
            }

            // Not recommended, so that a type that is not a key type is told
            // the note's plain list of them rather than rustc's own, which
            // spells a type by a path that depends on the crates around it.
            #[diagnostic::do_not_recommend]
            impl KeyType for $t {}

            #[diagnostic::do_not_recommend]
            impl KeyType for Option<$t> {}
        )*

        /// The key type, or `Option` of one, whose `TypeId` this is, erased;
        /// `None` for any other type. Written from the same list as the
        /// [`KeyType`] impls, so that the two cannot disagree.
        pub(crate) fn erased_key_type(type_id: TypeId) -> Option<ErasedKeyType> {
            $(
                if type_id == TypeId::of::<$t>() {
                    return Some(ErasedKeyType::of::<$t>());
                }
                if type_id == TypeId::of::<Option<$t>>() {
                    return Some(ErasedKeyType::of::<Option<$t>>());
                }
            )*
            None
        }
    };
}

key_types! {
    String => Str, |v| KeyValue::Str(v);
    &'static str => Str, |v| KeyValue::Str(v.to_owned());
    i64 => Int, |v| KeyValue::Int(v);
    i32 => Int, |v| KeyValue::Int(i64::from(v));
    i16 => Int, |v| KeyValue::Int(i64::from(v));
    i8 => Int, |v| KeyValue::Int(i64::from(v));
    u32 => Int, |v| KeyValue::Int(i64::from(v));
    u16 => Int, |v| KeyValue::Int(i64::from(v));
    u8 => Int, |v| KeyValue::Int(i64::from(v));
    bool => Bool, |v| KeyValue::Bool(v);
    f64 => Float, |v| KeyValue::Float(v);
}

/// A [key type](KeyType), or an `Option` of one, with the type erased: its
/// kind, and how a value of it, as `dyn Any`, is read as a key value. What
/// a net parameter's type is to a standard filter, read off the type when
/// the parameter is given ([`erased_key_type`]), so that one that holds
/// `None` still has a kind.
#[derive(Clone, Copy)]
pub(crate) struct ErasedKeyType {
    /// The kind of every value of the type.
    pub(crate) kind: KeyKind,
    read: fn(&(dyn Any + Send + Sync)) -> Option<KeyValue>,
}

impl ErasedKeyType {
    fn of<K: crate::sealed::KeyTypeSealed + Clone + 'static>() -> ErasedKeyType {
        ErasedKeyType {
            kind: K::KIND,
            read: read_as::<K>,
        }
    }

    /// A value of the type as a key value; `None` for an `Option` that
    /// holds `None`.
    ///
    /// # Panics
    ///
    /// For a value of another type, which a parameter never holds:
    /// [`Net::set_param`] refuses one.
    pub(crate) fn read(&self, value: &(dyn Any + Send + Sync)) -> Option<KeyValue> {
        (self.read)(value)
    }
}

fn read_as<K: crate::sealed::KeyTypeSealed + Clone + 'static>(
    value: &(dyn Any + Send + Sync),
) -> Option<KeyValue> {
    let value = value
        .downcast_ref::<K>()
        .expect("a parameter's value is of the type it was given with");
    crate::sealed::KeyTypeSealed::into_key(value.clone())
}

/// Works out one key of a token, `None` for a key that is absent. See
/// [`KeysVtable`].
pub(crate) type ExtractFn = Arc<dyn Fn(&dyn Any) -> Option<KeyValue> + Send + Sync>;

/// The keys half of a place's vtable (DESIGN §4.2): the keys declared with
/// [`NetBuilder::key`](crate::NetBuilder::key), in the order of the calls,
/// each with its name, its kind and its function.
///
/// A key function is a closure the author wrote, so unlike `debug` and
/// `clone` it cannot be a plain `fn` pointer: it is boxed in an `Arc`, and
/// the vtable itself is kept in one by [`PlaceMeta`](crate::place::PlaceMeta),
/// so that cloning the metadata (a [`Snapshot`](crate::Snapshot) does)
/// shares it. The wrapper around each function is monomorphised for `T`
/// and the key type where the builder knows them, as the other entries are.
#[derive(Clone, Default)]
pub(crate) struct KeysVtable {
    /// The declared names, in order. Static, so that they are known (and on
    /// the wire as `keys`) before any token exists.
    pub(crate) names: Vec<&'static str>,
    /// Each name with its kind, in the same order: its function's type's.
    /// What the read API lists.
    pub(crate) declared: Vec<KeyInfo>,
    /// The function of each name, in the same order.
    pub(crate) extract: Vec<ExtractFn>,
}

impl KeysVtable {
    /// Adds a key of a place of `T`, its function wrapped so that it takes
    /// an erased token; its kind is `K`'s.
    pub(crate) fn add<T, K>(
        &mut self,
        name: &'static str,
        key: impl Fn(&T) -> K + Send + Sync + 'static,
    ) where
        T: 'static,
        K: KeyType,
    {
        self.names.push(name);
        self.declared.push(KeyInfo {
            name,
            kind: <K as crate::sealed::KeyTypeSealed>::KIND,
            optional: <K as crate::sealed::KeyTypeSealed>::OPTIONAL,
        });
        self.extract.push(Arc::new(move |value: &dyn Any| {
            let value = value
                .downcast_ref::<T>()
                .expect("token in a place is always of the place's type");
            crate::sealed::KeyTypeSealed::into_key(key(value))
        }));
    }

    /// The first of one token's values that its place refuses, with its
    /// key's name: a number with a fraction that is not finite. `None` when
    /// every value is finite. Every value is of its key's kind, since each
    /// function's type gives that kind.
    pub(crate) fn refused(&self, values: &[Option<KeyValue>]) -> Option<(&'static str, KeyValue)> {
        self.names
            .iter()
            .zip(values)
            .find_map(|(name, value)| Some((*name, not_finite(value.as_ref())?)))
    }

    /// One token's values, in declaration order, `None` for a key it lacks.
    pub(crate) fn values(&self, value: &dyn Any) -> Vec<Option<KeyValue>> {
        self.extract.iter().map(|key| key(value)).collect()
    }

    /// One token's value for the key at `position`, its function alone
    /// asked; `None` for a key it lacks.
    pub(crate) fn value(&self, position: usize, value: &dyn Any) -> Option<KeyValue> {
        (self.extract[position])(value)
    }

    /// One token's keys worked out now: the names zipped with its values, a
    /// key it lacks left off. What the kept keys are checked against.
    #[cfg(test)]
    pub(crate) fn keys(&self, value: &dyn Any) -> Keys {
        Keys {
            entries: self
                .names
                .iter()
                .copied()
                .zip(self.values(value))
                .filter_map(|(name, value)| Some((name, value?)))
                .collect(),
        }
    }

    /// A token's keys from the values read of it before, in declared
    /// order, as [`keys`](KeysVtable::keys) gives them, asking no key
    /// function.
    pub(crate) fn keys_of(&self, values: &crate::index::KeyValues) -> Keys {
        Keys {
            entries: self
                .names
                .iter()
                .copied()
                .zip(values.iter().cloned())
                .filter_map(|(name, value)| Some((name, value?)))
                .collect(),
        }
    }

    /// The key of this name, as declared, if the place declares it.
    pub(crate) fn info(&self, name: &str) -> Option<&KeyInfo> {
        self.declared.iter().find(|key| key.name == name)
    }
}

impl fmt::Debug for KeysVtable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeysVtable")
            .field("names", &self.names)
            .field("declared", &self.declared)
            .finish_non_exhaustive()
    }
}

// ----- matches ----------------------------------------------------------------

/// One token a [`Net::query`] found: where it is, its id, its keys, its label
/// and, for a place marked serializable, its JSON.
///
/// `#[non_exhaustive]`: a field may be added, and `json` is there only with
/// the `serde` feature.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Match {
    /// The place the token is in.
    pub place: PlaceId,
    /// The token.
    pub token: TokenId,
    /// Its keys, as its place keeps them beside it; empty for a place that
    /// declares none.
    pub keys: Keys,
    /// Its [`label`](Net::label), cut at the net's label limit.
    pub label: String,
    /// Its JSON value, or why it has none ([`Net::json`]); `None` for a
    /// place not marked serializable. A token whose `Serialize` refuses is
    /// `Some(Err(..))`.
    #[cfg(feature = "serde")]
    pub json: Option<Result<serde_json::Value, crate::NoJsonForm>>,
}

// ----- the read API -------------------------------------------------------------

impl Net {
    /// One token's keys, as its place keeps them beside it: worked out as
    /// it landed, and again when it was [replaced](Net::replace) or a net it
    /// carries changed. No key function is asked.
    ///
    /// Where an arc of this net filters on one of the library's keys of the
    /// place's tokens, `quiescent` or `completed` ([`filter`](crate::filter)), it
    /// comes after them, worked out now, where the token has it. At any other place
    /// that holds nets a [`query`](Net::query) reads it.
    ///
    /// `None` if the place has no such keys
    /// ([`NetBuilder::key`](crate::NetBuilder::key)), or does not exist,
    /// or holds no such token.
    ///
    /// ```
    /// use petritype::{KeyValue, NetBuilder};
    ///
    /// let mut b = NetBuilder::new();
    /// let names = b.place::<String>("Names");
    /// b.port(names);
    /// b.key(names, "initial", |name: &String| name[..1].to_owned());
    /// b.key(names, "long", |name: &String| name.len() > 4);
    /// let mut net = b.build()?;
    ///
    /// let ada = net.put(names, "Ada".to_owned());
    /// let keys = net.keys(names.id(), ada).expect("a place with keys");
    /// assert_eq!(keys.get("initial"), Some(&KeyValue::from("A")));
    /// assert_eq!(keys.get("long"), Some(&KeyValue::Bool(false)));
    /// # Ok::<(), petritype::BuildError>(())
    /// ```
    pub fn keys(&self, place: PlaceId, token: TokenId) -> Option<Keys> {
        let _work = self.begin_need_for_net_keys(None);
        keys_in(&self.places, place, token)
    }

    /// Every token `query` keeps, in place order and then token order
    /// (oldest first, the order [`tokens`](Net::tokens) gives), each as a
    /// [`Match`].
    ///
    /// ```
    /// use petritype::{Filter, NetBuilder, Query};
    ///
    /// let mut b = NetBuilder::new();
    /// let forest = b.place::<(String, String)>("Forest");
    /// let wetland = b.place::<(String, String)>("Wetland");
    /// for place in [forest, wetland] {
    ///     b.key(place, "species", |(species, _): &(String, String)| species.clone());
    ///     b.key(place, "class", |(_, class): &(String, String)| class.clone());
    /// }
    /// b.seed(forest, [("Robin".into(), "Bird".into()), ("Fox".into(), "Mammal".into())]);
    /// b.seed(wetland, [("Heron".into(), "Bird".into())]);
    /// let net = b.build()?;
    ///
    /// let birds = net.query(&Query::from(Filter::equal("class", "Bird")))?;
    /// let found: Vec<_> = birds
    ///     .iter()
    ///     .map(|m| (m.place, m.keys.get("species").unwrap().to_string()))
    ///     .collect();
    /// assert_eq!(found, [(forest.id(), "Robin".to_owned()), (wetland.id(), "Heron".to_owned())]);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// A place the query covers that does not declare a key its filter
    /// names, or holds another type of token than a designer's filter in it
    /// is asked of, contributes nothing, and is not an error. A filter that
    /// asks keys for equality alone is answered from the net's index: the
    /// key whose values the fewest tokens hold gives the candidates, and
    /// only they are read; any other filter reads the places it covers. A
    /// parameter a filter names is read now.
    ///
    /// # Errors
    ///
    /// [`NetError::NoSuchPlace`] if [`Query::places`] names a place this
    /// net does not have, [`NetError::QuantitativePlace`] if it names one
    /// that holds a number and no tokens, and [`NetError::FilterRefused`] for what a filter
    /// is refused on a place it is asked of ([`FilterRefusal`](crate::FilterRefusal)),
    /// a filter over all among them, which has no meaning in a query.
    /// Nothing is read in any of these cases.
    pub fn query(&self, query: &Query) -> Result<Vec<Match>, NetError> {
        check_query(&self.places, &self.params, query)?;
        let _work = self.begin_need_for_net_keys(query.filter.as_ref());
        Ok(self.query_indexed(query))
    }

    /// The tokens `query` keeps, as [`query`](Net::query) finds them and in
    /// the same order, as `(place, token)` pairs alone: nothing is
    /// rendered, so no label and no JSON is made for a token the caller
    /// will not show.
    ///
    /// For a reader that counts matches, pages them or keeps a set of them
    /// (a protocol runner's projection of the net through a client's filter,
    /// PROTOCOL.md §13.4) and renders only the tokens it writes.
    ///
    /// ```
    /// use petritype::{Filter, NetBuilder, Query};
    ///
    /// let mut b = NetBuilder::new();
    /// let names = b.place::<String>("Names");
    /// b.port(names);
    /// b.key(names, "initial", |name: &String| name[..1].to_owned());
    /// let mut net = b.build()?;
    /// net.put(names, "Ada".to_owned());
    /// let bram = net.put(names, "Bram".to_owned());
    ///
    /// let b_names = Query::from(Filter::equal("initial", "B"));
    /// assert_eq!(net.query_ids(&b_names)?, [(names.id(), bram)]);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// As for [`query`](Net::query).
    pub fn query_ids(&self, query: &Query) -> Result<Vec<(PlaceId, TokenId)>, NetError> {
        check_query(&self.places, &self.params, query)?;
        let _work = self.begin_need_for_net_keys(query.filter.as_ref());
        Ok(self.query_ids_indexed(query))
    }

    /// The refusal [`query`](Net::query) would give, asked without running
    /// it, for a reader that keeps a query to apply later (a runner's
    /// connection filter, PROTOCOL.md §13.4).
    ///
    /// # Errors
    ///
    /// As for [`query`](Net::query).
    pub fn check_query(&self, query: &Query) -> Result<(), NetError> {
        check_query(&self.places, &self.params, query)
    }

    /// The distinct values of `key` over the tokens of the net, or of
    /// `places`, in order of first appearance: place order, then token
    /// order. Empty for a key no place declares. A key that is a number
    /// with a fraction is listed by its values as any other, and a token
    /// that lacks a key that may be absent adds nothing: only values are
    /// listed.
    ///
    /// What a viewer builds one tab per value from: for a habitat net,
    /// `distinct_values("class", None)` is `Bird, Mammal, Reptile, Fish` if
    /// the first bird lives in the first habitat. Read from the index; a
    /// place in `places` that this net does not have contributes nothing.
    pub fn distinct_values(&self, key: &str, places: Option<&[PlaceId]>) -> Vec<KeyValue> {
        let _work = NetKey::named(key).map(|_| self.begin_need());
        self.distinct_indexed(key, places)
    }

    /// Whether `query` keeps one token: it is in a place the query covers,
    /// and its filter, if it has one, accepts it there, a parameter read
    /// now. A token a firing in flight took from the place is judged as it
    /// was taken, by its value and the keys it was taken with, so that a
    /// filtered view of the firing shows what it would show of the token in
    /// its place. False for a place or a token that is not there.
    ///
    /// The check a reader makes of one token at a time (whether a token
    /// that has just been added, or has just changed, is one a filtered view
    /// should show), where [`query`](Net::query) finds them all.
    ///
    /// # Errors
    ///
    /// What [`query`](Net::query) refuses the query for, asked first: a
    /// refused filter is refused, never answered with a no.
    pub fn matches(&self, query: &Query, place: PlaceId, token: TokenId) -> Result<bool, NetError> {
        check_query(&self.places, &self.params, query)?;
        let _work = self.begin_need_for_net_keys(query.filter.as_ref());
        Ok(matches_in(&self.places, &self.params, query, place, token))
    }

    /// The piece of work in which a key of the library's is read of tokens, where
    /// `filter` names it or the state of a place shows it
    /// ([`begin_need`](Net::begin_need)); `None` where it is not read.
    fn begin_need_for_net_keys(&self, filter: Option<&Filter>) -> Option<crate::clock::Work> {
        let named = |filter: &Filter| {
            let mut keys = filter.keys().into_iter();
            keys.any(|key| NetKey::named(key).is_some())
        };
        (filter.is_some_and(named) || self.kept.reads_net_keys()).then(|| self.begin_need())
    }

    /// The token an arc with this filter would choose from `place` now:
    /// the first, in queue order, that the filter accepts. That is the
    /// oldest, unless a failed firing has put a token back at the front.
    /// `None` when no token of the place passes, or there is no such place.
    ///
    /// What a [`TakeArc`](crate::TakeArc) with the filter takes and a
    /// [`ReadArc`](crate::ReadArc) with it lends when nothing else of its
    /// transition decides otherwise. Asked as the arc asks it, a parameter
    /// read now.
    ///
    /// ```
    /// use petritype::{Filter, NetBuilder};
    ///
    /// let mut b = NetBuilder::new();
    /// let names = b.place::<String>("Names");
    /// b.port(names);
    /// b.key(names, "initial", |name: &String| name[..1].to_owned());
    /// let mut net = b.build()?;
    /// net.put(names, "Ada".to_owned());
    /// let bram = net.put(names, "Bram".to_owned());
    ///
    /// assert_eq!(net.first_match(names.id(), &Filter::equal("initial", "B"))?, Some(bram));
    /// assert_eq!(net.first_match(names.id(), &Filter::equal("initial", "C"))?, None);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`NetError::FilterRefused`] for what the filter would be refused on
    /// an arc on this place when the net is built, a filter over all among
    /// them.
    pub fn first_match(
        &self,
        place: PlaceId,
        filter: &Filter,
    ) -> Result<Option<TokenId>, NetError> {
        let Some(slot) = self.places.get(place.0 as usize) else {
            return Ok(None);
        };
        self.check_holds_tokens(place, ASKING)?;
        filter
            .refusal(false)
            .and_then(|()| filter.refusal_on(&slot.meta, &self.params))
            .map_err(|refusal| NetError::FilterRefused(Box::new(refusal)))?;
        let _work = self.begin_need_for_net_keys(Some(filter));
        Ok(
            crate::index::first_match(&self.places, &self.params, &self.index, place, filter)
                .map(|(_, token)| token),
        )
    }
}

// ----- the same questions, over places alone ------------------------------------
//
// A snapshot has no index, and asks these questions by scanning. They are
// also what the index is checked against.

/// One token's keys, as its place keeps them; `None` for a place that
/// declares none, or no such place or token.
pub(crate) fn keys_in(
    places: &[impl Borrow<PlaceSlot>],
    place: PlaceId,
    token: TokenId,
) -> Option<Keys> {
    let own = &places.get(place.0 as usize)?.borrow().meta;
    let slot = crate::net::slot_of(places, place)?;
    if slot.meta.keys.is_none() && own.shows_net_keys.is_none() {
        return None;
    }
    let index = slot.position(token)?;
    Some(shown_keys(own, slot, index))
}

/// The keys of the token at `at` of `slot`, the slot that holds the tokens of
/// the place `own` describes, as a state shows them: its place's own
/// ([`keys_at`]), and those of the library's that an arc of the net filters on.
///
/// # Panics
///
/// If `at` is past the end, as indexing is.
pub(crate) fn shown_keys(own: &crate::place::PlaceMeta, slot: &PlaceSlot, at: usize) -> Keys {
    let keys = keys_at(slot, at);
    let Some(shown) = &own.shows_net_keys else {
        return keys;
    };
    keys.with_net_keys(shown.which, &slot.meta, &*slot.tokens[at].1)
}

/// The keys of the token at `at` of `slot`, as its place keeps them beside
/// it; empty for a place that declares none, and for a token that rests
/// without keys, its keys not worked out again after a net it carries
/// changed (`rules/nets-and-tokens.md` 12). A key function is asked only of
/// a token whose net the call under way changed, once
/// ([`PlaceSlot::keys_at`]).
///
/// # Panics
///
/// If `at` is past the end, as indexing is.
pub(crate) fn keys_at(slot: &PlaceSlot, at: usize) -> Keys {
    match (&slot.meta.keys, slot.keys_at(at)) {
        (Some(keys), Some(values)) => keys.keys_of(values),
        _ => Keys::default(),
    }
}

/// The value of the key `name` of the token at `at` of `slot`, read as
/// [`keys_at`] reads them; `None` where the token lacks it or its place
/// declares no such key.
///
/// # Panics
///
/// If `at` is past the end, as indexing is.
pub(crate) fn key_at(slot: &PlaceSlot, at: usize, name: &str) -> Option<KeyValue> {
    let keys = slot.meta.keys.as_ref()?;
    let position = keys.names.iter().position(|each| *each == name)?;
    value_at(slot, at, position)
}

/// `value`, where its place refuses it: a number with a fraction that is
/// not finite.
pub(crate) fn not_finite(value: Option<&KeyValue>) -> Option<KeyValue> {
    match value {
        Some(KeyValue::Float(fraction)) if !fraction.is_finite() => {
            Some(KeyValue::Float(*fraction))
        }
        _ => None,
    }
}

/// The value of the key at `position` among its place's keys of the token
/// at `at` of `slot`, read as [`keys_at`] reads them.
fn value_at(slot: &PlaceSlot, at: usize, position: usize) -> Option<KeyValue> {
    slot.keys_at(at)?[position].clone()
}

/// What a question about the tokens of a named place is called where it is
/// refused.
const ASKING: &str = "asking for the tokens of";

/// What a query is refused for, before it reads a token:
/// [`NetError::NoSuchPlace`] for the first place it names that is not
/// there; then [`NetError::FilterRefused`] for what its filter is refused
/// whatever place it is asked of, and then for what it is refused on the
/// first place, in place order, that it covers and that declares every key
/// it names: any other contributes nothing and judges none of it, so that a
/// key no covered place declares is no error, and matches nothing.
pub(crate) fn check_query(
    places: &[impl Borrow<PlaceSlot>],
    params: &[ParamSlot],
    query: &Query,
) -> Result<(), NetError> {
    if let Some(named) = &query.places
        && let Some(&place) = named.iter().find(|place| place.0 as usize >= places.len())
    {
        return Err(NetError::NoSuchPlace { place });
    }
    for &place in query.places.iter().flatten() {
        check_holds_tokens(places, place, ASKING)?;
    }
    let Some(filter) = &query.filter else {
        return Ok(());
    };
    filter
        .refusal(false)
        .and_then(|()| match filter.asks_inside() {
            true => Err(crate::FilterRefusal::NothingInFlightInsideInAQuery),
            false => Ok(()),
        })
        .map_err(|refusal| NetError::FilterRefused(Box::new(refusal)))?;
    for (index, slot) in places.iter().enumerate() {
        let meta = &slot.borrow().meta;
        if query.covers(PlaceId(index as u32), &meta.name) && filter.takes_part(meta) {
            filter
                .refusal_on(meta, params)
                .map_err(|refusal| NetError::FilterRefused(Box::new(refusal)))?;
        }
    }
    Ok(())
}

/// One token as a [`Match`].
pub(crate) fn match_of(
    slot: &PlaceSlot,
    place: PlaceId,
    token: TokenId,
    value: &dyn Any,
    keys: Keys,
    label_limit: usize,
) -> Match {
    Match {
        place,
        token,
        keys,
        label: crate::net::truncate_label((slot.meta.debug)(value), label_limit),
        #[cfg(feature = "serde")]
        json: slot
            .meta
            .to_json
            .map(|to_json| crate::place::json_of(to_json, value)),
    }
}

/// Every token a query keeps, by scanning every place it covers.
pub(crate) fn query_scan(
    places: &[impl Borrow<PlaceSlot>],
    params: &[ParamSlot],
    label_limit: usize,
    query: &Query,
) -> Result<Vec<Match>, NetError> {
    let mut found = Vec::new();
    scan(places, params, query, |slot, place, at| {
        let (token, value) = &slot.tokens[at];
        let keys = shown_keys(&places[place.0 as usize].borrow().meta, slot, at);
        found.push(match_of(slot, place, *token, &**value, keys, label_limit));
    })?;
    Ok(found)
}

/// The tokens a query keeps, as ids, by scanning.
pub(crate) fn query_ids_scan(
    places: &[impl Borrow<PlaceSlot>],
    params: &[ParamSlot],
    query: &Query,
) -> Result<Vec<(PlaceId, TokenId)>, NetError> {
    let mut found = Vec::new();
    scan(places, params, query, |slot, place, at| {
        found.push((place, slot.tokens[at].0));
    })?;
    Ok(found)
}

/// Calls `found` with each token a query keeps, as the slot that holds it,
/// the place asked about and where it stands in the slot, in place order then
/// token order, by reading every place it covers.
fn scan(
    places: &[impl Borrow<PlaceSlot>],
    params: &[ParamSlot],
    query: &Query,
    mut found: impl FnMut(&PlaceSlot, PlaceId, usize),
) -> Result<(), NetError> {
    check_query(places, params, query)?;
    for (index, slot) in places.iter().enumerate() {
        let place = PlaceId(index as u32);
        let meta = &slot.borrow().meta;
        if !query.covers(place, &meta.name)
            || query
                .filter
                .as_ref()
                .is_some_and(|filter| !filter.takes_part(meta))
        {
            continue;
        }
        // A window's tokens are its port's.
        let Some(slot) = crate::net::slot_of(places, place) else {
            continue;
        };
        let resolved = resolve(query.filter.as_ref(), params, meta.nested.is_some());
        for (at, (_, value)) in slot.tokens.iter().enumerate() {
            if resolved.accepts(&keys_at(slot, at), &**value, &slot.meta) {
                found(slot, place, at);
            }
        }
    }
    Ok(())
}

/// The distinct values of a key, in order of first appearance, by scanning.
pub(crate) fn distinct_scan(
    places: &[impl Borrow<PlaceSlot>],
    key: &str,
    only: Option<&[PlaceId]>,
) -> Vec<KeyValue> {
    let mut seen: Vec<KeyValue> = Vec::new();
    for index in 0..places.len() {
        let place = PlaceId(index as u32);
        if only.is_some_and(|only| !only.contains(&place)) {
            continue;
        }
        // A window's tokens are its port's.
        let Some(slot) = crate::net::slot_of(places, place) else {
            continue;
        };
        if let Some(key) = slot.meta.net_key(key) {
            for (_, value) in slot.tokens.iter() {
                // It has two values, and once both are listed no more is asked.
                if seen.contains(&true.into()) && seen.contains(&false.into()) {
                    break;
                }
                let value = key.value_of(&slot.meta, &**value).map(KeyValue::from);
                if let Some(value) = value.filter(|value| !seen.contains(value)) {
                    seen.push(value);
                }
            }
            continue;
        }
        let Some(keys) = &slot.meta.keys else {
            continue;
        };
        let Some(position) = keys.names.iter().position(|name| *name == key) else {
            continue;
        };
        for at in 0..slot.tokens.len() {
            // A token that lacks the key has no value to list.
            let Some(value) = value_at(slot, at, position) else {
                continue;
            };
            if !seen.contains(&value) {
                seen.push(value);
            }
        }
    }
    seen
}

/// Whether a query keeps one token, the parameters read from `params`;
/// the query already checked.
pub(crate) fn matches_in(
    places: &[impl Borrow<PlaceSlot>],
    params: &[ParamSlot],
    query: &Query,
    place: PlaceId,
    token: TokenId,
) -> bool {
    let Some(own) = places.get(place.0 as usize) else {
        return false;
    };
    let meta = &own.borrow().meta;
    let Some(slot) = crate::net::slot_of(places, place) else {
        return false;
    };
    // A token a firing in flight took is judged as it was taken: its value
    // as the place keeps it, and the keys it was taken with.
    let (value, at, taken_keys) = match slot.position(token) {
        Some(index) => (&*slot.tokens[index].1, Some(index), None),
        None => match slot.taken.binary_search_by_key(&token, |each| each.token) {
            Ok(at) => (
                &*slot.taken[at].value,
                None,
                slot.taken[at].read_keys(&slot.meta),
            ),
            Err(_) => return false,
        },
    };
    if !query.covers(place, &meta.name) {
        return false;
    }
    let Some(filter) = &query.filter else {
        return true;
    };
    if !filter.takes_part(meta) {
        return false;
    }
    let keys = match (&slot.meta.keys, at, taken_keys) {
        (_, Some(at), _) => keys_at(slot, at),
        (Some(keys), None, Some(values)) => keys.keys_of(values),
        // A place without keys, or a token that rests without them.
        (_, None, _) => Keys::default(),
    };
    let resolved = filter.resolve_in(params, meta.nested.is_some());
    resolved.accepts(&keys, value, &slot.meta)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_compares_by_variant_and_value() {
        assert_ne!(KeyValue::Int(1), KeyValue::Str("1".into()));
        assert_ne!(KeyValue::Int(1), KeyValue::Bool(true));
        assert_ne!(KeyValue::Str("true".into()), KeyValue::Bool(true));
        assert_eq!(KeyValue::from(7), KeyValue::Int(7));
        assert_eq!(KeyValue::from(7_u8), KeyValue::Int(7));
    }

    /// A key that may be absent is of the kind of what its `Option` holds,
    /// and a token that lacks it has it left off its keys.
    #[test]
    fn a_key_that_may_be_absent_is_left_off_a_token_that_lacks_it() {
        let mut keys = KeysVtable::default();
        keys.add("courier", |p: &(u32, Option<String>)| p.1.clone());
        keys.add("zone", |p: &(u32, Option<String>)| p.0);
        assert_eq!(
            keys.declared,
            [
                KeyInfo {
                    name: "courier",
                    kind: KeyKind::Str,
                    optional: true
                },
                KeyInfo {
                    name: "zone",
                    kind: KeyKind::Int,
                    optional: false
                }
            ]
        );
        let claimed = keys.keys(&(7_u32, Some("Ann".to_owned())));
        assert_eq!(claimed.names().collect::<Vec<_>>(), ["courier", "zone"]);
        let unclaimed = keys.keys(&(7_u32, None::<String>));
        assert_eq!(unclaimed.names().collect::<Vec<_>>(), ["zone"]);
        assert_eq!(unclaimed.get("courier"), None);
    }
}
