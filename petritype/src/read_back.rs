//! Whether a save keeps a value: it is written as JSON and read back as itself.
//! Asked of a parameter's (`rules/from-outside.md` 6), and of every token given
//! out as JSON, which an untagged enum may read as another variant (10), and
//! whose `NaN` or infinity, written as its text, may be read as a text
//! (`rules/nets-and-tokens.md` 8).
//!
//! A value's type need not be `PartialEq`, so the value read back is
//! compared by what its own `Serialize` tells of it: [`Told`] records that
//! whole, where JSON leaves things out. JSON has one `null` for a `None`, a
//! `Some(None)` and a `()`, and a parameter's [`Duration`](std::time::Duration)
//! is a number of seconds and its instant whole milliseconds. What a type's
//! `Serialize` does not tell, a field it skips, cannot be seen to be lost. An
//! untagged enum does not tell its variant: two that hold types of two names are
//! told apart by those, and the one a token itself is by its discriminant; inside
//! a token two of the same type or of fields of their own are not.

use std::fmt::Display;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde::ser::{self, Error as _};

use crate::json_form::text_of;
use crate::place::{FromJsonFn, ToJsonFn};
use crate::template::nets_aside;

/// Why a save does not keep a value, in words that do not tell it, with the
/// error met.
#[derive(Debug)]
pub(crate) struct NotKept {
    pub(crate) why: String,
    /// What serde said. Where the value was not read back, its words may
    /// quote the value, so `why` leaves them out.
    pub(crate) source: Option<serde_json::Error>,
}

/// Why a save does not keep `value`, written by `to_json` and read by
/// `from_json`, or `None` where it does.
pub(crate) fn not_kept<T: Serialize + 'static>(
    value: &T,
    to_json: ToJsonFn,
    from_json: FromJsonFn,
) -> Option<NotKept> {
    let written = match to_json(value) {
        Ok(written) => written,
        Err(source) => {
            return Some(NotKept {
                why: format!("it is written into no JSON: {source}"),
                source: Some(source),
            });
        }
    };
    let kind = kind_of(&written);
    let back = match from_json(written) {
        Ok(back) => back,
        Err(source) => return Some(NotKept::unread(kind, Some(source))),
    };
    let told = value.serialize(Teller);
    let told_back = back.downcast_ref::<T>().map(|back| back.serialize(Teller));
    match (told, told_back) {
        (Ok(told), Some(Ok(back))) => told.lost(&back).map(|lost| NotKept::another(&lost)),
        _ => Some(NotKept::untold()),
    }
}

/// What a token's JSON reads back as.
pub(crate) enum ReadBack {
    /// As the token, by all that can be told: a type may look into its net as it
    /// is read, and refuse or panic at the net with no nodes it meets here.
    Itself,
    /// As another token, and why, in words.
    Another(serde_json::Error),
    /// As none, and why, or as one that cannot be compared with it.
    Nothing(serde_json::Error),
    /// Its `Deserialize` panicked.
    Panicked(Box<dyn std::any::Any + Send>),
}

impl ReadBack {
    /// Why no save keeps the token, `None` where one does. A panic goes on.
    pub(crate) fn refused(self) -> Option<serde_json::Error> {
        match self {
            ReadBack::Itself => None,
            ReadBack::Another(why) | ReadBack::Nothing(why) => Some(why),
            ReadBack::Panicked(panic) => resume_unwind(panic),
        }
    }
}

