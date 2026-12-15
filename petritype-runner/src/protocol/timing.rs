//! Timings on the wire: what a topology's transition says its timing and
//! its net-time deadline are.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::time::{iso8601, parse_iso8601};

/// A transition's timing, or its net-time deadline, on the wire
/// (PROTOCOL.md §5.1), in a filter's shape: `{"function": "after",
/// "length": 300.0}`; `{"function": "every", "length": 300.0}`, with
/// `"anchor": "<instant>"` only when one was given; `{"function":
/// "daily_at", "time": "08:00", "utc_offset": "+01:00"}`, the time and the
/// offset as declared; and a designer's by its name alone, `{"function":
/// "opening_hours"}`. A length is a number of seconds. An argument that is
/// a net parameter is `{"parameter": "<name>"}` in its place.
///
/// Read with [`Timing::parse`], which a topology's transitions are read
/// with too (its `Deserialize`): a function this reader does not know is a
/// designer's, and members that do not fit the function refuse the timing.
#[derive(Debug, Clone, PartialEq)]
pub enum Timing {
    /// `after`: due its length after the start.
    After {
        /// The length, in seconds.
        length: TimingArgument<f64>,
    },
    /// `every`: due on the grid of lengths from the anchor.
    Every {
        /// The length, in seconds.
        length: TimingArgument<f64>,
        /// The anchor, an instant as the wire writes one, when one was
        /// given.
        anchor: Option<TimingArgument<String>>,
    },
    /// `daily_at`: due at a time of day, at a fixed offset from UTC.
    DailyAt {
        /// The time of day, `HH:MM` or `HH:MM:SS`, as declared.
        time: TimingArgument<String>,
        /// The offset from UTC, `+HH:MM` or `-HH:MM`, as declared.
        utc_offset: TimingArgument<String>,
    },
    /// `doubling`: a wait between tries alone, its length after the first
    /// try, doubled after each.
    Doubling {
        /// The length, in seconds.
        length: TimingArgument<f64>,
    },
    /// A designer's timing function, by its name.
    Function {
        /// Its name.
        name: String,
    },
}

/// An argument of a standard [`Timing`]: a value, or the net parameter of
/// this name, `{"parameter": "<name>"}`.
#[derive(Debug, Clone, PartialEq)]
pub enum TimingArgument<T> {
    /// A fixed value.
    Value(T),
    /// The net parameter of this name.
    Parameter(String),
}

impl<T: Serialize> Serialize for TimingArgument<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        match self {
            TimingArgument::Value(value) => value.serialize(serializer),
            TimingArgument::Parameter(name) => {
                let mut map = serializer.serialize_map(Some(1))?;
                map.serialize_entry("parameter", name)?;
                map.end()
            }
        }
    }
}

