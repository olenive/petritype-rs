//! The answers to `describe` and to the reads other than `get_state`.

use petritype::KeyValue;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{FailureKind, InnerNet, PathStep, PlaceName, Produced, Token};

/// The answer to `describe` (PROTOCOL.md §6.1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Describe {
    /// Always 3 here ([`PROTOCOL_VERSION`](super::PROTOCOL_VERSION)).
    pub protocol_version: u32,
    /// `"rust"`.
    pub runtime: String,
    /// The runner crate's version.
    pub runtime_version: String,
    /// The nets this binary carries.
    pub nets: Vec<NetDescription>,
}

/// One net in [`Describe`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NetDescription {
    /// What `load` names it by.
    pub name: String,
    /// What it is for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// `"manual"`, `"24/7"`, `"batch"` or `"cron"`: a hosting hint, which
    /// the contract marks optional and this runner always writes (read as
    /// absent when left out since 2026-12-07; until then required).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// The cron expression, for `"cron"` only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<String>,
    /// The load parameters it takes.
    pub params: Vec<ParamDescription>,
}

/// One load parameter in [`NetDescription`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParamDescription {
    /// The key in `load {params}`.
    pub name: String,
    /// For display, for example `"u32"`.
    pub type_name: String,
    /// Whether `load` must supply it.
    pub required: bool,
    /// Used when `load` does not supply it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
}

/// The answer to `get_place_tokens`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlaceTokens {
    /// The place asked for, or the subnet place of the port asked for.
    pub place: String,
    /// The port asked for, beside its subnet place (§12.7).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<String>,
    /// The version the page reflects.
    pub marking_version: u64,
    /// The true count.
    pub count: usize,
    /// How many tokens the connection's filter lets through, while one is
    /// set; the page and `has_more` are then of those (§13.4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matching: Option<usize>,
    /// Where the page starts.
    pub offset: usize,
    /// The page size used, after clamping.
    pub limit: usize,
    /// The page.
    pub tokens: Vec<Token>,
    /// Whether tokens follow this page.
    pub has_more: bool,
    /// The inner net's path, for a page of an inner net.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<Vec<PathStep>>,
    /// The inner net's nested id, for a page of an inner net.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nested_id: Option<String>,
}

/// The answer to `get_token`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TokenValue {
    /// The id asked for.
    pub id: String,
    /// The place holding it.
    pub place: String,
    /// The place's type name.
    pub type_name: String,
    /// The value, as JSON or as text.
    #[serde(flatten)]
    pub value: TokenBody,
    /// The inner net's path, for a token of an inner net.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<Vec<PathStep>>,
    /// The inner net's nested id, for a token of an inner net.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nested_id: Option<String>,
    /// The nets the token holds, if any (§12.2).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nets: Vec<InnerNet>,
    /// The firings that hold it, as a token entry gives them; omitted for
    /// a token that is free.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held_by: Vec<super::Holder>,
}

/// A token's full value: JSON on a serializable place, `Debug` text
/// otherwise.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TokenBody {
    /// `kind: "json"`.
    Json {
        /// The token as JSON.
        value: Value,
    },
    /// `kind: "text"`.
    Text {
        /// The token's `Debug`, untruncated.
        text: String,
    },
}

/// The answer to `query` (PROTOCOL.md §13.3).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueryResult {
    /// The version the answer reflects.
    pub marking_version: u64,
    /// How many tokens matched.
    pub count: usize,
    /// The first `token_limit` of them, in place order then token order.
    pub matches: Vec<QueryMatch>,
}

/// One token a `query` found.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueryMatch {
    /// Where it is: its place, or the subnet place of its port.
    pub place: String,
    /// Its port, for a match in a port place (§12.7).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<String>,
    /// The token entry, keys included.
    pub token: Token,
    /// Its JSON value, where its place is serializable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub json: Option<Value>,
}

/// The answer to `distinct` (PROTOCOL.md §13.3).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DistinctResult {
    /// The version the answer reflects.
    pub marking_version: u64,
    /// The key asked about.
    pub key: String,
    /// Its values, in order of first appearance.
    pub values: Vec<KeyValue>,
}

/// One entry of `get_log` (PROTOCOL.md §8). Read, an entry of a failed
/// firing that leaves out its `error`, which the protocol always sends
/// there, is refused, naming it (since 2026-12-07).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "UncheckedLogEntry")]
pub struct LogEntry {
    /// From 1, one per landed firing.
    pub seq: u64,
    /// The firing's id in its net, as its `launched` gave it.
    pub firing: u64,
    /// The transition.
    pub transition: String,
    /// When the body started.
    pub started_at: String,
    /// How long until it landed.
    pub duration_ms: f64,
    /// `"fired"` or `"failed"`.
    pub outcome: String,
    /// `[place, id]` taken, a port by `{"place", "port"}` (§12.7).
    pub consumed: Vec<(PlaceName, String)>,
    /// `[place, id]` produced, a port by `{"place", "port"}`.
    pub produced: Vec<(PlaceName, String)>,
    /// The failure's text, for `"failed"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// For a firing inside an inner net: its path when it fired (§8).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<Vec<PathStep>>,
    /// For a firing inside an inner net: its nested id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nested_id: Option<String>,
}

