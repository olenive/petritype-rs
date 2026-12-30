//! What the event log knows of tokens: how each one looked when it was put
//! down or changed ([`Look`]), and which tokens stood in each place, in
//! their place's order, at one moment ([`Roster`]).
//!
//! The log keeps a look once for each change of a token: the
//! [`Logged`](crate::Logged) entry that put it down or changed it carries
//! it, and a token that sits unchanged costs nothing more. A roster is the
//! log's base one advanced entry by entry, so that a reader can name the
//! tokens a place held at any entry and say how each looked then.

use std::mem::{size_of, size_of_val};

use petritype::style::Rgb;
use petritype::{FiringId, InputToken, PlaceId, PlacedToken, TokenId, TransitionId};

use crate::log::{Entry, Logged, placed, taken};

/// How a token looked when the log last saw it put down or changed: the
/// label its net rendered for it, cut to a cap, and the fill its runtime
/// gave it.
///
/// The full value of a token is never kept: a label is display text, and a
/// host cuts it to a cap of its own ([`new`](Look::new)), so that one
/// aberrant token cannot use up a log. With the `serde` feature it is
/// `Serialize` and `Deserialize`, the fill written as `#rrggbb` and left
/// out when there is none; reading refuses a fill written any other way.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Look {
    /// The label. One made by [`new`](Look::new) is the first `cap`
    /// characters of the text it was given, followed by [`CUT`](Look::CUT)
    /// when anything was cut, so at most `cap` characters and the marker's
    /// three.
    pub label: String,
    /// The fill, or `None` for a token whose runtime gave it none.
    #[cfg_attr(
        feature = "serde",
        serde(default, with = "hex", skip_serializing_if = "Option::is_none")
    )]
    pub fill: Option<Rgb>,
}

impl Look {
    /// The marker a cut label ends with, the one the core and the wire cut
    /// a label with.
    pub const CUT: &'static str = "...";

    /// A look of `label`, kept to its first `cap` characters, on a
    /// character boundary, with [`CUT`](Look::CUT) after them when anything
    /// was cut, by the rule the core cuts a label by; and `fill`.
    ///
    /// ```
    /// use petritype_activity::Look;
    ///
    /// assert_eq!(Look::new("Car 7", None, 200).label, "Car 7");
    /// assert_eq!(Look::new("Hélène", None, 3).label, "Hél...");
    /// ```
    pub fn new(label: &str, fill: Option<Rgb>, cap: usize) -> Look {
        let label = match label.char_indices().nth(cap) {
            Some((byte, _)) => format!("{}{}", &label[..byte], Look::CUT),
            None => label.to_owned(),
        };
        Look { label, fill }
    }

    /// About how many bytes it holds, its label's text among them: what a
    /// host counts against a budget.
    pub fn bytes(&self) -> usize {
        size_of::<Look>() + self.label.len()
    }
}

/// The fill as `#rrggbb`, by the core's own spelling of it.
#[cfg(feature = "serde")]
mod hex {
    use petritype::style::Rgb;
    use serde::de::Error as _;
    use serde::{Deserialize, Deserializer, Serializer};

    pub(super) fn serialize<S: Serializer>(fill: &Option<Rgb>, s: S) -> Result<S::Ok, S::Error> {
        match fill {
            Some(fill) => s.serialize_some(&fill.to_string()),
            None => s.serialize_none(),
        }
    }

    /// `#rrggbb`, or none; anything else is refused.
    pub(super) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Rgb>, D::Error> {
        match Option::<String>::deserialize(d)? {
            None => Ok(None),
            Some(text) => Rgb::hex(&text).map(Some).ok_or_else(|| {
                D::Error::custom(format!("a fill is written #rrggbb, not {text:?}"))
            }),
        }
    }
}

/// The tokens a log can name in each place at one moment, in their place's
/// order, oldest first, and how each one looked then.
///
/// A place's count is the [`Standing`](crate::Standing)'s to say; a roster
/// names as many of them as its log can. A host that reads a net only in
/// part, such as the first page of a place's tokens, names those; a
/// correction of a count names no token, so after one the roster names none
/// in that place until tokens come again. A reader draws the tokens past
/// the ones named as tokens with no name.
///
/// [`advance`](Roster::advance) moves it on by a logged entry, by the
/// core's rules of where tokens go: a firing takes from the front of its
/// places and puts at the back, a token taken by a launch keeps its slot
/// among the others of its place, unlisted, until its firing lands or
/// fails, a failure leaves every token it took where it stood, and a
/// token keeps its look until its firing lands. A landing or a failure
/// finds what its launch took by its firing's id. A roster keeps a look
/// only for a token it names, in a place or taken by a launch.
///
/// A token is known by its place and its id together. A subnet counts its
/// ids apart from the net around it, so a token of the net and one at a port
/// of a subnet place can have the same id, and each has a look of its own.
///
/// With the `serde` feature it is `Serialize` and `Deserialize`, written as
/// `places`, `looks`, `flying` and, when there are any, `firings`: what
/// each firing in flight took, as `[firing, transition, taken]`. `flying`
/// is the form without firing ids, `[transition, taken]`, which
/// names no firing: a landing or a failure of that transition whose firing
/// the roster does not know ends it. Reading refuses a list out of the
/// order of its ids (the firings in the order of their transitions, then
/// of their ids' numbers) or naming an id twice, which the lookups that
/// search it could not read, and leaves out a place written with no token
/// and a look for a token named nowhere, which an earlier version could
/// write. A look is written as `[place, token, look]`. An earlier version
/// wrote it without the place: it is read as that of the one place that
/// names the token, and left out where two do.
///
/// ```
/// use petritype::{Does, FiringId, InputToken, PlaceId, PlacedToken, TokenId, TransitionId};
/// use petritype_activity::{Entry, Logged, Look, Roster};
///
/// let (queue, done) = (PlaceId::new(0), PlaceId::new(1));
/// let (firing, transition) = (FiringId::new(1), TransitionId::new(0));
/// let mut roster = Roster::default();
/// roster.set_place(
///     queue,
///     [(TokenId::new(1), Some(Look::new("ann", None, 200))), (TokenId::new(2), None)],
/// );
/// let logged = |entry, looks| Logged { seq: 0, at_ms: 0, entry, looks };
/// roster.advance(&logged(
///     Entry::Launched {
///         firing,
///         transition,
///         tokens: Some(vec![InputToken { arc: 0, place: queue, id: TokenId::new(1), does: Does::Take }]),
///         times: None,
///     },
///     vec![],
/// ));
/// assert_eq!(roster.tokens(queue), [TokenId::new(2)], "out with its firing");
/// roster.advance(&logged(
///     Entry::Landed {
///         firing,
///         transition,
///         produced: vec![PlacedToken { arc: 0, place: done, id: TokenId::new(3) }],
///         note: None,
///     },
///     vec![(done, TokenId::new(3), Look::new("ann, done", None, 200))],
/// ));
/// assert_eq!(roster.tokens(queue), [TokenId::new(2)]);
/// assert_eq!(roster.look(done, TokenId::new(3)).map(|look| &look.label[..]), Some("ann, done"));
/// assert_eq!(roster.look(queue, TokenId::new(1)), None, "gone");
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(try_from = "RosterData")
)]
pub struct Roster {
    /// Each place with tokens named, in the order of their ids, with the
    /// tokens in the place's order, those a launch took among them in the
    /// slots they keep.
    places: Vec<(PlaceId, Vec<TokenId>)>,
    /// The look of each named token, in a place or taken by a launch, with
    /// the place it is in or was taken from, in the order of the places' ids
    /// and then of the tokens'.
    looks: Vec<(PlaceId, TokenId, Look)>,
    /// What a firing in flight known only by its transition took, a
    /// transition at most once, in the order of their ids: what a roster
    /// written without firing ids kept, which named no firing.
    flying: Vec<(TransitionId, Vec<(PlaceId, TokenId)>)>,
    /// What each firing in flight took, by its id and with its transition,
    /// in the order of their transitions and then of their ids' numbers,
    /// which gives a roster one spelling and means nothing more.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Vec::is_empty"))]
    firings: Vec<Flying>,
    /// What each firing reserved and not launched took, kept as `firings`
    /// keeps what a firing in flight took, and moved there at its launch.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Vec::is_empty"))]
    reserved: Vec<Flying>,
}

