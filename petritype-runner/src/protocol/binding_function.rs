//! Binding functions on the wire: what a topology's transition says its
//! binding function is.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

/// A transition's binding function on the wire (PROTOCOL.md §5.1, §13.5),
/// in a filter's shape: `{"function": "as_much_as_fits", "arc": "parcels"}`, or
/// `"amount": "extent"` in place of the arc, an amount its transition's arcs name;
/// `{"function": "declaration_order", "arcs": ["a", "b"]}` and `even_shares`
/// alike, the arcs as named, `[]` naming none, so every arc of all;
/// `{"function": "cut_to_limits", "binding_function": {"function":
/// "heaviest_two"}}`, the designer's function whose answer is cut; and a
/// designer's by its name alone, `{"function": "heaviest_two"}`, what it reads
/// not listed. The arcs it decides are marked on each, `chosen_by`, and each
/// carries its own limits ([`TopologyArc`](super::TopologyArc)).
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
    },
    /// `as_much_as_fits` of an amount: the most that fits at every arc that
    /// names it.
    AsMuchAsFitsOfAnAmount {
        /// The amount it gives, as the arcs name it.
        amount: String,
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
    /// `cut_to_limits`: what a designer's function decides, of whose answer it
    /// keeps the first tokens up to each arc's most.
    CutToLimits {
        /// The name of the designer's function.
        cuts: String,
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
    /// `as_much_as_fits` has `arc` or `amount` alone, a string of one character or
    /// more;
    /// `declaration_order` and `even_shares` have `arcs` alone, a list of
    /// strings of one character or more, empty for none; `cut_to_limits` has
    /// `binding_function` alone, a designer's; any other function is a
    /// designer's, with nothing beside its name.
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
        let required: &[&str] = match function.as_str() {
            "as_much_as_fits" if object.contains_key("amount") => &["amount"],
            "as_much_as_fits" => &["arc"],
            "declaration_order" | "even_shares" => &["arcs"],
            "cut_to_limits" => &["binding_function"],
            _ => &[],
        };
        let old: Vec<&str> = ["least", "most"]
            .into_iter()
            .filter(|bound| object.contains_key(*bound))
            .collect();
        if function == "as_much_as_fits" && !old.is_empty() {
            return Err(format!(
                "binding function \"as_much_as_fits\" has no {} of its own: the arc it decides \
                 carries its limits, at_least and at_most",
                old.join(" and no ")
            ));
        }
        if let Some(unknown) = object
            .keys()
            .find(|member| *member != "function" && !required.contains(&member.as_str()))
        {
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
            "as_much_as_fits" => match (object.get("arc"), object.get("amount")) {
                (Some(Value::String(arc)), _) if !arc.is_empty() => {
                    Ok(BindingFunction::AsMuchAsFits { arc: arc.clone() })
                }
                (_, Some(Value::String(amount))) if !amount.is_empty() => {
                    Ok(BindingFunction::AsMuchAsFitsOfAnAmount {
                        amount: amount.clone(),
                    })
                }
                _ => Err(format!(
                    "binding function \"as_much_as_fits\" has an {:?} that is a string of one \
                     character or more",
                    required[0]
                )),
            },
            "declaration_order" => Ok(BindingFunction::DeclarationOrder { arcs: arcs()? }),
            "even_shares" => Ok(BindingFunction::EvenShares { arcs: arcs()? }),
            "cut_to_limits" => match BindingFunction::parse(&object["binding_function"])? {
                BindingFunction::Function { name } => {
                    Ok(BindingFunction::CutToLimits { cuts: name })
                }
                other => Err(format!(
                    "binding function \"cut_to_limits\" has a \"binding_function\" that is a \
                     designer's, not {:?}",
                    other.function()
                )),
            },
            name => Ok(BindingFunction::Function {
                name: name.to_owned(),
            }),
        }
    }

    /// The function's name, as it is written first.
    pub fn function(&self) -> &str {
        match self {
            BindingFunction::AsMuchAsFits { .. }
            | BindingFunction::AsMuchAsFitsOfAnAmount { .. } => "as_much_as_fits",
            BindingFunction::DeclarationOrder { .. } => "declaration_order",
            BindingFunction::EvenShares { .. } => "even_shares",
            BindingFunction::CutToLimits { .. } => "cut_to_limits",
            BindingFunction::Function { name } => name,
        }
    }

    /// The wire's form of a binding function the core holds, its members as
    /// declared. "As much as fits" names an arc of its transition's `inputs`, or
    /// else an amount.
    pub(crate) fn of(function: &petritype::BindingFunction, inputs: &[String]) -> BindingFunction {
        match function.info() {
            petritype::BindingFunctionInfo::AsMuchAsFits { arc }
                if !inputs.iter().any(|input| input == arc) =>
            {
                BindingFunction::AsMuchAsFitsOfAnAmount {
                    amount: arc.to_owned(),
                }
            }
            petritype::BindingFunctionInfo::AsMuchAsFits { arc } => BindingFunction::AsMuchAsFits {
                arc: arc.to_owned(),
            },
            petritype::BindingFunctionInfo::DeclarationOrder { arcs } => {
                BindingFunction::DeclarationOrder {
                    arcs: arcs.to_vec(),
                }
            }
            petritype::BindingFunctionInfo::EvenShares { arcs } => BindingFunction::EvenShares {
                arcs: arcs.to_vec(),
            },
            petritype::BindingFunctionInfo::CutToLimits { cuts } => BindingFunction::CutToLimits {
                cuts: cuts.to_owned(),
            },
            // A designer's, and a binding function this runner does not
            // know yet, by its name.
            _ => BindingFunction::Function {
                name: function.name().to_owned(),
            },
        }
    }
}

