//! Binding functions on the wire: what a topology's transition says its
//! binding function is.

use petritype::BindingBound;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

/// A transition's binding function on the wire (PROTOCOL.md §5.1, §13.5),
/// in a filter's shape: `{"function": "as_much_as_fits", "arc": "parcels",
/// "least": 1, "most": {"parameter": "load"}}`, the least and the most only
/// where given; `{"function": "declaration_order", "arcs": ["a", "b"]}` and
/// `even_shares` alike, the arcs as named, `[]` naming none, so every arc of
/// all; and a designer's by its name alone, `{"function": "heaviest_two"}`,
/// what it reads not listed. A bound is a whole number or a net parameter,
/// `{"parameter": "<name>"}`. The arcs it decides are marked on each,
/// `chosen_by` ([`TopologyArc`](super::TopologyArc)).
///
/// Read with [`BindingFunction::parse`], which a topology's transitions are
/// read with too (its `Deserialize`): a function this reader does not know
/// is a designer's, and members that do not fit the function refuse it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BindingFunction {
    /// `as_much_as_fits`: the most that fits along one arc of all.
    AsMuchAsFits {
        /// The arc it decides, as named.
        arc: String,
        /// Its least, 0 or more, where given.
        least: Option<BindingBound>,
        /// Its most, 1 or more, where given.
        most: Option<BindingBound>,
    },
    /// `declaration_order`: as much as fits along each arc it decides, in
    /// the order its transition declares them.
    DeclarationOrder {
        /// The arcs of all it names, as named; none for every one.
        arcs: Vec<String>,
    },
    /// `even_shares`: each arc it decides its least, then a token more in
    /// turn while one fits.
    EvenShares {
        /// The arcs of all it names, as named; none for every one.
        arcs: Vec<String>,
    },
    /// A designer's binding function, by its name.
    Function {
        /// Its name.
        name: String,
    },
}

impl BindingFunction {
    /// Reads a binding function: an object whose `function` is a string of
    /// one character or more, a member given as `null` being absent (§2).
    /// `as_much_as_fits` has `arc`, a string of one character or more, and,
    /// if given, `least`, a whole number of 0 or more, and `most`, one of 1
    /// or more, each instead `{"parameter"}`, a string of one character or
    /// more, alone; `declaration_order` and `even_shares` have `arcs` alone,
    /// a list of strings of one character or more, empty for none; any
    /// other function is a designer's, with nothing beside its name.
    ///
    /// # Errors
    ///
    /// What is wrong with the shape.
    pub fn parse(value: &Value) -> Result<BindingFunction, String> {
        let Value::Object(object) = value else {
            return Err("a binding function is an object".into());
        };
        let object: Map<String, Value> = object
            .iter()
            .filter(|(_, member)| !member.is_null())
            .map(|(name, member)| (name.clone(), member.clone()))
            .collect();
        let Some(function) = object.get("function") else {
            return Err("a binding function has a \"function\"".into());
        };
        let Value::String(function) = function else {
            return Err("a binding function's \"function\" is a string".into());
        };
        if function.is_empty() {
            return Err("a binding function's \"function\" is named by the empty string".into());
        }
        let (required, optional): (&[&str], &[&str]) = match function.as_str() {
            "as_much_as_fits" => (&["arc"], &["least", "most"]),
            "declaration_order" | "even_shares" => (&["arcs"], &[]),
            _ => (&[], &[]),
        };
        if let Some(unknown) = object.keys().find(|member| {
            *member != "function"
                && !required.contains(&member.as_str())
                && !optional.contains(&member.as_str())
        }) {
            return Err(format!("binding function {function:?} has no {unknown:?}"));
        }
        if let Some(missing) = required
            .iter()
            .find(|member| !object.contains_key(**member))
        {
            return Err(format!("binding function {function:?} needs {missing:?}"));
        }
        let arcs = || {
            match &object["arcs"] {
                Value::Array(arcs) => arcs
                    .iter()
                    .map(|arc| match arc {
                        Value::String(arc) if !arc.is_empty() => Some(arc.clone()),
                        _ => None,
                    })
                    .collect::<Option<Vec<String>>>(),
                _ => None,
            }
            .ok_or_else(|| {
                format!(
                    "binding function {function:?} has \"arcs\" that is a list of names, each of \
                 one character or more"
                )
            })
        };
        match function.as_str() {
            "as_much_as_fits" => Ok(BindingFunction::AsMuchAsFits {
                arc: match &object["arc"] {
                    Value::String(arc) if !arc.is_empty() => arc.clone(),
                    _ => {
                        return Err(
                            "binding function \"as_much_as_fits\" has an \"arc\" that is a \
                             string of one character or more"
                                .into(),
                        );
                    }
                },
                least: object
                    .get("least")
                    .map(|least| bound(least, "least", 0))
                    .transpose()?,
                most: object
                    .get("most")
                    .map(|most| bound(most, "most", 1))
                    .transpose()?,
            }),
            "declaration_order" => Ok(BindingFunction::DeclarationOrder { arcs: arcs()? }),
            "even_shares" => Ok(BindingFunction::EvenShares { arcs: arcs()? }),
            name => Ok(BindingFunction::Function {
                name: name.to_owned(),
            }),
        }
    }