/// What one firing in flight or reserved took: its id, its transition, and
/// the tokens, each with its place.
type Flying = (FiringId, TransitionId, Vec<(PlaceId, TokenId)>);

/// A roster as written, checked on reading.
#[cfg(feature = "serde")]
#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct RosterData {
    places: Vec<(PlaceId, Vec<TokenId>)>,
    looks: Vec<WrittenLook>,
    flying: Vec<(TransitionId, Vec<(PlaceId, TokenId)>)>,
    firings: Vec<Flying>,
    reserved: Vec<Flying>,
}

/// A look as written: with its token's place, or without it, as an earlier
/// version wrote one.
#[cfg(feature = "serde")]
#[derive(serde::Deserialize)]
#[serde(untagged)]
pub(crate) enum WrittenLook {
    At(PlaceId, TokenId, Look),
    Of(TokenId, Look),
}

#[cfg(feature = "serde")]
impl WrittenLook {
    /// What it was written in the order of.
    fn order(&self) -> (Option<PlaceId>, TokenId) {
        match self {
            WrittenLook::At(place, token, _) => (Some(*place), *token),
            WrittenLook::Of(token, _) => (None, *token),
        }
    }

    /// The look with its token's place: for one written without it, the only
    /// place that `named` has the token in, and `None` where there is none or
    /// more than one.
    pub(crate) fn placed(
        self,
        named: impl IntoIterator<Item = (PlaceId, TokenId)>,
    ) -> Option<(PlaceId, TokenId, Look)> {
        match self {
            WrittenLook::At(place, token, look) => Some((place, token, look)),
            WrittenLook::Of(token, look) => {
                let mut places = named.into_iter().filter(|(_, id)| *id == token);
                let (place, _) = places.next()?;
                places
                    .all(|(other, _)| other == place)
                    .then_some((place, token, look))
            }
        }
    }
}

#[cfg(feature = "serde")]
impl TryFrom<RosterData> for Roster {
    type Error = String;

    fn try_from(data: RosterData) -> Result<Self, Self::Error> {
        if !data.places.is_sorted_by(|a, b| a.0 < b.0) {
            return Err("a roster's places are out of the order of their ids, \
                        or name a place twice"
                .to_owned());
        }
        if !data.looks.is_sorted_by(|a, b| a.order() < b.order()) {
            return Err("a roster's looks are out of the order of their tokens, \
                        or name a token twice"
                .to_owned());
        }
        if !data.flying.is_sorted_by(|a, b| a.0 < b.0) {
            return Err("a roster's transitions in flight are out of order, \
                        or name a transition twice"
                .to_owned());
        }
        let mut ids: Vec<u64> = data
            .firings
            .iter()
            .chain(&data.reserved)
            .map(|(f, ..)| f.get())
            .collect();
        ids.sort_unstable();
        if !data.firings.is_sorted_by(|a, b| order(a) < order(b))
            || !data.reserved.is_sorted_by(|a, b| order(a) < order(b))
            || ids.windows(2).any(|pair| pair[0] == pair[1])
        {
            return Err(
                "a roster's firings are out of the order of their transitions \
                        and ids, or name a firing twice"
                    .to_owned(),
            );
        }
        let mut roster = Roster {
            places: data.places,
            looks: Vec::new(),
            flying: data.flying,
            firings: data.firings,
            reserved: data.reserved,
        };
        for written in data.looks {
            if let Some((place, token, look)) = written.placed(roster.all_named()) {
                roster.set_look(place, token, look);
            }
        }
        roster.places.retain(|(_, tokens)| !tokens.is_empty());
        roster.forget_unnamed_looks();
        Ok(roster)
    }
}

impl Roster {
    /// The tokens named in `place`, in its order, oldest first, less those
    /// a launch took: empty for a place it names none in.
    pub fn tokens(&self, place: PlaceId) -> Vec<TokenId> {
        self.places
            .binary_search_by_key(&place, |(p, _)| *p)
            .map_or_else(|_| Vec::new(), |at| self.listed(place, &self.places[at].1))
    }

    /// The tokens of the names of `place` that no launch took.
    fn listed(&self, place: PlaceId, named: &[TokenId]) -> Vec<TokenId> {
        named
            .iter()
            .copied()
            .filter(|token| !self.is_flying(place, *token))
            .collect()
    }

    /// Whether a launch in flight took `token` from `place`.
    fn is_flying(&self, place: PlaceId, token: TokenId) -> bool {
        self.taken_in_flight().any(|taken| *taken == (place, token))
    }

