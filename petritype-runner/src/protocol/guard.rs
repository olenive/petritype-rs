//! Guards on the wire: what a topology's transition says its guard is.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

/// A transition's guard on the wire (PROTOCOL.md §5.1, §13.5), in a
/// filter's shape: `{"function": "same_key", "arcs": [{"arc": "parcel",
/// "key": "zone"}, {"arc": "van", "key": "zone"}]}`, `{"function":
/// "all_of", "guards": [..]}`, and a designer's by its name alone,
/// `{"function": "fits"}`, what it reads not listed.
///
/// Read with [`Guard::parse`], which a topology's transitions are read
/// with too (its `Deserialize`): a function this reader does not know is a
/// designer's, and members that do not fit the function refuse the guard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Guard {
    /// `same_key`: two input arcs, each with a key of its place.
    SameKey {
        /// The two arcs and their keys, as written.
        arcs: [ArcKey; 2],
    },
    /// `all_of`: every one of these guards.
    AllOf {
        /// The guards, at least one.
        guards: Vec<Guard>,
    },
    /// A designer's guard, by its name.
    Function {
        /// Its name.
        name: String,
    },
}

/// One side of a `same_key`: an input arc's name and a key of its place.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ArcKey {
    /// The arc's name.
    pub arc: String,
    /// The key's name.
    pub key: String,
}

impl Guard {
    /// Reads a guard: an object whose `function` is a string of one
    /// character or more, a member given as `null` being absent (§2).
    /// `same_key` has `arcs` alone, a list of two objects of a string
    /// `arc` and a string `key`, each of one character or more, the two
    /// arcs different; `all_of` has `guards` alone, a non-empty list of
    /// guards; any other function is a designer's, with nothing beside its
    /// name.
    ///
    /// # Errors
    ///
    /// What is wrong with the shape.
    pub fn parse(value: &Value) -> Result<Guard, String> {
        let Value::Object(object) = value else {
            return Err("a guard is an object".into());
        };
        let object: Map<String, Value> = object
            .iter()
            .filter(|(_, member)| !member.is_null())
            .map(|(name, member)| (name.clone(), member.clone()))
            .collect();
        let Some(function) = object.get("function") else {
            return Err("a guard has a \"function\"".into());
        };
        let Value::String(function) = function else {
            return Err("a guard's \"function\" is a string".into());
        };
        if function.is_empty() {
            return Err("a guard's \"function\" is named by the empty string".into());
        }
        let allowed: &[&str] = match function.as_str() {
            "same_key" => &["arcs"],
            "all_of" => &["guards"],
            _ => &[],
        };
        if let Some(unknown) = object
            .keys()
            .find(|member| *member != "function" && !allowed.contains(&member.as_str()))
        {
            return Err(format!("guard {function:?} has no {unknown:?}"));
        }
        match function.as_str() {
            "same_key" => {
                let sides = object
                    .get("arcs")
                    .and_then(Value::as_array)
                    .filter(|sides| sides.len() == 2)
                    .ok_or("guard \"same_key\" needs a list \"arcs\" of two arcs")?;
                let side = |side: &Value| -> Result<ArcKey, String> {
                    let name = |member: &str| match side.get(member) {
                        Some(Value::String(name)) if !name.is_empty() => Ok(name.clone()),
                        _ => Err(format!(
                            "each arc of guard \"same_key\" has a string {member:?} of one \
                             character or more"
                        )),
                    };
                    match side.as_object() {
                        Some(side) if side.len() == 2 => {}
                        _ => {
                            return Err(
                                "each arc of guard \"same_key\" is {\"arc\", \"key\"}".into()
                            );
                        }
                    }
                    Ok(ArcKey {
                        arc: name("arc")?,
                        key: name("key")?,
                    })
                };
                let arcs = [side(&sides[0])?, side(&sides[1])?];
                if arcs[0].arc == arcs[1].arc {
                    return Err(format!(
                        "guard \"same_key\" pairs arc {:?} with itself",
                        arcs[0].arc
                    ));
                }
                Ok(Guard::SameKey { arcs })
            }
            "all_of" => {
                let guards = object
                    .get("guards")
                    .and_then(Value::as_array)
                    .filter(|guards| !guards.is_empty())
                    .ok_or("guard \"all_of\" needs a non-empty list \"guards\"")?;
                Ok(Guard::AllOf {
                    guards: guards.iter().map(Guard::parse).collect::<Result<_, _>>()?,
                })
            }
            name => Ok(Guard::Function {
                name: name.to_owned(),
            }),
        }
    }

