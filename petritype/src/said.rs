//! What a failed firing's error says, kept beside its `Failed` event for a
//! caller that names nets its own way (since 2026-11-30): the error's words
//! with every place and transition named by its name alone, and each net it
//! names left for the caller to write ([`NetMention`]), so that
//! [`Net::drain_events_naming`](crate::Net::drain_events_naming) can give
//! the event a text in the caller's words.
//!
//! A net is known by id where the firing knew it: a net it held, from the
//! refusal its hold recorded; the net a failure passed on or a choice was
//! made in, from the error's nested ids; and, for a failure a body passed
//! on from a net it held, from what that net's own failure left on the
//! hold. The record is the library's, kept beside the event and never in
//! it, so nothing that saves, serialises or sends events carries it; the
//! errors' own messages are as they always were.

use std::error::Error;

use crate::closed::{DISABLE_ON_FAILURE, Hold, RefusedNets};
use crate::distribution::DistributionError;
use crate::drivers::DriverError;
use crate::error::{
    CommandError, DistributeError, FiringFailed, NetError, Piece, SelectionFailed, StepError,
    closed_pieces, held_pieces, inside_net, selection_pieces,
};
use crate::ids::NetId;

/// One mention of a net in the text of a failed firing, for a caller of
/// [`Net::drain_events_naming`](crate::Net::drain_events_naming) to write
/// as it names the net (since 2026-11-30).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct NetMention<'a> {
    /// The net's id, when the failure knew it: a net the firing held, the
    /// net a firing failed or a choice was made in, and a net another net
    /// was launched by. `None` for a net the body came by otherwise, one it
    /// built itself, say.
    pub id: Option<NetId>,
    /// The error's own name for the net: the template that built it, or its
    /// id's `Debug` form, `NetId(7)`. `None` for a net the error names by
    /// where it is, the net a firing failed or a choice was made in.
    pub name: Option<&'a str>,
    /// Whether the text has named this net already: a caller may then write
    /// it more shortly, `that net`.
    pub again: bool,
}

/// What a failure's error says, as [`Said::render`] writes it, and which
/// error said it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Said {
    parts: Vec<Part>,
    /// The error it was made from, for a firing whose body passes that
    /// failure on ([`Hold::passed`]): see [`Origin`].
    origin: Option<Origin>,
}

/// An error a firing failed with, by its address, which the
/// [`FiringFailed`] that carries it keeps wherever it goes, and its text,
/// which tells a later error at the same address from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Origin {
    at: usize,
    text: String,
}

impl Origin {
    pub(crate) fn of(error: &(dyn Error + 'static)) -> Origin {
        Origin {
            at: std::ptr::from_ref(error).cast::<()>() as usize,
            text: error.to_string(),
        }
    }
}

/// One part of what an error says: words, or a net.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Part {
    Text(String),
    Net {
        id: Option<NetId>,
        name: Option<String>,
        again: bool,
    },
}

impl Said {
    fn text(text: impl Into<String>) -> Said {
        Said::parts(vec![Part::Text(text.into())])
    }

    fn parts(parts: Vec<Part>) -> Said {
        Said {
            parts,
            origin: None,
        }
    }

    fn extend(&mut self, more: Said) {
        self.parts.extend(more.parts);
    }

