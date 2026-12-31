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
#[cfg(feature = "serde")]
use crate::error::reasons_pieces;
use crate::error::{
    BuildError, CommandError, DeadlinePassed, DueFirst, FiringFailed, FunctionStillRunning,
    LandError, LaterFailure, NetError, NetHeld, NoSpawner, NotDue, NotReserved, OutputRefused,
    PassOnRefused, Piece, PressError, RefusalNet, ResultRefusal, SelectionFailed, StepError, THEN,
    TRIED, ThreadUnavailable, TimedOut, WaitWouldBlock, abandoned_pieces, build_pieces,
    carrier_busy_pieces, failure_text, inside_net, leading, not_outermost_pieces,
    not_reserved_pieces, reason_pieces, refusal_alone, refusal_nets, refusal_pieces,
    selection_pieces, tokens_being_read_pieces,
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

/// A write refused to a transition function, as an error of the function's
/// own may quote it: its message, as `?` and a wrapping error give it, and
/// its `Debug` form, as `unwrap` and `expect` give it; and what it says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Quotable {
    words: [String; 2],
    said: Said,
}

impl Quotable {
    /// `refusal`, which names `nets`.
    pub(crate) fn of(refusal: &NetError, nets: Option<RefusedNets>) -> Quotable {
        Quotable {
            words: [refusal.to_string(), format!("{refusal:?}")],
            said: net_error(refusal, nets),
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
                    Piece::Ids { outside, .. } => Part::Text(outside),
                })
                .collect(),
        )
    }

    /// `pieces`, each net named by itself ([`Piece::Named`]).
    fn named(pieces: Vec<Piece>) -> Said {
        Said::of_pieces(pieces, &[])
    }

    /// `text`, which the program worded, where it quotes any of `refusals`:
    /// with what each says in place of its quote, the longest first, so that
    /// one whose words hold another's is found whole. `None` where it quotes
    /// none.
    fn quoting(text: &str, refusals: &[Quotable]) -> Option<Said> {
        let mut quotes: Vec<(&String, &Said)> = refusals
            .iter()
            .flat_map(|each| each.words.iter().map(move |words| (words, &each.said)))
            .filter(|(words, _)| text.contains(*words))
            .collect();
        quotes.sort_by_key(|(words, _)| std::cmp::Reverse(words.len()));
        let mut parts = vec![Part::Text(text.to_owned())];
        for (words, said) in &quotes {
            parts = parts
                .into_iter()
                .flat_map(|part| match part {
                    Part::Text(text) if text.contains(*words) => {
                        let mut split = Vec::new();
                        for (at, own) in text.split(*words).enumerate() {
                            if at > 0 {
                                split.push(Err(*said));
                            }
                            split.push(Ok(Part::Text(own.to_owned())));
                        }
                        split
                    }
                    part => vec![Ok(part)],
                })
                .flat_map(|part| match part {
                    Ok(part) => vec![part],
                    Err(said) => said.parts.clone(),
                })
                .collect();
        }
        if quotes.is_empty() {
            return None;
        }
        let read_out = |part| match part {
            Part::Text(text) => Said::program(text).parts,
            part => vec![part],
        };
        Some(Said::parts(parts.into_iter().flat_map(read_out).collect()))
    }

    /// `text`, which the program worded and quotes no error kept for it: each
    /// net it names by its id left for the caller to name ([`spelled`]).
    fn program(text: String) -> Said {
        match spelled(&text) {
            Some(parts) => Said::parts(parts),
            None => Said::text(text),
        }
    }

    /// What `error` says ([`of`](Said::of)), `nets` as there, where its
    /// firing's function was refused `met`: one of those is told with the
    /// nets it named then, and so is one that an error of the program's
    /// quotes, though nothing links the two.
    pub(crate) fn told(
        error: &(dyn Error + 'static),
        nets: Option<RefusedNets>,
        met: &[Quotable],
    ) -> Option<Said> {
        if let Some(said) = Said::of_library(error, nets) {
            if met.is_empty() {
                return Some(said);
            }
            let text = error.to_string();
            let same = met.iter().find(|refusal| refusal.words[0] == text);
            return Some(same.map_or(said, |refusal| refusal.said.clone()));
        }
        let mut quotable = met.to_vec();
        quotable.extend(linked(error));
        if quotable.is_empty() {
            return None;
        }
        Said::quoting(&error.to_string(), &quotable)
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
    /// recorded them; `None` where each is told in its own words. `met` is
    /// every write refused to the firing's functions, which an error of the
    /// program's may quote.
    pub(crate) fn of_failure(
        (error, nets): (&(dyn Error + 'static), Option<RefusedNets>),
        later: Option<(&LaterFailure, Option<RefusedNets>)>,
        met: &[Quotable],
    ) -> Option<Said> {
        // A try of the firing, the one a failing wait between tries followed
        // or the one it last failed before a deadline, a cancel or a copy
        // ended it there, is told as its `TryFailed` told it, or would have,
        // with the nets that try's failures named.
        if let Some((tried, _)) = later.filter(|(later, _)| later.tried) {
            let then = Said::of_failure(
                (&*tried.error, tried.nets),
                tried.later.as_deref().map(|later| (later, later.nets)),
                met,
            );
            let first = Said::told(error, nets, met);
            if first.is_none() && then.is_none() {
                return None;
            }
            let then = then.unwrap_or_else(|| {
                Said::program(failure_text(&*tried.error, tried.later.as_deref()))
            });
            let mut said = first.unwrap_or_else(|| Said::program(error.to_string()));
            said.lead();
            said.extend(Said::text(TRIED));
            said.extend(then);
            return Some(said);
        }
        let first = Said::told(error, nets, met);
        let Some((later, later_nets)) = later else {
            return first;
        };
        let then: &(dyn Error + 'static) = &*later.error;
        let after = Said::told(then, later_nets, met);
        if first.is_none() && after.is_none() {
            return None;
        }
        let mut said = first.unwrap_or_else(|| Said::program(error.to_string()));
        said.lead();
        said.extend(Said::text(format!("{THEN}{}: ", later.words())));
        said.extend(after.unwrap_or_else(|| Said::program(then.to_string())));
        Some(said)
    }

    /// What `error`, the error a firing failed with, says; `None` for one of
    /// the program's that quotes none of the library's, which keeps its words
    /// ([`for_a_reader`]). `nets` are the nets the firing's own refusal names,
    /// as its hold recorded them.
    pub(crate) fn of(error: &(dyn Error + 'static), nets: Option<RefusedNets>) -> Option<Said> {
        Said::of_library(error, nets).or_else(|| Said::told(error, None, &[]))
    }

    /// [`of`](Said::of), for an error of the library's alone.
    fn of_library(error: &(dyn Error + 'static), nets: Option<RefusedNets>) -> Option<Said> {
        if let Some(error) = error.downcast_ref::<NetError>() {
            return Some(net_error(error, nets));
        }
        // As a copy that could not be made quotes it, boxed.
        if let Some(error) = error.downcast_ref::<Box<NetError>>() {
            return Some(net_error(error, nets));
        }
        if let Some(said) = refusal(error) {
            return Some(said);
        }
        if let Some(error) = error.downcast_ref::<CommandError>() {
            return Some(match error {
                CommandError::Net(error) => net_error(error, nets),
                #[cfg(feature = "serde")]
                CommandError::NotSerializable { place, name }
                | CommandError::CannotEncodeToken { place, name, .. } => {
                    plain(error, &[beside(name, place)])
                }
                #[allow(unreachable_patterns)]
                _ => plain(error, &[]),
            });
        }
        if let Some(failed) = error.downcast_ref::<FiringFailed>() {
            return Some(firing(failed));
        }
        // As a driver's error quotes it, boxed.
        if let Some(failed) = error.downcast_ref::<Box<FiringFailed>>() {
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
        if let Some(refused) = error.downcast_ref::<PlacementError>() {
            return Some(plain(refused, &ids_of_a_placement(refused)));
        }
        if let Some(refused) = error.downcast_ref::<OutputRefused>()
            && !refused.also.is_empty()
        {
            return Some(plain(refused, &ids_of_a_result(&refused.also)));
        }
        if let Some(refused) = error.downcast_ref::<crate::AmountsRefused>()
            && !refused.also.is_empty()
        {
            return Some(plain(refused, &ids_of_a_result(&refused.also)));
        }
        if let Some(error) = error.downcast_ref::<DriverError>() {
            return Some(match error {
                DriverError::TooManyFirings {
                    transition, name, ..
                } => plain(error, &[beside(name, transition)]),
                _ => plain(error, &[]),
            });
        }
        None
    }
}

/// The errors of the library's that `error`, one of the program's, was made
/// from, at any remove, and that its words may quote: those of its source
/// chain, and what a [`std::io::Error`] wraps, which its own source leaves
/// out.
fn linked(error: &(dyn Error + 'static)) -> Vec<Quotable> {
    fn inside<'a>(error: &'a (dyn Error + 'static)) -> Option<&'a (dyn Error + 'static)> {
        if let Some(wrapped) = error
            .downcast_ref::<std::io::Error>()
            .and_then(std::io::Error::get_ref)
        {
            return Some(wrapped);
        }
        error.source()
    }
    std::iter::successors(inside(error), |error| inside(*error))
        .filter_map(|error| {
            let said = Said::of_library(error, None)?;
            Some(Quotable {
                words: [error.to_string(), format!("{error:?}")],
                said,
            })
        })
        .collect()
}

/// `text`, words of the program's, where it names a net by its id as the
/// library's messages do, with no error linked to it to say more, as a
/// panic's words or a kept message do: `net "NetId(7)"`, `the net NetId(7)`,
/// or the name alone in a `Debug` form, `"NetId(7)"`, each for the caller to
/// name. Any other spelling is the program's own and stays, as an id beside
/// a name does. `None` where it names none so.
fn spelled(text: &str) -> Option<Vec<Part>> {
    const NET: &str = "NetId(";
    let mut parts = Vec::new();
    let (mut said, mut rest) = (String::new(), text);
    while let Some(at) = rest.find(NET) {
        let (before, id) = rest.split_at(at);
        let named = id[NET.len()..].split_once(')').and_then(|(number, after)| {
            let quoted = before.strip_suffix('"').zip(after.strip_prefix('"'));
            let (before, after) = quoted.unwrap_or((before, after));
            let lead = before
                .strip_suffix("the net ")
                .or_else(|| before.strip_suffix("net "))
                .or_else(|| quoted.map(|_| before))?;
            Some((lead, NetId(number.parse().ok()?), after))
        });
        rest = if let Some((lead, net, after)) = named {
            said.push_str(lead);
            parts.push(Part::Text(std::mem::take(&mut said)));
            parts.push(Part::Net {
                id: Some(net),
                name: Some(format!("{net:?}")),
                again: false,
            });
            after
        } else {
            let (own, after) = rest.split_at(at + NET.len());
            said.push_str(own);
            after
        };
    }
    if parts.is_empty() {
        return None;
    }
    said.push_str(rest);
    parts.push(Part::Text(said));
    Some(parts)
}

/// `text`, words of the program's as a panic or an error that is text alone
/// carries them, for a reader outside the process: with each net it names by
/// the library's id for it as `name` has it.
pub fn for_a_reader(text: &str, name: &mut dyn FnMut(NetMention<'_>) -> String) -> String {
    Said::program(text.to_owned()).render(name)
}

/// What a refusal of the library's that is not a [`NetError`] says: one a
/// [`NetError`] or a [`StepError`] carries, one of the drivers, a build's,
/// a template's or a token passed on wrongly, as a transition function may
/// meet each, alone or quoted; `None` for any other error.
fn refusal(error: &(dyn Error + 'static)) -> Option<Said> {
    if let Some(refused) = error.downcast_ref::<FunctionStillRunning>() {
        return Some(Said::named(refused.pieces()));
    }
    if let Some(refused) = error.downcast_ref::<ThreadUnavailable>() {
        return Some(Said::named(refused.pieces()));
    }
    if let Some(refused) = error.downcast_ref::<NoSpawner>() {
        return Some(Said::named(refused.pieces()));
    }
    if let Some(refused) = error.downcast_ref::<WaitWouldBlock>() {
        return Some(Said::named(refused.pieces()));
    }
    if let Some(refused) = error.downcast_ref::<NetHeld>() {
        return Some(Said::named(refused.pieces()));
    }
    if let Some(passed) = error.downcast_ref::<DeadlinePassed>()
        && passed.names_a_net()
    {
        return Some(Said::named(passed.pieces()));
    }
    if let Some(ran_out) = error.downcast_ref::<TimedOut>()
        && ran_out.names_a_net()
    {
        return Some(Said::named(ran_out.pieces()));
    }
    if let Some(refused) = error.downcast_ref::<DueFirst>() {
        return Some(Said::named(refused.pieces()));
    }
    if let Some(refused) = error.downcast_ref::<NotReserved>() {
        return Some(Said::named(not_reserved_pieces(refused)));
    }
    if let Some(refused) = error.downcast_ref::<NotDue>() {
        return Some(plain(error, &[beside(&refused.name, &refused.transition)]));
    }
    if let Some(refused) = error.downcast_ref::<PassOnRefused>() {
        return Some(plain(error, &ids_of_a_pass(refused)));
    }
    if let Some(refused) = error.downcast_ref::<BuildError>() {
        return Some(Said::named(build_pieces(refused)));
    }
    #[cfg(feature = "serde")]
    if error.is::<crate::TemplateError>() {
        return Some(plain(error, &[]));
    }
    None
}

/// What `error` says for a reader outside the process, each place and
/// transition by its name alone, a token by its number, and each net in the
/// error's own name for it, `net "Cabin"` or `net "NetId(7)"`, but those
/// `name` writes; `None` for an error that is not the library's.
pub(crate) fn outside_words(
    error: &(dyn Error + 'static),
    name: &mut dyn FnMut(NetMention<'_>) -> Option<String>,
) -> Option<String> {
    let said = Said::of(error, None)?;
    Some(said.render(&mut |net| {
        name(net).unwrap_or_else(|| match (net.name, net.id) {
            (Some(own), _) if net.again => format!("{own:?}"),
            (Some(own), _) => format!("net {own:?}"),
            (None, Some(id)) => format!("net \"{id:?}\""),
            (None, None) => "a net".to_owned(),
        })
    }))
}

/// What `error` says of a saved net that did not load, which serde keeps as
/// text alone: as [`outside_words`], a net no template built as `a net`, and
/// any other error in its own words. The ids are of no use there: they are
/// of a net that was not made, and a runner tells the text to its readers.
#[cfg(feature = "serde")]
pub(crate) fn words_without_ids(error: &(dyn Error + 'static)) -> String {
    let name = |again| if again { "that net" } else { "a net" }.to_owned();
    outside_words(error, &mut |net| {
        let by_id = net.id.map(|id| format!("{id:?}"));
        (net.name.is_none() || net.name == by_id.as_deref()).then(|| name(net.again))
    })
    .unwrap_or_else(|| for_a_reader(&error.to_string(), &mut |net| name(net.again)))
}

/// What `reasons`, those a restore is refused for, at least one, say
/// together, as [`words_without_ids`] says one error.
#[cfg(feature = "serde")]
pub(crate) fn words_of_a_load(reasons: &[CommandError]) -> String {
    let (pieces, named) = reasons_pieces(&reasons.iter().collect::<Vec<_>>());
    refused_write(pieces, named, None).render(&mut |net| {
        let by_id = net.id.map(|id| format!("{id:?}"));
        match net.name {
            Some(name) if by_id.as_deref() != Some(name) => format!("net {name:?}"),
            _ => "a net".to_owned(),
        }
    })
}

/// What `Display` writes for a name and the id beside it, and what a
/// reader outside the process is told: the name alone.
fn beside(name: &str, id: &impl std::fmt::Debug) -> (String, String) {
    (format!("{name:?} ({id:?})"), format!("{name:?}"))
}

/// What `Display` writes with the library's ids in what refuses a placement, each
/// in the message's order, beside what a reader outside the process is told.
fn ids_of_a_placement(refused: &PlacementError) -> Vec<(String, String)> {
    let (mut ids, also) = match refused {
        PlacementError::ForeignArc {
            transition,
            transition_name,
            also,
            ..
        } => (vec![beside(transition_name, transition)], also),
        PlacementError::NotAnOutputArc {
            transition,
            transition_name,
            place,
            name,
            also,
            ..
        }
        | PlacementError::WrongType {
            transition,
            transition_name,
            place,
            name,
            also,
            ..
        } => (
            vec![beside(transition_name, transition), beside(name, place)],
            also,
        ),
    };
    ids.extend(ids_of_a_result(also));
    ids
}

/// [`ids_of_a_placement`] of a token passed on wrongly.
fn ids_of_a_pass(refused: &PassOnRefused) -> Vec<(String, String)> {
    let mut ids = vec![beside(&refused.name, &refused.transition)];
    ids.extend(ids_of_a_result(&refused.also));
    ids
}

/// [`ids_of_a_placement`] of the reasons `also` that a result is refused for.
fn ids_of_a_result(also: &[ResultRefusal]) -> Vec<(String, String)> {
    let ids = also.iter().map(|reason| match reason {
        ResultRefusal::Placement(refused) => ids_of_a_placement(refused),
        ResultRefusal::PassOn(refused) => ids_of_a_pass(refused),
        ResultRefusal::Output(_) | ResultRefusal::Reach(_) | ResultRefusal::Amount(_) => Vec::new(),
    });
    ids.flatten().collect()
}

/// What `Display` writes for a token, and what a reader outside the
/// process is told: its number, as the wire carries it.
#[cfg(feature = "serde")]
fn token(token: crate::ids::TokenId) -> (String, String) {
    (format!("token {token:?}"), format!("token {token}"))
}

/// The words of a place or a transition that does not exist, which goes by
/// its id alone: the id left out for a reader outside the process.
fn unknown(error: &NetError, what: &str) -> Said {
    let text = error.to_string();
    match text.split_once(": ") {
        Some((lead, _)) => Said::text(format!("{lead}: no {what} of this net has the id given")),
        None => Said::text(text),
    }
}

/// What a [`NetError`] says.
fn net_error(error: &NetError, nets: Option<RefusedNets>) -> Said {
    // A refusal of a write, with every other reason it tells: the net
    // written to, the encapsulated net around, and the net a function's
    // writes land in are known by the ids the firing's hold or its landing
    // recorded.
    // One token that cannot be duplicated quotes its cause, told below.
    #[cfg(feature = "serde")]
    let alone = matches!(error, NetError::CannotDuplicate { also, .. } if also.is_empty());
    #[cfg(not(feature = "serde"))]
    let alone = false;
    if !alone && let Some((pieces, named)) = refusal_pieces(error) {
        return refused_write(pieces, named, nets);
    }
    match error {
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
        NetError::SubnetInUse(waits) => Said::named(waits.pieces()),
        NetError::NotOutermost { net, act } => Said::named(not_outermost_pieces(*net, act)),
        NetError::NetHeld(refused) => Said::named(refused.pieces()),
        NetError::DueFirst(refused) => Said::named(refused.pieces()),
        NetError::FunctionStillRunning(refused) => Said::named(refused.pieces()),
        NetError::ThreadUnavailable(refused) => Said::named(refused.pieces()),
        NetError::NoSpawner(refused) => Said::named(refused.pieces()),
        NetError::WaitWouldBlock(refused) => Said::named(refused.pieces()),
        NetError::NotReserved(refused) => Said::named(not_reserved_pieces(refused)),
        NetError::ForeignFiring(refused) => Said::named(refused.pieces()),
        NetError::NoSuchPlace { .. } => unknown(error, "place"),
        NetError::NoSuchNet { .. } => Said::text(
            "no such net: neither this net nor a net inside it has the id given".to_owned(),
        ),
        NetError::UnknownTransition { .. } => unknown(error, "transition"),
        NetError::NotInFlight { transition, name } => plain(error, &[beside(name, transition)]),
        NetError::NotDue(refused) => plain(error, &[beside(&refused.name, &refused.transition)]),
        NetError::QuantitativePlace { place, name, .. }
        | NetError::NotQuantitative { place, name, .. }
        | NetError::NoClonePlace { place, name }
        | NetError::NotNested { place, name }
        | NetError::NotSubnet { place, name } => plain(error, &[beside(name, place)]),
        #[cfg(feature = "serde")]
        NetError::CannotDuplicate {
            place,
            name,
            token: id,
            ..
        } => plain(error, &[beside(name, place), token(*id)]),
        _ => plain(error, &[]),
    }
}

/// What the pieces of a refused write say, the nets in their numbered places
/// `named`, known by the ids `nets` gives.
fn refused_write(
    pieces: Vec<Piece>,
    named: Vec<RefusalNet<'_>>,
    nets: Option<RefusedNets>,
) -> Said {
    // The net around is the nearest, which is told first.
    let mut around = nets.and_then(|nets| nets.around);
    let named: Vec<(Option<NetId>, Option<&str>)> = named
        .into_iter()
        .map(|net| match net {
            RefusalNet::Written(own) | RefusalNet::Landing(own) => {
                (nets.map(|nets| nets.net), Some(own))
            }
            RefusalNet::Around(own) => (around.take(), Some(own)),
        })
        .collect();
    Said::of_pieces(pieces, &named)
}

impl NetError {
    /// What this one reason of a refused write says for a reader outside the
    /// process, none of the others it tells, each net it names as `name`
    /// writes it: in the words it has alone, or, where it `follows` another,
    /// without the act refused. `net` is the net written to and `around` the
    /// encapsulated net this reason tells of, by their ids.
    ///
    /// Hidden: for the runner crate, which answers each reason with a code
    /// and words of its own.
    #[doc(hidden)]
    pub fn reason_naming(
        &self,
        follows: bool,
        (net, around): (NetId, Option<NetId>),
        name: &mut dyn FnMut(NetMention<'_>) -> String,
    ) -> String {
        let nets = Some(RefusedNets { net, around });
        if refusal_pieces(self).is_none() {
            return net_error(self, nets).render(name);
        }
        let pieces = if follows {
            reason_pieces(self)
        } else {
            refusal_alone(self)
        };
        refused_write(pieces, refusal_nets(self), nets).render(name)
    }
}

/// What a [`SelectionFailed`] says, the net that chose known by its id.
fn selection(failed: &SelectionFailed) -> Said {
    Said::of_pieces(
        selection_pieces(failed.fault(), inside_net(&failed.path), false),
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
            &[],
        )
        .unwrap_or_else(|| Said::program(failed.error_text())),
    );
    said
}

/// What an error says whose message names places or transitions by name
/// and id, or tokens by id, `pairs` in the order it names them: its message
/// with each id beside a name left out and each token by its number, and a
/// library error it ends by quoting, its [`source`](Error::source), said in
/// turn.
fn plain(error: &(dyn Error + 'static), pairs: &[(String, String)]) -> Said {
    let text = error.to_string();
    if let Some(source) = error.source() {
        let quoted = source.to_string();
        if !quoted.is_empty()
            && let Some(head) = text.strip_suffix(&quoted)
        {
            let mut said = Said::text(alone(head, pairs));
            said.extend(Said::of(source, None).unwrap_or_else(|| Said::program(quoted)));
            return said;
        }
    }
    Said::text(alone(&text, pairs))
}

/// `text` with the first of each of `pairs`, in order, as `Display` writes
/// it, `"Name" (PlaceId(3))` or `token TokenId(5)`, written as a reader
/// outside the process is told it, `"Name"` or `token 5`.
fn alone(text: &str, pairs: &[(String, String)]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    for (written, told) in pairs {
        if let Some(at) = rest.find(written.as_str()) {
            out.push_str(&rest[..at]);
            out.push_str(told);
            rest = &rest[at + written.len()..];
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::{NetMention, Said};
    use crate::encapsulated::RefusedNets;
    use crate::error::{CarrierNames, FiringOutOfReach, LaterFailure, OutOfReach, failure_text};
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
            firing: FiringId::new(1),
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
        let said = Said::of_failure((&*first, None), Some((&refusal, None)), &[])
            .expect("the refusal is the library's");
        assert_eq!(
            said.render(&mut |_| String::new()),
            "A: it was refused; then its transition function failed: no such place: no place of \
             this net has the id given"
        );
    }

    /// Words of the program's that name a net by its id as the library's
    /// messages do leave it to the caller to name; any other spelling is the
    /// program's own.
    #[test]
    fn words_that_name_a_net_by_its_id_as_a_message_does_name_it() {
        for (text, told) in [
            ("of net \"NetId(7)\" is", "of <7 NetId(7)> is"),
            ("the net NetId(7), not", "<7 NetId(7)>, not"),
            ("by net NetId(7)", "by <7 NetId(7)>"),
            ("the net \"NetId(7)\" kept", "<7 NetId(7)> kept"),
            (
                "{ net: \"NetId(7)\", place: None }",
                "{ net: <7 NetId(7)>, place: None }",
            ),
            (
                "net NetId(1) is inside net NetId(2)",
                "<1 NetId(1)> is inside <2 NetId(2)>",
            ),
            (
                "place \"A\" (PlaceId(1)) holds no token TokenId(5)",
                "place \"A\" (PlaceId(1)) holds no token TokenId(5)",
            ),
            (
                "a SubnetId(4), net NetId(x), a field NetId(4), and net NetId(",
                "a SubnetId(4), net NetId(x), a field NetId(4), and net NetId(",
            ),
            ("", ""),
        ] {
            assert_eq!(super::for_a_reader(text, &mut mention), told);
        }
    }

    /// Of two refusals quoted, one's words within the other's, each is found
    /// whole.
    #[test]
    fn a_quote_that_holds_another_is_found_whole() {
        let refusal = |minimum: &str| super::Quotable {
            words: [minimum.to_owned(), format!("Debug {minimum}")],
            said: Said::text(minimum.to_uppercase()),
        };
        let met = [refusal("full"), refusal("full, inside")];
        let error = std::io::Error::other("a full, inside; Debug full; full");
        let said = Said::told(&error, None, &met).expect("it quotes them");
        assert_eq!(said.render(&mut mention), "a FULL, INSIDE; FULL; FULL");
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
                firing: FiringId::new(3),
                path,
                reserved,
                between_tries: false,
                names,
                also: Box::default(),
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
            stays: None,
        };
        let no_spawner = NoSpawner {
            transition: TransitionId::new(0),
            name: "Fetch".to_owned(),
            refused: None,
            path: path.clone(),
            names: names.clone(),
            stays: None,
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
                    between_tries: false,
                    names: names.clone().expect("names"),
                }),
                vec![own],
            ),
            (
                Box::new(NetError::TokensBeingRead {
                    transition: TransitionId::new(1),
                    name: "Grab".to_owned(),
                    reader: Some((TransitionId::new(0), "Peek".into())),
                    firing: Some(crate::FiringId::new(1)),
                    abandoned: None,
                    loan: false,
                    between_tries: false,
                    path: path.clone(),
                    names: names.clone(),
                    takes: false,
                }),
                vec![own],
            ),
            (
                Box::new(NetError::BeingRead {
                    place: PlaceId::new(1),
                    name: "Inbox".into(),
                    token: TokenId::new(0),
                    act: "remove a token from",
                    reader: Some((TransitionId::new(0), "Peek".into())),
                    firing: Some(FiringId::new(1)),
                    abandoned: None,
                    loan: false,
                    between_tries: false,
                    path: path.clone().into(),
                    names: names.clone(),
                    also: Box::default(),
                }),
                vec![
                    own,
                    ("\"Inbox\" (PlaceId(1))", "\"Inbox\""),
                    ("token TokenId(0)", "token 0"),
                ],
            ),
            (
                Box::new(NetError::InFlight {
                    transition: TransitionId::new(0),
                    name: "Turn".to_owned(),
                    firing: FiringId::new(3),
                    path: path.clone(),
                    reserved: false,
                    between_tries: false,
                    names: names.clone(),
                    also: Box::default(),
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
                    also: Box::default(),
                    name: "Ring".into(),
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
                Box::new(NetError::NotOutermost {
                    net: NetId(8),
                    act: "setting the clock",
                }),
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
            also: Box::default(),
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

    /// Every error of the library a failed firing's text can say, alone or
    /// quoted, says no id of the library's for a reader outside the
    /// process: each place and transition by its name alone, a token by its
    /// number, a place or a transition that does not exist with no id at
    /// all, a way whose names are gone without its places' ids, and each
    /// net by the caller's name for it. So says `NetError::message_naming`,
    /// with each net in the error's own name for it.
    #[test]
    fn no_text_for_a_reader_outside_spells_an_id_of_the_library() {
        use crate::PressError;
        use crate::drivers::{DriverError, RunSummary};
        use crate::error::{
            BuildError, DueFirst, FiringFailed, FunctionStillRunning, NetHeld, NoSpawner, NotDue,
            NotReserved, PassOnFault, PassOnRefused, SelectionFailed, SelectionFault,
            ThreadUnavailable, WaitWouldBlock,
        };

        let at = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(10);
        let place = PlaceId::new(1);
        let shelf = || "Shelf".to_owned();
        let one = TokenId::new(7);
        let transition = TransitionId::new(2);
        let (path, names) = way();
        let gone = |reserved| NetError::InFlight {
            transition,
            name: "Turn".to_owned(),
            firing: FiringId::new(3),
            path: path.clone(),
            reserved,
            between_tries: false,
            names: None,
            also: Box::default(),
        };
        let stopped = FunctionStillRunning {
            firing: FiringId::new(1),
            transition,
            name: "Watch".to_owned(),
            path: path.clone(),
            around: false,
            names: names.clone(),
            also: Vec::new(),
            kind: FailureKind::TimedOut,
        };
        let cases: Vec<(BoxedError, &str)> = vec![
            (
                Box::new(NetError::NoSuchPlace { place }),
                "no such place: no place of this net has the id given",
            ),
            (
                Box::new(NetError::NoSuchNet { net: NetId(3) }),
                "no such net: neither this net nor a net inside it has the id given",
            ),
            (
                Box::new(NetError::UnknownTransition { transition }),
                "no such transition: no transition of this net has the id given",
            ),
            (
                Box::new(NetError::NoSuchToken {
                    place,
                    name: shelf(),
                    token: one,
                    also: Box::default(),
                }),
                "place \"Shelf\" holds no token 7",
            ),
            (
                Box::new(NetError::RemovedAlready {
                    place,
                    name: shelf(),
                    token: one,
                    also: Box::default(),
                }),
                "place \"Shelf\" loses token 7 once: this transition function removed it already, \
                 and the removal lands with the firing",
            ),
            (
                Box::new(NetError::TypeMismatch {
                    place,
                    name: shelf(),
                    expected: "u32",
                    found: "i64",
                    also: Box::default(),
                }),
                "place \"Shelf\" holds u32, not i64",
            ),
            (
                Box::new(NetError::PlaceFull {
                    place,
                    name: shelf(),
                    capacity: 1,
                    held: 1,
                    present: 1,
                    adding: 1,
                    also: Box::default(),
                }),
                "place \"Shelf\" has a capacity of 1 and holds 1, so it has room for 0 and not for 1",
            ),
            (
                Box::new(NetError::TooFewTokens {
                    place,
                    name: shelf(),
                    holds: 1,
                    count: 2,
                    also: Box::default(),
                }),
                "place \"Shelf\" holds 1 token, not 2",
            ),
            (
                Box::new(NetError::BelowMinimum {
                    place,
                    name: shelf(),
                    minimum: 2,
                    present: 2,
                    left: 1,
                    landing: None,
                    also: Box::default(),
                }),
                "place \"Shelf\" keeps 2, and it would be left with 1 of the 2 present",
            ),
            (
                Box::new(NetError::NoClonePlace {
                    place,
                    name: shelf(),
                }),
                "place \"Shelf\" cannot clone its tokens",
            ),
            (
                Box::new(NetError::NotNested {
                    place,
                    name: shelf(),
                }),
                "place \"Shelf\" holds no nets",
            ),
            (
                Box::new(NetError::NotSubnet {
                    place,
                    name: shelf(),
                }),
                "place \"Shelf\" holds no subnet",
            ),
            (
                Box::new(NetError::NotInFlight {
                    transition,
                    name: "Turn".to_owned(),
                }),
                "transition \"Turn\" is not in flight",
            ),
            (
                Box::new(NetError::SubnetHeld {
                    reads: false,
                    kept: None,
                    place: "Level".to_owned(),
                    transition,
                    name: "Enter".to_owned(),
                    firing: FiringId::new(3),
                    reserved: true,
                    between_tries: false,
                    names_each: false,
                    also: Box::default(),
                }),
                "the subnet of place \"Level\" is held still while firing 3 of transition \"Enter\", \
                 which has an arc on one of its ports, is reserved",
            ),
            (
                Box::new(NotDue {
                    net: NetId(3),
                    transition,
                    due: at,
                    name: "Ring".to_owned(),
                    now: std::time::SystemTime::UNIX_EPOCH,
                }),
                "transition \"Ring\" is not due until 1970-01-01T00:00:10.000Z, and the clock reads \
                 1970-01-01T00:00:00.000Z",
            ),
            (
                Box::new(NetError::ForeignFiring(Box::new(FiringOutOfReach {
                    net: NetId(6),
                    firing: FiringId::new(3),
                    transition,
                    name: "Ring".to_owned(),
                    from: NetId(4),
                    why: OutOfReach::AnotherTree,
                    net_name: "NetId(6)".to_owned(),
                }))),
                "a wait on <6 NetId(6)> cannot reach firing 3 of transition \"Ring\": its net is \
                 in another tree; wait for it on a net of that tree",
            ),
            (
                Box::new(NetError::FiringAbandoned {
                    firing: FiringId::new(3),
                    transition,
                    name: "Park".into(),
                    kind: FailureKind::Cancelled,
                    act: "put a token into",
                    place,
                    place_name: format!("{place:?}").into(),
                    net: NetId(5),
                    net_name: "Garage".into(),
                }),
                "cannot put a token into a place of <5 Garage> from a transition function: firing 3 \
                 of transition \"Park\" was cancelled and abandoned, and a write by its transition \
                 function is refused, since what it writes was to land with its firing, which will \
                 not land",
            ),
            (
                Box::new(gone(true)),
                "transition \"Turn\" is reserved in a net inside this one",
            ),
            (
                Box::new(NetError::SelectionFailed(SelectionFailed::new(
                    SelectionFault::NotOffered {
                        chosen: TransitionId::new(9),
                        name: None,
                        offered: vec![(transition, "Turn".to_owned())],
                    },
                ))),
                "the selector chose a transition this net does not have; it was offered the \
                 firable transitions [\"Turn\"], and answers with one of them",
            ),
            (
                Box::new(PassOnRefused {
                    transition,
                    name: "Pack".to_owned(),
                    why: PassOnFault::Twice,
                    also: Vec::new(),
                }),
                "transition \"Pack\" passed on one token twice: a transition function passes on the \
                 tokens its own firing lent it, each once",
            ),
            (
                Box::new(PressError::Switch(NetError::UnknownTransition {
                    transition,
                })),
                "no such transition: no transition of this net has the id given",
            ),
            (
                Box::new(DriverError::FunctionStillRunning {
                    summary: Box::new(RunSummary::default()),
                    error: stopped,
                }),
                "the run stopped: the function of firing 1 of \
                 transition \"Watch\" in <9 Worker>, a net inside <5 NetId(5)>, which token 1 at place \
                 \"Dock\" carries, has not returned, and neither its net, the nets around it nor the nets inside them launch anything until it returns: it was abandoned when its firing ran out of time",
            ),
            (
                Box::new(DriverError::ThreadUnavailable {
                    summary: Box::new(RunSummary::default()),
                    error: ThreadUnavailable {
                        transition,
                        name: "Turn".to_owned(),
                        reason: "no threads here".to_owned(),
                        path: path.clone(),
                        names: None,
                        stays: None,
                    },
                }),
                "the run stopped: transition \"Turn\" in a net inside this one, did not launch: no thread could be had for its transition function (no threads here), so nothing was taken and no firing was recorded; a transition function runs on a thread of its own unless its transition is declared inline",
            ),
            (
                Box::new(DriverError::NoSpawner {
                    summary: Box::new(RunSummary::default()),
                    error: NoSpawner {
                        transition,
                        name: "Fetch".to_owned(),
                        refused: None,
                        path: path.clone(),
                        names: names.clone(),
                        stays: None,
                    },
                }),
                "the run stopped: transition \"Fetch\" in <9 Worker>, a net inside <5 NetId(5)>, \
                 which token 1 at place \"Dock\" carries, cannot launch: its function is async, and \
                 its tree has no spawner to hand its task to: give the outermost net one with \
                 Net::set_spawner",
            ),
            (
                Box::new(DriverError::WaitWouldBlock {
                    summary: Box::new(RunSummary::default()),
                    error: WaitWouldBlock {
                        firing: None,
                        transition,
                        name: "Fetch".to_owned(),
                        path: path.clone(),
                        names: None,
                    },
                }),
                "the run stopped: a wait for a firing of transition \"Fetch\" in a net inside this \
                 one, would block: its function is async, and its executor runs tasks only on the \
                 calling thread; land it with catch_up once the executor has run it",
            ),
            (
                Box::new(DriverError::NetHeld {
                    summary: Box::new(RunSummary::default()),
                    error: NetHeld {
                        transition,
                        name: "Unload".to_owned(),
                        net: NetId(4),
                        path: Vec::new(),
                        around: "NetId(4)".to_owned(),
                    },
                }),
                "the run was refused: the net is held still, since transition \"Unload\" of <4 \
                 NetId(4)> is firable and waits; it launches nothing until that transition has its \
                 turn in its net, is no longer firable or waits only for firings reserved or \
                 between tries",
            ),
            (
                Box::new(DueFirst {
                    net: NetId(9),
                    transition,
                    due: at,
                    also: Box::default(),
                    name: "Ring".into(),
                    path: path.clone(),
                    reached: true,
                    kind: crate::clock::DueKind::Fire,
                    names: None,
                }),
                "the clock stands still, and transition \"Ring\" in a net inside this one, is due to \
                 fire at 1970-01-01T00:00:10.000Z, the clock's reading, and has not been chosen: \
                 that happens when its net next chooses, once nothing holds it up",
            ),
            (
                Box::new(NotReserved {
                    net: NetId(6),
                    transition: None,
                    firing: Some(FiringId::new(4)),
                    waits_for_launch: false,
                    cancel: true,
                    next_try_at: None,
                    net_name: "NetId(6)".to_owned(),
                }),
                "firing 4 of <6 NetId(6)> is not reserved; a cancel cancels a firing that waits for \
                 its launch",
            ),
            (
                Box::new(DriverError::FiringFailed {
                    summary: Box::new(RunSummary::default()),
                    error: Box::new(FiringFailed {
                        firing: FiringId::new(1),
                        transition,
                        name: "Break".into(),
                        kind: FailureKind::TransitionFunction,
                        error: std::sync::Arc::new(std::io::Error::other("broke")),
                        later: None,
                        path: Vec::new(),
                        nested_ids: Vec::new(),
                        names: None,
                        switched_off: false,
                    }),
                }),
                "the run stopped on a failed firing: transition \"Break\" failed: broke",
            ),
            (
                Box::new(BuildError::InFlight {
                    place: "Yard".to_owned(),
                    transition,
                    name: "Work".to_owned(),
                    firing: FiringId::new(1),
                    path: path.clone(),
                    reserved: true,
                    between_tries: false,
                    names: names.clone(),
                    also: Box::default(),
                }),
                "place \"Yard\" is given a net that cannot come under this net's clock: transition \
                 \"Work\" is reserved in <9 Worker>, a net inside <5 NetId(5)>, which token 1 at \
                 place \"Dock\" carries",
            ),
        ];
        #[cfg(feature = "serde")]
        let cases = {
            let mut cases = cases;
            let source = serde_json::from_str::<u8>("x").expect_err("not a number");
            cases.extend::<[(BoxedError, &str); 3]>([
                (
                    Box::new(NetError::CannotSerialize {
                        place,
                        name: shelf(),
                        token: one,
                        source,
                        also: Box::default(),
                    }),
                    "place \"Shelf\": token 7 cannot be serialised: expected value at line 1 \
                     column 1",
                ),
                (
                    Box::new(NetError::CannotDuplicate {
                        place,
                        name: shelf(),
                        token: one,
                        source: Box::new(NetError::NoSuchPlace { place }),
                        also: Box::default(),
                    }),
                    "place \"Shelf\": token 7 cannot be duplicated: no such place: no place of \
                     this net has the id given",
                ),
                (
                    Box::new(crate::TemplateError::Factory {
                        name: "Shed".to_owned(),
                        source: Box::new(NetError::NotSubnet {
                            place,
                            name: shelf(),
                        }),
                    }),
                    "template \"Shed\" failed to build its net: place \"Shelf\" holds no subnet",
                ),
            ]);
            cases
        };
        for (error, words) in cases {
            let said = Said::of(&*error, None).expect("the library's own error");
            let text = said.render(&mut mention);
            assert_eq!(text, words, "{error}");
            let outside = super::outside_words(&*error, &mut |_| None).expect("the library's");
            for id in ["PlaceId(", "TransitionId(", "TokenId(", "FiringId("] {
                assert!(!outside.contains(id), "{outside}");
            }
        }
    }

    /// `NetError::message_naming` says what a failed firing's text says,
    /// each net it does not name in the error's own name for it.
    #[test]
    fn a_refusal_for_a_reader_outside_names_its_nets_in_its_own_words() {
        let error = NetError::BeingRead {
            place: PlaceId::new(1),
            name: "Inbox".into(),
            token: TokenId::new(0),
            act: "remove a token from",
            reader: Some((TransitionId::new(0), "Peek".into())),
            firing: Some(FiringId::new(1)),
            abandoned: None,
            loan: false,
            between_tries: false,
            path: way().0.into(),
            names: way().1,
            also: Box::default(),
        };
        assert_eq!(
            error.message_naming(None, None),
            "cannot remove a token from place \"Inbox\": token 0 is being read by the firing of \
             transition \"Peek\" in net \"Worker\", a net inside net \"NetId(5)\", which token 1 at \
             place \"Dock\" carries, until its firing lands"
        );
        let abandoned = NetError::FiringAbandoned {
            firing: FiringId::new(3),
            transition: TransitionId::new(0),
            name: "Park".into(),
            kind: FailureKind::TimedOut,
            act: "remove a token from",
            place: PlaceId::new(2),
            place_name: "PlaceId(2)".into(),
            net: NetId(5),
            net_name: "NetId(5)".into(),
        };
        assert_eq!(
            abandoned.message_naming(Some(("the garage", "the garage")), None),
            "cannot remove a token from a place of the garage from a transition function: firing \
             3 of transition \"Park\" ran out of time and was abandoned, and a write by its \
             transition function is refused, since what it writes was to land with its firing, \
             which will not land"
        );
        assert!(
            abandoned
                .to_string()
                .contains("\"PlaceId(2)\" of net \"NetId(5)\"")
        );
        assert_eq!(
            error.to_string(),
            "cannot remove a token from place \"Inbox\" (PlaceId(1)): token TokenId(0) is being read \
             by the firing of transition \"Peek\" in net \"Worker\", a net inside net \"NetId(5)\", \
             which token 1 at place \"Dock\" carries, until its firing lands",
            "its own words keep the ids"
        );
    }
}