    /// Every token it names, with its place, in one or taken by a launch.
    fn all_named(&self) -> impl Iterator<Item = (PlaceId, TokenId)> {
        let standing = self.places.iter();
        standing
            .flat_map(|(place, tokens)| tokens.iter().map(|token| (*place, *token)))
            .chain(self.taken_in_flight().copied())
    }

    /// Every token a launch in flight or a reservation took, with its place.
    fn taken_in_flight(&self) -> impl Iterator<Item = &(PlaceId, TokenId)> {
        self.flying.iter().flat_map(|(_, taken)| taken).chain(
            self.firings
                .iter()
                .chain(&self.reserved)
                .flat_map(|(.., taken)| taken),
        )
    }

    /// How the token `token` of `place`, there or taken from there by a
    /// launch, looked, if the roster names it and knows its look.
    pub fn look(&self, place: PlaceId, token: TokenId) -> Option<&Look> {
        self.look_at(place, token).ok().map(|at| &self.looks[at].2)
    }

    /// Where the look of a token stands among the looks, or would.
    fn look_at(&self, place: PlaceId, token: TokenId) -> Result<usize, usize> {
        self.looks
            .binary_search_by_key(&(place, token), |(place, token, _)| (*place, *token))
    }

    /// Every place with tokens named, in the order of their ids, with its
    /// tokens as [`tokens`](Roster::tokens) gives them; a place whose every
    /// named token a launch took is left out.
    pub fn places(&self) -> impl Iterator<Item = (PlaceId, Vec<TokenId>)> {
        self.places
            .iter()
            .map(|(place, named)| (*place, self.listed(*place, named)))
            .filter(|(_, tokens)| !tokens.is_empty())
    }

    /// Whether it names no token.
    pub fn is_empty(&self) -> bool {
        self.places.is_empty()
            && self.flying.is_empty()
            && self.firings.is_empty()
            && self.reserved.is_empty()
    }

    /// Names `tokens` in `place`, in its order, with the look of each that
    /// has one: what a host reads off a net at the moment its log begins.
    /// The place's names before are replaced, but for those a launch took,
    /// which a read does not list: they keep slots in front of the tokens
    /// named, since where they stood among those is not known.
    pub fn set_place(
        &mut self,
        place: PlaceId,
        tokens: impl IntoIterator<Item = (TokenId, Option<Look>)>,
    ) {
        let mut named: Vec<TokenId> = self
            .named(place)
            .iter()
            .copied()
            .filter(|token| self.is_flying(place, *token))
            .collect();
        self.forget_place(place);
        for (token, look) in tokens {
            if !named.contains(&token) {
                named.push(token);
            }
            if let Some(look) = look {
                self.set_look(place, token, look);
            }
        }
        self.put_place(place, named);
    }

    /// A place's names, those a launch took among them.
    fn named(&self, place: PlaceId) -> &[TokenId] {
        self.places
            .binary_search_by_key(&place, |(p, _)| *p)
            .map_or(&[], |at| &self.places[at].1)
    }

    /// About how many bytes it holds, the labels' text among them.
    pub fn bytes(&self) -> usize {
        let names: usize = self
            .places
            .iter()
            .map(|(_, tokens)| size_of::<(PlaceId, Vec<TokenId>)>() + size_of_val(&tokens[..]))
            .sum();
        let looks: usize = self
            .looks
            .iter()
            .map(|(.., look)| size_of::<(PlaceId, TokenId)>() + look.bytes())
            .sum();
        let flying: usize = self
            .flying
            .iter()
            .map(|(_, taken)| {
                size_of::<(TransitionId, Vec<(PlaceId, TokenId)>)>() + size_of_val(&taken[..])
            })
            .sum();
        let firings: usize = self
            .firings
            .iter()
            .chain(&self.reserved)
            .map(|(.., taken)| size_of::<Flying>() + size_of_val(&taken[..]))
            .sum();
        size_of::<Roster>() + names + looks + flying + firings
    }

    /// Moves the roster on by one logged entry: the tokens it took and put,
    /// by the core's rules, then the looks it carries for the tokens it put
    /// down or changed.
    ///
    /// - [`Reserved`](Entry::Reserved) takes the tokens it took out of the
    ///   list, as a launch does.
    /// - [`Launched`](Entry::Launched) takes the tokens it took out of the
    ///   list, each keeping its slot among the others of its place and its
    ///   look until the firing lands or fails. A token it read stays listed.
    ///   The launch of a firing reserved takes none: its reservation did.
    /// - [`Landed`](Entry::Landed) puts its produced tokens at the
    ///   back of their places, and the ones its launch took are gone, but
    ///   for one passed on to the place it was taken from, which keeps
    ///   its slot and its look. Its launch is found by its firing's id, or
    ///   else, for a roster written before firings had one, by its
    ///   transition.
    /// - [`Failed`](Entry::Failed) leaves the tokens it put back where they
    ///   stood, back in the slots they kept, its launch found as a
    ///   landing's is. A token whose launch the roster did not see has no
    ///   slot it knows, and stays unnamed.
    /// - [`Added`](Entry::Added) puts a token at the back, and
    ///   [`Removed`](Entry::Removed) takes one.
    /// - [`Count`](Entry::Count) names no token: the place's names are
    ///   forgotten. [`InFlight`](Entry::InFlight) off forgets what every
    ///   firing of the transition in flight took, and keeps what a firing
    ///   reserved took.
    ///
    /// A look the entry carries for a token the roster does not name is
    /// not kept.
    pub fn advance(&mut self, logged: &Logged) {
        match &logged.entry {
            Entry::Reserved {
                firing,
                transition,
                tokens,
                ..
            } => self.set_flying(*firing, *transition, taken(tokens).collect(), true),
            Entry::Launched {
                firing,
                transition,
                tokens: Some(tokens),
                ..
            } => self.set_flying(*firing, *transition, taken(tokens).collect(), false),
            Entry::Launched {
                firing,
                tokens: None,
                ..
            } => self.launch_reserved(*firing),
            Entry::Landed {
                firing,
                transition,
                produced,
                ..
            } => {
                let produced: Vec<(PlaceId, TokenId)> = placed(produced).collect();
                let gone: Vec<(PlaceId, TokenId)> = self
                    .take_flying(*firing, *transition)
                    .into_iter()
                    .filter(|taken| !produced.contains(taken))
                    .collect();
                self.unput(&gone);
                for &(place, token) in &produced {
                    self.put_down(place, token);
                }
            }
            Entry::Failed {
                firing,
                transition,
                put_back,
                ..
            } => {
                let put_back: Vec<(PlaceId, TokenId)> = placed(put_back).collect();
                // A token the launch took that the failure does not name is
                // named nowhere now, and keeps no look.
                let unnamed: Vec<(PlaceId, TokenId)> = self
                    .take_flying(*firing, *transition)
                    .into_iter()
                    .filter(|taken| !put_back.contains(taken))
                    .collect();
                self.unput(&unnamed);
            }
            Entry::Added { place, token } => self.put_back(*place, *token),
            Entry::Removed { place, token } => {
                self.take(*place, *token);
                self.forget_look(*place, *token);
            }
            Entry::Mutated { .. } => {}
            Entry::Count { place, .. } => self.forget_place(*place),
            Entry::InFlight { transition, on } => {
                if !on {
                    let flown = self.take_all_flying(*transition);
                    self.unput(&flown);
                }
            }
        }
        for (place, token, look) in &logged.looks {
            if self.names(*place, *token) {
                self.set_look(*place, *token, look.clone());
            }
        }
    }