impl Serialize for BindingFunction {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("function", self.function())?;
        match self {
            BindingFunction::AsMuchAsFits { arc } => map.serialize_entry("arc", arc)?,
            BindingFunction::AsMuchAsFitsOfAnAmount { amount } => {
                map.serialize_entry("amount", amount)?;
            }
            BindingFunction::DeclarationOrder { arcs } | BindingFunction::EvenShares { arcs } => {
                map.serialize_entry("arcs", arcs)?;
            }
            BindingFunction::CutToLimits { cuts } => {
                let cut = BindingFunction::Function { name: cuts.clone() };
                map.serialize_entry("binding_function", &cut)?;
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
    /// byte for byte, the designer's a cut one holds included, and a function
    /// this reader does not know is a designer's.
    #[test]
    fn a_binding_function_reads_strictly_and_writes_what_it_has() {
        for written in [
            r#"{"function":"heaviest_two"}"#,
            r#"{"function":"as_much_as_fits","arc":"a"}"#,
            r#"{"function":"cut_to_limits","binding_function":{"function":"heaviest_two"}}"#,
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
        let read = json!({"function": "as_much_as_fits", "arc": "a", "least": null});
        assert_eq!(
            BindingFunction::parse(&read).unwrap(),
            BindingFunction::AsMuchAsFits { arc: "a".into() },
            "a null member is absent"
        );
        let read = json!({"function": "cut_to_limits",
                          "binding_function": {"function": "heaviest_two"}});
        assert_eq!(
            BindingFunction::parse(&read).unwrap(),
            BindingFunction::CutToLimits {
                cuts: "heaviest_two".into()
            }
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
                json!({"function": "as_much_as_fits", "arc": "a", "least": 1}),
                "binding function \"as_much_as_fits\" has no least of its own: the arc it decides \
                 carries its limits, at_least and at_most",
            ),
            (
                json!({"function": "as_much_as_fits", "arc": "a", "least": 1,
                       "most": {"parameter": "high"}}),
                "binding function \"as_much_as_fits\" has no least and no most of its own: the \
                 arc it decides carries its limits, at_least and at_most",
            ),
            (
                json!({"function": "cut_to_limits"}),
                "binding function \"cut_to_limits\" needs \"binding_function\"",
            ),
            (
                json!({"function": "cut_to_limits", "binding_function": "heaviest_two"}),
                "a binding function is an object",
            ),
            (
                json!({"function": "cut_to_limits",
                       "binding_function": {"function": "even_shares", "arcs": []}}),
                "binding function \"cut_to_limits\" has a \"binding_function\" that is a \
                 designer's, not \"even_shares\"",
            ),
            (
                json!({"function": "cut_to_limits", "arcs": [],
                       "binding_function": {"function": "heaviest_two"}}),
                "binding function \"cut_to_limits\" has no \"arcs\"",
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
