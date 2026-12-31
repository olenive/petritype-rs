//! What a quantitative place declares and what an arc there carries, in a
//! topology (PROTOCOL.md §5.1).

use std::cmp::Ordering;

use petritype::BindingBound;
use serde::{Deserialize, Serialize, Serializer};
use serde_json::{Map, Value};

/// A number of a quantitative place: a whole one, or a real one, written in the
/// fewest digits that read back as the same number (PROTOCOL.md §2). Read, a
/// number with a fraction or an exponent is a real one and any other a whole
/// one, until the kind of its place is known: `2` serves for `2.0` at a place of
/// a real number, and not `2.0` for `2`.
pub use petritype::AnyAmount as Amount;
/// Which kind of number a quantitative place holds: `"whole"` or `"real"`.
pub use petritype::QuantityKind;

/// What a quantitative [`Place`](super::Place) declares, written in the place
/// itself: `{"quantity": "real", "capacity": 10.0, "minimum": 0.5,
/// "absolute_tolerance": 0.001, "relative_tolerance": 1e-09}`, each number of the
/// place's kind.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct PlaceQuantity {
    /// The kind of its number.
    #[serde(rename = "quantity")]
    pub kind: QuantityKind,
    /// The most it may hold; written only where it declares one. It may be 0,
    /// or below 0.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capacity: Option<Amount>,
    /// What a firing leaves there; written only where it is not 0.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub minimum: Option<Amount>,
    /// Its absolute tolerance, declared or not; on every place of a real number
    /// and on no other.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub absolute_tolerance: Option<Amount>,
    /// Its relative tolerance, a share, as the absolute one is written.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relative_tolerance: Option<Amount>,
}

/// Its numbers are finite, so it is equal to itself.
impl Eq for PlaceQuantity {}

impl PlaceQuantity {
    /// Reads what `place`, an object with a `quantity`, declares, or says each reason
    /// no quantitative place is like it: one with what goes with tokens, a number
    /// of another kind, limits that contradict each other, or a real one that
    /// leaves out a tolerance.
    pub(super) fn parse(place: &Map<String, Value>) -> Result<PlaceQuantity, Vec<String>> {
        const OF_TOKENS: [&str; 8] = [
            "type_name",
            "serializable",
            "nested",
            "subnet",
            "ports",
            "autonomous",
            "keys",
            "style",
        ];
        let of_tokens = OF_TOKENS
            .into_iter()
            .filter(|name| given(place, name).is_some());
        let of_tokens: Vec<&str> = of_tokens.collect();
        let mut found = Vec::new();
        if !of_tokens.is_empty() {
            let named = of_tokens.join("` and no `");
            found.push(format!("a quantitative place carries no `{named}`"));
        }
        let kind = place.get("quantity").cloned().unwrap_or_default();
        let Ok(kind) = QuantityKind::deserialize(&kind) else {
            found.push(format!(
                "its `quantity` is \"whole\" or \"real\", not {kind}"
            ));
            return Err(found);
        };
        let number = |name: &str| {
            let read = given(place, name).map(|value| number_in(value, &format!("the {name}")));
            read.transpose()?
                .map(|number| number.spelt_for(kind, &format!("the {name}")))
                .transpose()
        };
        // A place of whole numbers has none, whatever number is given.
        let tolerance = |name: &str| match kind {
            QuantityKind::Real => number(name),
            QuantityKind::Whole => given(place, name)
                .map(|value| number_in(value, &format!("the {name}")))
                .transpose(),
        };
        // Each number that is none is told, and no other is judged by it.
        let mut or_told = |read: Result<Option<Amount>, String>| {
            read.map_err(|why| {
                found.push(why);
                petritype::NotRead
            })
        };
        let (capacity, minimum) = (or_told(number("capacity")), or_told(number("minimum")));
        let absolute = or_told(tolerance("absolute_tolerance"));
        let relative = or_told(tolerance("relative_tolerance"));
        let limits = (minimum, capacity);
        found.extend(petritype::limits_contradictions(
            kind,
            limits,
            (absolute, relative),
        ));
        let missing: Vec<&str> = ["absolute_tolerance", "relative_tolerance"]
            .into_iter()
            .filter(|name| given(place, name).is_none())
            .collect();
        if kind == QuantityKind::Real && !missing.is_empty() {
            let missing = missing.join("` and its `");
            found.push(format!("a real place carries its `{missing}`"));
        }
        match (capacity, minimum, absolute, relative) {
            (Ok(capacity), Ok(minimum), Ok(absolute_tolerance), Ok(relative_tolerance))
                if found.is_empty() =>
            {
                Ok(PlaceQuantity {
                    kind,
                    capacity,
                    minimum,
                    absolute_tolerance,
                    relative_tolerance,
                })
            }
            _ => Err(found),
        }
    }
}