impl Timing {
    /// Reads a timing: an object whose `function` is a string of one
    /// character or more, a member given as `null` being absent (§2).
    /// `after` has `length` alone; `every` has `length` and, if given,
    /// `anchor`; `daily_at` has `time` and `utc_offset`; any other function
    /// is a designer's, with nothing beside its name. A length is a number
    /// of seconds, 0 or more, and more than 0 for `every`; an anchor is an
    /// instant as the wire writes one; a time and an offset are strings;
    /// each may instead be `{"parameter"}`, a string of one character or
    /// more, alone.
    ///
    /// # Errors
    ///
    /// What is wrong with the shape.
    pub fn parse(value: &Value) -> Result<Timing, String> {
        let Value::Object(object) = value else {
            return Err("a timing is an object".into());
        };
        let object: Map<String, Value> = object
            .iter()
            .filter(|(_, member)| !member.is_null())
            .map(|(name, member)| (name.clone(), member.clone()))
            .collect();
        let Some(function) = object.get("function") else {
            return Err("a timing has a \"function\"".into());
        };
        let Value::String(function) = function else {
            return Err("a timing's \"function\" is a string".into());
        };
        if function.is_empty() {
            return Err("a timing's \"function\" is named by the empty string".into());
        }
        let (required, optional): (&[&str], &[&str]) = match function.as_str() {
            "after" => (&["length"], &[]),
            "every" => (&["length"], &["anchor"]),
            "daily_at" => (&["time", "utc_offset"], &[]),
            "doubling" => (&["length"], &[]),
            _ => (&[], &[]),
        };
        if let Some(unknown) = object.keys().find(|member| {
            *member != "function"
                && !required.contains(&member.as_str())
                && !optional.contains(&member.as_str())
        }) {
            return Err(format!("timing {function:?} has no {unknown:?}"));
        }
        if let Some(missing) = required
            .iter()
            .find(|member| !object.contains_key(**member))
        {
            return Err(format!("timing {function:?} needs a {missing:?}"));
        }
        let length = |least_above_zero: bool| {
            argument(&object["length"], "length", |value| {
                value
                    .as_f64()
                    .filter(|seconds| {
                        seconds.is_finite()
                            && if least_above_zero {
                                *seconds > 0.0
                            } else {
                                *seconds >= 0.0
                            }
                    })
                    .ok_or_else(|| {
                        format!(
                            "timing {function:?} has a \"length\" that is a number of seconds, \
                             {}",
                            if least_above_zero {
                                "more than 0"
                            } else {
                                "0 or more"
                            }
                        )
                    })
            })
        };
        let text = |member: &str| {
            argument(&object[member], member, |value| {
                value
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| format!("timing {function:?} has a {member:?} that is a string"))
            })
        };
        match function.as_str() {
            "after" => Ok(Timing::After {
                length: length(false)?,
            }),
            "every" => Ok(Timing::Every {
                length: length(true)?,
                anchor: object
                    .get("anchor")
                    .map(|anchor| {
                        argument(anchor, "anchor", |value| {
                            value
                                .as_str()
                                .filter(|text| parse_iso8601(text).is_some())
                                .map(str::to_owned)
                                .ok_or_else(|| {
                                    "timing \"every\" has an \"anchor\" that is an instant \
                                     written YYYY-MM-DDTHH:MM:SS.mmmZ"
                                        .to_owned()
                                })
                        })
                    })
                    .transpose()?,
            }),
            "daily_at" => Ok(Timing::DailyAt {
                time: text("time")?,
                utc_offset: text("utc_offset")?,
            }),
            "doubling" => Ok(Timing::Doubling {
                length: length(true)?,
            }),
            name => Ok(Timing::Function {
                name: name.to_owned(),
            }),
        }
    }

    /// The function's name, as it is written first.
    pub fn function(&self) -> &str {
        match self {
            Timing::After { .. } => "after",
            Timing::Every { .. } => "every",
            Timing::DailyAt { .. } => "daily_at",
            Timing::Doubling { .. } => "doubling",
            Timing::Function { name } => name,
        }
    }

    /// The wire's form of a timing the core holds: a length in seconds, an
    /// anchor as the wire writes an instant, a time and an offset as
    /// declared.
    pub(crate) fn of(timing: &petritype::Timing) -> Timing {
        fn length(length: &petritype::TimingArgument<std::time::Duration>) -> TimingArgument<f64> {
            match length {
                petritype::TimingArgument::Value(length) => {
                    TimingArgument::Value(length.as_secs_f64())
                }
                petritype::TimingArgument::Parameter(name) => {
                    TimingArgument::Parameter(name.clone())
                }
            }
        }
        fn text<T>(
            argument: &petritype::TimingArgument<T>,
            write: impl Fn(&T) -> String,
        ) -> TimingArgument<String> {
            match argument {
                petritype::TimingArgument::Value(value) => TimingArgument::Value(write(value)),
                petritype::TimingArgument::Parameter(name) => {
                    TimingArgument::Parameter(name.clone())
                }
            }
        }
        match timing.info() {
            petritype::TimingInfo::After { length: after } => Timing::After {
                length: length(after),
            },
            petritype::TimingInfo::Every {
                length: every,
                anchor,
            } => Timing::Every {
                length: length(every),
                anchor: anchor.map(|anchor| text(anchor, |instant| iso8601(*instant))),
            },
            petritype::TimingInfo::DailyAt { time, utc_offset } => Timing::DailyAt {
                time: text(time, String::clone),
                utc_offset: text(utc_offset, String::clone),
            },
            petritype::TimingInfo::Doubling { length: doubling } => Timing::Doubling {
                length: length(doubling),
            },
            petritype::TimingInfo::Function(function) => Timing::Function {
                name: function.name().to_owned(),
            },
            // A timing this runner does not know yet: by the words its
            // drawing gives it, as a designer's is known by its name.
            _ => Timing::Function {
                name: timing.to_string(),
            },
        }
    }
}