    /// The roster that stood before `entries`, when this one stands after
    /// them, as far as the entries can tell: each is undone, the last
    /// first. A token they produced or added was not there before; one they
    /// took is named again, at the front of its place and with no look,
    /// since how it looked is not in an entry, unless a failure among them
    /// put it back, when it keeps the look it has; one they changed loses
    /// its look, which was another before; and a place a correction of a
    /// count touched names no token. What a firing in flight before the
    /// first entry had taken is not known, and neither are the looks of
    /// what it took: a token it took is unnamed, whether its firing is
    /// still in flight or landed or failed among the entries. A token a
    /// launch among the entries took is named where it stood, whether its
    /// firing failed or is still in flight. A token passed on to the place
    /// it was taken from stays in its slot with its look, unless its launch
    /// came before the first entry.
    pub fn worked_back(&self, entries: &[Entry]) -> Roster {
        let mut roster = self.clone();
        // What a launch or a reservation before the first entry took was out
        // of its place then: unnamed. What one among the entries took stays
        // in its slot, which is where it stood before it was taken.
        // A firing known only by its transition was launched among the
        // entries when a launch of that transition that took tokens is.
        let flown: Vec<(PlaceId, TokenId)> = std::mem::take(&mut roster.flying)
            .into_iter()
            .filter(|(transition, _)| {
                !entries
                    .iter()
                    .any(|entry| takes(entry).is_some_and(|(_, t, _)| t == *transition))
            })
            .flat_map(|(_, taken)| taken)
            .chain(
                std::mem::take(&mut roster.firings)
                    .into_iter()
                    .chain(std::mem::take(&mut roster.reserved))
                    .filter(|(firing, ..)| taking_of(entries, *firing).is_none())
                    .flat_map(|(.., taken)| taken),
            )
            .collect();
        for (place, token) in flown {
            roster.take(place, token);
        }
        for (at, entry) in entries.iter().enumerate().rev() {
            match entry {
                Entry::Reserved { tokens, .. }
                | Entry::Launched {
                    tokens: Some(tokens),
                    ..
                } => {
                    roster.put_front(&taken(tokens).collect::<Vec<_>>());
                }
                Entry::Launched { tokens: None, .. } => {}
                Entry::Landed {
                    firing, produced, ..
                } => {
                    // What its launch or reservation took, when that is among
                    // the entries: a token of those it also produced never
                    // left.
                    let took: Vec<(PlaceId, TokenId)> = taking_of(&entries[..at], *firing)
                        .map(|tokens| taken(tokens).collect())
                        .unwrap_or_default();
                    roster.unput(&put_anew(produced, &took));
                }
                Entry::Failed {
                    firing, put_back, ..
                } => {
                    // With its launch or reservation among the entries, the
                    // tokens kept their slots, which it, undone in turn,
                    // finds them in. With it before them, they were out with
                    // their firing.
                    if taking_of(&entries[..at], *firing).is_none() {
                        for (place, token) in placed(put_back) {
                            roster.take(place, token);
                        }
                    }
                }
                Entry::Added { place, token } => roster.unput(&[(*place, *token)]),
                Entry::Removed { place, token } => roster.put_front(&[(*place, *token)]),
                Entry::Mutated { place, token } => roster.forget_look(*place, *token),
                Entry::Count { place, .. } => roster.forget_place(*place),
                Entry::InFlight { .. } => {}
            }
        }
        // A token in flight before the first entry, or taken by a launch
        // whose failure the entries undid, is named nowhere now.
        roster.forget_unnamed_looks();
        roster
    }

    /// Whether the roster names `token` in `place` or as taken from there by a
    /// launch.
    fn names(&self, place: PlaceId, token: TokenId) -> bool {
        self.named(place).contains(&token) || self.is_flying(place, token)
    }

    fn set_look(&mut self, place: PlaceId, token: TokenId, look: Look) {
        match self.look_at(place, token) {
            Ok(at) => self.looks[at].2 = look,
            Err(at) => self.looks.insert(at, (place, token, look)),
        }
    }

    fn forget_look(&mut self, place: PlaceId, token: TokenId) {
        if let Ok(at) = self.look_at(place, token) {
            self.looks.remove(at);
        }
    }

    /// A place's names, to change, made when there are none.
    fn place_mut(&mut self, place: PlaceId) -> &mut Vec<TokenId> {
        let at = match self.places.binary_search_by_key(&place, |(p, _)| *p) {
            Ok(at) => at,
            Err(at) => {
                self.places.insert(at, (place, Vec::new()));
                at
            }
        };
        &mut self.places[at].1
    }

    fn put_place(&mut self, place: PlaceId, tokens: Vec<TokenId>) {
        if !tokens.is_empty() {
            *self.place_mut(place) = tokens;
        }
    }

    /// A place's names forgotten, with their looks, but for the looks of
    /// what a launch took, which it keeps until its firing ends.
    fn forget_place(&mut self, place: PlaceId) {
        if let Ok(at) = self.places.binary_search_by_key(&place, |(p, _)| *p) {
            let (_, tokens) = self.places.remove(at);
            self.forget_looks_unless_named(tokens.into_iter().map(|t| (place, t)).collect());
        }
    }

    fn put_back(&mut self, place: PlaceId, token: TokenId) {
        self.place_mut(place).push(token);
    }

