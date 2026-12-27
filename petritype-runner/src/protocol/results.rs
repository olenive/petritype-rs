//! The answers to `describe` and to the reads other than `get_state`.

use petritype::KeyValue;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{FailureKind, FiringAmount, InnerNet, PathStep, Produced, Token};

/// The answer to `describe` (PROTOCOL.md §6.1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Describe {
    /// Always 4 here ([`PROTOCOL_VERSION`](super::PROTOCOL_VERSION)).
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
    /// absent when left out).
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
    /// The stamp the page reflects.
    pub marking_stamp: u64,
    /// Whether the loaded net runs (PROTOCOL.md §4).
    pub running: bool,
    /// How often `running` has changed (PROTOCOL.md §4).
    pub running_stamp: u64,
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
    /// The stamp of the net the token is in: an inner net's when the
    /// request names one.
    pub marking_stamp: u64,
    /// Whether the loaded net runs (PROTOCOL.md §4).
    pub running: bool,
    /// How often `running` has changed (PROTOCOL.md §4).
    pub running_stamp: u64,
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
    /// The stamp the answer reflects.
    pub marking_stamp: u64,
    /// Whether the loaded net runs (PROTOCOL.md §4).
    pub running: bool,
    /// How often `running` has changed (PROTOCOL.md §4).
    pub running_stamp: u64,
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
    /// The stamp the answer reflects.
    pub marking_stamp: u64,
    /// Whether the loaded net runs (PROTOCOL.md §4).
    pub running: bool,
    /// How often `running` has changed (PROTOCOL.md §4).
    pub running_stamp: u64,
    /// The key asked about.
    pub key: String,
    /// Its values, in order of first appearance.
    pub values: Vec<KeyValue>,
}

/// How a firing in the log ended (PROTOCOL.md §8): `"landed"` or
/// `"failed"` on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogOutcome {
    /// It landed: its transition function's result is in the net.
    Landed,
    /// It failed: what it took is put back, and the entry carries `error`.
    Failed,
}

/// A token a firing took or placed, as a log entry names it (PROTOCOL.md
/// §8), shaped as a `failed`'s `put_back` ([`PutBack`](super::PutBack)):
/// the arc, the place, `port` beside it for a port place (§12.7), and the
/// token's id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogToken {
    /// The arc's name: an input arc for a token taken, an output arc for
    /// one produced.
    pub arc: String,
    /// The place.
    pub place: String,
    /// The port of the subnet place `place`, for a port place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<String>,
    /// The token's id.
    pub id: String,
}

/// One entry of `get_log` (PROTOCOL.md §8). Read, an entry of a failed
/// firing that leaves out its `error`, which the protocol always sends
/// there, is refused, naming it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "UncheckedLogEntry")]
pub struct LogEntry {
    /// From 1, one per landed firing.
    pub seq: u64,
    /// The firing's id in its net, as its `launched` gave it.
    pub firing: u64,
    /// The transition.
    pub transition: String,
    /// When the transition function started.
    pub started_at: String,
    /// For a timed transition's firing, the due instant it was chosen for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_at: Option<String>,
    /// Its net-time deadline, worked out at its launch, where its
    /// transition declares one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline_at: Option<String>,
    /// For a firing of a transition that fires in batches, how many times
    /// it did the transition, as its first moment told it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub times: Option<u64>,
    /// How long until it landed.
    pub duration_ms: f64,
    /// Whether it landed or failed.
    pub outcome: LogOutcome,
    /// The tokens it took, by input arc; for a firing that failed, those it
    /// put back, which are what it took.
    pub consumed: Vec<LogToken>,
    /// The tokens it placed, by output arc; none for a firing that failed.
    pub produced: Vec<LogToken>,
    /// What the firing moved and read at quantitative places, as its `landed` or
    /// `failed` told it but for the levels; written only when there is some.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub amounts: Vec<FiringAmount>,
    /// The note its transition function set, for a firing that landed with
    /// one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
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
    #[serde(default)]
    due_at: Option<String>,
    #[serde(default)]
    deadline_at: Option<String>,
    #[serde(default)]
    times: Option<u64>,
    duration_ms: f64,
    outcome: LogOutcome,
    consumed: Vec<LogToken>,
    produced: Vec<LogToken>,
    #[serde(default)]
    amounts: Vec<FiringAmount>,
    #[serde(default)]
    note: Option<String>,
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
        if entry.outcome == LogOutcome::Failed && entry.error.is_none() {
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
            due_at: entry.due_at,
            deadline_at: entry.deadline_at,
            times: entry.times,
            duration_ms: entry.duration_ms,
            outcome: entry.outcome,
            consumed: entry.consumed,
            produced: entry.produced,
            amounts: entry.amounts,
            note: entry.note,
            error: entry.error,
            path: entry.path,
            nested_id: entry.nested_id,
        })
    }
}