    /// The function's name, as it is written first.
    pub fn function(&self) -> &str {
        match self {
            BindingFunction::AsMuchAsFits { .. } => "as_much_as_fits",
            BindingFunction::DeclarationOrder { .. } => "declaration_order",
            BindingFunction::EvenShares { .. } => "even_shares",
            BindingFunction::Function { name } => name,
        }
    }

    /// The wire's form of a binding function the core holds, its members as
    /// declared.
    pub(crate) fn of(function: &petritype::BindingFunction) -> BindingFunction {
        match function.info() {
            petritype::BindingFunctionInfo::AsMuchAsFits { arc, least, most } => {
                BindingFunction::AsMuchAsFits {
                    arc: arc.to_owned(),
                    least: least.cloned(),
                    most: most.cloned(),
                }
            }
            petritype::BindingFunctionInfo::DeclarationOrder { arcs } => {
                BindingFunction::DeclarationOrder {
                    arcs: arcs.to_vec(),
                }
            }
            petritype::BindingFunctionInfo::EvenShares { arcs } => BindingFunction::EvenShares {
                arcs: arcs.to_vec(),
            },
            // A designer's, and a binding function this runner does not
            // know yet, by its name.
            _ => BindingFunction::Function {
                name: function.name().to_owned(),
            },
        }
    }
}

/// A bound of `as_much_as_fits`, its `member` `least` or `most`:
/// `{"parameter": "<name>"}` alone, or a whole number of `lowest` or more
/// that a `u32` holds.
fn bound(given: &Value, member: &str, lowest: u32) -> Result<BindingBound, String> {
    if let Value::Object(object) = given {
        return match (object.len(), object.get("parameter")) {
            (1, Some(Value::String(name))) if !name.is_empty() => {
                Ok(BindingBound::Parameter(name.clone()))
            }
            _ => Err(format!(
                "a binding function's {member:?} given as a parameter is \
                 {{\"parameter\": \"<name>\"}} alone"
            )),
        };
    }
    given
        .as_u64()
        .and_then(|number| u32::try_from(number).ok())
        .filter(|number| *number >= lowest)
        .map(BindingBound::Number)
        .ok_or_else(|| {
            format!(
                "binding function \"as_much_as_fits\" has a {member:?} that is a whole number, \
                 {lowest} or more, or {{\"parameter\": \"<name>\"}}"
            )
        })
}

/// A bound as the wire writes it: the number, or `{"parameter": name}`.
struct Bound<'a>(&'a BindingBound);

impl Serialize for Bound<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        match self.0 {
            BindingBound::Number(number) => serializer.serialize_u32(*number),
            BindingBound::Parameter(name) => {
                let mut map = serializer.serialize_map(Some(1))?;
                map.serialize_entry("parameter", name)?;
                map.end()
            }
        }
    }
}

impl Serialize for BindingFunction {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("function", self.function())?;
        match self {
            BindingFunction::AsMuchAsFits { arc, least, most } => {
                map.serialize_entry("arc", arc)?;
                if let Some(least) = least {
                    map.serialize_entry("least", &Bound(least))?;
                }
                if let Some(most) = most {
                    map.serialize_entry("most", &Bound(most))?;
                }
            }
            BindingFunction::DeclarationOrder { arcs } | BindingFunction::EvenShares { arcs } => {
                map.serialize_entry("arcs", arcs)?;
            }
            BindingFunction::Function { .. } => {}
        }
        map.end()
    }
}