    /// The function's name, as it is written first.
    pub fn function(&self) -> &str {
        match self {
            Guard::SameKey { .. } => "same_key",
            Guard::AllOf { .. } => "all_of",
            Guard::Function { name } => name,
        }
    }

    /// The wire's form of a guard the core holds.
    pub(crate) fn of(guard: &petritype::GuardInfo) -> Guard {
        match guard {
            petritype::GuardInfo::SameKey { arcs } => Guard::SameKey {
                arcs: arcs.clone().map(|side| ArcKey {
                    arc: side.arc,
                    key: side.key,
                }),
            },
            petritype::GuardInfo::AllOf { guards } => Guard::AllOf {
                guards: guards.iter().map(Guard::of).collect(),
            },
            other => Guard::Function {
                name: other.name().to_owned(),
            },
        }
    }
}

impl Serialize for Guard {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("function", self.function())?;
        match self {
            Guard::SameKey { arcs } => map.serialize_entry("arcs", arcs)?,
            Guard::AllOf { guards } => map.serialize_entry("guards", guards)?,
            Guard::Function { .. } => {}
        }
        map.end()
    }
}

/// Read as [`Guard::parse`] reads one.
impl<'de> Deserialize<'de> for Guard {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::Object(Map::deserialize(deserializer)?);
        Guard::parse(&value).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Each guard reads as written and writes back the same, and a function
    /// this reader does not know is a designer's.
    #[test]
    fn a_guard_reads_strictly_and_writes_what_it_has() {
        for written in [
            json!({"function": "same_key",
                   "arcs": [{"arc": "parcel", "key": "zone"}, {"arc": "van", "key": "zone"}]}),
            json!({"function": "all_of", "guards": [
                {"function": "same_key",
                 "arcs": [{"arc": "parcel", "key": "zone"}, {"arc": "van", "key": "zone"}]},
                {"function": "fits"}]}),
            json!({"function": "fits"}),
        ] {
            let guard = Guard::parse(&written).unwrap();
            assert_eq!(serde_json::to_value(&guard).unwrap(), written);
            let read: Guard = serde_json::from_value(written).unwrap();
            assert_eq!(read, guard);
        }
    }

    /// Members that do not fit the function refuse the guard.
    #[test]
    fn a_guard_of_no_shape_is_refused() {
        for refused in [
            json!("fits"),
            json!({"arcs": []}),
            json!({"function": 3}),
            json!({"function": ""}),
            json!({"function": "fits", "reads": ["parcel"]}),
            json!({"function": "same_key", "arcs": [{"arc": "parcel", "key": "zone"}]}),
            json!({"function": "same_key",
                   "arcs": [{"arc": "parcel", "key": "zone"}, {"arc": "parcel", "key": "id"}]}),
            json!({"function": "same_key",
                   "arcs": [{"arc": "parcel", "key": "zone"}, {"arc": "van", "key": ""}]}),
            json!({"function": "same_key",
                   "arcs": [{"arc": "parcel", "key": "zone", "also": 1},
                            {"arc": "van", "key": "zone"}]}),
            json!({"function": "same_key", "key": "zone"}),
            json!({"function": "all_of", "guards": []}),
            json!({"function": "all_of", "guards": [{"no": "function"}]}),
        ] {
            assert!(Guard::parse(&refused).is_err(), "{refused}");
        }
    }
}