/// The answer to `fire`, `step` and `launch` (PROTOCOL.md §6.3):
/// the firings the request launched, in launch order, possibly none, and
/// those it reserved. A `launch` in a net inside is answered about that
/// net, as an `inject` there is (§12.3): its stamp, `path` and
/// `nested_id`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Firings {
    /// Each firing launched.
    pub firings: Vec<Fired>,
    /// Each firing reserved, of a transition that waits for its launch, in
    /// the order chosen, shaped as an entry of `firings`; absent when none
    /// was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reserved: Option<Vec<Fired>>,
    /// The stamp of the net the answer is about as it is written: the
    /// loaded net's, or for a launch in a net inside, that net's.
    pub marking_stamp: u64,
    /// Whether the loaded net runs (PROTOCOL.md §4).
    pub running: bool,
    /// How often `running` has changed (PROTOCOL.md §4).
    pub running_stamp: u64,
    /// The path to the net inside a `launch` launched in; absent for the
    /// loaded net.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<Vec<PathStep>>,
    /// The nested id of that net; absent for the loaded net.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nested_id: Option<String>,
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
    /// The firing a control that fires or launches launched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub firings: Option<Vec<Fired>>,
    /// The firing a fire control reserved, of a transition that waits for
    /// its launch, `firings` then empty; absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reserved: Option<Vec<Fired>>,
    /// The loaded net's stamp after the press's events.
    pub marking_stamp: u64,
    /// Whether the loaded net runs (PROTOCOL.md §4).
    pub running: bool,
    /// How often `running` has changed (PROTOCOL.md §4).
    pub running_stamp: u64,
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
    /// What it moved and read at quantitative places, as its `landed` gave it, for
    /// one that landed; written only when there is some.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub amounts: Vec<FiringAmount>,
    /// Its note, as its `landed` gave it, for one that landed with one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The kind of its failure, as its `failed` gave it, for one that
    /// failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<FailureKind>,
    /// The text of its failure, as its `failed` gave it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Whether its cancel was asked and it has not ended: `true` on the wire
    /// once it was, the key absent otherwise (§6.3). This
    /// runner writes no answer while a cancel goes on, and so never `true`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cancel_asked: bool,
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A log entry of a failed firing always carries its `error`, and one
    /// that leaves it out is refused, naming it; an entry of a firing
    /// that landed carries none, and its note when it has one.
    #[test]
    fn a_failed_firing_s_log_entry_without_its_error_is_refused() {
        let entry = |outcome: &str| {
            json!({"seq": 1, "firing": 7, "transition": "Sort", "started_at": "2026-12-07T09:00:00.000Z",
                   "duration_ms": 3.1, "outcome": outcome,
                   "consumed": [{"arc": "parcel", "place": "Receiving", "id": "4"}],
                   "produced": []})
        };
        let landed: LogEntry = serde_json::from_value(entry("landed")).unwrap();
        assert_eq!(landed.error, None);
        assert_eq!(landed.note, None);
        let mut noted = entry("landed");
        noted["note"] = json!("sorted at hub 2");
        let read: LogEntry = serde_json::from_value(noted.clone()).unwrap();
        assert_eq!(read.note.as_deref(), Some("sorted at hub 2"));
        assert_eq!(
            serde_json::to_value(&read).unwrap(),
            noted,
            "written as read"
        );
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

    /// A log entry's outcome is `"landed"` or `"failed"`, and each token it
    /// took or placed an object shaped as a `failed`'s `put_back`, `port`
    /// beside the place for a port place: an entry that says `"fired"`, or
    /// names a token by a `[place, id]` pair, is refused.
    #[test]
    fn a_log_entry_says_landed_and_names_each_token_by_its_arc() {
        let entry = json!({"seq": 1, "firing": 1, "transition": "Stow",
            "started_at": "2026-12-11T09:00:00.000Z", "duration_ms": 0.4, "outcome": "landed",
            "consumed": [{"arc": "crate", "place": "Deck", "id": "1"}],
            "produced": [{"arc": "crate", "place": "Hold", "port": "Hatch", "id": "1"}]});
        let read: LogEntry = serde_json::from_value(entry.clone()).unwrap();
        assert_eq!(read.outcome, LogOutcome::Landed);
        assert_eq!(
            read.produced,
            [LogToken {
                arc: "crate".to_owned(),
                place: "Hold".to_owned(),
                port: Some("Hatch".to_owned()),
                id: "1".to_owned(),
            }]
        );
        assert_eq!(
            serde_json::to_value(&read).unwrap(),
            entry,
            "written as read"
        );
        let mut fired = entry.clone();
        fired["outcome"] = json!("fired");
        assert!(serde_json::from_value::<LogEntry>(fired).is_err());
        let mut pair = entry;
        pair["consumed"] = json!([["Deck", "1"]]);
        assert!(serde_json::from_value::<LogEntry>(pair).is_err());
    }
}