    /// A token a firing produced: at the back of its place, unless the
    /// place names it already, which is a token passed on to the place it
    /// was taken from, and it stays in its slot.
    fn put_down(&mut self, place: PlaceId, token: TokenId) {
        if !self.named(place).contains(&token) {
            self.put_back(place, token);
        }
    }

    /// The tokens put at the front of their places, in the order given.
    fn put_front(&mut self, tokens: &[(PlaceId, TokenId)]) {
        for &(place, token) in tokens.iter().rev() {
            let named = self.place_mut(place);
            if !named.contains(&token) {
                named.insert(0, token);
            }
        }
    }

    /// The tokens taken out of their places, their looks forgotten.
    fn unput(&mut self, tokens: &[(PlaceId, TokenId)]) {
        for &(place, token) in tokens {
            self.take(place, token);
            self.forget_look(place, token);
        }
    }

    /// A token taken out of a place, keeping its look; an empty place is
    /// dropped.
    fn take(&mut self, place: PlaceId, token: TokenId) {
        if let Ok(at) = self.places.binary_search_by_key(&place, |(p, _)| *p) {
            let named = &mut self.places[at].1;
            named.retain(|t| *t != token);
            if named.is_empty() {
                self.places.remove(at);
            }
        }
    }

    /// What the launch of `firing` took, or its reservation when
    /// `reserved`, replacing what the same firing took before, should it
    /// have: those leave their slots, and their looks go unless the roster
    /// names those tokens elsewhere. Another firing of the transition keeps
    /// what it took.
    fn set_flying(
        &mut self,
        firing: FiringId,
        transition: TransitionId,
        taken: Vec<(PlaceId, TokenId)>,
        reserved: bool,
    ) {
        let before = self.remove_firing(firing).unwrap_or_default();
        let list = if reserved {
            &mut self.reserved
        } else {
            &mut self.firings
        };
        insert_in_order(list, (firing, transition, taken));
        for &(place, token) in &before {
            if !self.is_flying(place, token) {
                self.take(place, token);
            }
        }
        self.forget_looks_unless_named(before);
    }

    /// A firing reserved launched: what its reservation took is what it
    /// holds in flight. Nothing for a reservation the roster did not see.
    fn launch_reserved(&mut self, firing: FiringId) {
        if let Some(at) = self.reserved.iter().position(|(f, ..)| *f == firing) {
            let flying = self.reserved.remove(at);
            insert_in_order(&mut self.firings, flying);
        }
    }

    /// What `firing` took, in flight or reserved, out of the roster's
    /// lists; `None` for a firing they do not name.
    fn remove_firing(&mut self, firing: FiringId) -> Option<Vec<(PlaceId, TokenId)>> {
        [&mut self.firings, &mut self.reserved]
            .into_iter()
            .find_map(|list| {
                let at = list.iter().position(|(f, ..)| *f == firing)?;
                Some(list.remove(at).2)
            })
    }

    /// The looks of `tokens` forgotten, but for those the roster still
    /// names.
    fn forget_looks_unless_named(&mut self, tokens: Vec<(PlaceId, TokenId)>) {
        for (place, token) in tokens {
            if !self.names(place, token) {
                self.forget_look(place, token);
            }
        }
    }

    /// Every look of a token the roster names nowhere forgotten.
    fn forget_unnamed_looks(&mut self) {
        let mut named: Vec<(PlaceId, TokenId)> = self.all_named().collect();
        named.sort_unstable();
        self.looks
            .retain(|(place, token, _)| named.binary_search(&(*place, *token)).is_ok());
    }

    /// What the launch or the reservation of a firing that ends took, no
    /// longer held: found by the firing's id, or else, for a firing known
    /// only by its transition, by the transition; nothing for a taking the
    /// roster did not see.
    fn take_flying(
        &mut self,
        firing: FiringId,
        transition: TransitionId,
    ) -> Vec<(PlaceId, TokenId)> {
        if let Some(taken) = self.remove_firing(firing) {
            return taken;
        }
        match self.flying.binary_search_by_key(&transition, |(t, _)| *t) {
            Ok(at) => self.flying.remove(at).1,
            Err(_) => Vec::new(),
        }
    }

    /// What every firing of `transition` in flight took, no longer in
    /// flight.
    fn take_all_flying(&mut self, transition: TransitionId) -> Vec<(PlaceId, TokenId)> {
        let mut flown = Vec::new();
        if let Ok(at) = self.flying.binary_search_by_key(&transition, |(t, _)| *t) {
            flown.extend(self.flying.remove(at).1);
        }
        let (gone, kept): (Vec<Flying>, Vec<Flying>) = std::mem::take(&mut self.firings)
            .into_iter()
            .partition(|(_, t, _)| *t == transition);
        self.firings = kept;
        flown.extend(gone.into_iter().flat_map(|(.., taken)| taken));
        flown
    }
}

/// The order a roster keeps its firings in: by transition, then by the
/// id's number, which gives a roster one spelling and means nothing more.
fn order(&(firing, transition, _): &Flying) -> (TransitionId, u64) {
    (transition, firing.get())
}

/// Those of `produced` that the firing did not take from the same place:
/// the rest were passed on to the place they were taken from.
fn put_anew(produced: &[PlacedToken], taken: &[(PlaceId, TokenId)]) -> Vec<(PlaceId, TokenId)> {
    placed(produced)
        .filter(|put| !taken.contains(put))
        .collect()
}

/// `flying` among `list`, in the roster's order.
fn insert_in_order(list: &mut Vec<Flying>, flying: Flying) {
    let at = list.partition_point(|known| order(known) < order(&flying));
    list.insert(at, flying);
}

/// The firing, the transition and the tokens of an entry that takes a
/// firing's tokens: a reservation, or a launch of a firing not reserved.
fn takes(entry: &Entry) -> Option<(FiringId, TransitionId, &[InputToken])> {
    match entry {
        Entry::Reserved {
            firing,
            transition,
            tokens,
            ..
        }
        | Entry::Launched {
            firing,
            transition,
            tokens: Some(tokens),
            ..
        } => Some((*firing, *transition, tokens)),
        _ => None,
    }
}

/// What `firing` took and read by its launch or its reservation among
/// `entries`, or `None` when neither is among them.
fn taking_of(entries: &[Entry], firing: FiringId) -> Option<&[InputToken]> {
    entries.iter().rev().find_map(|entry| {
        takes(entry)
            .filter(|(f, ..)| *f == firing)
            .map(|(.., tokens)| tokens)
    })
}

