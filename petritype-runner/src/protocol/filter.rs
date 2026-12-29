//! Filters on the wire: which tokens a query, a projection or an arc keeps.

use petritype::{Comparison, KeyValue, Operand};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

/// A filter on the wire (PROTOCOL.md §13.2): one object with `"function"`
/// first. The standard ones, `{"function": "greater_than", "key": "weight",
/// "value": 20.0}` with `"parameter": name` in place of `value`, `one_of`
/// with `"values"`, `all_of` with `"filters"`, `absent` and `present`
/// with the key alone, and `nothing_in_flight_inside`, an arc's alone, with
/// nothing beside it; a designer's filter by its name alone, with
/// `"over": "all"` for a filter over all.
///
/// Read with [`Filter::parse`], which a topology's arcs are read with too
/// (its `Deserialize`): a filter with no `function`, or whose members do
/// not fit its function, is refused. Whether a request may carry it (a
/// designer's, which the runner does not have, may not) is the
/// translation's to say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Filter {
    /// `equal` and the five other comparisons.
    Compare {
        /// How.
        comparison: Comparison,
        /// The key's name.
        key: String,
        /// A fixed value or a net parameter by name.
        operand: Operand,
    },
    /// `one_of`.
    OneOf {
        /// The key's name.
        key: String,
        /// The values, at least one.
        values: Vec<KeyValue>,
    },
    /// `all_of`.
    AllOf {
        /// The filters, at least one.
        filters: Vec<Filter>,
    },
    /// `absent`.
    Absent {
        /// The key's name.
        key: String,
    },
    /// `present`.
    Present {
        /// The key's name.
        key: String,
    },
    /// `nothing_in_flight_inside`.
    NothingInFlightInside,
    /// A designer's filter, by its name: of one token, or over all the
    /// tokens of an arc whose count is all.
    Function {
        /// Its name.
        name: String,
        /// Whether it is over all the tokens (`"over": "all"`).
        over_all: bool,
    },
}

/// The members each standard function has beside `function`.
fn members(function: &str) -> Option<&'static [&'static str]> {
    Some(match function {
        "one_of" => &["key", "values"],
        "all_of" => &["filters"],
        "absent" | "present" => &["key"],
        "nothing_in_flight_inside" => &[],
        _ if Comparison::named(function).is_some() => &["key", "value", "parameter"],
        _ => return None,
    })
}

impl Filter {
    /// Reads a filter (PROTOCOL.md §13.2): an object whose `function` is a
    /// string, with the members its function has and no other, a member
    /// given as `null` being absent (§2). A
    /// comparison has a string `key` of one character or more and exactly one of `value`, a string,
    /// a whole number, true or false, or a finite number with a fraction,
    /// and `parameter`, a string; `one_of` a `key` and a non-empty list
    /// `values` of such values; `all_of` a non-empty list `filters` of
    /// filters; `absent` and `present` a `key`; `nothing_in_flight_inside`
    /// none. Any other
    /// function is a designer's, with nothing beside its name but, for a
    /// filter over all, `"over": "all"`.
    ///
    /// # Errors
    ///
    /// What is wrong with the shape, for an `invalid_params` answer.
    pub fn parse(value: &Value) -> Result<Filter, String> {
        let Value::Object(object) = value else {
            return Err("a filter is an object".into());
        };
        // A member given as `null` is absent, everywhere on the wire.
        let object: Map<String, Value> = object
            .iter()
            .filter(|(_, member)| !member.is_null())
            .map(|(name, member)| (name.clone(), member.clone()))
            .collect();
        let Some(function) = object.get("function") else {
            return Err("a filter has a \"function\"".into());
        };
        let Value::String(function) = function else {
            return Err("a filter's \"function\" is a string".into());
        };
        let allowed = members(function).unwrap_or(&["over"]);
        if let Some(unknown) = object
            .keys()
            .find(|member| *member != "function" && !allowed.contains(&member.as_str()))
        {
            return Err(format!("filter {function:?} has no {unknown:?}"));
        }
        let key = || match object.get("key") {
            Some(Value::String(key)) if key.is_empty() => Err(petritype::FilterRefusal::EmptyKey {
                function: function.clone(),
            }
            .to_string()),
            Some(Value::String(key)) => Ok(key.clone()),
            _ => Err(format!("filter {function:?} needs a string \"key\"")),
        };
        if let Some(comparison) = Comparison::named(function) {
            let operand = match (object.get("value"), object.get("parameter")) {
                (Some(value), None) => Operand::Value(key_value(value).ok_or_else(|| {
                    format!(
                        "filter {function:?} has a \"value\" that is not a string, a number or \
                         true or false"
                    )
                })?),
                (None, Some(Value::String(parameter))) => Operand::Parameter(parameter.clone()),
                (None, Some(_)) => {
                    return Err(format!(
                        "filter {function:?} has a \"parameter\" that is not a string"
                    ));
                }
                (Some(_), Some(_)) => {
                    return Err(format!(
                        "filter {function:?} has a \"value\" or a \"parameter\", not both"
                    ));
                }
                (None, None) => {
                    return Err(format!(
                        "filter {function:?} needs a \"value\" or a \"parameter\""
                    ));
                }
            };
            return Ok(Filter::Compare {
                comparison,
                key: key()?,
                operand,
            });
        }
        match function.as_str() {
            "one_of" => {
                let values = object
                    .get("values")
                    .and_then(Value::as_array)
                    .filter(|values| !values.is_empty())
                    .and_then(|values| values.iter().map(key_value).collect::<Option<Vec<_>>>())
                    .ok_or(
                        "filter \"one_of\" needs a non-empty list \"values\" of strings, numbers \
                         and true or false",
                    )?;
                Ok(Filter::OneOf {
                    key: key()?,
                    values,
                })
            }
            "all_of" => {
                let filters = object
                    .get("filters")
                    .and_then(Value::as_array)
                    .filter(|filters| !filters.is_empty())
                    .ok_or("filter \"all_of\" needs a non-empty list \"filters\"")?;
                Ok(Filter::AllOf {
                    filters: filters
                        .iter()
                        .map(Filter::parse)
                        .collect::<Result<_, _>>()?,
                })
            }
            "absent" => Ok(Filter::Absent { key: key()? }),
            "present" => Ok(Filter::Present { key: key()? }),
            "nothing_in_flight_inside" => Ok(Filter::NothingInFlightInside),
            name => {
                let over_all = match object.get("over") {
                    None => false,
                    Some(Value::String(over)) if over == "all" => true,
                    Some(_) => return Err(format!("filter {name:?}'s \"over\" is \"all\"")),
                };
                Ok(Filter::Function {
                    name: name.to_owned(),
                    over_all,
                })
            }
        }
    }