/// What an arc on a quantitative place carries, written in the arc itself.
#[derive(Debug, Clone, PartialEq)]
pub enum ArcAmount {
    /// `"amount": 0.5`: what each firing takes, reads or puts, or what holds the
    /// transition of an inhibitor arc back once it is there; on a batch
    /// transition, of one time.
    Fixed(Amount),
    /// `"amount": "extent"`: the transition's binding function gives the amount
    /// of this name at each firing, on an arc that takes or puts, and the arcs
    /// that share it move the same.
    Named {
        /// The amount's name.
        name: String,
        /// The least one firing moves through the arc, where it declares one.
        at_least: Option<AmountLimit>,
        /// The most, where it declares one.
        at_most: Option<AmountLimit>,
    },
    /// `"amount": "all"`, on an arc that reads: a survey, which holds nothing.
    All {
        /// The least it hands, where it declares one; it may be below 0.
        at_least: Option<Amount>,
    },
    /// No `amount`, on an output arc: the transition function gives it, within
    /// `at_least` and `at_most`, both always written.
    Left {
        /// The least.
        at_least: AmountLimit,
        /// The most; `None` for `"any"`.
        at_most: Option<AmountLimit>,
    },
}

/// Its numbers are finite, so it is equal to itself.
impl Eq for ArcAmount {}

/// A limit of an arc whose amount is chosen at each firing: a number of its
/// place's kind, or the net parameter of this name, `{"parameter": "load"}`.
pub type AmountLimit = BindingBound<Amount>;

/// Writes a limit's own form.
struct Written<'a>(&'a AmountLimit);

impl Serialize for Written<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        match self.0 {
            BindingBound::Number(number) => number.serialize(serializer),
            BindingBound::Parameter(name) => {
                let mut named = serializer.serialize_map(Some(1))?;
                named.serialize_entry("parameter", name)?;
                named.end()
            }
        }
    }
}

impl Serialize for ArcAmount {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut arc = serializer.serialize_map(None)?;
        match self {
            ArcAmount::Fixed(amount) => arc.serialize_entry("amount", amount)?,
            ArcAmount::Named {
                name,
                at_least,
                at_most,
            } => {
                arc.serialize_entry("amount", name)?;
                for (key, limit) in [("at_least", at_least), ("at_most", at_most)] {
                    if let Some(limit) = limit {
                        arc.serialize_entry(key, &Written(limit))?;
                    }
                }
            }
            ArcAmount::All { at_least } => {
                arc.serialize_entry("amount", "all")?;
                if let Some(least) = at_least {
                    arc.serialize_entry("at_least", least)?;
                }
            }
            ArcAmount::Left { at_least, at_most } => {
                arc.serialize_entry("at_least", &Written(at_least))?;
                match at_most {
                    Some(most) => arc.serialize_entry("at_most", &Written(most))?,
                    None => arc.serialize_entry("at_most", "any")?,
                }
            }
        }
        arc.end()
    }
}

/// What a quantitative place holds, its **level** (PROTOCOL.md §5.3): its entry in
/// a marking, and what each line that changes it tells it is left with, so that a
/// reader replaces the level it has and never adds or subtracts. Each is a number of
/// the place's kind, and a port's counts the firings of both nets.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Level {
    /// What is present.
    pub amount: Amount,
    /// What firings reserved, in flight or between tries took from it.
    pub out: Amount,
    /// The room they reserved in it beyond that; written exactly for a place that
    /// declares a capacity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coming: Option<Amount>,
    /// The most that one of them reads there; absent where none does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reading: Option<Amount>,
}

/// Its numbers are finite, so it is equal to itself.
impl Eq for Level {}

impl Level {
    /// The wire's form of a level as the net has it.
    pub fn of(level: petritype::AnyLevel) -> Level {
        fn of<Q: Copy>(level: petritype::Level<Q>, amount: impl Fn(Q) -> Amount) -> Level {
            Level {
                amount: amount(level.amount),
                out: amount(level.out),
                coming: level.capacity.map(|_| amount(level.coming)),
                reading: level.reading.map(amount),
            }
        }
        match level {
            petritype::AnyLevel::Whole(level) => of(level, Amount::Whole),
            petritype::AnyLevel::Real(level) => of(level, Amount::Real),
        }
    }
}

/// An amount a firing moves along one arc, or reads and holds until it ends
/// (PROTOCOL.md §5.2, §7.1, §8): a batch firing's whole amount, every time counted;
/// and of one left to the transition function the most, for which room is kept,
/// until the firing lands.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FiringAmount {
    /// The arc's name.
    pub arc: String,
    /// The quantitative place, or the subnet place of a port.
    pub place: String,
    /// The port of the subnet place `place`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<String>,
    /// Whether the firing takes it, reads it or puts it.
    pub does: AmountDoes,
    /// How much.
    pub amount: Amount,
    /// What the place holds once the line's change is done: written in a line and in
    /// an answer's landed firing, and neither in a state nor in the log.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<Level>,
}

