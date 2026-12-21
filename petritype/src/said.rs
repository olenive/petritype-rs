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
    CommandError, FiringFailed, LandError, LaterFailure, NetError, Piece, PressError,
    SelectionFailed, StepError, THEN, TRIED, abandoned_pieces, being_read_pieces,
    beyond_reach_pieces, carrier_busy_pieces, encapsulated_pieces, in_flight_pieces, inside_net,
    leading, not_outermost_pieces, not_reserved_pieces, selection_pieces, tokens_being_read_pieces,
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
    /// net a firing failed or a choice was made in, a net another net was
    /// launched by, and each net a refusal names on a way down, around the
    /// net asked or asked itself. `None` for a net the error names by its
    /// name alone, as a refused write into a net the transition function
    /// built itself does.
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
                    Piece::Named { id, name, .. } => Part::Net {
                        id,
                        name: Some(name),
                        again: false,
                    },
                })
                .collect(),
        )
    }

    /// `pieces`, each net named by itself ([`Piece::Named`]).
    fn named(pieces: Vec<Piece>) -> Said {
        Said::of_pieces(pieces, &[])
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
                StepError::FunctionStillRunning(refused) => Said::named(refused.pieces()),
                StepError::ThreadUnavailable(refused) => Said::named(refused.pieces()),
                StepError::NoSpawner(refused) => Said::named(refused.pieces()),
                StepError::WaitWouldBlock(refused) => Said::named(refused.pieces()),
                StepError::NetHeld(refused) => Said::named(refused.pieces()),
            });
        }
        if let Some(error) = error.downcast_ref::<PressError>() {
            return Some(match error {
                PressError::Fire(error)
                | PressError::Launch(error)
                | PressError::Cancel(error)
                | PressError::Write(error)
                | PressError::Switch(error)
                | PressError::SetParam(error) => net_error(error, nets),
                _ => plain(error, &[]),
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
        NetError::CarrierBusy { .. } => Said::named(carrier_busy_pieces(error)),
        NetError::TokensBeingRead { .. } => Said::named(tokens_being_read_pieces(error)),
        NetError::BeingRead { .. } => Said::named(being_read_pieces(error, false)),
        NetError::NotOutermost { net } => Said::named(not_outermost_pieces(*net)),
        NetError::NetHeld(refused) => Said::named(refused.pieces()),
        NetError::DueFirst(refused) => Said::named(refused.pieces()),
        NetError::FunctionStillRunning(refused) => Said::named(refused.pieces()),
        NetError::ThreadUnavailable(refused) => Said::named(refused.pieces()),
        NetError::NoSpawner(refused) => Said::named(refused.pieces()),
        NetError::WaitWouldBlock(refused) => Said::named(refused.pieces()),
        NetError::NotReserved(refused) => Said::named(not_reserved_pieces(refused)),
        // The writes of a transition function judged as its firing lands,
        // which names the net they went into, as the landing recorded it.
        NetError::BelowMinimum {
            landing: Some(landing),
            ..
        } => {
            let text = error.to_string();
            let lead = "landing the transition function's writes into ";
            match text.strip_prefix(&format!("{lead}net {landing:?}")) {
                Some(rest) => Said::parts(vec![
                    Part::Text(lead.to_owned()),
                    Part::Net {
                        id: nets.map(|nets| nets.net),
                        name: Some(landing.clone()),
                        again: false,
                    },
                    Part::Text(rest.to_owned()),
                ]),
                None => Said::text(text),
            }
        }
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
        // refused into, or in the net of a token a removal would send away,
        // at any depth: the way down to it, each net by its id.
        NetError::InFlight { .. } => Said::named(in_flight_pieces(error, false)),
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
    use super::{NetMention, Said};
    use crate::encapsulated::RefusedNets;
    use crate::error::{CarrierNames, LaterFailure, failure_text};
    use crate::{
        FailureKind, FiringId, NetError, NetId, PathStep, PlaceId, TokenId, TransitionId,
        WaitFailed,
    };

    type BoxedError = Box<dyn std::error::Error + Send + Sync>;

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
    /// one with a firing in flight to be in flight, here and in a subnet,
    /// where it is named as the message names it, the subnet by its id.
    #[test]
    fn a_reservation_is_said_to_be_reserved() {
        let inside = vec![PathStep::Subnet {
            place: PlaceId::new(0),
        }];
        let level = Some(Box::new(CarrierNames::new(
            "Floor".to_owned(),
            (NetId(7), "Level".to_owned()),
            None,
        )));
        for (path, reserved, words) in [
            (Vec::new(), true, "transition \"Approve\" is reserved"),
            (Vec::new(), false, "transition \"Approve\" is in flight"),
            (
                inside.clone(),
                true,
                "transition \"Approve\" is reserved in <7 Level>, the subnet of place \"Floor\"",
            ),
            (
                inside,
                false,
                "transition \"Approve\" is in flight in <7 Level>, the subnet of place \"Floor\"",
            ),
        ] {
            let names = level.clone().filter(|_| !path.is_empty());
            let error = NetError::InFlight {
                transition: TransitionId::new(0),
                name: "Approve".to_owned(),
                path,
                reserved,
                names,
            };
            let said = Said::of(&error, None).expect("the library's own error");
            assert_eq!(said.render(&mut mention), words);
        }
    }

    /// A net as [`mention`] writes it: `<id name>`, `?` for what the
    /// mention does not know.
    fn mention(net: NetMention<'_>) -> String {
        format!(
            "<{} {}>",
            net.id
                .map_or_else(|| "?".to_owned(), |id| id.get().to_string()),
            net.name.unwrap_or("?")
        )
    }

    /// The names of a way down two levels, through token 1 of place "Dock"
    /// into net 5, which no template built, and on into net 9, built by
    /// `Worker`.
    fn way() -> (Vec<PathStep>, Option<Box<CarrierNames>>) {
        (
            vec![
                PathStep::Token {
                    place: PlaceId::new(3),
                    token: TokenId::new(1),
                    net: "crew".to_owned(),
                },
                PathStep::Subnet {
                    place: PlaceId::new(0),
                },
            ],
            Some(Box::new(CarrierNames::new(
                "Dock".to_owned(),
                (NetId(9), "Worker".to_owned()),
                Some((NetId(5), "NetId(5)".to_owned())),
            ))),
        )
    }

    /// Every refusal of the library that names a net, a way down's or the
    /// net around's or the net asked's, says in a failed firing's text what
    /// its message says, each net it names given to the caller by its id
    /// and its name, and each place and transition by its name alone.
    #[test]
    fn a_refusal_that_names_a_net_gives_it_to_the_caller_by_its_id() {
        use crate::PressError;
        use crate::clock::DueKind;
        use crate::error::StepError;
        use crate::error::{
            DueFirst, FunctionStillRunning, NetHeld, NoSpawner, NotReserved, ThreadUnavailable,
            TokenUse, WaitWouldBlock,
        };

        let (path, names) = way();
        // The way, in the message's words, and as the caller writes it.
        let own = (
            "net \"Worker\", a net inside net \"NetId(5)\"",
            "<9 Worker>, a net inside <5 NetId(5)>",
        );
        let at = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(10);
        let still = |firing: u64, around: bool| FunctionStillRunning {
            firing: FiringId::new(firing),
            transition: TransitionId::new(0),
            name: "Watch".to_owned(),
            path: if around { Vec::new() } else { path.clone() },
            around,
            names: if around { None } else { names.clone() },
            also: Vec::new(),
            kind: FailureKind::Cancelled,
        };
        let held = NetHeld {
            transition: TransitionId::new(2),
            name: "Unload".to_owned(),
            net: NetId(4),
            path: Vec::new(),
            around: "Harbour".to_owned(),
        };
        let mut both = still(1, false);
        both.also = vec![still(2, true), still(3, false)];
        let no_thread = ThreadUnavailable {
            transition: TransitionId::new(0),
            name: "Turn".to_owned(),
            reason: "no threads here".to_owned(),
            path: path.clone(),
            names: names.clone(),
        };
        let no_spawner = NoSpawner {
            transition: TransitionId::new(0),
            name: "Fetch".to_owned(),
            refused: None,
            path: path.clone(),
            names: names.clone(),
        };
        let would_block = WaitWouldBlock {
            firing: Some(FiringId::new(3)),
            transition: TransitionId::new(0),
            name: "Fetch".to_owned(),
            path: path.clone(),
            names: names.clone(),
        };
        let cases: Vec<(BoxedError, Vec<(&str, &str)>)> = vec![
            (
                Box::new(NetError::CarrierBusy {
                    transition: TransitionId::new(1),
                    name: "Unload".to_owned(),
                    net: NetId(9),
                    busy: TransitionId::new(0),
                    busy_name: "Inspect".to_owned(),
                    path: path.clone(),
                    token_use: TokenUse::Take,
                    reserved: true,
                    names: names.clone().expect("names"),
                }),
                vec![own],
            ),
            (
                Box::new(NetError::TokensBeingRead {
                    transition: TransitionId::new(1),
                    name: "Grab".to_owned(),
                    reader: Some((TransitionId::new(0), "Peek".to_owned())),
                    path: path.clone(),
                    names: names.clone(),
                    takes: false,
                }),
                vec![own],
            ),
            (
                Box::new(NetError::BeingRead {
                    place: PlaceId::new(1),
                    name: "Inbox".to_owned(),
                    token: TokenId::new(0),
                    act: "remove a token from",
                    reader: Some((TransitionId::new(0), "Peek".into())),
                    path: path.clone(),
                    names: names.clone(),
                }),
                vec![own, ("\"Inbox\" (PlaceId(1))", "\"Inbox\"")],
            ),
            (
                Box::new(NetError::InFlight {
                    transition: TransitionId::new(0),
                    name: "Turn".to_owned(),
                    path: path.clone(),
                    reserved: false,
                    names: names.clone(),
                }),
                vec![own, ("\"Turn\" (TransitionId(0))", "\"Turn\"")],
            ),
            (
                Box::new(NetError::FunctionStillRunning(still(1, false))),
                vec![own],
            ),
            (
                Box::new(NetError::FunctionStillRunning(both.clone())),
                vec![own, own],
            ),
            (
                Box::new(StepError::FunctionStillRunning(both)),
                vec![own, own],
            ),
            (
                Box::new(NetError::ThreadUnavailable(no_thread.clone())),
                vec![own],
            ),
            (Box::new(StepError::ThreadUnavailable(no_thread)), vec![own]),
            (Box::new(NetError::NoSpawner(no_spawner.clone())), vec![own]),
            (Box::new(StepError::NoSpawner(no_spawner)), vec![own]),
            (
                Box::new(NetError::WaitWouldBlock(would_block.clone())),
                vec![own],
            ),
            (Box::new(StepError::WaitWouldBlock(would_block)), vec![own]),
            (
                Box::new(NetError::DueFirst(DueFirst {
                    net: NetId(9),
                    transition: TransitionId::new(0),
                    due: at,
                    name: "Ring".to_owned(),
                    path: path.clone(),
                    reached: false,
                    kind: DueKind::Fire,
                    names: names.clone(),
                })),
                vec![own],
            ),
            (
                Box::new(NetError::NetHeld(held.clone())),
                vec![("net \"Harbour\"", "<4 Harbour>")],
            ),
            (
                Box::new(StepError::NetHeld(held.clone())),
                vec![("net \"Harbour\"", "<4 Harbour>")],
            ),
            (
                Box::new(PressError::Launch(NetError::NetHeld(held))),
                vec![("net \"Harbour\"", "<4 Harbour>")],
            ),
            (
                Box::new(NetError::NotReserved(NotReserved {
                    net: NetId(6),
                    transition: Some((TransitionId::new(0), "Rest".to_owned())),
                    firing: None,
                    waits_for_launch: true,
                    cancel: false,
                    next_try_at: None,
                    net_name: "Ship".to_owned(),
                })),
                vec![("the net NetId(6)", "<6 Ship>")],
            ),
            (
                Box::new(NetError::NotOutermost { net: NetId(8) }),
                vec![("the net NetId(8)", "<8 NetId(8)>")],
            ),
        ];
        for (error, nets) in cases {
            let mut words = error.to_string();
            for (own, written) in nets {
                assert!(words.contains(own), "{own} in {words}");
                words = words.replacen(own, written, 1);
            }
            let said = Said::of(&*error, None).expect("the library's own error");
            assert_eq!(said.render(&mut mention), words);
        }
    }

    /// Writes into a net a transition function reaches that would leave a
    /// place below its minimum, judged as the firing lands, name the net
    /// as the landing recorded it, by its id.
    #[test]
    fn a_minimum_met_as_a_firing_lands_names_the_net_by_its_id() {
        let error = NetError::BelowMinimum {
            place: PlaceId::new(0),
            name: "Bay".to_owned(),
            minimum: 2,
            present: 2,
            left: 1,
            landing: Some("Garage".to_owned()),
        };
        let words = error.to_string();
        let nets = RefusedNets {
            net: NetId(3),
            around: None,
        };
        let said = Said::of(&error, Some(nets)).expect("the library's own error");
        assert_eq!(
            said.render(&mut mention),
            words.replacen("net \"Garage\"", "<3 Garage>", 1)
        );
        assert!(words.starts_with("landing the transition function's writes into net \"Garage\""));
    }
}
