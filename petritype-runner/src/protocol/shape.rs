//! A topology, or a part of one, that is not of its JSON shape: every field it
//! lacks and every field of another JSON type is told, where a reader stops at the
//! first (`rules/nets-and-tokens.md` 2). What was sent is read once; of what is
//! refused, each field is then read by itself.

use serde_json::{Map, Value};

/// How a `T` is read.
pub(super) struct Shape<T> {
    /// One of the fields every `T` must have, and no others, each as it may be.
    pub(super) least: Value,
    /// Its fields in the order their faults are told; one not listed comes last.
    pub(super) order: &'static [&'static str],
    pub(super) read: fn(&Value) -> Result<T, serde_json::Error>,
}

/// What is wrong with the fields of a `T` that cannot be read.
pub(super) struct Misshapen<T> {
    /// Of each field it lacks.
    pub(super) lacks: Vec<String>,
    /// Of each field that is not as it may be, by its name.
    pub(super) wrong: Vec<(String, String)>,
    /// The `T` of the other fields, those at fault as in the least one.
    pub(super) rest: Option<T>,
}

impl<T> Misshapen<T> {
    /// What it lacks, then what is wrong in it.
    pub(super) fn told(self) -> Vec<String> {
        let wrong = self.wrong.into_iter().map(|(_, why)| why);
        self.lacks.into_iter().chain(wrong).collect()
    }
}

impl<T> Shape<T> {
    /// The `T` that `written` holds, or what is wrong with it, each field told as
    /// one of `called`.
    pub(super) fn read(
        &self,
        written: Value,
        called: impl FnOnce(&Map<String, Value>) -> String,
    ) -> Result<T, Misshapen<T>> {
        let refused = match (self.read)(&written) {
            Ok(read) => return Ok(read),
            Err(refused) => refused.to_string(),
        };
        let (Value::Object(written), Value::Object(least)) = (written, &self.least) else {
            return Err(Misshapen {
                lacks: vec![refused],
                wrong: Vec::new(),
                rest: None,
            });
        };
        let called = called(&written);
        let mut lacks: Vec<(String, String)> = Vec::new();
        let mut wrong = Vec::new();
        let mut rest = least.clone();
        for name in least.keys().filter(|name| !written.contains_key(*name)) {
            let mut without = least.clone();
            without.remove(name);
            let why = (self.read)(&Value::Object(without)).err();
            lacks.extend(why.map(|why| (name.clone(), why.to_string())));
        }
        for (name, value) in written {
            let mut with = least.clone();
            with.insert(name.clone(), value.clone());
            match (self.read)(&Value::Object(with)) {
                Ok(_) => drop(rest.insert(name, value)),
                Err(why) => {
                    let why = format!("field `{name}` of {called}: {why}");
                    wrong.push((name, why));
                }
            }
        }
        let at = |name: &String| {
            let listed = self.order.iter().position(|each| each == name);
            listed.unwrap_or(self.order.len())
        };
        lacks.sort_by_key(|(name, _)| at(name));
        wrong.sort_by_key(|(name, _)| at(name));
        Err(Misshapen {
            lacks: lacks.into_iter().map(|(_, why)| why).collect(),
            wrong,
            rest: (self.read)(&Value::Object(rest)).ok(),
        })
    }
}

/// What a part of the kind `kind` is called: by its `name`, where it has one.
pub(super) fn called(kind: &str, written: &Map<String, Value>) -> String {
    match written.get("name") {
        Some(Value::String(name)) => format!("{kind} {name:?}"),
        _ if kind.starts_with('a') => format!("an {kind}"),
        _ => format!("a {kind}"),
    }
}