/// Its numbers are finite, so it is equal to itself.
impl Eq for FiringAmount {}

/// What a firing does with a [`FiringAmount`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AmountDoes {
    /// Takes it.
    Take,
    /// Reads it, and holds it until it ends.
    Read,
    /// Puts it.
    Put,
}

/// The amount a [`Waiting`](super::Waiting) of kind `free_token` names in place of a
/// token (PROTOCOL.md §5): what a transition would take, once what others read there
/// ends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WaitingAmount {
    /// The quantitative place, or the subnet place whose port it is.
    pub place: String,
    /// The port, for an amount at one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<String>,
    /// How much it would take.
    pub amount: Amount,
}

/// Its number is finite, so it is equal to itself.
impl Eq for WaitingAmount {}

/// What an arc does where it stands, as far as its amount goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Moves {
    Takes,
    Reads,
    Inhibits,
    Puts,
    /// A word this version does not know.
    Unknown,
}

impl Moves {
    fn words(self) -> &'static str {
        match self {
            Moves::Takes => " on an arc that takes",
            Moves::Reads => " on an arc that reads",
            Moves::Inhibits => " on an arc that inhibits",
            Moves::Puts | Moves::Unknown => "",
        }
    }
}

impl ArcAmount {
    /// Reads what `arc` carries of an amount, its numbers as they are spelt until
    /// its place is known ([`at`](ArcAmount::at)); `None` for an arc that shows
    /// none. An output arc with a limit that no arc of tokens has, a net
    /// parameter or a number with a fraction, shows one; another range may be
    /// of either.
    pub(super) fn parse(arc: &Map<String, Value>, moves: Moves) -> Result<Option<Self>, String> {
        let [least, most] = ["at_least", "at_most"].map(|name| given(arc, name));
        let Some(amount) = given(arc, "amount") else {
            let of_an_amount = |limit: &Value| {
                limit.is_f64()
                    || limit
                        .as_object()
                        .is_some_and(|named| named.contains_key("parameter"))
            };
            let shows_one = [least, most].into_iter().flatten().any(of_an_amount);
            return match (least, most) {
                _ if moves != Moves::Puts || !shows_one => Ok(None),
                (Some(least), Some(most)) => ArcAmount::left(least, most).map(Some),
                _ => Err(NO_AMOUNT_PUT.to_owned()),
            };
        };
        let read = match amount {
            Value::String(name) if name == "all" => {
                if !matches!(moves, Moves::Reads | Moves::Unknown) {
                    return Err(format!("an `amount` of \"all\"{}", moves.words()));
                }
                if most.is_some() {
                    return Err("an `amount` of \"all\", a survey, and `at_most`".to_owned());
                }
                let least = least.map(|least| carried_in(least, "a survey's at_least"));
                ArcAmount::All {
                    at_least: least.transpose()?,
                }
            }
            Value::String(name) => {
                if name.is_empty() || matches!(moves, Moves::Reads | Moves::Inhibits) {
                    return Err(format!("an `amount` of {name:?}{}", moves.words()));
                }
                ArcAmount::Named {
                    name: name.clone(),
                    at_least: least.map(limit_in).transpose()?,
                    at_most: most.map(limit_in).transpose()?,
                }
            }
            number => {
                let limits = [("at_least", least), ("at_most", most)];
                if let Some((name, _)) = limits.into_iter().find(|(_, limit)| limit.is_some()) {
                    return Err(format!("a fixed `amount` and `{name}`"));
                }
                ArcAmount::Fixed(carried_in(number, "an amount")?)
            }
        };
        read.fault().map_or(Ok(Some(read)), Err)
    }

    /// An amount left to the transition function, `least` and `most` as given.
    fn left(least: &Value, most: &Value) -> Result<Self, String> {
        let at_most = match most {
            Value::String(any) if any == "any" => None,
            limit => Some(limit_in(limit)?),
        };
        let read = ArcAmount::Left {
            at_least: limit_in(least)?,
            at_most,
        };
        read.fault().map_or(Ok(read), Err)
    }