    /// The same, made from the error a firing failed with, `error`.
    pub(crate) fn made_from(mut self, error: &(dyn Error + 'static)) -> Said {
        self.origin = Some(Origin::of(error));
        self
    }

    /// The error it was made from, if it was made from one a firing failed
    /// with.
    pub(crate) fn origin(&self) -> Option<&Origin> {
        self.origin.as_ref()
    }

    /// `pieces` with the net in place `which` known as `nets[which]`: its
    /// id and its name in the error.
    fn of_pieces(pieces: Vec<Piece>, nets: &[(Option<NetId>, Option<&str>)]) -> Said {
        Said::parts(
            pieces
                .into_iter()
                .map(|piece| match piece {
                    Piece::Text(text) => Part::Text(text),
                    Piece::Net { which, again } => Part::Net {
                        id: nets[which].0,
                        name: nets[which].1.map(str::to_owned),
                        again,
                    },
                })
                .collect(),
        )
    }

    /// The text, each net written by `name`.
    pub(crate) fn render(&self, name: &mut dyn FnMut(NetMention<'_>) -> String) -> String {
        self.parts
            .iter()
            .map(|part| match part {
                Part::Text(text) => text.clone(),
                Part::Net {
                    id,
                    name: own,
                    again,
                } => name(NetMention {
                    id: *id,
                    name: own.as_deref(),
                    again: *again,
                }),
            })
            .collect()
    }

    /// What `error`, the error a firing failed with, says; `None` for an
    /// error that is not the library's, which keeps its words. `nets` are
    /// the nets the firing's own refusal names, as its hold recorded them,
    /// and `hold` is that hold, which keeps what the failures of the nets
    /// the firing held said ([`Hold::passed`]).
    pub(crate) fn of(
        error: &(dyn Error + 'static),
        nets: Option<RefusedNets>,
        hold: Option<&Hold>,
    ) -> Option<Said> {
        if let Some(error) = error.downcast_ref::<NetError>() {
            return Some(net_error(error, nets, hold));
        }
        if let Some(error) = error.downcast_ref::<CommandError>() {
            return Some(match error {
                CommandError::Net(error) => net_error(error, nets, hold),
                #[cfg(feature = "serde")]
                CommandError::NotSerializable { place, name }
                | CommandError::InvalidToken { place, name, .. }
                | CommandError::CannotLoadSubnet { place, name, .. }
                | CommandError::CannotEncodeToken { place, name, .. } => {
                    plain(error, &[pair(name, place)], hold)
                }
                #[allow(unreachable_patterns)]
                _ => plain(error, &[], hold),
            });
        }
        if let Some(failed) = error.downcast_ref::<FiringFailed>() {
            return Some(firing(failed, hold));
        }
        if let Some(failed) = error.downcast_ref::<SelectionFailed>() {
            return Some(selection(failed));
        }
        if let Some(error) = error.downcast_ref::<StepError>() {
            return Some(match error {
                StepError::FiringFailed(failed) => firing(failed, hold),
                StepError::SelectionFailed(failed) => selection(failed),
                StepError::HeldByBody { net, act } => held(net, act, nets),
            });
        }
        if let Some(error) = error.downcast_ref::<DistributeError>() {
            return Some(net_error(error.error(), nets, hold));
        }
        if let Some(error) = error.downcast_ref::<DistributionError>() {
            return Some(match error {
                DistributionError::NotAnOutput {
                    transition,
                    transition_name,
                    place,
                    name,
                }
                | DistributionError::WrongType {
                    transition,
                    transition_name,
                    place,
                    name,
                    ..
                } => plain(
                    error,
                    &[pair(transition_name, transition), pair(name, place)],
                    hold,
                ),
            });
        }
        if let Some(error) = error.downcast_ref::<DriverError>() {
            return Some(match error {
                DriverError::HeldByBody { net } => held(net, DISABLE_ON_FAILURE, None),
                DriverError::TooManyFirings {
                    transition, name, ..
                } => plain(error, &[pair(name, transition)], hold),
                _ => plain(error, &[], hold),
            });
        }
        None
    }
}

/// A name and the id `Display` writes beside it, as it writes them.
fn pair(name: &str, id: &impl std::fmt::Debug) -> (String, String) {
    (format!("{name:?}"), format!("{id:?}"))
}

/// What a [`NetError`] says.
fn net_error(error: &NetError, nets: Option<RefusedNets>, hold: Option<&Hold>) -> Said {
    match error {
        NetError::ClosedNet {
            net,
            place,
            act,
            why,
        } => {
            let around = match why {
                crate::ClosedRefusal::Around { net } => Some(net.as_str()),
                _ => None,
            };
            Said::of_pieces(
                closed_pieces(place.as_deref(), act, why),
                &[
                    (nets.map(|nets| nets.net), Some(net)),
                    (nets.and_then(|nets| nets.around), around),
                ],
            )
        }
        NetError::HeldByBody { net, act } => held(net, act, nets),
        NetError::FiringFailed(failed) => firing(failed, hold),
        NetError::SelectionFailed(failed) => selection(failed),
        NetError::ForeignFiring { transition, from } => Said::parts(vec![
            Part::Text(format!("transition {transition:?} was launched by ")),
            Part::Net {
                id: Some(*from),
                name: Some(format!("{from:?}")),
                again: false,
            },
            Part::Text(", not this one".to_owned()),
        ]),
        // A firing in flight in a subnet, at any depth, of a net an import
        // was refused into, which names the subnet by where it is. A body
        // meets it only on a net it did not come by through its firing, so
        // the subnet is known neither by id nor by name.
        NetError::InFlight { name, path, .. } => Said::of_pieces(
            [Piece::Text(format!("transition {name:?}"))]
                .into_iter()
                .chain(inside_net(path))
                .chain([Piece::Text(" is in flight".to_owned())])
                .collect(),
            &[(None, None)],
        ),
        NetError::NotFireable { transition, name } | NetError::NotInFlight { transition, name } => {
            plain(error, &[pair(name, transition)], hold)
        }
        NetError::NoSuchToken { place, name, .. }
        | NetError::TypeMismatch { place, name, .. }
        | NetError::NoClonePlace { place, name }
        | NetError::NotNested { place, name }
        | NetError::NotSubnet { place, name } => plain(error, &[pair(name, place)], hold),
        #[cfg(feature = "serde")]
        NetError::CannotSaveSubnet { place, name, .. }
        | NetError::NotSerializable { place, name }
        | NetError::CannotSerialize { place, name, .. }
        | NetError::CannotFork { place, name, .. } => plain(error, &[pair(name, place)], hold),
        _ => plain(error, &[], hold),
    }
}

/// What a [`NetError::HeldByBody`] of the net `net` says.
fn held(net: &str, act: &str, nets: Option<RefusedNets>) -> Said {
    Said::of_pieces(held_pieces(act), &[(nets.map(|nets| nets.net), Some(net))])
}

/// What a [`SelectionFailed`] says, the net that chose known by its id.
fn selection(failed: &SelectionFailed) -> Said {
    Said::of_pieces(
        selection_pieces(&failed.why, inside_net(&failed.path), false),
        &[(failed.nested_id(), None)],
    )
}

/// What a [`FiringFailed`] a body passed on says: its transition, the net
/// it failed in by its id, and what its own error said, as the failure of
/// that net left it on `hold` when the firing held the net.
fn firing(failed: &FiringFailed, hold: Option<&Hold>) -> Said {
    let mut said = Said::of_pieces(
        [Piece::Text(format!("transition {:?}", failed.name))]
            .into_iter()
            .chain(inside_net(&failed.path))
            .collect(),
        &[(failed.nested_ids.last().copied(), None)],
    );
    said.extend(Said::text(" failed: "));
    let error: &(dyn Error + 'static) = &*failed.error;
    said.extend(
        hold.and_then(|hold| hold.passed(error))
            .or_else(|| Said::of(error, None, hold))
            .unwrap_or_else(|| Said::text(error.to_string())),
    );
    said
}

/// What an error says whose message names places or transitions by name
/// and id, `pairs` in the order it names them: its message with each id
/// beside a name left out, and a library error it ends by quoting, its
/// [`source`](Error::source), said in turn.
fn plain(error: &(dyn Error + 'static), pairs: &[(String, String)], hold: Option<&Hold>) -> Said {
    let text = error.to_string();
    if let Some(source) = error.source() {
        let quoted = source.to_string();
        if !quoted.is_empty()
            && let Some(head) = text.strip_suffix(&quoted)
        {
            let mut said = Said::text(alone(head, pairs));
            said.extend(Said::of(source, None, hold).unwrap_or_else(|| Said::text(quoted)));
            return said;
        }
    }
    Said::text(alone(&text, pairs))
}

/// `text` with the first `"Name" (PlaceId(3))` of each of `pairs`, in
/// order, written `"Name"`.
fn alone(text: &str, pairs: &[(String, String)]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    for (name, id) in pairs {
        let both = format!("{name} ({id})");
        if let Some(at) = rest.find(&both) {
            out.push_str(&rest[..at]);
            out.push_str(name);
            rest = &rest[at + both.len()..];
        }
    }
    out.push_str(rest);
    out
}