#[cfg(test)]
mod tests {
    use petritype::{Does, FailureKind};

    use super::*;

    const QUEUE: PlaceId = PlaceId::new(0);
    const DONE: PlaceId = PlaceId::new(1);
    const GO: TransitionId = TransitionId::new(0);

    fn t(n: u64) -> TokenId {
        TokenId::new(n)
    }

    fn take(place: PlaceId, id: TokenId) -> InputToken {
        InputToken {
            arc: 0,
            place,
            id,
            does: Does::Take,
        }
    }

    fn read(place: PlaceId, id: TokenId) -> InputToken {
        InputToken {
            arc: 1,
            place,
            id,
            does: Does::Read,
        }
    }

    fn put(place: PlaceId, id: TokenId) -> PlacedToken {
        PlacedToken { arc: 0, place, id }
    }

    fn launched(transition: TransitionId, firing: u64, tokens: Vec<InputToken>) -> Entry {
        Entry::Launched {
            firing: FiringId::new(firing),
            transition,
            tokens: Some(tokens),
            times: None,
        }
    }

    fn landed(transition: TransitionId, firing: u64, produced: Vec<PlacedToken>) -> Entry {
        Entry::Landed {
            firing: FiringId::new(firing),
            transition,
            produced,
            note: None,
        }
    }

    fn failed(transition: TransitionId, firing: u64, put_back: Vec<PlacedToken>) -> Entry {
        Entry::Failed {
            firing: FiringId::new(firing),
            transition,
            kind: FailureKind::TransitionFunction,
            error: String::new(),
            put_back,
        }
    }

    fn look(label: &str) -> Look {
        Look::new(label, None, 200)
    }

    fn logged(entry: Entry, looks: Vec<(PlaceId, TokenId, Look)>) -> Logged {
        Logged {
            seq: 0,
            at_ms: 0,
            entry,
            looks,
        }
    }

    fn label(roster: &Roster, place: PlaceId, token: TokenId) -> Option<&str> {
        roster.look(place, token).map(|look| look.label.as_str())
    }

    #[test]
    fn a_label_is_cut_to_its_cap_on_a_character_boundary_with_the_cores_marker() {
        let long = "x".repeat(250);
        let cut = Look::new(&long, None, 200);
        assert_eq!(cut.label.chars().count(), 203);
        assert!(cut.label.ends_with("..."));
        assert_eq!(&cut.label[..200], &long[..200]);
        assert_eq!(Look::new("abc", None, 3).label, "abc", "nothing cut");
        assert_eq!(Look::new("ééé", None, 2).label, "éé...");
        assert!(Look::new("abc", None, 3).bytes() > 3);
    }

    #[test]
    fn a_firing_moves_names_and_a_launch_keeps_looks_until_it_lands_or_fails() {
        let mut roster = Roster::default();
        roster.set_place(
            QUEUE,
            [(t(1), Some(look("one"))), (t(2), Some(look("two")))],
        );
        // Launched, then put back by a failure: where it was, looks kept.
        for (firing, token) in [(1, t(1)), (2, t(2))] {
            roster.advance(&logged(
                launched(GO, firing, vec![take(QUEUE, token)]),
                vec![],
            ));
            assert_eq!(roster.tokens(QUEUE).len(), 1);
            assert!(roster.look(QUEUE, token).is_some(), "kept while in flight");
            roster.advance(&logged(failed(GO, firing, vec![put(QUEUE, token)]), vec![]));
            assert_eq!(roster.tokens(QUEUE), [t(1), t(2)], "back where it was");
        }
        assert_eq!(label(&roster, QUEUE, t(1)), Some("one"));
        assert_eq!(label(&roster, QUEUE, t(2)), Some("two"));
        // A failure whose launch the roster did not see: nothing moves, and
        // the token put back, in no slot the roster knows, stays unnamed.
        let unseen = roster.clone();
        roster.advance(&logged(failed(GO, 3, vec![put(QUEUE, t(5))]), vec![]));
        assert_eq!(roster, unseen);
        assert_eq!(roster.tokens(QUEUE), [t(1), t(2)]);
        assert_eq!(label(&roster, QUEUE, t(2)), Some("two"));
        // Launched and landed: the taken one gone, the new one at the back
        // with the look the entry carries, and the one read where it was.
        roster.advance(&logged(
            launched(GO, 4, vec![take(QUEUE, t(1)), read(QUEUE, t(2))]),
            vec![],
        ));
        assert_eq!(roster.tokens(QUEUE), [t(2)], "a token read stays listed");
        roster.advance(&logged(
            landed(GO, 4, vec![put(DONE, t(3))]),
            vec![
                (DONE, t(3), look("one, done")),
                (DONE, t(99), look("unnamed")),
            ],
        ));
        assert_eq!(roster.tokens(QUEUE), [t(2)]);
        assert_eq!(roster.tokens(DONE), [t(3)]);
        assert_eq!(label(&roster, QUEUE, t(1)), None);
        assert_eq!(
            label(&roster, QUEUE, t(2)),
            Some("two"),
            "read, its look kept"
        );
        assert_eq!(label(&roster, DONE, t(3)), Some("one, done"));
        assert_eq!(
            label(&roster, DONE, t(99)),
            None,
            "a look for no named token"
        );
        // A mutation stores the new look once.
        roster.advance(&logged(
            Entry::Mutated {
                place: DONE,
                token: t(3),
            },
            vec![(DONE, t(3), look("changed"))],
        ));
        assert_eq!(label(&roster, DONE, t(3)), Some("changed"));
        // A correction names no token.
        roster.advance(&logged(
            Entry::Count {
                place: QUEUE,
                count: 1,
            },
            vec![],
        ));
        assert_eq!(roster.tokens(QUEUE), [] as [TokenId; 0]);
        assert_eq!(label(&roster, QUEUE, t(2)), None);
    }