    /// This at a place of `kind`, each number as one of that kind, or why no arc
    /// there carries it.
    pub(super) fn at(self, kind: QuantityKind) -> Result<Self, String> {
        let number = |number: Amount, what| number.spelt_for(kind, what);
        let limit = |limit: AmountLimit, what| match limit {
            BindingBound::Number(limit) => number(limit, what).map(BindingBound::Number),
            named => Ok(named),
        };
        let least = |given: Option<AmountLimit>| given.map(|given| limit(given, "the at_least"));
        let most = |given: Option<AmountLimit>| given.map(|given| limit(given, "the at_most"));
        let read = match self {
            ArcAmount::Fixed(amount) => ArcAmount::Fixed(number(amount, "the amount")?),
            ArcAmount::Named {
                name,
                at_least,
                at_most,
            } => ArcAmount::Named {
                name,
                at_least: least(at_least).transpose()?,
                at_most: most(at_most).transpose()?,
            },
            ArcAmount::All { at_least } => ArcAmount::All {
                at_least: at_least
                    .map(|given| number(given, "the at_least"))
                    .transpose()?,
            },
            ArcAmount::Left { at_least, at_most } => ArcAmount::Left {
                at_least: limit(at_least, "the at_least")?,
                at_most: most(at_most).transpose()?,
            },
        };
        read.fault().map_or(Ok(read), Err)
    }

    /// What no arc declares of its numbers, or `None`: an amount or a most of 0 or
    /// below, a least below 0, a survey's excepted, and a least above its most.
    fn fault(&self) -> Option<String> {
        let (least, most) = match self {
            ArcAmount::Fixed(amount) => {
                let nothing = !above_0(*amount);
                return nothing.then(|| format!("an `amount` of {amount}: it is above 0"));
            }
            ArcAmount::All { .. } => return None,
            ArcAmount::Named {
                at_least, at_most, ..
            } => (at_least.as_ref(), at_most.as_ref()),
            ArcAmount::Left { at_least, at_most } => (Some(at_least), at_most.as_ref()),
        };
        let number = |limit: Option<&AmountLimit>| match limit {
            Some(BindingBound::Number(number)) => Some(*number),
            _ => None,
        };
        let (least, most) = (number(least), number(most));
        if let Some(most) = most.filter(|most| !above_0(*most)) {
            return Some(format!("an `at_most` of {most}: a most is above 0"));
        }
        if let Some(least) = least.filter(|least| compared(*least, ZERO) == Some(Ordering::Less)) {
            return Some(format!("an `at_least` of {least}: a least is 0 or more"));
        }
        let (least, most) = (least?, most?);
        (compared(least, most) == Some(Ordering::Greater))
            .then(|| format!("a least of {least} above a most of {most}"))
    }

    /// What a refusal says of it on `place`, which holds tokens.
    pub(super) fn on_a_place_of_tokens(&self, place: &str) -> String {
        match self {
            ArcAmount::Left { at_least, at_most } => {
                let mut limits = [Some(at_least), at_most.as_ref()].into_iter().flatten();
                if limits.any(|limit| matches!(limit, BindingBound::Parameter(_))) {
                    "a limit that is a net parameter: an output arc's range is of numbers"
                } else {
                    "a limit that is no whole number: tokens are counted"
                }
                .to_owned()
            }
            _ => format!("an `amount`, and place {place:?} holds tokens"),
        }
    }
}

/// What an output arc on a quantitative place shows none of.
pub(super) const NO_AMOUNT_PUT: &str = "neither `amount` nor both `at_least` and `at_most`";

const ZERO: Amount = Amount::Whole(0);

fn above_0(amount: Amount) -> bool {
    compared(amount, ZERO) == Some(Ordering::Greater)
}

/// Two amounts by their numbers, of one kind or, before their place is known, of
/// two.
fn compared(first: Amount, second: Amount) -> Option<Ordering> {
    let real = |amount| match amount {
        Amount::Whole(whole) => whole as f64,
        Amount::Real(real) => real,
    };
    match (first, second) {
        (Amount::Whole(first), Amount::Whole(second)) => Some(first.cmp(&second)),
        _ => real(first).partial_cmp(&real(second)),
    }
}

/// A member of an object, `null` being absent.
pub(super) fn given<'a>(object: &'a Map<String, Value>, name: &str) -> Option<&'a Value> {
    object.get(name).filter(|value| !value.is_null())
}

/// `value` as a number, `what` naming what an arc carries, in a refusal that
/// says `carries` before it.
fn carried_in(value: &Value, what: &str) -> Result<Amount, String> {
    Amount::deserialize(value).map_err(|_| format!("{what} that is no number: {value}"))
}

/// `value` as a number, `what` naming it in a refusal.
fn number_in(value: &Value, what: &str) -> Result<Amount, String> {
    Amount::deserialize(value).map_err(|_| format!("{what} is a number, not {value}"))
}

/// `value` as a limit.
fn limit_in(value: &Value) -> Result<AmountLimit, String> {
    match value {
        Value::Object(named) if named.len() == 1 => match named.get("parameter") {
            Some(Value::String(name)) => Some(BindingBound::Parameter(name.clone())),
            _ => None,
        },
        number => Amount::deserialize(number).ok().map(BindingBound::Number),
    }
    .ok_or_else(|| {
        format!("a limit that is no number and no {{\"parameter\": a net parameter}}: {value}")
    })
}