/// One argument of a timing: `{"parameter": "<name>"}` alone, or what
/// `value` reads.
fn argument<T>(
    given: &Value,
    member: &str,
    value: impl FnOnce(&Value) -> Result<T, String>,
) -> Result<TimingArgument<T>, String> {
    let Value::Object(object) = given else {
        return value(given).map(TimingArgument::Value);
    };
    match (object.len(), object.get("parameter")) {
        (1, Some(Value::String(name))) if !name.is_empty() => {
            Ok(TimingArgument::Parameter(name.clone()))
        }
        _ => Err(format!(
            "a timing's {member:?} given as a parameter is {{\"parameter\": \"<name>\"}} alone"
        )),
    }
}

impl Serialize for Timing {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("function", self.function())?;
        match self {
            Timing::After { length } | Timing::Doubling { length } => {
                map.serialize_entry("length", length)?;
            }
            Timing::Every { length, anchor } => {
                map.serialize_entry("length", length)?;
                if let Some(anchor) = anchor {
                    map.serialize_entry("anchor", anchor)?;
                }
            }
            Timing::DailyAt { time, utc_offset } => {
                map.serialize_entry("time", time)?;
                map.serialize_entry("utc_offset", utc_offset)?;
            }
            Timing::Function { .. } => {}
        }
        map.end()
    }
}

/// Read as [`Timing::parse`] reads one.
impl<'de> Deserialize<'de> for Timing {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::Object(Map::deserialize(deserializer)?);
        Timing::parse(&value).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Each timing reads as written and writes back the same, an argument
    /// given as a parameter included, and a function this reader does not
    /// know is a designer's.
    #[test]
    fn a_timing_reads_strictly_and_writes_what_it_has() {
        for written in [
            json!({"function": "after", "length": 300.0}),
            json!({"function": "after", "length": {"parameter": "delay"}}),
            json!({"function": "every", "length": 0.5}),
            json!({"function": "every", "length": 60.0, "anchor": "2027-01-15T09:00:07.000Z"}),
            json!({"function": "every", "length": {"parameter": "period"},
                   "anchor": {"parameter": "from"}}),
            json!({"function": "daily_at", "time": "08:00", "utc_offset": "+01:00"}),
            json!({"function": "daily_at", "time": {"parameter": "opening"},
                   "utc_offset": "-05:30"}),
            json!({"function": "opening_hours"}),
        ] {
            let timing = Timing::parse(&written).unwrap();
            assert_eq!(serde_json::to_value(&timing).unwrap(), written);
            let read: Timing = serde_json::from_value(written).unwrap();
            assert_eq!(read, timing);
        }
        let without_anchor = json!({"function": "every", "length": 60, "anchor": null});
        assert_eq!(
            serde_json::to_value(Timing::parse(&without_anchor).unwrap()).unwrap(),
            json!({"function": "every", "length": 60.0}),
            "a null member is absent, and a whole length is written as a number of seconds"
        );
    }

    /// Members that do not fit the function refuse the timing.
    #[test]
    fn a_timing_of_no_shape_is_refused() {
        for refused in [
            json!("after"),
            json!({"length": 5}),
            json!({"function": 3}),
            json!({"function": ""}),
            json!({"function": "after"}),
            json!({"function": "after", "length": -1}),
            json!({"function": "after", "length": "5"}),
            json!({"function": "after", "length": 5, "anchor": "2027-01-15T09:00:07.000Z"}),
            json!({"function": "every", "length": 0}),
            json!({"function": "every", "length": 5, "anchor": "nine o'clock"}),
            json!({"function": "daily_at", "time": "08:00"}),
            json!({"function": "daily_at", "time": 8, "utc_offset": "+01:00"}),
            json!({"function": "after", "length": {"parameter": ""}}),
            json!({"function": "after", "length": {"parameter": "delay", "also": 1}}),
            json!({"function": "after", "length": {"name": "delay"}}),
            json!({"function": "opening_hours", "time": "08:00"}),
        ] {
            assert!(Timing::parse(&refused).is_err(), "{refused}");
        }
    }
}
