//! The numbers viewers give their driving requests, and the highest applied
//! from each (PROTOCOL.md §6.7).

use std::collections::VecDeque;

use serde_json::Value;

use crate::protocol::ErrorCode;

use super::RpcError;
use super::args::{Args, optional};

/// The longest `viewer`, in characters.
const LONGEST_VIEWER: usize = 100;
/// The highest `request_number`, 2^53 - 1: the last whole number every JSON
/// reader keeps exactly.
const HIGHEST_REQUEST_NUMBER: u64 = (1 << 53) - 1;
/// Of how many viewers, the last to have a request applied, the numbers are
/// kept.
const VIEWERS_KEPT: usize = 1000;

/// The `viewer` and the `request_number` of a driving request that carries
/// them.
#[derive(Debug, Clone, Copy)]
pub(super) struct Numbered<'a> {
    pub(super) viewer: &'a str,
    /// 1 or more.
    pub(super) number: u64,
}

impl<'a> Numbered<'a> {
    /// The two params of a request, `None` where it has neither. One without
    /// the other is `invalid_params`, and so is a value of another kind, a
    /// number written with a fraction or an exponent among them. A `null` is
    /// an absent field (PROTOCOL.md §2).
    pub(super) fn of(args: &'a Args) -> Result<Option<Numbered<'a>>, RpcError> {
        let invalid = |why: String| RpcError::new(ErrorCode::InvalidParams, why);
        let (viewer, number) = match (optional(args, "viewer"), optional(args, "request_number")) {
            (None, None) => return Ok(None),
            (Some(viewer), Some(number)) => (viewer, number),
            _ => {
                return Err(invalid(
                    "a request carries \"viewer\" and \"request_number\" together, or neither"
                        .to_owned(),
                ));
            }
        };
        let viewer = viewer
            .as_str()
            .filter(|viewer| (1..=LONGEST_VIEWER).contains(&viewer.chars().count()))
            .ok_or_else(|| {
                invalid(format!(
                    "\"viewer\" must be a string of 1 to {LONGEST_VIEWER} characters"
                ))
            })?;
        let number = Value::as_u64(number)
            .filter(|number| (1..=HIGHEST_REQUEST_NUMBER).contains(number))
            .ok_or_else(|| {
                invalid(format!(
                    "\"request_number\" must be a whole number from 1 to \
                     {HIGHEST_REQUEST_NUMBER}, not {number}"
                ))
            })?;
        Ok(Some(Numbered { viewer, number }))
    }
}

/// The highest number applied from each viewer, the viewer whose request
/// was applied last at the end. The process's, not a net's: it outlasts a
/// `load` and a `reset`.
#[derive(Debug, Default)]
pub(super) struct Numbers(VecDeque<(String, u64)>);

impl Numbers {
    /// The highest number applied from `viewer`, 0 for none, or for one
    /// forgotten.
    pub(super) fn last_applied(&self, viewer: &str) -> u64 {
        self.at(viewer).map_or(0, |at| self.0[at].1)
    }

    /// Keeps the number of a request that was applied, the highest from its
    /// viewer. A viewer is forgotten once [`VIEWERS_KEPT`] others have had
    /// one applied since.
    pub(super) fn take(&mut self, numbered: &Numbered<'_>) {
        let viewer = match self.at(numbered.viewer).and_then(|at| self.0.remove(at)) {
            Some((viewer, _)) => viewer,
            None => numbered.viewer.to_owned(),
        };
        self.0.push_back((viewer, numbered.number));
        if self.0.len() > VIEWERS_KEPT {
            self.0.pop_front();
        }
    }

    /// Where `viewer` stands, looked for from the last to have a request
    /// applied.
    fn at(&self, viewer: &str) -> Option<usize> {
        self.0.iter().rposition(|(kept, _)| kept == viewer)
    }
}