/// A [`LogEntry`] as read, before it is checked for what the protocol
/// always sends.
#[derive(Deserialize)]
struct UncheckedLogEntry {
    seq: u64,
    firing: u64,
    transition: String,
    started_at: String,
    duration_ms: f64,
    outcome: String,
    consumed: Vec<(PlaceName, String)>,
    produced: Vec<(PlaceName, String)>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    path: Option<Vec<PathStep>>,
    #[serde(default)]
    nested_id: Option<String>,
}

impl TryFrom<UncheckedLogEntry> for LogEntry {
    type Error = String;

    fn try_from(entry: UncheckedLogEntry) -> Result<LogEntry, String> {
        if entry.outcome == "failed" && entry.error.is_none() {
            return Err(format!(
                "missing field `error` on the log entry of failed firing {}, which the \
                 protocol always sends there",
                entry.firing
            ));
        }
        Ok(LogEntry {
            seq: entry.seq,
            firing: entry.firing,
            transition: entry.transition,
            started_at: entry.started_at,
            duration_ms: entry.duration_ms,
            outcome: entry.outcome,
            consumed: entry.consumed,
            produced: entry.produced,
            error: entry.error,
            path: entry.path,
            nested_id: entry.nested_id,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A log entry of a failed firing always carries its `error`, and one
    /// that leaves it out is refused, naming it (since 2026-12-07); an
    /// entry of a firing that landed carries none.
    #[test]
    fn a_failed_firing_s_log_entry_without_its_error_is_refused() {
        let entry = |outcome: &str| {
            json!({"seq": 1, "firing": 7, "transition": "Sort", "started_at": "2026-12-07T09:00:00.000Z",
                   "duration_ms": 3.1, "outcome": outcome, "consumed": [["Receiving", "4"]],
                   "produced": []})
        };
        let fired: LogEntry = serde_json::from_value(entry("fired")).unwrap();
        assert_eq!(fired.error, None);
        let mut failed = entry("failed");
        failed["error"] = json!("Cracked pot broke");
        let read: LogEntry = serde_json::from_value(failed.clone()).unwrap();
        assert_eq!(read.error.as_deref(), Some("Cracked pot broke"));
        assert_eq!(
            serde_json::to_value(&read).unwrap(),
            failed,
            "written as read"
        );
        let refusal = serde_json::from_value::<LogEntry>(entry("failed"))
            .unwrap_err()
            .to_string();
        assert!(
            refusal.contains("missing field `error` on the log entry of failed firing 7"),
            "{refusal}"
        );
    }
}

/// The answer to `fire` and `step` (PROTOCOL.md §6.3, since 2026-12-07):
/// the firings the request launched, in launch order, possibly none.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Firings {
    /// Each firing launched.
    pub firings: Vec<Fired>,
    /// The loaded net's version as the answer is written.
    pub marking_version: u64,
    /// Whether the net runs.
    pub running: bool,
}

/// The answer to `press` (PROTOCOL.md §6.6): `pressed`, with the firing of
/// a control that fires, or `nothing` with the control's reason.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pressed {
    /// `"pressed"` or `"nothing"`.
    pub status: String,
    /// Why nothing was done, for `"nothing"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The firing a control that fires launched (since 2026-12-07).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub firings: Option<Vec<Fired>>,
    /// The loaded net's version after the press's events.
    pub marking_version: u64,
}

/// One firing a request launched, as its answer names it (PROTOCOL.md
/// §6.3): its id and transition in the net it is in, that net's address
/// when it is a net inside the loaded one, and its end when it had ended as
/// the answer was written.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Fired {
    /// Its id in its net.
    pub firing: u64,
    /// Its transition's name in its net.
    pub transition: String,
    /// The path to its net, for a firing in a net inside (§12.3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<Vec<PathStep>>,
    /// The nested id of its net, for a firing in a net inside.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nested_id: Option<String>,
    /// How it ended, once it has: absent while it is in flight.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<FiringStatus>,
    /// What it produced, as its `landed` gave it, for one that landed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub produced: Option<Vec<Produced>>,
    /// The kind of its failure, as its `failed` gave it, for one that
    /// failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<FailureKind>,
    /// The text of its failure, as its `failed` gave it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// How a [`Fired`] ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FiringStatus {
    /// It landed.
    Landed,
    /// It failed.
    Failed,
}
