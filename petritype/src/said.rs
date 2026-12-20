//! What a failed firing's error says, kept beside its `Failed` event for a
//! caller that names nets its own way: the error's words
//! with every place and transition named by its name alone, and each net it
//! names left for the caller to write ([`NetMention`]), so that
//! [`Net::drain_events_naming`](crate::Net::drain_events_naming) can give
//! the event a text in the caller's words.
//!
//! A net is known by id where the firing knew it: a net it held, from the
//! refusal its hold recorded; and the net a failure passed on or a choice
//! was made in, from the error's nested ids. The record is the library's,
//! kept beside the event and never in it, so nothing that saves, serialises
//! or sends events carries it; the errors' own messages are as they always
//! were.

use std::error::Error;

use crate::drivers::DriverError;
use crate::encapsulated::RefusedNets;
use crate::error::{
    CommandError, FiringFailed, LandError, LaterFailure, NetError, Piece, SelectionFailed,
    StepError, THEN, TRIED, abandoned_pieces, beyond_reach_pieces, encapsulated_pieces, inside_net,
    leading, selection_pieces,
};
use crate::ids::NetId;
use crate::placement::PlacementError;

/// One mention of a net in the text of a failed firing, for a caller of
/// [`Net::drain_events_naming`](crate::Net::drain_events_naming) to write
/// as it names the net.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct NetMention<'a> {
    /// The net's id, when the failure knew it: a net the firing held, the
    /// net a firing failed or a choice was made in, and a net another net
    /// was launched by. `None` for a net the transition function came by
    /// otherwise, one it built itself, say.
    pub id: Option<NetId>,
    /// The error's own name for the net: the template that built it, or its
    /// id's `Debug` form, `NetId(7)`. `None` for a net the error names by
    /// where it is, the net a firing failed or a choice was made in.
    pub name: Option<&'a str>,
    /// Whether the text has named this net already: a caller may then write
    /// it more shortly, `that net`.
    pub again: bool,
}