/// Read as [`BindingFunction::parse`] reads one.
impl<'de> Deserialize<'de> for BindingFunction {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::Object(Map::deserialize(deserializer)?);
        BindingFunction::parse(&value).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Each binding function reads as written and writes back the same,
    /// byte for byte, a bound given as a parameter included, and a function
    /// this reader does not know is a designer's.
    #[test]
    fn a_binding_function_reads_strictly_and_writes_what_it_has() {
        for written in [
            r#"{"function":"heaviest_two"}"#,
            r#"{"function":"as_much_as_fits","arc":"a"}"#,
            r#"{"function":"as_much_as_fits","arc":"a","least":0,"most":{"parameter":"high"}}"#,
            r#"{"function":"as_much_as_fits","arc":"parcels","least":1,"most":{"parameter":"load"}}"#,
            r#"{"function":"as_much_as_fits","arc":"b","least":{"parameter":"low"},"most":4}"#,
            r#"{"function":"as_much_as_fits","arc":"b","most":2}"#,
            r#"{"function":"declaration_order","arcs":[]}"#,
            r#"{"function":"declaration_order","arcs":["b","a"]}"#,
            r#"{"function":"even_shares","arcs":["a","b"]}"#,
            r#"{"function":"even_shares","arcs":[]}"#,
        ] {
            let value: Value = serde_json::from_str(written).unwrap();
            let function = BindingFunction::parse(&value).unwrap();
            assert_eq!(serde_json::to_string(&function).unwrap(), written);
            let read: BindingFunction = serde_json::from_str(written).unwrap();
            assert_eq!(read, function);
        }
        let read = BindingFunction::parse(&json!({"function": "as_much_as_fits", "arc": "a",
                                                  "least": null, "most": 3}))
        .unwrap();
        assert_eq!(
            read,
            BindingFunction::AsMuchAsFits {
                arc: "a".into(),
                least: None,
                most: Some(BindingBound::Number(3)),
            },
            "a null member is absent"
        );
        assert_eq!(
            BindingFunction::parse(&json!({"function": "heaviest_two"})).unwrap(),
            BindingFunction::Function {
                name: "heaviest_two".into()
            }
        );
    }

    /// What the Python library's reader refuses, this one refuses: no
    /// name, a designer's with any member, a standard one with a member
    /// missing or one it does not take, and a member of the wrong kind.
    #[test]
    fn a_binding_function_of_no_shape_is_refused() {
        for (refused, said) in [
            (json!("heaviest_two"), "a binding function is an object"),
            (json!({}), "a binding function has a \"function\""),
            (
                json!({"function": 3}),
                "a binding function's \"function\" is a string",
            ),
            (
                json!({"function": ""}),
                "a binding function's \"function\" is named by the empty string",
            ),
            (
                json!({"function": "heaviest_two", "arcs": ["a"]}),
                "binding function \"heaviest_two\" has no \"arcs\"",
            ),
            (
                json!({"function": "as_much_as_fits"}),
                "binding function \"as_much_as_fits\" needs \"arc\"",
            ),
            (
                json!({"function": "as_much_as_fits", "arcs": ["a"]}),
                "binding function \"as_much_as_fits\" has no \"arcs\"",
            ),
            (
                json!({"function": "even_shares"}),
                "binding function \"even_shares\" needs \"arcs\"",
            ),
            (
                json!({"function": "declaration_order", "arcs": ["a"], "most": 1}),
                "binding function \"declaration_order\" has no \"most\"",
            ),
            (
                json!({"function": "as_much_as_fits", "arc": 3}),
                "binding function \"as_much_as_fits\" has an \"arc\" that is a string of one \
                 character or more",
            ),
            (
                json!({"function": "as_much_as_fits", "arc": ""}),
                "binding function \"as_much_as_fits\" has an \"arc\" that is a string of one \
                 character or more",
            ),
            (
                json!({"function": "as_much_as_fits", "arc": "a", "least": -1}),
                "binding function \"as_much_as_fits\" has a \"least\" that is a whole number, \
                 0 or more, or {\"parameter\": \"<name>\"}",
            ),
            (
                json!({"function": "as_much_as_fits", "arc": "a", "most": 0}),
                "binding function \"as_much_as_fits\" has a \"most\" that is a whole number, \
                 1 or more, or {\"parameter\": \"<name>\"}",
            ),
            (
                json!({"function": "as_much_as_fits", "arc": "a", "most": true}),
                "binding function \"as_much_as_fits\" has a \"most\" that is a whole number, \
                 1 or more, or {\"parameter\": \"<name>\"}",
            ),
            (
                json!({"function": "as_much_as_fits", "arc": "a", "most": 1.5}),
                "binding function \"as_much_as_fits\" has a \"most\" that is a whole number, \
                 1 or more, or {\"parameter\": \"<name>\"}",
            ),
            (
                json!({"function": "as_much_as_fits", "arc": "a", "most": {"parameter": ""}}),
                "a binding function's \"most\" given as a parameter is {\"parameter\": \
                 \"<name>\"} alone",
            ),
            (
                json!({"function": "as_much_as_fits", "arc": "a",
                       "least": {"parameter": "low", "also": 1}}),
                "a binding function's \"least\" given as a parameter is {\"parameter\": \
                 \"<name>\"} alone",
            ),
            (
                json!({"function": "even_shares", "arcs": "ab"}),
                "binding function \"even_shares\" has \"arcs\" that is a list of names, each \
                 of one character or more",
            ),
            (
                json!({"function": "even_shares", "arcs": ["a", 1]}),
                "binding function \"even_shares\" has \"arcs\" that is a list of names, each \
                 of one character or more",
            ),
        ] {
            assert_eq!(
                BindingFunction::parse(&refused)
                    .as_ref()
                    .map_err(String::as_str),
                Err(said),
                "{refused}"
            );
        }
    }
}