/// What `written`, the JSON a token `token` is written as, reads back as. What a
/// net it carries holds is not asked, and no template is called. Where a net kept
/// it from being read, that is told only of a token that holds `texts` that stand
/// for reals.
pub(crate) fn token_read_back<T>(token: &T, written: &serde_json::Value, texts: bool) -> ReadBack
where
    T: Serialize + DeserializeOwned,
{
    let read = || crate::strict::token_from_value::<T>(written.clone());
    let (read, nets) = nets_aside(|| catch_unwind(AssertUnwindSafe(read)));
    let unknown = nets > 0 && !texts;
    let back = match read {
        Ok(Ok(back)) => back,
        _ if unknown => return ReadBack::Itself,
        Ok(Err(source)) => {
            let NotKept { why, .. } = NotKept::unread(kind_of(written), None);
            return ReadBack::Nothing(serde_json::Error::custom(format!("{why}: {source}")));
        }
        Err(panic) => return ReadBack::Panicked(panic),
    };
    let ((told, told_back), _) = nets_aside(|| (token.serialize(Teller), back.serialize(Teller)));
    let (Ok(told), Ok(told_back)) = (told, told_back) else {
        return ReadBack::Nothing(serde_json::Error::custom(NotKept::untold().why));
    };
    let Some(lost) = told.lost(&told_back) else {
        // An untagged enum does not tell its variant. Which one the token itself
        // is can be seen all the same: a type that is no enum has one alone.
        let same = std::mem::discriminant(token) == std::mem::discriminant(&back);
        return match same {
            true => ReadBack::Itself,
            false => ReadBack::Another(serde_json::Error::custom(NotKept::another_at("").why)),
        };
    };
    let read_as = matches!(lost.back, Told::Text(_)).then_some(&lost.told);
    let not_kept = match read_as.and_then(Told::text_of_a_real) {
        Some((number, text)) => NotKept::a_text(&lost.at, number, text),
        None => NotKept::another(&lost),
    };
    ReadBack::Another(serde_json::Error::custom(not_kept.why))
}

/// What `written` is, in words.
fn kind_of(written: &serde_json::Value) -> &'static str {
    match written {
        serde_json::Value::Null => "null",
        serde_json::Value::Bool(_) => "true or false",
        serde_json::Value::Number(_) => "a number",
        serde_json::Value::String(_) => "a string",
        serde_json::Value::Array(_) => "an array",
        serde_json::Value::Object(_) => "an object",
    }
}

impl NotKept {
    /// Its JSON, `kind`, does not read back.
    fn unread(kind: &str, source: Option<serde_json::Error>) -> NotKept {
        NotKept {
            why: format!("it is written as JSON, {kind}, which does not read back as its type"),
            source,
        }
    }

    /// Another value reads back.
    fn another(lost: &Lost) -> NotKept {
        NotKept::another_at(&lost.at)
    }

    /// Another value reads back, which differs `at` this place in it.
    fn another_at(at: &str) -> NotKept {
        NotKept {
            why: if at.is_empty() {
                "it is written as JSON and reads back as another value".to_owned()
            } else {
                format!("it is written as JSON and reads back as another value at {at}")
            },
            source: None,
        }
    }

    /// It was written as JSON, and is not told whole.
    fn untold() -> NotKept {
        NotKept {
            why: "it is written as JSON, and what reads back cannot be compared with it".to_owned(),
            source: None,
        }
    }

    /// The `text` that stands for `number`, which is `at` this place in it, reads
    /// back as a text.
    fn a_text(at: &str, number: &str, text: &str) -> NotKept {
        let at = match at.is_empty() {
            true => String::new(),
            false => format!(" at {at:?}"),
        };
        NotKept {
            why: format!(
                "its {number}{at} would be written {text:?}, which is read back as a text there"
            ),
            source: None,
        }
    }
}

/// Where the value that reads back first differs.
struct Lost {
    /// The way there, `""` for the whole of it.
    at: String,
    /// What the value tells there, and what the other does.
    told: Told,
    back: Told,
}

/// How two values are compared where serde tells a set and a list alike.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Order {
    /// Two sequences in another order are two values: right for a list, and
    /// a set may be taken for another.
    Told,
    /// They are one value: right for a set, and a list's order goes unseen.
    Any,
}

/// Whether `one` and `other` are one value, by all their `Serialize` tells.
pub(crate) fn same<T: Serialize>(one: &T, other: &T, order: Order) -> bool {
    match (one.serialize(Teller), other.serialize(Teller)) {
        (Ok(one), Ok(other)) => match order {
            Order::Told => one == other,
            Order::Any => one.lost(&other).is_none(),
        },
        _ => false,
    }
}