    /// The function's name, as it is written first.
    pub fn function(&self) -> &str {
        match self {
            Filter::Compare { comparison, .. } => comparison.name(),
            Filter::OneOf { .. } => "one_of",
            Filter::AllOf { .. } => "all_of",
            Filter::Absent { .. } => "absent",
            Filter::Present { .. } => "present",
            Filter::NothingInFlightInside => "nothing_in_flight_inside",
            Filter::Function { name, .. } => name,
        }
    }
}

impl Serialize for Filter {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("function", self.function())?;
        match self {
            Filter::Compare { key, operand, .. } => {
                map.serialize_entry("key", key)?;
                match operand {
                    Operand::Value(value) => map.serialize_entry("value", value)?,
                    Operand::Parameter(name) => map.serialize_entry("parameter", name)?,
                }
            }
            Filter::OneOf { key, values } => {
                map.serialize_entry("key", key)?;
                map.serialize_entry("values", values)?;
            }
            Filter::AllOf { filters } => map.serialize_entry("filters", filters)?,
            Filter::Absent { key } | Filter::Present { key } => map.serialize_entry("key", key)?,
            Filter::NothingInFlightInside => {}
            Filter::Function { over_all, .. } => {
                if *over_all {
                    map.serialize_entry("over", "all")?;
                }
            }
        }
        map.end()
    }
}

/// Read as [`Filter::parse`] reads one: a topology's filter of a shape
/// that does not fit its function is refused, as a request's is.
impl<'de> Deserialize<'de> for Filter {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::Object(Map::deserialize(deserializer)?);
        Filter::parse(&value).map_err(serde::de::Error::custom)
    }
}