    /// A token passed on keeps its id, so a place's ids need not rise with
    /// age: a launch's token keeps its slot, and a failure leaves it there,
    /// whatever its id, two launches failing out of order included; worked
    /// back, it is where it stood, or out with its firing when its launch
    /// came before the entries.
    #[test]
    fn a_token_a_launch_took_keeps_its_slot_whatever_its_id() {
        const OTHER: TransitionId = TransitionId::new(1);
        let launch =
            |transition, firing, token| launched(transition, firing, vec![take(QUEUE, token)]);
        let fail = |transition, firing, token| failed(transition, firing, vec![put(QUEUE, token)]);
        let mut before = Roster::default();
        before.set_place(
            QUEUE,
            [(t(5), None), (t(2), Some(look("two"))), (t(9), None)],
        );
        let entries = [
            launch(GO, 1, t(2)),
            launch(OTHER, 2, t(5)),
            Entry::Added {
                place: QUEUE,
                token: t(10),
            },
        ];
        let mut roster = before.clone();
        for entry in &entries {
            roster.advance(&logged(entry.clone(), vec![]));
        }
        assert_eq!(
            roster.tokens(QUEUE),
            [t(9), t(10)],
            "two out with their firings"
        );
        assert_eq!(
            roster.worked_back(&entries).tokens(QUEUE),
            [t(5), t(2), t(9)],
            "worked back past launches still in flight: where they stood"
        );
        roster.advance(&logged(fail(GO, 1, t(2)), vec![]));
        assert_eq!(roster.tokens(QUEUE), [t(2), t(9), t(10)]);
        assert_eq!(
            roster.worked_back(&[fail(GO, 1, t(2))]).tokens(QUEUE),
            [t(9), t(10)],
            "worked back past the failure alone: each out with its firing"
        );
        roster.advance(&logged(fail(OTHER, 2, t(5)), vec![]));
        assert_eq!(roster.tokens(QUEUE), [t(5), t(2), t(9), t(10)]);
        assert_eq!(label(&roster, QUEUE, t(2)), Some("two"), "its look kept");
        let all = [
            entries.to_vec(),
            vec![fail(GO, 1, t(2)), fail(OTHER, 2, t(5))],
        ]
        .concat();
        assert_eq!(roster.worked_back(&all).tokens(QUEUE), before.tokens(QUEUE));
    }

    /// A token passed on to the place it was taken from keeps its slot and
    /// its look, while one passed on to another place is the newest there;
    /// worked back, each is where it stood.
    #[test]
    fn a_token_passed_on_to_its_own_place_keeps_its_slot() {
        let mut before = Roster::default();
        before.set_place(
            QUEUE,
            [(t(2), None), (t(1), Some(look("one"))), (t(3), None)],
        );
        before.set_place(DONE, [(t(7), None)]);
        let entries = [
            launched(GO, 1, vec![take(QUEUE, t(1)), take(QUEUE, t(2))]),
            landed(
                GO,
                1,
                vec![put(QUEUE, t(1)), put(DONE, t(2)), put(QUEUE, t(4))],
            ),
        ];
        let mut roster = before.clone();
        for entry in &entries {
            roster.advance(&logged(entry.clone(), vec![]));
        }
        assert_eq!(roster.tokens(QUEUE), [t(1), t(3), t(4)], "in its slot");
        assert_eq!(roster.tokens(DONE), [t(7), t(2)], "the newest elsewhere");
        assert_eq!(label(&roster, QUEUE, t(1)), Some("one"), "its look kept");
        let back = roster.worked_back(&entries);
        assert_eq!(back.tokens(QUEUE), [t(2), t(1), t(3)]);
        assert_eq!(back.tokens(DONE), [t(7)]);
        assert_eq!(label(&back, QUEUE, t(1)), Some("one"));
        // Worked back past the landing alone, the launch before the first
        // entry: the token was out with its firing then.
        assert_eq!(roster.worked_back(&entries[1..]).tokens(QUEUE), [t(3)]);
    }

    #[test]
    fn a_roster_worked_back_undoes_each_entry_and_names_what_was_taken() {
        let entries = vec![
            launched(GO, 1, vec![take(QUEUE, t(1)), read(QUEUE, t(2))]),
            landed(GO, 1, vec![put(DONE, t(5))]),
            Entry::Mutated {
                place: QUEUE,
                token: t(2),
            },
            Entry::Added {
                place: QUEUE,
                token: t(6),
            },
        ];
        let mut before = Roster::default();
        before.set_place(
            QUEUE,
            [(t(1), Some(look("one"))), (t(2), Some(look("two")))],
        );
        let mut after = before.clone();
        for entry in &entries {
            after.advance(&logged(entry.clone(), vec![]));
        }
        assert_eq!(after.tokens(QUEUE), [t(2), t(6)]);
        let back = after.worked_back(&entries);
        assert_eq!(back.tokens(QUEUE), before.tokens(QUEUE));
        assert_eq!(back.tokens(DONE), [] as [TokenId; 0]);
        assert_eq!(label(&back, QUEUE, t(1)), None, "taken: no look to tell");
        assert_eq!(
            label(&back, QUEUE, t(2)),
            None,
            "changed: its look before unknown"
        );
    }

    /// `Queue` naming tokens 1, 2 and 3, each with a look.
    fn queue_of_three() -> Roster {
        let mut roster = Roster::default();
        roster.set_place(
            QUEUE,
            [
                (t(1), Some(look("one"))),
                (t(2), Some(look("two"))),
                (t(3), Some(look("three"))),
            ],
        );
        roster
    }

    #[test]
    fn two_firings_of_one_transition_each_keep_what_they_took_until_their_own_end() {
        // Each landing or failure ends its own firing, whichever was
        // launched first.
        for second_ends_first in [false, true] {
            let mut roster = queue_of_three();
            roster.advance(&logged(launched(GO, 1, vec![take(QUEUE, t(1))]), vec![]));
            roster.advance(&logged(launched(GO, 2, vec![take(QUEUE, t(2))]), vec![]));
            assert_eq!(roster.tokens(QUEUE), [t(3)], "both out with their firings");
            // The firing that lands, the one that fails, and the tokens
            // each took.
            let (lands, gone, fails, kept, kept_look) = if second_ends_first {
                (2, t(2), 1, t(1), look("one"))
            } else {
                (1, t(1), 2, t(2), look("two"))
            };
            roster.advance(&logged(
                landed(GO, lands, vec![put(DONE, t(9))]),
                vec![(DONE, t(9), look("plated"))],
            ));
            assert_eq!(roster.look(QUEUE, gone), None, "landed: gone");
            assert_eq!(
                roster.look(QUEUE, kept),
                Some(&kept_look),
                "still in flight"
            );
            assert_eq!(roster.tokens(QUEUE), [t(3)]);
            roster.advance(&logged(failed(GO, fails, vec![put(QUEUE, kept)]), vec![]));
            assert_eq!(
                roster.tokens(QUEUE),
                [kept, t(3)],
                "back in the slot it kept"
            );
            assert_eq!(roster.tokens(DONE), [t(9)]);
            assert_eq!(roster.look(QUEUE, kept), Some(&kept_look));
            assert!(roster.firings.is_empty() && roster.flying.is_empty());
        }
    }