/// What a value's `Serialize` tells of it, whole. A struct's fields and a
/// map's entries are in order of their keys.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Told {
    None,
    Some(Box<Told>),
    Unit,
    Bool(bool),
    Signed(i128),
    Unsigned(u128),
    /// By its bits, so that `-0.0` is not `0.0`, and every `NaN` by one's.
    Number(u64),
    Char(char),
    Text(String),
    Bytes(Vec<u8>),
    Sequence(Vec<Told>),
    Entries(Vec<(Told, Told)>),
    /// An enum's variant, with what it holds.
    Variant(&'static str, Box<Told>),
    /// A struct, by its name: two variants of an untagged enum may differ in that
    /// alone.
    Struct(&'static str, Box<Told>),
}

impl Told {
    /// Where `back` tells another value, `""` for the whole of it; `None`
    /// where the two are one value. The elements of a set are told in no
    /// order, which serde writes as a list's, so two sequences that tell the
    /// same elements are one value.
    fn lost(&self, back: &Told) -> Option<Lost> {
        if self == back || self.clone().in_no_order() == back.clone().in_no_order() {
            return None;
        }
        let (at, told, back) = self.differs(back);
        let (told, back) = (told.clone(), back.clone());
        Some(Lost { at, told, back })
    }

    /// A `NaN` or an infinity in words and as the text that stands for it; `None`
    /// for anything else.
    fn text_of_a_real(&self) -> Option<(&'static str, &'static str)> {
        let bits = match self {
            Told::Number(bits) => bits,
            Told::Struct(_, inner) => return inner.text_of_a_real(),
            _ => return None,
        };
        let text = text_of(f64::from_bits(*bits))?;
        Some(match text {
            "NaN" => ("nan", text),
            "Infinity" => ("inf", text),
            _ => ("-inf", text),
        })
    }

    /// The way to the first place where `back`, another value, differs, and what
    /// the two tell there.
    fn differs<'a>(&'a self, back: &'a Told) -> (String, &'a Told, &'a Told) {
        let step = |step: String, (one, other): (&'a Told, &'a Told)| {
            let (rest, one, other) = one.differs(other);
            let way = match rest.starts_with('[') || rest.is_empty() {
                true => step + &rest,
                false => format!("{step}.{rest}"),
            };
            (way, one, other)
        };
        let here = || (String::new(), self, back);
        match (self, back) {
            (Told::Some(one), Told::Some(other)) => one.differs(other),
            (Told::Variant(name, one), Told::Variant(named, other))
            | (Told::Struct(name, one), Told::Struct(named, other))
                if name == named =>
            {
                one.differs(other)
            }
            (Told::Sequence(ones), Told::Sequence(others)) if ones.len() == others.len() => ones
                .iter()
                .zip(others)
                .enumerate()
                .find(|(_, (one, other))| one != other)
                .map_or_else(here, |(at, pair)| step(format!("[{at}]"), pair)),
            (Told::Entries(ones), Told::Entries(others)) if ones.len() == others.len() => ones
                .iter()
                .zip(others)
                .find(|(one, other)| one != other)
                .map_or_else(here, |((key, one), (other_key, other))| {
                    match (key, key == other_key) {
                        (Told::Text(name), true) => step(name.clone(), (one, other)),
                        _ => here(),
                    }
                }),
            _ => here(),
        }
    }

    /// The same with every sequence sorted.
    fn in_no_order(self) -> Told {
        match self {
            Told::Some(inner) => Told::Some(Box::new(inner.in_no_order())),
            Told::Variant(name, inner) => Told::Variant(name, Box::new(inner.in_no_order())),
            Told::Struct(name, inner) => Told::Struct(name, Box::new(inner.in_no_order())),
            Told::Sequence(items) => {
                let mut items: Vec<Told> = items.into_iter().map(Told::in_no_order).collect();
                items.sort_unstable();
                Told::Sequence(items)
            }
            Told::Entries(entries) => {
                let mut entries: Vec<(Told, Told)> = entries
                    .into_iter()
                    .map(|(key, value)| (key.in_no_order(), value.in_no_order()))
                    .collect();
                entries.sort_unstable();
                Told::Entries(entries)
            }
            plain => plain,
        }
    }
}