/// What a failure's error says, as [`Said::render`] writes it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Said {
    parts: Vec<Part>,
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
        Said { parts }
    }

    fn extend(&mut self, more: Said) {
        self.parts.extend(more.parts);
    }

    /// Drops one full stop that ends the text, as it leads a joined one
    /// ([`leading`](crate::error::leading)).
    fn lead(&mut self) {
        if let Some(Part::Text(text)) = self.parts.last_mut() {
            let kept = leading(text).len();
            text.truncate(kept);
        }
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

    /// `text`, where it quotes `words`, the words of a library error that
    /// says `said`: the text with `said` in place of the first quote.
    /// `None` where it does not quote them.
    pub(crate) fn quoting(text: &str, words: &str, said: &Said) -> Option<Said> {
        let at = text.find(words)?;
        let mut quoting = Said::text(&text[..at]);
        quoting.extend(said.clone());
        quoting.extend(Said::text(&text[at + words.len()..]));
        Some(quoting)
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

    /// What a firing that failed with `error`, and `later` after it, says
    /// it failed with: [`of`](Said::of) each, joined as the message joins
    /// them, each with the nets a refusal it is names, as the firing's hold
    /// recorded them; `None` where neither is the library's.
    pub(crate) fn of_failure(
        (error, nets): (&(dyn Error + 'static), Option<RefusedNets>),
        later: Option<(&LaterFailure, Option<RefusedNets>)>,
    ) -> Option<Said> {
        // A try of the firing, the one a failing wait between tries followed
        // or the one it last failed before a deadline, a cancel or a copy
        // ended it there, is told as its `TryFailed` told it, or would have,
        // with the nets that try's failures named.
        if let Some((tried, _)) = later.filter(|(later, _)| later.tried) {
            let then = Said::of_failure(
                (&*tried.error, tried.nets),
                tried.later.as_deref().map(|later| (later, later.nets)),
            )?;
            let mut said = Said::text(error.to_string());
            said.lead();
            said.extend(Said::text(TRIED));
            said.extend(then);
            return Some(said);
        }
        let first = Said::of(error, nets);
        let Some((later, later_nets)) = later else {
            return first;
        };
        let then: &(dyn Error + 'static) = &*later.error;
        let after = Said::of(then, later_nets);
        if first.is_none() && after.is_none() {
            return None;
        }
        let mut said = first.unwrap_or_else(|| Said::text(error.to_string()));
        said.lead();
        said.extend(Said::text(format!("{THEN}{}: ", later.words())));
        said.extend(after.unwrap_or_else(|| Said::text(then.to_string())));
        Some(said)
    }

    /// What `error`, the error a firing failed with, says; `None` for an
    /// error that is not the library's, which keeps its words. `nets` are
    /// the nets the firing's own refusal names, as its hold recorded them.
    pub(crate) fn of(error: &(dyn Error + 'static), nets: Option<RefusedNets>) -> Option<Said> {
        if let Some(error) = error.downcast_ref::<NetError>() {
            return Some(net_error(error, nets));
        }
        if let Some(error) = error.downcast_ref::<CommandError>() {
            return Some(match error {
                CommandError::Net(error) => net_error(error, nets),
                #[cfg(feature = "serde")]
                CommandError::NotSerializable { place, name }
                | CommandError::InvalidToken { place, name, .. }
                | CommandError::CannotLoadSubnet { place, name, .. }
                | CommandError::CannotEncodeToken { place, name, .. } => {
                    plain(error, &[pair(name, place)])
                }
                #[allow(unreachable_patterns)]
                _ => plain(error, &[]),
            });
        }
        if let Some(failed) = error.downcast_ref::<FiringFailed>() {
            return Some(firing(failed));
        }
        if let Some(failed) = error.downcast_ref::<SelectionFailed>() {
            return Some(selection(failed));
        }
        if let Some(error) = error.downcast_ref::<StepError>() {
            return Some(match error {
                StepError::FiringFailed(failed) => firing(failed),
                StepError::SelectionFailed(failed) => selection(failed),
                StepError::FunctionStillRunning(_)
                | StepError::ThreadUnavailable(_)
                | StepError::NoSpawner(_)
                | StepError::WaitWouldBlock(_)
                | StepError::NetHeld(_) => plain(error, &[]),
            });
        }
        if let Some(error) = error.downcast_ref::<LandError>() {
            return Some(net_error(error.error(), nets));
        }
        if let Some(error) = error.downcast_ref::<PlacementError>() {
            return Some(match error {
                PlacementError::ForeignArc {
                    transition,
                    transition_name,
                    ..
                } => plain(error, &[pair(transition_name, transition)]),
                PlacementError::NotAnOutputArc {
                    transition,
                    transition_name,
                    place,
                    name,
                    ..
                }
                | PlacementError::WrongType {
                    transition,
                    transition_name,
                    place,
                    name,
                    ..
                } => plain(
                    error,
                    &[pair(transition_name, transition), pair(name, place)],
                ),
            });
        }
        if let Some(error) = error.downcast_ref::<DriverError>() {
            return Some(match error {
                DriverError::TooManyFirings {
                    transition, name, ..
                } => plain(error, &[pair(name, transition)]),
                _ => plain(error, &[]),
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
fn net_error(error: &NetError, nets: Option<RefusedNets>) -> Said {
    match error {
        NetError::EncapsulatedNet {
            net,
            place,
            act,
            why,
        } => {
            let around = match why {
                crate::EncapsulatedRefusal::Around { net } => Some(net.as_str()),
                _ => None,
            };
            Said::of_pieces(
                encapsulated_pieces(place.as_deref(), act, why),
                &[
                    (nets.map(|nets| nets.net), Some(net)),
                    (nets.and_then(|nets| nets.around), around),
                ],
            )
        }
        // A transition function's write beyond its arc's reach, which names
        // the net it holds as the hold recorded it.
        NetError::BeyondReach { net, .. } | NetError::RemovalBeyondReach { net, .. } => {
            Said::of_pieces(
                beyond_reach_pieces(error).expect("a refusal of a transition function's reach"),
                &[(nets.map(|nets| nets.net), Some(net))],
            )
        }
        // A write refused to an abandoned function, which names the net it
        // was written to by its id.
        NetError::FiringAbandoned { net, net_name, .. } => Said::of_pieces(
            abandoned_pieces(error).expect("a write refused to an abandoned function"),
            &[(Some(*net), Some(&**net_name))],
        ),
        NetError::FiringFailed(failed) => firing(failed),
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
        // A firing reserved or in flight in a net inside one an import was
        // refused into, at any depth, which names that net by where it is.
        // A transition function meets it only on a net it did not come by
        // through its firing, so the net is known to the caller neither by
        // id nor by name.
        NetError::InFlight {
            name,
            path,
            reserved,
            ..
        } => Said::of_pieces(
            [Piece::Text(format!("transition {name:?}"))]
                .into_iter()
                .chain(inside_net(path))
                .chain([Piece::Text(
                    if *reserved {
                        " is reserved"
                    } else {
                        " is in flight"
                    }
                    .to_owned(),
                )])
                .collect(),
            &[(None, None)],
        ),
        NetError::NotInFlight { transition, name } => plain(error, &[pair(name, transition)]),
        NetError::NoSuchToken { place, name, .. }
        | NetError::RemovedAlready { place, name, .. }
        | NetError::TypeMismatch { place, name, .. }
        | NetError::NoClonePlace { place, name }
        | NetError::NotNested { place, name }
        | NetError::NotSubnet { place, name } => plain(error, &[pair(name, place)]),
        #[cfg(feature = "serde")]
        NetError::CannotSaveSubnet { place, name, .. }
        | NetError::NotSerializable { place, name }
        | NetError::CannotSerialize { place, name, .. }
        | NetError::CannotDuplicate { place, name, .. } => plain(error, &[pair(name, place)]),
        _ => plain(error, &[]),
    }
}

/// What a [`SelectionFailed`] says, the net that chose known by its id.
fn selection(failed: &SelectionFailed) -> Said {
    Said::of_pieces(
        selection_pieces(&failed.why, inside_net(&failed.path), false),
        &[(failed.nested_id(), None)],
    )
}

/// What a [`FiringFailed`] a transition function passed on says: its
/// transition, the net it failed in by its id, and what its own error said.
fn firing(failed: &FiringFailed) -> Said {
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
        Said::of_failure(
            (error, None),
            failed.later.as_deref().map(|later| (later, None)),
        )
        .unwrap_or_else(|| Said::text(failed.error_text())),
    );
    said
}

/// What an error says whose message names places or transitions by name
/// and id, `pairs` in the order it names them: its message with each id
/// beside a name left out, and a library error it ends by quoting, its
/// [`source`](Error::source), said in turn.
fn plain(error: &(dyn Error + 'static), pairs: &[(String, String)]) -> Said {
    let text = error.to_string();
    if let Some(source) = error.source() {
        let quoted = source.to_string();
        if !quoted.is_empty()
            && let Some(head) = text.strip_suffix(&quoted)
        {
            let mut said = Said::text(alone(head, pairs));
            said.extend(Said::of(source, None).unwrap_or_else(|| Said::text(quoted)));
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

#[cfg(test)]
mod tests {
    use super::Said;
    use crate::error::{LaterFailure, failure_text};
    use crate::{FailureKind, FiringId, NetError, PathStep, PlaceId, TransitionId, WaitFailed};

    /// An error that says `text`.
    fn says(text: &str) -> Box<dyn std::error::Error + Send + Sync> {
        Box::new(std::io::Error::other(text.to_owned()))
    }

    /// Joined, the first text drops one full stop that ends it, and only
    /// that; the later text keeps its own, and a text told alone is not
    /// joined. So for a later failure, for the try a failing wait
    /// followed, and in the words a caller names nets in.
    #[test]
    fn the_first_text_leads_less_one_full_stop_that_ends_it() {
        let later = |kind, text: &str| LaterFailure::of(kind, says(text));
        for (first, then, joined) in [
            (
                "A: it was refused.",
                later(FailureKind::Unplaced, "B: no room."),
                "A: it was refused; then its result could not be placed: B: no room.",
            ),
            (
                "A: it ran out",
                later(FailureKind::TransitionFunction, "B: it broke"),
                "A: it ran out; then its transition function failed: B: it broke",
            ),
            (
                "A: wait..",
                later(FailureKind::PlacementFunction, "B"),
                "A: wait.; then its placement function failed: B",
            ),
        ] {
            let first = says(first);
            assert_eq!(failure_text(&*first, Some(&then)), joined);
        }
        assert_eq!(failure_text(&*says("A: alone."), None), "A: alone.");

        let wait = WaitFailed {
            firing: FiringId(1),
            transition: TransitionId::new(0),
            name: "Charge".to_owned(),
            panic: Some("no wait.".to_owned()),
        };
        let tried = LaterFailure::tried(
            (
                FailureKind::TransitionFunction,
                says("C: it was refused.").into(),
                None,
            ),
            Some(Box::new(later(FailureKind::Unplaced, "D: late."))),
            None,
        );
        assert_eq!(
            failure_text(&wait, Some(&tried)),
            "the wait_between_tries of firing 1 of transition \"Charge\" panicked: no wait; its \
             try had failed: C: it was refused; then its result could not be placed: D: late."
        );

        let refusal = LaterFailure::of(
            FailureKind::TransitionFunction,
            Box::new(NetError::NoSuchPlace {
                place: PlaceId::new(3),
            }),
        );
        let first = says("A: it was refused.");
        let said = Said::of_failure((&*first, None), Some((&refusal, None)))
            .expect("the refusal is the library's");
        assert_eq!(
            said.render(&mut |_| String::new()),
            format!("A: it was refused; then {refusal}")
        );
    }

    /// A transition whose firings are all reserved is said to be reserved,
    /// one with a firing in flight to be in flight, here and in a subnet.
    #[test]
    fn a_reservation_is_said_to_be_reserved() {
        let inside = vec![PathStep::Subnet {
            place: PlaceId::new(0),
        }];
        for (path, reserved, words) in [
            (Vec::new(), true, "transition \"Approve\" is reserved"),
            (Vec::new(), false, "transition \"Approve\" is in flight"),
            (
                inside.clone(),
                true,
                "transition \"Approve\" inside net \"Level\" is reserved",
            ),
            (
                inside,
                false,
                "transition \"Approve\" inside net \"Level\" is in flight",
            ),
        ] {
            let error = NetError::InFlight {
                transition: TransitionId::new(0),
                name: "Approve".to_owned(),
                path,
                reserved,
                names: None,
            };
            let said = Said::of(&error, None).expect("the library's own error");
            assert_eq!(said.render(&mut |_| "net \"Level\"".to_owned()), words);
        }
    }
}
