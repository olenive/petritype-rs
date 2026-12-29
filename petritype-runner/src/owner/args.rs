//! Reading a request's parameters.

use serde_json::{Map, Value};

use crate::errors::CoreError;
use crate::protocol::ErrorCode;
use crate::translate::FilterError;

use super::RpcError;

/// A request's parameters, or why they are not usable.
pub(super) type Args = Map<String, Value>;

/// `get_state`'s and `get_place_tokens`'s default page.
const DEFAULT_TOKEN_LIMIT: u64 = 200;
/// The largest page either will send.
const MAX_TOKEN_LIMIT: u64 = 1000;

/// A request's optional `port`: `None` when absent or `null`, and
/// `invalid_params` when it is not a string.
pub(super) fn port_arg(args: &Args) -> Result<Option<&str>, RpcError> {
    match optional(args, "port") {
        None => Ok(None),
        Some(Value::String(port)) => Ok(Some(port)),
        Some(_) => Err(RpcError::new(
            ErrorCode::InvalidParams,
            "\"port\" must be a string",
        )),
    }
}

/// A request's filter that could not be used, as the error it answers.
pub(super) fn filter_error(error: FilterError) -> RpcError {
    RpcError::core(CoreError::Filter(&error))
}

pub(super) fn not_place_names() -> RpcError {
    RpcError::new(
        ErrorCode::InvalidParams,
        "\"places\" is a list of place names and {\"place\", \"port\"} objects",
    )
}

pub(super) fn string_arg<'a>(args: &'a Args, key: &str) -> Result<&'a str, RpcError> {
    match args.get(key) {
        Some(Value::String(value)) => Ok(value),
        _ => Err(RpcError::new(
            ErrorCode::InvalidParams,
            format!("needs a string {key:?}"),
        )),
    }
}

/// An optional field of a request: `None` when it is absent *or* `null`,
/// which counts as absent everywhere (PROTOCOL.md §2, §13.3). Every optional
/// field is read through here; a required one (`place`, `token`, `value`)
/// is read directly, and a `null` there is a value.
pub(super) fn optional<'a>(args: &'a Args, key: &str) -> Option<&'a Value> {
    args.get(key).filter(|value| !value.is_null())
}

pub(super) fn u64_arg(args: &Args, key: &str) -> Result<Option<u64>, RpcError> {
    match optional(args, key) {
        None => Ok(None),
        Some(value) => value.as_u64().map(Some).ok_or_else(|| {
            RpcError::new(
                ErrorCode::InvalidParams,
                format!("{key:?} must be a non-negative integer"),
            )
        }),
    }
}

/// The `firing` a `launch` or a `cancel` may name: a firing's id, a whole
/// number of 1 or more, or `None` when absent or `null`; anything else is
/// `invalid_params` (PROTOCOL.md §6.3).
pub(super) fn firing_arg(args: &Args) -> Result<Option<u64>, RpcError> {
    let Some(value) = optional(args, "firing") else {
        return Ok(None);
    };
    if let Some(id @ 1..) = value.as_u64() {
        return Ok(Some(id));
    }
    let kind = if value.is_u64() || value.is_i64() {
        "a whole number of 1 or more"
    } else {
        "a whole number"
    };
    Err(RpcError::new(
        ErrorCode::InvalidParams,
        format!("\"firing\" is a firing's id, {kind}, not {value}"),
    ))
}

pub(super) fn usize_arg(args: &Args, key: &str) -> Result<Option<usize>, RpcError> {
    Ok(u64_arg(args, key)?.map(|n| usize::try_from(n).unwrap_or(usize::MAX)))
}

/// A page size: 200 by default, clamped to 1..=1000.
pub(super) fn page_limit(args: &Args, key: &str) -> Result<usize, RpcError> {
    Ok(u64_arg(args, key)?
        .unwrap_or(DEFAULT_TOKEN_LIMIT)
        .clamp(1, MAX_TOKEN_LIMIT) as usize)
}

/// A request's optional boolean `key`: false when absent or `null`, and
/// `invalid_params` when it is not a boolean (`wait`, PROTOCOL.md §6.3).
pub(super) fn flag(args: &Args, key: &str) -> Result<bool, RpcError> {
    match optional(args, key) {
        None => Ok(false),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(RpcError::new(
            ErrorCode::InvalidParams,
            format!("{key:?} must be true or false"),
        )),
    }
}

/// A request's optional string `key`: `None` when absent or `null`, and
/// `invalid_params` when it is not a string.
pub(super) fn optional_string<'a>(args: &'a Args, key: &str) -> Result<Option<&'a str>, RpcError> {
    match optional(args, key) {
        None => Ok(None),
        Some(Value::String(value)) => Ok(Some(value)),
        Some(_) => Err(RpcError::new(
            ErrorCode::InvalidParams,
            format!("{key:?} must be a string"),
        )),
    }
}

/// `load`'s `threads` (PROTOCOL.md §6.2), the thread limit to state: a
/// whole number of 1 or more, or `None` when absent or `null`, which
/// states none, so that the one in force in the net's tree stands, 16
/// unless its own program stated another; anything else is
/// `invalid_params`.
pub(super) fn threads_arg(args: &Args) -> Result<Option<std::num::NonZeroUsize>, RpcError> {
    match optional(args, "threads") {
        None => Ok(None),
        Some(value) => value
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .and_then(std::num::NonZeroUsize::new)
            .map(Some)
            .ok_or_else(|| {
                RpcError::new(
                    ErrorCode::InvalidParams,
                    format!("\"threads\" is a whole number of threads, 1 or more, not {value}"),
                )
            }),
    }
}