/// The value's own `Serialize` refused.
#[derive(Debug)]
struct Refused;

impl Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the value's Serialize refused")
    }
}

impl std::error::Error for Refused {}

impl ser::Error for Refused {
    fn custom<T: Display>(_: T) -> Refused {
        Refused
    }
}

/// A serializer that makes a [`Told`], of the form a type has for people to
/// read, as JSON's is.
struct Teller;

/// Several values being told.
struct Several {
    of: Of,
    items: Vec<Told>,
    entries: Vec<(Told, Told)>,
}

/// What several values are told of.
#[derive(Debug, Clone, Copy)]
enum Of {
    /// Nothing with a name.
    Nameless,
    Variant(&'static str),
    Struct(&'static str),
}

impl Several {
    fn new(of: Of) -> Several {
        Several {
            of,
            items: Vec::new(),
            entries: Vec::new(),
        }
    }

    fn item<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Refused> {
        self.items.push(value.serialize(Teller)?);
        Ok(())
    }

    fn field<T: Serialize + ?Sized>(&mut self, name: &str, value: &T) -> Result<(), Refused> {
        self.entries
            .push((Told::Text(name.to_owned()), value.serialize(Teller)?));
        Ok(())
    }

    fn sequence(self) -> Result<Told, Refused> {
        Ok(self.of.told(Told::Sequence(self.items)))
    }

    fn map(mut self) -> Result<Told, Refused> {
        self.entries.sort_unstable();
        Ok(self.of.told(Told::Entries(self.entries)))
    }
}

impl Of {
    fn told(self, told: Told) -> Told {
        match self {
            Of::Nameless => told,
            Of::Variant(name) => Told::Variant(name, Box::new(told)),
            Of::Struct(name) => Told::Struct(name, Box::new(told)),
        }
    }
}

impl ser::Serializer for Teller {
    type Ok = Told;
    type Error = Refused;
    type SerializeSeq = Several;
    type SerializeTuple = Several;
    type SerializeTupleStruct = Several;
    type SerializeTupleVariant = Several;
    type SerializeMap = Several;
    type SerializeStruct = Several;
    type SerializeStructVariant = Several;

    fn serialize_bool(self, value: bool) -> Result<Told, Refused> {
        Ok(Told::Bool(value))
    }
    fn serialize_i8(self, value: i8) -> Result<Told, Refused> {
        Ok(Told::Signed(value.into()))
    }
    fn serialize_i16(self, value: i16) -> Result<Told, Refused> {
        Ok(Told::Signed(value.into()))
    }
    fn serialize_i32(self, value: i32) -> Result<Told, Refused> {
        Ok(Told::Signed(value.into()))
    }
    fn serialize_i64(self, value: i64) -> Result<Told, Refused> {
        Ok(Told::Signed(value.into()))
    }
    fn serialize_i128(self, value: i128) -> Result<Told, Refused> {
        Ok(Told::Signed(value))
    }
    fn serialize_u8(self, value: u8) -> Result<Told, Refused> {
        Ok(Told::Unsigned(value.into()))
    }
    fn serialize_u16(self, value: u16) -> Result<Told, Refused> {
        Ok(Told::Unsigned(value.into()))
    }
    fn serialize_u32(self, value: u32) -> Result<Told, Refused> {
        Ok(Told::Unsigned(value.into()))
    }
    fn serialize_u64(self, value: u64) -> Result<Told, Refused> {
        Ok(Told::Unsigned(value.into()))
    }
    fn serialize_u128(self, value: u128) -> Result<Told, Refused> {
        Ok(Told::Unsigned(value))
    }
    fn serialize_f32(self, value: f32) -> Result<Told, Refused> {
        self.serialize_f64(value.into())
    }
    fn serialize_f64(self, value: f64) -> Result<Told, Refused> {
        let value = if value.is_nan() { f64::NAN } else { value };
        Ok(Told::Number(value.to_bits()))
    }
    fn serialize_char(self, value: char) -> Result<Told, Refused> {
        Ok(Told::Char(value))
    }
    fn serialize_str(self, value: &str) -> Result<Told, Refused> {
        Ok(Told::Text(value.to_owned()))
    }
    fn serialize_bytes(self, value: &[u8]) -> Result<Told, Refused> {
        Ok(Told::Bytes(value.to_vec()))
    }
    fn serialize_none(self) -> Result<Told, Refused> {
        Ok(Told::None)
    }
    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<Told, Refused> {
        Ok(Told::Some(Box::new(value.serialize(Teller)?)))
    }
    fn serialize_unit(self) -> Result<Told, Refused> {
        Ok(Told::Unit)
    }
    fn serialize_unit_struct(self, name: &'static str) -> Result<Told, Refused> {
        Ok(Of::Struct(name).told(Told::Unit))
    }
    fn serialize_unit_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
    ) -> Result<Told, Refused> {
        Ok(Told::Variant(variant, Box::new(Told::Unit)))
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        name: &'static str,
        value: &T,
    ) -> Result<Told, Refused> {
        Ok(Of::Struct(name).told(value.serialize(Teller)?))
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<Told, Refused> {
        Ok(Told::Variant(variant, Box::new(value.serialize(Teller)?)))
    }
    fn serialize_seq(self, _: Option<usize>) -> Result<Several, Refused> {
        Ok(Several::new(Of::Nameless))
    }
    fn serialize_tuple(self, _: usize) -> Result<Several, Refused> {
        Ok(Several::new(Of::Nameless))
    }
    fn serialize_tuple_struct(self, name: &'static str, _: usize) -> Result<Several, Refused> {
        Ok(Several::new(Of::Struct(name)))
    }
    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        _: usize,
    ) -> Result<Several, Refused> {
        Ok(Several::new(Of::Variant(variant)))
    }
    fn serialize_map(self, _: Option<usize>) -> Result<Several, Refused> {
        Ok(Several::new(Of::Nameless))
    }
    fn serialize_struct(self, name: &'static str, _: usize) -> Result<Several, Refused> {
        Ok(Several::new(Of::Struct(name)))
    }
    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        _: usize,
    ) -> Result<Several, Refused> {
        Ok(Several::new(Of::Variant(variant)))
    }
}