/// A JSON value as a key value: a string, an integer that fits an `i64`, a
/// boolean, or a finite number with a fraction (PROTOCOL.md §13.1); `None`
/// for anything else.
pub(crate) fn key_value(value: &Value) -> Option<KeyValue> {
    match value {
        Value::String(value) => Some(KeyValue::Str(value.clone())),
        Value::Number(number) => match number.as_i64() {
            Some(whole) => Some(KeyValue::Int(whole)),
            None => number
                .as_f64()
                .filter(|fraction| fraction.is_finite())
                .map(KeyValue::Float),
        },
        Value::Bool(value) => Some(KeyValue::Bool(*value)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    use crate::protocol::{Does, ListOf, Topology, to_value};

    /// Every shape of the brief's, read and written back as it was, with
    /// `function` first.
    #[test]
    fn a_filter_reads_strictly_and_writes_what_it_has() {
        let shapes = [
            json!({"function": "greater_than", "key": "weight", "value": 20.5}),
            json!({"function": "greater_than", "key": "weight", "parameter": "limit"}),
            json!({"function": "one_of", "key": "zone", "values": [7, 9]}),
            json!({"function": "all_of", "filters": [
                {"function": "present", "key": "courier"},
                {"function": "at_most", "key": "weight", "parameter": "limit"}]}),
            json!({"function": "absent", "key": "courier"}),
            json!({"function": "nothing_in_flight_inside"}),
            json!({"function": "two_heaviest", "over": "all"}),
            json!({"function": "even_zone"}),
        ];
        for shape in shapes {
            let filter = Filter::parse(&shape).unwrap();
            assert_eq!(to_value(&filter), shape);
            let text = serde_json::to_string(&filter).unwrap();
            assert!(text.starts_with("{\"function\":"), "{text}");
        }
        assert_eq!(
            Filter::parse(
                &json!({"function": "absent", "key": "courier", "value": null,
                                  "over": null})
            )
            .unwrap(),
            Filter::Absent {
                key: "courier".into()
            },
            "a member given as null is absent"
        );
        assert!(
            Filter::parse(&json!({"function": "equal", "key": "zone", "value": null})).is_err(),
            "and so a comparison with a null value has none"
        );
        assert_eq!(
            Filter::parse(&json!({"function": "greater_than", "key": "weight", "value": 20}))
                .unwrap(),
            Filter::Compare {
                comparison: Comparison::GreaterThan,
                key: "weight".into(),
                operand: Operand::Value(KeyValue::Int(20)),
            }
        );
        for bad in [
            json!(null),
            json!({}),
            json!({"key": "zone", "values": [7]}),
            json!({"function": 3}),
            json!({"function": "equal", "key": "zone"}),
            json!({"function": "equal", "value": 7}),
            json!({"function": "equal", "key": "zone", "value": 7, "parameter": "home"}),
            json!({"function": "equal", "key": "zone", "value": [7]}),
            json!({"function": "equal", "key": "zone", "parameter": 7}),
            json!({"function": "equal", "key": "zone", "value": 7, "values": [7]}),
            json!({"function": "one_of", "key": "zone", "values": []}),
            json!({"function": "one_of", "key": "zone", "values": [null]}),
            json!({"function": "one_of", "key": "zone", "value": 7}),
            json!({"function": "all_of", "filters": []}),
            json!({"function": "all_of", "filters": [{"key": "zone"}]}),
            json!({"function": "absent"}),
            json!({"function": "absent", "key": ""}),
            json!({"function": "present", "key": "courier", "value": 1}),
            json!({"function": "equal_to_input", "key": "name", "input": "Orders",
                   "input_key": "courier"}),
            json!({"function": "even_zone", "key": "zone"}),
            json!({"function": "nothing_in_flight_inside", "key": "zone"}),
            json!({"function": "nothing_in_flight_inside", "over": "all"}),
            json!({"function": "two_heaviest", "over": "some"}),
        ] {
            assert!(Filter::parse(&bad).is_err(), "{bad}");
        }
    }

    /// A topology is read with the same reading: what an arc does that
    /// this version does not know is kept, and a filter that does not fit
    /// its function is refused.
    #[test]
    fn a_topology_keeps_an_unknown_word_and_refuses_a_filter_of_no_shape() {
        let arcs = |filter: Value| {
            json!({
                "places": [{"name": "Shelf", "type_name": "Book", "serializable": true}],
                "transitions": [{"name": "Glance", "detail": {"params": []}, "auto_concurrency": 1,
                                 "per_thread": 1, "priority": 0.0, "runs": "thread",
                                 "waits_for_launch": false, "real_time_limit": 300.0, "tries": 1, "switched_off_when_failed": false}],
                "tie_break": "first_declared",
                "arcs": [
                    {"name": "book", "place": "Shelf", "transition": "Glance", "direction": "in",
                     "does": "glance", "count": 1, "filter": filter},
                    {"name": "books", "place": "Shelf", "transition": "Glance", "direction": "in",
                     "does": "read", "list_of": "all", "at_least": 0}
                ]
            })
        };
        let topology: Topology =
            serde_json::from_value(arcs(json!({"function": "shelved_lately"}))).unwrap();
        let arc = &topology.arcs[0];
        assert_eq!(arc.does, Some(Does::Other("glance".into())));
        assert_eq!(
            arc.filter,
            Some(Filter::Function {
                name: "shelved_lately".into(),
                over_all: false
            })
        );
        assert_eq!(
            (
                &topology.arcs[1].does,
                topology.arcs[1].list_of,
                topology.arcs[1].at_least.clone()
            ),
            (
                &Some(Does::Read),
                Some(ListOf::All),
                Some(petritype::BindingBound::Number(0))
            )
        );
        assert_eq!(to_value(&topology.arcs[0])["does"], json!("glance"));
        assert!(
            serde_json::from_value::<Topology>(arcs(json!({"key": "title", "near": 2}))).is_err(),
            "a filter with no function"
        );
    }
}