    #[test]
    fn an_end_with_no_firing_known_takes_one_known_only_by_its_transition_or_nothing() {
        let mut roster = queue_of_three();
        roster.advance(&logged(launched(GO, 1, vec![take(QUEUE, t(1))]), vec![]));
        // A landing of a firing the roster never saw launched takes nothing
        // of another firing's.
        roster.advance(&logged(landed(GO, 7, vec![]), vec![]));
        assert_eq!(
            roster.look(QUEUE, t(1)),
            Some(&look("one")),
            "still in flight"
        );
        assert_eq!(roster.tokens(QUEUE), [t(2), t(3)]);
        // What a roster written before firings had ids kept, known only by
        // its transition, is what such a landing takes; a firing known by
        // its id is not.
        roster.flying = vec![(GO, vec![(QUEUE, t(2))])];
        assert_eq!(roster.tokens(QUEUE), [t(3)]);
        roster.advance(&logged(landed(GO, 8, vec![]), vec![]));
        assert_eq!(roster.look(QUEUE, t(2)), None, "landed: gone");
        assert_eq!(
            roster.look(QUEUE, t(1)),
            Some(&look("one")),
            "still in flight"
        );
        // A correction that takes the transition out of flight ends every
        // firing of it.
        roster.advance(&logged(launched(GO, 2, vec![take(QUEUE, t(3))]), vec![]));
        roster.advance(&logged(
            Entry::InFlight {
                transition: GO,
                on: false,
            },
            vec![],
        ));
        assert!(roster.is_empty(), "{roster:?}");
    }

    #[test]
    fn worked_back_a_firing_launched_before_the_entries_is_unnamed_and_one_among_them_kept() {
        // Two firings of one transition in flight: the first launched
        // before the entries, the second among them.
        let mut roster = queue_of_three();
        let entries = [
            launched(GO, 1, vec![take(QUEUE, t(1))]),
            launched(GO, 2, vec![take(QUEUE, t(2))]),
        ];
        for entry in &entries {
            roster.advance(&logged(entry.clone(), vec![]));
        }
        let back = roster.worked_back(&entries[1..]);
        assert_eq!(back.tokens(QUEUE), [t(2), t(3)]);
        assert_eq!(back.look(QUEUE, t(1)), None, "out with its firing then");
        assert_eq!(back.look(QUEUE, t(2)), Some(&look("two")), "in its slot");
        assert_eq!(
            roster.worked_back(&entries).tokens(QUEUE),
            [t(1), t(2), t(3)]
        );
    }

    fn reserved(transition: TransitionId, firing: u64, tokens: Vec<InputToken>) -> Entry {
        Entry::Reserved {
            firing: FiringId::new(firing),
            transition,
            tokens,
            times: None,
        }
    }

    /// The launch of a firing reserved, which takes nothing.
    fn launched_reserved(transition: TransitionId, firing: u64) -> Entry {
        Entry::Launched {
            firing: FiringId::new(firing),
            transition,
            tokens: None,
            times: None,
        }
    }

    /// A reservation takes its tokens out of the list, each keeping its slot
    /// and its look; its launch moves nothing; a transition set out of
    /// flight keeps what a reservation took; and its end is a launch's.
    /// Worked back, what a reservation among the entries took is named
    /// where it stood, and what one before them took is not named.
    #[test]
    fn a_reservation_takes_names_as_a_launch_does_and_its_launch_none() {
        let mut roster = Roster::default();
        roster.set_place(
            QUEUE,
            [
                (t(1), Some(look("one"))),
                (t(2), Some(look("two"))),
                (t(3), Some(look("three"))),
            ],
        );
        let start = roster.clone();
        let entries = [
            reserved(GO, 1, vec![take(QUEUE, t(1)), read(QUEUE, t(3))]),
            reserved(GO, 2, vec![take(QUEUE, t(2))]),
            launched_reserved(GO, 1),
            Entry::InFlight {
                transition: GO,
                on: false,
            },
            failed(GO, 2, vec![put(QUEUE, t(2))]),
        ];
        roster.advance(&logged(entries[0].clone(), vec![]));
        assert_eq!(
            roster.tokens(QUEUE),
            [t(2), t(3)],
            "taken, the one read listed"
        );
        assert_eq!(
            label(&roster, QUEUE, t(1)),
            Some("one"),
            "kept while reserved"
        );
        roster.advance(&logged(entries[1].clone(), vec![]));
        let both = roster.clone();
        roster.advance(&logged(entries[2].clone(), vec![]));
        assert_eq!(roster.tokens(QUEUE), [t(3)], "the launch moves nothing");
        assert_eq!(roster.firings.len(), 1, "the first in flight");
        assert_eq!(roster.reserved.len(), 1, "the second still reserved");
        // Worked back from here: what reservations before the entries took
        // was out of its place, and what one among them took is named where
        // it stood.
        let back = roster.worked_back(&entries[2..3]);
        assert_eq!(
            (back.tokens(QUEUE), label(&back, QUEUE, t(1))),
            (both.tokens(QUEUE), None)
        );
        let back = roster.worked_back(&entries[..3]);
        assert_eq!(
            back.tokens(QUEUE),
            start.tokens(QUEUE),
            "named where they stood"
        );
        roster.advance(&logged(entries[3].clone(), vec![]));
        assert_eq!(roster.reserved.len(), 1, "not in flight, so kept");
        assert_eq!(label(&roster, QUEUE, t(2)), Some("two"));
        roster.advance(&logged(entries[4].clone(), vec![]));
        assert_eq!(roster.tokens(QUEUE), [t(2), t(3)], "back in its slot");
        // The landing of the first, launched from its reservation, ends
        // what the reservation took.
        roster.advance(&logged(landed(GO, 1, vec![put(DONE, t(4))]), vec![]));
        assert_eq!(roster.tokens(QUEUE), [t(2), t(3)]);
        assert_eq!(roster.tokens(DONE), [t(4)]);
        assert_eq!(label(&roster, QUEUE, t(1)), None, "gone");
        assert!(roster.firings.is_empty() && roster.reserved.is_empty());
    }
}