impl ser::SerializeSeq for Several {
    type Ok = Told;
    type Error = Refused;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Refused> {
        self.item(value)
    }
    fn end(self) -> Result<Told, Refused> {
        self.sequence()
    }
}

impl ser::SerializeTuple for Several {
    type Ok = Told;
    type Error = Refused;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Refused> {
        self.item(value)
    }
    fn end(self) -> Result<Told, Refused> {
        self.sequence()
    }
}

impl ser::SerializeTupleStruct for Several {
    type Ok = Told;
    type Error = Refused;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Refused> {
        self.item(value)
    }
    fn end(self) -> Result<Told, Refused> {
        self.sequence()
    }
}

impl ser::SerializeTupleVariant for Several {
    type Ok = Told;
    type Error = Refused;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Refused> {
        self.item(value)
    }
    fn end(self) -> Result<Told, Refused> {
        self.sequence()
    }
}

impl ser::SerializeMap for Several {
    type Ok = Told;
    type Error = Refused;
    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<(), Refused> {
        self.entries.push((key.serialize(Teller)?, Told::Unit));
        Ok(())
    }
    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Refused> {
        let told = value.serialize(Teller)?;
        if let Some((_, entry)) = self.entries.last_mut() {
            *entry = told;
        }
        Ok(())
    }
    fn end(self) -> Result<Told, Refused> {
        self.map()
    }
}

impl ser::SerializeStruct for Several {
    type Ok = Told;
    type Error = Refused;
    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        name: &'static str,
        value: &T,
    ) -> Result<(), Refused> {
        self.field(name, value)
    }
    fn end(self) -> Result<Told, Refused> {
        self.map()
    }
}

impl ser::SerializeStructVariant for Several {
    type Ok = Told;
    type Error = Refused;
    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        name: &'static str,
        value: &T,
    ) -> Result<(), Refused> {
        self.field(name, value)
    }
    fn end(self) -> Result<Told, Refused> {
        self.map()
    }
}
